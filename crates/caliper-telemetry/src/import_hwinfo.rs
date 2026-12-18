//! HWiNFO64 `.CSV` sensor log parser with CP1252/Latin-1 decoding and fuzzy column mapping.
//!
//! Handles real-world HWiNFO export quirks safely without panicking:
//! - CP1252 / Latin-1 single-byte `0xB0` (`°C` / `°F`) and UTF-8 BOM (`0xEF 0xBB 0xBF`).
//! - Repeated header rows appended at EOF or mid-file on sensor resets.
//! - Local timestamps (`DD.MM.YYYY`, `YYYY-MM-DD`, `MM/DD/YYYY` + `HH:MM:SS.mmm`) converted to UTC.
//! - Truncated or malformed trailing rows skipped cleanly.

use crate::TelemetryImportError;
use caliper_core::TelemetrySample;
use std::fs;
use std::path::Path;
use time::format_description::well_known::Rfc3339;
use time::{Date, Month, PrimitiveDateTime, Time, UtcOffset};

/// Canonical telemetry source label for imported HWiNFO `.CSV` sensor logs.
pub const HWINFO_CSV_SOURCE: &str = "hwinfo_csv";

/// Standard Windows-1252 mapping for bytes `0x80..=0x9F`.
const CP1252_80_9F: [char; 32] = [
    '\u{20AC}', '\u{0081}', '\u{201A}', '\u{0192}', '\u{201E}', '\u{2026}', '\u{2020}', '\u{2021}',
    '\u{02C6}', '\u{2030}', '\u{0160}', '\u{2039}', '\u{0152}', '\u{008D}', '\u{017D}', '\u{008F}',
    '\u{0090}', '\u{2018}', '\u{2019}', '\u{201C}', '\u{201D}', '\u{2022}', '\u{2013}', '\u{2014}',
    '\u{02DC}', '\u{2122}', '\u{0161}', '\u{203A}', '\u{0153}', '\u{009D}', '\u{017E}', '\u{0178}',
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TempUnit {
    Celsius,
    Fahrenheit,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum MemScale {
    GiB,
    MiB,
    KiB,
}

#[derive(Debug, Default)]
struct HwInfoColumnMap {
    date_col: Option<usize>,
    time_col: Option<usize>,
    cpu_temp: Option<(usize, TempUnit, u8)>,
    ccd1_temp: Option<(usize, TempUnit)>,
    ccd2_temp: Option<(usize, TempUnit)>,
    cpu_power: Option<(usize, u8)>,
    cpu_eff_clocks: Vec<usize>,
    cpu_rep_clocks: Vec<usize>,
    cpu_util: Option<usize>,
    mem_used: Option<(usize, MemScale)>,
    gpu_temp: Option<(usize, TempUnit)>,
    gpu_power: Option<usize>,
    gpu_clock: Option<usize>,
    gpu_vram: Option<(usize, MemScale)>,
    gpu_fan_pct: Option<usize>,
    board_temp: Option<(usize, TempUnit, u8)>,
    gpu_util: Option<(usize, u8)>,
}

/// Returns the host's current local timezone offset from UTC in minutes (e.g. `+480` for UTC+8).
pub fn local_tz_offset_minutes() -> i32 {
    #[cfg(target_os = "windows")]
    {
        use std::mem::zeroed;
        use windows_sys::Win32::System::Time::{GetTimeZoneInformation, TIME_ZONE_INFORMATION};
        const TIME_ZONE_ID_STANDARD: u32 = 1;
        const TIME_ZONE_ID_DAYLIGHT: u32 = 2;

        let mut info: TIME_ZONE_INFORMATION = unsafe { zeroed() };
        let state = unsafe { GetTimeZoneInformation(&mut info) };
        let total_bias = match state {
            TIME_ZONE_ID_DAYLIGHT => info.Bias.saturating_add(info.DaylightBias),
            TIME_ZONE_ID_STANDARD => info.Bias.saturating_add(info.StandardBias),
            _ => info.Bias,
        };
        // Windows defines: UTC = local_time + Bias, so (local - UTC) = -Bias.
        (-total_bias).clamp(-840, 840)
    }
    #[cfg(not(target_os = "windows"))]
    {
        0
    }
}

/// Decodes raw bytes as UTF-8 (stripping UTF-8 BOM) or losslessly as Windows-1252 / Latin-1.
pub fn decode_cp1252_lossless(bytes: &[u8]) -> String {
    let stripped = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(bytes);
    if let Ok(utf8) = std::str::from_utf8(stripped) {
        return utf8.to_string();
    }
    let mut out = String::with_capacity(stripped.len());
    for &b in stripped {
        let ch = match b {
            0x80..=0x9F => CP1252_80_9F[(b - 0x80) as usize],
            _ => char::from(b),
        };
        out.push(ch);
    }
    out
}

/// Reads and parses an HWiNFO `.CSV` file into UTC `TelemetrySample` points.
pub fn parse_hwinfo_csv_file(
    path: &Path,
    tz_offset_mins: Option<i32>,
) -> Result<Vec<TelemetrySample>, TelemetryImportError> {
    let bytes = fs::read(path).map_err(|source| TelemetryImportError::Io {
        path: path.to_path_buf(),
        source,
    })?;
    let tz = tz_offset_mins.unwrap_or_else(local_tz_offset_minutes);
    parse_hwinfo_csv_bytes(&bytes, tz, path)
}

/// Parses raw HWiNFO `.CSV` bytes using `tz_offset_mins` (local minus UTC, e.g. `+480` for UTC+8).
pub fn parse_hwinfo_csv_bytes(
    bytes: &[u8],
    tz_offset_mins: i32,
    path_hint: &Path,
) -> Result<Vec<TelemetrySample>, TelemetryImportError> {
    let text = decode_cp1252_lossless(bytes);
    let offset =
        UtcOffset::from_whole_seconds(tz_offset_mins.clamp(-840, 840) * 60).map_err(|_| {
            TelemetryImportError::InvalidCsv {
                path: path_hint.to_path_buf(),
                message: format!("invalid timezone offset {tz_offset_mins} minutes"),
            }
        })?;

    let mut lines = text.lines();
    let header_fields = lines
        .find_map(|line| {
            let trimmed = line.trim();
            if trimmed.is_empty() {
                None
            } else {
                Some(split_csv_row(trimmed))
            }
        })
        .ok_or_else(|| TelemetryImportError::InvalidCsv {
            path: path_hint.to_path_buf(),
            message: "CSV file is empty".into(),
        })?;

    let cols = map_hwinfo_columns(&header_fields);
    let (Some(date_col), Some(time_col)) = (cols.date_col, cols.time_col) else {
        return Err(TelemetryImportError::InvalidCsv {
            path: path_hint.to_path_buf(),
            message: "CSV header is missing required 'Date' and 'Time' columns".into(),
        });
    };

    let mut samples = Vec::new();
    for line in lines {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let fields = split_csv_row(trimmed);
        let Some(date_raw) = fields.get(date_col).map(|s| s.trim()) else {
            continue;
        };
        let Some(time_raw) = fields.get(time_col).map(|s| s.trim()) else {
            continue;
        };
        // Skip repeated header rows that HWiNFO appends mid-file or at EOF.
        if date_raw.eq_ignore_ascii_case("date") && time_raw.eq_ignore_ascii_case("time") {
            continue;
        }
        let Some(timestamp_utc) = parse_hwinfo_timestamp_utc(date_raw, time_raw, offset) else {
            continue;
        };

        samples.push(extract_sample_from_row(&fields, &cols, timestamp_utc));
    }

    Ok(samples)
}

fn split_csv_row(line: &str) -> Vec<String> {
    let mut fields = Vec::new();
    let mut cur = String::new();
    let mut in_quotes = false;
    let mut chars = line.chars().peekable();

    while let Some(ch) = chars.next() {
        match ch {
            '"' if in_quotes => {
                if chars.peek() == Some(&'"') {
                    chars.next();
                    cur.push('"');
                } else {
                    in_quotes = false;
                }
            }
            '"' if cur.trim().is_empty() => {
                cur.clear();
                in_quotes = true;
            }
            ',' if !in_quotes => {
                fields.push(std::mem::take(&mut cur));
            }
            _ => cur.push(ch),
        }
    }
    fields.push(cur);
    fields
}

fn map_hwinfo_columns(headers: &[String]) -> HwInfoColumnMap {
    let mut map = HwInfoColumnMap::default();
    for (idx, raw) in headers.iter().enumerate() {
        let name = raw.trim().to_ascii_lowercase();
        if name == "date" && map.date_col.is_none() {
            map.date_col = Some(idx);
            continue;
        }
        if name == "time" && map.time_col.is_none() {
            map.time_col = Some(idx);
            continue;
        }
        classify_cpu_column(idx, &name, &mut map);
        classify_gpu_and_mem_column(idx, &name, &mut map);
        classify_board_and_gpu_util_column(idx, &name, &mut map);
    }
    map
}

/// Motherboard / system temperature (`Motherboard`, `System`, `Chipset` / `PCH`) and GPU engine
/// utilization (`GPU Core Load`, `GPU Utilization`, `GPU D3D Usage`) columns.
fn classify_board_and_gpu_util_column(idx: usize, name: &str, map: &mut HwInfoColumnMap) {
    if let Some(unit) = detect_temp_unit(name) {
        let excluded = [
            "cpu", "gpu", "core", "drive", "ssd", "nvme", "dimm", "memory", "limit", "distance",
        ]
        .iter()
        .any(|n| name.contains(n));
        if !excluded {
            let prio = if name.contains("motherboard") || name.contains("mainboard") {
                Some(3)
            } else if name.starts_with("system") || name.contains(" system") {
                Some(2)
            } else if name.contains("chipset") || name.contains("pch") {
                Some(1)
            } else {
                None
            };
            if let Some(prio) = prio
                && map.board_temp.is_none_or(|(_, _, cur)| prio > cur)
            {
                map.board_temp = Some((idx, unit, prio));
            }
        }
        return;
    }

    if name.contains("gpu")
        && name.contains('%')
        && !name.contains("memory")
        && !name.contains("video")
        && !name.contains("bus")
        && !name.contains("fan")
        && !name.contains("limit")
    {
        let prio = if name.contains("core load") {
            Some(3)
        } else if name.contains("utilization") {
            Some(2)
        } else if name.contains("d3d usage") || name.contains("gpu load") {
            Some(1)
        } else {
            None
        };
        if let Some(prio) = prio
            && map.gpu_util.is_none_or(|(_, cur)| prio > cur)
        {
            map.gpu_util = Some((idx, prio));
        }
    }
}

fn classify_cpu_column(idx: usize, name: &str, map: &mut HwInfoColumnMap) {
    if let Some(unit) = detect_temp_unit(name) {
        if name.contains("ccd1") && map.ccd1_temp.is_none() {
            map.ccd1_temp = Some((idx, unit));
            return;
        }
        if name.contains("ccd2") && map.ccd2_temp.is_none() {
            map.ccd2_temp = Some((idx, unit));
            return;
        }
        let temp_priority = if name.contains("tctl/tdie") || name.contains("tctl") {
            Some(3)
        } else if name.contains("cpu die (average)") {
            Some(2)
        } else if (name.contains("cpu package") || name.contains("core max"))
            && !name.contains("distance")
            && !name.contains("limit")
        {
            Some(1)
        } else {
            None
        };
        if let Some(prio) = temp_priority
            && map.cpu_temp.is_none_or(|(_, _, cur_prio)| prio > cur_prio)
        {
            map.cpu_temp = Some((idx, unit, prio));
            return;
        }
    }

    if is_watt_unit(name) && !name.contains("limit") && !name.contains('%') {
        let pwr_prio = if name.contains("cpu package power") {
            Some(3)
        } else if name.contains("cpu ppt") {
            Some(2)
        } else if name.contains("total cpu power") {
            Some(1)
        } else {
            None
        };
        if let Some(prio) = pwr_prio
            && map.cpu_power.is_none_or(|(_, cur_prio)| prio > cur_prio)
        {
            map.cpu_power = Some((idx, prio));
            return;
        }
    }

    if is_mhz_unit(name)
        && !name.contains("gpu")
        && !name.contains("memory")
        && !name.contains("ring")
        && !name.contains("bus")
        && !name.contains("uncore")
        && !name.contains("fclk")
        && !name.contains("uclk")
    {
        if name.contains("effective clock") {
            map.cpu_eff_clocks.push(idx);
            return;
        }
        if name.contains("core")
            && name.contains("clock")
            && !name.contains("effective")
            && !name.contains("ratio")
            && !name.contains("perf")
        {
            map.cpu_rep_clocks.push(idx);
            return;
        }
    }

    if name.contains("total cpu usage") && name.contains('%') && map.cpu_util.is_none() {
        map.cpu_util = Some(idx);
    }
}

fn classify_gpu_and_mem_column(idx: usize, name: &str, map: &mut HwInfoColumnMap) {
    if name.contains("physical memory used")
        && !name.contains('%')
        && let Some(scale) = detect_mem_scale(name)
        && map.mem_used.is_none()
    {
        map.mem_used = Some((idx, scale));
        return;
    }

    if !name.contains("gpu") {
        return;
    }

    if let Some(unit) = detect_temp_unit(name)
        && name.contains("temperature")
        && !name.contains("hot spot")
        && !name.contains("hotspot")
        && !name.contains("memory")
        && !name.contains("junction")
        && !name.contains("limit")
        && map.gpu_temp.is_none()
    {
        map.gpu_temp = Some((idx, unit));
        return;
    }

    if is_watt_unit(name)
        && name.contains("power")
        && !name.contains("limit")
        && !name.contains("normalized")
        && !name.contains('%')
        && !name.contains("pcie")
        && !name.contains("8-pin")
        && !name.contains("16-pin")
        && !name.contains("12v")
        && !name.contains("input")
        && !name.contains("rail")
        && !name.contains("core power")
        && map.gpu_power.is_none()
    {
        map.gpu_power = Some(idx);
        return;
    }

    if is_mhz_unit(name)
        && name.contains("clock")
        && !name.contains("memory")
        && !name.contains("video")
        && !name.contains("effective")
        && !name.contains("limit")
        && map.gpu_clock.is_none()
    {
        map.gpu_clock = Some(idx);
        return;
    }

    if (name.contains("memory allocated")
        || name.contains("d3d memory dedicated")
        || name.contains("memory usage"))
        && !name.contains('%')
        && !name.contains("dynamic")
        && let Some(scale) = detect_mem_scale(name)
        && map.gpu_vram.is_none()
    {
        map.gpu_vram = Some((idx, scale));
        return;
    }

    if name.contains("fan")
        && name.contains('%')
        && !name.contains("rpm")
        && map.gpu_fan_pct.is_none()
    {
        map.gpu_fan_pct = Some(idx);
    }
}

fn detect_temp_unit(name: &str) -> Option<TempUnit> {
    if name.contains("[°c]") || name.contains("[c]") || name.contains("°c") {
        Some(TempUnit::Celsius)
    } else if name.contains("[°f]") || name.contains("[f]") || name.contains("°f") {
        Some(TempUnit::Fahrenheit)
    } else {
        None
    }
}

fn is_watt_unit(name: &str) -> bool {
    name.contains("[w]") || name.contains("[watt]") || name.contains("[watts]")
}

fn is_mhz_unit(name: &str) -> bool {
    name.contains("[mhz]")
}

fn detect_mem_scale(name: &str) -> Option<MemScale> {
    if name.contains("[gb]") || name.contains("[gib]") {
        Some(MemScale::GiB)
    } else if name.contains("[mb]") || name.contains("[mib]") {
        Some(MemScale::MiB)
    } else if name.contains("[kb]") || name.contains("[kib]") {
        Some(MemScale::KiB)
    } else {
        None
    }
}

fn parse_cell_f64(fields: &[String], idx: usize) -> Option<f64> {
    let raw = fields.get(idx)?.trim().trim_matches('"');
    if raw.is_empty() {
        return None;
    }
    let val = raw.parse::<f64>().ok()?;
    val.is_finite().then_some(val)
}

fn to_celsius(val: f64, unit: TempUnit) -> f64 {
    match unit {
        TempUnit::Celsius => val,
        TempUnit::Fahrenheit => (val - 32.0) * (5.0 / 9.0),
    }
}

fn mean_columns(fields: &[String], indices: &[usize]) -> Option<f64> {
    let mut sum = 0.0_f64;
    let mut count = 0_usize;
    for &idx in indices {
        if let Some(v) = parse_cell_f64(fields, idx)
            && v > 0.0
        {
            sum += v;
            count += 1;
        }
    }
    (count > 0).then(|| sum / count as f64)
}

fn extract_sample_from_row(
    fields: &[String],
    cols: &HwInfoColumnMap,
    timestamp_utc: String,
) -> TelemetrySample {
    let ccd1 = cols
        .ccd1_temp
        .and_then(|(i, u)| parse_cell_f64(fields, i).map(|v| to_celsius(v, u)))
        .filter(|v| (5.0..=125.0).contains(v));
    let ccd2 = cols
        .ccd2_temp
        .and_then(|(i, u)| parse_cell_f64(fields, i).map(|v| to_celsius(v, u)))
        .filter(|v| (5.0..=125.0).contains(v));
    let ccd_temp_delta_c = match (ccd1, ccd2) {
        (Some(a), Some(b)) => Some((a - b).abs()),
        _ => None,
    };

    let cpu_temp_c = cols
        .cpu_temp
        .and_then(|(i, u, _)| parse_cell_f64(fields, i).map(|v| to_celsius(v, u)))
        .filter(|v| (5.0..=125.0).contains(v))
        .or_else(|| match (ccd1, ccd2) {
            (Some(a), Some(b)) => Some(a.max(b)),
            (Some(a), None) | (None, Some(a)) => Some(a),
            (None, None) => None,
        });

    let cpu_power_w = cols
        .cpu_power
        .and_then(|(i, _)| parse_cell_f64(fields, i))
        .filter(|&v| v > 0.0);
    let cpu_effective_clock_mhz = mean_columns(fields, &cols.cpu_eff_clocks);
    let cpu_clock_mhz = mean_columns(fields, &cols.cpu_rep_clocks);
    let cpu_util_pct = cols
        .cpu_util
        .and_then(|i| parse_cell_f64(fields, i))
        .map(|v| v.clamp(0.0, 100.0));

    let mem_used_gib = cols
        .mem_used
        .and_then(|(i, scale)| {
            parse_cell_f64(fields, i).map(|v| match scale {
                MemScale::GiB => v,
                MemScale::MiB => v / 1024.0,
                MemScale::KiB => v / (1024.0 * 1024.0),
            })
        })
        .filter(|&v| v >= 0.0);

    let gpu_temp_c = cols
        .gpu_temp
        .and_then(|(i, u)| parse_cell_f64(fields, i).map(|v| to_celsius(v, u)))
        .filter(|v| (5.0..=125.0).contains(v));
    let gpu_power_w = cols
        .gpu_power
        .and_then(|i| parse_cell_f64(fields, i))
        .filter(|&v| v > 0.0);
    let gpu_clock_mhz = cols
        .gpu_clock
        .and_then(|i| parse_cell_f64(fields, i))
        .filter(|&v| v > 0.0);
    let gpu_mem_used_mib = cols
        .gpu_vram
        .and_then(|(i, scale)| {
            parse_cell_f64(fields, i).map(|v| match scale {
                MemScale::GiB => v * 1024.0,
                MemScale::MiB => v,
                MemScale::KiB => v / 1024.0,
            })
        })
        .filter(|&v| v >= 0.0);
    let gpu_fan_pct = cols
        .gpu_fan_pct
        .and_then(|i| parse_cell_f64(fields, i))
        .filter(|v| (0.0..=100.0).contains(v));
    let board_temp_c = cols
        .board_temp
        .and_then(|(i, u, _)| parse_cell_f64(fields, i).map(|v| to_celsius(v, u)))
        .filter(|v| (5.0..=125.0).contains(v));
    let gpu_util_pct = cols
        .gpu_util
        .and_then(|(i, _)| parse_cell_f64(fields, i))
        .filter(|v| (0.0..=100.0).contains(v));

    TelemetrySample {
        timestamp_utc,
        cpu_util_pct,
        cpu_clock_mhz,
        cpu_effective_clock_mhz,
        cpu_temp_c,
        ccd_temp_delta_c,
        cpu_power_w,
        mem_used_gib,
        gpu_temp_c,
        gpu_power_w,
        gpu_clock_mhz,
        gpu_mem_used_mib,
        gpu_fan_pct,
        board_temp_c,
        gpu_util_pct,
        ..Default::default()
    }
}

fn parse_hwinfo_timestamp_utc(date_str: &str, time_str: &str, offset: UtcOffset) -> Option<String> {
    let date = parse_hwinfo_date(date_str)?;
    let time = parse_hwinfo_time(time_str)?;
    let utc = PrimitiveDateTime::new(date, time)
        .assume_offset(offset)
        .to_offset(UtcOffset::UTC);
    utc.format(&Rfc3339).ok()
}

fn parse_hwinfo_date(raw: &str) -> Option<Date> {
    let s = raw.trim().trim_matches('"');
    if let Some((a, rest)) = s.split_once('.') {
        // DD.MM.YYYY
        let (b, c) = rest.split_once('.')?;
        let day = a.trim().parse::<u8>().ok()?;
        let month = Month::try_from(b.trim().parse::<u8>().ok()?).ok()?;
        let year = c.trim().parse::<i32>().ok()?;
        return Date::from_calendar_date(year, month, day).ok();
    }
    if let Some((a, rest)) = s.split_once('-') {
        // YYYY-MM-DD
        let (b, c) = rest.split_once('-')?;
        let year = a.trim().parse::<i32>().ok()?;
        let month = Month::try_from(b.trim().parse::<u8>().ok()?).ok()?;
        let day = c.trim().parse::<u8>().ok()?;
        return Date::from_calendar_date(year, month, day).ok();
    }
    if let Some((a, rest)) = s.split_once('/') {
        let (b, c) = rest.split_once('/')?;
        let p1 = a.trim().parse::<i32>().ok()?;
        let p2 = b.trim().parse::<u8>().ok()?;
        let p3 = c.trim().parse::<i32>().ok()?;
        if p1 >= 1000 {
            // YYYY/MM/DD
            let month = Month::try_from(p2).ok()?;
            let day = u8::try_from(p3).ok()?;
            return Date::from_calendar_date(p1, month, day).ok();
        }
        // MM/DD/YYYY (fall back to DD/MM/YYYY if first component > 12)
        let (m, d) = if p1 > 12 {
            (p2, u8::try_from(p1).ok()?)
        } else {
            (u8::try_from(p1).ok()?, p2)
        };
        let month = Month::try_from(m).ok()?;
        return Date::from_calendar_date(p3, month, d).ok();
    }
    None
}

fn parse_hwinfo_time(raw: &str) -> Option<Time> {
    let s = raw.trim().trim_matches('"');
    let mut parts = s.split(':');
    let hour = parts.next()?.trim().parse::<u8>().ok()?;
    let minute = parts.next()?.trim().parse::<u8>().ok()?;
    let sec_part = parts.next()?.trim();
    if parts.next().is_some() {
        return None;
    }

    let (sec, millis) = if let Some((sec_s, frac_s)) = sec_part.split_once('.') {
        let sec = sec_s.parse::<u8>().ok()?;
        let digits: String = frac_s.chars().take(3).collect();
        let ms = match digits.len() {
            0 => 0,
            1 => digits.parse::<u16>().ok()? * 100,
            2 => digits.parse::<u16>().ok()? * 10,
            _ => digits.parse::<u16>().ok()?,
        };
        (sec, ms)
    } else {
        (sec_part.parse::<u8>().ok()?, 0)
    };
    Time::from_hms_milli(hour, minute, sec, millis).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_cp1252_degree_symbol_and_parses_hwinfo_with_trailing_header() {
        // Build raw CP1252 CSV containing 0xB0 degree bytes, UTF-8-invalid bytes,
        // repeated header at EOF, and a malformed trailing row.
        let mut raw = Vec::new();
        raw.extend_from_slice(b"Date,Time,Total CPU Usage [%],CPU (Tctl/Tdie) [");
        raw.push(0xB0);
        raw.extend_from_slice(b"C],CPU CCD1 (Tdie) [");
        raw.push(0xB0);
        raw.extend_from_slice(b"C],CPU CCD2 (Tdie) [");
        raw.push(0xB0);
        raw.extend_from_slice(
            b"C],CPU Package Power [W],Core 0 Clocks [MHz],Core 1 Clocks [MHz],Core 0 Effective Clocks [MHz],Core 1 Effective Clocks [MHz],Physical Memory Used [MB],GPU Temperature [",
        );
        raw.push(0xB0);
        raw.extend_from_slice(
            b"C],GPU Power [W],GPU Clock [MHz],GPU Memory Allocated [MB],GPU Fan [%]
14.12.2026,23:05:01.500,98.2,82.5,81.0,76.5,192.4,5300.0,5280.0,5180.0,5160.0,16384,65.0,210.5,2810.0,4096,52
2026-12-14,23:05:02.500,99.0,84.0,83.0,77.0,198.6,5310.0,5290.0,4800.0,4780.0,16896,67.0,220.0,2830.0,4200,55
12/14/2026,23:05:03,100.0,85.0,84.0,78.0,200.0,5320.0,5300.0,5220.0,5200.0,17408,68.0,225.0,2850.0,4300,58
Date,Time,Total CPU Usage [%],CPU (Tctl/Tdie) [",
        );
        raw.push(0xB0);
        raw.extend_from_slice(b"C],CPU CCD1 (Tdie) [");
        raw.push(0xB0);
        raw.extend_from_slice(b"C]\nbroken,row,without,valid,date\n");

        // UTC+8 (+480 mins): 23:05:01.500 local -> 15:05:01.5Z UTC
        let samples = parse_hwinfo_csv_bytes(&raw, 480, Path::new("hwinfo.csv"))
            .expect("parses CP1252 CSV cleanly");
        assert_eq!(samples.len(), 3);

        let s0 = &samples[0];
        assert_eq!(s0.timestamp_utc, "2026-12-14T15:05:01.5Z");
        assert!((s0.cpu_util_pct.unwrap() - 98.2).abs() < 1e-6);
        assert!((s0.cpu_temp_c.unwrap() - 82.5).abs() < 1e-6);
        assert!((s0.ccd_temp_delta_c.unwrap() - 4.5).abs() < 1e-6);
        assert!((s0.cpu_power_w.unwrap() - 192.4).abs() < 1e-6);
        assert!((s0.cpu_clock_mhz.unwrap() - 5290.0).abs() < 1e-6);
        assert!((s0.cpu_effective_clock_mhz.unwrap() - 5170.0).abs() < 1e-6);
        assert!((s0.mem_used_gib.unwrap() - 16.0).abs() < 1e-6);
        assert!((s0.gpu_temp_c.unwrap() - 65.0).abs() < 1e-6);
        assert!((s0.gpu_power_w.unwrap() - 210.5).abs() < 1e-6);
        assert!((s0.gpu_clock_mhz.unwrap() - 2810.0).abs() < 1e-6);
        assert!((s0.gpu_mem_used_mib.unwrap() - 4096.0).abs() < 1e-6);
        assert!((s0.gpu_fan_pct.unwrap() - 52.0).abs() < 1e-6);

        // Verify ISO and US dates parsed identically to UTC.
        assert_eq!(samples[1].timestamp_utc, "2026-12-14T15:05:02.5Z");
        assert!((samples[1].ccd_temp_delta_c.unwrap() - 6.0).abs() < 1e-6);
        assert_eq!(samples[2].timestamp_utc, "2026-12-14T15:05:03Z");
    }

    #[test]
    fn handles_utf8_bom_and_fahrenheit_conversion() {
        let mut bytes = vec![0xEF, 0xBB, 0xBF];
        bytes.extend_from_slice(
            "Date,Time,CPU Package [°F],CPU PPT [W]\n2026-12-14,12:00:00,176.0,145.5\n".as_bytes(),
        );
        let samples = parse_hwinfo_csv_bytes(&bytes, 0, Path::new("utf8.csv")).expect("valid");
        assert_eq!(samples.len(), 1);
        assert_eq!(samples[0].timestamp_utc, "2026-12-14T12:00:00Z");
        assert!((samples[0].cpu_temp_c.unwrap() - 80.0).abs() < 1e-6);
        assert!((samples[0].cpu_power_w.unwrap() - 145.5).abs() < 1e-6);
    }

    #[test]
    fn maps_motherboard_temperature_and_gpu_load_columns_by_priority() {
        let csv = "Date,Time,Chipset [°C],Motherboard [°C],CPU Package [°C],GPU Temperature [°C],GPU D3D Usage [%],GPU Core Load [%],GPU Memory Controller Load [%],Drive Temperature [°C]\n\
                   2026-12-14,12:00:00,52.0,41.5,80.0,66.0,88.0,97.5,40.0,45.0\n";
        let samples =
            parse_hwinfo_csv_bytes(csv.as_bytes(), 0, Path::new("board.csv")).expect("valid");
        assert_eq!(samples.len(), 1);
        let s = &samples[0];
        assert!((s.board_temp_c.unwrap() - 41.5).abs() < 1e-6);
        assert!((s.gpu_util_pct.unwrap() - 97.5).abs() < 1e-6);
        assert!((s.cpu_temp_c.unwrap() - 80.0).abs() < 1e-6);
        assert!((s.gpu_temp_c.unwrap() - 66.0).abs() < 1e-6);

        // No board sensor exposed -> None instead of a guess.
        let bare = "Date,Time,CPU Package [°C]\n2026-12-14,12:00:00,70.0\n";
        let samples = parse_hwinfo_csv_bytes(bare.as_bytes(), 0, Path::new("bare.csv")).unwrap();
        assert!(samples[0].board_temp_c.is_none());
        assert!(samples[0].gpu_util_pct.is_none());
    }

    #[test]
    fn rejects_csv_missing_date_or_time_columns() {
        let res = parse_hwinfo_csv_bytes(b"Sensor,Value\nCPU,80\n", 0, Path::new("bad.csv"));
        assert!(matches!(res, Err(TelemetryImportError::InvalidCsv { .. })));
    }
}
