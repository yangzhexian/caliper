//! Cross-vendor GPU telemetry collector: Windows DXGI/PDH fallback + optional dynamic AMD ADL,
//! unified with NVIDIA NVML behind `GpuTelemetryCollector`.
//!
//! Zero static SDK linking: `dxgi.dll` and optional `atiadlxx.dll` / `atiadlxy.dll`
//! are loaded dynamically at runtime via `LoadLibraryW` / `GetProcAddress`.
//! Missing DLLs, unsupported sensors, or non-Windows platforms degrade gracefully.

use crate::gpu_nvml::{
    GpuSensorSnapshot, NVML_BACKEND_NAME, NvmlGpuCollector, bytes_to_mib,
    filter_targets_non_nvidia, matches_adapter_filter,
};
use std::collections::BTreeMap;

/// Backend identifier when AMD ADL dynamic sensors are active.
pub const ADL_BACKEND_NAME: &str = "adl";

/// Backend identifier when generic Windows DXGI + PDH counters are active.
pub const DXGI_PDH_BACKEND_NAME: &str = "dxgi_pdh";

pub(crate) const VENDOR_AMD: u32 = 0x1002;
#[cfg(test)]
pub(crate) const VENDOR_NVIDIA: u32 = 0x10DE;
pub(crate) const VENDOR_INTEL: u32 = 0x8086;

/// Metadata for a DXGI hardware/software adapter used for vendor-aware selection.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct DxgiAdapterInfo {
    pub name: String,
    pub vendor_id: u32,
    pub dedicated_video_memory: u64,
    pub luid_high: i32,
    pub luid_low: u32,
    pub is_software: bool,
}

impl DxgiAdapterInfo {
    /// Formats the Windows PDH GPU counter LUID fragment (`luid_0xHHHHHHHH_0xLLLLLLLL`).
    pub(crate) fn pdh_luid_token(&self) -> String {
        format!(
            "luid_0x{:08x}_0x{:08x}",
            self.luid_high as u32, self.luid_low
        )
    }

    pub(crate) fn is_amd(&self) -> bool {
        let lower = self.name.to_ascii_lowercase();
        self.vendor_id == VENDOR_AMD || lower.contains("amd") || lower.contains("radeon")
    }
}

/// Logical backend preference order used for deterministic unit testing and dispatch.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum GpuBackendPreference {
    Nvml,
    Adl,
    DxgiPdh,
}

/// Computes the ordered backend probe strategy given an optional `--gpu <filter>` and vendor hint.
pub(crate) fn plan_backend_order(
    filter: Option<&str>,
    adapter_vendor_id: Option<u32>,
) -> Vec<GpuBackendPreference> {
    if filter_targets_non_nvidia(filter) {
        let lower = filter.unwrap_or_default().to_ascii_lowercase();
        let targets_intel = adapter_vendor_id == Some(VENDOR_INTEL)
            || lower.contains("intel")
            || lower.contains("arc")
            || lower.contains("iris")
            || lower.contains("uhd");
        if targets_intel {
            vec![GpuBackendPreference::DxgiPdh]
        } else {
            vec![GpuBackendPreference::Adl, GpuBackendPreference::DxgiPdh]
        }
    } else {
        vec![
            GpuBackendPreference::Nvml,
            GpuBackendPreference::Adl,
            GpuBackendPreference::DxgiPdh,
        ]
    }
}

/// Selects the best DXGI adapter index, preferring discrete hardware GPUs by default
/// or matching `gpu_adapter_filter` (case-insensitive substring).
pub(crate) fn select_dxgi_adapter_index(
    adapters: &[DxgiAdapterInfo],
    gpu_adapter_filter: Option<&str>,
) -> Option<usize> {
    let filter = gpu_adapter_filter.map(str::trim).filter(|s| !s.is_empty());
    let mut best: Option<(usize, u8, u64)> = None;

    for (idx, adapter) in adapters.iter().enumerate() {
        if filter.is_some() && !matches_adapter_filter(&adapter.name, filter) {
            continue;
        }
        // Higher tier wins: hardware discrete/integrated > software/virtual adapters.
        let hw_tier = if adapter.is_software
            || adapter
                .name
                .to_ascii_lowercase()
                .contains("microsoft basic")
        {
            0
        } else {
            1
        };
        let score = (hw_tier, adapter.dedicated_video_memory);
        match best {
            Some((_, best_tier, best_vram)) if score <= (best_tier, best_vram) => {}
            _ => best = Some((idx, hw_tier, adapter.dedicated_video_memory)),
        }
    }

    best.map(|(idx, _, _)| idx)
}

/// Extracts dedicated GPU memory usage (in MiB) from PDH `\GPU Adapter Memory(*)\Dedicated Usage`.
/// When `luid_token` is supplied, sums matching physical nodes for that adapter;
/// otherwise returns the largest single-adapter reading.
pub(crate) fn extract_pdh_gpu_mem_mib(
    items: &[(String, f64)],
    luid_token: Option<&str>,
) -> Option<f64> {
    let needle = luid_token.map(str::to_ascii_lowercase);
    let mut matched_sum = 0.0_f64;
    let mut matched_any = false;
    let mut max_bytes: Option<f64> = None;

    for (name, raw_bytes) in items {
        if !raw_bytes.is_finite() || *raw_bytes < 0.0 {
            continue;
        }
        if let Some(ref token) = needle {
            if name.to_ascii_lowercase().contains(token) {
                matched_sum += *raw_bytes;
                matched_any = true;
            }
        } else {
            max_bytes = Some(max_bytes.map_or(*raw_bytes, |cur| cur.max(*raw_bytes)));
        }
    }

    let bytes = if needle.is_some() {
        matched_any.then_some(matched_sum)?
    } else {
        max_bytes?
    };
    Some(bytes_to_mib(bytes as u64))
}

/// Extracts aggregate GPU utilization (`0..=100%`) from PDH `\GPU Engine(*)\Utilization Percentage`
/// by summing per-PID utilization per `(luid, phys, engine)` and taking the busiest engine.
pub(crate) fn extract_pdh_gpu_util_pct(
    items: &[(String, f64)],
    luid_token: Option<&str>,
) -> Option<f64> {
    let needle = luid_token.map(str::to_ascii_lowercase);
    let mut per_engine: BTreeMap<String, f64> = BTreeMap::new();

    for (name, val) in items {
        if !val.is_finite() || *val < 0.0 {
            continue;
        }
        let lower = name.to_ascii_lowercase();
        if let Some(ref token) = needle
            && !lower.contains(token)
        {
            continue;
        }
        let engine_key = match lower.find("luid_") {
            Some(pos) => lower[pos..].to_string(),
            None => lower,
        };
        *per_engine.entry(engine_key).or_insert(0.0) += *val;
    }

    per_engine
        .into_values()
        .reduce(f64::max)
        .map(|v| v.clamp(0.0, 100.0))
}

/// Converts AMD ADL millidegrees Celsius (`OverdriveN_Temperature_Get`) into °C.
pub(crate) fn adl_millidegrees_to_c(millideg: i32) -> Option<f64> {
    (1_000..=150_000)
        .contains(&millideg)
        .then(|| f64::from(millideg) / 1000.0)
}

/// Converts AMD ADL Overdrive6 Q8.8 power (`1/256` W) into watts.
pub(crate) fn adl_od6_power_to_watts(raw_q8: i32) -> Option<f64> {
    if raw_q8 <= 0 {
        return None;
    }
    let watts = f64::from(raw_q8) / 256.0;
    (watts > 0.1 && watts < 2000.0).then_some(watts)
}

/// Converts AMD ADL 10 kHz clock readings into MHz.
pub(crate) fn adl_10khz_to_mhz(val_10khz: i32) -> Option<f64> {
    if val_10khz <= 0 {
        return None;
    }
    let mhz = f64::from(val_10khz) / 100.0;
    (1.0..=10_000.0).contains(&mhz).then_some(mhz)
}

/// Raw sanitized metrics returned by optional AMD ADL queries.
#[derive(Debug, Clone, Default)]
pub(crate) struct AdlRawReadings {
    pub temp_c: Option<f64>,
    pub power_w: Option<f64>,
    pub clock_mhz: Option<f64>,
    pub fan_pct: Option<f64>,
    pub util_pct: Option<f64>,
}

impl AdlRawReadings {
    pub(crate) fn has_any_metric(&self) -> bool {
        self.temp_c.is_some()
            || self.power_w.is_some()
            || self.clock_mhz.is_some()
            || self.fan_pct.is_some()
            || self.util_pct.is_some()
    }
}

/// Merges optional AMD ADL readings with Windows DXGI/PDH memory & utilization fallback.
pub(crate) fn merge_adl_and_dxgi_snapshot(
    adapter_name: String,
    adl: Option<&AdlRawReadings>,
    dxgi_vram_mib: Option<f64>,
    pdh_vram_mib: Option<f64>,
    pdh_util_pct: Option<f64>,
) -> GpuSensorSnapshot {
    let has_adl = adl.is_some_and(AdlRawReadings::has_any_metric);
    GpuSensorSnapshot {
        adapter_name,
        backend: if has_adl {
            ADL_BACKEND_NAME
        } else {
            DXGI_PDH_BACKEND_NAME
        },
        gpu_temp_c: adl.and_then(|a| a.temp_c),
        gpu_power_w: adl.and_then(|a| a.power_w),
        gpu_clock_mhz: adl.and_then(|a| a.clock_mhz),
        gpu_mem_used_mib: dxgi_vram_mib.or(pdh_vram_mib),
        gpu_fan_pct: adl.and_then(|a| a.fan_pct),
        gpu_util_pct: adl.and_then(|a| a.util_pct).or(pdh_util_pct),
    }
}

#[cfg(target_os = "windows")]
mod imp {
    use super::{
        ADL_BACKEND_NAME, AdlRawReadings, DXGI_PDH_BACKEND_NAME, DxgiAdapterInfo, VENDOR_AMD,
        adl_10khz_to_mhz, adl_millidegrees_to_c, adl_od6_power_to_watts, extract_pdh_gpu_mem_mib,
        extract_pdh_gpu_util_pct, merge_adl_and_dxgi_snapshot, select_dxgi_adapter_index,
    };
    use crate::gpu_nvml::{
        GpuSensorSnapshot, bytes_to_mib, load_symbol, matches_adapter_filter, try_load_dll,
    };
    use crate::pdh_cpu::{add_english_counter, read_array_counter};
    use std::ffi::c_void;
    use std::mem::{size_of, transmute_copy, zeroed};
    use std::ptr;
    use windows_sys::Win32::Foundation::{ERROR_SUCCESS, FreeLibrary, HMODULE};
    use windows_sys::Win32::System::Performance::{
        PDH_FMT_DOUBLE, PDH_HCOUNTER, PDH_HQUERY, PdhCloseQuery, PdhCollectQueryData, PdhOpenQueryW,
    };
    use windows_sys::core::GUID;

    const DXGI_ADAPTER_FLAG_SOFTWARE: u32 = 2;
    const DXGI_MEMORY_SEGMENT_GROUP_LOCAL: i32 = 0;

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct DxgiLuid {
        low_part: u32,
        high_part: i32,
    }

    #[repr(C)]
    struct DxgiAdapterDesc1 {
        description: [u16; 128],
        vendor_id: u32,
        device_id: u32,
        sub_sys_id: u32,
        revision: u32,
        dedicated_video_memory: usize,
        dedicated_system_memory: usize,
        shared_system_memory: usize,
        adapter_luid: DxgiLuid,
        flags: u32,
    }

    #[repr(C)]
    #[derive(Default)]
    struct DxgiQueryVideoMemoryInfo {
        budget: u64,
        current_usage: u64,
        available_for_reservation: u64,
        current_reservation: u64,
    }

    // IID_IDXGIFactory1 = 770aae78-f26f-4dba-a829-253c83d1b387
    const IID_DXGI_FACTORY1: GUID = GUID {
        data1: 0x770a_ae78,
        data2: 0xf26f,
        data3: 0x4dba,
        data4: [0xa8, 0x29, 0x25, 0x3c, 0x83, 0xd1, 0xb3, 0x87],
    };

    // IID_IDXGIAdapter3 = 645967a4-1392-4310-a798-8053ce3e93fd
    const IID_DXGI_ADAPTER3: GUID = GUID {
        data1: 0x6459_67a4,
        data2: 0x1392,
        data3: 0x4310,
        data4: [0xa7, 0x98, 0x80, 0x53, 0xce, 0x3e, 0x93, 0xfd],
    };

    type FnCreateDxgiFactory1 = unsafe extern "system" fn(*const GUID, *mut *mut c_void) -> i32;
    type FnComQueryInterface =
        unsafe extern "system" fn(*mut c_void, *const GUID, *mut *mut c_void) -> i32;
    type FnComRelease = unsafe extern "system" fn(*mut c_void) -> u32;
    type FnEnumAdapters1 = unsafe extern "system" fn(*mut c_void, u32, *mut *mut c_void) -> i32;
    type FnGetDesc1 = unsafe extern "system" fn(*mut c_void, *mut DxgiAdapterDesc1) -> i32;
    type FnQueryVideoMemoryInfo =
        unsafe extern "system" fn(*mut c_void, u32, i32, *mut DxgiQueryVideoMemoryInfo) -> i32;

    unsafe fn com_vtable_fn<T: Copy>(obj: *mut c_void, slot: usize) -> T {
        let vtable = unsafe { *(obj.cast::<*const *const c_void>()) };
        let entry = unsafe { *vtable.add(slot) };
        unsafe { transmute_copy(&entry) }
    }

    unsafe fn com_release(obj: *mut c_void) {
        if !obj.is_null() {
            let release: FnComRelease = unsafe { com_vtable_fn(obj, 2) };
            let _ = unsafe { release(obj) };
        }
    }

    fn utf16_array_to_string(buf: &[u16]) -> String {
        let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
        String::from_utf16_lossy(&buf[..end]).trim().to_string()
    }

    fn enumerate_dxgi_adapter_handles(module: HMODULE) -> Vec<(DxgiAdapterInfo, *mut c_void)> {
        let Some(create_factory): Option<FnCreateDxgiFactory1> =
            (unsafe { load_symbol(module, b"CreateDXGIFactory1\0") })
        else {
            return Vec::new();
        };

        let mut factory: *mut c_void = ptr::null_mut();
        let hr = unsafe { create_factory(&IID_DXGI_FACTORY1, &mut factory) };
        if hr < 0 || factory.is_null() {
            return Vec::new();
        }

        let mut adapters: Vec<(DxgiAdapterInfo, *mut c_void)> = Vec::new();
        let enum_adapters1: FnEnumAdapters1 = unsafe { com_vtable_fn(factory, 12) };

        for idx in 0..32u32 {
            let mut adapter1: *mut c_void = ptr::null_mut();
            let rc = unsafe { enum_adapters1(factory, idx, &mut adapter1) };
            if rc < 0 || adapter1.is_null() {
                break;
            }
            let mut desc: DxgiAdapterDesc1 = unsafe { zeroed() };
            let get_desc1: FnGetDesc1 = unsafe { com_vtable_fn(adapter1, 10) };
            if unsafe { get_desc1(adapter1, &mut desc) } >= 0 {
                let info = DxgiAdapterInfo {
                    name: utf16_array_to_string(&desc.description),
                    vendor_id: desc.vendor_id,
                    dedicated_video_memory: desc.dedicated_video_memory as u64,
                    luid_high: desc.adapter_luid.high_part,
                    luid_low: desc.adapter_luid.low_part,
                    is_software: (desc.flags & DXGI_ADAPTER_FLAG_SOFTWARE) != 0,
                };
                adapters.push((info, adapter1));
            } else {
                unsafe { com_release(adapter1) };
            }
        }
        unsafe { com_release(factory) };
        adapters
    }

    /// Enumerates all DXGI adapters via dynamically loaded `dxgi.dll`.
    /// Never panics; returns an empty vector when `dxgi.dll` is unavailable.
    pub(crate) fn enumerate_dxgi_adapters() -> Vec<DxgiAdapterInfo> {
        let Some(module) = try_load_dll("dxgi.dll") else {
            return Vec::new();
        };
        let handles = enumerate_dxgi_adapter_handles(module);
        let mut out = Vec::with_capacity(handles.len());
        for (info, ptr_adapter) in handles {
            unsafe { com_release(ptr_adapter) };
            out.push(info);
        }
        unsafe {
            let _ = FreeLibrary(module);
        }
        out
    }

    /// Dynamic DXGI adapter handle (`dxgi.dll`) providing adapter metadata, LUID, and VRAM usage.
    struct DxgiGpuHandle {
        module: HMODULE,
        adapter3: *mut c_void,
        info: DxgiAdapterInfo,
    }

    impl DxgiGpuHandle {
        fn open(gpu_adapter_filter: Option<&str>) -> Option<Self> {
            let module = try_load_dll("dxgi.dll")?;
            let adapters = enumerate_dxgi_adapter_handles(module);
            if adapters.is_empty() {
                unsafe {
                    let _ = FreeLibrary(module);
                }
                return None;
            }

            let infos: Vec<DxgiAdapterInfo> = adapters.iter().map(|(i, _)| i.clone()).collect();
            let selected = select_dxgi_adapter_index(&infos, gpu_adapter_filter);

            let mut chosen: Option<(DxgiAdapterInfo, *mut c_void)> = None;
            for (idx, (info, ptr_adapter)) in adapters.into_iter().enumerate() {
                if Some(idx) == selected {
                    chosen = Some((info, ptr_adapter));
                } else {
                    unsafe { com_release(ptr_adapter) };
                }
            }

            let Some((info, adapter1)) = chosen else {
                unsafe {
                    let _ = FreeLibrary(module);
                }
                return None;
            };

            let mut adapter3: *mut c_void = ptr::null_mut();
            let qi: FnComQueryInterface = unsafe { com_vtable_fn(adapter1, 0) };
            let qi_hr = unsafe { qi(adapter1, &IID_DXGI_ADAPTER3, &mut adapter3) };
            unsafe { com_release(adapter1) };

            if qi_hr < 0 || adapter3.is_null() {
                adapter3 = ptr::null_mut();
            }

            Some(Self {
                module,
                adapter3,
                info,
            })
        }

        fn query_vram_used_mib(&self) -> Option<f64> {
            if self.adapter3.is_null() {
                return None;
            }
            let mut mem_info = DxgiQueryVideoMemoryInfo::default();
            let query_fn: FnQueryVideoMemoryInfo = unsafe { com_vtable_fn(self.adapter3, 14) };
            let hr = unsafe {
                query_fn(
                    self.adapter3,
                    0,
                    DXGI_MEMORY_SEGMENT_GROUP_LOCAL,
                    &mut mem_info,
                )
            };
            if hr >= 0 {
                Some(bytes_to_mib(mem_info.current_usage))
            } else {
                None
            }
        }
    }

    impl Drop for DxgiGpuHandle {
        fn drop(&mut self) {
            unsafe { com_release(self.adapter3) };
            self.adapter3 = ptr::null_mut();
            if !self.module.is_null() {
                unsafe {
                    let _ = FreeLibrary(self.module);
                }
                self.module = ptr::null_mut();
            }
        }
    }

    /// Windows PDH GPU memory & engine utilization collector (unprivileged, cross-vendor).
    struct PdhGpuCounters {
        query: PDH_HQUERY,
        dedicated_mem: Option<PDH_HCOUNTER>,
        engine_util: Option<PDH_HCOUNTER>,
    }

    impl PdhGpuCounters {
        fn open() -> Option<Self> {
            let mut query: PDH_HQUERY = ptr::null_mut();
            if unsafe { PdhOpenQueryW(ptr::null(), 0, &mut query) } != ERROR_SUCCESS
                || query.is_null()
            {
                return None;
            }

            let dedicated_mem =
                add_english_counter(query, r"\GPU Adapter Memory(*)\Dedicated Usage");
            let engine_util = add_english_counter(query, r"\GPU Engine(*)\Utilization Percentage");

            if dedicated_mem.is_none() && engine_util.is_none() {
                unsafe {
                    let _ = PdhCloseQuery(query);
                }
                return None;
            }

            let _ = unsafe { PdhCollectQueryData(query) };
            Some(Self {
                query,
                dedicated_mem,
                engine_util,
            })
        }

        fn collect(&mut self, luid_token: Option<&str>) -> (Option<f64>, Option<f64>) {
            if unsafe { PdhCollectQueryData(self.query) } != ERROR_SUCCESS {
                return (None, None);
            }
            let mem_mib = self.dedicated_mem.and_then(|c| {
                extract_pdh_gpu_mem_mib(&read_array_counter(c, PDH_FMT_DOUBLE), luid_token)
            });
            let util_pct = self.engine_util.and_then(|c| {
                extract_pdh_gpu_util_pct(&read_array_counter(c, PDH_FMT_DOUBLE), luid_token)
            });
            (mem_mib, util_pct)
        }
    }

    impl Drop for PdhGpuCounters {
        fn drop(&mut self) {
            if !self.query.is_null() {
                unsafe {
                    let _ = PdhCloseQuery(self.query);
                }
                self.query = ptr::null_mut();
            }
        }
    }

    // --- Optional Runtime-Loaded AMD ADL (`atiadlxx.dll` / `atiadlxy.dll`) ---

    const ADL_OK: i32 = 0;
    const ADL_PMLOG_MAX_SENSORS: usize = 256;
    const ADL_PMLOG_CLK_GFXCLK: usize = 1;
    const ADL_PMLOG_TEMPERATURE_EDGE: usize = 11;
    const ADL_PMLOG_TEMPERATURE_HOTSPOT: usize = 12;
    const ADL_PMLOG_FAN_PERCENTAGE: usize = 19;
    const ADL_PMLOG_INFO_ACTIVITY_GFX: usize = 20;
    const ADL_PMLOG_GFX_POWER: usize = 25;
    const ADL_PMLOG_SOC_POWER: usize = 27;
    const ADL_PMLOG_ASIC_POWER: usize = 28;
    const ADL_PMLOG_BOARD_POWER: usize = 39;
    const ADL_ODN_TEMP_EDGE: i32 = 1;
    const ADL_OD6_POWER_TOTAL: i32 = 0;
    const ADL_FAN_SPEED_TYPE_PERCENT: i32 = 1;

    unsafe extern "C" {
        fn malloc(size: usize) -> *mut c_void;
    }

    unsafe extern "C" fn adl_malloc_callback(size: i32) -> *mut c_void {
        if size <= 0 {
            ptr::null_mut()
        } else {
            unsafe { malloc(size as usize) }
        }
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct AdlAdapterInfo {
        size: i32,
        adapter_index: i32,
        udid: [u8; 256],
        bus_number: i32,
        device_number: i32,
        function_number: i32,
        vendor_id: i32,
        adapter_name: [u8; 256],
        display_name: [u8; 256],
        present: i32,
        exist: i32,
        driver_path: [u8; 256],
        driver_path_ext: [u8; 256],
        pnp_string: [u8; 256],
        os_display_index: i32,
    }

    #[repr(C)]
    #[derive(Clone, Copy, Default)]
    struct AdlSingleSensorData {
        supported: i32,
        value: i32,
    }

    #[repr(C)]
    struct AdlPmLogDataOutput {
        size: i32,
        sensors: [AdlSingleSensorData; ADL_PMLOG_MAX_SENSORS],
    }

    #[repr(C)]
    #[derive(Default)]
    struct AdlOdnPerformanceStatus {
        core_clock: i32,
        memory_clock: i32,
        dcef_clock: i32,
        gfx_clock: i32,
        uvd_clock: i32,
        vce_clock: i32,
        gpu_activity_percent: i32,
        current_core_perf_level: i32,
        current_mem_perf_level: i32,
        current_dcef_perf_level: i32,
        current_gfx_perf_level: i32,
        uvd_perf_level: i32,
        vce_perf_level: i32,
        current_bus_speed: i32,
        current_bus_lanes: i32,
        max_bus_lanes: i32,
        vddc: i32,
        vddci: i32,
    }

    #[repr(C)]
    #[derive(Default)]
    struct AdlFanSpeedValue {
        size: i32,
        speed_type: i32,
        fan_speed: i32,
        flags: i32,
    }

    type FnAdlMalloc = unsafe extern "C" fn(i32) -> *mut c_void;
    type FnAdl2Create = unsafe extern "C" fn(FnAdlMalloc, i32, *mut *mut c_void) -> i32;
    type FnAdl2Destroy = unsafe extern "C" fn(*mut c_void) -> i32;
    type FnAdl2NumAdapters = unsafe extern "C" fn(*mut c_void, *mut i32) -> i32;
    type FnAdl2AdapterInfo = unsafe extern "C" fn(*mut c_void, *mut AdlAdapterInfo, i32) -> i32;
    type FnAdl2PmLogGet = unsafe extern "C" fn(*mut c_void, i32, *mut AdlPmLogDataOutput) -> i32;
    type FnAdl2OdnTempGet = unsafe extern "C" fn(*mut c_void, i32, i32, *mut i32) -> i32;
    type FnAdl2OdnPerfGet =
        unsafe extern "C" fn(*mut c_void, i32, *mut AdlOdnPerformanceStatus) -> i32;
    type FnAdl2Od6PowerGet = unsafe extern "C" fn(*mut c_void, i32, i32, *mut i32) -> i32;
    type FnAdl2Od5FanGet =
        unsafe extern "C" fn(*mut c_void, i32, i32, *mut AdlFanSpeedValue) -> i32;

    struct AdlApi {
        destroy: FnAdl2Destroy,
        pm_log_get: Option<FnAdl2PmLogGet>,
        odn_temp_get: Option<FnAdl2OdnTempGet>,
        odn_perf_get: Option<FnAdl2OdnPerfGet>,
        od6_power_get: Option<FnAdl2Od6PowerGet>,
        od5_fan_get: Option<FnAdl2Od5FanGet>,
    }

    struct AdlGpuHandle {
        module: HMODULE,
        context: *mut c_void,
        api: AdlApi,
        adapter_index: i32,
        adapter_name: String,
    }

    fn c_bytes_to_string(buf: &[u8]) -> String {
        let end = buf.iter().position(|&b| b == 0).unwrap_or(buf.len());
        String::from_utf8_lossy(&buf[..end]).trim().to_string()
    }

    fn is_adl_amd_adapter(info: &AdlAdapterInfo, name: &str) -> bool {
        let lower = name.to_ascii_lowercase();
        info.vendor_id == VENDOR_AMD as i32
            || info.vendor_id == 1002
            || lower.contains("amd")
            || lower.contains("radeon")
    }

    impl AdlGpuHandle {
        fn open(filter: Option<&str>) -> Option<Self> {
            for dll in ["atiadlxx.dll", "atiadlxy.dll"] {
                if let Some(handle) = Self::open_from_path(dll, filter) {
                    return Some(handle);
                }
            }
            None
        }

        pub(crate) fn open_from_path(path: &str, filter: Option<&str>) -> Option<Self> {
            let module = try_load_dll(path)?;
            let create: FnAdl2Create =
                unsafe { load_symbol(module, b"ADL2_Main_Control_Create\0") }?;
            let destroy: FnAdl2Destroy =
                unsafe { load_symbol(module, b"ADL2_Main_Control_Destroy\0") }?;
            let num_adapters: FnAdl2NumAdapters =
                unsafe { load_symbol(module, b"ADL2_Adapter_NumberOfAdapters_Get\0") }?;
            let adapter_info: FnAdl2AdapterInfo =
                unsafe { load_symbol(module, b"ADL2_Adapter_AdapterInfo_Get\0") }?;

            let mut context: *mut c_void = ptr::null_mut();
            // Pass `0` to enumerate all adapters including headless integrated AMD GPUs.
            if unsafe { create(adl_malloc_callback, 0, &mut context) } != ADL_OK
                || context.is_null()
            {
                unsafe {
                    let _ = FreeLibrary(module);
                }
                return None;
            }

            let api = AdlApi {
                destroy,
                pm_log_get: unsafe { load_symbol(module, b"ADL2_New_QueryPMLogData_Get\0") },
                odn_temp_get: unsafe { load_symbol(module, b"ADL2_OverdriveN_Temperature_Get\0") },
                odn_perf_get: unsafe {
                    load_symbol(module, b"ADL2_OverdriveN_PerformanceStatus_Get\0")
                },
                od6_power_get: unsafe {
                    load_symbol(module, b"ADL2_Overdrive6_CurrentPower_Get\0")
                },
                od5_fan_get: unsafe { load_symbol(module, b"ADL2_Overdrive5_FanSpeed_Get\0") },
            };

            let mut handle = Self {
                module,
                context,
                api,
                adapter_index: -1,
                adapter_name: String::new(),
            };

            let mut count = 0i32;
            if unsafe { num_adapters(handle.context, &mut count) } != ADL_OK || count <= 0 {
                return None;
            }
            let capped = (count as usize).min(64);
            let mut infos: Vec<AdlAdapterInfo> = vec![unsafe { zeroed() }; capped];
            let byte_size = (capped * size_of::<AdlAdapterInfo>()) as i32;
            if unsafe { adapter_info(handle.context, infos.as_mut_ptr(), byte_size) } != ADL_OK {
                return None;
            }

            for info in &infos {
                let name = c_bytes_to_string(&info.adapter_name);
                if name.is_empty() || !is_adl_amd_adapter(info, &name) {
                    continue;
                }
                if matches_adapter_filter(&name, filter) {
                    handle.adapter_index = info.adapter_index;
                    handle.adapter_name = name;
                    return Some(handle);
                }
            }
            None
        }

        fn collect(&self) -> AdlRawReadings {
            let mut out = self.query_pmlog().unwrap_or_default();
            self.fill_overdrive_fallbacks(&mut out);
            out
        }

        fn query_pmlog(&self) -> Option<AdlRawReadings> {
            let func = self.api.pm_log_get?;
            let mut data: AdlPmLogDataOutput = unsafe { zeroed() };
            data.size = size_of::<AdlPmLogDataOutput>() as i32;
            if unsafe { func(self.context, self.adapter_index, &mut data) } != ADL_OK {
                return None;
            }

            let read = |idx: usize| -> Option<f64> {
                let s = data.sensors.get(idx)?;
                (s.supported != 0).then_some(f64::from(s.value))
            };

            let temp_c = read(ADL_PMLOG_TEMPERATURE_EDGE)
                .or_else(|| read(ADL_PMLOG_TEMPERATURE_HOTSPOT))
                .filter(|v| (1.0..=150.0).contains(v));
            let power_w = read(ADL_PMLOG_BOARD_POWER)
                .or_else(|| read(ADL_PMLOG_ASIC_POWER))
                .or_else(|| read(ADL_PMLOG_GFX_POWER))
                .or_else(|| read(ADL_PMLOG_SOC_POWER))
                .filter(|v| *v > 0.1 && *v < 2000.0);
            let clock_mhz = read(ADL_PMLOG_CLK_GFXCLK).filter(|v| (1.0..=10_000.0).contains(v));
            let fan_pct = read(ADL_PMLOG_FAN_PERCENTAGE).filter(|v| (0.0..=100.0).contains(v));
            let util_pct = read(ADL_PMLOG_INFO_ACTIVITY_GFX).filter(|v| (0.0..=100.0).contains(v));

            Some(AdlRawReadings {
                temp_c,
                power_w,
                clock_mhz,
                fan_pct,
                util_pct,
            })
        }

        fn fill_overdrive_fallbacks(&self, out: &mut AdlRawReadings) {
            if out.temp_c.is_none()
                && let Some(func) = self.api.odn_temp_get
            {
                let mut milli = 0i32;
                if unsafe {
                    func(
                        self.context,
                        self.adapter_index,
                        ADL_ODN_TEMP_EDGE,
                        &mut milli,
                    )
                } == ADL_OK
                {
                    out.temp_c = adl_millidegrees_to_c(milli);
                }
            }

            if (out.clock_mhz.is_none() || out.util_pct.is_none())
                && let Some(func) = self.api.odn_perf_get
            {
                let mut status = AdlOdnPerformanceStatus::default();
                if unsafe { func(self.context, self.adapter_index, &mut status) } == ADL_OK {
                    if out.clock_mhz.is_none() {
                        out.clock_mhz = adl_10khz_to_mhz(status.core_clock)
                            .or_else(|| adl_10khz_to_mhz(status.gfx_clock));
                    }
                    if out.util_pct.is_none() && (0..=100).contains(&status.gpu_activity_percent) {
                        out.util_pct = Some(f64::from(status.gpu_activity_percent));
                    }
                }
            }

            if out.power_w.is_none()
                && let Some(func) = self.api.od6_power_get
            {
                let mut raw_q8 = 0i32;
                if unsafe {
                    func(
                        self.context,
                        self.adapter_index,
                        ADL_OD6_POWER_TOTAL,
                        &mut raw_q8,
                    )
                } == ADL_OK
                {
                    out.power_w = adl_od6_power_to_watts(raw_q8);
                }
            }

            if out.fan_pct.is_none()
                && let Some(func) = self.api.od5_fan_get
            {
                let mut fan = AdlFanSpeedValue {
                    size: size_of::<AdlFanSpeedValue>() as i32,
                    speed_type: ADL_FAN_SPEED_TYPE_PERCENT,
                    ..Default::default()
                };
                if unsafe { func(self.context, self.adapter_index, 0, &mut fan) } == ADL_OK
                    && (0..=100).contains(&fan.fan_speed)
                {
                    out.fan_pct = Some(f64::from(fan.fan_speed));
                }
            }
        }
    }

    impl Drop for AdlGpuHandle {
        fn drop(&mut self) {
            if !self.context.is_null() {
                unsafe {
                    let _ = (self.api.destroy)(self.context);
                }
                self.context = ptr::null_mut();
            }
            if !self.module.is_null() {
                unsafe {
                    let _ = FreeLibrary(self.module);
                }
                self.module = ptr::null_mut();
            }
        }
    }

    /// Windows cross-vendor collector combining optional AMD ADL with DXGI + PDH fallback.
    pub struct CrossVendorGpuCollector {
        adapter_name: String,
        luid_token: Option<String>,
        dxgi: Option<DxgiGpuHandle>,
        pdh: Option<PdhGpuCounters>,
        adl: Option<AdlGpuHandle>,
    }

    impl CrossVendorGpuCollector {
        pub fn open(gpu_adapter_filter: Option<&str>) -> Option<Self> {
            let filter = gpu_adapter_filter.map(str::trim).filter(|s| !s.is_empty());
            let dxgi = DxgiGpuHandle::open(filter);
            let try_adl = match &dxgi {
                Some(h) => h.info.is_amd(),
                None => !filter.is_some_and(|f| {
                    let lower = f.to_ascii_lowercase();
                    lower.contains("intel") || lower.contains("arc") || lower.contains("uhd")
                }),
            };

            let adl_filter = dxgi.as_ref().map(|h| h.info.name.as_str()).or(filter);
            let adl = if try_adl {
                AdlGpuHandle::open(adl_filter).or_else(|| {
                    if dxgi.is_some() && filter.is_some() {
                        AdlGpuHandle::open(filter)
                    } else {
                        None
                    }
                })
            } else {
                None
            };

            // If an explicit filter matched neither DXGI nor ADL, do not report an unrelated GPU.
            if filter.is_some() && dxgi.is_none() && adl.is_none() {
                return None;
            }

            let pdh = PdhGpuCounters::open();
            if dxgi.is_none() && adl.is_none() && pdh.is_none() {
                return None;
            }

            let adapter_name = dxgi
                .as_ref()
                .map(|h| h.info.name.clone())
                .or_else(|| adl.as_ref().map(|a| a.adapter_name.clone()))
                .unwrap_or_else(|| "Windows GPU".to_string());
            let luid_token = dxgi.as_ref().map(|h| h.info.pdh_luid_token());

            Some(Self {
                adapter_name,
                luid_token,
                dxgi,
                pdh,
                adl,
            })
        }

        pub fn adapter_name(&self) -> &str {
            &self.adapter_name
        }

        pub fn backend_name(&self) -> &'static str {
            if self.adl.is_some() {
                ADL_BACKEND_NAME
            } else {
                DXGI_PDH_BACKEND_NAME
            }
        }

        pub fn collect_snapshot(&mut self) -> GpuSensorSnapshot {
            let dxgi_vram = self
                .dxgi
                .as_ref()
                .and_then(DxgiGpuHandle::query_vram_used_mib);
            let (pdh_vram, pdh_util) = self
                .pdh
                .as_mut()
                .map(|p| p.collect(self.luid_token.as_deref()))
                .unwrap_or((None, None));
            let adl_raw = self.adl.as_ref().map(AdlGpuHandle::collect);

            merge_adl_and_dxgi_snapshot(
                self.adapter_name.clone(),
                adl_raw.as_ref(),
                dxgi_vram,
                pdh_vram,
                pdh_util,
            )
        }
    }

    #[cfg(test)]
    pub(crate) fn open_adl_from_missing_path(path: &str) -> bool {
        AdlGpuHandle::open_from_path(path, None).is_some()
    }
}

#[cfg(not(target_os = "windows"))]
mod imp {
    use super::{DXGI_PDH_BACKEND_NAME, DxgiAdapterInfo};
    use crate::gpu_nvml::GpuSensorSnapshot;

    pub(crate) fn enumerate_dxgi_adapters() -> Vec<DxgiAdapterInfo> {
        Vec::new()
    }

    pub struct CrossVendorGpuCollector;

    impl CrossVendorGpuCollector {
        pub fn open(_gpu_adapter_filter: Option<&str>) -> Option<Self> {
            None
        }

        pub fn adapter_name(&self) -> &str {
            ""
        }

        pub fn backend_name(&self) -> &'static str {
            DXGI_PDH_BACKEND_NAME
        }

        pub fn collect_snapshot(&mut self) -> GpuSensorSnapshot {
            GpuSensorSnapshot::empty("", DXGI_PDH_BACKEND_NAME)
        }
    }

    #[cfg(test)]
    pub(crate) fn open_adl_from_missing_path(_path: &str) -> bool {
        false
    }
}

pub use imp::CrossVendorGpuCollector;
pub(crate) use imp::enumerate_dxgi_adapters;

/// Unified GPU telemetry collector selecting the best available backend:
/// `NVML (NVIDIA) -> ADL (AMD) -> Windows PDH/DXGI (universal fallback)`.
pub enum GpuTelemetryCollector {
    Nvml(NvmlGpuCollector),
    CrossVendor(CrossVendorGpuCollector),
}

impl GpuTelemetryCollector {
    /// Opens the best available GPU telemetry backend matching optional `gpu_adapter_filter`.
    /// Never panics; returns `None` when no GPU sensors are available or filter matches nothing.
    pub fn open(gpu_adapter_filter: Option<&str>) -> Option<Self> {
        let mut tried_cross_vendor = false;
        for backend in plan_backend_order(gpu_adapter_filter, None) {
            match backend {
                GpuBackendPreference::Nvml => {
                    if let Some(nvml) = NvmlGpuCollector::open(gpu_adapter_filter) {
                        return Some(Self::Nvml(nvml));
                    }
                }
                GpuBackendPreference::Adl | GpuBackendPreference::DxgiPdh => {
                    if !tried_cross_vendor {
                        tried_cross_vendor = true;
                        if let Some(cv) = CrossVendorGpuCollector::open(gpu_adapter_filter) {
                            return Some(Self::CrossVendor(cv));
                        }
                    }
                }
            }
        }
        None
    }

    pub fn adapter_name(&self) -> &str {
        match self {
            Self::Nvml(c) => c.adapter_name(),
            Self::CrossVendor(c) => c.adapter_name(),
        }
    }

    pub fn backend_name(&self) -> &'static str {
        match self {
            Self::Nvml(_) => NVML_BACKEND_NAME,
            Self::CrossVendor(c) => c.backend_name(),
        }
    }

    pub fn collect_snapshot(&mut self) -> GpuSensorSnapshot {
        match self {
            Self::Nvml(c) => c.collect_snapshot(),
            Self::CrossVendor(c) => c.collect_snapshot(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_adl_dll_returns_false_without_panicking() {
        assert!(!imp::open_adl_from_missing_path(
            r"C:\nonexistent_caliper_dir\missing_atiadlxx_99999.dll"
        ));
    }

    #[test]
    fn backend_order_and_dxgi_adapter_selection_prefer_discrete_and_respect_filters() {
        assert_eq!(
            plan_backend_order(None, None),
            vec![
                GpuBackendPreference::Nvml,
                GpuBackendPreference::Adl,
                GpuBackendPreference::DxgiPdh
            ]
        );
        assert_eq!(
            plan_backend_order(Some("radeon"), Some(VENDOR_AMD)),
            vec![GpuBackendPreference::Adl, GpuBackendPreference::DxgiPdh]
        );
        assert_eq!(
            plan_backend_order(Some("Intel Arc"), Some(VENDOR_INTEL)),
            vec![GpuBackendPreference::DxgiPdh]
        );

        let adapters = vec![
            DxgiAdapterInfo {
                name: "AMD Radeon(TM) Graphics".into(),
                vendor_id: VENDOR_AMD,
                dedicated_video_memory: 512 * 1024 * 1024,
                luid_high: 0,
                luid_low: 0x16094,
                is_software: false,
            },
            DxgiAdapterInfo {
                name: "NVIDIA GeForce RTX 5070".into(),
                vendor_id: VENDOR_NVIDIA,
                dedicated_video_memory: 12 * 1024 * 1024 * 1024,
                luid_high: 0,
                luid_low: 0x192c1,
                is_software: false,
            },
            DxgiAdapterInfo {
                name: "Microsoft Basic Render Driver".into(),
                vendor_id: 0x1414,
                dedicated_video_memory: 0,
                luid_high: 0,
                luid_low: 0x1924b,
                is_software: true,
            },
        ];

        // Default picks discrete RTX 5070 over integrated Radeon and software renderer.
        assert_eq!(select_dxgi_adapter_index(&adapters, None), Some(1));
        // Filter selects integrated Radeon cleanly.
        assert_eq!(
            select_dxgi_adapter_index(&adapters, Some("radeon")),
            Some(0)
        );
        // Nonexistent filter matches nothing.
        assert_eq!(select_dxgi_adapter_index(&adapters, Some("arc b580")), None);
        assert_eq!(adapters[1].pdh_luid_token(), "luid_0x00000000_0x000192c1");
    }

    #[test]
    fn extracts_pdh_gpu_memory_and_engine_utilization_by_luid() {
        let mem_items = vec![
            (
                "luid_0x00000000_0x00016094_phys_0".into(),
                256.0 * 1024.0 * 1024.0,
            ),
            (
                "luid_0x00000000_0x000192C1_phys_0".into(),
                3072.0 * 1024.0 * 1024.0,
            ),
        ];
        assert!(
            (extract_pdh_gpu_mem_mib(&mem_items, Some("luid_0x00000000_0x00016094")).unwrap()
                - 256.0)
                .abs()
                < 1e-6
        );
        assert!((extract_pdh_gpu_mem_mib(&mem_items, None).unwrap() - 3072.0).abs() < 1e-6);

        let eng_items = vec![
            (
                "pid_100_luid_0x00000000_0x00016094_phys_0_eng_0_engtype_3D".into(),
                12.5,
            ),
            (
                "pid_200_luid_0x00000000_0x00016094_phys_0_eng_0_engtype_3D".into(),
                22.5,
            ),
            (
                "pid_300_luid_0x00000000_0x00016094_phys_0_eng_1_engtype_Copy".into(),
                10.0,
            ),
            (
                "pid_400_luid_0x00000000_0x000192C1_phys_0_eng_0_engtype_3D".into(),
                95.0,
            ),
        ];
        let radeon_util =
            extract_pdh_gpu_util_pct(&eng_items, Some("luid_0x00000000_0x00016094")).unwrap();
        assert!((radeon_util - 35.0).abs() < 1e-6);
    }

    #[test]
    fn adl_unit_conversions_and_snapshot_merge_work() {
        assert!((adl_millidegrees_to_c(64_500).unwrap() - 64.5).abs() < 1e-9);
        assert_eq!(adl_millidegrees_to_c(0), None);
        assert!((adl_od6_power_to_watts(256 * 185).unwrap() - 185.0).abs() < 1e-9);
        assert!((adl_10khz_to_mhz(245_000).unwrap() - 2450.0).abs() < 1e-9);

        let fallback = merge_adl_and_dxgi_snapshot(
            "AMD Radeon(TM) Graphics".into(),
            None,
            Some(312.5),
            Some(300.0),
            Some(14.0),
        );
        assert_eq!(fallback.backend, DXGI_PDH_BACKEND_NAME);
        assert_eq!(fallback.gpu_mem_used_mib, Some(312.5));
        assert_eq!(fallback.gpu_util_pct, Some(14.0));
        assert_eq!(fallback.gpu_temp_c, None);

        let with_adl = merge_adl_and_dxgi_snapshot(
            "AMD Radeon RX 7900 XTX".into(),
            Some(&AdlRawReadings {
                temp_c: Some(68.0),
                power_w: Some(310.0),
                clock_mhz: Some(2520.0),
                fan_pct: Some(52.0),
                util_pct: Some(99.0),
            }),
            Some(4096.0),
            None,
            Some(95.0),
        );
        assert_eq!(with_adl.backend, ADL_BACKEND_NAME);
        assert_eq!(with_adl.gpu_temp_c, Some(68.0));
        assert_eq!(with_adl.gpu_power_w, Some(310.0));
        assert_eq!(with_adl.gpu_mem_used_mib, Some(4096.0));
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn gpu_telemetry_collector_default_and_radeon_filter_never_panic() {
        if let Some(mut default_col) = GpuTelemetryCollector::open(None) {
            let snap = default_col.collect_snapshot();
            assert!(!snap.adapter_name.is_empty());
        }
        if let Some(mut radeon_col) = GpuTelemetryCollector::open(Some("radeon")) {
            assert_ne!(radeon_col.backend_name(), NVML_BACKEND_NAME);
            let snap = radeon_col.collect_snapshot();
            assert!(snap.adapter_name.to_ascii_lowercase().contains("radeon"));
        }
        assert!(GpuTelemetryCollector::open(Some("__nonexistent_gpu_model_xyz__")).is_none());
    }
}
