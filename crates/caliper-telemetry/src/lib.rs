pub mod gpu_dxgi_adl;
pub mod gpu_nvml;
pub mod pdh_cpu;
pub mod sampler;

pub use gpu_dxgi_adl::{
    ADL_BACKEND_NAME, CrossVendorGpuCollector, DXGI_PDH_BACKEND_NAME, GpuTelemetryCollector,
};
pub use gpu_nvml::{GpuSensorSnapshot, NVML_BACKEND_NAME, NvmlGpuCollector};
pub use pdh_cpu::{CpuSensorSnapshot, PdhCpuCollector};
pub use sampler::{
    CpuTelemetryProvider, DEFAULT_PREFLIGHT_DURATION_MS, DEFAULT_SAMPLE_INTERVAL_MS,
    LiveTelemetryProbe, LiveTelemetryProvider, PDH_ADL_TELEMETRY_SOURCE, PDH_GPU_TELEMETRY_SOURCE,
    PDH_NVML_TELEMETRY_SOURCE, PDH_TELEMETRY_SOURCE, probe_live_cpu_telemetry,
    probe_live_telemetry, sample_idle_cpu_util_pct, telemetry_source_label,
};

use caliper_core::HardwareFingerprint;
use serde::Deserialize;
use std::process::Command;
use std::thread;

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
$obj | ConvertTo-Json -Compress
"#;

    let output = Command::new("powershell")
        .args(["-NoProfile", "-NonInteractive", "-Command", SCRIPT])
        .output()
        .ok()?;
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
}
