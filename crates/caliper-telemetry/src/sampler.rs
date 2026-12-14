//! Background 500 ms CPU telemetry sampler and Pre-Flight idle load checker.

use crate::pdh_cpu::PdhCpuCollector;
use caliper_core::{
    ActiveTelemetryWindow, PREFLIGHT_IDLE_CPU_WARN_PCT, TelemetryProvider, TelemetrySample,
    TelemetrySummary, WorkloadTelemetryCapture, summarize_telemetry_samples,
};
use std::sync::mpsc;
use std::sync::{Arc, Condvar, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

/// Default live telemetry sampling interval (500 ms).
pub const DEFAULT_SAMPLE_INTERVAL_MS: u64 = 500;

/// Default Pre-Flight idle CPU measurement window (500 ms).
pub const DEFAULT_PREFLIGHT_DURATION_MS: u64 = 500;

/// Telemetry source identifier recorded in `TelemetrySummary.source`.
pub const PDH_TELEMETRY_SOURCE: &str = "windows_pdh_cpu";

/// Samples total system CPU utilization over `duration_ms` (minimum 100 ms).
/// Returns `None` on non-Windows hosts or when PDH counters are unavailable.
pub fn sample_idle_cpu_util_pct(duration_ms: u64) -> Option<f64> {
    let mut collector = PdhCpuCollector::open()?;
    thread::sleep(Duration::from_millis(duration_ms.max(100)));
    collector.collect_snapshot().cpu_util_pct
}

/// Captures a short live telemetry probe over `total_duration_ms` at `step_ms` intervals.
/// Useful for CLI diagnostics (`caliper-cli telemetry`).
pub fn probe_live_cpu_telemetry(
    total_duration_ms: u64,
    step_ms: u64,
) -> (Vec<TelemetrySample>, Option<TelemetrySummary>) {
    let Some(mut collector) = PdhCpuCollector::open() else {
        return (Vec::new(), None);
    };
    let step = Duration::from_millis(step_ms.clamp(100, 2000));
    let target = Duration::from_millis(total_duration_ms.max(step.as_millis() as u64));
    let start = Instant::now();
    let mut samples = Vec::new();

    while start.elapsed() < target || samples.is_empty() {
        let remaining = target.saturating_sub(start.elapsed());
        let wait = if samples.is_empty() {
            step
        } else {
            remaining.min(step)
        };
        if wait.is_zero() {
            break;
        }
        thread::sleep(wait);
        let elapsed_ms = start.elapsed().as_millis() as u64;
        let sample = collector.collect_snapshot().into_sample(None, elapsed_ms);
        samples.push(sample);
    }

    let summary = summarize_telemetry_samples(&samples, PDH_TELEMETRY_SOURCE);
    (samples, summary)
}

/// Live Windows PDH/PCW CPU telemetry provider implementing `caliper_core::TelemetryProvider`.
#[derive(Debug, Clone)]
pub struct CpuTelemetryProvider {
    sample_interval: Duration,
    preflight_duration: Duration,
}

impl Default for CpuTelemetryProvider {
    fn default() -> Self {
        Self::new()
    }
}

impl CpuTelemetryProvider {
    pub fn new() -> Self {
        Self {
            sample_interval: Duration::from_millis(DEFAULT_SAMPLE_INTERVAL_MS),
            preflight_duration: Duration::from_millis(DEFAULT_PREFLIGHT_DURATION_MS),
        }
    }

    pub fn with_interval(sample_interval: Duration) -> Self {
        let clamped = sample_interval.max(Duration::from_millis(100));
        Self {
            sample_interval: clamped,
            preflight_duration: Duration::from_millis(DEFAULT_PREFLIGHT_DURATION_MS),
        }
    }

    pub fn with_preflight_duration(mut self, duration: Duration) -> Self {
        self.preflight_duration = duration;
        self
    }

    pub fn sample_interval(&self) -> Duration {
        self.sample_interval
    }
}

impl TelemetryProvider for CpuTelemetryProvider {
    fn preflight_check(&self) -> Vec<String> {
        let duration_ms = self.preflight_duration.as_millis() as u64;
        if duration_ms == 0 {
            return Vec::new();
        }
        if let Some(util) = sample_idle_cpu_util_pct(duration_ms)
            && util > PREFLIGHT_IDLE_CPU_WARN_PCT
        {
            return vec![format!(
                "Pre-flight idle CPU utilization is {util:.1}% (> {PREFLIGHT_IDLE_CPU_WARN_PCT:.0}%) — close background apps for best repeatability."
            )];
        }
        Vec::new()
    }

    fn start_window(&self, workload_id: &str) -> Option<Box<dyn ActiveTelemetryWindow>> {
        let interval = self.sample_interval;
        let wid = workload_id.to_string();
        let stop_signal = Arc::new((Mutex::new(false), Condvar::new()));
        let worker_signal = Arc::clone(&stop_signal);
        let (ready_tx, ready_rx) = mpsc::sync_channel::<bool>(1);

        let handle = thread::Builder::new()
            .name("caliper-pdh-sampler".into())
            .spawn(move || run_sampler_loop(wid, interval, worker_signal, ready_tx))
            .ok()?;

        match ready_rx.recv() {
            Ok(true) => Some(Box::new(CpuTelemetryWindow {
                stop_signal,
                handle: Some(handle),
            })),
            _ => {
                let _ = handle.join();
                None
            }
        }
    }
}

fn run_sampler_loop(
    workload_id: String,
    interval: Duration,
    stop_signal: Arc<(Mutex<bool>, Condvar)>,
    ready_tx: mpsc::SyncSender<bool>,
) -> Vec<TelemetrySample> {
    let Some(mut collector) = PdhCpuCollector::open() else {
        let _ = ready_tx.send(false);
        return Vec::new();
    };
    let _ = ready_tx.send(true);

    let window_start = Instant::now();
    let mut samples = Vec::new();
    let (lock, cvar) = &*stop_signal;

    loop {
        let stopped = {
            let guard = lock.lock().unwrap_or_else(|e| e.into_inner());
            if *guard {
                true
            } else {
                let (guard, _) = cvar
                    .wait_timeout(guard, interval)
                    .unwrap_or_else(|e| e.into_inner());
                *guard
            }
        };

        if stopped {
            // Ensure short workloads (< sample_interval) still capture one delta sample.
            if samples.is_empty() && window_start.elapsed() >= Duration::from_millis(50) {
                let elapsed_ms = window_start.elapsed().as_millis() as u64;
                samples.push(
                    collector
                        .collect_snapshot()
                        .into_sample(Some(&workload_id), elapsed_ms),
                );
            }
            break;
        }

        let elapsed_ms = window_start.elapsed().as_millis() as u64;
        samples.push(
            collector
                .collect_snapshot()
                .into_sample(Some(&workload_id), elapsed_ms),
        );
    }

    samples
}

struct CpuTelemetryWindow {
    stop_signal: Arc<(Mutex<bool>, Condvar)>,
    handle: Option<JoinHandle<Vec<TelemetrySample>>>,
}

impl CpuTelemetryWindow {
    fn signal_and_join(&mut self) -> Vec<TelemetrySample> {
        let (lock, cvar) = &*self.stop_signal;
        {
            let mut stopped = lock.lock().unwrap_or_else(|e| e.into_inner());
            *stopped = true;
            cvar.notify_all();
        }
        self.handle
            .take()
            .and_then(|h| h.join().ok())
            .unwrap_or_default()
    }
}

impl ActiveTelemetryWindow for CpuTelemetryWindow {
    fn stop(mut self: Box<Self>) -> WorkloadTelemetryCapture {
        let samples = self.signal_and_join();
        let summary = summarize_telemetry_samples(&samples, PDH_TELEMETRY_SOURCE);
        WorkloadTelemetryCapture {
            summary,
            samples,
            warnings: Vec::new(),
        }
    }
}

impl Drop for CpuTelemetryWindow {
    fn drop(&mut self) {
        if self.handle.is_some() {
            let _ = self.signal_and_join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(target_os = "windows")]
    #[test]
    fn cpu_telemetry_provider_samples_and_stops_cleanly() {
        let provider = CpuTelemetryProvider::with_interval(Duration::from_millis(150));
        let Some(window) = provider.start_window("test.pdh_window.v1") else {
            return;
        };
        thread::sleep(Duration::from_millis(400));
        let capture = window.stop();
        assert!(!capture.samples.is_empty());
        assert!(capture.samples.iter().all(|s| {
            s.workload_id.as_deref() == Some("test.pdh_window.v1") && !s.timestamp_utc.is_empty()
        }));
        let summary = capture.summary.expect("summary generated");
        assert_eq!(summary.source.as_deref(), Some(PDH_TELEMETRY_SOURCE));
        assert!(summary.sample_count.unwrap_or(0) >= 1);
        assert!(summary.avg_mem_used_gib.unwrap_or(0.0) > 0.1);
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn sample_idle_cpu_and_probe_return_valid_readings() {
        let util = sample_idle_cpu_util_pct(150);
        if let Some(v) = util {
            assert!((0.0..=100.0).contains(&v));
        }

        let (samples, summary) = probe_live_cpu_telemetry(300, 150);
        assert!(!samples.is_empty());
        assert!(summary.is_some());
    }
}
