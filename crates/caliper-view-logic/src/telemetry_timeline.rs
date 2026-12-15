use crate::{BATCH_PALETTE_HEX, LineChartSeries, MultiBatchLineChartModel};
use caliper_core::{BenchmarkBatch, ScoreDirection, SeriesPoint, Subsystem, TelemetrySample};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// Selectable time-series sensor channels from `<batch_id>.tel.jsonl`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TelemetryTimelineMetric {
    CpuTempC,
    CpuClockMhz,
    CpuPowerW,
    GpuTempC,
    GpuPowerW,
}

impl TelemetryTimelineMetric {
    pub const ALL: [Self; 5] = [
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
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::CpuTempC => "CPU Temp",
            Self::CpuClockMhz => "CPU Clock",
            Self::CpuPowerW => "CPU Power",
            Self::GpuTempC => "GPU Temp",
            Self::GpuPowerW => "GPU Power",
        }
    }

    pub fn title(self) -> &'static str {
        match self {
            Self::CpuTempC => "CPU Package Temperature Timeline",
            Self::CpuClockMhz => "CPU Effective / Reported Clock Timeline",
            Self::CpuPowerW => "CPU Package Power Timeline",
            Self::GpuTempC => "GPU Core Temperature Timeline",
            Self::GpuPowerW => "GPU Board Power Timeline",
        }
    }

    pub fn unit_symbol(self) -> &'static str {
        match self {
            Self::CpuTempC | Self::GpuTempC => "°C",
            Self::CpuClockMhz => "MHz",
            Self::CpuPowerW | Self::GpuPowerW => "W",
        }
    }

    pub fn subsystem(self) -> Subsystem {
        match self {
            Self::CpuTempC | Self::CpuClockMhz | Self::CpuPowerW => Subsystem::Cpu,
            Self::GpuTempC | Self::GpuPowerW => Subsystem::Gpu,
        }
    }

    pub fn direction(self) -> ScoreDirection {
        match self {
            Self::CpuClockMhz => ScoreDirection::HigherIsBetter,
            Self::CpuTempC | Self::CpuPowerW | Self::GpuTempC | Self::GpuPowerW => {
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
        }?;
        raw.is_finite().then_some(raw)
    }
}

/// Projects `.tel.jsonl` time-series telemetry streams across multiple batches into a standard
/// `MultiBatchLineChartModel` aligned by relative seconds from each batch's first matching sample.
///
/// Missing sensors or empty streams are skipped without panicking. Palette indices match each
/// batch's position in `streams`.
pub fn build_telemetry_timeline_chart(
    streams: &[(&BenchmarkBatch, &[TelemetrySample])],
    workload_id: Option<&str>,
    metric: TelemetryTimelineMetric,
) -> Option<MultiBatchLineChartModel> {
    let mut series: Vec<LineChartSeries> = Vec::new();
    let mut x_ticks: BTreeMap<i64, String> = BTreeMap::new();

    for (idx, &(batch, samples)) in streams.iter().enumerate() {
        let points = extract_aligned_series(samples, workload_id, metric);
        if points.is_empty() {
            continue;
        }
        for pt in &points {
            let bucket = (pt.x_value * 10.0).round() as i64;
            x_ticks.entry(bucket).or_insert_with(|| pt.x_label.clone());
        }
        let extra_metrics = summarize_timeline_metrics(&points);
        series.push(LineChartSeries {
            batch_id: batch.id.clone(),
            batch_label: batch.label.clone(),
            color_hex: BATCH_PALETTE_HEX[idx % BATCH_PALETTE_HEX.len()],
            points,
            extra_metrics,
        });
    }

    if series.is_empty() {
        return None;
    }

    let x_labels: Vec<String> = x_ticks.into_values().collect();
    let (x_min, x_max, y_min, y_max) = compute_series_bounds(&series);

    let title = match workload_id {
        Some(wid) => format!("{} ({wid})", metric.title()),
        None => metric.title().to_string(),
    };

    Some(MultiBatchLineChartModel {
        workload_id: metric.id().to_string(),
        title,
        subsystem: metric.subsystem(),
        unit_symbol: metric.unit_symbol().to_string(),
        direction: metric.direction(),
        x_labels,
        x_min,
        x_max,
        y_min,
        y_max,
        series,
    })
}

/// Returns the subset of telemetry metrics that have at least one valid sample across `streams`.
pub fn list_available_telemetry_metrics(
    streams: &[(&BenchmarkBatch, &[TelemetrySample])],
    workload_id: Option<&str>,
) -> Vec<TelemetryTimelineMetric> {
    TelemetryTimelineMetric::ALL
        .into_iter()
        .filter(|&metric| {
            streams.iter().any(|(_, samples)| {
                samples
                    .iter()
                    .any(|s| matches_workload(s, workload_id) && metric.extract(s).is_some())
            })
        })
        .collect()
}

fn matches_workload(sample: &TelemetrySample, workload_id: Option<&str>) -> bool {
    match workload_id {
        Some(wid) => sample.workload_id.as_deref() == Some(wid),
        None => true,
    }
}

fn extract_aligned_series(
    samples: &[TelemetrySample],
    workload_id: Option<&str>,
    metric: TelemetryTimelineMetric,
) -> Vec<SeriesPoint> {
    let mut raw: Vec<(u64, f64)> = samples
        .iter()
        .filter(|s| matches_workload(s, workload_id))
        .filter_map(|s| metric.extract(s).map(|v| (s.elapsed_ms, v)))
        .collect();
    if raw.is_empty() {
        return Vec::new();
    }
    raw.sort_by_key(|(ms, _)| *ms);
    let start_ms = raw[0].0;

    // Quantize relative time to 0.5 s buckets so multi-batch streams align cleanly on shared ticks.
    let mut buckets: BTreeMap<i64, (f64, usize)> = BTreeMap::new();
    for (ms, val) in raw {
        let rel_sec = ms.saturating_sub(start_ms) as f64 / 1000.0;
        let half_sec_bucket = (rel_sec * 2.0).round() as i64;
        let entry = buckets.entry(half_sec_bucket).or_insert((0.0, 0));
        entry.0 += val;
        entry.1 += 1;
    }

    buckets
        .into_iter()
        .map(|(bucket, (sum, count))| {
            let sec = bucket as f64 / 2.0;
            SeriesPoint {
                x_label: format_relative_sec(sec),
                x_value: sec,
                y_value: sum / count as f64,
            }
        })
        .collect()
}

fn format_relative_sec(sec: f64) -> String {
    if (sec - sec.round()).abs() < 1e-6 {
        format!("{}s", sec.round() as i64)
    } else {
        format!("{sec:.1}s")
    }
}

fn summarize_timeline_metrics(points: &[SeriesPoint]) -> BTreeMap<String, f64> {
    let mut extra = BTreeMap::new();
    if points.is_empty() {
        return extra;
    }
    let avg = points.iter().map(|p| p.y_value).sum::<f64>() / points.len() as f64;
    let peak = points
        .iter()
        .map(|p| p.y_value)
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
