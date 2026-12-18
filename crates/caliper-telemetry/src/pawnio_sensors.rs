//! Direct in-process PawnIO hardware sensor reader (clean-room Rust implementation).
//!
//! Communicates exclusively with an already-installed official Microsoft-signed `PawnIO` kernel
//! driver (`\\?\GLOBALROOT\Device\PawnIO`) via Win32 `CreateFileW` + `DeviceIoControl`, loading
//! unmodified official signed `PawnIO.Modules` (v0.2.12, LGPL-2.1-or-later) bytecode modules:
//! - `AMDFamily17.bin`: AMD Zen 1–5 (Family 17h–1Ah, incl. Ryzen 9 9950X) Tctl/Tdie, CCD1..CCDn
//!   temperatures, RAPL package power, and APERF effective clocks.
//! - `IntelMSR.bin`: Intel Family 6 DTS package/core temperature, RAPL package power, and APERF
//!   effective clocks.
//! - `IntelPCHThermal.bin`: Intel chipset (PCH) temperature.
//! - `LpcIO.bin`: Nuvoton NCT6779D/679xD and ITE IT86xx/87xx Super I/O motherboard temperature.
//!
//! Coordinates cross-monitor bus access using standard Windows global mutexes (`Global\Access_PCI`
//! and `Global\Access_ISABUS.HTP.Method`) with bounded 20 ms timeouts so concurrent monitoring
//! tools (Argus, HWiNFO, LibreHardwareMonitor) never collide. Every failure degrades gracefully
//! to `None` and never panics.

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

/// Decodes Intel PCH thermal register returned by `IntelPCHThermal.bin::ioctl_read_raw`.
pub(crate) fn decode_intel_pch_temp(raw: u64, route: u64) -> Option<f64> {
    let temp = match route {
        1 => (raw & 0x1FF) as f64 * 0.5 - 50.0,
        2 => {
            if (raw & (1 << 9)) == 0 {
                return None;
            }
            f64::from((((raw as u16) << 7) as i16) >> 7)
        }
        _ => return None,
    };
    (5.0..=125.0).contains(&temp).then_some(temp)
}

/// Decodes a Nuvoton NCT679x half-degree temperature register pair (`int_byte`, `half_byte`).
pub(crate) fn decode_nuvoton_half_deg(int_byte: u8, half_byte: u8, half_bit: u8) -> Option<f64> {
    let temp = f64::from(int_byte as i8) + f64::from((half_byte >> half_bit) & 1) * 0.5;
    (10.0..=95.0).contains(&temp).then_some(temp)
}

/// Decodes an integer Super I/O motherboard sensor byte (`10.0..=95.0 °C` rejects open pins).
pub(crate) fn decode_board_temp_i8(raw: u8) -> Option<f64> {
    let temp = f64::from(raw as i8);
    (10.0..=95.0).contains(&temp).then_some(temp)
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

#[cfg(all(target_os = "windows", target_arch = "x86_64"))]
mod imp {
    use super::{
        PAWNIO_MIN_VERSION, PAWNIO_SOURCE, PawnIoStatus, amd_ccd_smn_layout, amd_model_tctl_offset,
        compute_rapl_watts, decode_amd_ccd_temp, decode_amd_tctl_tdie, decode_board_temp_i8,
        decode_cpuid_family_model, decode_intel_dts_temp, decode_intel_pch_temp,
        decode_nuvoton_half_deg, decode_rapl_energy_unit,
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
        CreateMutexW, GetCurrentThread, MUTEX_MODIFY_STATE, OpenMutexW, ReleaseMutex,
        SetThreadAffinityMask, WaitForSingleObject,
    };

    const PAWNIO_DEVICE_PATH: &str = r"\\?\GLOBALROOT\Device\PawnIO";
    const IOCTL_PAWNIO_LOAD: u32 = (41394 << 16) | (0x821 << 2);
    const IOCTL_PAWNIO_EXEC: u32 = (41394 << 16) | (0x841 << 2);
    const IOCTL_PAWNIO_VERSION: u32 = (41394 << 16) | (0x861 << 2);

    const MUTEX_PCI: &str = r"Global\Access_PCI";
    const MUTEX_ISA: &str = r"Global\Access_ISABUS.HTP.Method";
    const BUS_LOCK_TIMEOUT_MS: u32 = 20;
    const STALE_READING_MAX_AGE: Duration = Duration::from_secs(3);

    const MOD_AMD_FAM17: &[u8] = include_bytes!("../vendor/pawnio/AMDFamily17.bin");
    const MOD_INTEL_MSR: &[u8] = include_bytes!("../vendor/pawnio/IntelMSR.bin");
    const MOD_INTEL_PCH: &[u8] = include_bytes!("../vendor/pawnio/IntelPCHThermal.bin");
    const MOD_LPC_IO: &[u8] = include_bytes!("../vendor/pawnio/LpcIO.bin");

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

    /// RAII cross-monitor Windows Global Mutex guard (`Global\Access_PCI` / `Global\Access_ISABUS.HTP.Method`).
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

    /// Temporarily pins the current thread to logical processor 0 so sequential per-core
    /// `APERF` counter reads always come from the same core, restoring the prior mask on drop.
    struct Core0AffinityGuard {
        prev_mask: usize,
    }

    impl Core0AffinityGuard {
        fn enter() -> Self {
            let prev_mask = unsafe { SetThreadAffinityMask(GetCurrentThread(), 1) };
            Self { prev_mask }
        }
    }

    impl Drop for Core0AffinityGuard {
        fn drop(&mut self) {
            if self.prev_mask != 0 {
                unsafe {
                    let _ = SetThreadAffinityMask(GetCurrentThread(), self.prev_mask);
                }
            }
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
        prev_aperf: Option<(u64, Instant)>,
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
            let prev_aperf = {
                let _pin = Core0AffinityGuard::enter();
                module.read_msr(0xC000_00E8).map(|v| (v, now))
            };

            Some(Self {
                module,
                tctl_offset: amd_model_tctl_offset(cpu.family, &cpu.brand),
                ccd_layout: amd_ccd_smn_layout(cpu.family, cpu.model),
                energy_unit,
                prev_energy,
                prev_aperf,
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

            // 3) Effective Clock (APERF_RO 0xC000_00E8, pinned to core 0 for monotonicity)
            let cur_aperf = {
                let _pin = Core0AffinityGuard::enter();
                self.module.read_msr(0xC000_00E8)
            };
            if let Some(cur_aperf) = cur_aperf {
                if let Some((prev, prev_at)) = self.prev_aperf {
                    let dt = now.duration_since(prev_at).as_secs_f64();
                    if (0.05..=65.0).contains(&dt) && cur_aperf > prev {
                        let eff_mhz = (cur_aperf - prev) as f64 / dt / 1e6;
                        if (100.0..=12_000.0).contains(&eff_mhz) {
                            snap.cpu_effective_clock_mhz = Some(eff_mhz);
                        }
                    }
                }
                self.prev_aperf = Some((cur_aperf, now));
            }
        }
    }

    // ── Intel Core Reader (IntelMSR.bin + IntelPCHThermal.bin) ───────────────

    struct IntelCoreReader {
        msr: PawnIoModule,
        pch: Option<PawnIoModule>,
        tj_max: Option<u32>,
        has_pkg_dts: bool,
        energy_unit: Option<f64>,
        prev_energy: Option<(u32, Instant)>,
        prev_aperf: Option<(u64, Instant)>,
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
            let prev_aperf = {
                let _pin = Core0AffinityGuard::enter();
                msr.read_msr(0xE8).map(|v| (v, now))
            };
            let pch = PawnIoModule::load(MOD_INTEL_PCH);

            Some(Self {
                msr,
                pch,
                tj_max,
                has_pkg_dts,
                energy_unit,
                prev_energy,
                prev_aperf,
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

            let cur_aperf = {
                let _pin = Core0AffinityGuard::enter();
                self.msr.read_msr(0xE8)
            };
            if let Some(cur_aperf) = cur_aperf {
                if let Some((prev, prev_at)) = self.prev_aperf {
                    let dt = now.duration_since(prev_at).as_secs_f64();
                    if (0.05..=65.0).contains(&dt) && cur_aperf > prev {
                        let eff_mhz = (cur_aperf - prev) as f64 / dt / 1e6;
                        if (100.0..=12_000.0).contains(&eff_mhz) {
                            snap.cpu_effective_clock_mhz = Some(eff_mhz);
                        }
                    }
                }
                self.prev_aperf = Some((cur_aperf, now));
            }

            if snap.board_temp_c.is_none()
                && let Some(ref pch) = self.pch
                && let Some(out) = pch.execute("ioctl_read_raw", &[], 2)
            {
                snap.board_temp_c = decode_intel_pch_temp(out[0], out[1]);
            }
        }
    }

    // ── Motherboard Super I/O Reader (LpcIO.bin: Nuvoton NCT679x / ITE) ─────

    #[derive(Debug, Clone, Copy)]
    enum SuperIoKind {
        Nuvoton,
        Ite,
    }

    struct BoardSuperIoReader {
        module: PawnIoModule,
        kind: SuperIoKind,
        slot: u64,
        base_port: u16,
        last_temp: Option<(f64, Instant)>,
    }

    const NUVOTON_TEMP_SLOTS: [(u16, u16, u8, u16); 8] = [
        (0x0073, 0x0074, 7, 0x0100),
        (0x0075, 0x0076, 7, 0x0200),
        (0x0077, 0x0078, 7, 0x0300),
        (0x0079, 0x007A, 7, 0x0800),
        (0x007B, 0x007C, 7, 0x0900),
        (0x007D, 0x007E, 7, 0x0A00),
        (0x04A0, 0x049E, 6, 0x0B00),
        (0x04A2, 0x04A1, 7, 0x0C00),
    ];

    fn is_supported_nuvoton_id(chip_id: u16) -> bool {
        matches!(
            chip_id & 0xFFF0,
            0xC560 | 0xC800 | 0xC910 | 0xD120 | 0xD350 | 0xD420 | 0xD450 | 0xD800
        )
    }

    fn is_supported_ite_id(chip_id: u16) -> bool {
        matches!(
            chip_id,
            0x8728
                | 0x8771
                | 0x8772
                | 0x8620
                | 0x8625
                | 0x8628
                | 0x8655
                | 0x8665
                | 0x8686
                | 0x8688
                | 0x8689
                | 0x8695
                | 0x8696
        )
    }

    fn valid_hwm_bar(base: u16) -> bool {
        (0x0100..=0xFFF0).contains(&base) && (base & 7) == 0 && !(0x0CF8..=0x0CFF).contains(&base)
    }

    impl BoardSuperIoReader {
        fn open() -> Option<Self> {
            let module = PawnIoModule::load(MOD_LPC_IO)?;
            let _isa_lock = GlobalBusLock::acquire(MUTEX_ISA, BUS_LOCK_TIMEOUT_MS)?;

            for slot in [0u64, 1u64] {
                if module.execute("ioctl_select_slot", &[slot], 0).is_none() {
                    continue;
                }
                let index_port: u64 = if slot == 0 { 0x2E } else { 0x4E };

                // Try Nuvoton NCT6779D / NCT679xD
                if let Some(base) = Self::probe_nuvoton(&module, index_port) {
                    return Some(Self {
                        module,
                        kind: SuperIoKind::Nuvoton,
                        slot,
                        base_port: base,
                        last_temp: None,
                    });
                }

                // Try ITE IT86xx / IT87xx
                if let Some(base) = Self::probe_ite(&module, slot, index_port) {
                    return Some(Self {
                        module,
                        kind: SuperIoKind::Ite,
                        slot,
                        base_port: base,
                        last_temp: None,
                    });
                }
            }
            None
        }

        fn pio_outb(module: &PawnIoModule, port: u64, val: u8) -> Option<()> {
            module
                .execute("ioctl_pio_outb", &[port, u64::from(val)], 0)
                .map(|_| ())
        }

        fn pio_inb(module: &PawnIoModule, port: u64) -> Option<u8> {
            module
                .execute("ioctl_pio_inb", &[port], 1)
                .map(|v| v[0] as u8)
        }

        fn sio_inb(module: &PawnIoModule, reg: u8) -> Option<u8> {
            module
                .execute("ioctl_superio_inb", &[u64::from(reg)], 1)
                .map(|v| v[0] as u8)
        }

        fn sio_inw(module: &PawnIoModule, reg: u8) -> Option<u16> {
            module
                .execute("ioctl_superio_inw", &[u64::from(reg)], 1)
                .map(|v| v[0] as u16)
        }

        fn sio_outb(module: &PawnIoModule, reg: u8, val: u8) -> Option<()> {
            module
                .execute("ioctl_superio_outb", &[u64::from(reg), u64::from(val)], 0)
                .map(|_| ())
        }

        fn enter_nuvoton(module: &PawnIoModule, index_port: u64) -> Option<()> {
            Self::pio_outb(module, index_port, 0x87)?;
            Self::pio_outb(module, index_port, 0x87)
        }

        fn exit_nuvoton(module: &PawnIoModule, index_port: u64) {
            let _ = Self::pio_outb(module, index_port, 0xAA);
        }

        fn probe_nuvoton(module: &PawnIoModule, index_port: u64) -> Option<u16> {
            Self::enter_nuvoton(module, index_port)?;
            let res = (|| {
                let chip_id = Self::sio_inw(module, 0x20)?;
                if !is_supported_nuvoton_id(chip_id) {
                    return None;
                }
                module.execute("ioctl_find_bars", &[], 0)?;
                let saved_ldn = Self::sio_inb(module, 0x07)?;
                Self::sio_outb(module, 0x07, 0x0B)?;
                let bar1 = Self::sio_inw(module, 0x60);
                let bar2 = Self::sio_inw(module, 0x60);
                let _ = Self::sio_outb(module, 0x07, saved_ldn);
                let bar = bar1?;
                if bar2 == Some(bar) && valid_hwm_bar(bar) {
                    Some(bar)
                } else {
                    None
                }
            })();
            Self::exit_nuvoton(module, index_port);
            res
        }

        fn probe_ite(module: &PawnIoModule, slot: u64, index_port: u64) -> Option<u16> {
            let seq: [u8; 4] = if slot == 0 {
                [0x87, 0x01, 0x55, 0x55]
            } else {
                [0x87, 0x01, 0x55, 0xAA]
            };
            for byte in seq {
                Self::pio_outb(module, index_port, byte)?;
            }
            let res = (|| {
                let chip_id = Self::sio_inw(module, 0x20)?;
                if !is_supported_ite_id(chip_id) {
                    return None;
                }
                module.execute("ioctl_find_bars", &[], 0)?;
                let saved_ldn = Self::sio_inb(module, 0x07)?;
                Self::sio_outb(module, 0x07, 0x04)?;
                let active = Self::sio_inb(module, 0x30).is_some_and(|v| (v & 1) != 0);
                let bar1 = Self::sio_inw(module, 0x60);
                let bar2 = Self::sio_inw(module, 0x60);
                let _ = Self::sio_outb(module, 0x07, saved_ldn);
                let bar = bar1?;
                if active && bar2 == Some(bar) && valid_hwm_bar(bar) {
                    Some(bar)
                } else {
                    None
                }
            })();
            let _ = Self::sio_outb(module, 0x02, 0x02);
            res
        }

        fn nuvoton_read_banked(&self, reg16: u16) -> Option<u8> {
            let idx = u64::from(self.base_port + 5);
            let dat = u64::from(self.base_port + 6);
            Self::pio_outb(&self.module, idx, 0x4E)?;
            Self::pio_outb(&self.module, dat, (reg16 >> 8) as u8)?;
            Self::pio_outb(&self.module, idx, (reg16 & 0xFF) as u8)?;
            Self::pio_inb(&self.module, dat)
        }

        fn read_nuvoton_temp(&self) -> Option<f64> {
            let index_port: u64 = if self.slot == 0 { 0x2E } else { 0x4E };
            Self::enter_nuvoton(&self.module, index_port)?;
            let saved_ldn = Self::sio_inb(&self.module, 0x07);
            let mut saved_opt28: Option<u8> = None;
            if let Some(ldn) = saved_ldn {
                let _ = Self::sio_outb(&self.module, 0x07, 0x0B);
                if let Some(opt) = Self::sio_inb(&self.module, 0x28) {
                    saved_opt28 = Some(opt);
                    if (opt & 0x10) != 0 {
                        let _ = Self::sio_outb(&self.module, 0x28, opt & !0x10);
                    }
                }
                let _ = Self::sio_outb(&self.module, 0x07, ldn);
            }
            Self::exit_nuvoton(&self.module, index_port);

            let idx = u64::from(self.base_port + 5);
            let dat = u64::from(self.base_port + 6);
            let saved_bank = Self::pio_outb(&self.module, idx, 0x4E)
                .and_then(|_| Self::pio_inb(&self.module, dat));

            let reading = (|| {
                let v_hi = self.nuvoton_read_banked(0x804F)?;
                let v_lo = self.nuvoton_read_banked(0x004F)?;
                if ((u16::from(v_hi) << 8) | u16::from(v_lo)) != 0x5CA3 {
                    return None;
                }
                // Look for SYSTIN (source == 1) in standard NCT679x half-degree mux slots.
                for &(int_reg, half_reg, half_bit, sel_reg) in &NUVOTON_TEMP_SLOTS {
                    if let Some(src) = self.nuvoton_read_banked(sel_reg)
                        && (src & 0x1F) == 1
                        && let (Some(i_b), Some(h_b)) = (
                            self.nuvoton_read_banked(int_reg),
                            self.nuvoton_read_banked(half_reg),
                        )
                        && let Some(t) = decode_nuvoton_half_deg(i_b, h_b, half_bit)
                    {
                        return Some(t);
                    }
                }
                // Fallback to Bank 4 integer SYSTIN register (0x490), then legacy Bank 0 (0x27).
                self.nuvoton_read_banked(0x0490)
                    .and_then(decode_board_temp_i8)
                    .or_else(|| {
                        self.nuvoton_read_banked(0x0027)
                            .and_then(decode_board_temp_i8)
                    })
            })();

            if let Some(bank) = saved_bank {
                let _ = Self::pio_outb(&self.module, idx, 0x4E);
                let _ = Self::pio_outb(&self.module, dat, bank);
            }
            if let Some(opt) = saved_opt28
                && (opt & 0x10) != 0
                && Self::enter_nuvoton(&self.module, index_port).is_some()
            {
                let _ = Self::sio_outb(&self.module, 0x07, 0x0B);
                let _ = Self::sio_outb(&self.module, 0x28, opt);
                if let Some(ldn) = saved_ldn {
                    let _ = Self::sio_outb(&self.module, 0x07, ldn);
                }
                Self::exit_nuvoton(&self.module, index_port);
            }
            reading
        }

        fn read_ite_temp(&self) -> Option<f64> {
            let idx = u64::from(self.base_port + 5);
            let dat = u64::from(self.base_port + 6);
            Self::pio_outb(&self.module, idx, 0x58)?;
            if Self::pio_inb(&self.module, dat)? != 0x90 {
                return None;
            }
            // TMPIN1 (Motherboard/System thermistor) at EC offset 0x29.
            Self::pio_outb(&self.module, idx, 0x29)?;
            Self::pio_inb(&self.module, dat).and_then(decode_board_temp_i8)
        }

        fn collect(&mut self, snap: &mut PrivilegedSensorSnapshot) {
            let now = Instant::now();
            if let Some(_isa_lock) = GlobalBusLock::acquire(MUTEX_ISA, BUS_LOCK_TIMEOUT_MS) {
                let reading = match self.kind {
                    SuperIoKind::Nuvoton => self.read_nuvoton_temp(),
                    SuperIoKind::Ite => self.read_ite_temp(),
                };
                if let Some(temp) = reading {
                    self.last_temp = Some((temp, now));
                }
            }
            if let Some((t, at)) = self.last_temp
                && now.duration_since(at) <= STALE_READING_MAX_AGE
            {
                snap.board_temp_c = Some(t);
            }
        }
    }

    /// Unified in-process PawnIO sensor collector (CPU + Motherboard).
    pub struct PawnIoSensorCollector {
        amd: Option<AmdZenReader>,
        intel: Option<IntelCoreReader>,
        board: Option<BoardSuperIoReader>,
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
            let board = BoardSuperIoReader::open();
            if amd.is_none() && intel.is_none() && board.is_none() {
                return None;
            }
            Some(Self { amd, intel, board })
        }

        pub fn collect_snapshot(&mut self) -> Option<PrivilegedSensorSnapshot> {
            let mut snap = PrivilegedSensorSnapshot {
                source: Some(PAWNIO_SOURCE),
                ..Default::default()
            };
            if let Some(ref mut board) = self.board {
                board.collect(&mut snap);
            }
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
    fn decodes_intel_dts_rapl_pch_and_superio_registers() {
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

        // Intel PCH route 1 (0.5 C steps - 50 C): 190 * 0.5 - 50 = 45 C
        assert!((decode_intel_pch_temp(190, 1).unwrap() - 45.0).abs() < 1e-6);
        // Intel PCH route 2 (bit 9 valid, 9-bit signed): 52 C
        assert!((decode_intel_pch_temp((1 << 9) | 52, 2).unwrap() - 52.0).abs() < 1e-6);

        // Nuvoton half-degree & ITE i8 motherboard temp
        assert!((decode_nuvoton_half_deg(38, 0x80, 7).unwrap() - 38.5).abs() < 1e-6);
        assert_eq!(decode_nuvoton_half_deg(127, 0, 7), None); // open-circuit reject
        assert!((decode_board_temp_i8(36).unwrap() - 36.0).abs() < 1e-6);
        assert_eq!(decode_board_temp_i8(0), None);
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
    fn pawnio_status_probe_never_panics() {
        let _status = probe_pawnio_status();
    }
}
