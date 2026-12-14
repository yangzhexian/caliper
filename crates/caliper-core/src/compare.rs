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
    for wid in &workload_order {
        let Some(&(display_name, subsystem, unit, direction)) = workload_meta.get(wid) else {
            continue;
        };
        let Some(base_res) = lookup[base_idx].get(wid.as_str()).copied() else {
            continue;
        };
        let base_val = base_res.summary.primary();
        let base_cv = base_res.summary.cv_percent;
        let base_ppw = base_res.perf_per_watt();
        let base_peak_temp = base_res.peak_temp_c();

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
                let perf_per_watt = res.perf_per_watt();
                let perf_per_watt_delta_percent =
                    compute_perf_per_watt_delta(idx == base_idx, base_ppw, perf_per_watt);
                let avg_power_w = res.avg_power_w();
                let peak_temp_c = res.peak_temp_c();
                let peak_temp_delta_c =
                    compute_temp_delta(idx == base_idx, base_peak_temp, peak_temp_c);
                let ccd_temp_delta_c = res.telemetry.as_ref().and_then(|t| t.ccd_temp_delta_c);
                entries.push(BatchDelta {
                    batch_id: batch.id.clone(),
                    batch_label: batch.label.clone(),
                    value: val,
                    normalized_score: res.normalized_score,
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

    let base_comp = baseline.composite_score;
    let composite_deltas = batches
        .iter()
        .map(|b| {
            let delta = match (base_comp, b.composite_score) {
                (Some(base), Some(cur)) if b.id != baseline.id => Some(relative_delta_percent(
                    base,
                    cur,
                    ScoreDirection::HigherIsBetter,
                )),
                (Some(_), Some(_)) => Some(0.0),
                _ => None,
            };
            (b.id.clone(), b.label.clone(), b.composite_score, delta)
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
    let target = target_temp_c?;
    if is_baseline {
        return Some(0.0);
    }
    let base = base_temp_c?;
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

/// Identifies hardware/configuration changes between baseline and target batches.
pub fn diff_hardware(
    base: &HardwareFingerprint,
    target: &HardwareFingerprint,
    target_batch_id: &str,
    target_label: &str,
) -> Vec<HardwareDiffItem> {
    let mut diffs = Vec::new();
    let mut check = |field: &str, a: String, b: String| {
        if a != b {
            diffs.push(HardwareDiffItem {
                field: field.to_string(),
                baseline_value: a,
                target_batch_id: target_batch_id.to_string(),
                target_label: target_label.to_string(),
                target_value: b,
            });
        }
    };

    check("CPU", base.cpu_model.clone(), target.cpu_model.clone());
    check(
        "BIOS",
        base.bios_version.clone(),
        target.bios_version.clone(),
    );
    check(
        "RAM Speed (MT/s)",
        base.memory_configured_mt_s
            .map_or_else(|| "unknown".into(), |v| v.to_string()),
        target
            .memory_configured_mt_s
            .map_or_else(|| "unknown".into(), |v| v.to_string()),
    );
    check(
        "Power Plan",
        base.power_plan.clone(),
        target.power_plan.clone(),
    );
    check(
        "GPU",
        base.gpu_adapters.join(", "),
        target.gpu_adapters.join(", "),
    );
    diffs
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
}
