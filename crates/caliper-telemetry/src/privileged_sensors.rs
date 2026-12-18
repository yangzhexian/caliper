//! In-process elevated & shared-memory hardware thermal sensor collector.
//!
//! Supplements standard PDH/NVML/DXGI telemetry without spawning any external processes or
//! installing unsigned drivers:
//! 1. **HWiNFO64 Shared Memory v2** (`Global\HWiNFO_SENS_SM2` / `Local\HWiNFO_SENS_SM2`) — reads
//!    live CPU package / CCD delta / power / clocks, GPU sensors, and Motherboard / Chipset / VRM
//!    temperatures when HWiNFO64 Shared Memory Support is enabled (requires administrator rights
//!    for the `Global\` namespace).
//! 2. **In-process COM WMI** (`IWbemLocator`):
//!    - `root\LibreHardwareMonitor` / `root\OpenHardwareMonitor` `Sensor` table (CPU, GPU,
//!      Motherboard temps & power when either monitor is running).
//!    - `root\WMI` `MSAcpi_ThermalZoneTemperature` (Windows ACPI thermal zones unlocked by
//!      administrator elevation).
//!
//! Every backend degrades gracefully to `None` on missing sensors or insufficient permissions
//! and never panics.

/// Source tag for HWiNFO64 Shared Memory v2 readings.
pub const HWINFO_SHM_SOURCE: &str = "hwinfo_shm";

/// Source tag for LibreHardwareMonitor / OpenHardwareMonitor WMI sensor readings.
pub const LHM_WMI_SOURCE: &str = "lhm_wmi";

/// Source tag for Windows ACPI thermal zone WMI readings (`MSAcpi_ThermalZoneTemperature`).
pub const ACPI_WMI_SOURCE: &str = "acpi_wmi";

/// Instantaneous readings gathered from privileged or shared-memory hardware sensor backends.
#[derive(Debug, Clone, Default)]
pub struct PrivilegedSensorSnapshot {
    pub source: Option<&'static str>,
    pub cpu_temp_c: Option<f64>,
    pub cpu_ccd_delta_c: Option<f64>,
    pub cpu_power_w: Option<f64>,
    pub cpu_clock_mhz: Option<f64>,
    pub cpu_effective_clock_mhz: Option<f64>,
    pub gpu_temp_c: Option<f64>,
    pub gpu_power_w: Option<f64>,
    pub gpu_clock_mhz: Option<f64>,
    pub gpu_util_pct: Option<f64>,
    pub gpu_fan_pct: Option<f64>,
    pub board_temp_c: Option<f64>,
}

impl PrivilegedSensorSnapshot {
    /// Returns `true` when at least one hardware sensor value was populated.
    pub fn has_any_reading(&self) -> bool {
        self.cpu_temp_c.is_some()
            || self.cpu_ccd_delta_c.is_some()
            || self.cpu_power_w.is_some()
            || self.cpu_clock_mhz.is_some()
            || self.cpu_effective_clock_mhz.is_some()
            || self.gpu_temp_c.is_some()
            || self.gpu_power_w.is_some()
            || self.gpu_clock_mhz.is_some()
            || self.gpu_util_pct.is_some()
            || self.gpu_fan_pct.is_some()
            || self.board_temp_c.is_some()
    }

    /// Returns `true` when this snapshot comes from a dedicated hardware sensor provider
    /// (PawnIO, HWiNFO Shared Memory, or LibreHardwareMonitor) whose CPU package temp is
    /// preferred over generic ACPI thermal zone stubs.
    pub fn prefers_over_generic_cpu_thermal(&self) -> bool {
        matches!(
            self.source,
            Some(crate::pawnio_sensors::PAWNIO_SOURCE | HWINFO_SHM_SOURCE | LHM_WMI_SOURCE)
        )
    }

    /// Fills any missing fields in `self` from `fallback`.
    pub fn fill_missing_from(&mut self, fallback: &PrivilegedSensorSnapshot) {
        if self.source.is_none() && fallback.has_any_reading() {
            self.source = fallback.source;
        }
        if self.cpu_temp_c.is_none() {
            self.cpu_temp_c = fallback.cpu_temp_c;
        }
        if self.cpu_ccd_delta_c.is_none() {
            self.cpu_ccd_delta_c = fallback.cpu_ccd_delta_c;
        }
        if self.cpu_power_w.is_none() {
            self.cpu_power_w = fallback.cpu_power_w;
        }
        if self.cpu_clock_mhz.is_none() {
            self.cpu_clock_mhz = fallback.cpu_clock_mhz;
        }
        if self.cpu_effective_clock_mhz.is_none() {
            self.cpu_effective_clock_mhz = fallback.cpu_effective_clock_mhz;
        }
        if self.gpu_temp_c.is_none() {
            self.gpu_temp_c = fallback.gpu_temp_c;
        }
        if self.gpu_power_w.is_none() {
            self.gpu_power_w = fallback.gpu_power_w;
        }
        if self.gpu_clock_mhz.is_none() {
            self.gpu_clock_mhz = fallback.gpu_clock_mhz;
        }
        if self.gpu_util_pct.is_none() {
            self.gpu_util_pct = fallback.gpu_util_pct;
        }
        if self.gpu_fan_pct.is_none() {
            self.gpu_fan_pct = fallback.gpu_fan_pct;
        }
        if self.board_temp_c.is_none() {
            self.board_temp_c = fallback.board_temp_c;
        }
    }
}

/// Validates a Celsius temperature reading within realistic hardware bounds.
pub(crate) fn valid_temp_c(v: f64) -> Option<f64> {
    (v.is_finite() && (5.0..=125.0).contains(&v)).then_some(v)
}

fn valid_power_w(v: f64) -> Option<f64> {
    (v.is_finite() && (0.1..=2000.0).contains(&v)).then_some(v)
}

fn valid_clock_mhz(v: f64) -> Option<f64> {
    (v.is_finite() && (100.0..=12_000.0).contains(&v)).then_some(v)
}

fn valid_pct(v: f64) -> Option<f64> {
    (v.is_finite() && (0.0..=100.0).contains(&v)).then_some(v)
}

/// Classifies ACPI/PDH thermal zone `(instance_name, celsius)` pairs into `(cpu_temp_c, board_temp_c)`.
pub(crate) fn classify_thermal_zones(zones: &[(String, f64)]) -> (Option<f64>, Option<f64>) {
    let mut cpu_named: Option<f64> = None;
    let mut board_named: Option<f64> = None;
    let mut generic: Vec<f64> = Vec::new();

    for (raw_name, temp_c) in zones {
        let Some(c) = valid_temp_c(*temp_c) else {
            continue;
        };
        let lower = raw_name.to_ascii_lowercase();
        let is_board = lower.contains("board")
            || lower.contains("motherboard")
            || lower.contains("mainboard")
            || lower.contains("pch")
            || lower.contains("chipset")
            || lower.contains("vrm")
            || lower.contains("system")
            || lower.contains("systin")
            || lower.contains("sys")
            || lower.contains("chassis")
            || lower.contains("ambient")
            || lower.contains("mb");
        let is_cpu = lower.contains("cpu")
            || lower.contains("pkg")
            || lower.contains("package")
            || lower.contains("tctl")
            || lower.contains("tdie")
            || lower.contains("core")
            || lower.contains("proc")
            || lower.contains("peci");

        if is_board && !is_cpu {
            board_named = Some(board_named.map_or(c, |cur| cur.max(c)));
        } else if is_cpu {
            cpu_named = Some(cpu_named.map_or(c, |cur| cur.max(c)));
        } else {
            generic.push(c);
        }
    }

    if cpu_named.is_none() && !generic.is_empty() {
        let hottest = generic.iter().copied().fold(f64::NEG_INFINITY, f64::max);
        cpu_named = valid_temp_c(hottest);
        if board_named.is_none() && generic.len() >= 2 {
            let coolest = generic.iter().copied().fold(f64::INFINITY, f64::min);
            if (hottest - coolest).abs() > 0.25 {
                board_named = valid_temp_c(coolest);
            }
        }
    } else if board_named.is_none() && !generic.is_empty() {
        let hottest_generic = generic.iter().copied().fold(f64::NEG_INFINITY, f64::max);
        board_named = valid_temp_c(hottest_generic);
    }

    (cpu_named, board_named)
}

// ── HWiNFO64 Shared Memory v2 binary parser (pure Rust, unit-testable) ───────

/// Official HWiNFO64 Shared Memory v2 header signature (`"HWiS"` little-endian).
pub const HWINFO_SHM_SIGNATURE: u32 = 0x5369_5748;
const HWINFO_HEADER_MIN_LEN: usize = 44;
const HWINFO_SENSOR_MIN_LEN: usize = 264;
const HWINFO_READING_MIN_LEN: usize = 292; // through `Value: f64` at byte offset 284..292

const HWINFO_TYPE_TEMP: u32 = 1;
const HWINFO_TYPE_POWER: u32 = 5;
const HWINFO_TYPE_CLOCK: u32 = 6;
const HWINFO_TYPE_USAGE: u32 = 7;

fn read_u32_le(buf: &[u8], off: usize) -> Option<u32> {
    let bytes: [u8; 4] = buf.get(off..off + 4)?.try_into().ok()?;
    Some(u32::from_le_bytes(bytes))
}

fn read_f64_le(buf: &[u8], off: usize) -> Option<f64> {
    let bytes: [u8; 8] = buf.get(off..off + 8)?.try_into().ok()?;
    Some(f64::from_le_bytes(bytes))
}

fn read_cstr_lossy(buf: &[u8], off: usize, max_len: usize) -> String {
    let Some(slice) = buf.get(off..off + max_len) else {
        return String::new();
    };
    let end = slice.iter().position(|&b| b == 0).unwrap_or(slice.len());
    String::from_utf8_lossy(&slice[..end]).trim().to_string()
}

fn sensor_is_cpu(sensor_name: &str) -> bool {
    let s = sensor_name.to_ascii_lowercase();
    s.contains("cpu")
        || s.contains("ryzen")
        || s.contains("intel")
        || s.contains("threadripper")
        || s.contains("epyc")
        || s.contains("xeon")
        || s.contains("enhanced")
}

fn sensor_is_gpu(sensor_name: &str) -> bool {
    let s = sensor_name.to_ascii_lowercase();
    s.contains("gpu")
        || s.contains("nvidia")
        || s.contains("geforce")
        || s.contains("radeon")
        || s.contains("rtx")
        || s.contains("gtx")
        || s.contains("arc ")
}

fn sensor_is_board(sensor_name: &str) -> bool {
    let s = sensor_name.to_ascii_lowercase();
    s.contains("motherboard")
        || s.contains("mainboard")
        || s.contains("nuvoton")
        || s.contains("ite ")
        || s.contains("nct6")
        || s.contains("it8")
        || s.contains("asus")
        || s.contains("msi")
        || s.contains("gigabyte")
        || s.contains("asrock")
        || s.contains("chipset")
        || s.contains("pch")
        || s.contains("acpi")
        || s.contains("ec")
}

/// Parses a raw HWiNFO64 Shared Memory v2 byte buffer into a [`PrivilegedSensorSnapshot`].
pub(crate) fn parse_hwinfo_shm_bytes(buf: &[u8]) -> Option<PrivilegedSensorSnapshot> {
    if buf.len() < HWINFO_HEADER_MIN_LEN {
        return None;
    }
    let signature = read_u32_le(buf, 0)?;
    if signature != HWINFO_SHM_SIGNATURE {
        return None;
    }
    let sensor_off = read_u32_le(buf, 20)? as usize;
    let sensor_size = read_u32_le(buf, 24)? as usize;
    let sensor_count = read_u32_le(buf, 28)? as usize;
    let reading_off = read_u32_le(buf, 32)? as usize;
    let reading_size = read_u32_le(buf, 36)? as usize;
    let reading_count = read_u32_le(buf, 40)? as usize;

    if sensor_size < HWINFO_SENSOR_MIN_LEN
        || reading_size < HWINFO_READING_MIN_LEN
        || sensor_count > 1024
        || reading_count > 16_384
    {
        return None;
    }

    let mut sensors: Vec<String> = Vec::with_capacity(sensor_count);
    for idx in 0..sensor_count {
        let base = sensor_off.checked_add(idx.checked_mul(sensor_size)?)?;
        if base.checked_add(HWINFO_SENSOR_MIN_LEN)? > buf.len() {
            break;
        }
        let user = read_cstr_lossy(buf, base + 136, 128);
        let orig = read_cstr_lossy(buf, base + 8, 128);
        sensors.push(if !user.is_empty() { user } else { orig });
    }

    let mut snap = PrivilegedSensorSnapshot {
        source: Some(HWINFO_SHM_SOURCE),
        ..Default::default()
    };

    let mut cpu_temp_prio: Option<(u8, f64)> = None;
    let mut board_temp_prio: Option<(u8, f64)> = None;
    let mut gpu_temp_prio: Option<(u8, f64)> = None;
    let mut cpu_power_prio: Option<(u8, f64)> = None;
    let mut gpu_power_prio: Option<(u8, f64)> = None;
    let mut ccd1_c: Option<f64> = None;
    let mut ccd2_c: Option<f64> = None;
    let mut cpu_clk_sum = 0.0_f64;
    let mut cpu_clk_n = 0usize;
    let mut cpu_eff_sum = 0.0_f64;
    let mut cpu_eff_n = 0usize;

    for idx in 0..reading_count {
        let base = reading_off.checked_add(idx.checked_mul(reading_size)?)?;
        if base.checked_add(HWINFO_READING_MIN_LEN)? > buf.len() {
            break;
        }
        let reading_type = read_u32_le(buf, base)?;
        let sensor_idx = read_u32_le(buf, base + 4)? as usize;
        let label_orig = read_cstr_lossy(buf, base + 12, 128);
        let label_user = read_cstr_lossy(buf, base + 140, 128);
        let label = if !label_user.is_empty() {
            label_user
        } else {
            label_orig
        };
        let unit = read_cstr_lossy(buf, base + 268, 16);
        let value = read_f64_le(buf, base + 284)?;
        if !value.is_finite() {
            continue;
        }

        let sensor_name = sensors.get(sensor_idx).map(String::as_str).unwrap_or("");
        let lbl = label.to_ascii_lowercase();
        let is_cpu = sensor_is_cpu(sensor_name) || lbl.starts_with("cpu");
        let is_gpu = sensor_is_gpu(sensor_name) || lbl.starts_with("gpu");
        let is_board = sensor_is_board(sensor_name) && !is_gpu;

        match reading_type {
            HWINFO_TYPE_TEMP => {
                let Some(temp) = valid_temp_c(value) else {
                    continue;
                };
                if is_cpu && !lbl.contains("distance") && !lbl.contains("critical") {
                    if lbl.contains("ccd1") {
                        ccd1_c = Some(temp);
                    } else if lbl.contains("ccd2") {
                        ccd2_c = Some(temp);
                    }
                    let prio = if lbl.contains("tctl")
                        || lbl.contains("tdie")
                        || lbl.contains("cpu package")
                        || lbl == "package"
                    {
                        4
                    } else if lbl.contains("core max") || lbl.contains("cpu die") {
                        3
                    } else if lbl == "cpu" || lbl.contains("cpu temp") {
                        2
                    } else {
                        0
                    };
                    if prio > 0 && cpu_temp_prio.is_none_or(|(p, _)| prio > p) {
                        cpu_temp_prio = Some((prio, temp));
                    }
                }
                if is_gpu && !lbl.contains("limit") && !lbl.contains("memory") {
                    let prio = if lbl.contains("gpu temperature") || lbl == "gpu core" {
                        3
                    } else if lbl.contains("hot spot") || lbl.contains("hotspot") {
                        1
                    } else if lbl.contains("gpu") {
                        2
                    } else {
                        0
                    };
                    if prio > 0 && gpu_temp_prio.is_none_or(|(p, _)| prio > p) {
                        gpu_temp_prio = Some((prio, temp));
                    }
                }
                if is_board && !lbl.contains("cpu") && !lbl.contains("gpu") {
                    let prio = if lbl == "motherboard"
                        || lbl == "mainboard"
                        || lbl == "system"
                        || lbl == "systin"
                    {
                        4
                    } else if lbl.contains("motherboard")
                        || lbl.contains("mainboard")
                        || lbl.contains("system")
                    {
                        3
                    } else if lbl.contains("chipset") || lbl.contains("pch") {
                        2
                    } else if lbl.contains("vrm") || lbl.contains("mos") {
                        1
                    } else {
                        0
                    };
                    if prio > 0 && board_temp_prio.is_none_or(|(p, _)| prio > p) {
                        board_temp_prio = Some((prio, temp));
                    }
                }
            }
            HWINFO_TYPE_POWER => {
                let Some(watts) = valid_power_w(value) else {
                    continue;
                };
                if is_cpu {
                    let prio = if lbl.contains("cpu package power") || lbl == "cpu package" {
                        3
                    } else if lbl.contains("package power") || lbl.contains("cpu ppt") {
                        2
                    } else {
                        0
                    };
                    if prio > 0 && cpu_power_prio.is_none_or(|(p, _)| prio > p) {
                        cpu_power_prio = Some((prio, watts));
                    }
                }
                if is_gpu {
                    let prio = if lbl.contains("gpu power") || lbl.contains("total board power") {
                        3
                    } else if lbl.contains("gpu chip power") || lbl.contains("gpu asic") {
                        2
                    } else {
                        0
                    };
                    if prio > 0 && gpu_power_prio.is_none_or(|(p, _)| prio > p) {
                        gpu_power_prio = Some((prio, watts));
                    }
                }
            }
            HWINFO_TYPE_CLOCK => {
                let Some(mhz) = valid_clock_mhz(value) else {
                    continue;
                };
                if is_cpu {
                    if lbl.contains("effective clock") {
                        if lbl.contains("average") {
                            snap.cpu_effective_clock_mhz = Some(mhz);
                        } else {
                            cpu_eff_sum += mhz;
                            cpu_eff_n += 1;
                        }
                    } else if lbl.contains("core") && lbl.contains("clock") {
                        cpu_clk_sum += mhz;
                        cpu_clk_n += 1;
                    }
                } else if is_gpu
                    && (lbl == "gpu clock" || lbl.contains("gpu core clock"))
                    && snap.gpu_clock_mhz.is_none()
                {
                    snap.gpu_clock_mhz = Some(mhz);
                }
            }
            HWINFO_TYPE_USAGE => {
                let Some(pct) = valid_pct(value) else {
                    continue;
                };
                if is_gpu {
                    if (lbl.contains("gpu core load") || lbl == "gpu utilization")
                        && snap.gpu_util_pct.is_none()
                    {
                        snap.gpu_util_pct = Some(pct);
                    } else if lbl.contains("fan")
                        && unit.contains('%')
                        && snap.gpu_fan_pct.is_none()
                    {
                        snap.gpu_fan_pct = Some(pct);
                    }
                }
            }
            _ => {}
        }
    }

    snap.cpu_temp_c = cpu_temp_prio.map(|(_, v)| v);
    snap.board_temp_c = board_temp_prio.map(|(_, v)| v);
    snap.gpu_temp_c = gpu_temp_prio.map(|(_, v)| v);
    snap.cpu_power_w = cpu_power_prio.map(|(_, v)| v);
    snap.gpu_power_w = gpu_power_prio.map(|(_, v)| v);
    if let (Some(a), Some(b)) = (ccd1_c, ccd2_c) {
        snap.cpu_ccd_delta_c = Some((a - b).abs());
    }
    if snap.cpu_effective_clock_mhz.is_none() && cpu_eff_n > 0 {
        snap.cpu_effective_clock_mhz = Some(cpu_eff_sum / cpu_eff_n as f64);
    }
    if cpu_clk_n > 0 {
        snap.cpu_clock_mhz = Some(cpu_clk_sum / cpu_clk_n as f64);
    }

    snap.has_any_reading().then_some(snap)
}

// ── LibreHardwareMonitor / OpenHardwareMonitor WMI row classifier ────────────

/// A single WMI sensor row `(identifier, name, sensor_type, value)`.
#[derive(Debug, Clone)]
pub(crate) struct LhmWmiRow {
    pub identifier: String,
    pub name: String,
    pub sensor_type: String,
    pub value: f64,
}

/// Classifies LibreHardwareMonitor / OpenHardwareMonitor WMI `Sensor` rows into a snapshot.
pub(crate) fn classify_lhm_wmi_rows(rows: &[LhmWmiRow]) -> Option<PrivilegedSensorSnapshot> {
    let mut snap = PrivilegedSensorSnapshot {
        source: Some(LHM_WMI_SOURCE),
        ..Default::default()
    };

    let mut cpu_temp_prio: Option<(u8, f64)> = None;
    let mut board_temp_prio: Option<(u8, f64)> = None;
    let mut gpu_temp_prio: Option<(u8, f64)> = None;
    let mut cpu_power_prio: Option<(u8, f64)> = None;
    let mut gpu_power_prio: Option<(u8, f64)> = None;
    let mut ccd1_c: Option<f64> = None;
    let mut ccd2_c: Option<f64> = None;

    for row in rows {
        if !row.value.is_finite() {
            continue;
        }
        let id = row.identifier.to_ascii_lowercase();
        let name = row.name.to_ascii_lowercase();
        let stype = row.sensor_type.to_ascii_lowercase();

        let is_cpu = id.contains("/amdcpu/") || id.contains("/intelcpu/");
        let is_gpu = id.contains("/gpu-");
        let is_board = id.contains("/lpc/") || id.contains("/mainboard/") || id.contains("/nct");

        if stype == "temperature" {
            let Some(temp) = valid_temp_c(row.value) else {
                continue;
            };
            if is_cpu {
                if name.contains("ccd1") {
                    ccd1_c = Some(temp);
                } else if name.contains("ccd2") {
                    ccd2_c = Some(temp);
                }
                let prio = if name.contains("tctl")
                    || name.contains("tdie")
                    || name.contains("cpu package")
                    || name == "package"
                {
                    4
                } else if name.contains("core max") || name.contains("core average") {
                    3
                } else if name.contains("core") {
                    1
                } else {
                    0
                };
                if prio > 0 && cpu_temp_prio.is_none_or(|(p, _)| prio > p) {
                    cpu_temp_prio = Some((prio, temp));
                }
            } else if is_gpu {
                let prio = if name.contains("gpu core") {
                    3
                } else if name.contains("hot spot") {
                    1
                } else {
                    2
                };
                if gpu_temp_prio.is_none_or(|(p, _)| prio > p) {
                    gpu_temp_prio = Some((prio, temp));
                }
            } else if is_board && !name.contains("cpu") {
                let prio = if name == "motherboard" || name == "system" || name == "systin" {
                    4
                } else if name.contains("motherboard")
                    || name.contains("system")
                    || name.contains("chipset")
                    || name.contains("pch")
                {
                    3
                } else if name.contains("vrm") || name.contains("mos") {
                    2
                } else if name.contains("temperature #1") {
                    1
                } else {
                    0
                };
                if prio > 0 && board_temp_prio.is_none_or(|(p, _)| prio > p) {
                    board_temp_prio = Some((prio, temp));
                }
            }
        } else if stype == "power" {
            let Some(watts) = valid_power_w(row.value) else {
                continue;
            };
            if is_cpu {
                let prio = if name.contains("package") {
                    3
                } else if name.contains("ppt") || name.contains("cores") {
                    2
                } else {
                    0
                };
                if prio > 0 && cpu_power_prio.is_none_or(|(p, _)| prio > p) {
                    cpu_power_prio = Some((prio, watts));
                }
            } else if is_gpu {
                let prio = if name.contains("gpu package") || name.contains("gpu power") {
                    3
                } else {
                    1
                };
                if gpu_power_prio.is_none_or(|(p, _)| prio > p) {
                    gpu_power_prio = Some((prio, watts));
                }
            }
        }
    }

    snap.cpu_temp_c = cpu_temp_prio.map(|(_, v)| v);
    snap.board_temp_c = board_temp_prio.map(|(_, v)| v);
    snap.gpu_temp_c = gpu_temp_prio.map(|(_, v)| v);
    snap.cpu_power_w = cpu_power_prio.map(|(_, v)| v);
    snap.gpu_power_w = gpu_power_prio.map(|(_, v)| v);
    if let (Some(a), Some(b)) = (ccd1_c, ccd2_c) {
        snap.cpu_ccd_delta_c = Some((a - b).abs());
    }

    snap.has_any_reading().then_some(snap)
}

#[cfg(target_os = "windows")]
mod imp {
    use super::{
        ACPI_WMI_SOURCE, HWINFO_HEADER_MIN_LEN, LhmWmiRow, PrivilegedSensorSnapshot,
        classify_lhm_wmi_rows, classify_thermal_zones, parse_hwinfo_shm_bytes, read_u32_le,
    };
    use crate::elevation::is_process_elevated;
    use crate::pawnio_sensors::PawnIoSensorCollector;
    use windows::Win32::Foundation::RPC_E_CHANGED_MODE;
    use windows::Win32::System::Com::{
        CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx,
        CoInitializeSecurity, CoSetProxyBlanket, CoUninitialize, EOAC_NONE, RPC_C_AUTHN_LEVEL_CALL,
        RPC_C_AUTHN_LEVEL_DEFAULT, RPC_C_IMP_LEVEL_IMPERSONATE,
    };
    use windows::Win32::System::Variant::{
        VARIANT, VT_BSTR, VT_I2, VT_I4, VT_I8, VT_R4, VT_R8, VT_UI2, VT_UI4, VT_UI8, VariantClear,
    };
    use windows::Win32::System::Wmi::{
        IWbemClassObject, IWbemLocator, IWbemServices, WBEM_FLAG_FORWARD_ONLY,
        WBEM_FLAG_RETURN_IMMEDIATELY, WBEM_INFINITE, WbemLocator,
    };
    use windows::core::{BSTR, HSTRING, PCWSTR};
    use windows_sys::Win32::Foundation::{CloseHandle, HANDLE};
    use windows_sys::Win32::System::Memory::{
        FILE_MAP_READ, MapViewOfFile, OpenFileMappingW, UnmapViewOfFile,
    };

    const RPC_C_AUTHN_WINNT: u32 = 10;
    const RPC_C_AUTHZ_NONE: u32 = 0;

    /// In-process collector combining PawnIO, HWiNFO64 Shared Memory, and COM WMI thermal namespaces.
    ///
    /// Must be created and dropped on the same thread (COM apartment affine).
    pub struct PrivilegedSensorCollector {
        pawnio: Option<PawnIoSensorCollector>,
        has_hwinfo_shm: bool,
        com_initialized: bool,
        lhm_services: Option<IWbemServices>,
        acpi_services: Option<IWbemServices>,
    }

    impl PrivilegedSensorCollector {
        /// Probes available privileged / shared-memory backends once and caches open handles.
        /// Returns `None` when none of the optional backends are accessible.
        pub fn open() -> Option<Self> {
            let pawnio = PawnIoSensorCollector::open();
            let has_hwinfo_shm = read_hwinfo_shm_snapshot().is_some();

            let mut com_initialized = false;
            let com_ready = unsafe {
                let hr = CoInitializeEx(None, COINIT_MULTITHREADED);
                if hr.is_ok() {
                    com_initialized = true;
                    true
                } else {
                    hr == RPC_E_CHANGED_MODE
                }
            };

            let (lhm_services, acpi_services) = if com_ready {
                unsafe {
                    // Best-effort process COM security setup (RPC_E_TOO_LATE is expected if already set).
                    let _ = CoInitializeSecurity(
                        None,
                        -1,
                        None,
                        None,
                        RPC_C_AUTHN_LEVEL_DEFAULT,
                        RPC_C_IMP_LEVEL_IMPERSONATE,
                        None,
                        EOAC_NONE,
                        None,
                    );
                }
                let lhm = connect_wmi_namespace(r"root\LibreHardwareMonitor")
                    .or_else(|| connect_wmi_namespace(r"root\OpenHardwareMonitor"));
                let acpi = if is_process_elevated() {
                    connect_wmi_namespace(r"root\WMI")
                } else {
                    None
                };
                (lhm, acpi)
            } else {
                (None, None)
            };

            if pawnio.is_none()
                && !has_hwinfo_shm
                && lhm_services.is_none()
                && acpi_services.is_none()
            {
                if com_initialized {
                    unsafe { CoUninitialize() };
                }
                return None;
            }

            Some(Self {
                pawnio,
                has_hwinfo_shm,
                com_initialized,
                lhm_services,
                acpi_services,
            })
        }

        /// Polls all connected backends in priority order (PawnIO -> HWiNFO SHM -> LHM/OHM WMI -> ACPI WMI).
        pub fn collect_snapshot(&mut self) -> Option<PrivilegedSensorSnapshot> {
            let mut combined = PrivilegedSensorSnapshot::default();

            if let Some(ref mut pawnio) = self.pawnio
                && let Some(p) = pawnio.collect_snapshot()
            {
                combined = p;
            }

            if self.has_hwinfo_shm
                && (combined.cpu_temp_c.is_none()
                    || combined.board_temp_c.is_none()
                    || combined.cpu_power_w.is_none())
                && let Some(hw) = read_hwinfo_shm_snapshot()
            {
                if combined.has_any_reading() {
                    combined.fill_missing_from(&hw);
                } else {
                    combined = hw;
                }
            }

            if let Some(ref svc) = self.lhm_services
                && (combined.cpu_temp_c.is_none() || combined.board_temp_c.is_none())
                && let Some(lhm) = query_lhm_wmi(svc)
            {
                if combined.has_any_reading() {
                    combined.fill_missing_from(&lhm);
                } else {
                    combined = lhm;
                }
            }

            if let Some(ref svc) = self.acpi_services
                && (combined.cpu_temp_c.is_none() || combined.board_temp_c.is_none())
                && let Some(acpi) = query_acpi_wmi(svc)
            {
                if combined.has_any_reading() {
                    combined.fill_missing_from(&acpi);
                } else {
                    combined = acpi;
                }
            }

            combined.has_any_reading().then_some(combined)
        }
    }

    impl Drop for PrivilegedSensorCollector {
        fn drop(&mut self) {
            self.pawnio = None;
            self.lhm_services = None;
            self.acpi_services = None;
            if self.com_initialized {
                unsafe { CoUninitialize() };
                self.com_initialized = false;
            }
        }
    }

    fn read_hwinfo_shm_snapshot() -> Option<PrivilegedSensorSnapshot> {
        for name in [r"Global\HWiNFO_SENS_SM2", r"Local\HWiNFO_SENS_SM2"] {
            if let Some(snap) = read_hwinfo_shm_named(name) {
                return Some(snap);
            }
        }
        None
    }

    fn read_hwinfo_shm_named(name: &str) -> Option<PrivilegedSensorSnapshot> {
        let wide: Vec<u16> = name.encode_utf16().chain(std::iter::once(0)).collect();
        let handle: HANDLE = unsafe { OpenFileMappingW(FILE_MAP_READ, 0, wide.as_ptr()) };
        if handle.is_null() {
            return None;
        }
        let view = unsafe { MapViewOfFile(handle, FILE_MAP_READ, 0, 0, 0) };
        if view.Value.is_null() {
            unsafe { CloseHandle(handle) };
            return None;
        }

        // First map at least the 44-byte header safely to derive the exact mapped payload size.
        let header_slice =
            unsafe { std::slice::from_raw_parts(view.Value.cast::<u8>(), HWINFO_HEADER_MIN_LEN) };
        let total_len = compute_hwinfo_mapped_len(header_slice);
        let snap = total_len.and_then(|len| {
            let full = unsafe { std::slice::from_raw_parts(view.Value.cast::<u8>(), len) };
            parse_hwinfo_shm_bytes(full)
        });

        unsafe {
            UnmapViewOfFile(view);
            CloseHandle(handle);
        }
        snap
    }

    fn compute_hwinfo_mapped_len(header: &[u8]) -> Option<usize> {
        let s_off = read_u32_le(header, 20)? as usize;
        let s_size = read_u32_le(header, 24)? as usize;
        let s_cnt = read_u32_le(header, 28)? as usize;
        let r_off = read_u32_le(header, 32)? as usize;
        let r_size = read_u32_le(header, 36)? as usize;
        let r_cnt = read_u32_le(header, 40)? as usize;
        let s_end = s_off.checked_add(s_size.checked_mul(s_cnt)?)?;
        let r_end = r_off.checked_add(r_size.checked_mul(r_cnt)?)?;
        let total = s_end.max(r_end).max(HWINFO_HEADER_MIN_LEN);
        // Guard against corrupt headers claiming > 16 MiB.
        (total <= 16 * 1024 * 1024).then_some(total)
    }

    fn connect_wmi_namespace(namespace: &str) -> Option<IWbemServices> {
        let locator: IWbemLocator =
            unsafe { CoCreateInstance(&WbemLocator, None, CLSCTX_INPROC_SERVER).ok()? };
        let ns = BSTR::from(namespace);
        let services = unsafe {
            locator
                .ConnectServer(
                    &ns,
                    &BSTR::new(),
                    &BSTR::new(),
                    &BSTR::new(),
                    0,
                    &BSTR::new(),
                    None,
                )
                .ok()?
        };
        unsafe {
            let _ = CoSetProxyBlanket(
                &services,
                RPC_C_AUTHN_WINNT,
                RPC_C_AUTHZ_NONE,
                PCWSTR::null(),
                RPC_C_AUTHN_LEVEL_CALL,
                RPC_C_IMP_LEVEL_IMPERSONATE,
                None,
                EOAC_NONE,
            );
        }
        Some(services)
    }

    fn query_lhm_wmi(services: &IWbemServices) -> Option<PrivilegedSensorSnapshot> {
        let enumerator = unsafe {
            services
                .ExecQuery(
                    &BSTR::from("WQL"),
                    &BSTR::from(
                        "SELECT Identifier, Name, SensorType, Value FROM Sensor WHERE SensorType = 'Temperature' OR SensorType = 'Power'",
                    ),
                    WBEM_FLAG_FORWARD_ONLY | WBEM_FLAG_RETURN_IMMEDIATELY,
                    None,
                )
                .ok()?
        };

        let mut rows = Vec::new();
        loop {
            let mut objs: [Option<IWbemClassObject>; 1] = [None];
            let mut returned = 0u32;
            let hr = unsafe { enumerator.Next(WBEM_INFINITE, &mut objs, &mut returned) };
            if hr.is_err() || returned == 0 {
                break;
            }
            if let Some(obj) = objs[0].take()
                && let (Some(id), Some(name), Some(stype), Some(val)) = (
                    wmi_get_string(&obj, "Identifier"),
                    wmi_get_string(&obj, "Name"),
                    wmi_get_string(&obj, "SensorType"),
                    wmi_get_f64(&obj, "Value"),
                )
            {
                rows.push(LhmWmiRow {
                    identifier: id,
                    name,
                    sensor_type: stype,
                    value: val,
                });
            }
        }
        classify_lhm_wmi_rows(&rows)
    }

    fn query_acpi_wmi(services: &IWbemServices) -> Option<PrivilegedSensorSnapshot> {
        let enumerator = unsafe {
            services
                .ExecQuery(
                    &BSTR::from("WQL"),
                    &BSTR::from(
                        "SELECT InstanceName, CurrentTemperature FROM MSAcpi_ThermalZoneTemperature",
                    ),
                    WBEM_FLAG_FORWARD_ONLY | WBEM_FLAG_RETURN_IMMEDIATELY,
                    None,
                )
                .ok()?
        };

        let mut zones: Vec<(String, f64)> = Vec::new();
        loop {
            let mut objs: [Option<IWbemClassObject>; 1] = [None];
            let mut returned = 0u32;
            let hr = unsafe { enumerator.Next(WBEM_INFINITE, &mut objs, &mut returned) };
            if hr.is_err() || returned == 0 {
                break;
            }
            if let Some(obj) = objs[0].take()
                && let Some(raw_dk) = wmi_get_f64(&obj, "CurrentTemperature")
            {
                let name = wmi_get_string(&obj, "InstanceName").unwrap_or_default();
                let celsius = (raw_dk / 10.0) - 273.15;
                zones.push((name, celsius));
            }
        }

        let (cpu_temp_c, board_temp_c) = classify_thermal_zones(&zones);
        let snap = PrivilegedSensorSnapshot {
            source: Some(ACPI_WMI_SOURCE),
            cpu_temp_c,
            board_temp_c,
            ..Default::default()
        };
        snap.has_any_reading().then_some(snap)
    }

    struct VariantGuard(VARIANT);

    impl Drop for VariantGuard {
        fn drop(&mut self) {
            unsafe {
                let _ = VariantClear(&mut self.0);
            }
        }
    }

    fn wmi_get_variant(obj: &IWbemClassObject, field: &str) -> Option<VariantGuard> {
        let mut val = VARIANT::default();
        let wide = HSTRING::from(field);
        unsafe {
            obj.Get(PCWSTR(wide.as_ptr()), 0, &mut val, None, None)
                .ok()?;
        }
        Some(VariantGuard(val))
    }

    fn wmi_get_string(obj: &IWbemClassObject, field: &str) -> Option<String> {
        let var = wmi_get_variant(obj, field)?;
        unsafe {
            let inner = &*var.0.Anonymous.Anonymous;
            if inner.vt == VT_BSTR {
                return Some(inner.Anonymous.bstrVal.to_string());
            }
        }
        None
    }

    fn wmi_get_f64(obj: &IWbemClassObject, field: &str) -> Option<f64> {
        let var = wmi_get_variant(obj, field)?;
        unsafe {
            let inner = &*var.0.Anonymous.Anonymous;
            let v = match inner.vt {
                VT_R4 => f64::from(inner.Anonymous.fltVal),
                VT_R8 => inner.Anonymous.dblVal,
                VT_I2 => f64::from(inner.Anonymous.iVal),
                VT_UI2 => f64::from(inner.Anonymous.uiVal),
                VT_I4 => f64::from(inner.Anonymous.lVal),
                VT_UI4 => f64::from(inner.Anonymous.ulVal),
                VT_I8 => inner.Anonymous.llVal as f64,
                VT_UI8 => inner.Anonymous.ullVal as f64,
                _ => return None,
            };
            v.is_finite().then_some(v)
        }
    }
}

#[cfg(not(target_os = "windows"))]
mod imp {
    use super::PrivilegedSensorSnapshot;

    pub struct PrivilegedSensorCollector;

    impl PrivilegedSensorCollector {
        pub fn open() -> Option<Self> {
            None
        }

        pub fn collect_snapshot(&mut self) -> Option<PrivilegedSensorSnapshot> {
            None
        }
    }
}

pub use imp::PrivilegedSensorCollector;

#[cfg(test)]
mod tests {
    use super::*;

    fn put_fixed_str(dst: &mut [u8], s: &str) {
        let bytes = s.as_bytes();
        let n = bytes.len().min(dst.len().saturating_sub(1));
        dst[..n].copy_from_slice(&bytes[..n]);
        if n < dst.len() {
            dst[n] = 0;
        }
    }

    fn build_synthetic_hwinfo_shm(
        sensors: &[&str],
        readings: &[(u32, u32, &str, &str, f64)],
    ) -> Vec<u8> {
        const S_SIZE: usize = 264;
        const R_SIZE: usize = 316;
        let s_off = 44usize;
        let r_off = s_off + sensors.len() * S_SIZE;
        let total = r_off + readings.len() * R_SIZE;
        let mut buf = vec![0u8; total];

        buf[0..4].copy_from_slice(&HWINFO_SHM_SIGNATURE.to_le_bytes());
        buf[4..8].copy_from_slice(&1u32.to_le_bytes());
        buf[20..24].copy_from_slice(&(s_off as u32).to_le_bytes());
        buf[24..28].copy_from_slice(&(S_SIZE as u32).to_le_bytes());
        buf[28..32].copy_from_slice(&(sensors.len() as u32).to_le_bytes());
        buf[32..36].copy_from_slice(&(r_off as u32).to_le_bytes());
        buf[36..40].copy_from_slice(&(R_SIZE as u32).to_le_bytes());
        buf[40..44].copy_from_slice(&(readings.len() as u32).to_le_bytes());

        for (i, name) in sensors.iter().enumerate() {
            let base = s_off + i * S_SIZE;
            put_fixed_str(&mut buf[base + 8..base + 136], name);
            put_fixed_str(&mut buf[base + 136..base + 264], name);
        }

        for (i, &(rtype, sidx, label, unit, val)) in readings.iter().enumerate() {
            let base = r_off + i * R_SIZE;
            buf[base..base + 4].copy_from_slice(&rtype.to_le_bytes());
            buf[base + 4..base + 8].copy_from_slice(&sidx.to_le_bytes());
            put_fixed_str(&mut buf[base + 12..base + 140], label);
            put_fixed_str(&mut buf[base + 140..base + 268], label);
            put_fixed_str(&mut buf[base + 268..base + 284], unit);
            buf[base + 284..base + 292].copy_from_slice(&val.to_le_bytes());
        }

        buf
    }

    #[test]
    fn parses_synthetic_hwinfo_shm_for_cpu_gpu_and_motherboard_thermals() {
        let buf = build_synthetic_hwinfo_shm(
            &[
                "CPU [#0]: AMD Ryzen 9 9950X: Enhanced",
                "ASUS ROG CROSSHAIR X870E HERO (Nuvoton NCT6799D)",
                "GPU [#0]: NVIDIA GeForce RTX 5070",
            ],
            &[
                (HWINFO_TYPE_TEMP, 0, "CPU (Tctl/Tdie)", "C", 74.5),
                (HWINFO_TYPE_TEMP, 0, "CPU CCD1 (Tdie)", "C", 75.2),
                (HWINFO_TYPE_TEMP, 0, "CPU CCD2 (Tdie)", "C", 71.0),
                (HWINFO_TYPE_POWER, 0, "CPU Package Power", "W", 162.4),
                (
                    HWINFO_TYPE_CLOCK,
                    0,
                    "Core 0 Effective Clock",
                    "MHz",
                    5420.0,
                ),
                (
                    HWINFO_TYPE_CLOCK,
                    0,
                    "Core 1 Effective Clock",
                    "MHz",
                    5380.0,
                ),
                (HWINFO_TYPE_TEMP, 1, "Motherboard", "C", 39.5),
                (HWINFO_TYPE_TEMP, 1, "Chipset", "C", 52.0),
                (HWINFO_TYPE_TEMP, 2, "GPU Temperature", "C", 66.0),
                (HWINFO_TYPE_POWER, 2, "GPU Power", "W", 215.0),
                (HWINFO_TYPE_CLOCK, 2, "GPU Clock", "MHz", 2790.0),
                (HWINFO_TYPE_USAGE, 2, "GPU Core Load", "%", 98.0),
                (HWINFO_TYPE_USAGE, 2, "GPU Fan1", "%", 52.0),
            ],
        );

        let snap = parse_hwinfo_shm_bytes(&buf).expect("valid HWiNFO SHM snapshot");
        assert_eq!(snap.source, Some(HWINFO_SHM_SOURCE));
        assert!(snap.prefers_over_generic_cpu_thermal());
        assert!((snap.cpu_temp_c.unwrap() - 74.5).abs() < 1e-6);
        assert!((snap.cpu_ccd_delta_c.unwrap() - 4.2).abs() < 1e-6);
        assert!((snap.cpu_power_w.unwrap() - 162.4).abs() < 1e-6);
        assert!((snap.cpu_effective_clock_mhz.unwrap() - 5400.0).abs() < 1e-6);
        assert!((snap.board_temp_c.unwrap() - 39.5).abs() < 1e-6);
        assert!((snap.gpu_temp_c.unwrap() - 66.0).abs() < 1e-6);
        assert!((snap.gpu_power_w.unwrap() - 215.0).abs() < 1e-6);
        assert!((snap.gpu_clock_mhz.unwrap() - 2790.0).abs() < 1e-6);
        assert!((snap.gpu_util_pct.unwrap() - 98.0).abs() < 1e-6);
        assert!((snap.gpu_fan_pct.unwrap() - 52.0).abs() < 1e-6);
    }

    #[test]
    fn rejects_invalid_or_truncated_hwinfo_shm_payloads() {
        assert!(parse_hwinfo_shm_bytes(&[]).is_none());
        assert!(parse_hwinfo_shm_bytes(&[0u8; 64]).is_none());
        let mut bad =
            build_synthetic_hwinfo_shm(&["CPU"], &[(HWINFO_TYPE_TEMP, 0, "CPU", "C", 55.0)]);
        bad[0] = 0xFF;
        assert!(parse_hwinfo_shm_bytes(&bad).is_none());
    }

    #[test]
    fn classifies_lhm_wmi_rows_and_acpi_thermal_zones() {
        let rows = vec![
            LhmWmiRow {
                identifier: "/amdcpu/0/temperature/2".into(),
                name: "Core (Tctl/Tdie)".into(),
                sensor_type: "Temperature".into(),
                value: 71.2,
            },
            LhmWmiRow {
                identifier: "/amdcpu/0/temperature/3".into(),
                name: "CCD1 (Tdie)".into(),
                sensor_type: "Temperature".into(),
                value: 71.0,
            },
            LhmWmiRow {
                identifier: "/amdcpu/0/temperature/4".into(),
                name: "CCD2 (Tdie)".into(),
                sensor_type: "Temperature".into(),
                value: 68.5,
            },
            LhmWmiRow {
                identifier: "/amdcpu/0/power/0".into(),
                name: "Package".into(),
                sensor_type: "Power".into(),
                value: 145.0,
            },
            LhmWmiRow {
                identifier: "/lpc/nct6798d/temperature/1".into(),
                name: "Motherboard".into(),
                sensor_type: "Temperature".into(),
                value: 38.0,
            },
            LhmWmiRow {
                identifier: "/gpu-nvidia/0/temperature/0".into(),
                name: "GPU Core".into(),
                sensor_type: "Temperature".into(),
                value: 63.0,
            },
        ];

        let snap = classify_lhm_wmi_rows(&rows).expect("LHM snapshot");
        assert_eq!(snap.source, Some(LHM_WMI_SOURCE));
        assert!((snap.cpu_temp_c.unwrap() - 71.2).abs() < 1e-6);
        assert!((snap.cpu_ccd_delta_c.unwrap() - 2.5).abs() < 1e-6);
        assert!((snap.cpu_power_w.unwrap() - 145.0).abs() < 1e-6);
        assert!((snap.board_temp_c.unwrap() - 38.0).abs() < 1e-6);
        assert!((snap.gpu_temp_c.unwrap() - 63.0).abs() < 1e-6);

        let (cpu_c, board_c) = classify_thermal_zones(&[
            (r"ACPI\ThermalZone\CPUZ_0".into(), 64.5),
            (r"ACPI\ThermalZone\SYSZ_0".into(), 39.0),
        ]);
        assert!((cpu_c.unwrap() - 64.5).abs() < 1e-6);
        assert!((board_c.unwrap() - 39.0).abs() < 1e-6);

        let (cpu_anon, board_anon) = classify_thermal_zones(&[
            (r"ACPI\ThermalZone\TZ00_0".into(), 58.0),
            (r"ACPI\ThermalZone\TZ01_0".into(), 37.5),
        ]);
        assert!((cpu_anon.unwrap() - 58.0).abs() < 1e-6);
        assert!((board_anon.unwrap() - 37.5).abs() < 1e-6);
    }
}
