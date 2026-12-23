use crate::baselines::{BASELINE_VERSION, recompute_composite_score, recompute_normalized_score};
use crate::model::{
    BenchmarkBatch, HardwareFingerprint, MetricUnit, ScoreDirection, Subsystem, WorkloadResult,
};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Significance {
    Improved,
    Regressed,
    WithinNoise,
    Baseline,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BatchDelta {
    pub batch_id: String,
    pub batch_label: String,
    pub value: f64,
    pub normalized_score: f64,
    pub cv_percent: f64,
    /// Positive always means better than baseline (accounts for `LowerIsBetter`).
    pub delta_percent: f64,
    pub significance: Significance,
    pub perf_per_watt: Option<f64>,
    #[serde(default)]
    pub perf_per_watt_delta_percent: Option<f64>,
    #[serde(default)]
    pub avg_power_w: Option<f64>,
    pub peak_cpu_temp_c: Option<f64>,
    #[serde(default)]
    pub peak_temp_c: Option<f64>,
    #[serde(default)]
    pub peak_temp_delta_c: Option<f64>,
    #[serde(default)]
    pub ccd_temp_delta_c: Option<f64>,
    #[serde(default)]
    pub clock_stretching_suspect: bool,
    /// Final-1/3 steady-state average temperature (°C, WP-507).
    #[serde(default)]
    pub steady_temp_c: Option<f64>,
    /// `steady_temp_c - baseline_steady_temp_c` (°C, negative = cooler).
    #[serde(default)]
    pub steady_temp_delta_c: Option<f64>,
    /// Final-1/3 steady-state average power (W, WP-507).
    #[serde(default)]
    pub steady_power_w: Option<f64>,
    /// `steady_power_w - baseline_steady_power_w` (W).
    #[serde(default)]
    pub steady_power_delta_w: Option<f64>,
    /// Final-1/3 steady-state effective clock (CPU) or core clock (GPU) in MHz (WP-507).
    #[serde(default)]
    pub steady_effective_clock_mhz: Option<f64>,
    /// `steady_effective_clock_mhz - baseline_steady_effective_clock_mhz` (MHz).
    #[serde(default)]
    pub steady_effective_clock_delta_mhz: Option<f64>,
    /// Sustained throughput decay percentage (`thermal_throttle_index_pct`, WP-507).
    #[serde(default)]
    pub thermal_throttle_index_pct: Option<f64>,
    /// `thermal_throttle_index_pct - baseline_tti_pct` (percentage points, negative = less throttling).
    #[serde(default)]
    pub thermal_throttle_index_delta_pct: Option<f64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WorkloadComparisonRow {
    pub workload_id: String,
    pub display_name: String,
    pub subsystem: Subsystem,
    pub unit: MetricUnit,
    pub direction: ScoreDirection,
    pub baseline_value: f64,
    pub entries: Vec<BatchDelta>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HardwareDiffItem {
    pub field: String,
    pub baseline_value: String,
    pub target_batch_id: String,
    pub target_label: String,
    pub target_value: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ComparisonReport {
    pub baseline_batch_id: String,
    pub baseline_label: String,
    pub batch_ids: Vec<String>,
    pub batch_labels: Vec<String>,
    pub rows: Vec<WorkloadComparisonRow>,
    pub composite_deltas: Vec<(String, String, Option<f64>, Option<f64>)>,
    pub hardware_diffs: Vec<HardwareDiffItem>,
    #[serde(default)]
    pub warnings: Vec<String>,
}

/// Computes positive-is-better percentage delta relative to `baseline`.
pub fn relative_delta_percent(baseline: f64, target: f64, direction: ScoreDirection) -> f64 {
    if !baseline.is_finite() || baseline.abs() <= f64::EPSILON || !target.is_finite() {
        return 0.0;
    }
    match direction {
        ScoreDirection::HigherIsBetter => ((target - baseline) / baseline) * 100.0,
        ScoreDirection::LowerIsBetter => ((baseline - target) / baseline) * 100.0,
    }
}

/// Compares multiple batches against a designated baseline batch.
pub fn compare_batches(batches: &[BenchmarkBatch], baseline_id: &str) -> Option<ComparisonReport> {
    if batches.is_empty() {
        return None;
    }
    let baseline = batches
        .iter()
        .find(|b| b.id == baseline_id)
        .unwrap_or(&batches[0]);

    // Preserve deterministic workload ordering anchored by baseline first, then others.
    let mut workload_order: Vec<String> = Vec::new();
    let mut workload_meta: BTreeMap<String, (&str, Subsystem, MetricUnit, ScoreDirection)> =
        BTreeMap::new();

    for batch in std::iter::once(baseline).chain(batches.iter().filter(|b| b.id != baseline.id)) {
        for r in &batch.results {
            if !workload_meta.contains_key(&r.workload_id) {
                workload_order.push(r.workload_id.clone());
                workload_meta.insert(
                    r.workload_id.clone(),
                    (&r.display_name, r.subsystem, r.unit, r.direction),
                );
            }
        }
    }

    let lookup: Vec<HashMap<&str, &WorkloadResult>> = batches
        .iter()
        .map(|b| {
            b.results
                .iter()
                .map(|r| (r.workload_id.as_str(), r))
                .collect()
        })
        .collect();
    let base_idx = batches
        .iter()
        .position(|b| b.id == baseline.id)
        .unwrap_or(0);

    let mut rows = Vec::new();
    let mut warnings = Vec::new();

    // Detect cross-baseline comparison (e.g. legacy `None` mixed with `caliper-ref-2026-v1`).
    // When baselines differ, recompute all per-workload scores, Perf/Watt, and composite scores
    // from raw `summary.primary()` values under the active `BASELINE_VERSION` so identical
    // hardware measurements never produce artificial score deltas.
    let first_baseline_ver = batches[0].baseline_version.as_deref();
    let has_baseline_mismatch = batches
        .iter()
        .any(|b| b.baseline_version.as_deref() != first_baseline_ver);
    if has_baseline_mismatch {
        let mut distinct_versions: Vec<&str> = Vec::new();
        for b in batches {
            let label = b
                .baseline_version
                .as_deref()
                .unwrap_or("legacy/unversioned");
            if !distinct_versions.contains(&label) {
                distinct_versions.push(label);
            }
        }
        warnings.push(format!(
            "Baseline version mismatch across compared batches ({}); scores, composite scores, and Perf/Watt were recomputed from raw measurements under '{BASELINE_VERSION}' for consistent comparison.",
            distinct_versions.join(" vs ")
        ));
    }

    let effective_score = |res: &WorkloadResult| -> f64 {
        if has_baseline_mismatch {
            recompute_normalized_score(res)
        } else {
            res.normalized_score
        }
    };

    for wid in &workload_order {
        let Some(&(display_name, subsystem, unit, direction)) = workload_meta.get(wid) else {
            continue;
        };
        let Some(base_res) = lookup[base_idx].get(wid.as_str()).copied() else {
            continue;
        };
        let base_val = base_res.summary.primary();
        let base_cv = base_res.summary.cv_percent;
        let base_score = effective_score(base_res);
        let base_ppw = perf_per_watt_for_score(base_res, base_score);
        let base_peak_temp = base_res.peak_temp_c();
        let base_steady_temp = base_res.steady_temp_c();
        let base_steady_power = base_res.steady_power_w();
        let base_steady_clock = base_res.steady_effective_clock_mhz();
        let base_tti = base_res.thermal_throttle_index_pct();

        let mut entries = Vec::new();
        for (idx, batch) in batches.iter().enumerate() {
            if let Some(res) = lookup[idx].get(wid.as_str()).copied() {
                let val = res.summary.primary();
                let delta_percent = if idx == base_idx {
                    0.0
                } else {
                    relative_delta_percent(base_val, val, direction)
                };
                let combined_noise =
                    2.0 * (base_cv.powi(2) + res.summary.cv_percent.powi(2)).sqrt();
                let threshold = combined_noise.max(0.5);
                let significance = if idx == base_idx {
                    Significance::Baseline
                } else if delta_percent > threshold {
                    Significance::Improved
                } else if delta_percent < -threshold {
                    Significance::Regressed
                } else {
                    Significance::WithinNoise
                };
                let stretch_warning = if idx != base_idx {
                    detect_cross_batch_clock_stretching(
                        subsystem,
                        wid,
                        &batch.label,
                        base_res,
                        res,
                        delta_percent,
                    )
                } else {
                    None
                };
                let clock_stretching_suspect = stretch_warning.is_some()
                    || res
                        .telemetry
                        .as_ref()
                        .and_then(|t| t.clock_stretching_detected)
                        == Some(true);
                if let Some(msg) = stretch_warning {
                    warnings.push(msg);
                }
                let norm_score = effective_score(res);
                let perf_per_watt = perf_per_watt_for_score(res, norm_score);
                let perf_per_watt_delta_percent =
                    compute_perf_per_watt_delta(idx == base_idx, base_ppw, perf_per_watt);
                let avg_power_w = res.avg_power_w();
                let peak_temp_c = res.peak_temp_c();
                let peak_temp_delta_c =
                    compute_temp_delta(idx == base_idx, base_peak_temp, peak_temp_c);
                let ccd_temp_delta_c = res.telemetry.as_ref().and_then(|t| t.ccd_temp_delta_c);
                let steady_temp_c = res.steady_temp_c();
                let steady_temp_delta_c =
                    compute_signed_diff(idx == base_idx, base_steady_temp, steady_temp_c);
                let steady_power_w = res.steady_power_w();
                let steady_power_delta_w =
                    compute_signed_diff(idx == base_idx, base_steady_power, steady_power_w);
                let steady_effective_clock_mhz = res.steady_effective_clock_mhz();
                let steady_effective_clock_delta_mhz = compute_signed_diff(
                    idx == base_idx,
                    base_steady_clock,
                    steady_effective_clock_mhz,
                );
                let thermal_throttle_index_pct = res.thermal_throttle_index_pct();
                let thermal_throttle_index_delta_pct =
                    compute_signed_diff(idx == base_idx, base_tti, thermal_throttle_index_pct);
                entries.push(BatchDelta {
                    batch_id: batch.id.clone(),
                    batch_label: batch.label.clone(),
                    value: val,
                    normalized_score: norm_score,
                    cv_percent: res.summary.cv_percent,
                    delta_percent,
                    significance,
                    perf_per_watt,
                    perf_per_watt_delta_percent,
                    avg_power_w,
                    peak_cpu_temp_c: res.telemetry.as_ref().and_then(|t| t.peak_cpu_temp_c),
                    peak_temp_c,
                    peak_temp_delta_c,
                    ccd_temp_delta_c,
                    clock_stretching_suspect,
                    steady_temp_c,
                    steady_temp_delta_c,
                    steady_power_w,
                    steady_power_delta_w,
                    steady_effective_clock_mhz,
                    steady_effective_clock_delta_mhz,
                    thermal_throttle_index_pct,
                    thermal_throttle_index_delta_pct,
                });
            }
        }

        rows.push(WorkloadComparisonRow {
            workload_id: wid.clone(),
            display_name: display_name.to_string(),
            subsystem,
            unit,
            direction,
            baseline_value: base_val,
            entries,
        });
    }

    let effective_composite = |b: &BenchmarkBatch| -> Option<f64> {
        if has_baseline_mismatch {
            recompute_composite_score(b, None).or(b.composite_score)
        } else {
            b.composite_score
        }
    };

    let base_comp = effective_composite(baseline);
    let composite_deltas = batches
        .iter()
        .map(|b| {
            let cur_comp = effective_composite(b);
            let delta = match (base_comp, cur_comp) {
                (Some(base), Some(cur)) if b.id != baseline.id => Some(relative_delta_percent(
                    base,
                    cur,
                    ScoreDirection::HigherIsBetter,
                )),
                (Some(_), Some(_)) => Some(0.0),
                _ => None,
            };
            (b.id.clone(), b.label.clone(), cur_comp, delta)
        })
        .collect();

    let mut hardware_diffs = Vec::new();
    for batch in batches.iter().filter(|b| b.id != baseline.id) {
        hardware_diffs.extend(diff_hardware(
            &baseline.hardware,
            &batch.hardware,
            &batch.id,
            &batch.label,
        ));
    }

    Some(ComparisonReport {
        baseline_batch_id: baseline.id.clone(),
        baseline_label: baseline.label.clone(),
        batch_ids: batches.iter().map(|b| b.id.clone()).collect(),
        batch_labels: batches.iter().map(|b| b.label.clone()).collect(),
        rows,
        composite_deltas,
        hardware_diffs,
        warnings,
    })
}

fn perf_per_watt_for_score(res: &WorkloadResult, score: f64) -> Option<f64> {
    let watts = res.avg_power_w()?;
    if watts > 1.0 && score.is_finite() {
        Some(score / watts)
    } else {
        None
    }
}

fn compute_perf_per_watt_delta(
    is_baseline: bool,
    base_ppw: Option<f64>,
    target_ppw: Option<f64>,
) -> Option<f64> {
    let target = target_ppw?;
    if is_baseline {
        return Some(0.0);
    }
    let base = base_ppw?;
    if !base.is_finite() || base <= f64::EPSILON || !target.is_finite() {
        return None;
    }
    Some(relative_delta_percent(
        base,
        target,
        ScoreDirection::HigherIsBetter,
    ))
}

fn compute_temp_delta(
    is_baseline: bool,
    base_temp_c: Option<f64>,
    target_temp_c: Option<f64>,
) -> Option<f64> {
    compute_signed_diff(is_baseline, base_temp_c, target_temp_c)
}

fn compute_signed_diff(
    is_baseline: bool,
    base_val: Option<f64>,
    target_val: Option<f64>,
) -> Option<f64> {
    let target = target_val?;
    if is_baseline {
        return Some(0.0);
    }
    let base = base_val?;
    (base.is_finite() && target.is_finite()).then_some(target - base)
}

/// Cross-batch clock stretching heuristic:
/// flags a CPU workload whose reported clock stayed flat or rose (`>= 99.5%` of baseline)
/// while real throughput regressed by more than `2.0%`.
fn detect_cross_batch_clock_stretching(
    subsystem: Subsystem,
    workload_id: &str,
    target_label: &str,
    base_res: &WorkloadResult,
    target_res: &WorkloadResult,
    delta_percent: f64,
) -> Option<String> {
    if subsystem != Subsystem::Cpu || delta_percent >= -2.0 {
        return None;
    }
    let base_clk = base_res.telemetry.as_ref()?.avg_cpu_clock_mhz?;
    let target_clk = target_res.telemetry.as_ref()?.avg_cpu_clock_mhz?;
    if !base_clk.is_finite() || base_clk <= 100.0 || !target_clk.is_finite() {
        return None;
    }
    if target_clk >= base_clk * 0.995 {
        return Some(format!(
            "Possible clock stretching in [{target_label}] on {workload_id}: reported clock {base_clk:.0} -> {target_clk:.0} MHz while throughput regressed {delta_percent:+.2}%."
        ));
    }
    None
}

/// Extracts all 10 normalized hardware fingerprint fields in deterministic comparison order.
pub fn hardware_fingerprint_entries(fp: &HardwareFingerprint) -> [(&'static str, String); 10] {
    [
        ("CPU", format_text_field(&fp.cpu_model)),
        ("BIOS", format_text_field(&fp.bios_version)),
        (
            "RAM Speed (MT/s)",
            fp.memory_configured_mt_s
                .map_or_else(|| "unknown".into(), |v| v.to_string()),
        ),
        (
            "RAM Capacity (GiB)",
            format_ram_capacity_gib(fp.memory_total_gib),
        ),
        ("GPU", format_device_list(&fp.gpu_adapters)),
        ("Power Plan", format_text_field(&fp.power_plan)),
        (
            "Motherboard",
            format_motherboard(&fp.motherboard_vendor, &fp.motherboard_product),
        ),
        (
            "RAM DIMMs",
            fp.memory_dimm_count
                .map_or_else(|| "unknown".into(), |v| v.to_string()),
        ),
        ("Storage", format_device_list(&fp.storage_devices)),
        ("OS", format_text_field(&fp.os_version)),
    ]
}

/// Identifies hardware/configuration changes between baseline and target batches across all 10
/// core fingerprint dimensions.
pub fn diff_hardware(
    base: &HardwareFingerprint,
    target: &HardwareFingerprint,
    target_batch_id: &str,
    target_label: &str,
) -> Vec<HardwareDiffItem> {
    let base_entries = hardware_fingerprint_entries(base);
    let target_entries = hardware_fingerprint_entries(target);
    let mut diffs = Vec::new();
    for ((field, a), (_, b)) in base_entries.into_iter().zip(target_entries) {
        if a != b {
            diffs.push(HardwareDiffItem {
                field: field.to_string(),
                baseline_value: a,
                target_batch_id: target_batch_id.to_string(),
                target_label: target_label.to_string(),
                target_value: b,
            });
        }
    }
    diffs
}

fn format_text_field(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        "unknown".to_string()
    } else {
        trimmed.to_string()
    }
}

fn format_ram_capacity_gib(gib: f64) -> String {
    if gib.is_finite() && gib > 0.0 {
        format!("{gib:.2}")
    } else {
        "unknown".to_string()
    }
}

fn format_motherboard(vendor: &str, product: &str) -> String {
    let v = vendor.trim();
    let p = product.trim();
    match (v.is_empty(), p.is_empty()) {
        (true, true) => "unknown".to_string(),
        (false, true) => v.to_string(),
        (true, false) => p.to_string(),
        (false, false) => format!("{v} {p}"),
    }
}

fn format_device_list(items: &[String]) -> String {
    let cleaned: Vec<&str> = items
        .iter()
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
        .collect();
    if cleaned.is_empty() {
        "n/a".to_string()
    } else {
        cleaned.join(", ")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{SCHEMA_VERSION, ScenarioId, VerificationStatus};
    use crate::stats::compute_sample_stats;

    fn sample_batch(id: &str, label: &str, ram_mt: u32, gemm: f64, lat_ns: f64) -> BenchmarkBatch {
        BenchmarkBatch {
            schema_version: SCHEMA_VERSION,
            id: id.into(),
            label: label.into(),
            tags: vec![],
            notes: String::new(),
            scenario_id: ScenarioId::OverclockTuning,
            created_at_utc: "2026-12-14T08:00:00Z".into(),
            app_version: "0.1.0".into(),
            hardware: HardwareFingerprint {
                cpu_model: "AMD Ryzen 9 9950X".into(),
                bios_version: "1402".into(),
                memory_configured_mt_s: Some(ram_mt),
                power_plan: "Balanced".into(),
                ..Default::default()
            },
            results: vec![
                WorkloadResult {
                    workload_id: "cpu.fp64_gemm_mt.v1".into(),
                    display_name: "CPU FP64 GEMM".into(),
                    subsystem: Subsystem::Cpu,
                    unit: MetricUnit::Gflops,
                    direction: ScoreDirection::HigherIsBetter,
                    samples: vec![gemm, gemm * 1.002, gemm * 0.998],
                    summary: compute_sample_stats(&[gemm, gemm * 1.002, gemm * 0.998]),
                    normalized_score: gemm * 10.0,
                    duration_ms: 1200,
                    verification: VerificationStatus::Passed {
                        checksum: "ok".into(),
                    },
                    started_at_utc: None,
                    ended_at_utc: None,
                    telemetry: None,
                    series_points: vec![],
                    attributes: BTreeMap::new(),
                    extra_metrics: BTreeMap::new(),
                },
                WorkloadResult {
                    workload_id: "mem.pointer_chase_latency.v1".into(),
                    display_name: "Memory Latency".into(),
                    subsystem: Subsystem::Memory,
                    unit: MetricUnit::Nanoseconds,
                    direction: ScoreDirection::LowerIsBetter,
                    samples: vec![lat_ns, lat_ns * 1.001, lat_ns * 0.999],
                    summary: compute_sample_stats(&[lat_ns, lat_ns * 1.001, lat_ns * 0.999]),
                    normalized_score: 70_000.0 / lat_ns,
                    duration_ms: 800,
                    verification: VerificationStatus::NotApplicable,
                    started_at_utc: None,
                    ended_at_utc: None,
                    telemetry: None,
                    series_points: vec![],
                    attributes: BTreeMap::new(),
                    extra_metrics: BTreeMap::new(),
                },
            ],
            composite_score: Some(1000.0 + gemm),
            warnings: vec![],
            baseline_version: None,
            preset_id: None,
            preset_name: None,
            run_profile: None,
        }
    }

    #[test]
    fn compares_higher_and_lower_is_better_with_hardware_diff() {
        let b1 = sample_batch("b1", "Stock 4800", 4800, 100.0, 80.0);
        let b2 = sample_batch("b2", "EXPO 6000 + CO-15", 6000, 110.0, 64.0);
        let report = compare_batches(&[b1, b2], "b1").unwrap();

        assert_eq!(report.rows.len(), 2);
        // GEMM: +10%
        assert!((report.rows[0].entries[1].delta_percent - 10.0).abs() < 0.01);
        assert_eq!(
            report.rows[0].entries[1].significance,
            Significance::Improved
        );
        // Latency: 80 -> 64 ns = +20% improvement
        assert!((report.rows[1].entries[1].delta_percent - 20.0).abs() < 0.01);
        assert_eq!(
            report.rows[1].entries[1].significance,
            Significance::Improved
        );
        // RAM speed difference detected
        assert_eq!(report.hardware_diffs.len(), 1);
        assert_eq!(report.hardware_diffs[0].field, "RAM Speed (MT/s)");
        assert!(report.warnings.is_empty());
    }

    #[test]
    fn flags_cross_batch_clock_stretching_when_clock_holds_but_throughput_regresses() {
        use crate::model::TelemetrySummary;

        let mut base = sample_batch("b1", "Stock", 6000, 100.0, 65.0);
        base.results[0].telemetry = Some(TelemetrySummary {
            avg_cpu_clock_mhz: Some(5000.0),
            ..Default::default()
        });

        let mut stretched = sample_batch("b2", "Aggressive CO -35", 6000, 96.0, 65.0);
        stretched.results[0].telemetry = Some(TelemetrySummary {
            avg_cpu_clock_mhz: Some(5050.0),
            ..Default::default()
        });

        let mut throttled = sample_batch("b3", "Eco 65W", 6000, 90.0, 65.0);
        throttled.results[0].telemetry = Some(TelemetrySummary {
            avg_cpu_clock_mhz: Some(4400.0),
            ..Default::default()
        });

        let report = compare_batches(&[base, stretched, throttled], "b1").unwrap();
        let cpu_row = &report.rows[0];
        assert!(!cpu_row.entries[0].clock_stretching_suspect);
        assert!(cpu_row.entries[1].clock_stretching_suspect);
        assert!(!cpu_row.entries[2].clock_stretching_suspect);
        assert_eq!(report.warnings.len(), 1);
        assert!(report.warnings[0].contains("clock stretching"));
        assert!(report.warnings[0].contains("Aggressive CO -35"));
    }

    #[test]
    fn computes_perf_per_watt_and_thermal_deltas_for_cpu_and_gpu_workloads() {
        use crate::model::TelemetrySummary;

        let mut base = sample_batch("b1", "Stock", 4800, 100.0, 80.0);
        base.results[0].telemetry = Some(TelemetrySummary {
            avg_cpu_power_w: Some(200.0),
            peak_cpu_temp_c: Some(92.0),
            ccd_temp_delta_c: Some(6.5),
            ..Default::default()
        });
        base.results.push(WorkloadResult {
            workload_id: "gpu.vram_bandwidth.v1".into(),
            display_name: "GPU VRAM Bandwidth".into(),
            subsystem: Subsystem::Gpu,
            unit: MetricUnit::GbPerSec,
            direction: ScoreDirection::HigherIsBetter,
            samples: vec![600.0, 600.0, 600.0],
            summary: compute_sample_stats(&[600.0, 600.0, 600.0]),
            normalized_score: 1200.0,
            duration_ms: 1000,
            verification: VerificationStatus::Passed {
                checksum: "ok".into(),
            },
            started_at_utc: None,
            ended_at_utc: None,
            telemetry: Some(TelemetrySummary {
                avg_gpu_power_w: Some(240.0),
                peak_gpu_temp_c: Some(74.0),
                avg_cpu_power_w: Some(50.0),
                peak_cpu_temp_c: Some(55.0),
                ..Default::default()
            }),
            series_points: vec![],
            attributes: BTreeMap::new(),
            extra_metrics: BTreeMap::new(),
        });

        let mut tuned = sample_batch("b2", "CO -15 + Undervolt", 6000, 110.0, 65.0);
        tuned.results[0].telemetry = Some(TelemetrySummary {
            avg_cpu_power_w: Some(180.0),
            peak_cpu_temp_c: Some(81.5),
            ccd_temp_delta_c: Some(3.2),
            ..Default::default()
        });
        tuned.results.push(WorkloadResult {
            workload_id: "gpu.vram_bandwidth.v1".into(),
            display_name: "GPU VRAM Bandwidth".into(),
            subsystem: Subsystem::Gpu,
            unit: MetricUnit::GbPerSec,
            direction: ScoreDirection::HigherIsBetter,
            samples: vec![630.0, 630.0, 630.0],
            summary: compute_sample_stats(&[630.0, 630.0, 630.0]),
            normalized_score: 1260.0,
            duration_ms: 1000,
            verification: VerificationStatus::Passed {
                checksum: "ok".into(),
            },
            started_at_utc: None,
            ended_at_utc: None,
            telemetry: Some(TelemetrySummary {
                avg_gpu_power_w: Some(210.0),
                peak_gpu_temp_c: Some(67.0),
                avg_cpu_power_w: Some(48.0),
                peak_cpu_temp_c: Some(52.0),
                ..Default::default()
            }),
            series_points: vec![],
            attributes: BTreeMap::new(),
            extra_metrics: BTreeMap::new(),
        });

        let report = compare_batches(&[base, tuned], "b1").expect("report");

        // CPU row: base ppw = 1000/200 = 5.0; tuned ppw = 1100/180 = 6.1111 (+22.22%), temp -10.5C
        let cpu_base = &report.rows[0].entries[0];
        let cpu_tuned = &report.rows[0].entries[1];
        assert!((cpu_base.perf_per_watt.unwrap() - 5.0).abs() < 1e-9);
        assert_eq!(cpu_base.perf_per_watt_delta_percent, Some(0.0));
        assert_eq!(cpu_base.peak_temp_delta_c, Some(0.0));
        assert_eq!(cpu_base.ccd_temp_delta_c, Some(6.5));
        assert!((cpu_tuned.perf_per_watt.unwrap() - (1100.0 / 180.0)).abs() < 1e-9);
        assert!((cpu_tuned.perf_per_watt_delta_percent.unwrap() - 22.2222222).abs() < 1e-4);
        assert_eq!(cpu_tuned.avg_power_w, Some(180.0));
        assert_eq!(cpu_tuned.peak_temp_c, Some(81.5));
        assert!((cpu_tuned.peak_temp_delta_c.unwrap() - (-10.5)).abs() < 1e-9);
        assert_eq!(cpu_tuned.ccd_temp_delta_c, Some(3.2));

        // GPU row prefers GPU power/temp over CPU: base ppw = 1200/240 = 5.0; tuned = 1260/210 = 6.0 (+20%), temp -7.0C
        let gpu_tuned = &report.rows[2].entries[1];
        assert!((gpu_tuned.perf_per_watt.unwrap() - 6.0).abs() < 1e-9);
        assert!((gpu_tuned.perf_per_watt_delta_percent.unwrap() - 20.0).abs() < 1e-6);
        assert_eq!(gpu_tuned.avg_power_w, Some(210.0));
        assert_eq!(gpu_tuned.peak_temp_c, Some(67.0));
        assert!((gpu_tuned.peak_temp_delta_c.unwrap() - (-7.0)).abs() < 1e-9);

        // Memory row had no telemetry -> all telemetry delta fields remain None.
        let mem_tuned = &report.rows[1].entries[1];
        assert!(mem_tuned.perf_per_watt.is_none());
        assert!(mem_tuned.perf_per_watt_delta_percent.is_none());
        assert!(mem_tuned.avg_power_w.is_none());
        assert!(mem_tuned.peak_temp_c.is_none());
        assert!(mem_tuned.peak_temp_delta_c.is_none());
    }

    #[test]
    fn diff_hardware_detects_all_ten_fingerprint_fields() {
        let base = HardwareFingerprint {
            cpu_model: "AMD Ryzen 9 9950X".into(),
            physical_cores: 16,
            logical_processors: 32,
            motherboard_vendor: "ASUSTeK".into(),
            motherboard_product: "TUF B850M-PLUS".into(),
            bios_version: "1402".into(),
            memory_total_gib: 64.0,
            memory_configured_mt_s: Some(4800),
            memory_dimm_count: Some(2),
            gpu_adapters: vec!["NVIDIA GeForce RTX 5070".into()],
            storage_devices: vec!["Samsung 990 PRO 2TB".into()],
            os_version: "Windows 11 23H2".into(),
            power_plan: "Balanced".into(),
        };
        assert!(diff_hardware(&base, &base, "b1", "Same").is_empty());

        let target = HardwareFingerprint {
            cpu_model: "AMD Ryzen 9 9950X3D".into(),
            physical_cores: 16,
            logical_processors: 32,
            motherboard_vendor: "MSI".into(),
            motherboard_product: "MAG X870E TOMAHAWK".into(),
            bios_version: "1608".into(),
            memory_total_gib: 96.0,
            memory_configured_mt_s: Some(6000),
            memory_dimm_count: Some(4),
            gpu_adapters: vec!["NVIDIA GeForce RTX 5080".into()],
            storage_devices: vec!["Samsung 9100 PRO 2TB".into()],
            os_version: "Windows 11 24H2".into(),
            power_plan: "High Performance".into(),
        };
        let diffs = diff_hardware(&base, &target, "b2", "Upgraded");
        assert_eq!(diffs.len(), 10);
        let fields: Vec<&str> = diffs.iter().map(|d| d.field.as_str()).collect();
        assert_eq!(
            fields,
            vec![
                "CPU",
                "BIOS",
                "RAM Speed (MT/s)",
                "RAM Capacity (GiB)",
                "GPU",
                "Power Plan",
                "Motherboard",
                "RAM DIMMs",
                "Storage",
                "OS",
            ]
        );
        assert_eq!(diffs[3].baseline_value, "64.00");
        assert_eq!(diffs[3].target_value, "96.00");
        assert_eq!(diffs[6].baseline_value, "ASUSTeK TUF B850M-PLUS");
        assert_eq!(diffs[6].target_value, "MSI MAG X870E TOMAHAWK");
    }

    #[test]
    fn cross_baseline_comparison_warns_and_eliminates_artificial_score_deltas() {
        use crate::model::TelemetrySummary;

        // Legacy batch (baseline_version = None) recorded with old pre-calibration reference values:
        // gpu.frame_pacing_sim.v1 @ 900 FPS scored 5000 pts (old ref 180), cpu.fp64_gemm_mt.v2 @ 900 GFLOP/s scored 3000 pts (old ref 300).
        let legacy_gemm = WorkloadResult {
            workload_id: "cpu.fp64_gemm_mt.v2".into(),
            display_name: "CPU Multi-Core FP64 GEMM (SIMD Verified)".into(),
            subsystem: Subsystem::Cpu,
            unit: MetricUnit::Gflops,
            direction: ScoreDirection::HigherIsBetter,
            samples: vec![900.0, 900.0, 900.0],
            summary: compute_sample_stats(&[900.0, 900.0, 900.0]),
            normalized_score: 3000.0, // stale pre-calibration score
            duration_ms: 1000,
            verification: VerificationStatus::Passed {
                checksum: "ok".into(),
            },
            started_at_utc: None,
            ended_at_utc: None,
            telemetry: Some(TelemetrySummary {
                avg_cpu_power_w: Some(180.0),
                ..Default::default()
            }),
            series_points: vec![],
            attributes: BTreeMap::new(),
            extra_metrics: BTreeMap::new(),
        };
        let legacy_frame = WorkloadResult {
            workload_id: "gpu.frame_pacing_sim.v1".into(),
            display_name: "GPU Frame Pacing Simulation (Multi-Frame)".into(),
            subsystem: Subsystem::Gpu,
            unit: MetricUnit::Fps,
            direction: ScoreDirection::HigherIsBetter,
            samples: vec![900.0, 900.0, 900.0],
            summary: compute_sample_stats(&[900.0, 900.0, 900.0]),
            normalized_score: 5000.0, // stale inflated pre-calibration score
            duration_ms: 400,
            verification: VerificationStatus::Passed {
                checksum: "ok".into(),
            },
            started_at_utc: None,
            ended_at_utc: None,
            telemetry: Some(TelemetrySummary {
                avg_gpu_power_w: Some(200.0),
                ..Default::default()
            }),
            series_points: vec![],
            attributes: BTreeMap::new(),
            extra_metrics: BTreeMap::new(),
        };

        let legacy_batch = BenchmarkBatch {
            schema_version: SCHEMA_VERSION,
            id: "b-legacy".into(),
            label: "Legacy Pre-501".into(),
            tags: vec![],
            notes: String::new(),
            scenario_id: ScenarioId::Custom,
            created_at_utc: "2026-12-14T08:00:00Z".into(),
            app_version: "0.1.0".into(),
            hardware: HardwareFingerprint::default(),
            results: vec![legacy_gemm.clone(), legacy_frame.clone()],
            composite_score: Some(3872.98), // stale pre-calibration composite
            warnings: vec![],
            baseline_version: None,
            preset_id: None,
            preset_name: None,
            run_profile: None,
        };

        // Calibrated batch with the EXACT same raw physical measurements & power, scored under caliper-ref-2026-v1.
        let mut new_gemm = legacy_gemm;
        new_gemm.normalized_score = recompute_normalized_score(&new_gemm);
        let mut new_frame = legacy_frame;
        new_frame.normalized_score = recompute_normalized_score(&new_frame);
        let new_batch = BenchmarkBatch {
            schema_version: SCHEMA_VERSION,
            id: "b-new".into(),
            label: "Calibrated 2026-v1".into(),
            tags: vec![],
            notes: String::new(),
            scenario_id: ScenarioId::Custom,
            created_at_utc: "2026-12-17T08:00:00Z".into(),
            app_version: "0.1.0".into(),
            hardware: HardwareFingerprint::default(),
            results: vec![new_gemm, new_frame],
            composite_score: Some((2000.0_f64 * 1000.0).sqrt()),
            warnings: vec![],
            baseline_version: Some(BASELINE_VERSION.into()),
            preset_id: None,
            preset_name: None,
            run_profile: None,
        };

        let report = compare_batches(&[legacy_batch, new_batch], "b-legacy").unwrap();

        // Emits a clear baseline mismatch warning.
        assert_eq!(report.warnings.len(), 1);
        assert!(report.warnings[0].contains("Baseline version mismatch"));
        assert!(report.warnings[0].contains("legacy/unversioned"));
        assert!(report.warnings[0].contains(BASELINE_VERSION));

        // Per-workload normalized scores, raw deltas, and Perf/Watt deltas are strictly 0.0%.
        assert_eq!(report.rows.len(), 2);
        for row in &report.rows {
            let base = &row.entries[0];
            let target = &row.entries[1];
            assert!((base.normalized_score - target.normalized_score).abs() < 1e-9);
            assert!(target.delta_percent.abs() < 1e-12);
            assert_eq!(target.significance, Significance::WithinNoise);
            assert!((base.perf_per_watt.unwrap() - target.perf_per_watt.unwrap()).abs() < 1e-9);
            assert!(target.perf_per_watt_delta_percent.unwrap().abs() < 1e-12);
        }
        // GEMM 900 / 450 * 1000 = 2000; Frame Pacing 900 / 900 * 1000 = 1000.
        assert!((report.rows[0].entries[0].normalized_score - 2000.0).abs() < 1e-9);
        assert!((report.rows[1].entries[0].normalized_score - 1000.0).abs() < 1e-9);

        // Composite scores are recomputed identically and composite Delta is strictly 0.0%.
        let (_, _, base_comp, base_delta) = &report.composite_deltas[0];
        let (_, _, new_comp, new_delta) = &report.composite_deltas[1];
        assert!((base_comp.unwrap() - new_comp.unwrap()).abs() < 1e-9);
        assert!(base_delta.unwrap().abs() < 1e-12);
        assert!(new_delta.unwrap().abs() < 1e-12);
    }

    #[test]
    fn compares_steady_state_temp_power_clock_and_tti_under_95c_thermal_limit() {
        use crate::model::TelemetrySummary;
        use crate::stress::STRESS_CPU_MAX_WORKLOAD_ID;

        let mk_stress = |id: &str,
                         label: &str,
                         gflops: f64,
                         steady_t: f64,
                         steady_w: f64,
                         steady_clk: f64,
                         tti: f64| {
            let mut extra = BTreeMap::new();
            extra.insert("thermal_throttle_index_pct".into(), tti);
            BenchmarkBatch {
                schema_version: SCHEMA_VERSION,
                id: id.into(),
                label: label.into(),
                tags: vec![],
                notes: String::new(),
                scenario_id: ScenarioId::Custom,
                created_at_utc: "2026-12-23T08:00:00Z".into(),
                app_version: "0.1.0".into(),
                hardware: HardwareFingerprint::default(),
                results: vec![WorkloadResult {
                    workload_id: STRESS_CPU_MAX_WORKLOAD_ID.into(),
                    display_name: "CPU Stress Test (Maximum)".into(),
                    subsystem: Subsystem::Cpu,
                    unit: MetricUnit::Gflops,
                    direction: ScoreDirection::HigherIsBetter,
                    samples: vec![gflops, gflops, gflops],
                    summary: compute_sample_stats(&[gflops, gflops, gflops]),
                    normalized_score: gflops * 2.0,
                    duration_ms: 600_000,
                    verification: VerificationStatus::Passed {
                        checksum: "1000 checks, 0 errors".into(),
                    },
                    started_at_utc: None,
                    ended_at_utc: None,
                    telemetry: Some(TelemetrySummary {
                        avg_cpu_temp_c: Some(93.0),
                        peak_cpu_temp_c: Some(95.0),
                        avg_cpu_power_w: Some(steady_w),
                        steady_cpu_temp_c: Some(steady_t),
                        steady_cpu_power_w: Some(steady_w),
                        steady_effective_clock_mhz: Some(steady_clk),
                        ccd_temp_delta_c: Some(4.2),
                        ..Default::default()
                    }),
                    series_points: vec![],
                    attributes: BTreeMap::new(),
                    extra_metrics: extra,
                }],
                composite_score: Some(gflops * 2.0),
                warnings: vec![],
                baseline_version: Some(BASELINE_VERSION.into()),
                preset_id: None,
                preset_name: None,
                run_profile: None,
            }
        };

        // Both batches hit 95 C peak, but upgraded cooler sustains +22 W and +185 MHz with lower TTI.
        let stock = mk_stress("s1", "Air Cooler", 2400.0, 94.8, 178.0, 4820.0, 4.5);
        let aio = mk_stress("s2", "360 AIO + CO-15", 2650.0, 93.2, 200.0, 5005.0, 1.2);
        let report = compare_batches(&[stock, aio], "s1").expect("report");
        assert_eq!(report.rows.len(), 1);
        let base_e = &report.rows[0].entries[0];
        let aio_e = &report.rows[0].entries[1];

        assert_eq!(base_e.steady_temp_c, Some(94.8));
        assert_eq!(base_e.steady_temp_delta_c, Some(0.0));
        assert_eq!(base_e.steady_power_delta_w, Some(0.0));
        assert_eq!(base_e.steady_effective_clock_delta_mhz, Some(0.0));
        assert_eq!(base_e.thermal_throttle_index_delta_pct, Some(0.0));

        assert_eq!(aio_e.steady_temp_c, Some(93.2));
        assert!((aio_e.steady_temp_delta_c.unwrap() - (-1.6)).abs() < 1e-9);
        assert_eq!(aio_e.steady_power_w, Some(200.0));
        assert!((aio_e.steady_power_delta_w.unwrap() - 22.0).abs() < 1e-9);
        assert_eq!(aio_e.steady_effective_clock_mhz, Some(5005.0));
        assert!((aio_e.steady_effective_clock_delta_mhz.unwrap() - 185.0).abs() < 1e-9);
        assert_eq!(aio_e.thermal_throttle_index_pct, Some(1.2));
        assert!((aio_e.thermal_throttle_index_delta_pct.unwrap() - (-3.3)).abs() < 1e-9);
    }
}
