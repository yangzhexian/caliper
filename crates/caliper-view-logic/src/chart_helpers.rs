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

    if let Some(st) = bar.steady_temp_c {
        let (val, tone) = if !is_baseline && let Some(dt) = bar.steady_temp_delta_c {
            let t = if dt < -0.5 {
                TooltipTone::Positive
            } else if dt > 0.5 {
                TooltipTone::Negative
            } else {
                TooltipTone::Neutral
            };
            (format!("{st:.1} °C ({dt:+.1} °C)"), t)
        } else {
            (format!("{st:.1} °C"), TooltipTone::Neutral)
        };
        rows.push(TooltipMetricRow {
            label: tr(lang, "Steady Temp (final 1/3)").into(),
            value: val,
            tone,
        });
    }

    if let Some(sp) = bar.steady_power_w {
        let val = if !is_baseline && let Some(dp) = bar.steady_power_delta_w {
            format!("{sp:.1} W ({dp:+.1} W)")
        } else {
            format!("{sp:.1} W")
        };
        rows.push(TooltipMetricRow {
            label: tr(lang, "Steady Power (final 1/3)").into(),
            value: val,
            tone: TooltipTone::Neutral,
        });
    }

    if let Some(sc) = bar.steady_effective_clock_mhz {
        let (val, tone) = if !is_baseline && let Some(dc) = bar.steady_effective_clock_delta_mhz {
            let t = if dc > 15.0 {
                TooltipTone::Positive
            } else if dc < -15.0 {
                TooltipTone::Negative
            } else {
                TooltipTone::Neutral
            };
            (format!("{sc:.0} MHz ({dc:+.0} MHz)"), t)
        } else {
            (format!("{sc:.0} MHz"), TooltipTone::Neutral)
        };
        rows.push(TooltipMetricRow {
            label: tr(lang, "Steady Eff. Clock (final 1/3)").into(),
            value: val,
            tone,
        });
    }

    if let Some(tti) = bar.thermal_throttle_index_pct {
        let (val, tone) = if !is_baseline && let Some(dt) = bar.thermal_throttle_index_delta_pct {
            let t = if dt < -0.5 {
                TooltipTone::Positive
            } else if dt > 0.5 {
                TooltipTone::Negative
            } else {
                TooltipTone::Neutral
            };
            (format!("{tti:.2}% ({dt:+.2}%)"), t)
        } else {
            (
                format!("{tti:.2}%"),
                if tti >= 5.0 {
                    TooltipTone::Warning
                } else {
                    TooltipTone::Neutral
                },
            )
        };
        rows.push(TooltipMetricRow {
            label: tr(lang, "Throughput Decay (TTI)").into(),
            value: val,
            tone,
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

/// Builds an O(1)-indexed dense matrix `[series_idx][tick_idx] -> Option<f64>` once per line chart
/// model so painting and hover scrubbing never allocate maps or scan `series.points` per frame.
pub fn build_dense_series_grid(model: &MultiBatchLineChartModel) -> Vec<Vec<Option<f64>>> {
    let x_len = model.x_labels.len();
    let label_index: std::collections::HashMap<&str, usize> = model
        .x_labels
        .iter()
        .enumerate()
        .map(|(i, l)| (l.as_str(), i))
        .collect();
    model
        .series
        .iter()
        .map(|series| {
            let mut row = vec![None; x_len];
            for pt in &series.points {
                if let Some(&idx) = label_index.get(pt.x_label.as_str())
                    && pt.y_value.is_finite()
                {
                    row[idx] = Some(pt.y_value);
                }
            }
            row
        })
        .collect()
}

/// Fast O(S) multi-batch hover readout using a precomputed dense grid from [`build_dense_series_grid`].
///
/// `baseline_batch_id = None` (series are sensors or metrics rather than batches) shows plain
/// values without cross-series deltas.
pub fn align_line_hover_slice_dense(
    model: &MultiBatchLineChartModel,
    dense_ys: &[Vec<Option<f64>>],
    tick_idx: usize,
    baseline_batch_id: Option<&str>,
    lang: Lang,
) -> Option<LineHoverSlice> {
    let x_label = model.x_labels.get(tick_idx)?.clone();
    let baseline_idx = baseline_batch_id.map(|bid| {
        model
            .series
            .iter()
            .position(|s| s.batch_id == bid)
            .unwrap_or(0)
    });
    let base_y = baseline_idx
        .and_then(|bi| dense_ys.get(bi))
        .and_then(|row| row.get(tick_idx).copied().flatten());

    let mut entries = Vec::with_capacity(model.series.len());
    for (idx, series) in model.series.iter().enumerate() {
        let Some(y_val) = dense_ys
            .get(idx)
            .and_then(|row| row.get(tick_idx).copied().flatten())
        else {
            continue;
        };
        let is_signed_pct_trend = baseline_idx.is_none()
            && model.workload_id == "trend.scores"
            && model.unit_symbol == "%";
        let (value_text, delta_text, delta_tone) = if is_signed_pct_trend {
            let tone = if y_val > 0.5 {
                TooltipTone::Positive
            } else if y_val < -0.5 {
                TooltipTone::Negative
            } else {
                TooltipTone::Neutral
            };
            (crate::format_delta_pct(y_val), None, tone)
        } else if baseline_idx == Some(idx) {
            (
                format_chart_value(y_val, &model.unit_symbol),
                Some(tr(lang, "Base").to_string()),
                TooltipTone::Info,
            )
        } else if let Some(by) = base_y {
            let d = relative_delta_percent(by, y_val, model.direction);
            let tone = if d > 0.5 {
                TooltipTone::Positive
            } else if d < -0.5 {
                TooltipTone::Negative
            } else {
                TooltipTone::Neutral
            };
            (
                format_chart_value(y_val, &model.unit_symbol),
                Some(format!("{d:+.1}%")),
                tone,
            )
        } else {
            (
                format_chart_value(y_val, &model.unit_symbol),
                None,
                TooltipTone::Neutral,
            )
        };

        entries.push(LineHoverEntry {
            batch_id: series.batch_id.clone(),
            batch_label: series.batch_label.clone(),
            color_hex: series.color_hex,
            y_value: y_val,
            value_text,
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

/// One cubic Bezier segment `(p0 -> c1 -> c2 -> p1)` produced by Fritsch-Carlson monotone
/// cubic Hermite interpolation (strictly preserves monotonicity without overshoot).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CubicSegment {
    pub p0: (f32, f32),
    pub c1: (f32, f32),
    pub c2: (f32, f32),
    pub p1: (f32, f32),
}

/// Computes Fritsch-Carlson monotone cubic Bezier segments through `(x, y)` points sorted by `x`.
///
/// Guarantees zero overshoot on sharp step loads (e.g. 0% -> 100% CPU utilization or thermal ramps).
pub fn monotone_cubic_segments(points: &[(f32, f32)]) -> Vec<CubicSegment> {
    let n = points.len();
    if n < 2 {
        return Vec::new();
    }
    let mut dx = Vec::with_capacity(n - 1);
    let mut secant = Vec::with_capacity(n - 1);
    for i in 0..(n - 1) {
        let d = (points[i + 1].0 - points[i].0).max(1e-4);
        dx.push(d);
        secant.push((points[i + 1].1 - points[i].1) / d);
    }

    let mut m = vec![0.0_f32; n];
    m[0] = secant[0];
    m[n - 1] = secant[n - 2];
    for i in 1..(n - 1) {
        if secant[i - 1] * secant[i] <= 0.0 {
            m[i] = 0.0;
        } else {
            let w1 = 2.0 * dx[i] + dx[i - 1];
            let w2 = dx[i] + 2.0 * dx[i - 1];
            m[i] = (w1 + w2) / (w1 / secant[i - 1] + w2 / secant[i]);
        }
    }

    // Fritsch-Carlson radius-3 clamping prevents local extrema overshoot.
    for i in 0..(n - 1) {
        if secant[i].abs() < 1e-6 {
            m[i] = 0.0;
            m[i + 1] = 0.0;
        } else {
            let a = m[i] / secant[i];
            let b = m[i + 1] / secant[i];
            let mag2 = a * a + b * b;
            if mag2 > 9.0 {
                let scale = 3.0 / mag2.sqrt();
                m[i] = scale * a * secant[i];
                m[i + 1] = scale * b * secant[i];
            }
        }
    }

    let mut segs = Vec::with_capacity(n - 1);
    for i in 0..(n - 1) {
        let p0 = points[i];
        let p1 = points[i + 1];
        let step = dx[i] / 3.0;
        segs.push(CubicSegment {
            p0,
            c1: (p0.0 + step, p0.1 + m[i] * step),
            c2: (p1.0 - step, p1.1 - m[i + 1] * step),
            p1,
        });
    }
    segs
}

/// Evaluates the monotone cubic curve at pixel `x` for continuous curve-riding hover dots.
pub fn eval_monotone_cubic(segs: &[CubicSegment], x: f32) -> Option<f32> {
    let first = segs.first()?;
    let last = segs.last()?;
    if x < first.p0.0 - 0.5 || x > last.p1.0 + 0.5 {
        return None;
    }
    let idx = segs
        .binary_search_by(|s| {
            if x < s.p0.0 {
                std::cmp::Ordering::Greater
            } else if x > s.p1.0 {
                std::cmp::Ordering::Less
            } else {
                std::cmp::Ordering::Equal
            }
        })
        .unwrap_or_else(|i| i.min(segs.len() - 1));
    let s = &segs[idx];
    let span = (s.p1.0 - s.p0.0).max(1e-4);
    let t = ((x - s.p0.0) / span).clamp(0.0, 1.0);
    let u = 1.0 - t;
    // Uniform-x cubic Bezier parameter t == (x - x0) / (x1 - x0) because c1.x = x0 + dx/3, c2.x = x1 - dx/3.
    let y = u * u * u * s.p0.1
        + 3.0 * u * u * t * s.c1.1
        + 3.0 * u * t * t * s.c2.1
        + t * t * t * s.p1.1;
    Some(y)
}

/// Horizontal text alignment chosen for a scatter point label.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScatterLabelAlign {
    Left,
    Center,
    Right,
}

/// Non-overlapping screen-space placement for a scatter chart point label.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ScatterLabelPlacement {
    pub x: f32,
    pub y: f32,
    pub align: ScatterLabelAlign,
}

/// Greedy 2D label placement for scatter points `(px_x, px_y, approx_label_w)` inside
/// `(left, right, top, bottom)`. Avoids overlapping neighboring labels and dots.
pub fn place_scatter_labels(
    points: &[(f32, f32, f32)],
    plot_bounds: (f32, f32, f32, f32),
) -> Vec<ScatterLabelPlacement> {
    const LABEL_H: f32 = 14.0;
    const DOT_R: f32 = 9.0;
    let (left, right, top, bottom) = plot_bounds;

    let mut occupied: Vec<(f32, f32, f32, f32)> = points
        .iter()
        .map(|&(x, y, _)| (x - DOT_R, y - DOT_R, x + DOT_R, y + DOT_R))
        .collect();
    // Reserve top-left sweet-spot label area so point labels don't collide with it.
    occupied.push((left + 4.0, top + 2.0, left + 96.0, top + 22.0));

    let overlap_area = |a: (f32, f32, f32, f32), b: (f32, f32, f32, f32)| -> f32 {
        let ox = (a.2.min(b.2) - a.0.max(b.0)).max(0.0);
        let oy = (a.3.min(b.3) - a.1.max(b.1)).max(0.0);
        ox * oy
    };

    let mut placements = Vec::with_capacity(points.len());
    for &(px_x, px_y, label_w) in points {
        let w = label_w.max(24.0);
        let candidates = [
            // Right of dot
            (
                ScatterLabelPlacement {
                    x: px_x + 11.0,
                    y: px_y - 6.0,
                    align: ScatterLabelAlign::Left,
                },
                (px_x + 11.0, px_y - 7.0, px_x + 11.0 + w, px_y + 7.0),
            ),
            // Left of dot
            (
                ScatterLabelPlacement {
                    x: px_x - 11.0,
                    y: px_y - 6.0,
                    align: ScatterLabelAlign::Right,
                },
                (px_x - 11.0 - w, px_y - 7.0, px_x - 11.0, px_y + 7.0),
            ),
            // Above dot
            (
                ScatterLabelPlacement {
                    x: px_x,
                    y: px_y - 21.0,
                    align: ScatterLabelAlign::Center,
                },
                (
                    px_x - w * 0.5,
                    px_y - 22.0,
                    px_x + w * 0.5,
                    px_y - 22.0 + LABEL_H,
                ),
            ),
            // Below dot
            (
                ScatterLabelPlacement {
                    x: px_x,
                    y: px_y + 11.0,
                    align: ScatterLabelAlign::Center,
                },
                (
                    px_x - w * 0.5,
                    px_y + 10.0,
                    px_x + w * 0.5,
                    px_y + 10.0 + LABEL_H,
                ),
            ),
        ];

        let mut best_idx = 0usize;
        let mut best_cost = f32::INFINITY;
        for (i, &(_, rect)) in candidates.iter().enumerate() {
            let out_pen = ((left - rect.0).max(0.0)
                + (rect.2 - right).max(0.0)
                + (top - rect.1).max(0.0)
                + (rect.3 - bottom).max(0.0))
                * 500.0;
            let ov_pen: f32 = occupied.iter().map(|&occ| overlap_area(rect, occ)).sum();
            let cost = out_pen + ov_pen + (i as f32) * 0.01;
            if cost < best_cost {
                best_cost = cost;
                best_idx = i;
            }
        }
        let (chosen, chosen_rect) = candidates[best_idx];
        occupied.push(chosen_rect);
        placements.push(chosen);
    }
    placements
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn monotone_cubic_never_overshoots_sharp_step_changes() {
        let pts = [
            (0.0_f32, 0.0),
            (10.0, 0.0),
            (20.0, 100.0),
            (30.0, 100.0),
            (40.0, 40.0),
        ];
        let segs = monotone_cubic_segments(&pts);
        assert_eq!(segs.len(), 4);
        for x_step in 0..=400 {
            let x = x_step as f32 * 0.1;
            let y = eval_monotone_cubic(&segs, x).expect("evaluated");
            assert!((-1e-3..=100.001).contains(&y), "overshoot at x={x}: y={y}");
        }
        // Flat plateaus remain strictly flat.
        assert!((eval_monotone_cubic(&segs, 5.0).unwrap() - 0.0).abs() < 1e-4);
        assert!((eval_monotone_cubic(&segs, 25.0).unwrap() - 100.0).abs() < 1e-4);
    }

    #[test]
    fn scatter_label_placer_separates_clustered_points() {
        let pts = [(200.0, 140.0, 80.0), (206.0, 142.0, 80.0)];
        let placed = place_scatter_labels(&pts, (50.0, 500.0, 20.0, 300.0));
        assert_eq!(placed.len(), 2);
        // Clustered pair: left point puts label on the left (Right-aligned) so it avoids the
        // right neighbor's dot, and right point puts label on the right (Left-aligned).
        assert_ne!(placed[0].align, placed[1].align);
        assert_eq!(placed[0].align, ScatterLabelAlign::Right);
        assert_eq!(placed[1].align, ScatterLabelAlign::Left);
    }
}
