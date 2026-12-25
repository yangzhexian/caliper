//! Direct in-process PawnIO hardware sensor reader (clean-room Rust implementation).
//!
//! Communicates exclusively with an already-installed official Microsoft-signed `PawnIO` kernel
//! driver (`\\?\GLOBALROOT\Device\PawnIO`) via Win32 `CreateFileW` + `DeviceIoControl`, loading
//! unmodified official signed `PawnIO.Modules` (v0.2.12, LGPL-2.1-or-later) bytecode modules:
//! - `AMDFamily17.bin`: AMD Zen 1–5 (Family 17h–1Ah, incl. Ryzen 9 9950X) Tctl/Tdie, CCD1..CCDn
//!   temperatures, RAPL package power, and APERF effective clocks.
//! - `IntelMSR.bin`: Intel Family 6 DTS package/core temperature, RAPL package power, and APERF
//!   effective clocks.
//!
//! Coordinates cross-monitor PCI/SMN bus access using the standard Windows global mutex
//! (`Global\Access_PCI`) with a bounded 20 ms timeout so concurrent monitoring tools (Argus,
//! HWiNFO, LibreHardwareMonitor) never collide. Every failure degrades gracefully to `None` and
//! never panics.

/// Source tag recorded when PawnIO kernel sensors provide live hardware readings.
pub const PAWNIO_SOURCE: &str = "pawnio";

/// Minimum supported PawnIO kernel driver version (`2.2.0` -> `0x00020200`).
pub const PAWNIO_MIN_VERSION: u32 = (2 << 16) | (2 << 8);

/// Live availability status of the `PawnIO` kernel sensor driver.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PawnIoStatus {
    /// Driver is running, accessible by the current process, and `>= 2.2.0`.
    Ready { major: u32, minor: u32, patch: u32 },
    /// Driver service is installed and running, but the current process lacks administrator rights.
    NeedsAdmin,
    /// Driver service is registered but not running or device handle is unavailable.
    ServiceStopped,
    /// Driver service is not installed on this system.
    NotInstalled,
    /// Non-Windows or non-x86_64 target.
    Unsupported,
}

impl PawnIoStatus {
    pub fn is_ready(self) -> bool {
        matches!(self, Self::Ready { .. })
    }
}

/// Probes `PawnIO` driver availability without panicking or spawning external processes.
pub fn probe_pawnio_status() -> PawnIoStatus {
    imp::probe_pawnio_status()
}

// ── Pure-Rust hardware decoding helpers (cross-platform & unit-testable) ─────

/// Decodes AMD Family 17h–1Ah SMN `THM_TCON_CUR_TMP` (`0x00059800`) into `(tctl_c, tdie_c)`.
pub(crate) fn decode_amd_tctl_tdie(raw: u32, model_tctl_offset: f64) -> Option<(f64, f64)> {
    if raw == 0 || raw == u32::MAX {
        return None;
    }
    let range_offset = if (raw & (1 << 19)) != 0 || (raw & 0x30000) == 0x30000 {
        49.0
    } else {
        0.0
    };
    let tctl = f64::from(raw >> 21) * 0.125 - range_offset;
    let tdie = tctl - model_tctl_offset;
    if (-20.0..=150.0).contains(&tctl) && (5.0..=125.0).contains(&tdie) {
        Some((tctl, tdie))
    } else {
        None
    }
}

/// Returns the AMD Zen 1 `Tctl` -> `Tdie` offset (°C) from the CPUID brand string.
/// Zen 2/3/4/5 (including Ryzen 7000/9000) always use `0.0`.
pub(crate) fn amd_model_tctl_offset(family: u32, brand: &str) -> f64 {
    if family != 0x17 {
        return 0.0;
    }
    if brand.contains("1600X") || brand.contains("1700X") || brand.contains("1800X") {
        20.0
    } else if brand.contains("2700X") {
        10.0
    } else if brand.contains("Threadripper 19") || brand.contains("Threadripper 29") {
        27.0
    } else {
        0.0
    }
}

/// Returns `(ccd_smn_base, max_ccd_count)` for AMD Zen 1–5 families.
pub(crate) fn amd_ccd_smn_layout(family: u32, model: u32) -> Option<(u32, usize)> {
    const THM_BASE: u32 = 0x0005_9800;
    match (family, model) {
        (0x17 | 0x18, 0x01 | 0x08 | 0x11 | 0x18) => Some((THM_BASE + 0x154, 4)),
        (0x17 | 0x18, 0x31 | 0x47 | 0x60 | 0x68 | 0x71)
        | (0x19, 0x00 | 0x01 | 0x08 | 0x21 | 0x50..=0x5F) => Some((THM_BASE + 0x154, 8)),
        (0x17 | 0x18, 0xA0..=0xAF) | (0x19, 0x40..=0x4F) => Some((THM_BASE + 0x300, 8)),
        // Zen 4 Raphael/Phoenix (0x19/0x60..0x7F) & Zen 5 Granite Ridge (0x1A/0x40..0x4F, incl. 9950X)
        (0x19, 0x60..=0x7F) | (0x1A, 0x40..=0x4F) => Some((THM_BASE + 0x308, 8)),
        (0x19, 0x10..=0x1F | 0xA0..=0xAF) => Some((THM_BASE + 0x300, 12)),
        (0x1A, 0x00..=0x1F) => Some((THM_BASE + 0x1F0, 16)),
        _ => None,
    }
}

/// Decodes a single AMD Zen CCD thermal SMN dword. Bit 11 indicates a valid reading.
pub(crate) fn decode_amd_ccd_temp(raw: u32) -> Option<f64> {
    if raw == u32::MAX || (raw & (1 << 11)) == 0 {
        return None;
    }
    let temp = f64::from(raw & 0x7FF) * 0.125 - 49.0;
    (5.0..=125.0).contains(&temp).then_some(temp)
}

/// Decodes Intel `IA32_PACKAGE_THERM_STATUS` (`0x1B1`) or `IA32_THERM_STATUS` (`0x19C`) using
/// `TjMax` from `IA32_TEMPERATURE_TARGET` (`0x1A2`).
pub(crate) fn decode_intel_dts_temp(status: u64, tj_max: u32) -> Option<f64> {
    if (status & (1 << 31)) == 0 || !(50..=125).contains(&tj_max) {
        return None;
    }
    let readout = ((status >> 16) & 0x7F) as f64;
    let temp = f64::from(tj_max) - readout;
    (5.0..=125.0).contains(&temp).then_some(temp)
}

/// Decodes RAPL energy unit (Joules per LSB) from AMD `0xC0010299` or Intel `0x606`.
pub(crate) fn decode_rapl_energy_unit(unit_msr: u64, intel_atom_quirk: bool) -> Option<f64> {
    let exp = ((unit_msr >> 8) & 0x1F) as u32;
    if exp == 0 || exp >= 32 {
        return None;
    }
    let scale = if intel_atom_quirk {
        1e-6 * (1u64 << exp) as f64
    } else {
        1.0 / (1u64 << exp) as f64
    };
    (scale.is_finite() && scale > 0.0).then_some(scale)
}

/// Computes average power in watts from two 32-bit wrapping RAPL energy counter snapshots.
pub(crate) fn compute_rapl_watts(
    before: u32,
    after: u32,
    energy_unit_j: f64,
    dt_secs: f64,
) -> Option<f64> {
    if !(0.05..=65.0).contains(&dt_secs) || !energy_unit_j.is_finite() || energy_unit_j <= 0.0 {
        return None;
    }
    let delta_ticks = after.wrapping_sub(before);
    if delta_ticks == 0 {
        return None;
    }
    let watts = f64::from(delta_ticks) * energy_unit_j / dt_secs;
    (watts.is_finite() && (0.5..=2000.0).contains(&watts)).then_some(watts)
}

/// Decodes CPUID leaf 1 EAX into `(family, model)`.
pub(crate) fn decode_cpuid_family_model(eax: u32) -> (u32, u32) {
    let base_fam = (eax >> 8) & 0xF;
    let family = base_fam
        + if base_fam == 15 {
            (eax >> 20) & 0xFF
        } else {
            0
        };
    let model = ((eax >> 4) & 0xF)
        | if base_fam == 6 || base_fam == 15 {
            (eax >> 12) & 0xF0
        } else {
            0
        };
    (family, model)
}

/// Maximum number of logical cores polled for multi-core `APERF` effective clock averaging.
pub(crate) const MAX_APERF_SAMPLE_CORES: usize = 8;

/// Selects up to `max_cores` evenly distributed logical processor indices from `process_mask`
/// for `APERF` effective-clock sampling (WP-507).
///
/// Avoids Core 0 whenever other cores are available (Core 0 disproportionately serves OS IRQs,
/// DWM compositing, and UI threads) and prefers distinct even-indexed physical cores across
/// CCDs when at least 4 even non-zero cores exist.
pub(crate) fn select_aperf_sample_cores(process_mask: usize, max_cores: usize) -> Vec<u32> {
    if process_mask == 0 || max_cores == 0 {
        return Vec::new();
    }
    let all: Vec<u32> = (0..usize::BITS)
        .filter(|&bit| (process_mask & (1usize << bit)) != 0)
        .collect();
    if all.len() <= 1 {
        return all;
    }

    let non_zero: Vec<u32> = all.into_iter().filter(|&c| c != 0).collect();
    let even_non_zero: Vec<u32> = non_zero.iter().copied().filter(|&c| c % 2 == 0).collect();
    let pool = if even_non_zero.len() >= 4 {
        even_non_zero
    } else {
        non_zero
    };

    if pool.len() <= max_cores {
        return pool;
    }
    if max_cores == 1 {
        return vec![pool[pool.len() / 2]];
    }
    (0..max_cores)
        .map(|i| {
            let idx = (i * (pool.len() - 1)) / (max_cores - 1);
            pool[idx]
        })
        .collect()
}

/// Minimum peak per-core effective clock (MHz) above which sleeping C-state cores are excluded
/// from package effective-clock aggregation (WP-508). Below this peak the whole CPU is idling.
pub(crate) const ACTIVE_CORE_FILTER_MIN_PEAK_MHZ: f64 = 1_000.0;

/// Fraction of the hottest active core's effective clock below which a core is considered
/// C-state sleeping during partial-core loads (e.g. single-CCD Hotspot or 4T/8T scaling).
///
/// Chosen at `0.55` so:
/// - sleeping CCD cores (typically 2%–25% C0 residency, 100–1200 MHz) are cleanly excluded,
/// - active cores under real clock stretching (even 15%–30% stretching -> 0.70–0.85× peak) and
///   active Intel hybrid E-cores (typically 0.70–0.80× P-core clock) remain included.
pub(crate) const ACTIVE_CORE_PEAK_RATIO: f64 = 0.55;

/// Computes a single core's effective clock (MHz) from monotonic `APERF` ticks over `dt_secs`.
pub(crate) fn compute_core_effective_clock_mhz(prev: u64, cur: u64, dt_secs: f64) -> Option<f64> {
    if !(0.05..=65.0).contains(&dt_secs) || cur <= prev {
        return None;
    }
    let eff_mhz = (cur - prev) as f64 / dt_secs / 1e6;
    (eff_mhz.is_finite() && (100.0..=12_000.0).contains(&eff_mhz)).then_some(eff_mhz)
}

/// Aggregates valid per-core `APERF` effective clock readings into an active-core average (MHz).
///
/// Under load (`peak >= 1000 MHz`), excludes C-state sleeping cores whose effective clock is
/// below `peak * 0.55` so partial-core / single-CCD workloads report the true effective clock of
/// the active cores without false-positive clock-stretching alerts. During full-CPU idle
/// (`peak < 1000 MHz`), averages all valid readings (`>= 100 MHz`).
pub(crate) fn aggregate_effective_clock_mhz(readings: &[f64]) -> Option<f64> {
    let valid: Vec<f64> = readings
        .iter()
        .copied()
        .filter(|&mhz| mhz.is_finite() && (100.0..=12_000.0).contains(&mhz))
        .collect();
    if valid.is_empty() {
        return None;
    }
    let peak = valid.iter().copied().fold(0.0_f64, f64::max);
    let active_floor = if peak >= ACTIVE_CORE_FILTER_MIN_PEAK_MHZ {
        peak * ACTIVE_CORE_PEAK_RATIO
    } else {
        100.0
    };
    let mut sum = 0.0_f64;
    let mut count = 0_usize;
    for mhz in valid {
        if mhz >= active_floor {
            sum += mhz;
            count += 1;
        }
    }
    (count > 0).then_some(sum / count as f64)
}

#[cfg(all(target_os = "windows", target_arch = "x86_64"))]
mod imp {
    use super::{
        MAX_APERF_SAMPLE_CORES, PAWNIO_MIN_VERSION, PAWNIO_SOURCE, PawnIoStatus,
        aggregate_effective_clock_mhz, amd_ccd_smn_layout, amd_model_tctl_offset,
        compute_core_effective_clock_mhz, compute_rapl_watts, decode_amd_ccd_temp,
        decode_amd_tctl_tdie, decode_cpuid_family_model, decode_intel_dts_temp,
        decode_rapl_energy_unit, select_aperf_sample_cores,
    };
    use crate::elevation::is_process_elevated;
    use crate::privileged_sensors::PrivilegedSensorSnapshot;
    use std::arch::x86_64::__cpuid;
    use std::mem::zeroed;
    use std::ptr;
    use std::time::{Duration, Instant};
    use windows_sys::Win32::Foundation::{
        CloseHandle, ERROR_ACCESS_DENIED, GENERIC_READ, GENERIC_WRITE, GetLastError, HANDLE,
        INVALID_HANDLE_VALUE, WAIT_ABANDONED, WAIT_OBJECT_0,
    };
    use windows_sys::Win32::Storage::FileSystem::{
        CreateFileW, FILE_ATTRIBUTE_NORMAL, FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE,
        OPEN_EXISTING, SYNCHRONIZE,
    };
    use windows_sys::Win32::System::IO::DeviceIoControl;
    use windows_sys::Win32::System::Services::{
        CloseServiceHandle, OpenSCManagerW, OpenServiceW, QueryServiceStatus, SC_MANAGER_CONNECT,
        SERVICE_QUERY_STATUS, SERVICE_RUNNING, SERVICE_STATUS,
    };
    use windows_sys::Win32::System::Threading::{
        CreateMutexW, GetCurrentProcess, GetCurrentThread, GetProcessAffinityMask,
        MUTEX_MODIFY_STATE, OpenMutexW, ReleaseMutex, SetThreadAffinityMask, WaitForSingleObject,
    };

    const PAWNIO_DEVICE_PATH: &str = r"\\?\GLOBALROOT\Device\PawnIO";
    const IOCTL_PAWNIO_LOAD: u32 = (41394 << 16) | (0x821 << 2);
    const IOCTL_PAWNIO_EXEC: u32 = (41394 << 16) | (0x841 << 2);
    const IOCTL_PAWNIO_VERSION: u32 = (41394 << 16) | (0x861 << 2);

    const MUTEX_PCI: &str = r"Global\Access_PCI";
    const BUS_LOCK_TIMEOUT_MS: u32 = 20;
    const STALE_READING_MAX_AGE: Duration = Duration::from_secs(3);

    const MOD_AMD_FAM17: &[u8] = include_bytes!("../vendor/pawnio/AMDFamily17.bin");
    const MOD_INTEL_MSR: &[u8] = include_bytes!("../vendor/pawnio/IntelMSR.bin");

    fn to_wide_null(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    fn open_pawnio_device() -> Result<HANDLE, u32> {
        let wide = to_wide_null(PAWNIO_DEVICE_PATH);
        let handle = unsafe {
            CreateFileW(
                wide.as_ptr(),
                GENERIC_READ | GENERIC_WRITE,
                FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
                ptr::null(),
                OPEN_EXISTING,
                FILE_ATTRIBUTE_NORMAL,
                ptr::null_mut(),
            )
        };
        if handle == INVALID_HANDLE_VALUE || handle.is_null() {
            Err(unsafe { GetLastError() })
        } else {
            Ok(handle)
        }
    }

    fn query_device_version(handle: HANDLE) -> Option<u32> {
        let mut ver: u32 = 0;
        let mut returned: u32 = 0;
        let ok = unsafe {
            DeviceIoControl(
                handle,
                IOCTL_PAWNIO_VERSION,
                ptr::null(),
                0,
                (&mut ver as *mut u32).cast(),
                4,
                &mut returned,
                ptr::null_mut(),
            )
        };
        (ok != 0 && returned == 4).then_some(ver)
    }

    pub(super) fn probe_pawnio_status() -> PawnIoStatus {
        match open_pawnio_device() {
            Ok(handle) => {
                let ver = query_device_version(handle);
                unsafe { CloseHandle(handle) };
                if let Some(v) = ver
                    && v >= PAWNIO_MIN_VERSION
                {
                    return PawnIoStatus::Ready {
                        major: (v >> 16) & 0xFF,
                        minor: (v >> 8) & 0xFF,
                        patch: v & 0xFF,
                    };
                }
                PawnIoStatus::ServiceStopped
            }
            Err(code) if code == ERROR_ACCESS_DENIED => PawnIoStatus::NeedsAdmin,
            Err(_) => probe_pawnio_scm(),
        }
    }

    fn probe_pawnio_scm() -> PawnIoStatus {
        let scm = unsafe { OpenSCManagerW(ptr::null(), ptr::null(), SC_MANAGER_CONNECT) };
        if scm.is_null() {
            return PawnIoStatus::NotInstalled;
        }
        let svc_name = to_wide_null("PawnIO");
        let svc = unsafe { OpenServiceW(scm, svc_name.as_ptr(), SERVICE_QUERY_STATUS) };
        if svc.is_null() {
            unsafe { CloseServiceHandle(scm) };
            return PawnIoStatus::NotInstalled;
        }
        let mut status: SERVICE_STATUS = unsafe { zeroed() };
        let ok = unsafe { QueryServiceStatus(svc, &mut status) };
        unsafe {
            CloseServiceHandle(svc);
            CloseServiceHandle(scm);
        }
        if ok != 0 && status.dwCurrentState == SERVICE_RUNNING {
            if !is_process_elevated() {
                PawnIoStatus::NeedsAdmin
            } else {
                PawnIoStatus::ServiceStopped
            }
        } else {
            PawnIoStatus::ServiceStopped
        }
    }

    /// RAII cross-monitor Windows Global Mutex guard (`Global\Access_PCI`).
    struct GlobalBusLock {
        handle: HANDLE,
    }

    impl GlobalBusLock {
        fn acquire(name: &str, timeout_ms: u32) -> Option<Self> {
            let wide = to_wide_null(name);
            let mut handle =
                unsafe { OpenMutexW(SYNCHRONIZE | MUTEX_MODIFY_STATE, 0, wide.as_ptr()) };
            if handle.is_null() {
                handle = unsafe { CreateMutexW(ptr::null(), 0, wide.as_ptr()) };
            }
            if handle.is_null() {
                return None;
            }
            let wait = unsafe { WaitForSingleObject(handle, timeout_ms) };
            if wait == WAIT_OBJECT_0 || wait == WAIT_ABANDONED {
                Some(Self { handle })
            } else {
                unsafe { CloseHandle(handle) };
                None
            }
        }
    }

    impl Drop for GlobalBusLock {
        fn drop(&mut self) {
            unsafe {
                ReleaseMutex(self.handle);
                CloseHandle(self.handle);
            }
        }
    }

    /// Restores the calling thread's original affinity mask on drop after multi-core MSR reads.
    struct ThreadAffinityRestore {
        orig_mask: Option<usize>,
    }

    impl ThreadAffinityRestore {
        fn new() -> Self {
            Self { orig_mask: None }
        }

        fn pin_to_core(&mut self, core_idx: u32) -> bool {
            let Some(mask) = 1usize.checked_shl(core_idx) else {
                return false;
            };
            let prev = unsafe { SetThreadAffinityMask(GetCurrentThread(), mask) };
            if prev == 0 {
                return false;
            }
            if self.orig_mask.is_none() {
                self.orig_mask = Some(prev);
            }
            true
        }
    }

    impl Drop for ThreadAffinityRestore {
        fn drop(&mut self) {
            if let Some(mask) = self.orig_mask
                && mask != 0
            {
                unsafe {
                    let _ = SetThreadAffinityMask(GetCurrentThread(), mask);
                }
            }
        }
    }

    struct AperfCoreState {
        core_idx: u32,
        prev: Option<(u64, Instant)>,
    }

    /// Multi-core `APERF` sampler that avoids Core 0 bias and averages across CCDs.
    struct MultiCoreAperfSampler {
        cores: Vec<AperfCoreState>,
    }

    impl MultiCoreAperfSampler {
        fn new(module: &PawnIoModule, msr: u64) -> Self {
            let mut proc_mask: usize = 0;
            let mut sys_mask: usize = 0;
            let ok = unsafe {
                GetProcessAffinityMask(GetCurrentProcess(), &mut proc_mask, &mut sys_mask)
            };
            let mask = if ok != 0 && proc_mask != 0 {
                proc_mask
            } else {
                1usize
            };
            let selected = select_aperf_sample_cores(mask, MAX_APERF_SAMPLE_CORES);
            let mut cores: Vec<AperfCoreState> = selected
                .into_iter()
                .map(|core_idx| AperfCoreState {
                    core_idx,
                    prev: None,
                })
                .collect();

            let mut guard = ThreadAffinityRestore::new();
            for core in &mut cores {
                if guard.pin_to_core(core.core_idx)
                    && let Some(val) = module.read_msr(msr)
                {
                    core.prev = Some((val, Instant::now()));
                }
            }
            Self { cores }
        }

        fn sample_mhz(&mut self, module: &PawnIoModule, msr: u64) -> Option<f64> {
            let mut readings = Vec::with_capacity(self.cores.len());
            let mut guard = ThreadAffinityRestore::new();
            for core in &mut self.cores {
                if !guard.pin_to_core(core.core_idx) {
                    continue;
                }
                let Some(cur) = module.read_msr(msr) else {
                    continue;
                };
                let now = Instant::now();
                if let Some((prev, prev_at)) = core.prev {
                    let dt = now.duration_since(prev_at).as_secs_f64();
                    if let Some(mhz) = compute_core_effective_clock_mhz(prev, cur, dt) {
                        readings.push(mhz);
                    }
                }
                core.prev = Some((cur, now));
            }
            aggregate_effective_clock_mhz(&readings)
        }
    }

    struct PawnIoModule {
        handle: HANDLE,
    }

    impl PawnIoModule {
        fn load(blob: &[u8]) -> Option<Self> {
            let handle = open_pawnio_device().ok()?;
            let ver = query_device_version(handle);
            if ver.is_none_or(|v| v < PAWNIO_MIN_VERSION) {
                unsafe { CloseHandle(handle) };
                return None;
            }
            let mut returned: u32 = 0;
            let ok = unsafe {
                DeviceIoControl(
                    handle,
                    IOCTL_PAWNIO_LOAD,
                    blob.as_ptr().cast(),
                    blob.len() as u32,
                    ptr::null_mut(),
                    0,
                    &mut returned,
                    ptr::null_mut(),
                )
            };
            if ok == 0 {
                unsafe { CloseHandle(handle) };
                return None;
            }
            Some(Self { handle })
        }

        fn execute(&self, fn_name: &str, inputs: &[u64], out_len: usize) -> Option<Vec<u64>> {
            let name_bytes = fn_name.as_bytes();
            if name_bytes.len() >= 32 {
                return None;
            }
            let mut in_buf = vec![0u8; 32 + inputs.len() * 8];
            in_buf[..name_bytes.len()].copy_from_slice(name_bytes);
            for (i, &val) in inputs.iter().enumerate() {
                let off = 32 + i * 8;
                in_buf[off..off + 8].copy_from_slice(&val.to_le_bytes());
            }

            let mut out_buf = vec![0u64; out_len];
            let out_bytes = (out_len * 8) as u32;
            let mut returned: u32 = 0;
            let ok = unsafe {
                DeviceIoControl(
                    self.handle,
                    IOCTL_PAWNIO_EXEC,
                    in_buf.as_ptr().cast(),
                    in_buf.len() as u32,
                    if out_len == 0 {
                        ptr::null_mut()
                    } else {
                        out_buf.as_mut_ptr().cast()
                    },
                    out_bytes,
                    &mut returned,
                    ptr::null_mut(),
                )
            };
            if ok != 0 && returned == out_bytes {
                Some(out_buf)
            } else {
                None
            }
        }

        fn read_msr(&self, msr: u64) -> Option<u64> {
            self.execute("ioctl_read_msr", &[msr], 1).map(|v| v[0])
        }

        fn read_smn(&self, addr: u32) -> Option<u32> {
            self.execute("ioctl_read_smn", &[u64::from(addr)], 1)
                .map(|v| v[0] as u32)
        }
    }

    impl Drop for PawnIoModule {
        fn drop(&mut self) {
            unsafe { CloseHandle(self.handle) };
        }
    }

    #[derive(Debug, Clone)]
    struct CpuIdentity {
        is_amd: bool,
        is_intel: bool,
        family: u32,
        model: u32,
        brand: String,
    }

    fn detect_cpu_identity() -> CpuIdentity {
        let leaf0 = __cpuid(0);
        let mut vendor_bytes = [0u8; 12];
        vendor_bytes[0..4].copy_from_slice(&leaf0.ebx.to_le_bytes());
        vendor_bytes[4..8].copy_from_slice(&leaf0.edx.to_le_bytes());
        vendor_bytes[8..12].copy_from_slice(&leaf0.ecx.to_le_bytes());
        let vendor = std::str::from_utf8(&vendor_bytes).unwrap_or("");

        let leaf1 = __cpuid(1);
        let (family, model) = decode_cpuid_family_model(leaf1.eax);

        let ext_max = __cpuid(0x8000_0000).eax;
        let mut brand_bytes = Vec::with_capacity(48);
        if ext_max >= 0x8000_0004 {
            for leaf in 0x8000_0002..=0x8000_0004 {
                let r = __cpuid(leaf);
                brand_bytes.extend_from_slice(&r.eax.to_le_bytes());
                brand_bytes.extend_from_slice(&r.ebx.to_le_bytes());
                brand_bytes.extend_from_slice(&r.ecx.to_le_bytes());
                brand_bytes.extend_from_slice(&r.edx.to_le_bytes());
            }
        }
        let end = brand_bytes
            .iter()
            .position(|&b| b == 0)
            .unwrap_or(brand_bytes.len());
        let brand = String::from_utf8_lossy(&brand_bytes[..end])
            .trim()
            .to_string();

        CpuIdentity {
            is_amd: vendor == "AuthenticAMD",
            is_intel: vendor == "GenuineIntel",
            family,
            model,
            brand,
        }
    }

    // ── AMD Zen 1-5 Reader (AMDFamily17.bin) ─────────────────────────────────

    struct AmdZenReader {
        module: PawnIoModule,
        tctl_offset: f64,
        ccd_layout: Option<(u32, usize)>,
        energy_unit: Option<f64>,
        prev_energy: Option<(u32, Instant)>,
        aperf: MultiCoreAperfSampler,
        last_temp: Option<(f64, Instant)>,
        last_ccd_delta: Option<(f64, Instant)>,
    }

    impl AmdZenReader {
        fn open(cpu: &CpuIdentity) -> Option<Self> {
            if !cpu.is_amd || !(0x17..=0x1A).contains(&cpu.family) {
                return None;
            }
            let module = PawnIoModule::load(MOD_AMD_FAM17)?;
            let energy_unit = module
                .read_msr(0xC001_0299)
                .and_then(|u| decode_rapl_energy_unit(u, false));
            let now = Instant::now();
            let prev_energy = module.read_msr(0xC001_029B).map(|v| (v as u32, now));
            let aperf = MultiCoreAperfSampler::new(&module, 0xC000_00E8);

            Some(Self {
                module,
                tctl_offset: amd_model_tctl_offset(cpu.family, &cpu.brand),
                ccd_layout: amd_ccd_smn_layout(cpu.family, cpu.model),
                energy_unit,
                prev_energy,
                aperf,
                last_temp: None,
                last_ccd_delta: None,
            })
        }

        fn collect(&mut self, snap: &mut PrivilegedSensorSnapshot) {
            let now = Instant::now();

            // 1) SMN Tctl/Tdie + CCD1..CCDn under Global\Access_PCI
            if let Some(_pci_lock) = GlobalBusLock::acquire(MUTEX_PCI, BUS_LOCK_TIMEOUT_MS) {
                if let Some(raw) = self.module.read_smn(0x0005_9800)
                    && let Some((_, tdie)) = decode_amd_tctl_tdie(raw, self.tctl_offset)
                {
                    self.last_temp = Some((tdie, now));
                }

                if let Some((base, count)) = self.ccd_layout {
                    let mut min_ccd = f64::INFINITY;
                    let mut max_ccd = f64::NEG_INFINITY;
                    let mut valid_ccds = 0usize;
                    for i in 0..count {
                        if let Some(raw) = self.module.read_smn(base + (i as u32) * 4)
                            && let Some(t) = decode_amd_ccd_temp(raw)
                        {
                            min_ccd = min_ccd.min(t);
                            max_ccd = max_ccd.max(t);
                            valid_ccds += 1;
                        }
                    }
                    if valid_ccds >= 2 {
                        self.last_ccd_delta = Some(((max_ccd - min_ccd).abs(), now));
                    }
                }
            }

            if let Some((t, at)) = self.last_temp
                && now.duration_since(at) <= STALE_READING_MAX_AGE
            {
                snap.cpu_temp_c = Some(t);
            }
            if let Some((d, at)) = self.last_ccd_delta
                && now.duration_since(at) <= STALE_READING_MAX_AGE
            {
                snap.cpu_ccd_delta_c = Some(d);
            }

            // 2) RAPL Package Power (MSR 0xC001_029B)
            if let Some(unit) = self.energy_unit
                && let Some(raw) = self.module.read_msr(0xC001_029B)
            {
                let cur = raw as u32;
                if let Some((prev, prev_at)) = self.prev_energy {
                    let dt = now.duration_since(prev_at).as_secs_f64();
                    snap.cpu_power_w = compute_rapl_watts(prev, cur, unit, dt);
                }
                self.prev_energy = Some((cur, now));
            }

            // 3) Effective Clock (APERF_RO 0xC000_00E8, multi-core average avoiding Core 0 bias)
            snap.cpu_effective_clock_mhz = self.aperf.sample_mhz(&self.module, 0xC000_00E8);
        }
    }

    // ── Intel Core Reader (IntelMSR.bin) ─────────────────────────────────────

    struct IntelCoreReader {
        msr: PawnIoModule,
        tj_max: Option<u32>,
        has_pkg_dts: bool,
        energy_unit: Option<f64>,
        prev_energy: Option<(u32, Instant)>,
        aperf: MultiCoreAperfSampler,
    }

    impl IntelCoreReader {
        fn open(cpu: &CpuIdentity) -> Option<Self> {
            if !cpu.is_intel || cpu.family != 6 {
                return None;
            }
            let msr = PawnIoModule::load(MOD_INTEL_MSR)?;
            let leaf6 = __cpuid(6).eax;
            let has_pkg_dts = (leaf6 & (1 << 6)) != 0;
            let tj_max = msr
                .read_msr(0x1A2)
                .map(|v| ((v >> 16) & 0xFF) as u32)
                .filter(|t| (50..=125).contains(t));
            let atom_quirk = matches!(cpu.model, 0x37 | 0x4A | 0x4C | 0x4D | 0x5A);
            let energy_unit = msr
                .read_msr(0x606)
                .and_then(|u| decode_rapl_energy_unit(u, atom_quirk));
            let now = Instant::now();
            let prev_energy = msr.read_msr(0x611).map(|v| (v as u32, now));
            let aperf = MultiCoreAperfSampler::new(&msr, 0xE8);

            Some(Self {
                msr,
                tj_max,
                has_pkg_dts,
                energy_unit,
                prev_energy,
                aperf,
            })
        }

        fn collect(&mut self, snap: &mut PrivilegedSensorSnapshot) {
            let now = Instant::now();

            if let Some(tj) = self.tj_max {
                let pkg = if self.has_pkg_dts {
                    self.msr
                        .read_msr(0x1B1)
                        .and_then(|v| decode_intel_dts_temp(v, tj))
                } else {
                    None
                };
                snap.cpu_temp_c = pkg.or_else(|| {
                    self.msr
                        .read_msr(0x19C)
                        .and_then(|v| decode_intel_dts_temp(v, tj))
                });
            }

            if let Some(unit) = self.energy_unit
                && let Some(raw) = self.msr.read_msr(0x611)
            {
                let cur = raw as u32;
                if let Some((prev, prev_at)) = self.prev_energy {
                    let dt = now.duration_since(prev_at).as_secs_f64();
                    snap.cpu_power_w = compute_rapl_watts(prev, cur, unit, dt);
                }
                self.prev_energy = Some((cur, now));
            }

            snap.cpu_effective_clock_mhz = self.aperf.sample_mhz(&self.msr, 0xE8);
        }
    }

    /// Unified in-process PawnIO CPU sensor collector (AMD Zen SMN/MSR & Intel Core MSR).
    pub struct PawnIoSensorCollector {
        amd: Option<AmdZenReader>,
        intel: Option<IntelCoreReader>,
    }

    impl PawnIoSensorCollector {
        pub fn open() -> Option<Self> {
            if !probe_pawnio_status().is_ready() {
                return None;
            }
            let cpu = detect_cpu_identity();
            let amd = AmdZenReader::open(&cpu);
            let intel = if amd.is_none() {
                IntelCoreReader::open(&cpu)
            } else {
                None
            };
            if amd.is_none() && intel.is_none() {
                return None;
            }
            Some(Self { amd, intel })
        }

        pub fn collect_snapshot(&mut self) -> Option<PrivilegedSensorSnapshot> {
            let mut snap = PrivilegedSensorSnapshot {
                source: Some(PAWNIO_SOURCE),
                ..Default::default()
            };
            if let Some(ref mut amd) = self.amd {
                amd.collect(&mut snap);
            } else if let Some(ref mut intel) = self.intel {
                intel.collect(&mut snap);
            }
            snap.has_any_reading().then_some(snap)
        }
    }
}

#[cfg(not(all(target_os = "windows", target_arch = "x86_64")))]
mod imp {
    use super::PawnIoStatus;
    use crate::privileged_sensors::PrivilegedSensorSnapshot;

    pub(super) fn probe_pawnio_status() -> PawnIoStatus {
        PawnIoStatus::Unsupported
    }

    pub struct PawnIoSensorCollector;

    impl PawnIoSensorCollector {
        pub fn open() -> Option<Self> {
            None
        }

        pub fn collect_snapshot(&mut self) -> Option<PrivilegedSensorSnapshot> {
            None
        }
    }
}

pub use imp::PawnIoSensorCollector;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_amd_zen5_9950x_tctl_tdie_and_ccd_registers() {
        // Family 0x1A, Model 0x44 (Granite Ridge Ryzen 9 9950X): offset 0.0, CCD base 0x59B08
        assert_eq!(amd_model_tctl_offset(0x1A, "AMD Ryzen 9 9950X"), 0.0);
        assert_eq!(amd_model_tctl_offset(0x17, "AMD Ryzen 7 1800X"), 20.0);
        assert_eq!(amd_model_tctl_offset(0x17, "AMD Ryzen 7 2700X"), 10.0);
        assert_eq!(amd_ccd_smn_layout(0x1A, 0x44), Some((0x0005_9B08, 8)));

        // Tctl = 74.5 C without range offset -> 74.5 / 0.125 = 596 -> 596 << 21
        let raw_tctl = 596u32 << 21;
        let (tctl, tdie) = decode_amd_tctl_tdie(raw_tctl, 0.0).expect("valid tctl");
        assert!((tctl - 74.5).abs() < 1e-6);
        assert!((tdie - 74.5).abs() < 1e-6);

        // With range offset bit 19 (-49 C): (988 * 0.125) - 49.0 = 74.5 C
        let raw_offset = (988u32 << 21) | (1 << 19);
        let (_, tdie2) = decode_amd_tctl_tdie(raw_offset, 0.0).expect("valid offset tctl");
        assert!((tdie2 - 74.5).abs() < 1e-6);

        // CCD temp = 72.0 C -> (72.0 + 49.0) / 0.125 = 968 | bit 11 valid
        let ccd_raw = 968u32 | (1 << 11);
        assert!((decode_amd_ccd_temp(ccd_raw).unwrap() - 72.0).abs() < 1e-6);
        assert_eq!(decode_amd_ccd_temp(968u32), None); // bit 11 unset
        assert_eq!(decode_amd_ccd_temp(u32::MAX), None);
    }

    #[test]
    fn decodes_intel_dts_and_rapl_registers() {
        // TjMax = 100 C, readout = 27 -> 73 C
        let status = (1u64 << 31) | (27u64 << 16);
        assert!((decode_intel_dts_temp(status, 100).unwrap() - 73.0).abs() < 1e-6);
        assert_eq!(decode_intel_dts_temp(27u64 << 16, 100), None); // bit 31 invalid

        // RAPL energy unit exponent = 16 -> 2^-16 J; 100 W over 0.5 s = 50 J = 3,276,800 ticks
        let unit = decode_rapl_energy_unit(16u64 << 8, false).expect("unit");
        let w = compute_rapl_watts(1000, 1000 + 3_276_800, unit, 0.5).expect("watts");
        assert!((w - 100.0).abs() < 1e-3);
        // Wrapping 32-bit counter across u32::MAX
        let wrapped =
            compute_rapl_watts(u32::MAX - 999, 3_276_800 - 1000, unit, 0.5).expect("wrap");
        assert!((wrapped - 100.0).abs() < 1e-3);
    }

    #[test]
    fn decodes_cpuid_extended_family_and_model_for_zen5_and_intel() {
        // AMD Family 1Ah (0xF + 0xB), Model 0x44 -> ext_fam=0xB, ext_mod=0x4, base_fam=0xF, base_mod=0x4
        let zen5_eax = (0x0Bu32 << 20) | (0x4u32 << 16) | (0xFu32 << 8) | (0x4u32 << 4);
        assert_eq!(decode_cpuid_family_model(zen5_eax), (0x1A, 0x44));
        // Intel Family 6, Model 0xB7 (Raptor Lake) -> ext_mod=0xB, base_fam=6, base_mod=7
        let intel_eax = (0xBu32 << 16) | (6u32 << 8) | (7u32 << 4);
        assert_eq!(decode_cpuid_family_model(intel_eax), (6, 0xB7));
    }

    #[test]
    fn selects_multi_core_aperf_targets_avoiding_core0_and_spanning_ccds() {
        // 32-thread dual-CCD CPU (Ryzen 9 9950X): 8 even physical cores across CCD0 & CCD1, no Core 0.
        let mask_32t: usize = 0xFFFF_FFFF;
        let cores = select_aperf_sample_cores(mask_32t, MAX_APERF_SAMPLE_CORES);
        assert_eq!(cores.len(), 8);
        assert!(!cores.contains(&0));
        assert!(cores.iter().all(|&c| c % 2 == 0));
        assert!(cores.iter().any(|&c| c < 16), "must cover CCD0");
        assert!(cores.iter().any(|&c| c >= 16), "must cover CCD1");
        assert_eq!(cores, vec![2, 6, 10, 14, 18, 22, 26, 30]);

        // 16-thread CPU: 7 even non-zero cores.
        let cores_16t = select_aperf_sample_cores(0xFFFF, MAX_APERF_SAMPLE_CORES);
        assert_eq!(cores_16t, vec![2, 4, 6, 8, 10, 12, 14]);

        // 4-thread CPU: fewer than 4 even non-zero cores -> all non-zero cores.
        assert_eq!(select_aperf_sample_cores(0b1111, 8), vec![1, 2, 3]);
        // 2-thread CPU -> core 1 only.
        assert_eq!(select_aperf_sample_cores(0b11, 8), vec![1]);
        // 1-thread VM -> graceful fallback to core 0.
        assert_eq!(select_aperf_sample_cores(0b1, 8), vec![0]);
        // Empty mask or max_cores = 0 -> empty.
        assert!(select_aperf_sample_cores(0, 8).is_empty());
        assert!(select_aperf_sample_cores(0xFFFF, 0).is_empty());
    }

    #[test]
    fn computes_and_aggregates_multi_core_effective_clocks_with_bounds() {
        // 5000 MHz over 0.5 s = 2.5e9 APERF ticks.
        let mhz = compute_core_effective_clock_mhz(1_000_000, 2_501_000_000, 0.5).unwrap();
        assert!((mhz - 5000.0).abs() < 1e-6);
        // Non-monotonic, zero/short dt, or out-of-range readings are rejected cleanly.
        assert_eq!(compute_core_effective_clock_mhz(5000, 5000, 0.5), None);
        assert_eq!(compute_core_effective_clock_mhz(5000, 4000, 0.5), None);
        assert_eq!(
            compute_core_effective_clock_mhz(0, 2_500_000_000, 0.01),
            None
        );
        assert_eq!(compute_core_effective_clock_mhz(0, 10_000, 0.5), None); // 0.02 MHz sleeping core
        assert_eq!(
            compute_core_effective_clock_mhz(0, 20_000_000_000, 0.5),
            None
        ); // 40 GHz spike rejected

        // All-core full load: all active cores averaged together, NaN/spikes/sub-100 ignored.
        let avg =
            aggregate_effective_clock_mhz(&[4900.0, 5100.0, 40.0, f64::NAN, 15_000.0, 5000.0])
                .expect("valid avg");
        assert!((avg - 5000.0).abs() < 1e-9);
        assert_eq!(aggregate_effective_clock_mhz(&[10.0, f64::NAN]), None);
        assert_eq!(aggregate_effective_clock_mhz(&[]), None);
    }

    #[test]
    fn active_core_effective_clock_excludes_sleeping_ccds_without_hiding_clock_stretching() {
        // 1) Single-CCD Hotspot (4 active cores on CCD0 ~5060 MHz, 4 sleeping cores on CCD1 180-900 MHz):
        let hotspot = [5080.0, 5040.0, 5060.0, 5060.0, 180.0, 420.0, 890.0, 260.0];
        let eff = aggregate_effective_clock_mhz(&hotspot).expect("hotspot avg");
        assert!((eff - 5060.0).abs() < 1e-6, "got {eff}");
        let (ratio, stretched) = caliper_core::detect_clock_stretching(5100.0, eff, Some(52.0));
        assert!(ratio > 0.99);
        assert!(
            !stretched,
            "partial-core load must not false-trigger stretching"
        );

        // 2) All-core heavy AVX-512 load (all 8 cores active ~3600 MHz):
        let all_core = [
            3590.0, 3600.0, 3610.0, 3595.0, 3605.0, 3595.0, 3600.0, 3605.0,
        ];
        let all_avg = aggregate_effective_clock_mhz(&all_core).expect("all-core avg");
        assert!((all_avg - 3600.0).abs() < 1e-6);

        // 3) All-core load with real clock stretching (reported 5000 MHz, one CCD stretching to 4200 MHz):
        let stretched_cores = [
            4950.0, 4950.0, 4950.0, 4950.0, 4200.0, 4200.0, 4200.0, 4200.0,
        ];
        let stretched_avg = aggregate_effective_clock_mhz(&stretched_cores).expect("stretched avg");
        assert!((stretched_avg - 4575.0).abs() < 1e-6);
        let (_, detected) =
            caliper_core::detect_clock_stretching(5000.0, stretched_avg, Some(99.0));
        assert!(detected, "real clock stretching must still be detected");

        // 4) Hybrid P+E all-core load (P-cores 5000 MHz + E-cores 3800 MHz -> 0.76x >= 0.55x):
        let hybrid = [5000.0, 5000.0, 3800.0, 3800.0];
        let hybrid_avg = aggregate_effective_clock_mhz(&hybrid).expect("hybrid avg");
        assert!((hybrid_avg - 4400.0).abs() < 1e-6);

        // 5) Full-CPU C-state idle (all cores < 1000 MHz): averages all valid cores >= 100 MHz.
        let idle = [180.0, 220.0, 260.0, 140.0];
        let idle_avg = aggregate_effective_clock_mhz(&idle).expect("idle avg");
        assert!((idle_avg - 200.0).abs() < 1e-6);
    }

    #[test]
    fn pawnio_status_probe_never_panics() {
        let _status = probe_pawnio_status();
    }
}
