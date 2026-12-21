pub mod correlate;
pub mod elevation;
pub mod gpu_dxgi_adl;
pub mod gpu_nvml;
pub mod import_argus;
pub mod import_hwinfo;
pub mod pawnio_sensors;
pub mod pdh_cpu;
pub mod privileged_sensors;
pub mod sampler;
mod win_fingerprint;

pub use correlate::{
    CorrelateOptions, CorrelateReport, DEFAULT_WINDOW_TOLERANCE_MS, WorkloadCorrelationSummary,
    batch_time_window_utc, correlate_batch_telemetry, merge_telemetry_streams,
    merge_telemetry_summary, parse_rfc3339_utc, resolve_workload_windows,
};
pub use elevation::{
    ElevationError, NO_AUTO_ELEVATE_FLAG, PAWNIO_DOWNLOAD_URL, build_relaunch_args,
    capture_foreground_hwnd, format_win32_args, is_process_elevated, open_external_url,
    relaunch_as_administrator, relaunch_as_administrator_with_hwnd,
};
pub use gpu_dxgi_adl::{
    ADL_BACKEND_NAME, CrossVendorGpuCollector, DXGI_PDH_BACKEND_NAME, GpuTelemetryCollector,
};
pub use gpu_nvml::{GpuSensorSnapshot, NVML_BACKEND_NAME, NvmlGpuCollector};
pub use import_argus::{
    ARGUS_HIST_SOURCE, default_argus_history_dir, find_argus_hist_files_for_window,
    open_shared_read, parse_argus_hist_bytes, parse_argus_hist_file,
};
pub use import_hwinfo::{
    HWINFO_CSV_SOURCE, decode_cp1252_lossless, local_tz_offset_minutes, parse_hwinfo_csv_bytes,
    parse_hwinfo_csv_file,
};
pub use pawnio_sensors::{
    PAWNIO_MIN_VERSION, PAWNIO_SOURCE, PawnIoSensorCollector, PawnIoStatus, probe_pawnio_status,
};
pub use pdh_cpu::{CpuSensorSnapshot, PdhCpuCollector};
pub use privileged_sensors::{
    ACPI_WMI_SOURCE, HWINFO_SHM_SOURCE, LHM_WMI_SOURCE, PrivilegedSensorCollector,
    PrivilegedSensorSnapshot,
};
pub use sampler::{
    CpuTelemetryProvider, DEFAULT_PREFLIGHT_DURATION_MS, DEFAULT_SAMPLE_INTERVAL_MS,
    LiveSampleSink, LiveTelemetryProbe, LiveTelemetryProvider, LiveTelemetrySession,
    PDH_ADL_TELEMETRY_SOURCE, PDH_GPU_TELEMETRY_SOURCE, PDH_NVML_TELEMETRY_SOURCE,
    PDH_TELEMETRY_SOURCE, probe_live_cpu_telemetry, probe_live_telemetry, sample_idle_cpu_util_pct,
    telemetry_source_label, telemetry_source_label_with_privileged,
};

use caliper_core::HardwareFingerprint;
use std::path::PathBuf;
use std::thread;
use thiserror::Error;

/// Errors returned while importing external Argus `.hist` or HWiNFO `.csv` telemetry logs.
#[derive(Debug, Error)]
pub enum TelemetryImportError {
    #[error("failed to read telemetry file '{}': {source}", path.display())]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("invalid ARGH magic header in '{}'", path.display())]
    InvalidMagic { path: PathBuf },
    #[error("unsupported ARGH version {version} in '{}' (expected v3)", path.display())]
    UnsupportedVersion { path: PathBuf, version: u8 },
    #[error("truncated ARGH stream in '{}' at offset {offset}: {message}", path.display())]
    Truncated {
        path: PathBuf,
        offset: usize,
        message: String,
    },
    #[error("corrupted ARGH stream in '{}': {message}", path.display())]
    Corrupted { path: PathBuf, message: String },
    #[error("invalid HWiNFO CSV '{}': {message}", path.display())]
    InvalidCsv { path: PathBuf, message: String },
    #[error("no matching telemetry log files found: {0}")]
    NoMatchingFiles(String),
}

/// Captures a best-effort hardware and system configuration snapshot purely in-process.
/// Never panics and never spawns external shell/script child processes.
pub fn collect_hardware_fingerprint() -> HardwareFingerprint {
    let fallback_logical = thread::available_parallelism()
        .map(|n| n.get() as u32)
        .unwrap_or(1);

    win_fingerprint::collect_native_hardware_fingerprint(fallback_logical)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::path::Path;

    #[test]
    fn collects_non_empty_hardware_fingerprint() {
        let fp = collect_hardware_fingerprint();
        assert!(!fp.cpu_model.is_empty());
        assert!(fp.physical_cores >= 1);
        assert!(fp.logical_processors >= fp.physical_cores);
        assert!(!fp.os_version.is_empty());
    }

    #[test]
    fn telemetry_crate_contains_no_shell_subprocess_invocations() {
        let src_dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let forbidden = [
            concat!("power", "shell"),
            concat!("Command::", "new"),
            concat!("std::process::", "Command"),
            concat!("cmd.", "exe"),
            concat!("wmic", ".exe"),
        ];

        for entry in fs::read_dir(&src_dir).expect("read caliper-telemetry/src") {
            let path = entry.expect("dir entry").path();
            if path.extension().and_then(|e| e.to_str()) != Some("rs") {
                continue;
            }
            let content = fs::read_to_string(&path).expect("read telemetry rs source");
            let lower = content.to_ascii_lowercase();
            for pattern in forbidden {
                assert!(
                    !lower.contains(&pattern.to_ascii_lowercase()),
                    "forbidden subprocess token `{pattern}` found in {}",
                    path.display()
                );
            }
        }
    }
}
