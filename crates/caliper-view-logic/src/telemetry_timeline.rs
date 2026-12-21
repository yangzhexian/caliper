use crate::{BATCH_PALETTE_HEX, LineChartSeries, MultiBatchLineChartModel};
use caliper_core::{BenchmarkBatch, ScoreDirection, SeriesPoint, Subsystem, TelemetrySample};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;

/// Maximum number of time buckets per timeline so multi-hour stress logs stay light to render.
pub const MAX_TIMELINE_POINTS: usize = 240;

/// Candidate bucket widths (seconds) for adaptive timeline downsampling.
const BUCKET_STEPS_SECS: [f64; 13] = [
    0.5, 1.0, 2.0, 5.0, 10.0, 15.0, 30.0, 60.0, 120.0, 300.0, 600.0, 900.0, 1800.0,
];

/// Hardware component a sensor channel belongs to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SensorComponent {
    Cpu,
    Gpu,
}

impl SensorComponent {
    pub const ALL: [Self; 2] = [Self::Cpu, Self::Gpu];

    /// English source label (translate with `tr`).
    pub fn label(self) -> &'static str {
        match self {
            Self::Cpu => "CPU",
            Self::Gpu => "GPU",
        }
    }

    /// Stable palette color for component-keyed charts (live dashboard).
    pub fn color_hex(self) -> u32 {
        match self {
            Self::Cpu => BATCH_PALETTE_HEX[0],
            Self::Gpu => BATCH_PALETTE_HEX[1],
        }
    }
}

/// The four sensor dimensions shown for long stress runs: temperature, power, clock, utilization.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TelemetryDimension {
    Temperature,
    Power,
    Clock,
    Utilization,
}

impl TelemetryDimension {
    pub const ALL: [Self; 4] = [
        Self::Temperature,
        Self::Power,
        Self::Clock,
        Self::Utilization,
    ];

    /// English source label (translate with `tr`).
    pub fn label(self) -> &'static str {
        match self {
            Self::Temperature => "Temperature",
            Self::Power => "Power",
            Self::Clock => "Clock",
            Self::Utilization => "Utilization",
        }
    }

    pub fn unit_symbol(self) -> &'static str {
        match self {
            Self::Temperature => "°C",
            Self::Power => "W",
            Self::Clock => "MHz",
            Self::Utilization => "%",
        }
    }

    /// Channels of this dimension in display order (CPU, GPU).
    pub fn metrics(self) -> &'static [TelemetryTimelineMetric] {
        use TelemetryTimelineMetric as M;
        match self {
            Self::Temperature => &[M::CpuTempC, M::GpuTempC],
            Self::Power => &[M::CpuPowerW, M::GpuPowerW],
            Self::Clock => &[M::CpuClockMhz, M::GpuClockMhz],
            Self::Utilization => &[M::CpuUtilPct, M::GpuUtilPct],
        }
    }

    /// Channel of this dimension for `component`, if one exists.
    pub fn metric_for(self, component: SensorComponent) -> Option<TelemetryTimelineMetric> {
        self.metrics()
            .iter()
            .copied()
            .find(|m| m.component() == component)
    }
}

/// Selectable time-series sensor channels from `<batch_id>.tel.jsonl`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TelemetryTimelineMetric {
    CpuTempC,
    CpuClockMhz,
    CpuPowerW,
    GpuTempC,
    GpuPowerW,
    CpuUtilPct,
    GpuClockMhz,
    GpuUtilPct,
}

impl TelemetryTimelineMetric {
    pub const ALL: [Self; 8] = [
        Self::CpuTempC,
        Self::CpuClockMhz,
        Self::CpuPowerW,
        Self::GpuTempC,
        Self::GpuPowerW,
        Self::CpuUtilPct,
        Self::GpuClockMhz,
        Self::GpuUtilPct,
    ];

    /// Channels rendered into exported reports (kept stable for report consumers).
    pub const EXPORT_DEFAULT: [Self; 5] = [
        Self::CpuTempC,
        Self::CpuClockMhz,
        Self::CpuPowerW,
        Self::GpuTempC,
        Self::GpuPowerW,
    ];

    pub fn id(self) -> &'static str {
        match self {
            Self::CpuTempC => "telemetry.cpu_temp_c",
            Self::CpuClockMhz => "telemetry.cpu_clock_mhz",
            Self::CpuPowerW => "telemetry.cpu_power_w",
            Self::GpuTempC => "telemetry.gpu_temp_c",
            Self::GpuPowerW => "telemetry.gpu_power_w",
            Self::CpuUtilPct => "telemetry.cpu_util_pct",
            Self::GpuClockMhz => "telemetry.gpu_clock_mhz",
            Self::GpuUtilPct => "telemetry.gpu_util_pct",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::CpuTempC => "CPU Temp",
            Self::CpuClockMhz => "CPU Clock",
            Self::CpuPowerW => "CPU Power",
            Self::GpuTempC => "GPU Temp",
            Self::GpuPowerW => "GPU Power",
            Self::CpuUtilPct => "CPU Usage",
            Self::GpuClockMhz => "GPU Clock",
            Self::GpuUtilPct => "GPU Usage",
        }
    }

    pub fn title(self) -> &'static str {
        match self {
            Self::CpuTempC => "CPU Package Temperature Timeline",
            Self::CpuClockMhz => "CPU Effective / Reported Clock Timeline",
            Self::CpuPowerW => "CPU Package Power Timeline",
            Self::GpuTempC => "GPU Core Temperature Timeline",
            Self::GpuPowerW => "GPU Board Power Timeline",
            Self::CpuUtilPct => "CPU Utilization Timeline",
            Self::GpuClockMhz => "GPU Core Clock Timeline",
            Self::GpuUtilPct => "GPU Utilization Timeline",
        }
    }

    pub fn unit_symbol(self) -> &'static str {
        self.dimension().unit_symbol()
    }

    pub fn component(self) -> SensorComponent {
        match self {
            Self::CpuTempC | Self::CpuClockMhz | Self::CpuPowerW | Self::CpuUtilPct => {
                SensorComponent::Cpu
            }
            Self::GpuTempC | Self::GpuPowerW | Self::GpuClockMhz | Self::GpuUtilPct => {
                SensorComponent::Gpu
            }
        }
    }

    pub fn dimension(self) -> TelemetryDimension {
        match self {
            Self::CpuTempC | Self::GpuTempC => TelemetryDimension::Temperature,
            Self::CpuPowerW | Self::GpuPowerW => TelemetryDimension::Power,
            Self::CpuClockMhz | Self::GpuClockMhz => TelemetryDimension::Clock,
            Self::CpuUtilPct | Self::GpuUtilPct => TelemetryDimension::Utilization,
        }
    }

    pub fn subsystem(self) -> Subsystem {
        match self.component() {
            SensorComponent::Cpu => Subsystem::Cpu,
            SensorComponent::Gpu => Subsystem::Gpu,
        }
    }

    pub fn direction(self) -> ScoreDirection {
        match self.dimension() {
            TelemetryDimension::Clock | TelemetryDimension::Utilization => {
                ScoreDirection::HigherIsBetter
            }
            TelemetryDimension::Temperature | TelemetryDimension::Power => {
                ScoreDirection::LowerIsBetter
            }
        }
    }

    pub fn extract(self, sample: &TelemetrySample) -> Option<f64> {
        let raw = match self {
            Self::CpuTempC => sample.cpu_temp_c,
            Self::CpuClockMhz => sample.cpu_effective_clock_mhz.or(sample.cpu_clock_mhz),
            Self::CpuPowerW => sample.cpu_power_w,
            Self::GpuTempC => sample.gpu_temp_c,
            Self::GpuPowerW => sample.gpu_power_w,
            Self::CpuUtilPct => sample.cpu_util_pct,
            Self::GpuClockMhz => sample.gpu_clock_mhz,
            Self::GpuUtilPct => sample.gpu_util_pct,
        }?;
        raw.is_finite().then_some(raw)
    }
}

/// A [`TelemetrySample`] paired with its pre-parsed RFC 3339 Unix millisecond timestamp so
/// interactive charts and hover passes never re-parse timestamps on every frame.
#[derive(Debug, Clone, PartialEq)]
pub struct TimedTelemetrySample {
    pub unix_ms: Option<i64>,
    pub sample: TelemetrySample,
}

/// Parses RFC 3339 timestamps once for an entire telemetry stream.
pub fn preparse_telemetry_stream(samples: &[TelemetrySample]) -> Vec<TimedTelemetrySample> {
    samples
        .iter()
        .map(|s| TimedTelemetrySample {
            unix_ms: sample_unix_ms(s),
            sample: s.clone(),
        })
        .collect()
}

/// Parses an RFC 3339 sample timestamp into Unix milliseconds.
pub fn sample_unix_ms(sample: &TelemetrySample) -> Option<i64> {
    let trimmed = sample.timestamp_utc.trim();
    if trimmed.is_empty() {
        return None;
    }
    let dt = OffsetDateTime::parse(trimmed, &Rfc3339).ok()?;
    i64::try_from(dt.unix_timestamp_nanos() / 1_000_000).ok()
}

/// Returns `(relative_seconds, value)` points for `metric`, aligned to the first matching sample.
///
/// Wall-clock timestamps are preferred whenever every matching sample carries one (persisted
/// desktop streams restart `elapsed_ms` at each workload window, so timestamps are the only
/// continuous axis); otherwise `elapsed_ms` is used.
pub fn extract_relative_points(
    samples: &[TelemetrySample],
    workload_id: Option<&str>,
    metric: TelemetryTimelineMetric,
) -> Vec<(f64, f64)> {
    let matching: Vec<(&TelemetrySample, f64)> = samples
        .iter()
        .filter(|s| matches_workload(s, workload_id))
        .filter_map(|s| metric.extract(s).map(|v| (s, v)))
        .collect();
    if matching.is_empty() {
        return Vec::new();
    }
    let stamps: Vec<Option<i64>> = matching.iter().map(|(s, _)| sample_unix_ms(s)).collect();
    let use_stamps = stamps.iter().all(Option::is_some);
    let mut raw: Vec<(i64, f64)> = matching
        .iter()
        .zip(stamps)
        .map(|((s, v), stamp)| {
            let t = if use_stamps {
                stamp.unwrap_or_default()
            } else {
                i64::try_from(s.elapsed_ms).unwrap_or(i64::MAX)
            };
            (t, *v)
        })
        .collect();
    raw.sort_by_key(|(t, _)| *t);
    let start = raw[0].0;
    raw.into_iter()
        .map(|(t, v)| (t.saturating_sub(start) as f64 / 1000.0, v))
        .collect()
}

/// Fast path for [`extract_relative_points`] over pre-parsed [`TimedTelemetrySample`] streams
/// (zero RFC 3339 timestamp parsing per call).
pub fn extract_relative_points_preparsed(
    samples: &[TimedTelemetrySample],
    workload_id: Option<&str>,
    metric: TelemetryTimelineMetric,
) -> Vec<(f64, f64)> {
    let matching: Vec<(&TimedTelemetrySample, f64)> = samples
        .iter()
        .filter(|s| matches_workload(&s.sample, workload_id))
        .filter_map(|s| metric.extract(&s.sample).map(|v| (s, v)))
        .collect();
    if matching.is_empty() {
        return Vec::new();
    }
    let use_stamps = matching.iter().all(|(s, _)| s.unix_ms.is_some());
    let mut raw: Vec<(i64, f64)> = matching
        .iter()
        .map(|(s, v)| {
            let t = if use_stamps {
                s.unix_ms.unwrap_or_default()
            } else {
                i64::try_from(s.sample.elapsed_ms).unwrap_or(i64::MAX)
            };
            (t, *v)
        })
        .collect();
    raw.sort_by_key(|(t, _)| *t);
    let start = raw[0].0;
    raw.into_iter()
        .map(|(t, v)| (t.saturating_sub(start) as f64 / 1000.0, v))
        .collect()
}

/// Picks the smallest bucket width (seconds) keeping `span_secs` within `MAX_TIMELINE_POINTS`.
pub fn timeline_bucket_secs(span_secs: f64) -> f64 {
    let span = if span_secs.is_finite() {
        span_secs.max(0.0)
    } else {
        0.0
    };
    BUCKET_STEPS_SECS
        .iter()
        .copied()
        .find(|step| span / step <= MAX_TIMELINE_POINTS as f64)
        .unwrap_or(BUCKET_STEPS_SECS[BUCKET_STEPS_SECS.len() - 1])
}

/// Formats a relative time tick: `12s`, `2.5s`, `4:05`, `1:02:03`.
pub fn format_timeline_label(sec: f64) -> String {
    let sec = if sec.is_finite() { sec.max(0.0) } else { 0.0 };
    if sec < 60.0 {
        if (sec - sec.round()).abs() < 1e-6 {
            format!("{}s", sec.round() as i64)
        } else {
            format!("{sec:.1}s")
        }
    } else {
        format_clock_secs(sec.round() as u64)
    }
}

/// Formats whole seconds as `m:ss` or `h:mm:ss`.
pub fn format_clock_secs(total: u64) -> String {
    let h = total / 3600;
    let m = (total % 3600) / 60;
    let s = total % 60;
    if h > 0 {
        format!("{h}:{m:02}:{s:02}")
    } else {
        format!("{m}:{s:02}")
    }
}

/// Linearly bridges short missing runs (`1..=max_gap` consecutive `None` entries flanked by
/// finite readings) strictly for visual continuity. Longer dropouts remain broken (`None`).
pub fn bridge_short_gaps(values: &[Option<f64>], max_gap: usize) -> Vec<Option<f64>> {
    let mut out = values.to_vec();
    if max_gap == 0 || out.len() < 3 {
        return out;
    }
    let mut i = 0;
    while i < out.len() {
        if out[i].is_some() {
            i += 1;
            continue;
        }
        let gap_start = i;
        while i < out.len() && out[i].is_none() {
            i += 1;
        }
        let gap_end = i;
        let gap_len = gap_end - gap_start;
        if gap_len <= max_gap
            && gap_start > 0
            && gap_end < out.len()
            && let (Some(left), Some(right)) = (out[gap_start - 1], out[gap_end])
            && left.is_finite()
            && right.is_finite()
        {
            let span = (gap_len + 1) as f64;
            for step in 1..=gap_len {
                let t = step as f64 / span;
                out[gap_start + step - 1] = Some(left + (right - left) * t);
            }
        }
    }
    out
}

/// Applies zero-phase, zero-overshoot centered binomial smoothing (`[0.25, 0.50, 0.25]`) strictly
/// for visual display. Every output point stays bounded within the raw data's `[min, max]`, so
/// smoothing never invents artificial peaks or negative undershoot.
pub fn smooth_display_values(values: &[f64], passes: usize) -> Vec<f64> {
    if values.len() < 3 || passes == 0 {
        return values.to_vec();
    }
    let mut cur = values.to_vec();
    let mut next = vec![0.0_f64; cur.len()];
    let n = cur.len();
    for _ in 0..passes {
        next[0] = 0.75 * cur[0] + 0.25 * cur[1];
        for i in 1..(n - 1) {
            next[i] = 0.25 * cur[i - 1] + 0.50 * cur[i] + 0.25 * cur[i + 1];
        }
        next[n - 1] = 0.25 * cur[n - 2] + 0.75 * cur[n - 1];
        std::mem::swap(&mut cur, &mut next);
    }
    cur
}

/// One raw series before bucketing.
pub(crate) struct RawSeries {
    pub id: String,
    pub label: String,
    pub color_hex: u32,
    pub points: Vec<(f64, f64)>,
    /// Optional authoritative raw peak (e.g. from `LiveTelemetryBuffer::peak`) overriding bucket peak.
    pub raw_peak: Option<f64>,
}

pub(crate) struct LineModelMeta {
    pub workload_id: String,
    pub title: String,
    pub subsystem: Subsystem,
    pub unit_symbol: String,
    pub direction: ScoreDirection,
    /// Visual-only smoothing passes applied after exact `avg`/`peak` summary extraction.
    pub smooth_passes: usize,
    /// Maximum consecutive missing time buckets bridged linearly for visual continuity.
    pub max_gap_bridge: usize,
    /// Optional known sample timestamps (seconds) so live single-channel dropouts still appear
    /// on the shared bucket grid and can be smoothly bridged without fabricating ticks on sparse logs.
    pub known_ticks_secs: Vec<f64>,
}

/// Buckets raw series onto a shared adaptive time axis and assembles a line chart model.
///
/// Exact `avg` and `peak` metrics are always computed from unsmoothed raw values before any
/// display-only gap bridging or binomial curve smoothing is applied.
pub(crate) fn assemble_time_model(
    raw: Vec<RawSeries>,
    meta: LineModelMeta,
) -> Option<MultiBatchLineChartModel> {
    let raw: Vec<RawSeries> = raw.into_iter().filter(|r| !r.points.is_empty()).collect();
    if raw.is_empty() {
        return None;
    }
    let span = raw
        .iter()
        .flat_map(|r| r.points.iter().map(|(t, _)| *t))
        .fold(0.0_f64, f64::max);
    let bucket = timeline_bucket_secs(span);

    let mut x_ticks: BTreeMap<i64, String> = BTreeMap::new();
    let mut bucketed_series: Vec<(RawSeries, BTreeMap<i64, f64>)> = Vec::with_capacity(raw.len());
    for r in raw {
        let mut buckets: BTreeMap<i64, (f64, usize)> = BTreeMap::new();
        for &(t, v) in &r.points {
            let key = (t / bucket).round() as i64;
            let entry = buckets.entry(key).or_insert((0.0, 0));
            entry.0 += v;
            entry.1 += 1;
        }
        let mut averaged = BTreeMap::new();
        for (key, (sum, count)) in buckets {
            let sec = key as f64 * bucket;
            x_ticks
                .entry(key)
                .or_insert_with(|| format_timeline_label(sec));
            averaged.insert(key, sum / count as f64);
        }
        bucketed_series.push((r, averaged));
    }

    if !meta.known_ticks_secs.is_empty() && !x_ticks.is_empty() {
        let min_key = *x_ticks.keys().next().unwrap_or(&0);
        let max_key = *x_ticks.keys().next_back().unwrap_or(&0);
        for &t in &meta.known_ticks_secs {
            let key = (t / bucket).round() as i64;
            if key >= min_key && key <= max_key {
                let sec = key as f64 * bucket;
                x_ticks
                    .entry(key)
                    .or_insert_with(|| format_timeline_label(sec));
            }
        }
    }

    let ordered_keys: Vec<(i64, String)> = x_ticks.into_iter().collect();
    let x_labels: Vec<String> = ordered_keys.iter().map(|(_, lbl)| lbl.clone()).collect();
    let mut series = Vec::with_capacity(bucketed_series.len());

    for (r, averaged) in bucketed_series {
        // Compute truthful raw `avg` and `peak` before any visual smoothing.
        let mut extra_metrics = summarize_raw_points(&r.points);
        if let Some(exact_peak) = r.raw_peak.filter(|v| v.is_finite()) {
            extra_metrics.insert("peak".into(), exact_peak);
        }

        let dense_raw: Vec<Option<f64>> = ordered_keys
            .iter()
            .map(|(k, _)| averaged.get(k).copied())
            .collect();
        let dense_bridged = if meta.max_gap_bridge > 0 {
            bridge_short_gaps(&dense_raw, meta.max_gap_bridge)
        } else {
            dense_raw
        };
        let dense_display = if meta.smooth_passes > 0 {
            smooth_optional_runs(&dense_bridged, meta.smooth_passes)
        } else {
            dense_bridged
        };

        let points: Vec<SeriesPoint> = ordered_keys
            .iter()
            .zip(dense_display)
            .filter_map(|((key, label), y_opt)| {
                let y_value = y_opt?;
                Some(SeriesPoint {
                    x_label: label.clone(),
                    x_value: *key as f64 * bucket,
                    y_value,
                })
            })
            .collect();

        series.push(LineChartSeries {
            batch_id: r.id,
            batch_label: r.label,
            color_hex: r.color_hex,
            points,
            extra_metrics,
        });
    }

    let (x_min, x_max, y_min, y_max) = compute_series_bounds(&series);
    Some(MultiBatchLineChartModel {
        workload_id: meta.workload_id,
        title: meta.title,
        subsystem: meta.subsystem,
        unit_symbol: meta.unit_symbol,
        direction: meta.direction,
        x_labels,
        x_min,
        x_max,
        y_min,
        y_max,
        series,
    })
}

fn smooth_optional_runs(values: &[Option<f64>], passes: usize) -> Vec<Option<f64>> {
    let mut out = values.to_vec();
    let mut i = 0;
    while i < out.len() {
        if out[i].is_none() {
            i += 1;
            continue;
        }
        let start = i;
        while i < out.len() && out[i].is_some() {
            i += 1;
        }
        let end = i;
        if end - start >= 3 {
            let run: Vec<f64> = out[start..end].iter().flatten().copied().collect();
            let smoothed = smooth_display_values(&run, passes);
            for (offset, val) in smoothed.into_iter().enumerate() {
                out[start + offset] = Some(val);
            }
        }
    }
    out
}

/// Projects `.tel.jsonl` time-series telemetry streams across multiple batches into a standard
/// `MultiBatchLineChartModel` aligned by relative time from each batch's first matching sample.
///
/// Missing sensors or empty streams are skipped without panicking. Palette indices match each
/// batch's position in `streams`. Long streams are downsampled to `MAX_TIMELINE_POINTS` buckets.
pub fn build_telemetry_timeline_chart(
    streams: &[(&BenchmarkBatch, &[TelemetrySample])],
    workload_id: Option<&str>,
    metric: TelemetryTimelineMetric,
) -> Option<MultiBatchLineChartModel> {
    let raw: Vec<RawSeries> = streams
        .iter()
        .enumerate()
        .map(|(idx, &(batch, samples))| RawSeries {
            id: batch.id.clone(),
            label: batch.label.clone(),
            color_hex: BATCH_PALETTE_HEX[idx % BATCH_PALETTE_HEX.len()],
            points: extract_relative_points(samples, workload_id, metric),
            raw_peak: None,
        })
        .collect();
    let title = match workload_id {
        Some(wid) => format!("{} ({wid})", metric.title()),
        None => metric.title().to_string(),
    };
    assemble_time_model(
        raw,
        LineModelMeta {
            workload_id: metric.id().to_string(),
            title,
            subsystem: metric.subsystem(),
            unit_symbol: metric.unit_symbol().to_string(),
            direction: metric.direction(),
            smooth_passes: 1,
            max_gap_bridge: 2,
            known_ticks_secs: Vec::new(),
        },
    )
}

/// Projects pre-parsed `.tel.jsonl` streams into a [`MultiBatchLineChartModel`] with zero
/// per-frame timestamp parsing.
pub fn build_telemetry_timeline_chart_preparsed(
    streams: &[(&BenchmarkBatch, &[TimedTelemetrySample])],
    workload_id: Option<&str>,
    metric: TelemetryTimelineMetric,
) -> Option<MultiBatchLineChartModel> {
    let raw: Vec<RawSeries> = streams
        .iter()
        .enumerate()
        .map(|(idx, &(batch, samples))| RawSeries {
            id: batch.id.clone(),
            label: batch.label.clone(),
            color_hex: BATCH_PALETTE_HEX[idx % BATCH_PALETTE_HEX.len()],
            points: extract_relative_points_preparsed(samples, workload_id, metric),
            raw_peak: None,
        })
        .collect();
    let title = match workload_id {
        Some(wid) => format!("{} ({wid})", metric.title()),
        None => metric.title().to_string(),
    };
    assemble_time_model(
        raw,
        LineModelMeta {
            workload_id: metric.id().to_string(),
            title,
            subsystem: metric.subsystem(),
            unit_symbol: metric.unit_symbol().to_string(),
            direction: metric.direction(),
            smooth_passes: 1,
            max_gap_bridge: 2,
            known_ticks_secs: Vec::new(),
        },
    )
}

/// `true` when at least one pre-parsed stream has a finite reading for `metric`.
pub fn metric_available_preparsed(
    streams: &[(&BenchmarkBatch, &[TimedTelemetrySample])],
    workload_id: Option<&str>,
    metric: TelemetryTimelineMetric,
) -> bool {
    streams.iter().any(|(_, samples)| {
        samples.iter().any(|s| {
            matches_workload(&s.sample, workload_id) && metric.extract(&s.sample).is_some()
        })
    })
}

/// Returns the subset of telemetry metrics that have at least one valid sample across `streams`.
pub fn list_available_telemetry_metrics(
    streams: &[(&BenchmarkBatch, &[TelemetrySample])],
    workload_id: Option<&str>,
) -> Vec<TelemetryTimelineMetric> {
    TelemetryTimelineMetric::ALL
        .into_iter()
        .filter(|&metric| metric_available(streams, workload_id, metric))
        .collect()
}

/// `true` when at least one stream has a finite reading for `metric`.
pub fn metric_available(
    streams: &[(&BenchmarkBatch, &[TelemetrySample])],
    workload_id: Option<&str>,
    metric: TelemetryTimelineMetric,
) -> bool {
    streams.iter().any(|(_, samples)| {
        samples
            .iter()
            .any(|s| matches_workload(s, workload_id) && metric.extract(s).is_some())
    })
}

fn matches_workload(sample: &TelemetrySample, workload_id: Option<&str>) -> bool {
    match workload_id {
        Some(wid) => sample.workload_id.as_deref() == Some(wid),
        None => true,
    }
}

fn summarize_raw_points(points: &[(f64, f64)]) -> BTreeMap<String, f64> {
    let mut extra = BTreeMap::new();
    if points.is_empty() {
        return extra;
    }
    let avg = points.iter().map(|(_, y)| *y).sum::<f64>() / points.len() as f64;
    let peak = points
        .iter()
        .map(|(_, y)| *y)
        .fold(f64::NEG_INFINITY, f64::max);
    extra.insert("avg".into(), avg);
    extra.insert("peak".into(), peak);
    extra
}

fn compute_series_bounds(series: &[LineChartSeries]) -> (f64, f64, f64, f64) {
    let mut x_min = f64::INFINITY;
    let mut x_max = f64::NEG_INFINITY;
    let mut y_min = f64::INFINITY;
    let mut y_max = f64::NEG_INFINITY;
    for s in series {
        for pt in &s.points {
            x_min = x_min.min(pt.x_value);
            x_max = x_max.max(pt.x_value);
            y_min = y_min.min(pt.y_value);
            y_max = y_max.max(pt.y_value);
        }
    }
    (x_min, x_max, y_min, y_max)
}

#[cfg(test)]
mod tests {
    use super::*;
    use caliper_core::{HardwareFingerprint, SCHEMA_VERSION, ScenarioId};

    fn batch(id: &str) -> BenchmarkBatch {
        BenchmarkBatch {
            schema_version: SCHEMA_VERSION,
            id: id.into(),
            label: id.into(),
            tags: vec![],
            notes: String::new(),
            scenario_id: ScenarioId::OverclockTuning,
            created_at_utc: "2026-12-18T00:00:00Z".into(),
            app_version: "0".into(),
            hardware: HardwareFingerprint::default(),
            results: vec![],
            composite_score: None,
            warnings: vec![],
            baseline_version: None,
            preset_id: None,
            preset_name: None,
            run_profile: None,
        }
    }

    fn stamped(min: u32, sec: u32, wid: &str, elapsed_ms: u64, temp: f64) -> TelemetrySample {
        TelemetrySample {
            timestamp_utc: format!("2026-12-18T08:{min:02}:{sec:02}Z"),
            elapsed_ms,
            workload_id: Some(wid.into()),
            cpu_temp_c: Some(temp),
            ..Default::default()
        }
    }

    #[test]
    fn prefers_wall_clock_timestamps_over_per_window_elapsed_ms() {
        // Two workload windows each restart elapsed_ms at 500 ms, but timestamps are continuous.
        let samples = vec![
            stamped(0, 0, "a", 500, 60.0),
            stamped(0, 1, "a", 1000, 62.0),
            stamped(0, 30, "b", 500, 80.0),
            stamped(0, 31, "b", 1000, 82.0),
        ];
        let pts = extract_relative_points(&samples, None, TelemetryTimelineMetric::CpuTempC);
        let xs: Vec<f64> = pts.iter().map(|p| p.0).collect();
        assert_eq!(xs, vec![0.0, 1.0, 30.0, 31.0]);

        let parsed = preparse_telemetry_stream(&samples);
        assert_eq!(
            extract_relative_points_preparsed(&parsed, None, TelemetryTimelineMetric::CpuTempC),
            pts
        );

        // Without timestamps, elapsed_ms is the fallback axis.
        let bare: Vec<TelemetrySample> = samples
            .iter()
            .cloned()
            .map(|mut s| {
                s.timestamp_utc.clear();
                s
            })
            .collect();
        let pts = extract_relative_points(&bare, Some("b"), TelemetryTimelineMetric::CpuTempC);
        assert_eq!(pts, vec![(0.0, 80.0), (0.5, 82.0)]);
    }

    #[test]
    fn adaptive_buckets_cap_long_stress_logs_and_format_clock_labels() {
        assert_eq!(timeline_bucket_secs(12.0), 0.5);
        assert_eq!(timeline_bucket_secs(120.0), 0.5);
        assert_eq!(timeline_bucket_secs(121.0), 1.0);
        assert_eq!(timeline_bucket_secs(3600.0), 15.0);
        assert_eq!(timeline_bucket_secs(8.0 * 3600.0), 120.0);
        assert_eq!(timeline_bucket_secs(f64::NAN), 0.5);
        assert_eq!(timeline_bucket_secs(1e12), 1800.0);

        assert_eq!(format_timeline_label(0.0), "0s");
        assert_eq!(format_timeline_label(2.5), "2.5s");
        assert_eq!(format_timeline_label(59.0), "59s");
        assert_eq!(format_timeline_label(245.0), "4:05");
        assert_eq!(format_timeline_label(3723.0), "1:02:03");
        assert_eq!(format_clock_secs(0), "0:00");

        // A 1 hour stream at 500 ms cadence collapses to <= MAX_TIMELINE_POINTS buckets.
        let b = batch("long");
        let samples: Vec<TelemetrySample> = (0..7200_u64)
            .map(|i| TelemetrySample {
                elapsed_ms: i * 500,
                cpu_temp_c: Some(60.0 + (i % 10) as f64),
                ..Default::default()
            })
            .collect();
        let refs = vec![(&b, samples.as_slice())];
        let chart = build_telemetry_timeline_chart(&refs, None, TelemetryTimelineMetric::CpuTempC)
            .expect("long chart");
        assert!(chart.x_labels.len() <= MAX_TIMELINE_POINTS + 1);
        assert!(chart.x_labels.len() > 100);
        assert_eq!(chart.x_labels.first().map(String::as_str), Some("0s"));
        assert_eq!(chart.x_labels.last().map(String::as_str), Some("1:00:00"));
    }

    #[test]
    fn dimensions_map_cpu_and_gpu_components_and_smooth_preserves_raw_peak() {
        use TelemetryDimension as D;
        assert_eq!(SensorComponent::ALL.len(), 2);
        assert_eq!(
            D::Temperature.metric_for(SensorComponent::Cpu),
            Some(TelemetryTimelineMetric::CpuTempC)
        );
        assert_eq!(
            D::Temperature.metric_for(SensorComponent::Gpu),
            Some(TelemetryTimelineMetric::GpuTempC)
        );
        assert_eq!(
            D::Utilization.metric_for(SensorComponent::Gpu),
            Some(TelemetryTimelineMetric::GpuUtilPct)
        );
        for dim in D::ALL {
            for m in dim.metrics() {
                assert_eq!(m.dimension(), dim);
                assert_eq!(m.unit_symbol(), dim.unit_symbol());
            }
        }
        let total: usize = D::ALL.iter().map(|d| d.metrics().len()).sum();
        assert_eq!(total, TelemetryTimelineMetric::ALL.len());

        // Short-gap bridging fills 1..=2 missing ticks linearly but preserves long gaps.
        let bridged = bridge_short_gaps(
            &[Some(50.0), None, Some(60.0), None, None, None, Some(90.0)],
            2,
        );
        assert!((bridged[1].unwrap() - 55.0).abs() < 1e-9);
        assert!(bridged[3].is_none() && bridged[4].is_none() && bridged[5].is_none());

        // Binomial smoothing dampens sawtooth without overshoot and timeline peak remains raw.
        let saw = [60.0, 80.0, 60.0, 80.0, 60.0];
        let sm = smooth_display_values(&saw, 2);
        assert!(sm.iter().all(|&v| (60.0..=80.0).contains(&v)));
        let raw_swing: f64 = saw.windows(2).map(|w| (w[1] - w[0]).abs()).sum();
        let sm_swing: f64 = sm.windows(2).map(|w| (w[1] - w[0]).abs()).sum();
        assert!(sm_swing < raw_swing * 0.5);

        let b = batch("x");
        let samples: Vec<TelemetrySample> = [60.0, 62.0, 91.5, 63.0, 64.0]
            .into_iter()
            .enumerate()
            .map(|(i, temp)| TelemetrySample {
                elapsed_ms: i as u64 * 500,
                cpu_temp_c: Some(temp),
                cpu_util_pct: Some(99.0),
                gpu_util_pct: Some(97.0),
                ..Default::default()
            })
            .collect();
        let refs = vec![(&b, samples.as_slice())];
        let chart = build_telemetry_timeline_chart(&refs, None, TelemetryTimelineMetric::CpuTempC)
            .expect("cpu temp chart");
        // True raw peak (91.5) must be preserved in extra_metrics even though display curve is smoothed.
        assert!((chart.series[0].extra_metrics["peak"] - 91.5).abs() < 1e-9);
        assert!(chart.series[0].points[2].y_value < 91.5);
        assert_eq!(
            list_available_telemetry_metrics(&refs, None),
            vec![
                TelemetryTimelineMetric::CpuTempC,
                TelemetryTimelineMetric::CpuUtilPct,
                TelemetryTimelineMetric::GpuUtilPct
            ]
        );
        assert_eq!(
            TelemetryTimelineMetric::GpuUtilPct.direction(),
            ScoreDirection::HigherIsBetter
        );
    }
}
