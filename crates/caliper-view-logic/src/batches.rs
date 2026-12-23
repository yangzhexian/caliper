use caliper_core::{
    BenchmarkBatch, HardwareFingerprint, ScenarioId, TelemetrySummary, hardware_fingerprint_entries,
};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

/// Filter parameters for the Batches library page.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct BatchFilterQuery {
    pub search_text: String,
    pub tag: Option<String>,
    pub scenario: Option<ScenarioId>,
    /// Matches [`batch_scenario_key`] (preset name or built-in scenario id).
    #[serde(default)]
    pub scenario_key: Option<String>,
}

/// Stable grouping key for a batch's scenario: the custom preset name when present, otherwise
/// the built-in scenario id.
pub fn batch_scenario_key(batch: &BenchmarkBatch) -> String {
    if let Some(profile) = batch.run_profile.as_ref()
        && let Some(target) = profile.stress_target
    {
        if target.includes_cpu()
            && let Some(intensity) = profile.stress_intensity
        {
            return format!("stress:{}:{}", target.as_str(), intensity.as_str());
        }
        return format!("stress:{}", target.as_str());
    }
    batch.display_scenario().to_string()
}

/// Distinct scenario / preset filter options present in `batches` as `(key, localized label)`,
/// sorted by label. Built from data so the filter bar never lists empty categories.
pub fn collect_scenario_filter_options(
    batches: &[BenchmarkBatch],
    lang: crate::Lang,
) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = Vec::new();
    for batch in batches {
        let key = batch_scenario_key(batch);
        if out.iter().any(|(k, _)| *k == key) {
            continue;
        }
        out.push((key, crate::batch_display_scenario(batch, lang)));
    }
    out.sort_by_key(|a| a.1.to_lowercase());
    out
}

/// Localized scenario caption for a batch row, or `None` when the batch label already names it
/// (avoids rows like `BIOS 1402 Gaming` followed by a redundant `Gaming` subtitle).
pub fn batch_scenario_caption(batch: &BenchmarkBatch, lang: crate::Lang) -> Option<String> {
    let scenario = crate::batch_display_scenario(batch, lang);
    let label = batch.label.trim().to_lowercase();
    let scen = scenario.trim().to_lowercase();
    if scen.is_empty() || label.contains(&scen) || scen.contains(&label) {
        None
    } else {
        Some(scenario)
    }
}

/// Picks the most sensible baseline to compare a freshly completed batch against: the latest
/// earlier batch of the same scenario / preset, otherwise the latest earlier batch of any kind.
pub fn pick_quick_compare_baseline(batches: &[BenchmarkBatch], new_id: &str) -> Option<String> {
    let new_batch = batches.iter().find(|b| b.id == new_id)?;
    let key = batch_scenario_key(new_batch);
    let earlier = || {
        batches
            .iter()
            .filter(|b| b.id != new_id && b.created_at_utc <= new_batch.created_at_utc)
    };
    let latest = |it: &mut dyn Iterator<Item = &BenchmarkBatch>| {
        it.max_by(|a, b| {
            a.created_at_utc
                .cmp(&b.created_at_utc)
                .then_with(|| a.id.cmp(&b.id))
        })
        .map(|b| b.id.clone())
    };
    latest(&mut earlier().filter(|b| batch_scenario_key(b) == key))
        .or_else(|| latest(&mut earlier()))
}

/// Filters `batches` by scenario, tag, and case-insensitive search text across
/// label, notes, tags, id, scenario_id, CPU model, BIOS version, and RAM MT/s.
pub fn filter_batches<'a>(
    batches: &'a [BenchmarkBatch],
    query: &BatchFilterQuery,
) -> Vec<&'a BenchmarkBatch> {
    let needle = query.search_text.trim().to_ascii_lowercase();
    let tag_filter = query
        .tag
        .as_deref()
        .map(str::trim)
        .filter(|t| !t.is_empty());

    batches
        .iter()
        .filter(|batch| {
            if let Some(scenario) = query.scenario
                && batch.scenario_id != scenario
            {
                return false;
            }
            if let Some(ref key) = query.scenario_key
                && batch_scenario_key(batch) != *key
            {
                return false;
            }
            if let Some(tag) = tag_filter
                && !batch
                    .tags
                    .iter()
                    .any(|t| t.trim().eq_ignore_ascii_case(tag))
            {
                return false;
            }
            if needle.is_empty() {
                return true;
            }
            matches_search_needle(batch, &needle)
        })
        .collect()
}

fn matches_search_needle(batch: &BenchmarkBatch, needle: &str) -> bool {
    if contains_ci(&batch.label, needle)
        || contains_ci(&batch.notes, needle)
        || contains_ci(&batch.id, needle)
        || contains_ci(batch.scenario_id.as_str(), needle)
        || contains_ci(&batch.hardware.cpu_model, needle)
        || contains_ci(&batch.hardware.bios_version, needle)
    {
        return true;
    }

    if batch.tags.iter().any(|t| contains_ci(t, needle)) {
        return true;
    }

    if let Some(mt_s) = batch.hardware.memory_configured_mt_s {
        let ram_text = format!("{mt_s} mt/s");
        if ram_text.contains(needle) {
            return true;
        }
    }

    false
}

fn contains_ci(haystack: &str, lowercase_needle: &str) -> bool {
    haystack.to_ascii_lowercase().contains(lowercase_needle)
}

/// Collects all unique non-empty tags across `batches` in deterministic sorted order.
pub fn collect_unique_tags(batches: &[BenchmarkBatch]) -> Vec<String> {
    let mut set = BTreeSet::new();
    for batch in batches {
        for tag in &batch.tags {
            let trimmed = tag.trim();
            if !trimmed.is_empty() {
                set.insert(trimmed.to_string());
            }
        }
    }
    set.into_iter().collect()
}

/// Summarizes a batch's telemetry provenance into a compact badge string (e.g. `PDH + NVML + Argus`).
pub fn summarize_batch_telemetry_badge(batch: &BenchmarkBatch) -> Option<String> {
    let mut has_pdh = false;
    let mut has_nvml = false;
    let mut has_adl = false;
    let mut has_dxgi = false;
    let mut has_argus = false;
    let mut has_hwinfo = false;
    let mut has_any_reading = false;

    for result in &batch.results {
        let Some(tel) = result.telemetry.as_ref() else {
            continue;
        };
        if has_telemetry_readings(tel) {
            has_any_reading = true;
        }
        if let Some(src) = tel.source.as_deref() {
            let lower = src.to_ascii_lowercase();
            if lower.contains("pdh") {
                has_pdh = true;
            }
            if lower.contains("nvml") {
                has_nvml = true;
            }
            if lower.contains("adl") {
                has_adl = true;
            }
            if lower.contains("windows_gpu") || lower.contains("dxgi") {
                has_dxgi = true;
            }
            if lower.contains("argus") {
                has_argus = true;
            }
            if lower.contains("hwinfo") {
                has_hwinfo = true;
            }
        }
    }

    let mut labels = Vec::with_capacity(6);
    if has_pdh {
        labels.push("PDH");
    }
    if has_nvml {
        labels.push("NVML");
    }
    if has_adl {
        labels.push("ADL");
    }
    if has_dxgi {
        labels.push("DXGI");
    }
    if has_argus {
        labels.push("Argus");
    }
    if has_hwinfo {
        labels.push("HWiNFO");
    }

    if !labels.is_empty() {
        Some(labels.join(" + "))
    } else if has_any_reading {
        Some("Telemetry".to_string())
    } else {
        None
    }
}

fn has_telemetry_readings(tel: &TelemetrySummary) -> bool {
    tel.avg_cpu_temp_c.is_some()
        || tel.peak_cpu_temp_c.is_some()
        || tel.avg_cpu_power_w.is_some()
        || tel.avg_cpu_clock_mhz.is_some()
        || tel.avg_gpu_temp_c.is_some()
        || tel.peak_gpu_temp_c.is_some()
        || tel.avg_gpu_power_w.is_some()
        || tel.avg_gpu_clock_mhz.is_some()
        || tel.avg_cpu_util_pct.is_some()
}

/// Severity level for a hardware fingerprint difference between two batches.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DiffSeverity {
    /// Core performance-altering hardware/firmware variable changed (red highlight).
    Critical,
    /// Environmental or secondary configuration variable changed (amber highlight).
    Warning,
    /// Unchanged fingerprint field.
    Info,
}

/// Single row in the side-by-side Hardware Fingerprint Diff drawer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HardwareDiffRow {
    pub field: String,
    pub baseline_value: String,
    pub target_value: String,
    pub changed: bool,
    pub severity: DiffSeverity,
}

/// Aggregated 10-field hardware fingerprint comparison summary for two batches.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HardwareDiffSummary {
    pub rows: Vec<HardwareDiffRow>,
    pub critical_count: usize,
    pub warning_count: usize,
    pub changed_count: usize,
}

impl HardwareDiffSummary {
    /// Returns true when all 10 hardware/environment fingerprint fields match identically.
    pub fn is_controlled_match(&self) -> bool {
        self.changed_count == 0
    }

    /// Returns either only changed rows or all 10 fingerprint rows.
    pub fn visible_rows(&self, only_changed: bool) -> Vec<&HardwareDiffRow> {
        self.rows
            .iter()
            .filter(|row| !only_changed || row.changed)
            .collect()
    }
}

/// Builds a 10-row severity-classified hardware diff summary between `base` and `target`.
pub fn build_hardware_diff_rows(
    base: &HardwareFingerprint,
    target: &HardwareFingerprint,
) -> HardwareDiffSummary {
    let base_entries = hardware_fingerprint_entries(base);
    let target_entries = hardware_fingerprint_entries(target);

    let mut rows = Vec::with_capacity(base_entries.len());
    let mut critical_count = 0_usize;
    let mut warning_count = 0_usize;

    for ((field, base_val), (_, target_val)) in base_entries.into_iter().zip(target_entries) {
        let changed = base_val != target_val;
        let severity = if !changed {
            DiffSeverity::Info
        } else if is_critical_hardware_field(field) {
            critical_count += 1;
            DiffSeverity::Critical
        } else {
            warning_count += 1;
            DiffSeverity::Warning
        };

        rows.push(HardwareDiffRow {
            field: field.to_string(),
            baseline_value: base_val,
            target_value: target_val,
            changed,
            severity,
        });
    }

    HardwareDiffSummary {
        rows,
        critical_count,
        warning_count,
        changed_count: critical_count + warning_count,
    }
}

fn is_critical_hardware_field(field: &str) -> bool {
    matches!(
        field,
        "CPU" | "BIOS" | "RAM Speed (MT/s)" | "RAM Capacity (GiB)" | "GPU"
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sample_tuning_batches;
    use caliper_core::{
        MetricUnit, SCHEMA_VERSION, ScoreDirection, Subsystem, VerificationStatus, WorkloadResult,
        compute_sample_stats,
    };
    use std::collections::BTreeMap;

    fn make_batch(
        id: &str,
        label: &str,
        scenario_id: ScenarioId,
        tags: &[&str],
        notes: &str,
        bios: &str,
        ram_mt: Option<u32>,
    ) -> BenchmarkBatch {
        BenchmarkBatch {
            schema_version: SCHEMA_VERSION,
            id: id.into(),
            label: label.into(),
            tags: tags.iter().map(|t| (*t).to_string()).collect(),
            notes: notes.into(),
            scenario_id,
            created_at_utc: "2026-12-15T02:00:00Z".into(),
            app_version: "0.1.0".into(),
            hardware: HardwareFingerprint {
                cpu_model: "AMD Ryzen 9 9950X".into(),
                bios_version: bios.into(),
                memory_configured_mt_s: ram_mt,
                ..Default::default()
            },
            results: vec![],
            composite_score: Some(1200.0),
            warnings: vec![],
            baseline_version: None,
            preset_id: None,
            preset_name: None,
            run_profile: None,
        }
    }

    #[test]
    fn filters_batches_by_search_tag_and_scenario_combinations() {
        let batches = vec![
            make_batch(
                "20261215-010000-aa01",
                "Stock 4800 Baseline",
                ScenarioId::OverclockTuning,
                &["bios:1402", "stock"],
                "Default JEDEC memory",
                "1402",
                Some(4800),
            ),
            make_batch(
                "20261215-020000-bb02",
                "EXPO 6000 + CO -15",
                ScenarioId::OverclockTuning,
                &["bios:1608", "pbo:co-15"],
                "Switched to PTM7950 thermal pad",
                "1608",
                Some(6000),
            ),
            make_batch(
                "20261215-030000-cc03",
                "RTX 5070 Gaming Pass",
                ScenarioId::Gaming,
                &["bios:1608", "gpu:undervolt"],
                "Low noise fan curve",
                "1608",
                Some(6000),
            ),
        ];

        // Empty query returns all batches.
        assert_eq!(
            filter_batches(&batches, &BatchFilterQuery::default()).len(),
            3
        );

        // Search by notes (case-insensitive).
        let by_notes = filter_batches(
            &batches,
            &BatchFilterQuery {
                search_text: "ptm7950".into(),
                ..Default::default()
            },
        );
        assert_eq!(by_notes.len(), 1);
        assert_eq!(by_notes[0].id, "20261215-020000-bb02");

        // Search by RAM MT/s and BIOS.
        let by_ram = filter_batches(
            &batches,
            &BatchFilterQuery {
                search_text: "4800".into(),
                ..Default::default()
            },
        );
        assert_eq!(by_ram.len(), 1);
        assert_eq!(by_ram[0].id, "20261215-010000-aa01");

        // Search by ID suffix and CPU model.
        let by_id = filter_batches(
            &batches,
            &BatchFilterQuery {
                search_text: "CC03".into(),
                ..Default::default()
            },
        );
        assert_eq!(by_id.len(), 1);
        assert_eq!(by_id[0].scenario_id, ScenarioId::Gaming);

        let by_cpu = filter_batches(
            &batches,
            &BatchFilterQuery {
                search_text: "9950x".into(),
                ..Default::default()
            },
        );
        assert_eq!(by_cpu.len(), 3);

        // Combined scenario + tag + search filter.
        let combined = filter_batches(
            &batches,
            &BatchFilterQuery {
                search_text: "1608".into(),
                tag: Some("BIOS:1608".into()),
                scenario: Some(ScenarioId::OverclockTuning),
                scenario_key: None,
            },
        );
        assert_eq!(combined.len(), 1);
        assert_eq!(combined[0].id, "20261215-020000-bb02");

        // Search by scenario_id text.
        let by_scenario_text = filter_batches(
            &batches,
            &BatchFilterQuery {
                search_text: "gaming".into(),
                ..Default::default()
            },
        );
        assert_eq!(by_scenario_text.len(), 1);
        assert_eq!(by_scenario_text[0].id, "20261215-030000-cc03");
    }

    #[test]
    fn scenario_key_filters_options_captions_and_quick_compare_baseline() {
        let mut custom = make_batch(
            "20261215-040000-dd04",
            "Loop A",
            ScenarioId::Custom,
            &[],
            "",
            "1608",
            None,
        );
        custom.preset_name = Some("Air vs AIO".into());
        custom.created_at_utc = "2026-12-15T04:00:00Z".into();
        let mut custom_new = custom.clone();
        custom_new.id = "20261215-050000-ee05".into();
        custom_new.label = "Loop B".into();
        custom_new.created_at_utc = "2026-12-15T05:00:00Z".into();
        let mut oc_old = make_batch(
            "20261215-010000-aa01",
            "Overclock & Tuning",
            ScenarioId::OverclockTuning,
            &[],
            "",
            "1402",
            None,
        );
        oc_old.created_at_utc = "2026-12-15T01:00:00Z".into();
        let gaming = make_batch(
            "20261215-045000-ff06",
            "Fan curve test",
            ScenarioId::Gaming,
            &[],
            "",
            "1402",
            None,
        );
        let mut gaming = gaming;
        gaming.created_at_utc = "2026-12-15T04:50:00Z".into();
        let batches = vec![
            oc_old.clone(),
            custom.clone(),
            gaming.clone(),
            custom_new.clone(),
        ];

        let opts = collect_scenario_filter_options(&batches, crate::Lang::En);
        let labels: Vec<&str> = opts.iter().map(|(_, l)| l.as_str()).collect();
        assert_eq!(labels, vec!["Air vs AIO", "Gaming", "Overclock & Tuning"]);

        let only_custom = filter_batches(
            &batches,
            &BatchFilterQuery {
                scenario_key: Some("Air vs AIO".into()),
                ..Default::default()
            },
        );
        assert_eq!(only_custom.len(), 2);

        // Same-preset predecessor wins over a more recent batch of another scenario.
        assert_eq!(
            pick_quick_compare_baseline(&batches, "20261215-050000-ee05").as_deref(),
            Some("20261215-040000-dd04")
        );
        // No same-scenario predecessor: falls back to the latest earlier batch.
        assert_eq!(
            pick_quick_compare_baseline(&batches, "20261215-045000-ff06").as_deref(),
            Some("20261215-040000-dd04")
        );
        assert_eq!(
            pick_quick_compare_baseline(&batches, "20261215-010000-aa01"),
            None
        );
        assert_eq!(pick_quick_compare_baseline(&batches, "missing"), None);

        // Caption is dropped when the label already names the scenario.
        assert_eq!(batch_scenario_caption(&oc_old, crate::Lang::En), None);
        assert_eq!(
            batch_scenario_caption(&custom, crate::Lang::En).as_deref(),
            Some("Air vs AIO")
        );
        assert_eq!(
            batch_scenario_caption(&gaming, crate::Lang::Zh).as_deref(),
            Some("游戏性能")
        );
    }

    #[test]
    fn collects_unique_sorted_tags() {
        let batches = vec![
            make_batch(
                "b1",
                "A",
                ScenarioId::OverclockTuning,
                &[" pbo:co-15 ", "bios:1402", ""],
                "",
                "1402",
                None,
            ),
            make_batch(
                "b2",
                "B",
                ScenarioId::Gaming,
                &["bios:1402", "argus", "ram:expo6000"],
                "",
                "1402",
                None,
            ),
        ];
        assert_eq!(
            collect_unique_tags(&batches),
            vec!["argus", "bios:1402", "pbo:co-15", "ram:expo6000"]
        );
    }

    #[test]
    fn summarizes_telemetry_source_badges() {
        let mut batch = make_batch(
            "b1",
            "Telemetry Test",
            ScenarioId::OverclockTuning,
            &[],
            "",
            "1402",
            Some(6000),
        );
        assert_eq!(summarize_batch_telemetry_badge(&batch), None);

        let mk_res = |source: Option<&str>, temp: Option<f64>| WorkloadResult {
            workload_id: "cpu.scalar_boost.v1".into(),
            display_name: "CPU Single-Core".into(),
            subsystem: Subsystem::Cpu,
            unit: MetricUnit::Points,
            direction: ScoreDirection::HigherIsBetter,
            samples: vec![1000.0],
            summary: compute_sample_stats(&[1000.0]),
            normalized_score: 1000.0,
            duration_ms: 500,
            verification: VerificationStatus::NotApplicable,
            started_at_utc: None,
            ended_at_utc: None,
            telemetry: Some(TelemetrySummary {
                avg_cpu_temp_c: temp,
                source: source.map(str::to_string),
                ..Default::default()
            }),
            series_points: vec![],
            attributes: BTreeMap::new(),
            extra_metrics: BTreeMap::new(),
        };

        batch.results.push(mk_res(None, Some(72.0)));
        assert_eq!(
            summarize_batch_telemetry_badge(&batch).as_deref(),
            Some("Telemetry")
        );

        batch
            .results
            .push(mk_res(Some("windows_pdh_nvml+argus_hist"), Some(75.0)));
        assert_eq!(
            summarize_batch_telemetry_badge(&batch).as_deref(),
            Some("PDH + NVML + Argus")
        );

        batch.results.push(mk_res(Some("hwinfo_csv"), Some(74.0)));
        assert_eq!(
            summarize_batch_telemetry_badge(&batch).as_deref(),
            Some("PDH + NVML + Argus + HWiNFO")
        );
    }

    #[test]
    fn builds_hardware_diff_rows_with_critical_warning_and_zero_diff_classification() {
        let samples = sample_tuning_batches();

        // Identical hardware -> Controlled A/B Valid (0 changed, all 10 Info).
        let same = build_hardware_diff_rows(&samples[1].hardware, &samples[2].hardware);
        assert!(same.is_controlled_match());
        assert_eq!(same.rows.len(), 10);
        assert_eq!(same.critical_count, 0);
        assert_eq!(same.warning_count, 0);
        assert_eq!(same.changed_count, 0);
        assert!(
            same.rows
                .iter()
                .all(|r| !r.changed && r.severity == DiffSeverity::Info)
        );
        assert!(same.visible_rows(true).is_empty());
        assert_eq!(same.visible_rows(false).len(), 10);

        // Sample 01 vs Sample 03: RAM Speed (Critical) + Power Plan (Warning).
        let mixed = build_hardware_diff_rows(&samples[0].hardware, &samples[2].hardware);
        assert!(!mixed.is_controlled_match());
        assert_eq!(mixed.critical_count, 1);
        assert_eq!(mixed.warning_count, 1);
        assert_eq!(mixed.changed_count, 2);
        let changed = mixed.visible_rows(true);
        assert_eq!(changed.len(), 2);
        assert_eq!(changed[0].field, "RAM Speed (MT/s)");
        assert_eq!(changed[0].severity, DiffSeverity::Critical);
        assert_eq!(changed[1].field, "Power Plan");
        assert_eq!(changed[1].severity, DiffSeverity::Warning);

        // All 10 fields changed -> 5 Critical + 5 Warning.
        let mut altered = samples[0].hardware.clone();
        altered.cpu_model = "AMD Ryzen 9 9950X3D".into();
        altered.bios_version = "1608".into();
        altered.memory_configured_mt_s = Some(6400);
        altered.memory_total_gib = 96.0;
        altered.gpu_adapters = vec!["NVIDIA GeForce RTX 5080".into()];
        altered.power_plan = "Balanced".into();
        altered.motherboard_product = "ROG STRIX X870E-E".into();
        altered.memory_dimm_count = Some(4);
        altered.storage_devices = vec!["WD_BLACK SN850X 2TB".into()];
        altered.os_version = "Windows 11 24H2".into();

        let all_diff = build_hardware_diff_rows(&samples[0].hardware, &altered);
        assert_eq!(all_diff.critical_count, 5);
        assert_eq!(all_diff.warning_count, 5);
        assert_eq!(all_diff.changed_count, 10);
    }
}
