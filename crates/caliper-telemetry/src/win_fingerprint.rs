//! Pure in-process native Windows hardware fingerprint collection.
//!
//! Zero external shell/script child processes, zero COM WMI,
//! zero kernel drivers, and zero administrator privileges required.
//!
//! Binary SMBIOS parsing, Windows OS version normalization, and list filtering/dedup
//! are implemented as pure cross-platform Rust functions for deterministic unit testing.

use crate::gpu_dxgi_adl::DxgiAdapterInfo;
use caliper_core::HardwareFingerprint;

/// Parsed subset of SMBIOS firmware tables (Type 0 BIOS, Type 2 Baseboard, Type 17 Memory Device).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct SmbiosSummary {
    pub bios_version: Option<String>,
    pub motherboard_vendor: Option<String>,
    pub motherboard_product: Option<String>,
    pub memory_total_bytes: u64,
    pub memory_dimm_count: Option<u32>,
    pub memory_configured_mt_s: Option<u32>,
}

/// Parses a Windows `RawSMBIOSData` buffer returned by `GetSystemFirmwareTable(RSMB, 0, ...)`.
///
/// Strictly bounds-checked against truncated headers, out-of-range string indices,
/// and malformed structure lengths — guaranteed never to panic on arbitrary bytes.
pub(crate) fn parse_raw_smbios_data(raw: &[u8]) -> SmbiosSummary {
    // RawSMBIOSData header:
    //   [0] Used20CallingMethod
    //   [1] SMBIOSMajorVersion
    //   [2] SMBIOSMinorVersion
    //   [3] DmiRevision
    //   [4..8] Length (u32 LE)
    //   [8..] SMBIOSTableData
    if raw.len() < 8 {
        return SmbiosSummary::default();
    }
    let declared_len = u32::from_le_bytes([raw[4], raw[5], raw[6], raw[7]]) as usize;
    let available = raw.len().saturating_sub(8);
    let table_len = declared_len.min(available);
    parse_smbios_table(&raw[8..8 + table_len])
}

/// Parses the packed SMBIOS structure stream (`SMBIOSTableData`) directly.
pub(crate) fn parse_smbios_table(table: &[u8]) -> SmbiosSummary {
    let mut out = SmbiosSummary::default();
    let mut dimm_count: u32 = 0;
    let mut configured_mt_s: Option<u32> = None;
    let mut nominal_mt_s: Option<u32> = None;

    let mut pos = 0usize;
    while pos + 4 <= table.len() {
        let struct_type = table[pos];
        let formatted_len = usize::from(table[pos + 1]);
        if formatted_len < 4 || pos + formatted_len > table.len() {
            break;
        }
        let formatted = &table[pos..pos + formatted_len];
        let str_start = pos + formatted_len;

        // Locate the double-NUL terminator closing the unformatted string-set area.
        let (strings_slice, next_pos) = locate_smbios_strings(table, str_start);

        match struct_type {
            // Type 0: BIOS Information
            0 => {
                if out.bios_version.is_none()
                    && let Some(&ver_idx) = formatted.get(0x05)
                {
                    out.bios_version = read_smbios_string(strings_slice, ver_idx);
                }
            }
            // Type 2: Baseboard (or Module) Information
            2 => {
                if out.motherboard_vendor.is_none()
                    && let Some(&vendor_idx) = formatted.get(0x04)
                {
                    out.motherboard_vendor = read_smbios_string(strings_slice, vendor_idx);
                }
                if out.motherboard_product.is_none()
                    && let Some(&product_idx) = formatted.get(0x05)
                {
                    out.motherboard_product = read_smbios_string(strings_slice, product_idx);
                }
            }
            // Type 17: Memory Device
            17 => {
                if let Some(dimm_bytes) = parse_type17_size_bytes(formatted) {
                    dimm_count = dimm_count.saturating_add(1);
                    out.memory_total_bytes = out.memory_total_bytes.saturating_add(dimm_bytes);

                    if configured_mt_s.is_none() {
                        configured_mt_s = parse_type17_configured_speed_mt_s(formatted);
                    }
                    if nominal_mt_s.is_none() {
                        nominal_mt_s = parse_type17_nominal_speed_mt_s(formatted);
                    }
                }
            }
            // Type 127: End-of-Table marker
            127 => break,
            _ => {}
        }

        if next_pos <= pos {
            break;
        }
        pos = next_pos;
    }

    if dimm_count > 0 {
        out.memory_dimm_count = Some(dimm_count);
    }
    out.memory_configured_mt_s = configured_mt_s.or(nominal_mt_s);
    out
}

fn locate_smbios_strings(table: &[u8], str_start: usize) -> (&[u8], usize) {
    if str_start >= table.len() {
        return (&[], table.len());
    }
    // Empty string set is encoded as two immediate NUL bytes right after the formatted section.
    if str_start + 1 < table.len() && table[str_start] == 0 && table[str_start + 1] == 0 {
        return (&[], str_start + 2);
    }
    let mut i = str_start;
    while i + 1 < table.len() {
        if table[i] == 0 && table[i + 1] == 0 {
            return (&table[str_start..i], i + 2);
        }
        i += 1;
    }
    // Truncated stream without double-NUL terminator: parse whatever remains and stop after.
    (&table[str_start..], table.len())
}

fn read_smbios_string(strings_slice: &[u8], index: u8) -> Option<String> {
    if index == 0 || strings_slice.is_empty() {
        return None;
    }
    let raw = strings_slice
        .split(|&b| b == 0)
        .nth(usize::from(index - 1))?;
    let cleaned = String::from_utf8_lossy(raw).trim().to_string();
    (!cleaned.is_empty()).then_some(cleaned)
}

fn read_u16_le(buf: &[u8], offset: usize) -> Option<u16> {
    let bytes = buf.get(offset..offset + 2)?;
    Some(u16::from_le_bytes([bytes[0], bytes[1]]))
}

fn read_u32_le(buf: &[u8], offset: usize) -> Option<u32> {
    let bytes = buf.get(offset..offset + 4)?;
    Some(u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
}

/// Parses SMBIOS Type 17 `Size` (offset 0x0C) and `Extended Size` (offset 0x1C) into bytes.
/// Returns `None` for empty (`0x0000`) or unknown (`0xFFFF`) slots.
fn parse_type17_size_bytes(formatted: &[u8]) -> Option<u64> {
    let raw_size = read_u16_le(formatted, 0x0C)?;
    if raw_size == 0 || raw_size == 0xFFFF {
        return None;
    }
    if raw_size == 0x7FFF {
        // SMBIOS 2.7+: 32 GiB - 1 MiB or larger is encoded in Extended Size (offset 0x1C, MiB).
        let ext_mib = read_u32_le(formatted, 0x1C)? & 0x7FFF_FFFF;
        if ext_mib == 0 {
            return None;
        }
        return u64::from(ext_mib).checked_mul(1024 * 1024);
    }
    let magnitude = u64::from(raw_size & 0x7FFF);
    if magnitude == 0 {
        return None;
    }
    if (raw_size & 0x8000) != 0 {
        // Bit 15 = 1: granularity is KiB.
        magnitude.checked_mul(1024)
    } else {
        // Bit 15 = 0: granularity is MiB.
        magnitude.checked_mul(1024 * 1024)
    }
}

/// Parses SMBIOS Type 17 `Configured Memory Speed` (offset 0x20, SMBIOS 2.7+)
/// and `Extended Configured Memory Speed` (offset 0x58, SMBIOS 3.3+).
fn parse_type17_configured_speed_mt_s(formatted: &[u8]) -> Option<u32> {
    let raw = read_u16_le(formatted, 0x20)?;
    match raw {
        0 => None,
        0xFFFF => {
            let ext = read_u32_le(formatted, 0x58)? & 0x7FFF_FFFF;
            (ext > 0).then_some(ext)
        }
        v => Some(u32::from(v)),
    }
}

/// Parses SMBIOS Type 17 nominal `Speed` (offset 0x15) and `Extended Speed` (offset 0x54, SMBIOS 3.3+).
fn parse_type17_nominal_speed_mt_s(formatted: &[u8]) -> Option<u32> {
    let raw = read_u16_le(formatted, 0x15)?;
    match raw {
        0 => None,
        0xFFFF => {
            let ext = read_u32_le(formatted, 0x54)? & 0x7FFF_FFFF;
            (ext > 0).then_some(ext)
        }
        v => Some(u32::from(v)),
    }
}

/// Normalizes Windows OS product name, display version, and build/UBR into a clean version string.
///
/// Automatically corrects Microsoft's historical registry quirk where Windows 11 builds (`>= 22000`)
/// still report `"Windows 10 ..."` in `HKLM\...\CurrentVersion\ProductName`.
pub(crate) fn normalize_windows_os_version(
    product_name: Option<&str>,
    display_version: Option<&str>,
    reg_build: Option<u32>,
    ubr: Option<u32>,
    rtl_version: Option<(u32, u32, u32)>,
) -> String {
    let (major, minor, build) = match rtl_version {
        Some((maj, min, bld)) if bld > 0 => (maj, min, bld),
        _ => (10, 0, reg_build.unwrap_or(0)),
    };

    let mut name = product_name
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("Windows")
        .to_string();

    if build >= 22_000 && name.contains("Windows 10") {
        name = name.replacen("Windows 10", "Windows 11", 1);
    }

    let display = display_version.map(str::trim).filter(|s| !s.is_empty());
    let title = match display {
        Some(ver) if !name.contains(ver) => format!("{name} {ver}"),
        _ => name,
    };

    if build > 0 {
        match ubr {
            Some(rev) => format!("{title} ({major}.{minor}.{build}.{rev})"),
            None => format!("{title} ({major}.{minor}.{build})"),
        }
    } else {
        title
    }
}

/// Filters out software renderers (e.g., `Microsoft Basic Render Driver`) and deduplicates GPU names
/// while preserving enumeration order.
pub(crate) fn filter_hardware_gpu_names(adapters: &[DxgiAdapterInfo]) -> Vec<String> {
    let filtered = adapters.iter().filter_map(|adapter| {
        let trimmed = adapter.name.trim();
        if trimmed.is_empty()
            || adapter.is_software
            || trimmed.to_ascii_lowercase().contains("microsoft basic")
        {
            return None;
        }
        Some(trimmed.to_string())
    });
    dedup_preserve_order(filtered)
}

/// Deduplicates non-empty trimmed strings while preserving their first-seen order.
pub(crate) fn dedup_preserve_order<I>(items: I) -> Vec<String>
where
    I: IntoIterator<Item = String>,
{
    let mut out = Vec::new();
    for raw in items {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            continue;
        }
        if !out.iter().any(|existing: &String| existing == trimmed) {
            out.push(trimmed.to_string());
        }
    }
    out
}

/// Rounds a GiB memory value to 2 decimal places.
pub(crate) fn round_gib_2(gib: f64) -> f64 {
    if !gib.is_finite() || gib <= 0.0 {
        return 0.0;
    }
    (gib * 100.0).round() / 100.0
}

/// Formats a Windows active power plan friendly name and GUID string cleanly.
pub(crate) fn format_power_plan(friendly_name: Option<&str>, guid: &str) -> String {
    let guid_trimmed = guid.trim();
    match friendly_name.map(str::trim).filter(|s| !s.is_empty()) {
        Some(name) if !guid_trimmed.is_empty() => format!("{name} ({guid_trimmed})"),
        Some(name) => name.to_string(),
        None => guid_trimmed.to_string(),
    }
}

/// Picks the first non-empty candidate string, treating common firmware placeholders as missing
/// when a real fallback value is available.
pub(crate) fn pick_firmware_string(primary: Option<String>, fallback: Option<String>) -> String {
    let primary_clean = primary
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let fallback_clean = fallback
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);

    match (primary_clean, fallback_clean) {
        (Some(p), Some(f)) if is_oem_placeholder(&p) && !is_oem_placeholder(&f) => f,
        (Some(p), _) => p,
        (None, Some(f)) => f,
        (None, None) => String::new(),
    }
}

fn is_oem_placeholder(value: &str) -> bool {
    let lower = value.trim().to_ascii_lowercase();
    matches!(
        lower.as_str(),
        "to be filled by o.e.m."
            | "default string"
            | "system manufacturer"
            | "system product name"
            | "not specified"
            | "none"
    )
}

#[cfg(target_os = "windows")]
mod imp {
    use super::{
        SmbiosSummary, dedup_preserve_order, filter_hardware_gpu_names, format_power_plan,
        normalize_windows_os_version, parse_raw_smbios_data, pick_firmware_string, round_gib_2,
    };
    use crate::gpu_dxgi_adl::enumerate_dxgi_adapters;
    use crate::gpu_nvml::{load_symbol, try_load_dll};
    use caliper_core::HardwareFingerprint;
    use std::ffi::c_void;
    use std::mem::{size_of, zeroed};
    use std::ptr;
    use windows_sys::Win32::Devices::DeviceAndDriverInstallation::{
        DIGCF_DEVICEINTERFACE, DIGCF_PRESENT, HDEVINFO, SP_DEVINFO_DATA, SPDRP_DEVICEDESC,
        SPDRP_FRIENDLYNAME, SetupDiDestroyDeviceInfoList, SetupDiEnumDeviceInfo,
        SetupDiGetClassDevsW, SetupDiGetDeviceRegistryPropertyW,
    };
    use windows_sys::Win32::Foundation::{
        ERROR_INSUFFICIENT_BUFFER, ERROR_MORE_DATA, ERROR_SUCCESS, FreeLibrary, GetLastError,
        INVALID_HANDLE_VALUE, LocalFree,
    };
    use windows_sys::Win32::System::Ioctl::GUID_DEVINTERFACE_DISK;
    use windows_sys::Win32::System::Power::{PowerGetActiveScheme, PowerReadFriendlyName};
    use windows_sys::Win32::System::Registry::{
        HKEY_LOCAL_MACHINE, RRF_RT_REG_DWORD, RRF_RT_REG_SZ, RegGetValueW,
    };
    use windows_sys::Win32::System::SystemInformation::{
        GROUP_AFFINITY, GetLogicalProcessorInformationEx, GetPhysicallyInstalledSystemMemory,
        GetSystemFirmwareTable, GlobalMemoryStatusEx, MEMORYSTATUSEX, PROCESSOR_RELATIONSHIP,
        RelationProcessorCore, SYSTEM_LOGICAL_PROCESSOR_INFORMATION_EX,
    };
    use windows_sys::core::GUID;

    const RSMB_SIGNATURE: u32 = u32::from_be_bytes(*b"RSMB");

    fn to_wide_nul(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    fn utf16_nul_to_string(buf: &[u16]) -> String {
        let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
        String::from_utf16_lossy(&buf[..end]).trim().to_string()
    }

    fn read_hklm_string(subkey: &str, value_name: &str) -> Option<String> {
        let subkey_w = to_wide_nul(subkey);
        let value_w = to_wide_nul(value_name);
        let mut byte_len: u32 = 0;

        let rc = unsafe {
            RegGetValueW(
                HKEY_LOCAL_MACHINE,
                subkey_w.as_ptr(),
                value_w.as_ptr(),
                RRF_RT_REG_SZ,
                ptr::null_mut(),
                ptr::null_mut(),
                &mut byte_len,
            )
        };
        if rc != ERROR_SUCCESS || byte_len < 2 {
            return None;
        }

        let mut buf = vec![0u16; (byte_len as usize).div_ceil(2)];
        let rc2 = unsafe {
            RegGetValueW(
                HKEY_LOCAL_MACHINE,
                subkey_w.as_ptr(),
                value_w.as_ptr(),
                RRF_RT_REG_SZ,
                ptr::null_mut(),
                buf.as_mut_ptr().cast::<c_void>(),
                &mut byte_len,
            )
        };
        if rc2 != ERROR_SUCCESS {
            return None;
        }
        let s = utf16_nul_to_string(&buf);
        (!s.is_empty()).then_some(s)
    }

    fn read_hklm_u32(subkey: &str, value_name: &str) -> Option<u32> {
        let subkey_w = to_wide_nul(subkey);
        let value_w = to_wide_nul(value_name);
        let mut val: u32 = 0;
        let mut byte_len: u32 = size_of::<u32>() as u32;

        let rc = unsafe {
            RegGetValueW(
                HKEY_LOCAL_MACHINE,
                subkey_w.as_ptr(),
                value_w.as_ptr(),
                RRF_RT_REG_DWORD,
                ptr::null_mut(),
                (&mut val as *mut u32).cast::<c_void>(),
                &mut byte_len,
            )
        };
        (rc == ERROR_SUCCESS).then_some(val)
    }

    #[cfg(target_arch = "x86_64")]
    fn cpuid_brand_string() -> Option<String> {
        use core::arch::x86_64::__cpuid;
        let max_ext = __cpuid(0x8000_0000).eax;
        if max_ext < 0x8000_0004 {
            return None;
        }
        let mut bytes = [0u8; 48];
        for (i, leaf) in [0x8000_0002u32, 0x8000_0003, 0x8000_0004]
            .into_iter()
            .enumerate()
        {
            let res = __cpuid(leaf);
            let offset = i * 16;
            bytes[offset..offset + 4].copy_from_slice(&res.eax.to_le_bytes());
            bytes[offset + 4..offset + 8].copy_from_slice(&res.ebx.to_le_bytes());
            bytes[offset + 8..offset + 12].copy_from_slice(&res.ecx.to_le_bytes());
            bytes[offset + 12..offset + 16].copy_from_slice(&res.edx.to_le_bytes());
        }
        let end = bytes.iter().position(|&b| b == 0).unwrap_or(bytes.len());
        let s = String::from_utf8_lossy(&bytes[..end]).trim().to_string();
        (!s.is_empty()).then_some(s)
    }

    #[cfg(not(target_arch = "x86_64"))]
    fn cpuid_brand_string() -> Option<String> {
        None
    }

    fn collect_cpu_model() -> String {
        read_hklm_string(
            r"HARDWARE\DESCRIPTION\System\CentralProcessor\0",
            "ProcessorNameString",
        )
        .or_else(cpuid_brand_string)
        .or_else(|| {
            std::env::var("PROCESSOR_IDENTIFIER")
                .ok()
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
        })
        .unwrap_or_else(|| "Unknown CPU".to_string())
    }

    fn collect_cpu_topology(fallback_logical: u32) -> (u32, u32) {
        let mut byte_len: u32 = 0;
        let ok = unsafe {
            GetLogicalProcessorInformationEx(RelationProcessorCore, ptr::null_mut(), &mut byte_len)
        };
        if ok != 0 || unsafe { GetLastError() } != ERROR_INSUFFICIENT_BUFFER || byte_len == 0 {
            let logical = fallback_logical.max(1);
            return ((logical / 2).max(1), logical);
        }

        // Allocate 8-byte aligned storage for SYSTEM_LOGICAL_PROCESSOR_INFORMATION_EX entries.
        let mut storage = vec![0u64; (byte_len as usize).div_ceil(size_of::<u64>())];
        let ok2 = unsafe {
            GetLogicalProcessorInformationEx(
                RelationProcessorCore,
                storage
                    .as_mut_ptr()
                    .cast::<SYSTEM_LOGICAL_PROCESSOR_INFORMATION_EX>(),
                &mut byte_len,
            )
        };
        if ok2 == 0 {
            let logical = fallback_logical.max(1);
            return ((logical / 2).max(1), logical);
        }

        let total_bytes = (byte_len as usize).min(storage.len() * size_of::<u64>());
        let base_ptr = storage.as_ptr().cast::<u8>();
        let mut offset = 0usize;
        let mut physical_cores = 0u32;
        let mut logical_processors = 0u32;
        const HEADER_BYTES: usize = 8; // Relationship (i32) + Size (u32)

        // Note: each variable-length entry may be smaller than `size_of::<SYSTEM_LOGICAL_PROCESSOR_INFORMATION_EX>()`
        // because the Rust union reflects the largest relationship variant (e.g., GroupRelationship).
        // Always bound-check against the 8-byte header and the entry's own `Size` field.
        while offset + HEADER_BYTES <= total_bytes {
            let entry_ptr = unsafe { base_ptr.add(offset) };
            let relationship = unsafe { entry_ptr.cast::<i32>().read_unaligned() };
            let entry_size = unsafe { entry_ptr.add(4).cast::<u32>().read_unaligned() } as usize;
            if entry_size < HEADER_BYTES || offset.saturating_add(entry_size) > total_bytes {
                break;
            }
            if relationship == RelationProcessorCore
                && HEADER_BYTES + size_of::<PROCESSOR_RELATIONSHIP>() <= entry_size
            {
                physical_cores = physical_cores.saturating_add(1);
                let proc_ptr =
                    unsafe { entry_ptr.add(HEADER_BYTES).cast::<PROCESSOR_RELATIONSHIP>() };
                let group_count = usize::from(unsafe { (*proc_ptr).GroupCount });
                let first_mask_ptr =
                    unsafe { ptr::addr_of!((*proc_ptr).GroupMask).cast::<GROUP_AFFINITY>() };
                let mask_offset = first_mask_ptr as usize - entry_ptr as usize;
                let required_mask_bytes = group_count.saturating_mul(size_of::<GROUP_AFFINITY>());
                if mask_offset.saturating_add(required_mask_bytes) <= entry_size {
                    for g in 0..group_count {
                        let affinity = unsafe { &*first_mask_ptr.add(g) };
                        logical_processors =
                            logical_processors.saturating_add(affinity.Mask.count_ones());
                    }
                }
            }
            offset += entry_size;
        }

        if physical_cores == 0 || logical_processors == 0 {
            let logical = fallback_logical.max(1);
            let physical = if physical_cores > 0 {
                physical_cores
            } else {
                (logical / 2).max(1)
            };
            (physical, logical)
        } else {
            (physical_cores, logical_processors)
        }
    }

    fn collect_smbios() -> SmbiosSummary {
        let size = unsafe { GetSystemFirmwareTable(RSMB_SIGNATURE, 0, ptr::null_mut(), 0) };
        if size < 8 {
            return SmbiosSummary::default();
        }
        let mut buf = vec![0u8; size as usize];
        let written = unsafe { GetSystemFirmwareTable(RSMB_SIGNATURE, 0, buf.as_mut_ptr(), size) };
        if written < 8 {
            return SmbiosSummary::default();
        }
        buf.truncate(written as usize);
        parse_raw_smbios_data(&buf)
    }

    fn collect_memory_total_gib(smbios_total_bytes: u64) -> f64 {
        let mut total_kib: u64 = 0;
        if unsafe { GetPhysicallyInstalledSystemMemory(&mut total_kib) } != 0 && total_kib > 0 {
            return round_gib_2(total_kib as f64 / (1024.0 * 1024.0));
        }

        if smbios_total_bytes > 0 {
            return round_gib_2(smbios_total_bytes as f64 / (1024.0 * 1024.0 * 1024.0));
        }

        let mut mem_status: MEMORYSTATUSEX = unsafe { zeroed() };
        mem_status.dwLength = size_of::<MEMORYSTATUSEX>() as u32;
        if unsafe { GlobalMemoryStatusEx(&mut mem_status) } != 0 && mem_status.ullTotalPhys > 0 {
            return round_gib_2(mem_status.ullTotalPhys as f64 / (1024.0 * 1024.0 * 1024.0));
        }

        0.0
    }

    struct DevInfoSetGuard(HDEVINFO);

    impl Drop for DevInfoSetGuard {
        fn drop(&mut self) {
            if self.0 != 0 && self.0 != INVALID_HANDLE_VALUE as isize {
                unsafe {
                    let _ = SetupDiDestroyDeviceInfoList(self.0);
                }
                self.0 = 0;
            }
        }
    }

    fn read_dev_registry_property(
        dev_info_set: HDEVINFO,
        dev_info: &SP_DEVINFO_DATA,
        property: u32,
    ) -> Option<String> {
        let mut required_bytes: u32 = 0;
        let _ = unsafe {
            SetupDiGetDeviceRegistryPropertyW(
                dev_info_set,
                dev_info,
                property,
                ptr::null_mut(),
                ptr::null_mut(),
                0,
                &mut required_bytes,
            )
        };
        if required_bytes < 2 {
            return None;
        }
        let mut buf = vec![0u16; (required_bytes as usize).div_ceil(2)];
        let ok = unsafe {
            SetupDiGetDeviceRegistryPropertyW(
                dev_info_set,
                dev_info,
                property,
                ptr::null_mut(),
                buf.as_mut_ptr().cast::<u8>(),
                (buf.len() * size_of::<u16>()) as u32,
                &mut required_bytes,
            )
        };
        if ok == 0 {
            return None;
        }
        let s = utf16_nul_to_string(&buf);
        (!s.is_empty()).then_some(s)
    }

    fn collect_storage_devices() -> Vec<String> {
        let handle = unsafe {
            SetupDiGetClassDevsW(
                &GUID_DEVINTERFACE_DISK,
                ptr::null(),
                ptr::null_mut(),
                DIGCF_PRESENT | DIGCF_DEVICEINTERFACE,
            )
        };
        if handle == 0 || handle == INVALID_HANDLE_VALUE as isize {
            return Vec::new();
        }
        let set = DevInfoSetGuard(handle);

        let mut names = Vec::new();
        for idx in 0u32..256 {
            let mut dev_info: SP_DEVINFO_DATA = unsafe { zeroed() };
            dev_info.cbSize = size_of::<SP_DEVINFO_DATA>() as u32;
            if unsafe { SetupDiEnumDeviceInfo(set.0, idx, &mut dev_info) } == 0 {
                break;
            }
            if let Some(name) = read_dev_registry_property(set.0, &dev_info, SPDRP_FRIENDLYNAME)
                .or_else(|| read_dev_registry_property(set.0, &dev_info, SPDRP_DEVICEDESC))
            {
                names.push(name);
            }
        }
        dedup_preserve_order(names)
    }

    #[repr(C)]
    struct RtlOsVersionInfoW {
        dw_os_version_info_size: u32,
        dw_major_version: u32,
        dw_minor_version: u32,
        dw_build_number: u32,
        dw_platform_id: u32,
        sz_csd_version: [u16; 128],
    }

    type FnRtlGetVersion = unsafe extern "system" fn(*mut RtlOsVersionInfoW) -> i32;

    fn query_rtl_version() -> Option<(u32, u32, u32)> {
        let module = try_load_dll("ntdll.dll")?;
        let func: Option<FnRtlGetVersion> = unsafe { load_symbol(module, b"RtlGetVersion\0") };
        let result = func.and_then(|rtl_get_version| {
            let mut info: RtlOsVersionInfoW = unsafe { zeroed() };
            info.dw_os_version_info_size = size_of::<RtlOsVersionInfoW>() as u32;
            let status = unsafe { rtl_get_version(&mut info) };
            (status == 0).then_some((
                info.dw_major_version,
                info.dw_minor_version,
                info.dw_build_number,
            ))
        });
        unsafe {
            let _ = FreeLibrary(module);
        }
        result
    }

    fn collect_os_version() -> String {
        const KEY: &str = r"SOFTWARE\Microsoft\Windows NT\CurrentVersion";
        let product_name = read_hklm_string(KEY, "ProductName");
        let display_version =
            read_hklm_string(KEY, "DisplayVersion").or_else(|| read_hklm_string(KEY, "ReleaseId"));
        let reg_build = read_hklm_string(KEY, "CurrentBuild")
            .or_else(|| read_hklm_string(KEY, "CurrentBuildNumber"))
            .and_then(|s| s.parse::<u32>().ok());
        let ubr = read_hklm_u32(KEY, "UBR");
        let rtl_version = query_rtl_version();

        normalize_windows_os_version(
            product_name.as_deref(),
            display_version.as_deref(),
            reg_build,
            ubr,
            rtl_version,
        )
    }

    struct LocalAllocGuard(*mut c_void);

    impl Drop for LocalAllocGuard {
        fn drop(&mut self) {
            if !self.0.is_null() {
                unsafe {
                    let _ = LocalFree(self.0);
                }
                self.0 = ptr::null_mut();
            }
        }
    }

    fn format_guid(g: &GUID) -> String {
        format!(
            "{:08x}-{:04x}-{:04x}-{:02x}{:02x}-{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}",
            g.data1,
            g.data2,
            g.data3,
            g.data4[0],
            g.data4[1],
            g.data4[2],
            g.data4[3],
            g.data4[4],
            g.data4[5],
            g.data4[6],
            g.data4[7],
        )
    }

    fn collect_power_plan() -> String {
        let mut scheme_ptr: *mut GUID = ptr::null_mut();
        let rc = unsafe { PowerGetActiveScheme(ptr::null_mut(), &mut scheme_ptr) };
        if rc != ERROR_SUCCESS || scheme_ptr.is_null() {
            return String::new();
        }
        let _guard = LocalAllocGuard(scheme_ptr.cast::<c_void>());
        let guid = unsafe { *scheme_ptr };
        let guid_str = format_guid(&guid);

        let mut buf_bytes: u32 = 0;
        let query_rc = unsafe {
            PowerReadFriendlyName(
                ptr::null_mut(),
                scheme_ptr,
                ptr::null(),
                ptr::null(),
                ptr::null_mut(),
                &mut buf_bytes,
            )
        };
        let friendly_name =
            if (query_rc == ERROR_SUCCESS || query_rc == ERROR_MORE_DATA) && buf_bytes >= 2 {
                let mut buf = vec![0u16; (buf_bytes as usize).div_ceil(2)];
                let read_rc = unsafe {
                    PowerReadFriendlyName(
                        ptr::null_mut(),
                        scheme_ptr,
                        ptr::null(),
                        ptr::null(),
                        buf.as_mut_ptr().cast::<u8>(),
                        &mut buf_bytes,
                    )
                };
                if read_rc == ERROR_SUCCESS {
                    let name = utf16_nul_to_string(&buf);
                    (!name.is_empty()).then_some(name)
                } else {
                    None
                }
            } else {
                None
            };

        format_power_plan(friendly_name.as_deref(), &guid_str)
    }

    /// Collects all 13 `HardwareFingerprint` fields purely in-process using Win32 APIs.
    pub(crate) fn collect_windows_hardware_fingerprint(
        fallback_logical: u32,
    ) -> HardwareFingerprint {
        let cpu_model = collect_cpu_model();
        let (physical_cores, logical_processors) = collect_cpu_topology(fallback_logical);

        let smbios = collect_smbios();
        const BIOS_KEY: &str = r"HARDWARE\DESCRIPTION\System\BIOS";
        let reg_vendor = read_hklm_string(BIOS_KEY, "BaseBoardManufacturer");
        let reg_product = read_hklm_string(BIOS_KEY, "BaseBoardProduct");
        let reg_bios = read_hklm_string(BIOS_KEY, "BIOSVersion");

        let motherboard_vendor = pick_firmware_string(smbios.motherboard_vendor, reg_vendor);
        let motherboard_product = pick_firmware_string(smbios.motherboard_product, reg_product);
        let bios_version = pick_firmware_string(smbios.bios_version, reg_bios);

        let memory_total_gib = collect_memory_total_gib(smbios.memory_total_bytes);
        let gpu_adapters = filter_hardware_gpu_names(&enumerate_dxgi_adapters());
        let storage_devices = collect_storage_devices();
        let os_version = collect_os_version();
        let power_plan = collect_power_plan();

        HardwareFingerprint {
            cpu_model,
            physical_cores,
            logical_processors,
            motherboard_vendor,
            motherboard_product,
            bios_version,
            memory_total_gib,
            memory_configured_mt_s: smbios.memory_configured_mt_s,
            memory_dimm_count: smbios.memory_dimm_count,
            gpu_adapters,
            storage_devices,
            os_version,
            power_plan,
        }
    }
}

#[cfg(not(target_os = "windows"))]
mod imp {
    use caliper_core::HardwareFingerprint;

    pub(crate) fn collect_windows_hardware_fingerprint(
        fallback_logical: u32,
    ) -> HardwareFingerprint {
        let logical = fallback_logical.max(1);
        HardwareFingerprint {
            cpu_model: std::env::var("PROCESSOR_IDENTIFIER")
                .unwrap_or_else(|_| "Unknown CPU".into()),
            physical_cores: (logical / 2).max(1),
            logical_processors: logical,
            os_version: std::env::consts::OS.to_string(),
            ..Default::default()
        }
    }
}

pub(crate) fn collect_native_hardware_fingerprint(fallback_logical: u32) -> HardwareFingerprint {
    imp::collect_windows_hardware_fingerprint(fallback_logical)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Helper to assemble a single SMBIOS structure (formatted area + string set + double NUL).
    fn build_smbios_struct(struct_type: u8, formatted_body: &[u8], strings: &[&str]) -> Vec<u8> {
        let formatted_len = 4 + formatted_body.len();
        assert!(formatted_len <= u8::MAX as usize);
        let mut out = Vec::new();
        out.push(struct_type);
        out.push(formatted_len as u8);
        out.extend_from_slice(&0u16.to_le_bytes()); // handle
        out.extend_from_slice(formatted_body);
        if strings.is_empty() {
            out.extend_from_slice(&[0, 0]);
        } else {
            for s in strings {
                out.extend_from_slice(s.as_bytes());
                out.push(0);
            }
            out.push(0);
        }
        out
    }

    /// Wraps a packed SMBIOS table stream with the 8-byte Windows `RawSMBIOSData` header.
    fn wrap_raw_smbios(table: &[u8]) -> Vec<u8> {
        let mut raw = Vec::with_capacity(8 + table.len());
        raw.extend_from_slice(&[0u8, 3, 5, 0]); // calling method, SMBIOS 3.5, DMI rev
        raw.extend_from_slice(&(table.len() as u32).to_le_bytes());
        raw.extend_from_slice(table);
        raw
    }

    fn build_type17_ddr(
        size_u16: u16,
        ext_size_mib: u32,
        nominal_speed: u16,
        configured_speed: u16,
        ext_speed: Option<u32>,
        ext_configured_speed: Option<u32>,
    ) -> Vec<u8> {
        let total_len = if ext_speed.is_some() || ext_configured_speed.is_some() {
            0x5C
        } else {
            0x28
        };
        let mut formatted = vec![0u8; total_len];
        formatted[0] = 17;
        formatted[1] = total_len as u8;
        formatted[0x0C..0x0E].copy_from_slice(&size_u16.to_le_bytes());
        formatted[0x15..0x17].copy_from_slice(&nominal_speed.to_le_bytes());
        formatted[0x1C..0x20].copy_from_slice(&ext_size_mib.to_le_bytes());
        formatted[0x20..0x22].copy_from_slice(&configured_speed.to_le_bytes());
        if let Some(es) = ext_speed {
            formatted[0x54..0x58].copy_from_slice(&es.to_le_bytes());
        }
        if let Some(ecs) = ext_configured_speed {
            formatted[0x58..0x5C].copy_from_slice(&ecs.to_le_bytes());
        }
        formatted.extend_from_slice(&[0, 0]); // empty string table
        formatted
    }

    #[test]
    fn parses_synthetic_smbios_type0_type2_and_ddr5_type17_with_empty_slots() {
        let mut table = Vec::new();

        // Type 0: BIOS Information (offset 0x04 = vendor str #1, offset 0x05 = version str #2)
        table.extend(build_smbios_struct(
            0,
            &[1, 2, 0, 0],
            &["American Megatrends Inc.", "3204"],
        ));
        // Type 2: Baseboard Information (offset 0x04 = manufacturer str #1, 0x05 = product str #2)
        table.extend(build_smbios_struct(
            2,
            &[1, 2, 0, 0],
            &["ASUSTeK COMPUTER INC.", "ROG STRIX X870E-E GAMING WIFI"],
        ));
        // Slot A1: Empty (Size = 0)
        table.extend(build_type17_ddr(0, 0, 0, 0, None, None));
        // Slot A2: 16 GiB DDR5-6000 EXPO (16384 MiB, nominal 4800, configured 6000)
        table.extend(build_type17_ddr(16_384, 0, 4800, 6000, None, None));
        // Slot B1: Unknown size (0xFFFF) -> skipped
        table.extend(build_type17_ddr(0xFFFF, 0, 4800, 6000, None, None));
        // Slot B2: 16 GiB DDR5-6000 EXPO
        table.extend(build_type17_ddr(16_384, 0, 4800, 6000, None, None));
        // End-of-table Type 127
        table.extend(build_smbios_struct(127, &[], &[]));

        let summary = parse_raw_smbios_data(&wrap_raw_smbios(&table));
        assert_eq!(summary.bios_version.as_deref(), Some("3204"));
        assert_eq!(
            summary.motherboard_vendor.as_deref(),
            Some("ASUSTeK COMPUTER INC.")
        );
        assert_eq!(
            summary.motherboard_product.as_deref(),
            Some("ROG STRIX X870E-E GAMING WIFI")
        );
        assert_eq!(summary.memory_dimm_count, Some(2));
        assert_eq!(summary.memory_total_bytes, 32 * 1024 * 1024 * 1024);
        assert_eq!(summary.memory_configured_mt_s, Some(6000));
    }

    #[test]
    fn parses_smbios_extended_size_and_extended_configured_speed_and_nominal_fallback() {
        // Case 1: SMBIOS 3.3+ 64 GiB DIMM (Size = 0x7FFF, Extended Size = 65536 MiB)
        // with Extended Configured Memory Speed (Configured = 0xFFFF -> 72000 MT/s test value)
        let mut table_ext = Vec::new();
        table_ext.extend(build_type17_ddr(
            0x7FFF,
            65_536,
            0xFFFF,
            0xFFFF,
            Some(64_000),
            Some(72_000),
        ));
        table_ext.extend(build_smbios_struct(127, &[], &[]));

        let ext = parse_raw_smbios_data(&wrap_raw_smbios(&table_ext));
        assert_eq!(ext.memory_dimm_count, Some(1));
        assert_eq!(ext.memory_total_bytes, 64 * 1024 * 1024 * 1024);
        assert_eq!(ext.memory_configured_mt_s, Some(72_000));

        // Case 2: Configured Memory Speed == 0 falls back to nominal Speed (e.g., DDR4-3200)
        // Also tests KiB granularity bit (0x8000 | 512 -> 512 KiB).
        let mut table_fallback = Vec::new();
        table_fallback.extend(build_type17_ddr(8_192, 0, 3200, 0, None, None));
        table_fallback.extend(build_type17_ddr(0x8000 | 512, 0, 3200, 0, None, None));
        let fb = parse_raw_smbios_data(&wrap_raw_smbios(&table_fallback));
        assert_eq!(fb.memory_dimm_count, Some(2));
        assert_eq!(fb.memory_total_bytes, 8_192 * 1024 * 1024 + 512 * 1024);
        assert_eq!(fb.memory_configured_mt_s, Some(3200));
    }

    #[test]
    fn handles_malformed_truncated_and_oob_smbios_inputs_without_panicking() {
        // Empty / short headers
        assert_eq!(parse_raw_smbios_data(&[]), SmbiosSummary::default());
        assert_eq!(parse_raw_smbios_data(&[1, 2, 3]), SmbiosSummary::default());

        // Declared length exceeds buffer
        let mut oversized = vec![0, 3, 0, 0, 0xFF, 0xFF, 0xFF, 0x7F, 0, 6, 0, 0, 99, 100];
        oversized.extend_from_slice(b"OnlyOneString\0\0");
        let parsed = parse_raw_smbios_data(&oversized);
        assert_eq!(parsed.bios_version, None); // out-of-bounds string index 100 -> None

        // Formatted length < 4 (would infinite-loop if unguarded)
        let bad_len = wrap_raw_smbios(&[2, 2, 0, 0, 1, 2, 0, 0]);
        assert_eq!(parse_raw_smbios_data(&bad_len), SmbiosSummary::default());

        // Truncated Type 17 without Extended Size or Configured Speed fields or double-NUL
        let truncated_t17 = wrap_raw_smbios(&[17, 14, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0xFF, 0x7F]);
        let parsed_t17 = parse_raw_smbios_data(&truncated_t17);
        assert_eq!(parsed_t17.memory_dimm_count, None);
        assert_eq!(parsed_t17.memory_configured_mt_s, None);
    }

    #[test]
    fn normalizes_windows_10_and_windows_11_os_versions_accurately() {
        // Classic Microsoft registry quirk: Windows 11 reports "Windows 10 Pro" in ProductName
        assert_eq!(
            normalize_windows_os_version(
                Some("Windows 10 Pro"),
                Some("24H2"),
                Some(26_100),
                Some(2894),
                Some((10, 0, 26_100)),
            ),
            "Windows 11 Pro 24H2 (10.0.26100.2894)"
        );

        // Actual Windows 10 (build < 22000) stays Windows 10
        assert_eq!(
            normalize_windows_os_version(
                Some("Windows 10 Enterprise"),
                Some("22H2"),
                Some(19_045),
                Some(5131),
                Some((10, 0, 19_045)),
            ),
            "Windows 10 Enterprise 22H2 (10.0.19045.5131)"
        );

        // RtlGetVersion overrides stale registry build when present
        assert_eq!(
            normalize_windows_os_version(
                Some("Windows 10 Home"),
                None,
                Some(19_041),
                None,
                Some((10, 0, 22_631)),
            ),
            "Windows 11 Home (10.0.22631)"
        );

        // Fallback when RtlGetVersion is unavailable
        assert_eq!(
            normalize_windows_os_version(
                Some("Windows 11 Pro 23H2"),
                Some("23H2"),
                Some(22_631),
                Some(4037),
                None,
            ),
            "Windows 11 Pro 23H2 (10.0.22631.4037)"
        );
    }

    #[test]
    fn filters_software_gpus_dedups_lists_and_prefers_non_placeholder_firmware() {
        let adapters = vec![
            DxgiAdapterInfo {
                name: "NVIDIA GeForce RTX 5070".into(),
                vendor_id: 0x10DE,
                dedicated_video_memory: 12 * 1024 * 1024 * 1024,
                luid_high: 0,
                luid_low: 1,
                is_software: false,
            },
            DxgiAdapterInfo {
                name: "NVIDIA GeForce RTX 5070 ".into(),
                vendor_id: 0x10DE,
                dedicated_video_memory: 12 * 1024 * 1024 * 1024,
                luid_high: 0,
                luid_low: 2,
                is_software: false,
            },
            DxgiAdapterInfo {
                name: "AMD Radeon(TM) Graphics".into(),
                vendor_id: 0x1002,
                dedicated_video_memory: 512 * 1024 * 1024,
                luid_high: 0,
                luid_low: 3,
                is_software: false,
            },
            DxgiAdapterInfo {
                name: "Microsoft Basic Render Driver".into(),
                vendor_id: 0x1414,
                dedicated_video_memory: 0,
                luid_high: 0,
                luid_low: 4,
                is_software: true,
            },
        ];
        assert_eq!(
            filter_hardware_gpu_names(&adapters),
            vec!["NVIDIA GeForce RTX 5070", "AMD Radeon(TM) Graphics"]
        );

        assert_eq!(
            pick_firmware_string(
                Some("To be filled by O.E.M.".into()),
                Some("ASUSTeK COMPUTER INC.".into())
            ),
            "ASUSTeK COMPUTER INC."
        );
        assert_eq!(
            format_power_plan(Some("Balanced"), "381b4222-f694-41f0-9685-ff5bb260df2e"),
            "Balanced (381b4222-f694-41f0-9685-ff5bb260df2e)"
        );
        assert!((round_gib_2(31.999) - 32.0).abs() < 1e-9);
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn native_windows_fingerprint_collects_all_13_fields_cleanly() {
        let fallback = std::thread::available_parallelism()
            .map(|n| n.get() as u32)
            .unwrap_or(1);
        let t0 = std::time::Instant::now();
        let fp = collect_native_hardware_fingerprint(fallback);
        let elapsed = t0.elapsed();
        println!(
            "[native-fingerprint] elapsed={:.2}ms cores={}/{} mem={:.2}GiB ({:?} DIMMs @ {:?} MT/s)",
            elapsed.as_secs_f64() * 1000.0,
            fp.physical_cores,
            fp.logical_processors,
            fp.memory_total_gib,
            fp.memory_dimm_count,
            fp.memory_configured_mt_s
        );

        assert!(!fp.cpu_model.is_empty(), "cpu_model should be populated");
        assert!(fp.physical_cores >= 1, "physical_cores >= 1");
        assert!(
            fp.logical_processors >= fp.physical_cores,
            "logical_processors ({}) >= physical_cores ({})",
            fp.logical_processors,
            fp.physical_cores
        );
        assert!(
            fp.logical_processors >= fallback,
            "logical_processors ({}) must include all processor groups (available_parallelism = {fallback})",
            fp.logical_processors
        );
        assert!(
            !fp.motherboard_vendor.is_empty() || !fp.motherboard_product.is_empty(),
            "motherboard metadata should be populated"
        );
        assert!(
            !fp.bios_version.is_empty(),
            "bios_version should be populated"
        );
        assert!(fp.memory_total_gib > 0.0, "memory_total_gib > 0");
        // Virtualized CI runners (e.g. GitHub Actions Azure Hyper-V VMs) often expose SMBIOS
        // memory entries with unknown/zero MT/s and have no hardware GPU (only Microsoft Basic
        // Render Driver, which we intentionally filter out). Keep strict presence checks on
        // physical hosts while still validating every reported value on CI VMs.
        let is_ci_vm =
            std::env::var_os("CI").is_some() || std::env::var_os("GITHUB_ACTIONS").is_some();
        if let Some(dimms) = fp.memory_dimm_count {
            assert!(dimms >= 1, "memory_dimm_count ({dimms}) >= 1");
        } else {
            assert!(
                is_ci_vm,
                "memory_dimm_count should be detected on physical Windows host"
            );
        }
        if let Some(mt_s) = fp.memory_configured_mt_s {
            assert!(
                mt_s >= 400,
                "memory_configured_mt_s ({mt_s}) should be reasonable"
            );
        } else {
            assert!(
                is_ci_vm,
                "memory_configured_mt_s should be detected on physical Windows host"
            );
        }
        if !is_ci_vm {
            assert!(
                !fp.gpu_adapters.is_empty(),
                "gpu_adapters should be non-empty on physical Windows host"
            );
        }
        assert!(
            !fp.gpu_adapters
                .iter()
                .any(|g| g.to_ascii_lowercase().contains("microsoft basic")),
            "software renderer must be filtered out"
        );
        assert!(
            !fp.storage_devices.is_empty(),
            "storage_devices should be non-empty"
        );
        assert!(!fp.os_version.is_empty(), "os_version should be populated");
        assert!(!fp.power_plan.is_empty(), "power_plan should be populated");

        // Ensure zero UTF-8 replacement characters (garbled output) in any string field.
        for text in [
            fp.cpu_model.as_str(),
            fp.motherboard_vendor.as_str(),
            fp.motherboard_product.as_str(),
            fp.bios_version.as_str(),
            fp.os_version.as_str(),
            fp.power_plan.as_str(),
        ]
        .into_iter()
        .chain(fp.gpu_adapters.iter().map(String::as_str))
        .chain(fp.storage_devices.iter().map(String::as_str))
        {
            assert!(
                !text.contains('\u{FFFD}'),
                "garbled replacement char in '{text}'"
            );
        }
    }
}
