//! Runtime-dynamically-loaded NVIDIA NVML (`nvml.dll`) GPU telemetry collector.
//!
//! Zero static SDK linking: `nvml.dll` is discovered and loaded at runtime via
//! `LoadLibraryW` / `GetProcAddress`. Missing DLLs, unsupported fields, or
//! non-Windows platforms degrade gracefully to `None` without panicking.

/// Backend identifier reported by the NVIDIA NVML collector.
pub const NVML_BACKEND_NAME: &str = "nvml";

/// Instantaneous GPU sensor snapshot captured by a vendor or OS telemetry backend.
#[derive(Debug, Clone, PartialEq)]
pub struct GpuSensorSnapshot {
    pub adapter_name: String,
    pub backend: &'static str,
    pub gpu_temp_c: Option<f64>,
    pub gpu_power_w: Option<f64>,
    pub gpu_clock_mhz: Option<f64>,
    pub gpu_mem_used_mib: Option<f64>,
    pub gpu_fan_pct: Option<f64>,
    pub gpu_util_pct: Option<f64>,
}

impl GpuSensorSnapshot {
    pub fn empty(adapter_name: impl Into<String>, backend: &'static str) -> Self {
        Self {
            adapter_name: adapter_name.into(),
            backend,
            gpu_temp_c: None,
            gpu_power_w: None,
            gpu_clock_mhz: None,
            gpu_mem_used_mib: None,
            gpu_fan_pct: None,
            gpu_util_pct: None,
        }
    }

    /// Returns `true` if at least one numeric GPU metric was captured.
    pub fn has_any_metric(&self) -> bool {
        self.gpu_temp_c.is_some()
            || self.gpu_power_w.is_some()
            || self.gpu_clock_mhz.is_some()
            || self.gpu_mem_used_mib.is_some()
            || self.gpu_fan_pct.is_some()
            || self.gpu_util_pct.is_some()
    }
}

/// Converts NVML power usage in milliwatts to watts, filtering out zero/unreasonable values.
pub(crate) fn milliwatts_to_watts(mw: u32) -> Option<f64> {
    if mw == 0 || mw > 5_000_000 {
        return None;
    }
    Some(f64::from(mw) / 1000.0)
}

/// Converts a byte count into mebibytes (`MiB`).
pub(crate) fn bytes_to_mib(bytes: u64) -> f64 {
    bytes as f64 / (1024.0 * 1024.0)
}

/// Validates a GPU temperature reading in degrees Celsius.
pub(crate) fn sanitize_temp_c(temp_c: u32) -> Option<f64> {
    (1..=150).contains(&temp_c).then_some(f64::from(temp_c))
}

/// Validates a GPU core clock reading in MHz.
pub(crate) fn sanitize_clock_mhz(clock_mhz: u32) -> Option<f64> {
    (1..=10_000)
        .contains(&clock_mhz)
        .then_some(f64::from(clock_mhz))
}

/// Validates a percentage reading (`0..=100`, including 0% for zero-RPM fan modes).
pub(crate) fn sanitize_percent(pct: u32) -> Option<f64> {
    (pct <= 100).then_some(f64::from(pct))
}

/// Returns `true` when `filter` explicitly requests a non-NVIDIA adapter (e.g. `"radeon"` or `"intel"`),
/// allowing NVML to yield immediately to cross-vendor backends.
pub(crate) fn filter_targets_non_nvidia(filter: Option<&str>) -> bool {
    let Some(raw) = filter.map(str::trim).filter(|s| !s.is_empty()) else {
        return false;
    };
    let lower = raw.to_ascii_lowercase();
    const NVIDIA_HINTS: [&str; 7] = [
        "nvidia", "geforce", "rtx", "gtx", "quadro", "tesla", "titan",
    ];
    if NVIDIA_HINTS.iter().any(|hint| lower.contains(hint)) {
        return false;
    }
    const NON_NVIDIA_HINTS: [&str; 10] = [
        "radeon",
        "amd",
        "intel",
        "arc",
        "iris",
        "uhd",
        "hd graphics",
        "vega",
        "adreno",
        "microsoft basic",
    ];
    NON_NVIDIA_HINTS.iter().any(|hint| lower.contains(hint))
}

/// Case-insensitive substring match for optional GPU adapter filtering.
pub(crate) fn matches_adapter_filter(adapter_name: &str, filter: Option<&str>) -> bool {
    let Some(raw) = filter.map(str::trim).filter(|s| !s.is_empty()) else {
        return true;
    };
    adapter_name
        .to_ascii_lowercase()
        .contains(&raw.to_ascii_lowercase())
}

/// Returns ordered DLL search candidates for runtime `nvml.dll` loading.
pub(crate) fn nvml_candidate_paths() -> Vec<String> {
    let system_root = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".to_string());
    let program_files =
        std::env::var("ProgramFiles").unwrap_or_else(|_| r"C:\Program Files".to_string());
    vec![
        "nvml.dll".to_string(),
        format!(r"{system_root}\System32\nvml.dll"),
        format!(r"{program_files}\NVIDIA Corporation\NVSMI\nvml.dll"),
    ]
}

/// Raw per-field NVML query outcomes (`Ok(value)` on `NVML_SUCCESS`, `Err(code)` on failure).
#[derive(Debug, Clone)]
pub(crate) struct RawNvmlReadings {
    pub temp_c: Result<u32, u32>,
    pub power_mw: Result<u32, u32>,
    pub clock_mhz: Result<u32, u32>,
    pub mem_used_bytes: Result<u64, u32>,
    pub fan_pct: Result<u32, u32>,
    pub util_pct: Result<u32, u32>,
}

/// Converts raw NVML query outcomes into a `GpuSensorSnapshot`, isolating single-field failures.
pub(crate) fn assemble_nvml_snapshot(
    adapter_name: String,
    raw: &RawNvmlReadings,
) -> GpuSensorSnapshot {
    GpuSensorSnapshot {
        adapter_name,
        backend: NVML_BACKEND_NAME,
        gpu_temp_c: raw.temp_c.ok().and_then(sanitize_temp_c),
        gpu_power_w: raw.power_mw.ok().and_then(milliwatts_to_watts),
        gpu_clock_mhz: raw.clock_mhz.ok().and_then(sanitize_clock_mhz),
        gpu_mem_used_mib: raw.mem_used_bytes.ok().map(bytes_to_mib),
        gpu_fan_pct: raw.fan_pct.ok().and_then(sanitize_percent),
        gpu_util_pct: raw.util_pct.ok().and_then(sanitize_percent),
    }
}

#[cfg(target_os = "windows")]
mod imp {
    use super::{
        GpuSensorSnapshot, RawNvmlReadings, assemble_nvml_snapshot, filter_targets_non_nvidia,
        matches_adapter_filter, nvml_candidate_paths,
    };
    use std::ffi::c_void;
    use std::mem::{size_of, transmute_copy};
    use std::ptr;
    use windows_sys::Win32::Foundation::{FreeLibrary, HMODULE};
    use windows_sys::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};

    const NVML_SUCCESS: u32 = 0;
    const NVML_ERROR_NOT_SUPPORTED: u32 = 3;
    const NVML_TEMPERATURE_GPU: u32 = 0;
    const NVML_CLOCK_GRAPHICS: u32 = 0;

    type NvmlDevice = *mut c_void;

    #[repr(C)]
    #[derive(Debug, Default, Clone, Copy)]
    struct NvmlMemory {
        total: u64,
        free: u64,
        used: u64,
    }

    #[repr(C)]
    #[derive(Debug, Default, Clone, Copy)]
    struct NvmlUtilization {
        gpu: u32,
        memory: u32,
    }

    type FnNvmlInitV2 = unsafe extern "C" fn() -> u32;
    type FnNvmlShutdown = unsafe extern "C" fn() -> u32;
    type FnNvmlDeviceGetCountV2 = unsafe extern "C" fn(*mut u32) -> u32;
    type FnNvmlDeviceGetHandleByIndexV2 = unsafe extern "C" fn(u32, *mut NvmlDevice) -> u32;
    type FnNvmlDeviceGetName = unsafe extern "C" fn(NvmlDevice, *mut u8, u32) -> u32;
    type FnNvmlDeviceGetTemperature = unsafe extern "C" fn(NvmlDevice, u32, *mut u32) -> u32;
    type FnNvmlDeviceGetPowerUsage = unsafe extern "C" fn(NvmlDevice, *mut u32) -> u32;
    type FnNvmlDeviceGetClockInfo = unsafe extern "C" fn(NvmlDevice, u32, *mut u32) -> u32;
    type FnNvmlDeviceGetMemoryInfo = unsafe extern "C" fn(NvmlDevice, *mut NvmlMemory) -> u32;
    type FnNvmlDeviceGetFanSpeed = unsafe extern "C" fn(NvmlDevice, *mut u32) -> u32;
    type FnNvmlDeviceGetUtilizationRates =
        unsafe extern "C" fn(NvmlDevice, *mut NvmlUtilization) -> u32;

    struct NvmlApi {
        init_v2: FnNvmlInitV2,
        shutdown: FnNvmlShutdown,
        device_get_count_v2: FnNvmlDeviceGetCountV2,
        device_get_handle_by_index_v2: FnNvmlDeviceGetHandleByIndexV2,
        device_get_name: FnNvmlDeviceGetName,
        device_get_temperature: Option<FnNvmlDeviceGetTemperature>,
        device_get_power_usage: Option<FnNvmlDeviceGetPowerUsage>,
        device_get_clock_info: Option<FnNvmlDeviceGetClockInfo>,
        device_get_memory_info: Option<FnNvmlDeviceGetMemoryInfo>,
        device_get_fan_speed: Option<FnNvmlDeviceGetFanSpeed>,
        device_get_utilization_rates: Option<FnNvmlDeviceGetUtilizationRates>,
    }

    /// Safely attempts to load a Windows DLL by path; returns `None` when absent.
    pub(crate) fn try_load_dll(path: &str) -> Option<HMODULE> {
        let wide: Vec<u16> = path.encode_utf16().chain(std::iter::once(0)).collect();
        let module = unsafe { LoadLibraryW(wide.as_ptr()) };
        if module.is_null() { None } else { Some(module) }
    }

    /// Resolves a NUL-terminated ASCII symbol name from an open Windows module.
    pub(crate) unsafe fn load_symbol<T: Copy>(module: HMODULE, symbol_nul: &[u8]) -> Option<T> {
        if size_of::<T>() != size_of::<usize>() {
            return None;
        }
        let proc = unsafe { GetProcAddress(module, symbol_nul.as_ptr()) }?;
        Some(unsafe { transmute_copy(&proc) })
    }

    fn resolve_nvml_api(module: HMODULE) -> Option<NvmlApi> {
        unsafe {
            Some(NvmlApi {
                init_v2: load_symbol(module, b"nvmlInit_v2\0")?,
                shutdown: load_symbol(module, b"nvmlShutdown\0")?,
                device_get_count_v2: load_symbol(module, b"nvmlDeviceGetCount_v2\0")?,
                device_get_handle_by_index_v2: load_symbol(
                    module,
                    b"nvmlDeviceGetHandleByIndex_v2\0",
                )?,
                device_get_name: load_symbol(module, b"nvmlDeviceGetName\0")?,
                device_get_temperature: load_symbol(module, b"nvmlDeviceGetTemperature\0"),
                device_get_power_usage: load_symbol(module, b"nvmlDeviceGetPowerUsage\0"),
                device_get_clock_info: load_symbol(module, b"nvmlDeviceGetClockInfo\0"),
                device_get_memory_info: load_symbol(module, b"nvmlDeviceGetMemoryInfo\0"),
                device_get_fan_speed: load_symbol(module, b"nvmlDeviceGetFanSpeed\0"),
                device_get_utilization_rates: load_symbol(
                    module,
                    b"nvmlDeviceGetUtilizationRates\0",
                ),
            })
        }
    }

    /// RAII dynamic NVIDIA NVML collector. Calls `nvmlShutdown` and `FreeLibrary` on drop.
    pub struct NvmlGpuCollector {
        module: HMODULE,
        api: NvmlApi,
        device: NvmlDevice,
        adapter_name: String,
    }

    impl NvmlGpuCollector {
        /// Attempts to load `nvml.dll` from standard locations and bind to a matching NVIDIA GPU.
        pub fn open(gpu_adapter_filter: Option<&str>) -> Option<Self> {
            if filter_targets_non_nvidia(gpu_adapter_filter) {
                return None;
            }
            for candidate in nvml_candidate_paths() {
                if let Some(collector) = Self::open_from_path(&candidate, gpu_adapter_filter) {
                    return Some(collector);
                }
            }
            None
        }

        /// Attempts to open NVML from a specific DLL path (also used by unit tests for missing-DLL safety).
        pub(crate) fn open_from_path(path: &str, gpu_adapter_filter: Option<&str>) -> Option<Self> {
            let module = try_load_dll(path)?;
            let Some(api) = resolve_nvml_api(module) else {
                unsafe {
                    let _ = FreeLibrary(module);
                }
                return None;
            };

            let init_rc = unsafe { (api.init_v2)() };
            if init_rc != NVML_SUCCESS {
                unsafe {
                    let _ = FreeLibrary(module);
                }
                return None;
            }

            let mut collector = Self {
                module,
                api,
                device: ptr::null_mut(),
                adapter_name: String::new(),
            };

            let Some((device, name)) = collector.select_device(gpu_adapter_filter) else {
                // Dropping `collector` cleanly runs `nvmlShutdown` + `FreeLibrary`.
                return None;
            };
            collector.device = device;
            collector.adapter_name = name;
            Some(collector)
        }

        fn select_device(&self, gpu_adapter_filter: Option<&str>) -> Option<(NvmlDevice, String)> {
            let mut count = 0u32;
            let rc = unsafe { (self.api.device_get_count_v2)(&mut count) };
            if rc != NVML_SUCCESS || count == 0 {
                return None;
            }

            for idx in 0..count {
                let mut dev: NvmlDevice = ptr::null_mut();
                if unsafe { (self.api.device_get_handle_by_index_v2)(idx, &mut dev) }
                    != NVML_SUCCESS
                    || dev.is_null()
                {
                    continue;
                }
                let name = self.read_device_name(dev);
                if matches_adapter_filter(&name, gpu_adapter_filter) {
                    return Some((dev, name));
                }
            }
            None
        }

        fn read_device_name(&self, dev: NvmlDevice) -> String {
            let mut buf = [0u8; 128];
            let rc = unsafe { (self.api.device_get_name)(dev, buf.as_mut_ptr(), buf.len() as u32) };
            if rc != NVML_SUCCESS {
                return "NVIDIA GPU".to_string();
            }
            let nul_pos = buf.iter().position(|&b| b == 0).unwrap_or(buf.len());
            let name = String::from_utf8_lossy(&buf[..nul_pos]).trim().to_string();
            if name.is_empty() {
                "NVIDIA GPU".to_string()
            } else {
                name
            }
        }

        pub fn adapter_name(&self) -> &str {
            &self.adapter_name
        }

        /// Queries current GPU sensors via NVML. Single-field failures yield `None` only for that field.
        pub fn collect_snapshot(&self) -> GpuSensorSnapshot {
            let raw = RawNvmlReadings {
                temp_c: self
                    .query_u32_with_arg(self.api.device_get_temperature, NVML_TEMPERATURE_GPU),
                power_mw: self.query_u32(self.api.device_get_power_usage),
                clock_mhz: self
                    .query_u32_with_arg(self.api.device_get_clock_info, NVML_CLOCK_GRAPHICS),
                mem_used_bytes: self.query_memory_used(),
                fan_pct: self.query_u32(self.api.device_get_fan_speed),
                util_pct: self.query_gpu_utilization(),
            };
            assemble_nvml_snapshot(self.adapter_name.clone(), &raw)
        }

        fn query_u32(
            &self,
            func: Option<unsafe extern "C" fn(NvmlDevice, *mut u32) -> u32>,
        ) -> Result<u32, u32> {
            let f = func.ok_or(NVML_ERROR_NOT_SUPPORTED)?;
            let mut val = 0u32;
            let rc = unsafe { f(self.device, &mut val) };
            if rc == NVML_SUCCESS { Ok(val) } else { Err(rc) }
        }

        fn query_u32_with_arg(
            &self,
            func: Option<unsafe extern "C" fn(NvmlDevice, u32, *mut u32) -> u32>,
            arg: u32,
        ) -> Result<u32, u32> {
            let f = func.ok_or(NVML_ERROR_NOT_SUPPORTED)?;
            let mut val = 0u32;
            let rc = unsafe { f(self.device, arg, &mut val) };
            if rc == NVML_SUCCESS { Ok(val) } else { Err(rc) }
        }

        fn query_memory_used(&self) -> Result<u64, u32> {
            let f = self
                .api
                .device_get_memory_info
                .ok_or(NVML_ERROR_NOT_SUPPORTED)?;
            let mut mem = NvmlMemory::default();
            let rc = unsafe { f(self.device, &mut mem) };
            if rc == NVML_SUCCESS {
                Ok(mem.used)
            } else {
                Err(rc)
            }
        }

        fn query_gpu_utilization(&self) -> Result<u32, u32> {
            let f = self
                .api
                .device_get_utilization_rates
                .ok_or(NVML_ERROR_NOT_SUPPORTED)?;
            let mut util = NvmlUtilization::default();
            let rc = unsafe { f(self.device, &mut util) };
            if rc == NVML_SUCCESS {
                Ok(util.gpu)
            } else {
                Err(rc)
            }
        }
    }

    impl Drop for NvmlGpuCollector {
        fn drop(&mut self) {
            unsafe {
                let _ = (self.api.shutdown)();
            }
            if !self.module.is_null() {
                unsafe {
                    let _ = FreeLibrary(self.module);
                }
                self.module = ptr::null_mut();
            }
        }
    }
}

#[cfg(not(target_os = "windows"))]
mod imp {
    use super::{GpuSensorSnapshot, NVML_BACKEND_NAME};

    pub struct NvmlGpuCollector;

    impl NvmlGpuCollector {
        pub fn open(_gpu_adapter_filter: Option<&str>) -> Option<Self> {
            None
        }

        pub(crate) fn open_from_path(
            _path: &str,
            _gpu_adapter_filter: Option<&str>,
        ) -> Option<Self> {
            None
        }

        pub fn adapter_name(&self) -> &str {
            ""
        }

        pub fn collect_snapshot(&self) -> GpuSensorSnapshot {
            GpuSensorSnapshot::empty("", NVML_BACKEND_NAME)
        }
    }
}

pub use imp::NvmlGpuCollector;

#[cfg(target_os = "windows")]
pub(crate) use imp::{load_symbol, try_load_dll};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_nvml_dll_returns_none_without_panicking() {
        let missing = NvmlGpuCollector::open_from_path(
            r"C:\nonexistent_caliper_dir\missing_nvml_99999.dll",
            None,
        );
        assert!(missing.is_none());
    }

    #[test]
    fn converts_nvml_units_and_isolates_single_field_failures() {
        assert!((milliwatts_to_watts(245_600).unwrap() - 245.6).abs() < 1e-9);
        assert_eq!(milliwatts_to_watts(0), None);
        assert_eq!(milliwatts_to_watts(9_999_999), None);

        let mib = bytes_to_mib(12 * 1024 * 1024 * 1024);
        assert!((mib - 12_288.0).abs() < 1e-9);

        let partial = RawNvmlReadings {
            temp_c: Ok(67),
            power_mw: Ok(218_500),
            clock_mhz: Err(3),                 // NVML_ERROR_NOT_SUPPORTED
            mem_used_bytes: Ok(4_294_967_296), // 4096 MiB
            fan_pct: Ok(0),                    // 0 dB fan stop is valid
            util_pct: Err(3),
        };
        let snap = assemble_nvml_snapshot("NVIDIA GeForce RTX 5070".into(), &partial);
        assert_eq!(snap.backend, NVML_BACKEND_NAME);
        assert_eq!(snap.gpu_temp_c, Some(67.0));
        assert!((snap.gpu_power_w.unwrap() - 218.5).abs() < 1e-9);
        assert_eq!(snap.gpu_clock_mhz, None);
        assert!((snap.gpu_mem_used_mib.unwrap() - 4096.0).abs() < 1e-9);
        assert_eq!(snap.gpu_fan_pct, Some(0.0));
        assert_eq!(snap.gpu_util_pct, None);
        assert!(snap.has_any_metric());
    }

    #[test]
    fn nvml_filter_yields_to_non_nvidia_adapters() {
        assert!(!filter_targets_non_nvidia(None));
        assert!(!filter_targets_non_nvidia(Some("RTX 5070")));
        assert!(!filter_targets_non_nvidia(Some("nvidia")));
        assert!(filter_targets_non_nvidia(Some("radeon")));
        assert!(filter_targets_non_nvidia(Some("AMD Radeon(TM) Graphics")));
        assert!(filter_targets_non_nvidia(Some("Intel Arc A770")));

        assert!(matches_adapter_filter("NVIDIA GeForce RTX 5070", None));
        assert!(matches_adapter_filter(
            "NVIDIA GeForce RTX 5070",
            Some("rtx 5070")
        ));
        assert!(!matches_adapter_filter(
            "NVIDIA GeForce RTX 5070",
            Some("radeon")
        ));

        // Even on an NVIDIA host, explicitly requesting Radeon must cause NVML to yield.
        assert!(NvmlGpuCollector::open(Some("radeon")).is_none());
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn nvml_live_smoke_reads_when_present() {
        let Some(collector) = NvmlGpuCollector::open(None) else {
            return;
        };
        let snap = collector.collect_snapshot();
        assert!(!snap.adapter_name.is_empty());
        assert_eq!(snap.backend, NVML_BACKEND_NAME);
        if let Some(temp) = snap.gpu_temp_c {
            assert!((1.0..=150.0).contains(&temp));
        }
        if let Some(pwr) = snap.gpu_power_w {
            assert!(pwr > 0.0 && pwr < 2000.0);
        }
        if let Some(fan) = snap.gpu_fan_pct {
            assert!((0.0..=100.0).contains(&fan));
        }
    }
}
