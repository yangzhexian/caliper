//! Time-window correlation and telemetry merging for external sensor logs (Argus / HWiNFO).

use caliper_core::{
    BenchmarkBatch, TelemetrySample, TelemetrySummary, detect_clock_stretching,
    summarize_telemetry_samples,
};
use time::format_description::well_known::Rfc3339;
use time::{Duration, OffsetDateTime};

/// Default boundary tolerance (`±1000 ms`) applied when slicing imported samples into a workload window.
pub const DEFAULT_WINDOW_TOLERANCE_MS: u64 = 1000;

/// Options controlling how external sensor samples are matched and merged into a batch.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CorrelateOptions {
    pub tolerance_ms: u64,
    pub prefer_import: bool,
}

impl Default for CorrelateOptions {
    fn default() -> Self {
        Self {
            tolerance_ms: DEFAULT_WINDOW_TOLERANCE_MS,
            prefer_import: false,
        }
    }
}

/// Per-workload summary returned by [`correlate_batch_telemetry`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkloadCorrelationSummary {
    pub workload_id: String,
    pub matched_samples: usize,
    pub merged_source: Option<String>,
    pub clock_stretching_detected: bool,
}

/// Aggregate report returned by [`correlate_batch_telemetry`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CorrelateReport {
    pub source_name: String,
    pub imported_total_samples: usize,
    pub matched_workloads: usize,
    pub total_workloads: usize,
    pub matched_samples: usize,
    pub workload_matches: Vec<WorkloadCorrelationSummary>,
    pub new_warnings: Vec<String>,
}

/// Parses an RFC 3339 UTC timestamp string into an [`OffsetDateTime`].
pub fn parse_rfc3339_utc(raw: &str) -> Option<OffsetDateTime> {
    OffsetDateTime::parse(raw.trim(), &Rfc3339).ok()
}

/// Resolves the UTC `[start, end]` window for every workload in `batch`.
///
/// Uses explicit `started_at_utc` / `ended_at_utc` when present; for legacy v1 batches that
/// predate per-workload timestamps, reconstructs sequential windows backwards from
/// `batch.created_at_utc` using each workload's `duration_ms`.
pub fn resolve_workload_windows(
    batch: &BenchmarkBatch,
) -> Vec<Option<(OffsetDateTime, OffsetDateTime)>> {
    let mut windows: Vec<Option<(OffsetDateTime, OffsetDateTime)>> = batch
        .results
        .iter()
        .map(|res| {
            let start = res.started_at_utc.as_deref().and_then(parse_rfc3339_utc)?;
            let end = res.ended_at_utc.as_deref().and_then(parse_rfc3339_utc)?;
            if start <= end {
                Some((start, end))
            } else {
                Some((end, start))
            }
        })
        .collect();

    if windows.iter().all(Option::is_some) {
        return windows;
    }

    let Some(mut cursor_end) = parse_rfc3339_utc(&batch.created_at_utc) else {
        return windows;
    };

    for idx in (0..batch.results.len()).rev() {
        if let Some((start, _)) = windows[idx] {
            cursor_end = start;
            continue;
        }
        let dur_ms = batch.results[idx].duration_ms.min(i64::MAX as u64) as i64;
        let start = cursor_end - Duration::milliseconds(dur_ms);
        windows[idx] = Some((start, cursor_end));
        cursor_end = start;
    }

    windows
}

/// Computes the overall UTC `[earliest_start, latest_end]` window covering `batch`.
pub fn batch_time_window_utc(batch: &BenchmarkBatch) -> Option<(OffsetDateTime, OffsetDateTime)> {
    let windows = resolve_workload_windows(batch);
    let mut min_start: Option<OffsetDateTime> = None;
    let mut max_end: Option<OffsetDateTime> = None;

    for (start, end) in windows.into_iter().flatten() {
        min_start = Some(min_start.map_or(start, |cur| cur.min(start)));
        max_end = Some(max_end.map_or(end, |cur| cur.max(end)));
    }

    match (min_start, max_end) {
        (Some(s), Some(e)) => Some((s, e)),
        _ => parse_rfc3339_utc(&batch.created_at_utc).map(|dt| (dt, dt)),
    }
}

/// Slices `imported` samples into each workload's UTC window, merges summaries into `batch`,
/// updates clock-stretching warnings, and returns `(report, matched_samples)`.
pub fn correlate_batch_telemetry(
    batch: &mut BenchmarkBatch,
    imported: &[TelemetrySample],
    import_source: &str,
    options: CorrelateOptions,
) -> (CorrelateReport, Vec<TelemetrySample>) {
    let windows = resolve_workload_windows(batch);
    let tol = Duration::milliseconds(options.tolerance_ms.min(i64::MAX as u64) as i64);

    let parsed_imported: Vec<(OffsetDateTime, &TelemetrySample)> = imported
        .iter()
        .filter_map(|s| parse_rfc3339_utc(&s.timestamp_utc).map(|ts| (ts, s)))
        .collect();

    let mut report = CorrelateReport {
        source_name: import_source.to_string(),
        imported_total_samples: imported.len(),
        total_workloads: batch.results.len(),
        ..Default::default()
    };
    let mut all_matched = Vec::new();

    for (res, win_opt) in batch.results.iter_mut().zip(windows) {
        let Some((win_start, win_end)) = win_opt else {
            continue;
        };
        let lo = win_start - tol;
        let hi = win_end + tol;

        let mut matched: Vec<TelemetrySample> = parsed_imported
            .iter()
            .filter(|(ts, _)| *ts >= lo && *ts <= hi)
            .map(|(ts, sample)| {
                let mut cloned = (*sample).clone();
                cloned.workload_id = Some(res.workload_id.clone());
                cloned.elapsed_ms = (*ts - win_start).whole_milliseconds().max(0) as u64;
                cloned
            })
            .collect();

        if matched.is_empty() {
            continue;
        }
        matched.sort_by(|a, b| a.timestamp_utc.cmp(&b.timestamp_utc));

        let Some(imported_summary) = summarize_telemetry_samples(&matched, import_source) else {
            continue;
        };

        let merged = merge_telemetry_summary(
            res.telemetry.take(),
            imported_summary,
            options.prefer_import,
        );
        let stretch_detected = merged.clock_stretching_detected == Some(true);
        let merged_source = merged.source.clone();

        if stretch_detected {
            let warn = format_clock_stretch_warning(&res.workload_id, &merged);
            let already_warned = batch.warnings.iter().any(|w| {
                w.contains(&res.workload_id) && w.to_ascii_lowercase().contains("clock stretching")
            });
            if !already_warned {
                batch.warnings.push(warn.clone());
                report.new_warnings.push(warn);
            }
        }

        res.telemetry = Some(merged);
        report.matched_workloads += 1;
        report.matched_samples += matched.len();
        report.workload_matches.push(WorkloadCorrelationSummary {
            workload_id: res.workload_id.clone(),
            matched_samples: matched.len(),
            merged_source,
            clock_stretching_detected: stretch_detected,
        });
        all_matched.extend(matched);
    }

    (report, all_matched)
}

/// Merges two `TelemetrySummary` values, recomputing clock stretching ratio and combining source labels.
pub fn merge_telemetry_summary(
    existing: Option<TelemetrySummary>,
    imported: TelemetrySummary,
    prefer_import: bool,
) -> TelemetrySummary {
    let Some(existing) = existing else {
        return imported;
    };

    let pick = |a: Option<f64>, b: Option<f64>| if prefer_import { b.or(a) } else { a.or(b) };

    let avg_cpu_temp_c = pick(existing.avg_cpu_temp_c, imported.avg_cpu_temp_c);
    let peak_cpu_temp_c = pick(existing.peak_cpu_temp_c, imported.peak_cpu_temp_c);
    let avg_cpu_power_w = pick(existing.avg_cpu_power_w, imported.avg_cpu_power_w);
    let peak_cpu_power_w = pick(existing.peak_cpu_power_w, imported.peak_cpu_power_w);
    let avg_cpu_clock_mhz = pick(existing.avg_cpu_clock_mhz, imported.avg_cpu_clock_mhz);
    let avg_effective_clock_mhz = pick(
        existing.avg_effective_clock_mhz,
        imported.avg_effective_clock_mhz,
    );
    let avg_gpu_temp_c = pick(existing.avg_gpu_temp_c, imported.avg_gpu_temp_c);
    let peak_gpu_temp_c = pick(existing.peak_gpu_temp_c, imported.peak_gpu_temp_c);
    let avg_gpu_power_w = pick(existing.avg_gpu_power_w, imported.avg_gpu_power_w);
    let peak_gpu_power_w = pick(existing.peak_gpu_power_w, imported.peak_gpu_power_w);
    let avg_gpu_clock_mhz = pick(existing.avg_gpu_clock_mhz, imported.avg_gpu_clock_mhz);
    let peak_gpu_mem_used_mib = pick(
        existing.peak_gpu_mem_used_mib,
        imported.peak_gpu_mem_used_mib,
    );
    let avg_gpu_fan_pct = pick(existing.avg_gpu_fan_pct, imported.avg_gpu_fan_pct);
    let avg_cpu_util_pct = pick(existing.avg_cpu_util_pct, imported.avg_cpu_util_pct);
    let avg_mem_used_gib = pick(existing.avg_mem_used_gib, imported.avg_mem_used_gib);
    let ccd_temp_delta_c = pick(existing.ccd_temp_delta_c, imported.ccd_temp_delta_c);

    let (clock_stretch_ratio, clock_stretching_detected) =
        match (avg_cpu_clock_mhz, avg_effective_clock_mhz) {
            (Some(rep), Some(eff)) if rep > 1.0 => {
                let (ratio, detected) = detect_clock_stretching(rep, eff, avg_cpu_util_pct);
                (Some(ratio), Some(detected))
            }
            _ => (
                existing
                    .clock_stretch_ratio
                    .or(imported.clock_stretch_ratio),
                existing
                    .clock_stretching_detected
                    .or(imported.clock_stretching_detected),
            ),
        };

    let sample_count = match (existing.sample_count, imported.sample_count) {
        (Some(a), Some(b)) => Some(a.max(b)),
        (a, b) => a.or(b),
    };
    let source = combine_source_labels(existing.source.as_deref(), imported.source.as_deref());

    TelemetrySummary {
        avg_cpu_temp_c,
        peak_cpu_temp_c,
        avg_cpu_power_w,
        peak_cpu_power_w,
        avg_cpu_clock_mhz,
        avg_effective_clock_mhz,
        avg_gpu_temp_c,
        avg_gpu_power_w,
        avg_cpu_util_pct,
        avg_mem_used_gib,
        clock_stretch_ratio,
        clock_stretching_detected,
        peak_gpu_temp_c,
        peak_gpu_power_w,
        avg_gpu_clock_mhz,
        peak_gpu_mem_used_mib,
        avg_gpu_fan_pct,
        ccd_temp_delta_c,
        sample_count,
        source,
        avg_board_temp_c: None,
        peak_board_temp_c: None,
        avg_gpu_util_pct: pick(existing.avg_gpu_util_pct, imported.avg_gpu_util_pct),
        steady_cpu_temp_c: pick(existing.steady_cpu_temp_c, imported.steady_cpu_temp_c),
        steady_cpu_power_w: pick(existing.steady_cpu_power_w, imported.steady_cpu_power_w),
        steady_effective_clock_mhz: pick(
            existing.steady_effective_clock_mhz,
            imported.steady_effective_clock_mhz,
        ),
        steady_gpu_temp_c: pick(existing.steady_gpu_temp_c, imported.steady_gpu_temp_c),
        steady_gpu_power_w: pick(existing.steady_gpu_power_w, imported.steady_gpu_power_w),
        steady_gpu_clock_mhz: pick(existing.steady_gpu_clock_mhz, imported.steady_gpu_clock_mhz),
    }
}

/// Combines existing and imported time-series streams into a chronologically ordered stream.
///
/// When an existing sample and an imported sample share the same `workload_id` and fall within
/// `500 ms`, their fields are merged in-place; otherwise imported samples are appended.
pub fn merge_telemetry_streams(
    existing: &[TelemetrySample],
    imported: &[TelemetrySample],
    prefer_import: bool,
) -> Vec<TelemetrySample> {
    let mut merged: Vec<(Option<OffsetDateTime>, TelemetrySample)> = existing
        .iter()
        .cloned()
        .map(|s| (parse_rfc3339_utc(&s.timestamp_utc), s))
        .collect();

    for imp in imported {
        let imp_ts = parse_rfc3339_utc(&imp.timestamp_utc);
        let mut matched_idx: Option<usize> = None;
        if let Some(ts) = imp_ts {
            let mut best_diff_ms = 501_i128;
            for (idx, (ex_ts, ex)) in merged.iter().enumerate() {
                if ex.workload_id != imp.workload_id {
                    continue;
                }
                if let Some(ets) = ex_ts {
                    let diff = (ts - *ets).whole_milliseconds().abs();
                    if diff < best_diff_ms {
                        best_diff_ms = diff;
                        matched_idx = Some(idx);
                    }
                }
            }
        }

        if let Some(idx) = matched_idx {
            merge_sample_fields(&mut merged[idx].1, imp, prefer_import);
        } else {
            merged.push((imp_ts, imp.clone()));
        }
    }

    merged.sort_by(|(ts_a, a), (ts_b, b)| {
        ts_a.cmp(ts_b)
            .then_with(|| a.timestamp_utc.cmp(&b.timestamp_utc))
    });
    merged.into_iter().map(|(_, s)| s).collect()
}

fn merge_sample_fields(
    target: &mut TelemetrySample,
    imported: &TelemetrySample,
    prefer_import: bool,
) {
    let pick = |a: Option<f64>, b: Option<f64>| if prefer_import { b.or(a) } else { a.or(b) };
    target.cpu_util_pct = pick(target.cpu_util_pct, imported.cpu_util_pct);
    target.cpu_clock_mhz = pick(target.cpu_clock_mhz, imported.cpu_clock_mhz);
    target.cpu_effective_clock_mhz = pick(
        target.cpu_effective_clock_mhz,
        imported.cpu_effective_clock_mhz,
    );
    target.cpu_temp_c = pick(target.cpu_temp_c, imported.cpu_temp_c);
    target.ccd_temp_delta_c = pick(target.ccd_temp_delta_c, imported.ccd_temp_delta_c);
    target.cpu_power_w = pick(target.cpu_power_w, imported.cpu_power_w);
    target.mem_used_gib = pick(target.mem_used_gib, imported.mem_used_gib);
    target.gpu_temp_c = pick(target.gpu_temp_c, imported.gpu_temp_c);
    target.gpu_power_w = pick(target.gpu_power_w, imported.gpu_power_w);
    target.gpu_clock_mhz = pick(target.gpu_clock_mhz, imported.gpu_clock_mhz);
    target.gpu_mem_used_mib = pick(target.gpu_mem_used_mib, imported.gpu_mem_used_mib);
    target.gpu_fan_pct = pick(target.gpu_fan_pct, imported.gpu_fan_pct);
    target.board_temp_c = None;
    target.gpu_util_pct = pick(target.gpu_util_pct, imported.gpu_util_pct);
}

fn combine_source_labels(existing: Option<&str>, imported: Option<&str>) -> Option<String> {
    let mut parts: Vec<String> = Vec::new();
    for raw in [existing, imported].into_iter().flatten() {
        for tok in raw.split('+').map(str::trim).filter(|s| !s.is_empty()) {
            if !parts.iter().any(|p| p == tok) {
                parts.push(tok.to_string());
            }
        }
    }
    (!parts.is_empty()).then(|| parts.join("+"))
}

fn format_clock_stretch_warning(workload_id: &str, tel: &TelemetrySummary) -> String {
    let ratio_pct = tel.clock_stretch_ratio.unwrap_or(0.0) * 100.0;
    let rep = tel.avg_cpu_clock_mhz.unwrap_or(0.0);
    let eff = tel.avg_effective_clock_mhz.unwrap_or(0.0);
    format!(
        "Clock stretching detected on {workload_id} (effective {eff:.0} MHz vs reported {rep:.0} MHz, ratio {ratio_pct:.1}% < 94.0%) — check PBO Curve Optimizer undervolt or Vcore."
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use caliper_core::{
        HardwareFingerprint, MetricUnit, SCHEMA_VERSION, SampleStats, ScenarioId, ScoreDirection,
        Subsystem, VerificationStatus, WorkloadResult,
    };
    use std::collections::BTreeMap;

    fn make_workload(
        id: &str,
        duration_ms: u64,
        started: Option<&str>,
        ended: Option<&str>,
        tel: Option<TelemetrySummary>,
    ) -> WorkloadResult {
        WorkloadResult {
            workload_id: id.into(),
            display_name: id.into(),
            subsystem: Subsystem::Cpu,
            unit: MetricUnit::Gflops,
            direction: ScoreDirection::HigherIsBetter,
            samples: vec![200.0],
            summary: SampleStats {
                count: 1,
                mean: 200.0,
                median: 200.0,
                trimmed_mean: 200.0,
                min: 200.0,
                max: 200.0,
                std_dev: 0.0,
                cv_percent: 0.0,
                p95: 200.0,
            },
            normalized_score: 1200.0,
            duration_ms,
            verification: VerificationStatus::Passed {
                checksum: "ok".into(),
            },
            started_at_utc: started.map(String::from),
            ended_at_utc: ended.map(String::from),
            telemetry: tel,
            series_points: vec![],
            attributes: BTreeMap::new(),
            extra_metrics: BTreeMap::new(),
        }
    }

    fn make_batch(created_at_utc: &str, results: Vec<WorkloadResult>) -> BenchmarkBatch {
        BenchmarkBatch {
            schema_version: SCHEMA_VERSION,
            id: "20261214-160010-test".into(),
            label: "CO -25".into(),
            tags: vec![],
            notes: String::new(),
            scenario_id: ScenarioId::OverclockTuning,
            created_at_utc: created_at_utc.into(),
            app_version: "0.1.0".into(),
            hardware: HardwareFingerprint::default(),
            results,
            composite_score: Some(1200.0),
            warnings: vec![],
            baseline_version: None,
            preset_id: None,
            preset_name: None,
            run_profile: None,
        }
    }

    #[test]
    fn correlates_exact_windows_fills_missing_fields_and_detects_clock_stretching() {
        let existing_tel = TelemetrySummary {
            avg_cpu_clock_mhz: Some(5300.0),
            avg_cpu_util_pct: Some(98.0),
            avg_mem_used_gib: Some(16.0),
            avg_gpu_temp_c: Some(45.0),
            source: Some("windows_pdh_nvml".into()),
            sample_count: Some(4),
            ..Default::default()
        };
        let mut batch = make_batch(
            "2026-12-14T16:00:10Z",
            vec![make_workload(
                "cpu.fp64_gemm_mt.v2",
                5000,
                Some("2026-12-14T16:00:02Z"),
                Some("2026-12-14T16:00:07Z"),
                Some(existing_tel),
            )],
        );

        let imported = vec![
            // Outside window (too early even with ±1s)
            TelemetrySample {
                timestamp_utc: "2026-12-14T15:59:59Z".into(),
                cpu_temp_c: Some(40.0),
                ..Default::default()
            },
            // Inside window
            TelemetrySample {
                timestamp_utc: "2026-12-14T16:00:03Z".into(),
                cpu_clock_mhz: Some(5250.0),
                cpu_effective_clock_mhz: Some(4800.0),
                cpu_temp_c: Some(80.0),
                ccd_temp_delta_c: Some(4.0),
                cpu_power_w: Some(180.0),
                ..Default::default()
            },
            // Inside window
            TelemetrySample {
                timestamp_utc: "2026-12-14T16:00:06Z".into(),
                cpu_clock_mhz: Some(5250.0),
                cpu_effective_clock_mhz: Some(4850.0),
                cpu_temp_c: Some(84.0),
                ccd_temp_delta_c: Some(6.0),
                cpu_power_w: Some(190.0),
                ..Default::default()
            },
        ];

        let (report, matched) = correlate_batch_telemetry(
            &mut batch,
            &imported,
            "hwinfo_csv",
            CorrelateOptions::default(),
        );
        assert_eq!(report.matched_workloads, 1);
        assert_eq!(report.matched_samples, 2);
        assert_eq!(matched.len(), 2);

        let tel = batch.results[0].telemetry.as_ref().expect("merged tel");
        // Default prefer_import=false keeps existing live clock (5300) and fills missing temp/power/eff_clk/ccd_delta.
        assert!((tel.avg_cpu_clock_mhz.unwrap() - 5300.0).abs() < 1e-6);
        assert!((tel.avg_effective_clock_mhz.unwrap() - 4825.0).abs() < 1e-6);
        assert!((tel.peak_cpu_temp_c.unwrap() - 84.0).abs() < 1e-6);
        assert!((tel.avg_cpu_power_w.unwrap() - 185.0).abs() < 1e-6);
        assert!((tel.ccd_temp_delta_c.unwrap() - 5.0).abs() < 1e-6);
        assert_eq!(tel.source.as_deref(), Some("windows_pdh_nvml+hwinfo_csv"));
        // 4825 / 5300 = 0.9103 < 0.94 -> clock stretching detected!
        assert_eq!(tel.clock_stretching_detected, Some(true));
        assert_eq!(batch.warnings.len(), 1);
        assert!(batch.warnings[0].contains("Clock stretching"));
    }

    #[test]
    fn reconstructs_legacy_batch_windows_backwards_from_created_at_and_durations() {
        // Legacy batch without started_at_utc / ended_at_utc:
        // created_at = 16:00:10Z; wl1 = 3000ms ([16:00:02, 16:00:05]), wl2 = 5000ms ([16:00:05, 16:00:10])
        let mut batch = make_batch(
            "2026-12-14T16:00:10Z",
            vec![
                make_workload("cpu.wl1", 3000, None, None, None),
                make_workload("cpu.wl2", 5000, None, None, None),
            ],
        );

        let imported = vec![
            TelemetrySample {
                timestamp_utc: "2026-12-14T16:00:03Z".into(),
                cpu_temp_c: Some(72.0),
                cpu_power_w: Some(140.0),
                ..Default::default()
            },
            TelemetrySample {
                timestamp_utc: "2026-12-14T16:00:08Z".into(),
                cpu_temp_c: Some(86.0),
                cpu_power_w: Some(200.0),
                ..Default::default()
            },
        ];

        let (report, _) = correlate_batch_telemetry(
            &mut batch,
            &imported,
            "argus_hist",
            CorrelateOptions {
                tolerance_ms: 500,
                prefer_import: false,
            },
        );
        assert_eq!(report.matched_workloads, 2);
        assert!(
            (batch.results[0]
                .telemetry
                .as_ref()
                .unwrap()
                .peak_cpu_temp_c
                .unwrap()
                - 72.0)
                .abs()
                < 1e-6
        );
        assert!(
            (batch.results[1]
                .telemetry
                .as_ref()
                .unwrap()
                .peak_cpu_temp_c
                .unwrap()
                - 86.0)
                .abs()
                < 1e-6
        );
    }

    #[test]
    fn prefer_import_overrides_existing_values_and_merges_streams_chronologically() {
        let existing = TelemetrySummary {
            avg_cpu_temp_c: Some(70.0),
            peak_cpu_temp_c: Some(75.0),
            source: Some("windows_pdh_cpu".into()),
            ..Default::default()
        };
        let imported = TelemetrySummary {
            avg_cpu_temp_c: Some(78.0),
            peak_cpu_temp_c: Some(82.0),
            avg_cpu_power_w: Some(175.0),
            avg_board_temp_c: Some(43.0),
            peak_board_temp_c: Some(47.5),
            avg_gpu_util_pct: Some(96.0),
            source: Some("argus_hist".into()),
            ..Default::default()
        };
        let merged = merge_telemetry_summary(Some(existing), imported, true);
        assert_eq!(merged.peak_cpu_temp_c, Some(82.0));
        assert_eq!(merged.avg_cpu_power_w, Some(175.0));
        assert!(merged.peak_board_temp_c.is_none());
        assert!(merged.avg_board_temp_c.is_none());
        assert_eq!(merged.avg_gpu_util_pct, Some(96.0));
        assert_eq!(merged.source.as_deref(), Some("windows_pdh_cpu+argus_hist"));

        let s_existing = vec![TelemetrySample {
            timestamp_utc: "2026-12-14T16:00:05.000Z".into(),
            workload_id: Some("cpu.wl1".into()),
            cpu_clock_mhz: Some(5200.0),
            ..Default::default()
        }];
        let s_imported = vec![
            TelemetrySample {
                timestamp_utc: "2026-12-14T16:00:05.200Z".into(),
                workload_id: Some("cpu.wl1".into()),
                cpu_temp_c: Some(81.0),
                cpu_power_w: Some(180.0),
                board_temp_c: Some(44.0),
                ..Default::default()
            },
            TelemetrySample {
                timestamp_utc: "2026-12-14T16:00:06.500Z".into(),
                workload_id: Some("cpu.wl1".into()),
                cpu_temp_c: Some(83.0),
                ..Default::default()
            },
        ];
        let stream = merge_telemetry_streams(&s_existing, &s_imported, false);
        assert_eq!(stream.len(), 2);
        assert_eq!(stream[0].cpu_clock_mhz, Some(5200.0));
        assert_eq!(stream[0].cpu_temp_c, Some(81.0));
        assert!(stream[0].board_temp_c.is_none());
        assert_eq!(stream[1].cpu_temp_c, Some(83.0));
    }
}
