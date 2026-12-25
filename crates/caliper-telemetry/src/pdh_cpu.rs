//! Best-effort live CPU, memory, power, and thermal sensor collector.
//!
//! On Windows this module uses PDH/PCW (`PdhAddEnglishCounterW`),
//! `CallNtPowerInformation(ProcessorInformation)`, and `GlobalMemoryStatusEx`.
//! Missing counters, restricted permissions, or non-Windows platforms degrade
//! gracefully to `None` and never panic.

use caliper_core::TelemetrySample;
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;

/// Raw instantaneous snapshot collected by the host sensor backend.
#[derive(Debug, Clone, Default)]
pub struct CpuSensorSnapshot {
    pub cpu_util_pct: Option<f64>,
    pub cpu_clock_mhz: Option<f64>,
    pub cpu_effective_clock_mhz: Option<f64>,
    pub cpu_temp_c: Option<f64>,
    pub cpu_power_w: Option<f64>,
    pub mem_used_gib: Option<f64>,
    pub per_core_util_pct: Vec<f64>,
    pub per_core_clock_mhz: Vec<f64>,
}

impl CpuSensorSnapshot {
    pub fn into_sample(self, workload_id: Option<&str>, elapsed_ms: u64) -> TelemetrySample {
        TelemetrySample {
            timestamp_utc: utc_now_rfc3339(),
            elapsed_ms,
            workload_id: workload_id.map(ToString::to_string),
            cpu_util_pct: self.cpu_util_pct,
            cpu_clock_mhz: self.cpu_clock_mhz,
            cpu_effective_clock_mhz: self.cpu_effective_clock_mhz,
            cpu_temp_c: self.cpu_temp_c,
            cpu_power_w: self.cpu_power_w,
            mem_used_gib: self.mem_used_gib,
            per_core_util_pct: self.per_core_util_pct,
            per_core_clock_mhz: self.per_core_clock_mhz,
            ..Default::default()
        }
    }
}

pub(crate) fn utc_now_rfc3339() -> String {
    OffsetDateTime::now_utc()
        .format(&Rfc3339)
        .unwrap_or_else(|_| "1970-01-01T00:00:00Z".into())
}

/// Cumulative OS-wide CPU time counters (100-ns ticks on Windows `GetSystemTimes`).
///
/// Note: on Windows `kernel` includes `idle` time, so total elapsed CPU time across all cores
/// is `delta_kernel + delta_user` and busy time is `delta_total - delta_idle`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct SystemCpuTimes {
    pub idle: u64,
    pub kernel: u64,
    pub user: u64,
}

/// Computes true CPU busy-time utilization percentage (`0.0..=100.0`) from two cumulative
/// [`SystemCpuTimes`] snapshots, independent of CPU boost/throttle clock scaling (WP-508).
pub(crate) fn compute_system_times_util_pct(
    prev: SystemCpuTimes,
    cur: SystemCpuTimes,
) -> Option<f64> {
    let d_idle = cur.idle.checked_sub(prev.idle)?;
    let d_kernel = cur.kernel.checked_sub(prev.kernel)?;
    let d_user = cur.user.checked_sub(prev.user)?;
    let d_total = d_kernel.checked_add(d_user)?;
    if d_total == 0 {
        return None;
    }
    let d_busy = d_total.saturating_sub(d_idle);
    let pct = (d_busy as f64 / d_total as f64) * 100.0;
    pct.is_finite().then(|| pct.clamp(0.0, 100.0))
}

/// Parses a Windows PDH `Processor Information` instance name into a deterministic
/// `(processor_group, logical_index)` sort key, excluding `_Total` rollups.
pub(crate) fn parse_core_instance_key(name: &str) -> Option<(u32, u32)> {
    let trimmed = name.trim();
    if trimmed.is_empty() || trimmed.contains("_Total") {
        return None;
    }
    if let Some((group, core)) = trimmed.split_once(',') {
        let g = group.trim().parse::<u32>().ok()?;
        let c = core.trim().parse::<u32>().ok()?;
        return Some((g, c));
    }
    trimmed.parse::<u32>().ok().map(|c| (0, c))
}

/// Filters and sorts per-core PDH `(instance_name, value)` entries in logical core order.
pub(crate) fn extract_ordered_core_values(
    items: Vec<(String, f64)>,
    clamp_max: Option<f64>,
) -> Vec<f64> {
    let mut keyed: Vec<((u32, u32), f64)> = items
        .into_iter()
        .filter_map(|(name, value)| {
            if !value.is_finite() {
                return None;
            }
            let key = parse_core_instance_key(&name)?;
            let clamped = match clamp_max {
                Some(hi) => value.clamp(0.0, hi),
                None => value.max(0.0),
            };
            Some((key, clamped))
        })
        .collect();
    keyed.sort_by_key(|(k, _)| *k);
    keyed.into_iter().map(|(_, v)| v).collect()
}

/// Converts PDH thermal readings (high-precision tenths-of-Kelvin or whole Kelvin)
/// into a valid CPU Celsius reading (`5.0..=125.0 °C`), excluding board/ambient zones.
pub(crate) fn extract_cpu_thermal_zone_celsius(
    items: &[(String, f64)],
    tenths_of_kelvin: bool,
) -> Option<f64> {
    let zones: Vec<(String, f64)> = items
        .iter()
        .filter_map(|(name, raw)| {
            if !raw.is_finite() || *raw <= 0.0 {
                return None;
            }
            let celsius = if tenths_of_kelvin {
                (*raw / 10.0) - 273.15
            } else {
                *raw - 273.15
            };
            Some((name.clone(), celsius))
        })
        .collect();
    crate::privileged_sensors::classify_cpu_thermal_zone(&zones)
}

/// Converts PDH thermal readings (high-precision tenths-of-Kelvin or whole Kelvin)
/// into valid Celsius readings (`5.0..=125.0 °C`), picking the hottest valid zone.
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) fn extract_thermal_celsius(
    items: &[(String, f64)],
    tenths_of_kelvin: bool,
) -> Option<f64> {
    let mut peak: Option<f64> = None;
    for (_, raw) in items {
        if !raw.is_finite() || *raw <= 0.0 {
            continue;
        }
        let celsius = if tenths_of_kelvin {
            (*raw / 10.0) - 273.15
        } else {
            *raw - 273.15
        };
        if (5.0..=125.0).contains(&celsius) {
            peak = Some(peak.map_or(celsius, |cur| cur.max(celsius)));
        }
    }
    peak
}

/// Converts Windows `\Power Meter(*)\Power` counter values (reported in milliwatts)
/// to watts, preferring `_Total` when present.
pub(crate) fn extract_power_meter_watts(items: &[(String, f64)]) -> Option<f64> {
    let mut total_mw: Option<f64> = None;
    let mut sum_mw = 0.0_f64;
    let mut count = 0_usize;

    for (name, mw) in items {
        if !mw.is_finite() || *mw <= 0.0 {
            continue;
        }
        if name.trim().eq_ignore_ascii_case("_total") {
            total_mw = Some(*mw);
        } else {
            sum_mw += *mw;
            count += 1;
        }
    }

    let selected_mw = total_mw.or_else(|| (count > 0).then_some(sum_mw))?;
    let watts = selected_mw / 1000.0;
    if watts > 0.1 && watts < 2000.0 {
        Some(watts)
    } else {
        None
    }
}

#[cfg(target_os = "windows")]
mod imp {
    use super::{
        CpuSensorSnapshot, SystemCpuTimes, compute_system_times_util_pct,
        extract_cpu_thermal_zone_celsius, extract_ordered_core_values, extract_power_meter_watts,
    };
    use std::mem::{size_of, zeroed};
    use std::ptr;
    use std::thread;
    use windows_sys::Win32::Foundation::{ERROR_SUCCESS, FILETIME};
    use windows_sys::Win32::System::Performance::{
        PDH_CSTATUS_NEW_DATA, PDH_CSTATUS_VALID_DATA, PDH_FMT_COUNTERVALUE,
        PDH_FMT_COUNTERVALUE_ITEM_W, PDH_FMT_DOUBLE, PDH_HCOUNTER, PDH_HQUERY, PDH_MORE_DATA,
        PdhAddEnglishCounterW, PdhCloseQuery, PdhCollectQueryData, PdhGetFormattedCounterArrayW,
        PdhGetFormattedCounterValue, PdhOpenQueryW,
    };
    use windows_sys::Win32::System::Power::{
        CallNtPowerInformation, PROCESSOR_POWER_INFORMATION, ProcessorInformation,
    };
    use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
    use windows_sys::Win32::System::Threading::GetSystemTimes;

    /// PDH format flag preventing rate counters (such as `% Processor Performance`)
    /// from being capped at 100%, enabling turbo boost frequency calculation.
    const PDH_FMT_NOCAP100: u32 = 0x0000_8000;

    #[derive(Debug, Default)]
    struct PowerInfoFallback {
        base_mhz: Option<f64>,
        current_mhz: Option<f64>,
        per_core_mhz: Vec<f64>,
    }

    fn filetime_to_u64(ft: FILETIME) -> u64 {
        (u64::from(ft.dwHighDateTime) << 32) | u64::from(ft.dwLowDateTime)
    }

    fn query_system_cpu_times() -> Option<SystemCpuTimes> {
        let mut idle: FILETIME = unsafe { zeroed() };
        let mut kernel: FILETIME = unsafe { zeroed() };
        let mut user: FILETIME = unsafe { zeroed() };
        let ok = unsafe { GetSystemTimes(&mut idle, &mut kernel, &mut user) };
        if ok == 0 {
            return None;
        }
        Some(SystemCpuTimes {
            idle: filetime_to_u64(idle),
            kernel: filetime_to_u64(kernel),
            user: filetime_to_u64(user),
        })
    }

    /// RAII Windows PDH/PCW query handle collecting CPU, memory, power, and thermal metrics.
    pub struct PdhCpuCollector {
        query: PDH_HQUERY,
        total_util: Option<PDH_HCOUNTER>,
        per_core_util: Option<PDH_HCOUNTER>,
        base_freq: Option<PDH_HCOUNTER>,
        total_perf: Option<PDH_HCOUNTER>,
        per_core_perf: Option<PDH_HCOUNTER>,
        power_meter: Option<PDH_HCOUNTER>,
        thermal_hp: Option<PDH_HCOUNTER>,
        thermal_std: Option<PDH_HCOUNTER>,
        fallback_base_mhz: Option<f64>,
        prev_sys_times: Option<SystemCpuTimes>,
    }

    impl PdhCpuCollector {
        /// Opens a PDH query, registers available English counters, and captures the
        /// initial baseline sample required for two-point rate counters.
        pub fn open() -> Option<Self> {
            let mut query: PDH_HQUERY = ptr::null_mut();
            let status = unsafe { PdhOpenQueryW(ptr::null(), 0, &mut query) };
            if status != ERROR_SUCCESS || query.is_null() {
                return None;
            }

            // Use true busy-time `% Processor Time` rather than `% Processor Utility` (which
            // scales busy time by `actual_clock / base_clock` and under-reports 100% load during
            // downclocked AVX-512 burns).
            let total_util =
                add_english_counter(query, r"\Processor Information(_Total)\% Processor Time")
                    .or_else(|| add_english_counter(query, r"\Processor(_Total)\% Processor Time"));
            let per_core_util =
                add_english_counter(query, r"\Processor Information(*)\% Processor Time")
                    .or_else(|| add_english_counter(query, r"\Processor(*)\% Processor Time"));
            let base_freq =
                add_english_counter(query, r"\Processor Information(_Total)\Processor Frequency");
            let total_perf = add_english_counter(
                query,
                r"\Processor Information(_Total)\% Processor Performance",
            );
            let per_core_perf =
                add_english_counter(query, r"\Processor Information(*)\% Processor Performance");
            let power_meter = add_english_counter(query, r"\Power Meter(*)\Power");
            let thermal_hp = add_english_counter(
                query,
                r"\Thermal Zone Information(*)\High Precision Temperature",
            );
            let thermal_std =
                add_english_counter(query, r"\Thermal Zone Information(*)\Temperature");

            let fallback_base_mhz = query_nt_power_info().and_then(|info| info.base_mhz);
            let prev_sys_times = query_system_cpu_times();

            // Capture baseline point for rate counters.
            let _ = unsafe { PdhCollectQueryData(query) };

            Some(Self {
                query,
                total_util,
                per_core_util,
                base_freq,
                total_perf,
                per_core_perf,
                power_meter,
                thermal_hp,
                thermal_std,
                fallback_base_mhz,
                prev_sys_times,
            })
        }

        /// Collects a new PDH sample delta plus physical memory usage.
        pub fn collect_snapshot(&mut self) -> CpuSensorSnapshot {
            let pdh_ok = unsafe { PdhCollectQueryData(self.query) } == ERROR_SUCCESS;
            let mem_used_gib = query_memory_used_gib();
            let power_fallback = query_nt_power_info();

            let kernel_util_pct = query_system_cpu_times().and_then(|cur| {
                let pct = self
                    .prev_sys_times
                    .and_then(|prev| compute_system_times_util_pct(prev, cur));
                self.prev_sys_times = Some(cur);
                pct
            });

            if !pdh_ok {
                return CpuSensorSnapshot {
                    cpu_util_pct: kernel_util_pct,
                    cpu_clock_mhz: power_fallback.as_ref().and_then(|p| p.current_mhz),
                    mem_used_gib,
                    per_core_clock_mhz: power_fallback.map(|p| p.per_core_mhz).unwrap_or_default(),
                    ..Default::default()
                };
            }

            let pdh_util_pct = self
                .total_util
                .and_then(|c| read_scalar_counter(c, PDH_FMT_DOUBLE))
                .map(|v| v.clamp(0.0, 100.0));
            let cpu_util_pct = kernel_util_pct.or(pdh_util_pct);

            let per_core_util_pct = self
                .per_core_util
                .map(|c| {
                    extract_ordered_core_values(read_array_counter(c, PDH_FMT_DOUBLE), Some(100.0))
                })
                .unwrap_or_default();

            let base_mhz = self
                .base_freq
                .and_then(|c| read_scalar_counter(c, PDH_FMT_DOUBLE))
                .filter(|&v| v > 100.0)
                .or(self.fallback_base_mhz)
                .or_else(|| power_fallback.as_ref().and_then(|p| p.base_mhz));

            let per_core_perf_pct = self
                .per_core_perf
                .map(|c| {
                    extract_ordered_core_values(
                        read_array_counter(c, PDH_FMT_DOUBLE | PDH_FMT_NOCAP100),
                        None,
                    )
                })
                .unwrap_or_default();

            let per_core_clock_mhz =
                if let (Some(base), false) = (base_mhz, per_core_perf_pct.is_empty()) {
                    per_core_perf_pct
                        .iter()
                        .map(|&pct| base * (pct / 100.0))
                        .collect()
                } else {
                    power_fallback
                        .as_ref()
                        .map(|p| p.per_core_mhz.clone())
                        .unwrap_or_default()
                };

            let total_perf_pct = self
                .total_perf
                .and_then(|c| read_scalar_counter(c, PDH_FMT_DOUBLE | PDH_FMT_NOCAP100))
                .filter(|&v| v > 0.0);

            let cpu_clock_mhz = match (base_mhz, total_perf_pct) {
                (Some(base), Some(pct)) => Some(base * (pct / 100.0)),
                _ if !per_core_clock_mhz.is_empty() => {
                    let sum: f64 = per_core_clock_mhz.iter().sum();
                    Some(sum / per_core_clock_mhz.len() as f64)
                }
                _ => power_fallback.as_ref().and_then(|p| p.current_mhz),
            };

            let cpu_power_w = self
                .power_meter
                .and_then(|c| extract_power_meter_watts(&read_array_counter(c, PDH_FMT_DOUBLE)));

            let hp_cpu = self.thermal_hp.and_then(|c| {
                extract_cpu_thermal_zone_celsius(&read_array_counter(c, PDH_FMT_DOUBLE), true)
            });
            let cpu_temp_c = hp_cpu.or_else(|| {
                self.thermal_std.and_then(|c| {
                    extract_cpu_thermal_zone_celsius(&read_array_counter(c, PDH_FMT_DOUBLE), false)
                })
            });

            CpuSensorSnapshot {
                cpu_util_pct,
                cpu_clock_mhz,
                cpu_effective_clock_mhz: None,
                cpu_temp_c,
                cpu_power_w,
                mem_used_gib,
                per_core_util_pct,
                per_core_clock_mhz,
            }
        }
    }

    impl Drop for PdhCpuCollector {
        fn drop(&mut self) {
            if !self.query.is_null() {
                unsafe {
                    let _ = PdhCloseQuery(self.query);
                }
                self.query = ptr::null_mut();
            }
        }
    }

    fn to_wide_null(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    pub(crate) fn add_english_counter(query: PDH_HQUERY, path: &str) -> Option<PDH_HCOUNTER> {
        let wide = to_wide_null(path);
        let mut counter: PDH_HCOUNTER = ptr::null_mut();
        let status = unsafe { PdhAddEnglishCounterW(query, wide.as_ptr(), 0, &mut counter) };
        if status == ERROR_SUCCESS && !counter.is_null() {
            Some(counter)
        } else {
            None
        }
    }

    fn read_scalar_counter(counter: PDH_HCOUNTER, format: u32) -> Option<f64> {
        let mut value = PDH_FMT_COUNTERVALUE::default();
        let status =
            unsafe { PdhGetFormattedCounterValue(counter, format, ptr::null_mut(), &mut value) };
        if status != ERROR_SUCCESS
            || !matches!(value.CStatus, PDH_CSTATUS_VALID_DATA | PDH_CSTATUS_NEW_DATA)
        {
            return None;
        }
        let v = unsafe { value.Anonymous.doubleValue };
        v.is_finite().then_some(v)
    }

    pub(crate) fn read_array_counter(counter: PDH_HCOUNTER, format: u32) -> Vec<(String, f64)> {
        let mut buf_size = 0u32;
        let mut item_count = 0u32;
        let status = unsafe {
            PdhGetFormattedCounterArrayW(
                counter,
                format,
                &mut buf_size,
                &mut item_count,
                ptr::null_mut(),
            )
        };
        if status != PDH_MORE_DATA || buf_size == 0 {
            return Vec::new();
        }

        // Allocate 8-byte aligned storage for PDH_FMT_COUNTERVALUE_ITEM_W records.
        let words = (buf_size as usize).div_ceil(size_of::<u64>());
        let mut aligned_buf = vec![0u64; words];
        let status = unsafe {
            PdhGetFormattedCounterArrayW(
                counter,
                format,
                &mut buf_size,
                &mut item_count,
                aligned_buf
                    .as_mut_ptr()
                    .cast::<PDH_FMT_COUNTERVALUE_ITEM_W>(),
            )
        };
        if status != ERROR_SUCCESS || item_count == 0 {
            return Vec::new();
        }

        let count = item_count as usize;
        let needed_bytes = count.saturating_mul(size_of::<PDH_FMT_COUNTERVALUE_ITEM_W>());
        if needed_bytes > aligned_buf.len().saturating_mul(size_of::<u64>()) {
            return Vec::new();
        }

        let items = unsafe {
            std::slice::from_raw_parts(
                aligned_buf.as_ptr().cast::<PDH_FMT_COUNTERVALUE_ITEM_W>(),
                count,
            )
        };

        let mut out = Vec::with_capacity(count);
        for item in items {
            if !matches!(
                item.FmtValue.CStatus,
                PDH_CSTATUS_VALID_DATA | PDH_CSTATUS_NEW_DATA
            ) || item.szName.is_null()
            {
                continue;
            }
            let val = unsafe { item.FmtValue.Anonymous.doubleValue };
            if !val.is_finite() {
                continue;
            }
            let name = unsafe { wide_ptr_to_string(item.szName) };
            out.push((name, val));
        }
        out
    }

    /// Reads a NUL-terminated UTF-16 string from a valid PDH-owned pointer.
    unsafe fn wide_ptr_to_string(ptr: *const u16) -> String {
        let mut len = 0usize;
        // Guard against malformed strings with a reasonable cap.
        while len < 1024 {
            let ch = unsafe { *ptr.add(len) };
            if ch == 0 {
                break;
            }
            len += 1;
        }
        let slice = unsafe { std::slice::from_raw_parts(ptr, len) };
        String::from_utf16_lossy(slice)
    }

    fn query_nt_power_info() -> Option<PowerInfoFallback> {
        let logical_cpus = thread::available_parallelism()
            .map(|n| n.get())
            .unwrap_or(1)
            .max(1);
        let mut infos: Vec<PROCESSOR_POWER_INFORMATION> =
            vec![unsafe { zeroed::<PROCESSOR_POWER_INFORMATION>() }; logical_cpus];
        let byte_len = (infos.len() * size_of::<PROCESSOR_POWER_INFORMATION>()) as u32;

        let status = unsafe {
            CallNtPowerInformation(
                ProcessorInformation,
                ptr::null(),
                0,
                infos.as_mut_ptr().cast(),
                byte_len,
            )
        };
        if status != 0 {
            return None;
        }

        let mut max_sum = 0.0_f64;
        let mut max_cnt = 0_usize;
        let mut cur_sum = 0.0_f64;
        let mut cur_cnt = 0_usize;
        let mut per_core_mhz = Vec::with_capacity(infos.len());

        for info in &infos {
            if info.MaxMhz > 0 {
                max_sum += f64::from(info.MaxMhz);
                max_cnt += 1;
            }
            if info.CurrentMhz > 0 {
                cur_sum += f64::from(info.CurrentMhz);
                cur_cnt += 1;
                per_core_mhz.push(f64::from(info.CurrentMhz));
            }
        }

        Some(PowerInfoFallback {
            base_mhz: (max_cnt > 0).then_some(max_sum / max_cnt as f64),
            current_mhz: (cur_cnt > 0).then_some(cur_sum / cur_cnt as f64),
            per_core_mhz,
        })
    }

    pub fn query_memory_used_gib() -> Option<f64> {
        let mut status: MEMORYSTATUSEX = unsafe { zeroed() };
        status.dwLength = size_of::<MEMORYSTATUSEX>() as u32;
        if unsafe { GlobalMemoryStatusEx(&mut status) } == 0 {
            return None;
        }
        if status.ullTotalPhys < status.ullAvailPhys {
            return None;
        }
        let used = status.ullTotalPhys - status.ullAvailPhys;
        Some(used as f64 / (1024.0 * 1024.0 * 1024.0))
    }
}

#[cfg(not(target_os = "windows"))]
mod imp {
    use super::CpuSensorSnapshot;

    pub struct PdhCpuCollector;

    impl PdhCpuCollector {
        pub fn open() -> Option<Self> {
            None
        }

        pub fn collect_snapshot(&mut self) -> CpuSensorSnapshot {
            CpuSensorSnapshot::default()
        }
    }
}

pub use imp::PdhCpuCollector;

#[cfg(target_os = "windows")]
pub(crate) use imp::{add_english_counter, read_array_counter};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn computes_true_busy_time_cpu_utilization_boundaries() {
        let base = SystemCpuTimes {
            idle: 1_000,
            kernel: 1_500,
            user: 500,
        };
        // 100% busy (zero idle delta, regardless of clock frequency):
        let full = SystemCpuTimes {
            idle: 1_000,
            kernel: 1_700,
            user: 1_300,
        };
        assert!((compute_system_times_util_pct(base, full).unwrap() - 100.0).abs() < 1e-9);

        // 0% busy (pure idle: kernel delta == idle delta, user delta == 0):
        let idle = SystemCpuTimes {
            idle: 2_000,
            kernel: 2_500,
            user: 500,
        };
        assert!((compute_system_times_util_pct(base, idle).unwrap() - 0.0).abs() < 1e-9);

        // 25% busy (single-CCD 8T on 32T):
        let quarter = SystemCpuTimes {
            idle: 1_750,
            kernel: 2_260,
            user: 740,
        };
        assert!((compute_system_times_util_pct(base, quarter).unwrap() - 25.0).abs() < 1e-9);

        // Zero elapsed ticks -> None.
        assert_eq!(compute_system_times_util_pct(base, base), None);

        // Counter regression -> None.
        let regressed = SystemCpuTimes {
            idle: 900,
            kernel: 1_500,
            user: 500,
        };
        assert_eq!(compute_system_times_util_pct(base, regressed), None);

        // Idle delta slightly exceeding total due to timer skew clamps cleanly to 0%.
        let skew = SystemCpuTimes {
            idle: 1_200,
            kernel: 1_650,
            user: 500,
        };
        assert_eq!(compute_system_times_util_pct(base, skew), Some(0.0));
    }

    #[test]
    fn parses_and_orders_pdh_core_instance_keys() {
        assert_eq!(parse_core_instance_key("_Total"), None);
        assert_eq!(parse_core_instance_key("0,_Total"), None);
        assert_eq!(parse_core_instance_key("0,0"), Some((0, 0)));
        assert_eq!(parse_core_instance_key("0,15"), Some((0, 15)));
        assert_eq!(parse_core_instance_key("1,2"), Some((1, 2)));
        assert_eq!(parse_core_instance_key("7"), Some((0, 7)));

        let ordered = extract_ordered_core_values(
            vec![
                ("_Total".into(), 50.0),
                ("0,10".into(), 80.0),
                ("0,2".into(), 40.0),
                ("0,_Total".into(), 50.0),
                ("0,0".into(), 120.0),
            ],
            Some(100.0),
        );
        assert_eq!(ordered, vec![100.0, 40.0, 80.0]);
    }

    #[test]
    fn converts_power_meter_and_thermal_readings_safely() {
        let mw_items = vec![
            ("RAPL_Package0_PKG".into(), 95_500.0),
            ("_Total".into(), 112_000.0),
        ];
        assert!((extract_power_meter_watts(&mw_items).unwrap() - 112.0).abs() < 1e-9);
        assert_eq!(extract_power_meter_watts(&[("Zero".into(), 0.0)]), None);

        let hp_zones = vec![
            (r"\_TZ.TZ00".into(), 3185.0), // 45.35 C
            (r"\_TZ.TZ01".into(), 3350.0), // 61.85 C
            (r"\_TZ.BAD".into(), 0.0),
        ];
        let peak_c = extract_thermal_celsius(&hp_zones, true).unwrap();
        assert!((peak_c - 61.85).abs() < 1e-6);

        let std_zones = vec![(r"\_TZ.TZ00".into(), 320.0)]; // 46.85 C
        let std_c = extract_thermal_celsius(&std_zones, false).unwrap();
        assert!((std_c - 46.85).abs() < 1e-6);
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn windows_pdh_live_collector_smoke_never_panics() {
        let Some(mut collector) = PdhCpuCollector::open() else {
            return;
        };
        std::thread::sleep(std::time::Duration::from_millis(200));
        let snap = collector.collect_snapshot();
        assert!(snap.mem_used_gib.unwrap_or(0.0) > 0.1);
        if let Some(util) = snap.cpu_util_pct {
            assert!((0.0..=100.0).contains(&util));
        }
        if let Some(clk) = snap.cpu_clock_mhz {
            assert!(clk > 100.0 && clk < 12_000.0);
        }
    }
}
