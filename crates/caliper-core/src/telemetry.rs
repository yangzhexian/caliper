use crate::model::{TelemetrySample, TelemetrySummary};

/// Default threshold below which `effective_clock / reported_clock` under load
/// indicates AMD/Intel clock stretching.
pub const CLOCK_STRETCH_RATIO_THRESHOLD: f64 = 0.94;

/// Minimum CPU utilization percentage required to evaluate clock stretching
/// when utilization telemetry is available (prevents false positives during C-state idle).
pub const CLOCK_STRETCH_MIN_UTIL_PCT: f64 = 50.0;

/// Pre-flight idle CPU utilization warning threshold (percentage).
pub const PREFLIGHT_IDLE_CPU_WARN_PCT: f64 = 10.0;

/// Output captured by a telemetry window spanning a single workload execution.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct WorkloadTelemetryCapture {
    pub summary: Option<TelemetrySummary>,
    pub samples: Vec<TelemetrySample>,
    pub warnings: Vec<String>,
}

/// Active telemetry sampling session bound to a running workload.
pub trait ActiveTelemetryWindow: Send {
    /// Stops sampling cleanly, joins any worker thread, and returns captured telemetry.
    fn stop(self: Box<Self>) -> WorkloadTelemetryCapture;
}

/// Zero-dependency telemetry provider contract consumed by `caliper-workloads`.
pub trait TelemetryProvider: Send + Sync {
    /// Optional pre-flight check before a batch begins (e.g., idle CPU load > 10%).
    fn preflight_check(&self) -> Vec<String> {
        Vec::new()
    }

    /// Starts a live telemetry window for `workload_id`.
    /// Returns `None` if telemetry collection is unavailable on the current host.
    fn start_window(&self, workload_id: &str) -> Option<Box<dyn ActiveTelemetryWindow>>;
}

/// Evaluates clock stretching from reported vs effective CPU clock speeds.
///
/// Returns `(ratio, detected)` where `ratio = effective_mhz / reported_mhz` (or `0.0`
/// for invalid inputs). Detection triggers when `ratio < CLOCK_STRETCH_RATIO_THRESHOLD`
/// and `cpu_util_pct` is either `None` or `>= CLOCK_STRETCH_MIN_UTIL_PCT`.
pub fn detect_clock_stretching(
    reported_mhz: f64,
    effective_mhz: f64,
    cpu_util_pct: Option<f64>,
) -> (f64, bool) {
    if !reported_mhz.is_finite()
        || reported_mhz <= 1.0
        || !effective_mhz.is_finite()
        || effective_mhz < 0.0
    {
        return (0.0, false);
    }

    let ratio = effective_mhz / reported_mhz;
    let under_load = cpu_util_pct
        .map(|util| util.is_finite() && util >= CLOCK_STRETCH_MIN_UTIL_PCT)
        .unwrap_or(true);
    let detected = under_load && ratio < CLOCK_STRETCH_RATIO_THRESHOLD;
    (ratio, detected)
}

/// Returns the final-1/3 time-window slice of `samples` representing thermal steady state (WP-507).
///
/// Requires at least 3 samples. When `elapsed_ms` spans a non-zero duration, selects the trailing
/// suffix covering the final third of elapsed time (`elapsed_ms >= min + 2/3 * span`, at least 1
/// sample); otherwise falls back to the trailing `max(len / 3, 1)` samples.
pub fn steady_state_window_samples(samples: &[TelemetrySample]) -> &[TelemetrySample] {
    if samples.len() < 3 {
        return &[];
    }
    let first_ms = samples[0].elapsed_ms;
    let last_ms = samples[samples.len() - 1].elapsed_ms;
    if last_ms > first_ms {
        let span = last_ms - first_ms;
        let cutoff = first_ms + (span * 2) / 3;
        if let Some(start_idx) = samples.iter().position(|s| s.elapsed_ms >= cutoff) {
            return &samples[start_idx..];
        }
    }
    let tail_len = (samples.len() / 3).max(1);
    &samples[samples.len() - tail_len..]
}

/// Aggregates a slice of time-series `TelemetrySample` points into a `TelemetrySummary`.
pub fn summarize_telemetry_samples(
    samples: &[TelemetrySample],
    source: &str,
) -> Option<TelemetrySummary> {
    if samples.is_empty() {
        return None;
    }

    let avg_cpu_temp_c = mean_opt(samples.iter().filter_map(|s| s.cpu_temp_c));
    let peak_cpu_temp_c = max_opt(samples.iter().filter_map(|s| s.cpu_temp_c));
    let avg_cpu_power_w = mean_opt(samples.iter().filter_map(|s| s.cpu_power_w));
    let peak_cpu_power_w = max_opt(samples.iter().filter_map(|s| s.cpu_power_w));
    let avg_cpu_clock_mhz = mean_opt(samples.iter().filter_map(|s| s.cpu_clock_mhz));
    let avg_effective_clock_mhz =
        mean_opt(samples.iter().filter_map(|s| s.cpu_effective_clock_mhz));
    let avg_gpu_temp_c = mean_opt(samples.iter().filter_map(|s| s.gpu_temp_c));
    let peak_gpu_temp_c = max_opt(samples.iter().filter_map(|s| s.gpu_temp_c));
    let avg_gpu_power_w = mean_opt(samples.iter().filter_map(|s| s.gpu_power_w));
    let peak_gpu_power_w = max_opt(samples.iter().filter_map(|s| s.gpu_power_w));
    let avg_gpu_clock_mhz = mean_opt(samples.iter().filter_map(|s| s.gpu_clock_mhz));
    let peak_gpu_mem_used_mib = max_opt(samples.iter().filter_map(|s| s.gpu_mem_used_mib));
    let avg_gpu_fan_pct = mean_opt(samples.iter().filter_map(|s| s.gpu_fan_pct));
    let avg_cpu_util_pct = mean_opt(samples.iter().filter_map(|s| s.cpu_util_pct));
    let avg_mem_used_gib = mean_opt(samples.iter().filter_map(|s| s.mem_used_gib));
    let ccd_temp_delta_c = mean_opt(samples.iter().filter_map(|s| s.ccd_temp_delta_c));
    let avg_gpu_util_pct = mean_opt(samples.iter().filter_map(|s| s.gpu_util_pct));

    let steady = steady_state_window_samples(samples);
    let steady_cpu_temp_c = mean_opt(steady.iter().filter_map(|s| s.cpu_temp_c));
    let steady_cpu_power_w = mean_opt(steady.iter().filter_map(|s| s.cpu_power_w));
    let steady_effective_clock_mhz =
        mean_opt(steady.iter().filter_map(|s| s.cpu_effective_clock_mhz));
    let steady_gpu_temp_c = mean_opt(steady.iter().filter_map(|s| s.gpu_temp_c));
    let steady_gpu_power_w = mean_opt(steady.iter().filter_map(|s| s.gpu_power_w));
    let steady_gpu_clock_mhz = mean_opt(steady.iter().filter_map(|s| s.gpu_clock_mhz));

    let (clock_stretch_ratio, clock_stretching_detected) =
        match (avg_cpu_clock_mhz, avg_effective_clock_mhz) {
            (Some(reported), Some(effective)) if reported > 1.0 => {
                let (ratio, detected) =
                    detect_clock_stretching(reported, effective, avg_cpu_util_pct);
                (Some(ratio), Some(detected))
            }
            _ => (None, None),
        };

    let sample_count = Some(samples.len().min(u32::MAX as usize) as u32);
    let source = if source.trim().is_empty() {
        None
    } else {
        Some(source.to_string())
    };

    Some(TelemetrySummary {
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
        avg_gpu_util_pct,
        steady_cpu_temp_c,
        steady_cpu_power_w,
        steady_effective_clock_mhz,
        steady_gpu_temp_c,
        steady_gpu_power_w,
        steady_gpu_clock_mhz,
    })
}

fn mean_opt(values: impl Iterator<Item = f64>) -> Option<f64> {
    let mut sum = 0.0_f64;
    let mut count = 0_usize;
    for v in values {
        if v.is_finite() {
            sum += v;
            count += 1;
        }
    }
    if count == 0 {
        None
    } else {
        Some(sum / count as f64)
    }
}

fn max_opt(values: impl Iterator<Item = f64>) -> Option<f64> {
    let mut best: Option<f64> = None;
    for v in values {
        if v.is_finite() {
            best = Some(match best {
                Some(cur) => cur.max(v),
                None => v,
            });
        }
    }
    best
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clock_stretching_detects_threshold_boundary_and_idle_guard() {
        // Normal high-load operation (ratio 0.98 >= 0.94)
        let (ratio, detected) = detect_clock_stretching(5000.0, 4900.0, Some(98.0));
        assert!((ratio - 0.98).abs() < 1e-9);
        assert!(!detected);

        // Exact boundary (ratio == 0.94 -> not stretched)
        let (ratio, detected) = detect_clock_stretching(5000.0, 4700.0, Some(95.0));
        assert!((ratio - 0.94).abs() < 1e-9);
        assert!(!detected);

        // Just below threshold under load (ratio 0.939 < 0.94 -> stretched)
        let (ratio, detected) = detect_clock_stretching(5000.0, 4695.0, Some(95.0));
        assert!((ratio - 0.939).abs() < 1e-9);
        assert!(detected);

        // Low utilization ignores ratio drop (C-state sleep, not clock stretching)
        let (ratio, detected) = detect_clock_stretching(5000.0, 3500.0, Some(18.0));
        assert!((ratio - 0.70).abs() < 1e-9);
        assert!(!detected);

        // Unknown utilization still evaluates ratio
        let (ratio, detected) = detect_clock_stretching(5000.0, 4500.0, None);
        assert!((ratio - 0.90).abs() < 1e-9);
        assert!(detected);

        // Invalid inputs never panic and return false
        assert_eq!(
            detect_clock_stretching(0.0, 4500.0, Some(100.0)),
            (0.0, false)
        );
        assert_eq!(
            detect_clock_stretching(f64::NAN, 4500.0, Some(100.0)),
            (0.0, false)
        );
        assert_eq!(
            detect_clock_stretching(5000.0, -10.0, Some(100.0)),
            (0.0, false)
        );
    }

    #[test]
    fn summarizes_telemetry_samples_accurately() {
        assert!(summarize_telemetry_samples(&[], "windows_pdh_cpu").is_none());

        let samples = vec![
            TelemetrySample {
                timestamp_utc: "2026-12-14T08:00:00Z".into(),
                elapsed_ms: 500,
                workload_id: Some("cpu.fp64_gemm_mt.v2".into()),
                cpu_util_pct: Some(96.0),
                cpu_clock_mhz: Some(5000.0),
                cpu_effective_clock_mhz: Some(4600.0),
                cpu_temp_c: Some(74.0),
                ccd_temp_delta_c: Some(3.0),
                cpu_power_w: Some(180.0),
                mem_used_gib: Some(16.0),
                gpu_temp_c: Some(45.0),
                gpu_power_w: Some(25.0),
                gpu_clock_mhz: Some(1500.0),
                gpu_mem_used_mib: Some(1024.0),
                gpu_fan_pct: Some(30.0),
                per_core_util_pct: vec![95.0, 97.0],
                per_core_clock_mhz: vec![5000.0, 5000.0],
                board_temp_c: Some(40.0),
                gpu_util_pct: None,
            },
            TelemetrySample {
                timestamp_utc: "2026-12-14T08:00:01Z".into(),
                elapsed_ms: 1000,
                workload_id: Some("cpu.fp64_gemm_mt.v2".into()),
                cpu_util_pct: Some(100.0),
                cpu_clock_mhz: Some(5200.0),
                cpu_effective_clock_mhz: Some(4700.0),
                cpu_temp_c: Some(82.0),
                ccd_temp_delta_c: Some(5.0),
                cpu_power_w: Some(200.0),
                mem_used_gib: Some(18.0),
                gpu_temp_c: Some(55.0),
                gpu_power_w: Some(35.0),
                gpu_clock_mhz: Some(1700.0),
                gpu_mem_used_mib: Some(2048.0),
                gpu_fan_pct: Some(40.0),
                per_core_util_pct: vec![100.0, 100.0],
                per_core_clock_mhz: vec![5200.0, 5200.0],
                board_temp_c: Some(44.0),
                gpu_util_pct: Some(12.0),
            },
        ];

        let summary =
            summarize_telemetry_samples(&samples, "windows_pdh_cpu").expect("summary present");
        assert!((summary.avg_cpu_util_pct.unwrap() - 98.0).abs() < 1e-9);
        assert!((summary.avg_cpu_clock_mhz.unwrap() - 5100.0).abs() < 1e-9);
        assert!((summary.avg_effective_clock_mhz.unwrap() - 4650.0).abs() < 1e-9);
        assert!((summary.avg_cpu_temp_c.unwrap() - 78.0).abs() < 1e-9);
        assert!((summary.peak_cpu_temp_c.unwrap() - 82.0).abs() < 1e-9);
        assert!((summary.avg_cpu_power_w.unwrap() - 190.0).abs() < 1e-9);
        assert!((summary.peak_cpu_power_w.unwrap() - 200.0).abs() < 1e-9);
        assert!((summary.avg_mem_used_gib.unwrap() - 17.0).abs() < 1e-9);
        assert!((summary.avg_gpu_temp_c.unwrap() - 50.0).abs() < 1e-9);
        assert!((summary.peak_gpu_temp_c.unwrap() - 55.0).abs() < 1e-9);
        assert!((summary.avg_gpu_power_w.unwrap() - 30.0).abs() < 1e-9);
        assert!((summary.peak_gpu_power_w.unwrap() - 35.0).abs() < 1e-9);
        assert!((summary.avg_gpu_clock_mhz.unwrap() - 1600.0).abs() < 1e-9);
        assert!((summary.peak_gpu_mem_used_mib.unwrap() - 2048.0).abs() < 1e-9);
        assert!((summary.avg_gpu_fan_pct.unwrap() - 35.0).abs() < 1e-9);
        assert!((summary.ccd_temp_delta_c.unwrap() - 4.0).abs() < 1e-9);
        assert!((summary.clock_stretch_ratio.unwrap() - (4650.0 / 5100.0)).abs() < 1e-9);
        assert_eq!(summary.clock_stretching_detected, Some(true));
        assert_eq!(summary.sample_count, Some(2));
        assert_eq!(summary.source.as_deref(), Some("windows_pdh_cpu"));
        assert!(summary.avg_board_temp_c.is_none());
        assert!(summary.peak_board_temp_c.is_none());
        assert!((summary.avg_gpu_util_pct.unwrap() - 12.0).abs() < 1e-9);
        // Only 2 samples -> steady-state fields remain None.
        assert!(summary.steady_cpu_temp_c.is_none());
        assert!(summary.steady_cpu_power_w.is_none());
        assert!(summary.steady_effective_clock_mhz.is_none());
    }

    #[test]
    fn computes_final_third_steady_state_telemetry_window() {
        // 6 samples from 0..=2500 ms: final 1/3 starts at elapsed_ms >= 1666 -> indices 4 & 5 (2000, 2500 ms).
        let samples: Vec<TelemetrySample> = (0..6)
            .map(|i| TelemetrySample {
                elapsed_ms: i * 500,
                cpu_temp_c: Some(60.0 + i as f64 * 7.0), // 60, 67, 74, 81, 88, 95 -> tail avg = 91.5
                cpu_power_w: Some(150.0 + i as f64 * 10.0), // 150..200 -> tail avg = 195.0
                cpu_effective_clock_mhz: Some(5200.0 - i as f64 * 60.0), // 5200..4900 -> tail avg = 4930.0
                gpu_temp_c: Some(50.0 + i as f64 * 4.0),                 // tail avg = 68.0
                gpu_power_w: Some(180.0 + i as f64 * 8.0),               // tail avg = 216.0
                gpu_clock_mhz: Some(2500.0 + i as f64 * 20.0),           // tail avg = 2590.0
                ..Default::default()
            })
            .collect();

        let tail = steady_state_window_samples(&samples);
        assert_eq!(tail.len(), 2);
        assert_eq!(tail[0].elapsed_ms, 2000);
        assert_eq!(tail[1].elapsed_ms, 2500);

        let summary = summarize_telemetry_samples(&samples, "windows_pdh_nvml+pawnio").unwrap();
        assert!((summary.steady_cpu_temp_c.unwrap() - 91.5).abs() < 1e-9);
        assert!((summary.steady_cpu_power_w.unwrap() - 195.0).abs() < 1e-9);
        assert!((summary.steady_effective_clock_mhz.unwrap() - 4930.0).abs() < 1e-9);
        assert!((summary.steady_gpu_temp_c.unwrap() - 68.0).abs() < 1e-9);
        assert!((summary.steady_gpu_power_w.unwrap() - 216.0).abs() < 1e-9);
        assert!((summary.steady_gpu_clock_mhz.unwrap() - 2590.0).abs() < 1e-9);
        assert!((summary.peak_cpu_temp_c.unwrap() - 95.0).abs() < 1e-9);

        // Flat elapsed_ms falls back to last floor(len / 3) samples.
        let flat: Vec<TelemetrySample> = (0..6)
            .map(|i| TelemetrySample {
                elapsed_ms: 0,
                cpu_temp_c: Some(70.0 + i as f64),
                ..Default::default()
            })
            .collect();
        let flat_tail = steady_state_window_samples(&flat);
        assert_eq!(flat_tail.len(), 2);
        assert_eq!(flat_tail[0].cpu_temp_c, Some(74.0));
        assert_eq!(flat_tail[1].cpu_temp_c, Some(75.0));
    }
}
