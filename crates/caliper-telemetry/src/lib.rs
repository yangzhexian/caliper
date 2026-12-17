pub mod correlate;
pub mod gpu_dxgi_adl;
pub mod gpu_nvml;
pub mod import_argus;
pub mod import_hwinfo;
pub mod pdh_cpu;
pub mod sampler;

pub use correlate::{
    CorrelateOptions, CorrelateReport, DEFAULT_WINDOW_TOLERANCE_MS, WorkloadCorrelationSummary,
    batch_time_window_utc, correlate_batch_telemetry, merge_telemetry_streams,
    merge_telemetry_summary, parse_rfc3339_utc, resolve_workload_windows,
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
pub use pdh_cpu::{CpuSensorSnapshot, PdhCpuCollector};
pub use sampler::{
    CpuTelemetryProvider, DEFAULT_PREFLIGHT_DURATION_MS, DEFAULT_SAMPLE_INTERVAL_MS,
    LiveTelemetryProbe, LiveTelemetryProvider, PDH_ADL_TELEMETRY_SOURCE, PDH_GPU_TELEMETRY_SOURCE,
    PDH_NVML_TELEMETRY_SOURCE, PDH_TELEMETRY_SOURCE, probe_live_cpu_telemetry,
    probe_live_telemetry, sample_idle_cpu_util_pct, telemetry_source_label,
};

use caliper_core::HardwareFingerprint;
use serde::Deserialize;
use std::path::PathBuf;
use std::process::Command;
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

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct WinFingerprintJson {
    cpu_model: String,
    physical_cores: u32,
    logical_processors: u32,
    motherboard_vendor: String,
    motherboard_product: String,
    bios_version: String,
    memory_total_gib: f64,
    memory_configured_mt_s: Option<u32>,
    memory_dimm_count: Option<u32>,
    gpu_adapters: Vec<String>,
    storage_devices: Vec<String>,
    os_version: String,
    power_plan: String,
}

/// Captures a best-effort hardware and system configuration snapshot.
/// Never panics: missing or restricted sensors degrade gracefully.
pub fn collect_hardware_fingerprint() -> HardwareFingerprint {
    let fallback_logical = thread::available_parallelism()
        .map(|n| n.get() as u32)
        .unwrap_or(1);

    #[cfg(target_os = "windows")]
    if let Some(fp) = collect_windows_fingerprint() {
        return fp;
    }

    HardwareFingerprint {
        cpu_model: std::env::var("PROCESSOR_IDENTIFIER").unwrap_or_else(|_| "Unknown CPU".into()),
        physical_cores: fallback_logical / 2,
        logical_processors: fallback_logical,
        os_version: std::env::consts::OS.to_string(),
        ..Default::default()
    }
}

/// Win32 process creation flag that suppresses console window allocation for child processes.
#[cfg(target_os = "windows")]
pub const WINDOWS_CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// Builds a background [`Command`] on Windows that never creates a visible console window.
#[cfg(target_os = "windows")]
pub fn silent_windows_command(program: &str) -> Command {
    use std::os::windows::process::CommandExt;
    use std::process::Stdio;

    let mut cmd = Command::new(program);
    cmd.creation_flags(WINDOWS_CREATE_NO_WINDOW)
        .stdin(Stdio::null());
    cmd
}

#[cfg(target_os = "windows")]
fn windows_fingerprint_command(script: &str) -> Command {
    let mut cmd = silent_windows_command("powershell");
    cmd.args([
        "-NoProfile",
        "-NonInteractive",
        "-WindowStyle",
        "Hidden",
        "-Command",
        script,
    ]);
    cmd
}

#[cfg(target_os = "windows")]
fn collect_windows_fingerprint() -> Option<HardwareFingerprint> {
    const SCRIPT: &str = r#"
$cpu = Get-CimInstance Win32_Processor | Select-Object -First 1
$mb = Get-CimInstance Win32_BaseBoard | Select-Object -First 1
$bios = Get-CimInstance Win32_BIOS | Select-Object -First 1
$mem = @(Get-CimInstance Win32_PhysicalMemory)
$memSum = ($mem | Measure-Object Capacity -Sum).Sum
$memSpeed = ($mem | Where-Object { $_.ConfiguredClockSpeed -gt 0 } | Select-Object -First 1).ConfiguredClockSpeed
$gpus = @(Get-CimInstance Win32_VideoController | ForEach-Object { $_.Name } | Where-Object { $_ })
$disks = @(Get-CimInstance Win32_DiskDrive | ForEach-Object { $_.Model } | Where-Object { $_ })
$os = Get-CimInstance Win32_OperatingSystem | Select-Object -First 1
$scheme = (powercfg /getactivescheme) -join ' '
$obj = [PSCustomObject]@{
    cpu_model = ($cpu.Name).Trim()
    physical_cores = [uint32]$cpu.NumberOfCores
    logical_processors = [uint32]$cpu.NumberOfLogicalProcessors
    motherboard_vendor = ($mb.Manufacturer).Trim()
    motherboard_product = ($mb.Product).Trim()
    bios_version = ($bios.SMBIOSBIOSVersion).Trim()
    memory_total_gib = [math]::Round($memSum / 1GB, 2)
    memory_configured_mt_s = if ($memSpeed) { [uint32]$memSpeed } else { $null }
    memory_dimm_count = [uint32]$mem.Count
    gpu_adapters = $gpus
    storage_devices = $disks
    os_version = "$($os.Caption) ($($os.Version))"
    power_plan = $scheme.Trim()
}
[Console]::OutputEncoding = [System.Text.UTF8Encoding]::new($false)
$obj | ConvertTo-Json -Compress
"#;

    let output = windows_fingerprint_command(SCRIPT).output().ok()?;
    if !output.status.success() {
        return None;
    }
    let stdout = String::from_utf8(output.stdout).ok()?;
    let parsed: WinFingerprintJson = serde_json::from_str(stdout.trim()).ok()?;
    Some(HardwareFingerprint {
        cpu_model: parsed.cpu_model,
        physical_cores: parsed.physical_cores,
        logical_processors: parsed.logical_processors,
        motherboard_vendor: parsed.motherboard_vendor,
        motherboard_product: parsed.motherboard_product,
        bios_version: parsed.bios_version,
        memory_total_gib: parsed.memory_total_gib,
        memory_configured_mt_s: parsed.memory_configured_mt_s,
        memory_dimm_count: parsed.memory_dimm_count,
        gpu_adapters: parsed.gpu_adapters,
        storage_devices: parsed.storage_devices,
        os_version: parsed.os_version,
        power_plan: parsed.power_plan,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn collects_non_empty_hardware_fingerprint() {
        let fp = collect_hardware_fingerprint();
        assert!(!fp.cpu_model.is_empty());
        assert!(fp.logical_processors >= 1);
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn windows_fingerprint_command_uses_hidden_noninteractive_powershell() {
        assert_eq!(WINDOWS_CREATE_NO_WINDOW, 0x0800_0000);
        let cmd = windows_fingerprint_command("Write-Output 'ok'");
        assert_eq!(cmd.get_program(), "powershell");
        let args: Vec<&str> = cmd.get_args().filter_map(|a| a.to_str()).collect();
        assert_eq!(
            args,
            vec![
                "-NoProfile",
                "-NonInteractive",
                "-WindowStyle",
                "Hidden",
                "-Command",
                "Write-Output 'ok'",
            ]
        );
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn silent_windows_command_runs_without_visible_window() {
        const PROBE: &str = r#"
$sig = '[DllImport("kernel32.dll")] public static extern System.IntPtr GetConsoleWindow(); [DllImport("user32.dll")] public static extern bool IsWindowVisible(System.IntPtr hWnd);'
$w = Add-Type -MemberDefinition $sig -Name 'CaliperWinProbe' -Namespace 'Win32' -PassThru
$h = $w::GetConsoleWindow()
$visible = if ($h -eq [System.IntPtr]::Zero) { $false } else { $w::IsWindowVisible($h) }
$main = [System.Diagnostics.Process]::GetCurrentProcess().MainWindowHandle
Write-Output ("visible={0};main={1}" -f $visible, $main)
"#;
        let output = windows_fingerprint_command(PROBE)
            .output()
            .expect("silent powershell probe should execute");
        assert!(
            output.status.success(),
            "probe failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert_eq!(stdout.trim(), "visible=False;main=0");
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn windows_fingerprint_collects_host_metadata_silently() {
        let fp = collect_windows_fingerprint().expect("windows CIM fingerprint should succeed");
        assert!(!fp.cpu_model.is_empty());
        assert!(fp.physical_cores >= 1);
        assert!(fp.logical_processors >= fp.physical_cores);
        assert!(fp.memory_total_gib > 0.0);
        assert!(!fp.os_version.is_empty());
        assert!(!fp.os_version.contains('\u{FFFD}'));
        assert!(!fp.power_plan.contains('\u{FFFD}'));
    }
}
