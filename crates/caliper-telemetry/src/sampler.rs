//! Background 500 ms CPU + GPU live telemetry samplers and Pre-Flight idle load checker.

use crate::gpu_dxgi_adl::GpuTelemetryCollector;
use crate::gpu_nvml::{GpuSensorSnapshot, NVML_BACKEND_NAME};
use crate::pdh_cpu::{CpuSensorSnapshot, PdhCpuCollector, utc_now_rfc3339};
use crate::privileged_sensors::{PrivilegedSensorCollector, PrivilegedSensorSnapshot};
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

/// Telemetry source identifier recorded in `TelemetrySummary.source` for CPU-only PDH runs.
pub const PDH_TELEMETRY_SOURCE: &str = "windows_pdh_cpu";

/// Telemetry source identifier when Windows PDH CPU and NVIDIA NVML GPU are both active.
pub const PDH_NVML_TELEMETRY_SOURCE: &str = "windows_pdh_nvml";

/// Telemetry source identifier when Windows PDH CPU and AMD ADL GPU are both active.
pub const PDH_ADL_TELEMETRY_SOURCE: &str = "windows_pdh_adl";

/// Telemetry source identifier when Windows PDH CPU and cross-vendor Windows GPU (DXGI/PDH) are active.
pub const PDH_GPU_TELEMETRY_SOURCE: &str = "windows_pdh_gpu";

/// Result of a live diagnostic probe (`caliper-cli telemetry`).
#[derive(Debug, Clone, Default)]
pub struct LiveTelemetryProbe {
    pub samples: Vec<TelemetrySample>,
    pub summary: Option<TelemetrySummary>,
    pub gpu_adapter: Option<String>,
    pub gpu_backend: Option<String>,
    pub privileged_source: Option<String>,
    pub avg_gpu_util_pct: Option<f64>,
}

/// Resolves the canonical `TelemetrySummary.source` identifier from active CPU/GPU backends.
pub fn telemetry_source_label(has_cpu: bool, gpu_backend: Option<&str>) -> &'static str {
    match (has_cpu, gpu_backend) {
        (true, Some(NVML_BACKEND_NAME)) => PDH_NVML_TELEMETRY_SOURCE,
        (true, Some("adl")) => PDH_ADL_TELEMETRY_SOURCE,
        (true, Some(_)) => PDH_GPU_TELEMETRY_SOURCE,
        (true, None) => PDH_TELEMETRY_SOURCE,
        (false, Some(NVML_BACKEND_NAME)) => NVML_BACKEND_NAME,
        (false, Some("adl")) => "adl",
        (false, Some(_)) => "windows_gpu",
        (false, None) => "none",
    }
}

/// Resolves the `TelemetrySummary.source` identifier including an optional elevated/shared-memory
/// sensor backend suffix (e.g. `windows_pdh_nvml+hwinfo_shm` or `windows_pdh_nvml+acpi_wmi`).
pub fn telemetry_source_label_with_privileged(
    has_cpu: bool,
    gpu_backend: Option<&str>,
    privileged_source: Option<&str>,
) -> String {
    let base = telemetry_source_label(has_cpu, gpu_backend);
    match privileged_source {
        Some(ps) if !ps.is_empty() => {
            if base == "none" {
                ps.to_string()
            } else {
                format!("{base}+{ps}")
            }
        }
        _ => base.to_string(),
    }
}

/// Overlays readings from an elevated or shared-memory sensor snapshot onto `sample`.
///
/// Dedicated sensor providers (HWiNFO Shared Memory, LibreHardwareMonitor) override generic
/// PDH thermal stubs for CPU/motherboard channels while preserving native NVML/ADL GPU metrics.
pub(crate) fn merge_privileged_snapshot(
    sample: &mut TelemetrySample,
    priv_snap: &PrivilegedSensorSnapshot,
) {
    let prefer_cpu = priv_snap.prefers_over_generic_cpu_thermal();

    if let Some(t) = priv_snap.cpu_temp_c
        && (prefer_cpu || sample.cpu_temp_c.is_none())
    {
        sample.cpu_temp_c = Some(t);
    }
    if let Some(d) = priv_snap.cpu_ccd_delta_c
        && (prefer_cpu || sample.ccd_temp_delta_c.is_none())
    {
        sample.ccd_temp_delta_c = Some(d);
    }
    if let Some(w) = priv_snap.cpu_power_w
        && (prefer_cpu || sample.cpu_power_w.is_none())
    {
        sample.cpu_power_w = Some(w);
    }
    if let Some(clk) = priv_snap.cpu_effective_clock_mhz
        && (prefer_cpu || sample.cpu_effective_clock_mhz.is_none())
    {
        sample.cpu_effective_clock_mhz = Some(clk);
    }
    if let Some(clk) = priv_snap.cpu_clock_mhz
        && sample.cpu_clock_mhz.is_none()
    {
        sample.cpu_clock_mhz = Some(clk);
    }
    if let Some(t) = priv_snap.board_temp_c
        && (prefer_cpu || sample.board_temp_c.is_none())
    {
        sample.board_temp_c = Some(t);
    }
    if sample.gpu_temp_c.is_none() {
        sample.gpu_temp_c = priv_snap.gpu_temp_c;
    }
    if sample.gpu_power_w.is_none() {
        sample.gpu_power_w = priv_snap.gpu_power_w;
    }
    if sample.gpu_clock_mhz.is_none() {
        sample.gpu_clock_mhz = priv_snap.gpu_clock_mhz;
    }
    if sample.gpu_util_pct.is_none() {
        sample.gpu_util_pct = priv_snap.gpu_util_pct;
    }
    if sample.gpu_fan_pct.is_none() {
        sample.gpu_fan_pct = priv_snap.gpu_fan_pct;
    }
}

/// Merges optional CPU and GPU instantaneous snapshots into a single `TelemetrySample`.
pub(crate) fn merge_sensor_snapshots(
    cpu: Option<CpuSensorSnapshot>,
    gpu: Option<&GpuSensorSnapshot>,
    workload_id: Option<&str>,
    elapsed_ms: u64,
) -> TelemetrySample {
    let mut sample = match cpu {
        Some(c) => c.into_sample(workload_id, elapsed_ms),
        None => TelemetrySample {
            timestamp_utc: utc_now_rfc3339(),
            elapsed_ms,
            workload_id: workload_id.map(ToString::to_string),
            ..Default::default()
        },
    };
    if let Some(g) = gpu {
        sample.gpu_temp_c = g.gpu_temp_c;
        sample.gpu_power_w = g.gpu_power_w;
        sample.gpu_clock_mhz = g.gpu_clock_mhz;
        sample.gpu_mem_used_mib = g.gpu_mem_used_mib;
        sample.gpu_fan_pct = g.gpu_fan_pct;
        sample.gpu_util_pct = g.gpu_util_pct.filter(|u| u.is_finite());
    }
    sample
}

/// Samples total system CPU utilization over `duration_ms` (minimum 100 ms).
/// Returns `None` on non-Windows hosts or when PDH counters are unavailable.
pub fn sample_idle_cpu_util_pct(duration_ms: u64) -> Option<f64> {
    let mut collector = PdhCpuCollector::open()?;
    thread::sleep(Duration::from_millis(duration_ms.max(100)));
    collector.collect_snapshot().cpu_util_pct
}

/// Captures a short live CPU-only telemetry probe over `total_duration_ms` at `step_ms` intervals.
/// Kept for backward compatibility; prefer `probe_live_telemetry` for unified CPU + GPU probes.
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

/// Captures a unified live CPU + GPU telemetry probe over `total_duration_ms` at `step_ms` intervals.
pub fn probe_live_telemetry(
    total_duration_ms: u64,
    step_ms: u64,
    gpu_filter: Option<&str>,
) -> LiveTelemetryProbe {
    let mut cpu = PdhCpuCollector::open();
    let mut gpu = GpuTelemetryCollector::open(gpu_filter);
    let mut privileged = PrivilegedSensorCollector::open();
    if cpu.is_none() && gpu.is_none() && privileged.is_none() {
        return LiveTelemetryProbe::default();
    }

    let gpu_adapter = gpu.as_ref().map(|g| g.adapter_name().to_string());
    let mut observed_gpu_backend: Option<&'static str> = gpu.as_ref().map(|g| g.backend_name());
    let mut observed_priv_source: Option<&'static str> = None;

    let step = Duration::from_millis(step_ms.clamp(100, 2000));
    let target = Duration::from_millis(total_duration_ms.max(step.as_millis() as u64));
    let start = Instant::now();
    let mut samples = Vec::new();
    let mut util_sum = 0.0_f64;
    let mut util_count = 0_usize;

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
        let cpu_snap = cpu.as_mut().map(PdhCpuCollector::collect_snapshot);
        let gpu_snap = gpu.as_mut().map(GpuTelemetryCollector::collect_snapshot);
        if let Some(ref g) = gpu_snap {
            observed_gpu_backend = Some(g.backend);
        }
        let mut sample = merge_sensor_snapshots(cpu_snap, gpu_snap.as_ref(), None, elapsed_ms);
        if let Some(priv_snap) = privileged
            .as_mut()
            .and_then(PrivilegedSensorCollector::collect_snapshot)
        {
            if observed_priv_source.is_none() {
                observed_priv_source = priv_snap.source;
            }
            merge_privileged_snapshot(&mut sample, &priv_snap);
        }
        if let Some(u) = sample.gpu_util_pct
            && u.is_finite()
        {
            util_sum += u;
            util_count += 1;
        }
        samples.push(sample);
    }

    let source = telemetry_source_label_with_privileged(
        cpu.is_some(),
        observed_gpu_backend,
        observed_priv_source,
    );
    let summary = summarize_telemetry_samples(&samples, &source);
    let avg_gpu_util_pct = (util_count > 0).then(|| util_sum / util_count as f64);

    LiveTelemetryProbe {
        samples,
        summary,
        gpu_adapter,
        gpu_backend: observed_gpu_backend.map(ToString::to_string),
        privileged_source: observed_priv_source.map(ToString::to_string),
        avg_gpu_util_pct,
    }
}

/// Live Windows PDH/PCW CPU-only telemetry provider (preserved for backward compatibility).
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
        run_preflight_idle_check(self.preflight_duration)
    }

    fn start_window(&self, workload_id: &str) -> Option<Box<dyn ActiveTelemetryWindow>> {
        start_sampler_window(workload_id, self.sample_interval, false, None, None)
    }
}

/// Callback invoked with every live sample as soon as it is captured (e.g. to stream readings to
/// a real-time dashboard). Runs on the sampler thread, so it must be cheap and non-blocking.
pub type LiveSampleSink = Arc<dyn Fn(&TelemetrySample) + Send + Sync>;

/// Unified live CPU + GPU telemetry provider (500 ms default cadence) implementing
/// `caliper_core::TelemetryProvider`.
#[derive(Clone)]
pub struct LiveTelemetryProvider {
    sample_interval: Duration,
    preflight_duration: Duration,
    gpu_filter: Option<String>,
    live_sink: Option<LiveSampleSink>,
}

impl std::fmt::Debug for LiveTelemetryProvider {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LiveTelemetryProvider")
            .field("sample_interval", &self.sample_interval)
            .field("preflight_duration", &self.preflight_duration)
            .field("gpu_filter", &self.gpu_filter)
            .field("live_sink", &self.live_sink.is_some())
            .finish()
    }
}

impl Default for LiveTelemetryProvider {
    fn default() -> Self {
        Self::new()
    }
}

impl LiveTelemetryProvider {
    pub fn new() -> Self {
        Self {
            sample_interval: Duration::from_millis(DEFAULT_SAMPLE_INTERVAL_MS),
            preflight_duration: Duration::from_millis(DEFAULT_PREFLIGHT_DURATION_MS),
            gpu_filter: None,
            live_sink: None,
        }
    }

    /// Streams every captured sample to `sink` in addition to the per-workload capture.
    pub fn with_live_sink(mut self, sink: LiveSampleSink) -> Self {
        self.live_sink = Some(sink);
        self
    }

    pub fn with_gpu_filter(mut self, gpu_filter: Option<String>) -> Self {
        self.gpu_filter = gpu_filter
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());
        self
    }

    pub fn with_interval(mut self, sample_interval: Duration) -> Self {
        self.sample_interval = sample_interval.max(Duration::from_millis(100));
        self
    }

    pub fn with_preflight_duration(mut self, duration: Duration) -> Self {
        self.preflight_duration = duration;
        self
    }

    pub fn sample_interval(&self) -> Duration {
        self.sample_interval
    }

    pub fn gpu_filter(&self) -> Option<&str> {
        self.gpu_filter.as_deref()
    }
}

impl TelemetryProvider for LiveTelemetryProvider {
    fn preflight_check(&self) -> Vec<String> {
        run_preflight_idle_check(self.preflight_duration)
    }

    fn start_window(&self, workload_id: &str) -> Option<Box<dyn ActiveTelemetryWindow>> {
        start_sampler_window(
            workload_id,
            self.sample_interval,
            true,
            self.gpu_filter.clone(),
            self.live_sink.clone(),
        )
    }
}

fn run_preflight_idle_check(preflight_duration: Duration) -> Vec<String> {
    let duration_ms = preflight_duration.as_millis() as u64;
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

struct SamplerResult {
    samples: Vec<TelemetrySample>,
    source: String,
}

fn start_sampler_window(
    workload_id: &str,
    interval: Duration,
    enable_gpu: bool,
    gpu_filter: Option<String>,
    live_sink: Option<LiveSampleSink>,
) -> Option<Box<dyn ActiveTelemetryWindow>> {
    let wid = workload_id.to_string();
    let stop_signal = Arc::new((Mutex::new(false), Condvar::new()));
    let worker_signal = Arc::clone(&stop_signal);
    let (ready_tx, ready_rx) = mpsc::sync_channel::<bool>(1);

    let thread_name = if enable_gpu {
        "caliper-live-sampler"
    } else {
        "caliper-pdh-sampler"
    };

    let handle = thread::Builder::new()
        .name(thread_name.into())
        .spawn(move || {
            run_sampler_loop(
                wid,
                interval,
                enable_gpu,
                gpu_filter,
                live_sink,
                worker_signal,
                ready_tx,
            )
        })
        .ok()?;

    match ready_rx.recv() {
        Ok(true) => Some(Box::new(SamplerWindow {
            stop_signal,
            handle: Some(handle),
        })),
        _ => {
            let _ = handle.join();
            None
        }
    }
}

fn run_sampler_loop(
    workload_id: String,
    interval: Duration,
    enable_gpu: bool,
    gpu_filter: Option<String>,
    live_sink: Option<LiveSampleSink>,
    stop_signal: Arc<(Mutex<bool>, Condvar)>,
    ready_tx: mpsc::SyncSender<bool>,
) -> SamplerResult {
    let mut cpu = PdhCpuCollector::open();
    let mut gpu = if enable_gpu {
        GpuTelemetryCollector::open(gpu_filter.as_deref())
    } else {
        None
    };
    let mut privileged = if enable_gpu {
        PrivilegedSensorCollector::open()
    } else {
        None
    };

    if cpu.is_none() && gpu.is_none() && privileged.is_none() {
        let _ = ready_tx.send(false);
        return SamplerResult {
            samples: Vec::new(),
            source: "none".to_string(),
        };
    }
    let _ = ready_tx.send(true);

    let mut observed_gpu_backend: Option<&'static str> = gpu.as_ref().map(|g| g.backend_name());
    let mut observed_priv_source: Option<&'static str> = None;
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
            // Ensure short workloads (< sample_interval) still capture one sample.
            if samples.is_empty() {
                let elapsed = window_start.elapsed();
                let allow_cpu = elapsed >= Duration::from_millis(50);
                if allow_cpu || gpu.is_some() || privileged.is_some() {
                    let cpu_snap = if allow_cpu {
                        cpu.as_mut().map(PdhCpuCollector::collect_snapshot)
                    } else {
                        None
                    };
                    let gpu_snap = gpu.as_mut().map(GpuTelemetryCollector::collect_snapshot);
                    if let Some(ref g) = gpu_snap {
                        observed_gpu_backend = Some(g.backend);
                    }
                    let mut sample = merge_sensor_snapshots(
                        cpu_snap,
                        gpu_snap.as_ref(),
                        Some(&workload_id),
                        elapsed.as_millis() as u64,
                    );
                    if let Some(priv_snap) = privileged
                        .as_mut()
                        .and_then(PrivilegedSensorCollector::collect_snapshot)
                    {
                        if observed_priv_source.is_none() {
                            observed_priv_source = priv_snap.source;
                        }
                        merge_privileged_snapshot(&mut sample, &priv_snap);
                    }
                    samples.push(sample);
                }
            }
            break;
        }

        let elapsed_ms = window_start.elapsed().as_millis() as u64;
        let cpu_snap = cpu.as_mut().map(PdhCpuCollector::collect_snapshot);
        let gpu_snap = gpu.as_mut().map(GpuTelemetryCollector::collect_snapshot);
        if let Some(ref g) = gpu_snap {
            observed_gpu_backend = Some(g.backend);
        }
        let mut sample =
            merge_sensor_snapshots(cpu_snap, gpu_snap.as_ref(), Some(&workload_id), elapsed_ms);
        if let Some(priv_snap) = privileged
            .as_mut()
            .and_then(PrivilegedSensorCollector::collect_snapshot)
        {
            if observed_priv_source.is_none() {
                observed_priv_source = priv_snap.source;
            }
            merge_privileged_snapshot(&mut sample, &priv_snap);
        }
        if let Some(ref sink) = live_sink {
            sink(&sample);
        }
        samples.push(sample);
    }

    let source = telemetry_source_label_with_privileged(
        cpu.is_some(),
        observed_gpu_backend,
        observed_priv_source,
    );
    SamplerResult { samples, source }
}

struct SamplerWindow {
    stop_signal: Arc<(Mutex<bool>, Condvar)>,
    handle: Option<JoinHandle<SamplerResult>>,
}

impl SamplerWindow {
    fn signal_and_join(&mut self) -> SamplerResult {
        let (lock, cvar) = &*self.stop_signal;
        {
            let mut stopped = lock.lock().unwrap_or_else(|e| e.into_inner());
            *stopped = true;
            cvar.notify_all();
        }
        self.handle
            .take()
            .and_then(|h| h.join().ok())
            .unwrap_or(SamplerResult {
                samples: Vec::new(),
                source: "none".to_string(),
            })
    }
}

impl ActiveTelemetryWindow for SamplerWindow {
    fn stop(mut self: Box<Self>) -> WorkloadTelemetryCapture {
        let res = self.signal_and_join();
        let summary = summarize_telemetry_samples(&res.samples, &res.source);
        WorkloadTelemetryCapture {
            summary,
            samples: res.samples,
            warnings: Vec::new(),
        }
    }
}

impl Drop for SamplerWindow {
    fn drop(&mut self) {
        if self.handle.is_some() {
            let _ = self.signal_and_join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use caliper_core::{
        MetricUnit, SampleStats, ScoreDirection, Subsystem, VerificationStatus, WorkloadResult,
    };
    use std::collections::BTreeMap;

    #[test]
    fn resolves_telemetry_source_labels_for_all_backend_combinations() {
        assert_eq!(
            telemetry_source_label(true, Some("nvml")),
            "windows_pdh_nvml"
        );
        assert_eq!(telemetry_source_label(true, Some("adl")), "windows_pdh_adl");
        assert_eq!(
            telemetry_source_label(true, Some("dxgi_pdh")),
            "windows_pdh_gpu"
        );
        assert_eq!(telemetry_source_label(true, None), "windows_pdh_cpu");
        assert_eq!(telemetry_source_label(false, Some("nvml")), "nvml");
        assert_eq!(
            telemetry_source_label(false, Some("dxgi_pdh")),
            "windows_gpu"
        );
        assert_eq!(telemetry_source_label(false, None), "none");
        assert_eq!(
            telemetry_source_label_with_privileged(true, Some("nvml"), Some("hwinfo_shm")),
            "windows_pdh_nvml+hwinfo_shm"
        );
        assert_eq!(
            telemetry_source_label_with_privileged(true, None, Some("acpi_wmi")),
            "windows_pdh_cpu+acpi_wmi"
        );
        assert_eq!(
            telemetry_source_label_with_privileged(false, None, Some("hwinfo_shm")),
            "hwinfo_shm"
        );
        assert_eq!(
            telemetry_source_label_with_privileged(true, Some("nvml"), None),
            "windows_pdh_nvml"
        );
    }

    #[test]
    fn privileged_snapshot_merges_cpu_and_board_thermals_without_clobbering_nvml() {
        let mut sample = TelemetrySample {
            cpu_temp_c: Some(27.8), // generic ACPI dummy stub
            gpu_temp_c: Some(65.0),
            gpu_power_w: Some(210.0),
            ..Default::default()
        };
        let hwinfo = PrivilegedSensorSnapshot {
            source: Some(crate::privileged_sensors::HWINFO_SHM_SOURCE),
            cpu_temp_c: Some(74.2),
            cpu_ccd_delta_c: Some(3.1),
            cpu_power_w: Some(158.0),
            board_temp_c: Some(41.5),
            gpu_temp_c: Some(67.0), // NVML already set -> must be preserved
            gpu_util_pct: Some(99.0),
            ..Default::default()
        };
        merge_privileged_snapshot(&mut sample, &hwinfo);
        assert!((sample.cpu_temp_c.unwrap() - 74.2).abs() < 1e-6);
        assert!((sample.ccd_temp_delta_c.unwrap() - 3.1).abs() < 1e-6);
        assert!((sample.cpu_power_w.unwrap() - 158.0).abs() < 1e-6);
        assert!((sample.board_temp_c.unwrap() - 41.5).abs() < 1e-6);
        assert!((sample.gpu_temp_c.unwrap() - 65.0).abs() < 1e-6);
        assert!((sample.gpu_util_pct.unwrap() - 99.0).abs() < 1e-6);
    }

    #[test]
    fn merges_cpu_and_gpu_snapshots_and_computes_gpu_perf_per_watt() {
        let cpu1 = CpuSensorSnapshot {
            cpu_util_pct: Some(25.0),
            cpu_clock_mhz: Some(4800.0),
            mem_used_gib: Some(18.0),
            ..Default::default()
        };
        let gpu1 = GpuSensorSnapshot {
            adapter_name: "NVIDIA GeForce RTX 5070".into(),
            backend: NVML_BACKEND_NAME,
            gpu_temp_c: Some(64.0),
            gpu_power_w: Some(200.0),
            gpu_clock_mhz: Some(2750.0),
            gpu_mem_used_mib: Some(4096.0),
            gpu_fan_pct: Some(45.0),
            gpu_util_pct: Some(98.0),
        };
        let gpu2 = GpuSensorSnapshot {
            adapter_name: "NVIDIA GeForce RTX 5070".into(),
            backend: NVML_BACKEND_NAME,
            gpu_temp_c: Some(70.0),
            gpu_power_w: Some(250.0),
            gpu_clock_mhz: Some(2850.0),
            gpu_mem_used_mib: Some(4608.0),
            gpu_fan_pct: Some(55.0),
            gpu_util_pct: Some(100.0),
        };

        let samples = vec![
            merge_sensor_snapshots(
                Some(cpu1.clone()),
                Some(&gpu1),
                Some("gpu.fp32_compute.v1"),
                500,
            ),
            merge_sensor_snapshots(Some(cpu1), Some(&gpu2), Some("gpu.fp32_compute.v1"), 1000),
        ];

        let summary = summarize_telemetry_samples(&samples, PDH_NVML_TELEMETRY_SOURCE)
            .expect("summary present");
        assert_eq!(summary.source.as_deref(), Some("windows_pdh_nvml"));
        assert!((summary.avg_gpu_temp_c.unwrap() - 67.0).abs() < 1e-9);
        assert!((summary.peak_gpu_temp_c.unwrap() - 70.0).abs() < 1e-9);
        assert!((summary.avg_gpu_power_w.unwrap() - 225.0).abs() < 1e-9);
        assert!((summary.peak_gpu_power_w.unwrap() - 250.0).abs() < 1e-9);
        assert!((summary.avg_gpu_clock_mhz.unwrap() - 2800.0).abs() < 1e-9);
        assert!((summary.peak_gpu_mem_used_mib.unwrap() - 4608.0).abs() < 1e-9);
        assert!((summary.avg_gpu_fan_pct.unwrap() - 50.0).abs() < 1e-9);
        assert!((summary.avg_gpu_util_pct.unwrap() - 99.0).abs() < 1e-9);
        assert!(summary.avg_board_temp_c.is_none(), "no native board sensor");

        let result = WorkloadResult {
            workload_id: "gpu.fp32_compute.v1".into(),
            display_name: "GPU FP32 Shader Compute (FMA)".into(),
            subsystem: Subsystem::Gpu,
            unit: MetricUnit::Gflops,
            direction: ScoreDirection::HigherIsBetter,
            samples: vec![30_000.0],
            summary: SampleStats {
                count: 1,
                mean: 30_000.0,
                median: 30_000.0,
                trimmed_mean: 30_000.0,
                min: 30_000.0,
                max: 30_000.0,
                std_dev: 0.0,
                cv_percent: 0.0,
                p95: 30_000.0,
            },
            normalized_score: 2250.0,
            duration_ms: 1000,
            verification: VerificationStatus::Passed {
                checksum: "ok".into(),
            },
            started_at_utc: None,
            ended_at_utc: None,
            telemetry: Some(summary),
            series_points: Vec::new(),
            attributes: BTreeMap::new(),
            extra_metrics: BTreeMap::new(),
        };

        // 2250.0 normalized pts / 225.0 W = 10.0 pts/W
        let ppw = result.perf_per_watt().expect("perf_per_watt present");
        assert!((ppw - 10.0).abs() < 1e-9);
    }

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
    fn live_sink_receives_every_streamed_sample() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let count = Arc::new(AtomicUsize::new(0));
        let sink_count = Arc::clone(&count);
        let provider = LiveTelemetryProvider::new()
            .with_interval(Duration::from_millis(100))
            .with_preflight_duration(Duration::ZERO)
            .with_live_sink(Arc::new(move |s: &TelemetrySample| {
                assert_eq!(s.workload_id.as_deref(), Some("test.sink.v1"));
                sink_count.fetch_add(1, Ordering::Relaxed);
            }));
        assert!(format!("{provider:?}").contains("live_sink: true"));
        let Some(window) = provider.start_window("test.sink.v1") else {
            return;
        };
        thread::sleep(Duration::from_millis(450));
        let capture = window.stop();
        let streamed = count.load(Ordering::Relaxed);
        assert!(streamed >= 1);
        assert!(capture.samples.len() >= streamed);
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn live_telemetry_provider_and_probe_merge_cpu_and_gpu_cleanly() {
        let provider = LiveTelemetryProvider::new()
            .with_interval(Duration::from_millis(150))
            .with_preflight_duration(Duration::ZERO);
        let Some(window) = provider.start_window("test.live_window.v1") else {
            return;
        };
        thread::sleep(Duration::from_millis(350));
        let capture = window.stop();
        assert!(!capture.samples.is_empty());
        let summary = capture.summary.expect("live summary generated");
        assert!(summary.sample_count.unwrap_or(0) >= 1);
        assert!(summary.avg_mem_used_gib.unwrap_or(0.0) > 0.1);

        let probe = probe_live_telemetry(300, 150, None);
        assert!(!probe.samples.is_empty());
        assert!(probe.summary.is_some());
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
