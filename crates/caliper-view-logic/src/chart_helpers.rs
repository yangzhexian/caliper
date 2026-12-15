use crate::i18n::{Lang, format_points, localize_display_value, tr};
use crate::{
    BATCH_PALETTE_HEX, BarSeriesItem, EfficiencyScatterPoint, MultiBatchLineChartModel, RadarAxis,
    RadarChartModel,
};
use caliper_core::{
    BenchmarkBatch, ComparisonReport, ScoreDirection, Significance, Subsystem,
    compare::relative_delta_percent,
};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;

/// Selector entry for workload-based charts (line curves and efficiency scatter).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkloadOption {
    pub workload_id: String,
    pub title: String,
    pub subsystem: Subsystem,
}

/// Selectable X-axis dimension for the Efficiency Scatter plot.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ScatterXAxis {
    AvgPowerW,
    PeakTempC,
}

impl ScatterXAxis {
    pub fn label(self) -> &'static str {
        match self {
            Self::AvgPowerW => "Avg Power (W)",
            Self::PeakTempC => "Peak Temp (°C)",
        }
    }

    pub fn unit_symbol(self) -> &'static str {
        match self {
            Self::AvgPowerW => "W",
            Self::PeakTempC => "°C",
        }
    }

    pub fn extract(self, point: &EfficiencyScatterPoint) -> Option<f64> {
        match self {
            Self::AvgPowerW => point.avg_power_w,
            Self::PeakTempC => point.peak_temp_c,
        }
    }
}

/// Single key/value row formatted for a chart hover tooltip.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TooltipMetricRow {
    pub label: String,
    pub value: String,
    pub tone: TooltipTone,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TooltipTone {
    Neutral,
    Positive,
    Negative,
    Info,
    Warning,
}

/// Synchronized multi-batch readout at a hovered X-axis tick on a line chart.
#[derive(Debug, Clone, PartialEq)]
pub struct LineHoverEntry {
    pub batch_id: String,
    pub batch_label: String,
    pub color_hex: u32,
    pub y_value: f64,
    pub value_text: String,
    pub delta_text: Option<String>,
    pub delta_tone: TooltipTone,
}

#[derive(Debug, Clone, PartialEq)]
pub struct LineHoverSlice {
    pub x_label: String,
    pub entries: Vec<LineHoverEntry>,
}

/// Summary of the leading batch on a single capability radar axis.
#[derive(Debug, Clone, PartialEq)]
pub struct RadarAxisLeader {
    pub axis_label: String,
    pub leader_label: String,
    pub leader_color_hex: u32,
    pub leader_score: f64,
    pub runner_up_delta_pct: Option<f64>,
}

const CAPABILITY_AXES: [&str; 6] = [
    "CPU Single-Core",
    "CPU Multi-Core",
    "Memory Bandwidth",
    "Memory Latency",
    "GPU Compute",
    "Storage I/O",
];

/// Maps a workload ID to one of the 6 hardware capability radar dimensions.
pub fn classify_capability_dimension(workload_id: &str) -> Option<&'static str> {
    if workload_id.starts_with("cpu.scalar_boost.") {
        Some(CAPABILITY_AXES[0])
    } else if workload_id.starts_with("cpu.fp64_gemm_")
        || workload_id.starts_with("cpu.fft_")
        || workload_id.starts_with("cpu.thread_scaling.")
        || workload_id.starts_with("cpu.compression_mix.")
        || workload_id.starts_with("cpu.thermal_soak.")
    {
        Some(CAPABILITY_AXES[1])
    } else if workload_id.starts_with("mem.stream_triad.")
        || workload_id.starts_with("llm.decode_q4_cpu.")
    {
        Some(CAPABILITY_AXES[2])
    } else if workload_id.starts_with("mem.cache_latency_ladder.")
        || workload_id.starts_with("mem.pointer_chase_latency.")
    {
        Some(CAPABILITY_AXES[3])
    } else if workload_id.starts_with("gpu.") || workload_id.starts_with("llm.decode_q4_gpu.") {
        Some(CAPABILITY_AXES[4])
    } else if workload_id.starts_with("storage.") {
        Some(CAPABILITY_AXES[5])
    } else {
        None
    }
}

/// Projects multi-batch results into a 6-dimension normalized hardware capability radar model.
///
/// Dimensions with no data are gracefully omitted. Each present dimension is normalized to
/// `0.0..=100.0` relative to the highest-scoring batch in that dimension.
pub fn build_capability_radar(report: &ComparisonReport) -> RadarChartModel {
    let batch_count = report.batch_ids.len();
    let mut buckets: [Vec<Vec<f64>>; 6] = std::array::from_fn(|_| vec![Vec::new(); batch_count]);

    for row in &report.rows {
        let Some(axis_name) = classify_capability_dimension(&row.workload_id) else {
            continue;
        };
        let Some(axis_idx) = CAPABILITY_AXES.iter().position(|&name| name == axis_name) else {
            continue;
        };
        for (b_idx, b_id) in report.batch_ids.iter().enumerate() {
            if let Some(entry) = row.entries.iter().find(|e| &e.batch_id == b_id)
                && entry.normalized_score.is_finite()
                && entry.normalized_score > 0.0
            {
                buckets[axis_idx][b_idx].push(entry.normalized_score);
            }
        }
    }

    let mut axes = Vec::new();
    for (axis_idx, per_batch) in buckets.into_iter().enumerate() {
        let has_data = per_batch.iter().any(|scores| !scores.is_empty());
        if !has_data {
            continue;
        }
        let means: Vec<f64> = per_batch
            .iter()
            .map(|scores| {
                if scores.is_empty() {
                    0.0
                } else {
                    scores.iter().sum::<f64>() / scores.len() as f64
                }
            })
            .collect();
        let max_v = means.iter().copied().fold(0.0_f64, f64::max);
        if max_v <= f64::EPSILON {
            continue;
        }
        let batch_values = means
            .into_iter()
            .map(|m| ((m / max_v) * 100.0).clamp(0.0, 100.0))
            .collect();
        axes.push(RadarAxis {
            axis_label: CAPABILITY_AXES[axis_idx].to_string(),
            batch_values,
        });
    }

    RadarChartModel {
        batch_labels: report.batch_labels.clone(),
        batch_colors: (0..batch_count)
            .map(|i| BATCH_PALETTE_HEX[i % BATCH_PALETTE_HEX.len()])
            .collect(),
        axes,
    }
}

/// Summarizes the leading batch for every axis of a radar chart model.
pub fn summarize_radar_leaders(radar: &RadarChartModel) -> Vec<RadarAxisLeader> {
    radar
        .axes
        .iter()
        .filter_map(|axis| {
            let (best_idx, &best_val) = axis
                .batch_values
                .iter()
                .enumerate()
                .max_by(|(_, a), (_, b)| a.total_cmp(b))?;
            let leader_label = radar.batch_labels.get(best_idx)?.clone();
            let leader_color_hex = radar
                .batch_colors
                .get(best_idx)
                .copied()
                .unwrap_or(BATCH_PALETTE_HEX[0]);
            let second_best = axis
                .batch_values
                .iter()
                .enumerate()
                .filter(|(i, _)| *i != best_idx)
                .map(|(_, v)| *v)
                .fold(0.0_f64, f64::max);
            let runner_up_delta_pct = (axis.batch_values.len() >= 2 && second_best > 1e-6)
                .then_some(((best_val - second_best) / second_best) * 100.0);

            Some(RadarAxisLeader {
                axis_label: axis.axis_label.clone(),
                leader_label,
                leader_color_hex,
                leader_score: best_val,
                runner_up_delta_pct,
            })
        })
        .collect()
}

/// Lists all distinct workloads across `batches` that contain finite `series_points`.
pub fn list_curve_workloads(batches: &[BenchmarkBatch]) -> Vec<WorkloadOption> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for batch in batches {
        for res in &batch.results {
            let has_valid_points = res
                .series_points
                .iter()
                .any(|p| p.x_value.is_finite() && p.y_value.is_finite());
            if has_valid_points && seen.insert(res.workload_id.clone()) {
                out.push(WorkloadOption {
                    workload_id: res.workload_id.clone(),
                    title: res.display_name.clone(),
                    subsystem: res.subsystem,
                });
            }
        }
    }
    out
}

/// Lists all distinct workloads across `batches` that contain power or temperature telemetry.
pub fn list_scatter_workloads(batches: &[BenchmarkBatch]) -> Vec<WorkloadOption> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for batch in batches {
        for res in &batch.results {
            let has_telemetry = res.normalized_score.is_finite()
                && (res.avg_power_w().is_some() || res.peak_temp_c().is_some());
            if has_telemetry && seen.insert(res.workload_id.clone()) {
                out.push(WorkloadOption {
                    workload_id: res.workload_id.clone(),
                    title: res.display_name.clone(),
                    subsystem: res.subsystem,
                });
            }
        }
    }
    out
}

/// Aligns all overlaid series at `tick_idx` and computes relative Delta% against `baseline_batch_id`.
pub fn align_line_hover_slice(
    model: &MultiBatchLineChartModel,
    tick_idx: usize,
    baseline_batch_id: Option<&str>,
    lang: Lang,
) -> Option<LineHoverSlice> {
    let x_label = model.x_labels.get(tick_idx)?.clone();
    let baseline_idx = baseline_batch_id
        .and_then(|bid| model.series.iter().position(|s| s.batch_id == bid))
        .unwrap_or(0);
    let base_y = model
        .series
        .get(baseline_idx)
        .and_then(|s| s.points.iter().find(|p| p.x_label == x_label))
        .map(|p| p.y_value);

    let mut entries = Vec::new();
    for (idx, series) in model.series.iter().enumerate() {
        let Some(pt) = series.points.iter().find(|p| p.x_label == x_label) else {
            continue;
        };
        let (delta_text, delta_tone) = if idx == baseline_idx {
            (Some(tr(lang, "Base").to_string()), TooltipTone::Info)
        } else if let Some(by) = base_y {
            let d = relative_delta_percent(by, pt.y_value, model.direction);
            let tone = if d > 0.5 {
                TooltipTone::Positive
            } else if d < -0.5 {
                TooltipTone::Negative
            } else {
                TooltipTone::Neutral
            };
            (Some(format!("{d:+.1}%")), tone)
        } else {
            (None, TooltipTone::Neutral)
        };

        entries.push(LineHoverEntry {
            batch_id: series.batch_id.clone(),
            batch_label: series.batch_label.clone(),
            color_hex: series.color_hex,
            y_value: pt.y_value,
            value_text: format_chart_value(pt.y_value, &model.unit_symbol),
            delta_text,
            delta_tone,
        });
    }

    if entries.is_empty() {
        None
    } else {
        Some(LineHoverSlice { x_label, entries })
    }
}

/// Formats complete hover tooltip rows for a grouped bar item (labels localized, points rounded).
pub fn format_bar_tooltip_rows(bar: &BarSeriesItem, lang: Lang) -> Vec<TooltipMetricRow> {
    let is_baseline = bar.significance == Significance::Baseline;
    let delta_tone = match bar.significance {
        Significance::Baseline => TooltipTone::Info,
        Significance::Improved => TooltipTone::Positive,
        Significance::Regressed => TooltipTone::Negative,
        Significance::WithinNoise => TooltipTone::Neutral,
    };
    let delta_value = match bar.significance {
        Significance::Baseline => tr(lang, "Baseline").to_string(),
        _ if bar.delta_label == "—" => "—".to_string(),
        _ => format!("{:+.2}%", bar.delta_percent),
    };

    let mut rows = vec![
        TooltipMetricRow {
            label: tr(lang, "Raw Value").into(),
            value: localize_display_value(lang, &bar.display_value),
            tone: TooltipTone::Neutral,
        },
        TooltipMetricRow {
            label: tr(lang, "Score").into(),
            value: format_points(lang, bar.normalized_score),
            tone: TooltipTone::Neutral,
        },
        TooltipMetricRow {
            label: tr(lang, "Delta vs Baseline").into(),
            value: delta_value,
            tone: delta_tone,
        },
        TooltipMetricRow {
            label: tr(lang, "CV").into(),
            value: format!("{:.2}%", bar.cv_percent),
            tone: if bar.cv_percent > 2.5 {
                TooltipTone::Warning
            } else {
                TooltipTone::Neutral
            },
        },
    ];

    if let Some(ppw) = bar.perf_per_watt {
        let (val, tone) = if !is_baseline && let Some(delta) = bar.perf_per_watt_delta_percent {
            let t = if delta > 0.5 {
                TooltipTone::Positive
            } else if delta < -0.5 {
                TooltipTone::Negative
            } else {
                TooltipTone::Neutral
            };
            (format!("{ppw:.2} {}/W ({delta:+.1}%)", tr(lang, "pts")), t)
        } else {
            (
                format!("{ppw:.2} {}/W", tr(lang, "pts")),
                TooltipTone::Neutral,
            )
        };
        rows.push(TooltipMetricRow {
            label: tr(lang, "Perf / Watt").into(),
            value: val,
            tone,
        });
    }

    if let Some(watts) = bar.avg_power_w {
        rows.push(TooltipMetricRow {
            label: tr(lang, "Avg Power").into(),
            value: format!("{watts:.1} W"),
            tone: TooltipTone::Neutral,
        });
    }

    if let Some(temp) = bar.peak_temp_c {
        let (val, tone) = if !is_baseline && let Some(dt) = bar.peak_temp_delta_c {
            let t = if dt < -0.5 {
                TooltipTone::Positive
            } else if dt > 0.5 {
                TooltipTone::Negative
            } else {
                TooltipTone::Neutral
            };
            (format!("{temp:.1} °C ({dt:+.1} °C)"), t)
        } else {
            (format!("{temp:.1} °C"), TooltipTone::Neutral)
        };
        rows.push(TooltipMetricRow {
            label: tr(lang, "Peak Temp").into(),
            value: val,
            tone,
        });
    }

    if let Some(ccd) = bar.ccd_temp_delta_c {
        rows.push(TooltipMetricRow {
            label: tr(lang, "CCD Delta").into(),
            value: format!("{ccd:.1} °C"),
            tone: if ccd > 6.0 {
                TooltipTone::Warning
            } else {
                TooltipTone::Neutral
            },
        });
    }

    if bar.clock_stretching_suspect {
        rows.push(TooltipMetricRow {
            label: tr(lang, "Clock Health").into(),
            value: tr(lang, "Clock stretching suspected").into(),
            tone: TooltipTone::Warning,
        });
    }

    rows
}

/// Formats complete hover tooltip rows for an efficiency scatter point.
pub fn format_scatter_tooltip_rows(
    point: &EfficiencyScatterPoint,
    lang: Lang,
) -> Vec<TooltipMetricRow> {
    let mut rows = vec![
        TooltipMetricRow {
            label: tr(lang, "Raw Value").into(),
            value: localize_display_value(lang, &point.display_value),
            tone: TooltipTone::Neutral,
        },
        TooltipMetricRow {
            label: tr(lang, "Score").into(),
            value: format_points(lang, point.normalized_score),
            tone: TooltipTone::Info,
        },
    ];
    if let Some(ppw) = point.perf_per_watt {
        rows.push(TooltipMetricRow {
            label: tr(lang, "Perf / Watt").into(),
            value: format!("{ppw:.2} {}/W", tr(lang, "pts")),
            tone: TooltipTone::Positive,
        });
    }
    if let Some(watts) = point.avg_power_w {
        rows.push(TooltipMetricRow {
            label: tr(lang, "Avg Power").into(),
            value: format!("{watts:.1} W"),
            tone: TooltipTone::Neutral,
        });
    }
    if let Some(temp) = point.peak_temp_c {
        rows.push(TooltipMetricRow {
            label: tr(lang, "Peak Temp").into(),
            value: format!("{temp:.1} °C"),
            tone: TooltipTone::Neutral,
        });
    }
    if let Some(ccd) = point.ccd_temp_delta_c {
        rows.push(TooltipMetricRow {
            label: tr(lang, "CCD Delta").into(),
            value: format!("{ccd:.1} °C"),
            tone: TooltipTone::Neutral,
        });
    }
    rows
}

/// Formats a numeric chart value with its unit symbol cleanly for axes and tooltips.
pub fn format_chart_value(value: f64, unit_symbol: &str) -> String {
    let formatted = if unit_symbol == "MHz" || unit_symbol == "IOPS" || value.abs() >= 1000.0 {
        format!("{value:.0}")
    } else if unit_symbol == "ns" && value.abs() < 20.0 {
        format!("{value:.2}")
    } else {
        format!("{value:.1}")
    };
    if unit_symbol.is_empty() {
        formatted
    } else {
        format!("{formatted} {unit_symbol}")
    }
}

/// Formats a compact numeric tick label for Y/X plot axes.
pub fn format_axis_tick(value: f64) -> String {
    let abs = value.abs();
    if abs >= 100_000.0 {
        format!("{:.0}k", value / 1000.0)
    } else if abs >= 10_000.0 {
        format!("{:.1}k", value / 1000.0)
    } else if abs >= 100.0 || (value - value.round()).abs() < 0.05 {
        format!("{value:.0}")
    } else if abs >= 10.0 {
        format!("{value:.1}")
    } else {
        format!("{value:.2}")
    }
}

/// Helper for computing padded finite linear bounds `[min, max]` for charts so single-point or
/// flat series never collapse to a zero-width domain.
pub fn padded_linear_domain(
    min_v: f64,
    max_v: f64,
    pad_fraction: f64,
    clamp_zero: bool,
) -> (f64, f64) {
    let span = (max_v - min_v).abs();
    let pad = if span > 1e-6 {
        span * pad_fraction
    } else {
        (max_v.abs() * 0.1).max(1.0)
    };
    let mut lo = min_v - pad;
    if clamp_zero && min_v >= 0.0 {
        lo = lo.max(0.0);
    }
    let hi = max_v + pad;
    (lo, hi)
}

/// Helper for formatting a signed score delta direction-agnostically.
pub fn direction_hint(direction: ScoreDirection) -> &'static str {
    match direction {
        ScoreDirection::HigherIsBetter => "Higher is better",
        ScoreDirection::LowerIsBetter => "Lower is better",
    }
}
