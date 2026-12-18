//! Argus `.hist` (ARGH v3) binary telemetry log parser and auto-discovery.
//!
//! Real ARGH v3 file layout (verified against `%LOCALAPPDATA%\dev.argus.taskmanager\history\*.hist`):
//! - 5-byte header: magic `"ARGH"` (4 bytes) + version `0x03` (1 byte).
//! - Continuous stream of TLV records: `[tag: u8][payload_len: u32 LE][payload: payload_len bytes]`.
//!   - `tag = 3`: Channel definition JSON tuple `[channel_id, { key, unit, group, label, deviceId, ... }]`.
//!   - `tag = 8`: Active channel bitmask (little-endian bit array; bit `id` enables `channel_id`).
//!   - `tag = 6`: Telemetry sample frame:
//!     - `[0..8]`: `timestamp_ms: u64 LE` (Unix epoch milliseconds UTC)
//!     - `[8..32]`: uptime/interval/frame metadata (24 bytes)
//!     - `[32..]`: packed active channel values in ascending `channel_id` order
//!       (`f64 LE` for `unit == "bytes"`, `f32 LE` for all other units; `NaN` = unavailable).
//!   - Other tags (`4`, `5`, `7`, `14`, `15`, ...): process tables / rollups / session markers.

use crate::TelemetryImportError;
use caliper_core::TelemetrySample;
use serde::Deserialize;
use std::collections::{BTreeMap, HashMap};
use std::fs::{File, OpenOptions};
use std::io::Read;
use std::path::{Path, PathBuf};
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;

/// Canonical telemetry source label for imported Argus `.hist` logs.
pub const ARGUS_HIST_SOURCE: &str = "argus_hist";

const ARGH_MAGIC: &[u8; 4] = b"ARGH";
const ARGH_VERSION_V3: u8 = 3;
const HEADER_LEN: usize = 5;
const RECORD_HEADER_LEN: usize = 5;
const SAMPLE_HEADER_LEN: usize = 32;

const TAG_CHANNEL_DEF: u8 = 3;
const TAG_SAMPLE: u8 = 6;
const TAG_ACTIVE_MASK: u8 = 8;

const BYTES_PER_GIB: f64 = 1024.0 * 1024.0 * 1024.0;
const BYTES_PER_MIB: f64 = 1024.0 * 1024.0;

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ArgusChannelMeta {
    key: String,
    #[serde(default)]
    unit: String,
    #[serde(default)]
    group: String,
    #[serde(default)]
    label: String,
    #[serde(default)]
    device_id: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ChannelRole {
    CpuUtil,
    CpuClock,
    CpuEffectiveClock,
    CpuPower,
    CpuTemp,
    CpuCcd1Temp,
    CpuCcd2Temp,
    MemUsedBytes,
    GpuTemp,
    GpuPower,
    GpuClock,
    GpuMemDedicatedBytes,
    GpuFanPercent,
    GpuUtilPercent,
    BoardTemp,
}

#[derive(Debug, Clone)]
struct ChannelEntry {
    is_f64: bool,
    role: Option<ChannelRole>,
}

/// Returns the default Argus history directory (`%LOCALAPPDATA%\dev.argus.taskmanager\history`).
pub fn default_argus_history_dir() -> PathBuf {
    if let Ok(local_app_data) = std::env::var("LOCALAPPDATA") {
        return PathBuf::from(local_app_data)
            .join("dev.argus.taskmanager")
            .join("history");
    }
    std::env::temp_dir()
        .join("dev.argus.taskmanager")
        .join("history")
}

/// Opens a file with Windows shared-read flags (`FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE`)
/// so active Argus `.hist` files being written by the background service can be read without blocking.
pub fn open_shared_read(path: &Path) -> std::io::Result<File> {
    let mut opts = OpenOptions::new();
    opts.read(true);
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::fs::OpenOptionsExt;
        // FILE_SHARE_READ (0x1) | FILE_SHARE_WRITE (0x2) | FILE_SHARE_DELETE (0x4)
        opts.share_mode(0x7);
    }
    opts.open(path)
}

/// Discovers Argus `.hist` files covering `[start_utc.date() - 1 day ..= end_utc.date() + 1 day]`.
///
/// Scanning `±1 day` around the UTC batch window guarantees matching files named by local date
/// even across timezone offsets and midnight rollovers.
pub fn find_argus_hist_files_for_window(
    dir: &Path,
    start_utc: OffsetDateTime,
    end_utc: OffsetDateTime,
) -> Vec<PathBuf> {
    let (lo, hi) = if start_utc <= end_utc {
        (start_utc.date(), end_utc.date())
    } else {
        (end_utc.date(), start_utc.date())
    };
    let first_date = lo.previous_day().unwrap_or(lo);
    let last_date = hi.next_day().unwrap_or(hi);

    let mut found = Vec::new();
    let mut current = first_date;
    for _ in 0..32 {
        let name = format!(
            "{:04}-{:02}-{:02}.hist",
            current.year(),
            u8::from(current.month()),
            current.day()
        );
        let candidate = dir.join(name);
        if candidate.is_file() {
            found.push(candidate);
        }
        if current >= last_date {
            break;
        }
        match current.next_day() {
            Some(next) => current = next,
            None => break,
        }
    }
    found
}

/// Reads and parses an Argus `.hist` (ARGH v3) file using Windows shared-read semantics.
pub fn parse_argus_hist_file(path: &Path) -> Result<Vec<TelemetrySample>, TelemetryImportError> {
    let mut file = open_shared_read(path).map_err(|source| TelemetryImportError::Io {
        path: path.to_path_buf(),
        source,
    })?;
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes)
        .map_err(|source| TelemetryImportError::Io {
            path: path.to_path_buf(),
            source,
        })?;
    parse_argus_hist_bytes(&bytes, path)
}

/// Parses an in-memory ARGH v3 `.hist` byte slice into normalized `TelemetrySample` points.
///
/// Validates magic bytes, version v3, record boundaries, and sample payload sizes; never panics.
pub fn parse_argus_hist_bytes(
    bytes: &[u8],
    path_hint: &Path,
) -> Result<Vec<TelemetrySample>, TelemetryImportError> {
    if bytes.len() < HEADER_LEN {
        return Err(TelemetryImportError::Truncated {
            path: path_hint.to_path_buf(),
            offset: 0,
            message: format!(
                "file is too short for ARGH header ({} < {HEADER_LEN} bytes)",
                bytes.len()
            ),
        });
    }
    if &bytes[0..4] != ARGH_MAGIC {
        return Err(TelemetryImportError::InvalidMagic {
            path: path_hint.to_path_buf(),
        });
    }
    let version = bytes[4];
    if version != ARGH_VERSION_V3 {
        return Err(TelemetryImportError::UnsupportedVersion {
            path: path_hint.to_path_buf(),
            version,
        });
    }

    let mut raw_channels: BTreeMap<u32, ArgusChannelMeta> = BTreeMap::new();
    let mut resolved_channels: BTreeMap<u32, ChannelEntry> = BTreeMap::new();
    let mut roles_dirty = false;
    let mut active_mask: Vec<u8> = Vec::new();
    let mut samples: Vec<TelemetrySample> = Vec::new();

    let mut offset = HEADER_LEN;
    while offset < bytes.len() {
        if offset + RECORD_HEADER_LEN > bytes.len() {
            return Err(TelemetryImportError::Truncated {
                path: path_hint.to_path_buf(),
                offset,
                message: "incomplete TLV record header at end of file".into(),
            });
        }
        let tag = bytes[offset];
        let len = u32::from_le_bytes([
            bytes[offset + 1],
            bytes[offset + 2],
            bytes[offset + 3],
            bytes[offset + 4],
        ]) as usize;
        let payload_start = offset + RECORD_HEADER_LEN;
        let payload_end =
            payload_start
                .checked_add(len)
                .ok_or_else(|| TelemetryImportError::Corrupted {
                    path: path_hint.to_path_buf(),
                    message: format!("record length overflow at offset {offset}"),
                })?;
        if payload_end > bytes.len() {
            return Err(TelemetryImportError::Truncated {
                path: path_hint.to_path_buf(),
                offset,
                message: format!(
                    "record tag={tag} claims {len} bytes, only {} bytes remain",
                    bytes.len() - payload_start
                ),
            });
        }
        let payload = &bytes[payload_start..payload_end];

        match tag {
            TAG_CHANNEL_DEF => {
                let (id, meta): (u32, ArgusChannelMeta) =
                    serde_json::from_slice(payload).map_err(|e| {
                        TelemetryImportError::Corrupted {
                            path: path_hint.to_path_buf(),
                            message: format!("invalid channel definition JSON at {offset}: {e}"),
                        }
                    })?;
                raw_channels.insert(id, meta);
                roles_dirty = true;
            }
            TAG_ACTIVE_MASK => {
                active_mask.clear();
                active_mask.extend_from_slice(payload);
            }
            TAG_SAMPLE => {
                if roles_dirty {
                    resolved_channels = build_channel_entries(&raw_channels);
                    roles_dirty = false;
                }
                let sample = decode_sample_record(
                    payload,
                    offset,
                    &resolved_channels,
                    &active_mask,
                    path_hint,
                )?;
                samples.push(sample);
            }
            _ => {}
        }

        offset = payload_end;
    }

    Ok(samples)
}

fn build_channel_entries(
    raw_channels: &BTreeMap<u32, ArgusChannelMeta>,
) -> BTreeMap<u32, ChannelEntry> {
    let primary_gpu_id = select_primary_gpu_device(raw_channels);
    raw_channels
        .iter()
        .map(|(&id, meta)| {
            let is_f64 = meta.unit.eq_ignore_ascii_case("bytes");
            let role = classify_channel(meta, primary_gpu_id.as_deref());
            (id, ChannelEntry { is_f64, role })
        })
        .collect()
}

fn select_primary_gpu_device(raw_channels: &BTreeMap<u32, ArgusChannelMeta>) -> Option<String> {
    let mut scores: HashMap<String, i32> = HashMap::new();
    for meta in raw_channels.values() {
        if !meta.group.eq_ignore_ascii_case("gpu") {
            continue;
        }
        let Some(ref dev_id) = meta.device_id else {
            continue;
        };
        let entry = scores.entry(dev_id.clone()).or_insert_with(|| {
            let lbl = meta.label.to_ascii_lowercase();
            let mut score = 0;
            if lbl.contains("nvidia")
                || lbl.contains("geforce")
                || lbl.contains("rtx")
                || lbl.contains("gtx")
                || lbl.contains("quadro")
                || lbl.contains("radeon rx")
                || lbl.contains("intel arc")
            {
                score += 100;
            }
            if lbl.contains("radeon(tm) graphics")
                || lbl.contains("uhd graphics")
                || lbl.contains("iris")
                || lbl.contains("hd graphics")
            {
                score -= 20;
            }
            if lbl.contains("microsoft basic") || lbl.contains("render driver") {
                score -= 50;
            }
            score
        });
        let key_lc = meta.key.to_ascii_lowercase();
        if key_lc.ends_with(".temp") || key_lc.ends_with(".power") {
            *entry += 5;
        }
    }

    scores
        .into_iter()
        .max_by(|(id_a, score_a), (id_b, score_b)| {
            score_a.cmp(score_b).then_with(|| id_b.cmp(id_a))
        })
        .map(|(id, _)| id)
}

fn classify_channel(meta: &ArgusChannelMeta, primary_gpu_id: Option<&str>) -> Option<ChannelRole> {
    let key = meta.key.to_ascii_lowercase();
    let unit = meta.unit.to_ascii_lowercase();

    match key.as_str() {
        "cpu" => return Some(ChannelRole::CpuUtil),
        "cpuclock" => return Some(ChannelRole::CpuClock),
        "cpueffectiveclock" | "cpueffclock" => return Some(ChannelRole::CpuEffectiveClock),
        "cpupower" => return Some(ChannelRole::CpuPower),
        "cputemp" => return Some(ChannelRole::CpuTemp),
        "memused" if unit == "bytes" => return Some(ChannelRole::MemUsedBytes),
        _ => {}
    }

    if key.contains("ccd1") && (unit == "celsius" || key.contains("temp")) {
        return Some(ChannelRole::CpuCcd1Temp);
    }
    if key.contains("ccd2") && (unit == "celsius" || key.contains("temp")) {
        return Some(ChannelRole::CpuCcd2Temp);
    }
    if key.contains("cpu") && key.contains("effective") && key.contains("clock") {
        return Some(ChannelRole::CpuEffectiveClock);
    }

    if is_board_temp_channel(meta, &key, &unit) {
        return Some(ChannelRole::BoardTemp);
    }

    if meta.group.eq_ignore_ascii_case("gpu") {
        let dev_matches = match (primary_gpu_id, meta.device_id.as_deref()) {
            (Some(want), Some(actual)) => want == actual,
            (None, _) => true,
            _ => false,
        };
        if !dev_matches {
            return None;
        }
        if key.ends_with(".temp") && unit == "celsius" {
            return Some(ChannelRole::GpuTemp);
        }
        if key.ends_with(".power") && unit == "watts" {
            return Some(ChannelRole::GpuPower);
        }
        if key.ends_with(".clock") && unit == "megahertz" {
            return Some(ChannelRole::GpuClock);
        }
        if key.ends_with(".dedicated") && unit == "bytes" {
            return Some(ChannelRole::GpuMemDedicatedBytes);
        }
        if key.ends_with(".fan") && unit == "percent" {
            return Some(ChannelRole::GpuFanPercent);
        }
        if (key.ends_with(".util")
            || key.ends_with(".usage")
            || key.ends_with(".load")
            || key.ends_with(".3d"))
            && unit == "percent"
        {
            return Some(ChannelRole::GpuUtilPercent);
        }
    }

    None
}

/// Motherboard / system temperature channels (`group = motherboard|board|system|chipset` or a
/// key naming the board, chipset or PCH) reported in Celsius.
fn is_board_temp_channel(meta: &ArgusChannelMeta, key: &str, unit: &str) -> bool {
    if unit != "celsius" && !key.contains("temp") {
        return false;
    }
    if key.contains("cpu") || key.contains("gpu") || key.contains("ccd") {
        return false;
    }
    let group = meta.group.to_ascii_lowercase();
    let group_match = matches!(
        group.as_str(),
        "motherboard" | "mainboard" | "board" | "mobo" | "system" | "chipset"
    );
    let key_match = [
        "motherboard",
        "mainboard",
        "mobo",
        "board",
        "systemp",
        "chipset",
        "pch",
    ]
    .iter()
    .any(|needle| key.contains(needle));
    group_match || key_match
}

fn is_channel_active(id: u32, active_mask: &[u8]) -> bool {
    if active_mask.is_empty() {
        return true;
    }
    let byte_idx = (id as usize) / 8;
    let bit_idx = (id as usize) % 8;
    active_mask
        .get(byte_idx)
        .map(|&b| (b & (1u8 << bit_idx)) != 0)
        .unwrap_or(false)
}

fn decode_sample_record(
    payload: &[u8],
    record_offset: usize,
    channels: &BTreeMap<u32, ChannelEntry>,
    active_mask: &[u8],
    path_hint: &Path,
) -> Result<TelemetrySample, TelemetryImportError> {
    if payload.len() < SAMPLE_HEADER_LEN {
        return Err(TelemetryImportError::Corrupted {
            path: path_hint.to_path_buf(),
            message: format!(
                "sample record at offset {record_offset} shorter than {SAMPLE_HEADER_LEN} bytes"
            ),
        });
    }

    let ts_ms = u64::from_le_bytes(payload[0..8].try_into().expect("8-byte slice"));
    let timestamp_utc =
        format_unix_ms_rfc3339(ts_ms).ok_or_else(|| TelemetryImportError::Corrupted {
            path: path_hint.to_path_buf(),
            message: format!("invalid Unix timestamp {ts_ms} ms at offset {record_offset}"),
        })?;

    let mut sample = TelemetrySample {
        timestamp_utc,
        ..Default::default()
    };
    let mut ccd1_temp: Option<f64> = None;
    let mut ccd2_temp: Option<f64> = None;

    let mut cursor = SAMPLE_HEADER_LEN;
    for (&id, entry) in channels {
        if !is_channel_active(id, active_mask) {
            continue;
        }
        let width = if entry.is_f64 { 8 } else { 4 };
        if cursor + width > payload.len() {
            return Err(TelemetryImportError::Corrupted {
                path: path_hint.to_path_buf(),
                message: format!(
                    "sample record at offset {record_offset} truncated while reading channel {id}"
                ),
            });
        }
        let raw_val = if entry.is_f64 {
            f64::from_le_bytes(
                payload[cursor..cursor + 8]
                    .try_into()
                    .expect("8-byte slice"),
            )
        } else {
            f64::from(f32::from_le_bytes(
                payload[cursor..cursor + 4]
                    .try_into()
                    .expect("4-byte slice"),
            ))
        };
        cursor += width;

        if !raw_val.is_finite() {
            continue;
        }
        if let Some(role) = entry.role {
            apply_channel_value(&mut sample, role, raw_val, &mut ccd1_temp, &mut ccd2_temp);
        }
    }

    if let (Some(t1), Some(t2)) = (ccd1_temp, ccd2_temp) {
        sample.ccd_temp_delta_c = Some((t1 - t2).abs());
        if sample.cpu_temp_c.is_none() {
            sample.cpu_temp_c = Some(t1.max(t2));
        }
    }

    Ok(sample)
}

fn apply_channel_value(
    sample: &mut TelemetrySample,
    role: ChannelRole,
    val: f64,
    ccd1_temp: &mut Option<f64>,
    ccd2_temp: &mut Option<f64>,
) {
    match role {
        ChannelRole::CpuUtil => sample.cpu_util_pct = Some(val.clamp(0.0, 100.0)),
        ChannelRole::CpuClock if val > 0.0 => sample.cpu_clock_mhz = Some(val),
        ChannelRole::CpuEffectiveClock if val > 0.0 => sample.cpu_effective_clock_mhz = Some(val),
        ChannelRole::CpuPower if val > 0.0 => sample.cpu_power_w = Some(val),
        ChannelRole::CpuTemp if (5.0..=125.0).contains(&val) => sample.cpu_temp_c = Some(val),
        ChannelRole::CpuCcd1Temp if (5.0..=125.0).contains(&val) => *ccd1_temp = Some(val),
        ChannelRole::CpuCcd2Temp if (5.0..=125.0).contains(&val) => *ccd2_temp = Some(val),
        ChannelRole::MemUsedBytes if val >= 0.0 => sample.mem_used_gib = Some(val / BYTES_PER_GIB),
        ChannelRole::GpuTemp if (5.0..=125.0).contains(&val) => sample.gpu_temp_c = Some(val),
        ChannelRole::GpuPower if val > 0.0 => sample.gpu_power_w = Some(val),
        ChannelRole::GpuClock if val > 0.0 => sample.gpu_clock_mhz = Some(val),
        ChannelRole::GpuMemDedicatedBytes if val >= 0.0 => {
            sample.gpu_mem_used_mib = Some(val / BYTES_PER_MIB);
        }
        ChannelRole::GpuFanPercent if (0.0..=100.0).contains(&val) => {
            sample.gpu_fan_pct = Some(val);
        }
        ChannelRole::GpuUtilPercent if (0.0..=100.0).contains(&val) => {
            sample.gpu_util_pct = Some(val);
        }
        ChannelRole::BoardTemp if (5.0..=125.0).contains(&val) => {
            sample.board_temp_c = Some(sample.board_temp_c.map_or(val, |cur| cur.max(val)));
        }
        _ => {}
    }
}

pub(crate) fn format_unix_ms_rfc3339(ts_ms: u64) -> Option<String> {
    let nanos = i128::from(ts_ms).checked_mul(1_000_000)?;
    let dt = OffsetDateTime::from_unix_timestamp_nanos(nanos).ok()?;
    dt.format(&Rfc3339).ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn push_record(buf: &mut Vec<u8>, tag: u8, payload: &[u8]) {
        buf.push(tag);
        buf.extend_from_slice(&(payload.len() as u32).to_le_bytes());
        buf.extend_from_slice(payload);
    }

    fn build_synthetic_argh_v3() -> Vec<u8> {
        let mut buf = Vec::new();
        buf.extend_from_slice(b"ARGH");
        buf.push(3);

        // Session marker (tag = 5, 25 bytes)
        push_record(&mut buf, 5, &[0u8; 25]);

        let channels = [
            r#"[0,{"key":"cpu","unit":"percent","group":"cpu","label":"","deviceId":null}]"#,
            r#"[1,{"key":"cpuClock","unit":"megahertz","group":"cpu","label":"","deviceId":null}]"#,
            r#"[2,{"key":"cpuEffectiveClock","unit":"megahertz","group":"cpu","label":"","deviceId":null}]"#,
            r#"[3,{"key":"cpuPower","unit":"watts","group":"cpu","label":"","deviceId":null}]"#,
            r#"[4,{"key":"cpuTemp","unit":"celsius","group":"cpu","label":"","deviceId":null}]"#,
            r#"[5,{"key":"cpuCcd1Temp","unit":"celsius","group":"cpu","label":"","deviceId":null}]"#,
            r#"[6,{"key":"cpuCcd2Temp","unit":"celsius","group":"cpu","label":"","deviceId":null}]"#,
            r#"[7,{"key":"memUsed","unit":"bytes","group":"memory","label":"","deviceId":null}]"#,
            r#"[8,{"key":"gpu.rtx.temp","unit":"celsius","group":"gpu","label":"NVIDIA GeForce RTX 5070","deviceId":"rtx"}]"#,
            r#"[9,{"key":"gpu.rtx.power","unit":"watts","group":"gpu","label":"NVIDIA GeForce RTX 5070","deviceId":"rtx"}]"#,
            r#"[10,{"key":"gpu.rtx.clock","unit":"megahertz","group":"gpu","label":"NVIDIA GeForce RTX 5070","deviceId":"rtx"}]"#,
            r#"[11,{"key":"gpu.rtx.dedicated","unit":"bytes","group":"gpu","label":"NVIDIA GeForce RTX 5070","deviceId":"rtx"}]"#,
            r#"[12,{"key":"gpu.rtx.fan","unit":"rpm","group":"gpu","label":"NVIDIA GeForce RTX 5070","deviceId":"rtx"}]"#,
            r#"[13,{"key":"gpu.igpu.temp","unit":"celsius","group":"gpu","label":"AMD Radeon(TM) Graphics","deviceId":"igpu"}]"#,
            r#"[14,{"key":"boardTemp","unit":"celsius","group":"motherboard","label":"Motherboard","deviceId":null}]"#,
            r#"[15,{"key":"gpu.rtx.util","unit":"percent","group":"gpu","label":"NVIDIA GeForce RTX 5070","deviceId":"rtx"}]"#,
        ];
        for ch in channels {
            push_record(&mut buf, TAG_CHANNEL_DEF, ch.as_bytes());
        }

        // Active mask: bits 0..15 set => 0xFFFF
        push_record(&mut buf, TAG_ACTIVE_MASK, &0xFFFFu16.to_le_bytes());

        // Sample 1 at 2026-12-14T16:00:05.000Z (1797264005000 ms)
        let mut sample_payload = Vec::new();
        let ts_ms = 1_797_264_005_000_u64;
        sample_payload.extend_from_slice(&ts_ms.to_le_bytes());
        sample_payload.extend_from_slice(&[0u8; 24]); // metadata
        sample_payload.extend_from_slice(&94.5_f32.to_le_bytes()); // cpu
        sample_payload.extend_from_slice(&5320.0_f32.to_le_bytes()); // cpuClock
        sample_payload.extend_from_slice(&5210.0_f32.to_le_bytes()); // cpuEffectiveClock
        sample_payload.extend_from_slice(&185.5_f32.to_le_bytes()); // cpuPower
        sample_payload.extend_from_slice(&81.25_f32.to_le_bytes()); // cpuTemp
        sample_payload.extend_from_slice(&79.5_f32.to_le_bytes()); // ccd1
        sample_payload.extend_from_slice(&75.0_f32.to_le_bytes()); // ccd2
        sample_payload.extend_from_slice(&(16.0_f64 * BYTES_PER_GIB).to_le_bytes()); // memUsed
        sample_payload.extend_from_slice(&66.5_f32.to_le_bytes()); // rtx temp
        sample_payload.extend_from_slice(&212.0_f32.to_le_bytes()); // rtx power
        sample_payload.extend_from_slice(&2820.0_f32.to_le_bytes()); // rtx clock
        sample_payload.extend_from_slice(&(4096.0_f64 * BYTES_PER_MIB).to_le_bytes()); // rtx dedicated
        sample_payload.extend_from_slice(&1650.0_f32.to_le_bytes()); // rtx fan (rpm -> ignored for pct)
        sample_payload.extend_from_slice(&42.0_f32.to_le_bytes()); // igpu temp (secondary -> ignored)
        sample_payload.extend_from_slice(&38.5_f32.to_le_bytes()); // motherboard temp
        sample_payload.extend_from_slice(&97.0_f32.to_le_bytes()); // rtx util
        push_record(&mut buf, TAG_SAMPLE, &sample_payload);

        buf
    }

    #[test]
    fn parses_synthetic_argh_v3_stream_with_discrete_gpu_and_ccd_delta() {
        let bytes = build_synthetic_argh_v3();
        let samples = parse_argus_hist_bytes(&bytes, Path::new("synthetic.hist"))
            .expect("valid ARGH v3 stream");
        assert_eq!(samples.len(), 1);
        let s = &samples[0];
        assert_eq!(s.timestamp_utc, "2026-12-14T16:00:05Z");
        assert!((s.cpu_util_pct.unwrap() - 94.5).abs() < 1e-4);
        assert!((s.cpu_clock_mhz.unwrap() - 5320.0).abs() < 1e-3);
        assert!((s.cpu_effective_clock_mhz.unwrap() - 5210.0).abs() < 1e-3);
        assert!((s.cpu_power_w.unwrap() - 185.5).abs() < 1e-3);
        assert!((s.cpu_temp_c.unwrap() - 81.25).abs() < 1e-3);
        assert!((s.ccd_temp_delta_c.unwrap() - 4.5).abs() < 1e-3);
        assert!((s.mem_used_gib.unwrap() - 16.0).abs() < 1e-6);
        assert!((s.gpu_temp_c.unwrap() - 66.5).abs() < 1e-3);
        assert!((s.gpu_power_w.unwrap() - 212.0).abs() < 1e-3);
        assert!((s.gpu_clock_mhz.unwrap() - 2820.0).abs() < 1e-3);
        assert!((s.gpu_mem_used_mib.unwrap() - 4096.0).abs() < 1e-3);
        assert!(s.gpu_fan_pct.is_none());
        assert!((s.board_temp_c.unwrap() - 38.5).abs() < 1e-3);
        assert!((s.gpu_util_pct.unwrap() - 97.0).abs() < 1e-3);
    }

    #[test]
    fn classifies_board_temperature_channels_without_stealing_cpu_or_gpu() {
        let meta = |key: &str, group: &str, unit: &str| ArgusChannelMeta {
            key: key.into(),
            unit: unit.into(),
            group: group.into(),
            label: String::new(),
            device_id: None,
        };
        let classify = |m: &ArgusChannelMeta| classify_channel(m, None);
        assert_eq!(
            classify(&meta("systemTemp", "system", "celsius")),
            Some(ChannelRole::BoardTemp)
        );
        assert_eq!(
            classify(&meta("chipsetTemp", "sensors", "celsius")),
            Some(ChannelRole::BoardTemp)
        );
        assert_eq!(
            classify(&meta("cpuTemp", "cpu", "celsius")),
            Some(ChannelRole::CpuTemp)
        );
        assert_eq!(classify(&meta("boardFan", "motherboard", "rpm")), None);
        assert_eq!(
            classify(&meta("gpu.x.temp", "gpu", "celsius")),
            Some(ChannelRole::GpuTemp)
        );
    }

    #[test]
    fn rejects_invalid_magic_unsupported_version_and_truncated_streams_safely() {
        let hint = Path::new("bad.hist");
        assert!(matches!(
            parse_argus_hist_bytes(b"ARG", hint),
            Err(TelemetryImportError::Truncated { .. })
        ));
        assert!(matches!(
            parse_argus_hist_bytes(b"NOPE\x03", hint),
            Err(TelemetryImportError::InvalidMagic { .. })
        ));
        assert!(matches!(
            parse_argus_hist_bytes(b"ARGH\x02", hint),
            Err(TelemetryImportError::UnsupportedVersion { version: 2, .. })
        ));

        let valid = build_synthetic_argh_v3();
        let truncated_payload = &valid[..valid.len() - 10];
        assert!(matches!(
            parse_argus_hist_bytes(truncated_payload, hint),
            Err(TelemetryImportError::Truncated { .. })
        ));

        // Corrupt sample payload length (too short for active channels)
        let mut short_sample = Vec::new();
        short_sample.extend_from_slice(b"ARGH\x03");
        push_record(
            &mut short_sample,
            TAG_CHANNEL_DEF,
            br#"[0,{"key":"cpu","unit":"percent","group":"cpu","label":"","deviceId":null}]"#,
        );
        push_record(&mut short_sample, TAG_ACTIVE_MASK, &[0x01]);
        push_record(&mut short_sample, TAG_SAMPLE, &[0u8; 33]); // needs 36 bytes
        assert!(matches!(
            parse_argus_hist_bytes(&short_sample, hint),
            Err(TelemetryImportError::Corrupted { .. })
        ));
    }

    #[test]
    fn discovers_argus_hist_files_across_plus_minus_one_day_utc_window() {
        let dir =
            std::env::temp_dir().join(format!("caliper-argus-discover-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();

        for name in [
            "2026-12-12.hist",
            "2026-12-13.hist",
            "2026-12-14.hist",
            "2026-12-15.hist",
            "2026-12-16.hist",
        ] {
            fs::write(dir.join(name), b"ARGH\x03").unwrap();
        }

        let start = OffsetDateTime::parse("2026-12-14T23:55:00Z", &Rfc3339).unwrap();
        let end = OffsetDateTime::parse("2026-12-14T23:59:00Z", &Rfc3339).unwrap();
        let found = find_argus_hist_files_for_window(&dir, start, end);
        let names: Vec<String> = found
            .iter()
            .filter_map(|p| p.file_name().and_then(|n| n.to_str()).map(String::from))
            .collect();
        assert_eq!(
            names,
            vec!["2026-12-13.hist", "2026-12-14.hist", "2026-12-15.hist"]
        );

        let _ = fs::remove_dir_all(&dir);
    }
}
