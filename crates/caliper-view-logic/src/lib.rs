pub mod batches;
pub mod chart_helpers;
pub mod compare_views;
pub mod dashboard;
pub mod export;
pub mod i18n;
pub mod layout;
pub mod live_stream;
pub mod presets;
pub mod runtime;
pub mod sample_data;
pub mod telemetry_timeline;
pub mod thermal;

pub use batches::{
    BatchFilterQuery, DiffSeverity, HardwareDiffRow, HardwareDiffSummary, batch_scenario_caption,
    batch_scenario_key, build_hardware_diff_rows, collect_scenario_filter_options,
    collect_unique_tags, filter_batches, pick_quick_compare_baseline,
    summarize_batch_telemetry_badge,
};
pub use compare_views::{
    BatchTelemetryOverview, CompactCell, CompactComparisonModel, CompactRow, CompareMetric,
    DeltaTone, TrendKind, build_compact_comparison, build_comparison_trend_chart,
    format_compact_number, format_delta_pct, summarize_batch_overview,
};
pub use dashboard::{
    DEFAULT_LIVE_INTERVAL_MS, DashboardProgress, DashboardState, LIVE_BUFFER_CAPACITY,
    LIVE_RECENT_CAPACITY, LivePoint, LiveReading, LiveTelemetryBuffer, build_live_dimension_chart,
    component_seen, compute_dashboard_progress, describe_run_profile, describe_run_strategy,
    describe_stress_run, describe_stress_run_with_intensity, format_live_value,
    live_buffer_from_stream, live_readings, parse_rounds_input, parse_stress_minutes_input,
    stabilized_dimension_domain, stress_test_title, stress_test_title_with_intensity,
};
pub use live_stream::{
    LIVE_DOMAIN_EASE_MS, LIVE_STREAM_GAP_MS, LIVE_STREAM_LAG_MS, LIVE_STREAM_SPAN_MS,
    StreamDomainAnimator, ease_out_cubic, eased_domain, smooth_stream_points, split_stream_runs,
    stream_display_end, stream_is_moving, stream_time_ticks, stream_value_at, stream_value_ticks,
    stream_window_slice,
};
pub use thermal::{
    STEADY_CLOCK_NOISE_MHZ, STEADY_TTI_NOISE_PCT, THERMAL_NOISE_C, ThermalCell,
    ThermalComparisonModel, ThermalComponentRow, ThermalSource, build_thermal_comparison,
    build_thermal_comparison_preparsed, missing_sensor_hint,
};

pub use chart_helpers::{
    CubicSegment, LineHoverEntry, LineHoverSlice, RadarAxisLeader, ScatterLabelAlign,
    ScatterLabelPlacement, ScatterXAxis, TooltipMetricRow, TooltipTone, WorkloadOption,
    align_line_hover_slice, align_line_hover_slice_dense, build_capability_radar,
    build_dense_series_grid, classify_capability_dimension, direction_hint, eval_monotone_cubic,
    format_axis_tick, format_bar_tooltip_rows, format_chart_value, format_scatter_tooltip_rows,
    list_curve_workloads, list_scatter_workloads, monotone_cubic_segments, padded_linear_domain,
    place_scatter_labels, summarize_radar_leaders,
};
pub use export::{
    BaselineTransparencyInfo, ChartArtifact, ComparisonWarningSummary, ExportError,
    ExportThemePreference, ExportWriteSummary, ExportedFile, ReportBundle, ReportFormat,
    ReportInput, ReportOptions, ReportTheme, batch_display_scenario, classify_comparison_warnings,
    current_export_timestamp_utc, default_export_target, export_bundle, export_csv, export_format,
    export_html, export_markdown, export_svg_charts, format_batch_meta_tooltip,
    format_export_byte_size, format_export_timestamp_utc, summarize_comparison_baseline,
    write_report_bundle_atomic,
};
#[cfg(feature = "png-export")]
pub use export::{export_png_charts, png_dimensions, render_svg_to_png};
pub use i18n::{
    Lang, format_points, format_points_number, hardware_field_name, hardware_value,
    has_zh_translation, language_native_name, localize_display_value, scenario_description,
    scenario_title, subsystem_name, tr, trf, trf_owned, unit_label, workload_name,
};
pub use layout::{
    DRAWER_WIDTH, RadarLayout, SIDEBAR_WIDTH, TITLE_BAR_HEIGHT, compute_plot_height,
    compute_radar_layout, page_content_width,
};
pub use presets::{
    ActiveWorkloadEntry, PRESET_MAX_COOLDOWN_MS, PRESET_MAX_ITERATIONS, PRESET_MAX_SOAK_SECS,
    PRESET_MIN_ITERATIONS, PRESET_TEMPLATE_SCENARIOS, PresetFormInput, PresetValidationError,
    THERMAL_SOAK_WORKLOAD_ID, active_workload_catalog, compute_normalized_weight_shares,
    equalize_preset_weights, format_preset_subtitle, infer_template_scenario,
    infer_workload_subsystem, normalized_weight_percent_for, preset_contains_thermal_soak,
    preset_editor_subsystems, step_editable_weight, template_from_builtin_scenario,
    unique_clone_preset_name, validate_and_build_preset, weights_to_editable_points,
};
pub use runtime::{
    RunProgressView, compute_run_progress, format_compact_telemetry, format_compact_telemetry_bar,
    format_tags, normalize_optional_setting, parse_cooldown_ms, parse_tags, resolve_batch_label,
};
pub use sample_data::{sample_comparison_report, sample_telemetry_streams, sample_tuning_batches};
pub use telemetry_timeline::{
    MAX_TIMELINE_POINTS, SensorComponent, TelemetryDimension, TelemetryTimelineMetric,
    TimedTelemetrySample, bridge_short_gaps, build_telemetry_timeline_chart,
    build_telemetry_timeline_chart_preparsed, extract_relative_points,
    extract_relative_points_preparsed, format_clock_secs, format_timeline_label,
    list_available_telemetry_metrics, metric_available, metric_available_preparsed,
    preparse_telemetry_stream, sample_unix_ms, smooth_display_values, timeline_bucket_secs,
};

use caliper_core::{
    BenchmarkBatch, ComparisonReport, MetricUnit, ScoreDirection, SeriesPoint, Significance,
    Subsystem,
};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// Palette colors (hex RGB) for up to 6 overlaid batches, color-blind friendly.
pub const BATCH_PALETTE_HEX: [u32; 6] = [
    0x3B82F6, // Blue (Baseline)
    0x10B981, // Emerald
    0xF59E0B, // Amber
    0xEC4899, // Pink
    0x8B5CF6, // Violet
    0x06B6D4, // Cyan
];

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BarSeriesItem {
    pub batch_id: String,
    pub batch_label: String,
    pub color_hex: u32,
    pub raw_value: f64,
    pub display_value: String,
    #[serde(default)]
    pub normalized_score: f64,
    #[serde(default)]
    pub cv_percent: f64,
    #[serde(default)]
    pub delta_percent: f64,
    /// Relative bar length in `0.0..=1.0` where max score in this row = 1.0.
    pub fill_ratio: f64,
    pub delta_label: String,
    pub significance: Significance,
    #[serde(default)]
    pub perf_per_watt: Option<f64>,
    #[serde(default)]
    pub perf_per_watt_delta_percent: Option<f64>,
    #[serde(default)]
    pub avg_power_w: Option<f64>,
    #[serde(default)]
    pub peak_temp_c: Option<f64>,
    #[serde(default)]
    pub peak_temp_delta_c: Option<f64>,
    #[serde(default)]
    pub ccd_temp_delta_c: Option<f64>,
    #[serde(default)]
    pub clock_stretching_suspect: bool,
    #[serde(default)]
    pub steady_temp_c: Option<f64>,
    #[serde(default)]
    pub steady_temp_delta_c: Option<f64>,
    #[serde(default)]
    pub steady_power_w: Option<f64>,
    #[serde(default)]
    pub steady_power_delta_w: Option<f64>,
    #[serde(default)]
    pub steady_effective_clock_mhz: Option<f64>,
    #[serde(default)]
    pub steady_effective_clock_delta_mhz: Option<f64>,
    #[serde(default)]
    pub thermal_throttle_index_pct: Option<f64>,
    #[serde(default)]
    pub thermal_throttle_index_delta_pct: Option<f64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GroupedBarRow {
    pub workload_id: String,
    pub title: String,
    pub subsystem: Subsystem,
    pub unit_symbol: String,
    pub direction: ScoreDirection,
    pub bars: Vec<BarSeriesItem>,
    /// `false` when the current baseline batch lacks this workload (deltas are unavailable but
    /// the row is still rendered so the layout stays anchored when switching baselines).
    #[serde(default = "default_true")]
    pub baseline_present: bool,
}

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GroupedBarChartModel {
    pub baseline_label: String,
    pub rows: Vec<GroupedBarRow>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RadarAxis {
    pub axis_label: String,
    /// Value per batch in `0.0..=100.0` (100 = best batch on this axis).
    pub batch_values: Vec<f64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RadarChartModel {
    pub batch_labels: Vec<String>,
    pub batch_colors: Vec<u32>,
    pub axes: Vec<RadarAxis>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LineChartSeries {
    pub batch_id: String,
    pub batch_label: String,
    pub color_hex: u32,
    pub points: Vec<SeriesPoint>,
    pub extra_metrics: BTreeMap<String, f64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MultiBatchLineChartModel {
    pub workload_id: String,
    pub title: String,
    pub subsystem: Subsystem,
    pub unit_symbol: String,
    pub direction: ScoreDirection,
    pub x_labels: Vec<String>,
    pub x_min: f64,
    pub x_max: f64,
    pub y_min: f64,
    pub y_max: f64,
    pub series: Vec<LineChartSeries>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EfficiencyScatterPoint {
    pub batch_id: String,
    pub batch_label: String,
    pub color_hex: u32,
    pub raw_value: f64,
    pub display_value: String,
    pub normalized_score: f64,
    pub avg_power_w: Option<f64>,
    pub peak_temp_c: Option<f64>,
    pub perf_per_watt: Option<f64>,
    pub ccd_temp_delta_c: Option<f64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EfficiencyScatterModel {
    pub workload_id: String,
    pub title: String,
    pub subsystem: Subsystem,
    pub unit_symbol: String,
    pub direction: ScoreDirection,
    pub power_min_w: Option<f64>,
    pub power_max_w: Option<f64>,
    pub temp_min_c: Option<f64>,
    pub temp_max_c: Option<f64>,
    pub score_min: f64,
    pub score_max: f64,
    pub points: Vec<EfficiencyScatterPoint>,
}

pub fn build_grouped_bar_chart(report: &ComparisonReport) -> GroupedBarChartModel {
    let rows = report
        .rows
        .iter()
        .map(|row| report_row_to_bar_row(report, row))
        .collect();

    GroupedBarChartModel {
        baseline_label: report.baseline_label.clone(),
        rows,
    }
}

/// Palette color for a batch, keyed by its position in the comparison batch list so a batch keeps
/// the same color in every chart regardless of which batches contain a given workload.
pub fn batch_color_for(batch_ids: &[String], batch_id: &str) -> u32 {
    let idx = batch_ids.iter().position(|id| id == batch_id).unwrap_or(0);
    BATCH_PALETTE_HEX[idx % BATCH_PALETTE_HEX.len()]
}

fn report_row_to_bar_row(
    report: &ComparisonReport,
    row: &caliper_core::WorkloadComparisonRow,
) -> GroupedBarRow {
    let max_score = row
        .entries
        .iter()
        .map(|e| e.normalized_score)
        .fold(0.0_f64, f64::max)
        .max(1e-9);

    let bars = row
        .entries
        .iter()
        .map(|e| {
            let delta_label = match e.significance {
                Significance::Baseline => "BASE".to_string(),
                _ => format!("{:+.2}%", e.delta_percent),
            };
            BarSeriesItem {
                batch_id: e.batch_id.clone(),
                batch_label: e.batch_label.clone(),
                color_hex: batch_color_for(&report.batch_ids, &e.batch_id),
                raw_value: e.value,
                display_value: format_metric(e.value, row.unit),
                normalized_score: e.normalized_score,
                cv_percent: e.cv_percent,
                delta_percent: e.delta_percent,
                fill_ratio: (e.normalized_score / max_score).clamp(0.02, 1.0),
                delta_label,
                significance: e.significance,
                perf_per_watt: e.perf_per_watt,
                perf_per_watt_delta_percent: e.perf_per_watt_delta_percent,
                avg_power_w: e.avg_power_w,
                peak_temp_c: e.peak_temp_c,
                peak_temp_delta_c: e.peak_temp_delta_c,
                ccd_temp_delta_c: e.ccd_temp_delta_c,
                clock_stretching_suspect: e.clock_stretching_suspect,
                steady_temp_c: e.steady_temp_c,
                steady_temp_delta_c: e.steady_temp_delta_c,
                steady_power_w: e.steady_power_w,
                steady_power_delta_w: e.steady_power_delta_w,
                steady_effective_clock_mhz: e.steady_effective_clock_mhz,
                steady_effective_clock_delta_mhz: e.steady_effective_clock_delta_mhz,
                thermal_throttle_index_pct: e.thermal_throttle_index_pct,
                thermal_throttle_index_delta_pct: e.thermal_throttle_index_delta_pct,
            }
        })
        .collect();

    GroupedBarRow {
        workload_id: row.workload_id.clone(),
        title: row.display_name.clone(),
        subsystem: row.subsystem,
        unit_symbol: row.unit.symbol().to_string(),
        direction: row.direction,
        bars,
        baseline_present: true,
    }
}

fn subsystem_rank(sub: Subsystem) -> u8 {
    match sub {
        Subsystem::Cpu => 0,
        Subsystem::Memory => 1,
        Subsystem::Gpu => 2,
        Subsystem::Storage => 3,
        Subsystem::System => 4,
    }
}

/// Baseline-independent workload ordering for the Compare page: workloads are grouped by
/// subsystem (CPU → Memory → GPU → Storage → System) and keep their first-appearance order
/// across `batches` (which are passed in stable pool order, never baseline-first).
pub fn stable_workload_order(batches: &[BenchmarkBatch]) -> Vec<String> {
    let mut seen: Vec<(String, Subsystem)> = Vec::new();
    for batch in batches {
        for res in &batch.results {
            if !seen.iter().any(|(id, _)| id == &res.workload_id) {
                seen.push((res.workload_id.clone(), res.subsystem));
            }
        }
    }
    // `sort_by_key` is stable, preserving first-appearance order within a subsystem.
    seen.sort_by_key(|(_, sub)| subsystem_rank(*sub));
    seen.into_iter().map(|(id, _)| id).collect()
}

/// Builds the Compare page grouped bar model with a layout that is invariant to the chosen
/// baseline: row order follows [`stable_workload_order`], bars follow `batches` order with
/// per-batch stable colors, and workloads missing from the baseline are still emitted (with
/// `baseline_present = false` and neutral deltas) instead of disappearing.
pub fn build_stable_grouped_bar_chart(
    report: &ComparisonReport,
    batches: &[BenchmarkBatch],
) -> GroupedBarChartModel {
    let order = stable_workload_order(batches);
    let batch_ids: Vec<String> = batches.iter().map(|b| b.id.clone()).collect();
    let mut rows = Vec::with_capacity(order.len());

    for wid in &order {
        if let Some(report_row) = report.rows.iter().find(|r| &r.workload_id == wid) {
            let mut row = report_row_to_bar_row(report, report_row);
            for bar in &mut row.bars {
                bar.color_hex = batch_color_for(&batch_ids, &bar.batch_id);
            }
            row.bars.sort_by_key(|bar| {
                batch_ids
                    .iter()
                    .position(|id| id == &bar.batch_id)
                    .unwrap_or(usize::MAX)
            });
            rows.push(row);
            continue;
        }

        let present: Vec<(&BenchmarkBatch, &caliper_core::WorkloadResult)> = batches
            .iter()
            .filter_map(|b| {
                b.results
                    .iter()
                    .find(|r| &r.workload_id == wid)
                    .map(|r| (b, r))
            })
            .collect();
        let Some(&(_, first)) = present.first() else {
            continue;
        };
        let max_score = present
            .iter()
            .map(|(_, r)| r.normalized_score)
            .filter(|v| v.is_finite())
            .fold(0.0_f64, f64::max)
            .max(1e-9);
        let bars = present
            .iter()
            .map(|(batch, res)| {
                let value = res.summary.primary();
                BarSeriesItem {
                    batch_id: batch.id.clone(),
                    batch_label: batch.label.clone(),
                    color_hex: batch_color_for(&batch_ids, &batch.id),
                    raw_value: value,
                    display_value: format_metric(value, res.unit),
                    normalized_score: res.normalized_score,
                    cv_percent: res.summary.cv_percent,
                    delta_percent: 0.0,
                    fill_ratio: (res.normalized_score / max_score).clamp(0.02, 1.0),
                    delta_label: "—".to_string(),
                    significance: Significance::WithinNoise,
                    perf_per_watt: res.perf_per_watt(),
                    perf_per_watt_delta_percent: None,
                    avg_power_w: res.avg_power_w(),
                    peak_temp_c: res.peak_temp_c(),
                    peak_temp_delta_c: None,
                    ccd_temp_delta_c: res.telemetry.as_ref().and_then(|t| t.ccd_temp_delta_c),
                    clock_stretching_suspect: false,
                    steady_temp_c: res.steady_temp_c(),
                    steady_temp_delta_c: None,
                    steady_power_w: res.steady_power_w(),
                    steady_power_delta_w: None,
                    steady_effective_clock_mhz: res.steady_effective_clock_mhz(),
                    steady_effective_clock_delta_mhz: None,
                    thermal_throttle_index_pct: res.thermal_throttle_index_pct(),
                    thermal_throttle_index_delta_pct: None,
                }
            })
            .collect();
        rows.push(GroupedBarRow {
            workload_id: wid.clone(),
            title: first.display_name.clone(),
            subsystem: first.subsystem,
            unit_symbol: first.unit.symbol().to_string(),
            direction: first.direction,
            bars,
            baseline_present: false,
        });
    }

    GroupedBarChartModel {
        baseline_label: report.baseline_label.clone(),
        rows,
    }
}

/// Projects multi-batch results into a 0..100 normalized radar chart per subsystem.
pub fn build_subsystem_radar(report: &ComparisonReport) -> RadarChartModel {
    let batch_count = report.batch_ids.len();
    let mut grouped: BTreeMap<&'static str, Vec<Vec<f64>>> = BTreeMap::new();

    for row in &report.rows {
        let key = row.subsystem.display_name();
        let slots = grouped
            .entry(key)
            .or_insert_with(|| vec![Vec::new(); batch_count]);
        for (b_idx, b_id) in report.batch_ids.iter().enumerate() {
            if let Some(entry) = row.entries.iter().find(|e| &e.batch_id == b_id) {
                slots[b_idx].push(entry.normalized_score);
            }
        }
    }

    let axes = grouped
        .into_iter()
        .map(|(axis_label, per_batch)| {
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
            let max_v = means.iter().copied().fold(0.0_f64, f64::max).max(1e-9);
            let batch_values = means.into_iter().map(|m| (m / max_v) * 100.0).collect();
            RadarAxis {
                axis_label: axis_label.to_string(),
                batch_values,
            }
        })
        .collect();

    RadarChartModel {
        batch_labels: report.batch_labels.clone(),
        batch_colors: (0..batch_count)
            .map(|i| BATCH_PALETTE_HEX[i % BATCH_PALETTE_HEX.len()])
            .collect(),
        axes,
    }
}

/// Projects `series_points` of a given `workload_id` across multiple batches into a UI-agnostic
/// overlaid line chart model (e.g., thread scaling sweeps, cache latency ladders, thermal soaks).
pub fn build_series_line_chart(
    batches: &[BenchmarkBatch],
    workload_id: &str,
) -> Option<MultiBatchLineChartModel> {
    let mut meta: Option<(String, Subsystem, String, ScoreDirection)> = None;
    let mut series: Vec<LineChartSeries> = Vec::new();
    let mut x_ticks: Vec<(f64, String)> = Vec::new();

    for (idx, batch) in batches.iter().enumerate() {
        let Some(res) = batch
            .results
            .iter()
            .find(|r| r.workload_id == workload_id && !r.series_points.is_empty())
        else {
            continue;
        };

        let mut points: Vec<SeriesPoint> = res
            .series_points
            .iter()
            .filter(|p| p.x_value.is_finite() && p.y_value.is_finite())
            .cloned()
            .collect();
        if points.is_empty() {
            continue;
        }
        points.sort_by(|a, b| a.x_value.total_cmp(&b.x_value));

        if meta.is_none() {
            meta = Some((
                res.display_name.clone(),
                res.subsystem,
                res.unit.symbol().to_string(),
                res.direction,
            ));
        }

        for pt in &points {
            let x_norm = if pt.x_value == 0.0 { 0.0 } else { pt.x_value };
            if !x_ticks.iter().any(|(xv, _)| xv.total_cmp(&x_norm).is_eq()) {
                x_ticks.push((x_norm, pt.x_label.clone()));
            }
        }

        series.push(LineChartSeries {
            batch_id: batch.id.clone(),
            batch_label: batch.label.clone(),
            color_hex: BATCH_PALETTE_HEX[idx % BATCH_PALETTE_HEX.len()],
            points,
            extra_metrics: res.extra_metrics.clone(),
        });
    }

    let (title, subsystem, unit_symbol, direction) = meta?;
    if series.is_empty() {
        return None;
    }

    x_ticks.sort_by(|a, b| a.0.total_cmp(&b.0));
    let x_labels: Vec<String> = x_ticks.into_iter().map(|(_, lbl)| lbl).collect();

    let mut x_min = f64::INFINITY;
    let mut x_max = f64::NEG_INFINITY;
    let mut y_min = f64::INFINITY;
    let mut y_max = f64::NEG_INFINITY;
    for s in &series {
        for pt in &s.points {
            x_min = x_min.min(pt.x_value);
            x_max = x_max.max(pt.x_value);
            y_min = y_min.min(pt.y_value);
            y_max = y_max.max(pt.y_value);
        }
    }

    Some(MultiBatchLineChartModel {
        workload_id: workload_id.to_string(),
        title,
        subsystem,
        unit_symbol,
        direction,
        x_labels,
        x_min,
        x_max,
        y_min,
        y_max,
        series,
    })
}

/// Projects performance vs power/temperature across batches into a UI-agnostic scatter chart model.
///
/// Only batches containing `workload_id` with at least one power or temperature telemetry reading
/// are included. Palette indices mirror batch position for color consistency across charts.
pub fn build_efficiency_scatter(
    batches: &[BenchmarkBatch],
    workload_id: &str,
) -> Option<EfficiencyScatterModel> {
    let mut meta: Option<(String, Subsystem, String, ScoreDirection)> = None;
    let mut points: Vec<EfficiencyScatterPoint> = Vec::new();
    let mut power_min_w: Option<f64> = None;
    let mut power_max_w: Option<f64> = None;
    let mut temp_min_c: Option<f64> = None;
    let mut temp_max_c: Option<f64> = None;
    let mut score_min = f64::INFINITY;
    let mut score_max = f64::NEG_INFINITY;

    for (idx, batch) in batches.iter().enumerate() {
        let Some(res) = batch.results.iter().find(|r| r.workload_id == workload_id) else {
            continue;
        };
        if !res.normalized_score.is_finite() {
            continue;
        }
        let avg_power_w = res.avg_power_w();
        let peak_temp_c = res.peak_temp_c();
        if avg_power_w.is_none() && peak_temp_c.is_none() {
            continue;
        }
        if meta.is_none() {
            meta = Some((
                res.display_name.clone(),
                res.subsystem,
                res.unit.symbol().to_string(),
                res.direction,
            ));
        }

        if let Some(w) = avg_power_w {
            power_min_w = Some(power_min_w.map_or(w, |cur| cur.min(w)));
            power_max_w = Some(power_max_w.map_or(w, |cur| cur.max(w)));
        }
        if let Some(t) = peak_temp_c {
            temp_min_c = Some(temp_min_c.map_or(t, |cur| cur.min(t)));
            temp_max_c = Some(temp_max_c.map_or(t, |cur| cur.max(t)));
        }
        score_min = score_min.min(res.normalized_score);
        score_max = score_max.max(res.normalized_score);

        let raw_value = res.summary.primary();
        points.push(EfficiencyScatterPoint {
            batch_id: batch.id.clone(),
            batch_label: batch.label.clone(),
            color_hex: BATCH_PALETTE_HEX[idx % BATCH_PALETTE_HEX.len()],
            raw_value,
            display_value: format_metric(raw_value, res.unit),
            normalized_score: res.normalized_score,
            avg_power_w,
            peak_temp_c,
            perf_per_watt: res.perf_per_watt(),
            ccd_temp_delta_c: res.telemetry.as_ref().and_then(|t| t.ccd_temp_delta_c),
        });
    }

    let (title, subsystem, unit_symbol, direction) = meta?;
    if points.is_empty() {
        return None;
    }

    Some(EfficiencyScatterModel {
        workload_id: workload_id.to_string(),
        title,
        subsystem,
        unit_symbol,
        direction,
        power_min_w,
        power_max_w,
        temp_min_c,
        temp_max_c,
        score_min,
        score_max,
        points,
    })
}

pub fn format_metric(value: f64, unit: MetricUnit) -> String {
    match unit {
        MetricUnit::Points => format!("{} {}", format_points_number(value), unit.symbol()),
        MetricUnit::Iops => format!("{value:.0} {}", unit.symbol()),
        MetricUnit::Nanoseconds | MetricUnit::Seconds => format!("{value:.2} {}", unit.symbol()),
        _ => format!("{value:.1} {}", unit.symbol()),
    }
}

/// Localized metric formatting for the desktop UI (`pts` values are rounded integers).
pub fn format_metric_localized(lang: Lang, value: f64, unit: MetricUnit) -> String {
    match unit {
        MetricUnit::Points => format_points(lang, value),
        _ => format_metric(value, unit),
    }
}

/// Renders an aligned CLI / Markdown multi-batch comparison summary with ASCII bars.
pub fn render_comparison_text(report: &ComparisonReport) -> String {
    let chart = build_grouped_bar_chart(report);
    let mut out = String::new();
    out.push_str(&format!(
        "Multi-Batch Comparison (Baseline: {})\n",
        report.baseline_label
    ));
    out.push_str(&"=".repeat(78));
    out.push('\n');

    out.push_str("Composite Scores:\n");
    for (_, label, score, delta) in &report.composite_deltas {
        let s = score.map_or_else(
            || "n/a".into(),
            |v| format!("{} pts", format_points_number(v)),
        );
        let d = delta.map_or_else(|| "".into(), |v| format!(" ({v:+.2}%)"));
        out.push_str(&format!("  - {label:<34} {s:>12}{d}\n"));
    }

    for row in &chart.rows {
        out.push_str(&format!(
            "\n[{}] {} ({})\n",
            row.subsystem.display_name(),
            row.title,
            row.unit_symbol
        ));
        for bar in &row.bars {
            let filled = (bar.fill_ratio * 28.0).round() as usize;
            let visual = format!("{}{}", "#".repeat(filled), "-".repeat(28 - filled));
            let sig = match bar.significance {
                Significance::Baseline => "BASE",
                Significance::Improved => "UP  ",
                Significance::Regressed => "DOWN",
                Significance::WithinNoise => "FLAT",
            };
            let tel_suffix = format_bar_telemetry_suffix(bar);
            out.push_str(&format!(
                "  {:<26} |{visual}| {:>13}  {:>7} [{sig}]{tel_suffix}\n",
                truncate_label(&bar.batch_label, 26),
                bar.display_value,
                bar.delta_label
            ));
        }
    }

    if !report.hardware_diffs.is_empty() {
        out.push_str("\nHardware / Environment Differences vs Baseline:\n");
        for diff in &report.hardware_diffs {
            out.push_str(&format!(
                "  * [{}] {}: '{}' -> '{}'\n",
                diff.target_label, diff.field, diff.baseline_value, diff.target_value
            ));
        }
    }
    if !report.warnings.is_empty() {
        out.push_str("\nComparison Warnings:\n");
        for warn in &report.warnings {
            out.push_str(&format!("  ! {warn}\n"));
        }
    }
    out
}

fn format_bar_telemetry_suffix(bar: &BarSeriesItem) -> String {
    let mut parts = Vec::new();
    let is_baseline = bar.significance == Significance::Baseline;

    if let Some(ppw) = bar.perf_per_watt {
        if !is_baseline && let Some(delta) = bar.perf_per_watt_delta_percent {
            parts.push(format!("{ppw:.2} pts/W ({delta:+.1}%)"));
        } else {
            parts.push(format!("{ppw:.2} pts/W"));
        }
    }
    if let Some(w) = bar.avg_power_w {
        parts.push(format!("{w:.1}W"));
    }
    if let Some(temp) = bar.peak_temp_c {
        if !is_baseline && let Some(dt) = bar.peak_temp_delta_c {
            parts.push(format!("{temp:.1}°C ({dt:+.1}°C)"));
        } else {
            parts.push(format!("{temp:.1}°C"));
        }
    }
    if let Some(ccd) = bar.ccd_temp_delta_c {
        parts.push(format!("CCD Δ{ccd:.1}°C"));
    }
    if let Some(st) = bar.steady_temp_c {
        if !is_baseline && let Some(dt) = bar.steady_temp_delta_c {
            parts.push(format!("steady {st:.1}°C ({dt:+.1}°C)"));
        } else {
            parts.push(format!("steady {st:.1}°C"));
        }
    }
    if let Some(sp) = bar.steady_power_w {
        if !is_baseline && let Some(dp) = bar.steady_power_delta_w {
            parts.push(format!("steady {sp:.1}W ({dp:+.1}W)"));
        } else {
            parts.push(format!("steady {sp:.1}W"));
        }
    }
    if let Some(sc) = bar.steady_effective_clock_mhz {
        if !is_baseline && let Some(dc) = bar.steady_effective_clock_delta_mhz {
            parts.push(format!("steady {sc:.0}MHz ({dc:+.0}MHz)"));
        } else {
            parts.push(format!("steady {sc:.0}MHz"));
        }
    }
    if let Some(tti) = bar.thermal_throttle_index_pct {
        parts.push(format!("TTI {tti:.2}%"));
    }
    if bar.clock_stretching_suspect {
        parts.push("STRETCH!".into());
    }

    if parts.is_empty() {
        String::new()
    } else {
        format!("  | {}", parts.join(", "))
    }
}

fn truncate_label(s: &str, max_chars: usize) -> String {
    let mut chars = s.chars();
    let collected: String = chars.by_ref().take(max_chars).collect();
    if chars.next().is_some() && max_chars > 3 {
        let prefix: String = collected.chars().take(max_chars - 3).collect();
        format!("{prefix}...")
    } else {
        collected
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use caliper_core::{
        TelemetrySample, VerificationStatus, WorkloadResult, compare_batches, compute_sample_stats,
        normalized_score,
    };

    #[test]
    fn builds_grouped_bar_and_radar_models_from_sample_batches() {
        let report = sample_comparison_report();
        let bars = build_grouped_bar_chart(&report);
        assert_eq!(bars.rows.len(), 9);
        assert_eq!(bars.rows[0].bars.len(), 3);
        assert_eq!(bars.rows[0].bars[0].delta_label, "BASE");
        assert!(bars.rows[0].bars[0].normalized_score > 0.0);

        let sub_radar = build_subsystem_radar(&report);
        assert_eq!(sub_radar.axes.len(), 4); // CPU + GPU + Memory + Storage
        for axis in &sub_radar.axes {
            assert_eq!(axis.batch_values.len(), 3);
            assert!(axis.batch_values.iter().any(|v| (*v - 100.0).abs() < 1e-6));
        }

        let cap_radar = build_capability_radar(&report);
        assert_eq!(cap_radar.axes.len(), 6);
        let cap_labels: Vec<&str> = cap_radar
            .axes
            .iter()
            .map(|a| a.axis_label.as_str())
            .collect();
        assert_eq!(
            cap_labels,
            vec![
                "CPU Single-Core",
                "CPU Multi-Core",
                "Memory Bandwidth",
                "Memory Latency",
                "GPU Compute",
                "Storage I/O"
            ]
        );
        for axis in &cap_radar.axes {
            assert_eq!(axis.batch_values.len(), 3);
            let max_v = axis
                .batch_values
                .iter()
                .copied()
                .fold(f64::NEG_INFINITY, f64::max);
            assert!((max_v - 100.0).abs() < 1e-6);
            assert!(axis.batch_values.iter().all(|v| *v > 0.0 && *v <= 100.0));
        }

        let leaders = summarize_radar_leaders(&cap_radar);
        assert_eq!(leaders.len(), 6);
        assert_eq!(leaders[0].leader_label, "BIOS 1402 | EXPO 6000 + CO -15");

        let txt = render_comparison_text(&report);
        assert!(txt.contains("BIOS 1402 | EXPO 6000 + CO -15"));
        assert!(txt.contains("RAM Speed (MT/s)"));
    }

    #[test]
    fn builds_multi_batch_series_line_chart_and_returns_none_when_absent() {
        let mut batches = sample_tuning_batches();
        for b in &mut batches {
            b.results
                .retain(|r| r.workload_id != "cpu.thread_scaling.v1");
        }
        assert!(build_series_line_chart(&batches, "cpu.thread_scaling.v1").is_none());

        let mk_scaling_result = |scale: f64| -> WorkloadResult {
            let points = vec![
                SeriesPoint {
                    x_label: "1T".into(),
                    x_value: 1.0,
                    y_value: 100.0 * scale,
                },
                SeriesPoint {
                    x_label: "8T".into(),
                    x_value: 8.0,
                    y_value: 740.0 * scale,
                },
                SeriesPoint {
                    x_label: "16T".into(),
                    x_value: 16.0,
                    y_value: 1400.0 * scale,
                },
            ];
            let mut extra = BTreeMap::new();
            extra.insert("mp_ratio".into(), 14.0);
            WorkloadResult {
                workload_id: "cpu.thread_scaling.v1".into(),
                display_name: "CPU Thread Scaling Sweep (1T -> MaxT)".into(),
                subsystem: Subsystem::Cpu,
                unit: MetricUnit::Gflops,
                direction: ScoreDirection::HigherIsBetter,
                samples: vec![1400.0 * scale],
                summary: compute_sample_stats(&[1400.0 * scale]),
                normalized_score: normalized_score(
                    1400.0 * scale,
                    300.0,
                    ScoreDirection::HigherIsBetter,
                ),
                duration_ms: 900,
                verification: VerificationStatus::Passed {
                    checksum: "ok".into(),
                },
                started_at_utc: None,
                ended_at_utc: None,
                telemetry: None,
                series_points: points,
                attributes: BTreeMap::new(),
                extra_metrics: extra,
            }
        };

        // Attach to batch 0 and batch 2 (skipping batch 1 to verify palette index preservation).
        batches[0].results.push(mk_scaling_result(1.0));
        batches[2].results.push(mk_scaling_result(1.1));

        let chart = build_series_line_chart(&batches, "cpu.thread_scaling.v1")
            .expect("line chart model present");
        assert_eq!(chart.workload_id, "cpu.thread_scaling.v1");
        assert_eq!(chart.unit_symbol, "GFLOP/s");
        assert_eq!(chart.x_labels, vec!["1T", "8T", "16T"]);
        assert_eq!(chart.series.len(), 2);
        assert_eq!(chart.series[0].batch_id, "sample-01");
        assert_eq!(chart.series[0].color_hex, BATCH_PALETTE_HEX[0]);
        assert_eq!(chart.series[1].batch_id, "sample-03");
        assert_eq!(chart.series[1].color_hex, BATCH_PALETTE_HEX[2]);
        assert!((chart.x_min - 1.0).abs() < 1e-9);
        assert!((chart.x_max - 16.0).abs() < 1e-9);
        assert!((chart.y_min - 100.0).abs() < 1e-9);
        assert!((chart.y_max - 1540.0).abs() < 1e-9);
        assert_eq!(chart.series[0].extra_metrics.get("mp_ratio"), Some(&14.0));
    }

    #[test]
    fn builds_multi_batch_cache_latency_ladder_line_chart() {
        let mut batches = sample_tuning_batches();
        for b in &mut batches {
            b.results
                .retain(|r| r.workload_id != "mem.cache_latency_ladder.v1");
        }
        assert!(build_series_line_chart(&batches, "mem.cache_latency_ladder.v1").is_none());

        let mk_ladder = |latencies: [f64; 8]| -> WorkloadResult {
            let specs = [
                ("16 KiB", 16.0),
                ("64 KiB", 64.0),
                ("256 KiB", 256.0),
                ("1 MiB", 1_024.0),
                ("8 MiB", 8_192.0),
                ("32 MiB", 32_768.0),
                ("128 MiB", 131_072.0),
                ("256 MiB", 262_144.0),
            ];
            let points: Vec<SeriesPoint> = specs
                .iter()
                .zip(latencies.iter())
                .map(|(&(lbl, kib), &ns)| SeriesPoint {
                    x_label: lbl.into(),
                    x_value: kib,
                    y_value: ns,
                })
                .collect();
            let dram = latencies[7];
            let mut extra = BTreeMap::new();
            extra.insert("l1_16kib_ns".into(), latencies[0]);
            extra.insert("l2_256kib_ns".into(), latencies[2]);
            extra.insert("l3_32mib_ns".into(), latencies[5]);
            extra.insert("dram_256mib_ns".into(), dram);
            extra.insert("dram_to_l1_ratio".into(), dram / latencies[0]);

            WorkloadResult {
                workload_id: "mem.cache_latency_ladder.v1".into(),
                display_name: "Cache & Memory Latency Ladder (16K-256M)".into(),
                subsystem: Subsystem::Memory,
                unit: MetricUnit::Nanoseconds,
                direction: ScoreDirection::LowerIsBetter,
                samples: vec![dram],
                summary: compute_sample_stats(&[dram]),
                normalized_score: normalized_score(dram, 75.0, ScoreDirection::LowerIsBetter),
                duration_ms: 2100,
                verification: VerificationStatus::Passed {
                    checksum: "tiers=8, closed=8/8, hash=0123456789abcdef".into(),
                },
                started_at_utc: None,
                ended_at_utc: None,
                telemetry: None,
                series_points: points,
                attributes: BTreeMap::new(),
                extra_metrics: extra,
            }
        };

        // Attach to Stock 4800 (batch 0) and EXPO 6000 + CO -15 (batch 2).
        batches[0]
            .results
            .push(mk_ladder([0.85, 2.85, 2.95, 3.20, 10.6, 16.2, 80.5, 81.8]));
        batches[2]
            .results
            .push(mk_ladder([0.80, 2.75, 2.82, 3.05, 10.2, 15.1, 64.9, 65.8]));

        let chart = build_series_line_chart(&batches, "mem.cache_latency_ladder.v1")
            .expect("latency ladder chart present");
        assert_eq!(chart.workload_id, "mem.cache_latency_ladder.v1");
        assert_eq!(chart.subsystem, Subsystem::Memory);
        assert_eq!(chart.unit_symbol, "ns");
        assert_eq!(chart.direction, ScoreDirection::LowerIsBetter);
        assert_eq!(
            chart.x_labels,
            vec![
                "16 KiB", "64 KiB", "256 KiB", "1 MiB", "8 MiB", "32 MiB", "128 MiB", "256 MiB"
            ]
        );
        assert!((chart.x_min - 16.0).abs() < 1e-9);
        assert!((chart.x_max - 262_144.0).abs() < 1e-9);
        assert!((chart.y_min - 0.80).abs() < 1e-9);
        assert!((chart.y_max - 81.8).abs() < 1e-9);
        assert_eq!(chart.series.len(), 2);
        assert_eq!(chart.series[0].batch_id, "sample-01");
        assert_eq!(chart.series[0].color_hex, BATCH_PALETTE_HEX[0]);
        assert_eq!(chart.series[1].batch_id, "sample-03");
        assert_eq!(chart.series[1].color_hex, BATCH_PALETTE_HEX[2]);
        assert!((chart.series[0].extra_metrics["dram_256mib_ns"] - 81.8).abs() < 1e-9);
        assert!((chart.series[1].extra_metrics["dram_256mib_ns"] - 65.8).abs() < 1e-9);
        assert!(chart.series[1].extra_metrics["dram_to_l1_ratio"] > 80.0);
    }

    #[test]
    fn builds_multi_batch_thermal_soak_line_chart() {
        let mut batches = sample_tuning_batches();
        assert!(build_series_line_chart(&batches, "cpu.thermal_soak.v1").is_none());

        let mk_soak = |windows: [f64; 3]| -> WorkloadResult {
            let points = vec![
                SeriesPoint {
                    x_label: "1m".into(),
                    x_value: 60.0,
                    y_value: windows[0],
                },
                SeriesPoint {
                    x_label: "2m".into(),
                    x_value: 120.0,
                    y_value: windows[1],
                },
                SeriesPoint {
                    x_label: "3m".into(),
                    x_value: 180.0,
                    y_value: windows[2],
                },
            ];
            let tti = ((windows[0] - windows[2]) / windows[0]) * 100.0;
            let mut extra = BTreeMap::new();
            extra.insert("thermal_throttle_index_pct".into(), tti);
            extra.insert("first_window_mb_s".into(), windows[0]);
            extra.insert("last_window_mb_s".into(), windows[2]);
            extra.insert(
                "min_window_mb_s".into(),
                windows.iter().copied().fold(f64::INFINITY, f64::min),
            );
            extra.insert("soak_duration_secs".into(), 180.0);

            let samples = windows.to_vec();
            let summary = compute_sample_stats(&samples);
            WorkloadResult {
                workload_id: "cpu.thermal_soak.v1".into(),
                display_name: "CPU Sustained Thermal Soak (Compression + Hash)".into(),
                subsystem: Subsystem::Cpu,
                unit: MetricUnit::MbPerSec,
                direction: ScoreDirection::HigherIsBetter,
                samples,
                summary: summary.clone(),
                normalized_score: normalized_score(
                    summary.primary(),
                    4000.0,
                    ScoreDirection::HigherIsBetter,
                ),
                duration_ms: 181_500,
                verification: VerificationStatus::Passed {
                    checksum: format!("tti={tti:+.2}%, windows=3"),
                },
                started_at_utc: None,
                ended_at_utc: None,
                telemetry: None,
                series_points: points,
                attributes: BTreeMap::new(),
                extra_metrics: extra,
            }
        };

        // Stock cooler shows 8% thermal decay; upgraded PTM7950 + CO -15 stays within 1%.
        batches[0].results.push(mk_soak([6000.0, 5760.0, 5520.0]));
        batches[2].results.push(mk_soak([6200.0, 6170.0, 6138.0]));

        let chart = build_series_line_chart(&batches, "cpu.thermal_soak.v1")
            .expect("thermal soak chart present");
        assert_eq!(chart.workload_id, "cpu.thermal_soak.v1");
        assert_eq!(chart.subsystem, Subsystem::Cpu);
        assert_eq!(chart.unit_symbol, "MB/s");
        assert_eq!(chart.direction, ScoreDirection::HigherIsBetter);
        assert_eq!(chart.x_labels, vec!["1m", "2m", "3m"]);
        assert!((chart.x_min - 60.0).abs() < 1e-9);
        assert!((chart.x_max - 180.0).abs() < 1e-9);
        assert!((chart.y_min - 5520.0).abs() < 1e-9);
        assert!((chart.y_max - 6200.0).abs() < 1e-9);
        assert_eq!(chart.series.len(), 2);
        assert_eq!(chart.series[0].batch_id, "sample-01");
        assert_eq!(chart.series[0].color_hex, BATCH_PALETTE_HEX[0]);
        assert_eq!(chart.series[1].batch_id, "sample-03");
        assert_eq!(chart.series[1].color_hex, BATCH_PALETTE_HEX[2]);
        assert!((chart.series[0].extra_metrics["thermal_throttle_index_pct"] - 8.0).abs() < 1e-9);
        assert!((chart.series[1].extra_metrics["thermal_throttle_index_pct"] - 1.0).abs() < 1e-9);
    }

    #[test]
    fn builds_four_subsystem_normalized_radar_chart_across_batches() {
        let mut batches = sample_tuning_batches();
        let mk_res = |wid: &str,
                      name: &str,
                      sub: Subsystem,
                      unit: MetricUnit,
                      val: f64,
                      ref_v: f64|
         -> WorkloadResult {
            let samples = vec![val * 0.995, val, val * 1.005];
            let summary = compute_sample_stats(&samples);
            WorkloadResult {
                workload_id: wid.into(),
                display_name: name.into(),
                subsystem: sub,
                unit,
                direction: ScoreDirection::HigherIsBetter,
                samples,
                summary,
                normalized_score: normalized_score(val, ref_v, ScoreDirection::HigherIsBetter),
                duration_ms: 800,
                verification: VerificationStatus::Passed {
                    checksum: "ok".into(),
                },
                started_at_utc: None,
                ended_at_utc: None,
                telemetry: None,
                series_points: Vec::new(),
                attributes: BTreeMap::new(),
                extra_metrics: BTreeMap::new(),
            }
        };

        let gpu_toks = [110.0_f64, 121.0, 132.0];
        let ssd_iops = [180_000.0_f64, 210_000.0, 200_000.0];
        for (idx, batch) in batches.iter_mut().enumerate() {
            batch.results.push(mk_res(
                "llm.decode_q4_gpu.v1",
                "LLM Decode 8B Q4_0 GEMV (GPU VRAM)",
                Subsystem::Gpu,
                MetricUnit::TokensPerSec,
                gpu_toks[idx],
                100.0,
            ));
            batch.results.push(mk_res(
                "storage.rnd4k_q32t16.v1",
                "Storage Random 4K Q32T16",
                Subsystem::Storage,
                MetricUnit::Iops,
                ssd_iops[idx],
                150_000.0,
            ));
        }

        let report = compare_batches(&batches, "sample-01").expect("4-subsystem comparison");
        let radar = build_subsystem_radar(&report);
        assert_eq!(radar.batch_labels.len(), 3);
        assert_eq!(radar.axes.len(), 4);

        let axis_labels: Vec<&str> = radar.axes.iter().map(|a| a.axis_label.as_str()).collect();
        assert_eq!(axis_labels, vec!["CPU", "GPU", "Memory", "Storage"]);

        for axis in &radar.axes {
            assert_eq!(axis.batch_values.len(), 3);
            let max_val = axis
                .batch_values
                .iter()
                .copied()
                .fold(f64::NEG_INFINITY, f64::max);
            assert!(
                (max_val - 100.0).abs() < 1e-6,
                "axis {} max value was {max_val}, expected 100.0",
                axis.axis_label
            );
            assert!(axis.batch_values.iter().all(|v| *v > 0.0 && *v <= 100.0001));
        }
    }

    #[test]
    fn renders_efficiency_thermal_and_ccd_deltas_and_preserves_clean_no_telemetry_layout() {
        let mut batches = sample_tuning_batches();
        batches[0].results[1]
            .telemetry
            .as_mut()
            .unwrap()
            .ccd_temp_delta_c = Some(5.4);
        batches[2].results[1]
            .telemetry
            .as_mut()
            .unwrap()
            .ccd_temp_delta_c = Some(2.8);

        let report = compare_batches(&batches, "sample-01").expect("report");
        let chart = build_grouped_bar_chart(&report);
        let gemm_row = &chart.rows[1];
        assert!(gemm_row.bars[2].perf_per_watt.is_some());
        assert!(gemm_row.bars[2].perf_per_watt_delta_percent.unwrap() > 15.0);
        assert!((gemm_row.bars[2].peak_temp_delta_c.unwrap() - (-14.1)).abs() < 1e-6);
        assert_eq!(gemm_row.bars[2].ccd_temp_delta_c, Some(2.8));

        let txt = render_comparison_text(&report);
        assert!(txt.contains("pts/W"));
        assert!(txt.contains("182.0W"));
        assert!(txt.contains("81.4°C (-14.1°C)"));
        assert!(txt.contains("CCD Δ2.8°C"));

        // Strip telemetry -> verify no trailing pipe clutter appears.
        for b in &mut batches {
            for r in &mut b.results {
                r.telemetry = None;
            }
        }
        let clean_report = compare_batches(&batches, "sample-01").expect("clean report");
        let clean_txt = render_comparison_text(&clean_report);
        assert!(!clean_txt.contains("pts/W"));
        assert!(!clean_txt.contains("  | "));
    }

    #[test]
    fn builds_efficiency_scatter_model_and_skips_batches_without_telemetry() {
        let mut batches = sample_tuning_batches();
        // Remove telemetry from batch 1 to verify palette index preservation for batch 2.
        for r in &mut batches[1].results {
            r.telemetry = None;
        }
        batches[2].results[1]
            .telemetry
            .as_mut()
            .unwrap()
            .ccd_temp_delta_c = Some(3.1);

        let scatter = build_efficiency_scatter(&batches, "cpu.fp64_gemm_mt.v1")
            .expect("scatter model present");
        assert_eq!(scatter.workload_id, "cpu.fp64_gemm_mt.v1");
        assert_eq!(scatter.subsystem, Subsystem::Cpu);
        assert_eq!(scatter.points.len(), 2);
        assert_eq!(scatter.points[0].batch_id, "sample-01");
        assert_eq!(scatter.points[0].color_hex, BATCH_PALETTE_HEX[0]);
        assert_eq!(scatter.points[1].batch_id, "sample-03");
        assert_eq!(scatter.points[1].color_hex, BATCH_PALETTE_HEX[2]);
        assert_eq!(scatter.points[1].ccd_temp_delta_c, Some(3.1));
        assert!((scatter.power_min_w.unwrap() - 182.0).abs() < 1e-6);
        assert!((scatter.power_max_w.unwrap() - 196.0).abs() < 1e-6);
        assert!((scatter.temp_min_c.unwrap() - 81.4).abs() < 1e-6);
        assert!((scatter.temp_max_c.unwrap() - 95.5).abs() < 1e-6);
        assert!(scatter.score_max > scatter.score_min);

        assert!(build_efficiency_scatter(&batches, "nonexistent.workload").is_none());
    }

    #[test]
    fn capability_radar_omits_missing_dimensions_and_classifies_all_six_buckets() {
        assert_eq!(
            classify_capability_dimension("cpu.scalar_boost.v1"),
            Some("CPU Single-Core")
        );
        assert_eq!(
            classify_capability_dimension("cpu.fp64_gemm_mt.v2"),
            Some("CPU Multi-Core")
        );
        assert_eq!(
            classify_capability_dimension("cpu.fft_mt.v1"),
            Some("CPU Multi-Core")
        );
        assert_eq!(
            classify_capability_dimension("cpu.compression_mix.v1"),
            Some("CPU Multi-Core")
        );
        assert_eq!(
            classify_capability_dimension("llm.decode_q4_cpu.v1"),
            Some("Memory Bandwidth")
        );
        assert_eq!(
            classify_capability_dimension("mem.cache_latency_ladder.v1"),
            Some("Memory Latency")
        );
        assert_eq!(
            classify_capability_dimension("llm.decode_q4_gpu.v1"),
            Some("GPU Compute")
        );
        assert_eq!(
            classify_capability_dimension("storage.seq1m_q8t1.v1"),
            Some("Storage I/O")
        );
        assert_eq!(classify_capability_dimension("unknown.custom.v1"), None);

        // Strip GPU and Storage workloads -> capability radar should gracefully output 4 axes.
        let mut batches = sample_tuning_batches();
        for b in &mut batches {
            b.results
                .retain(|r| r.subsystem != Subsystem::Gpu && r.subsystem != Subsystem::Storage);
        }
        let report = compare_batches(&batches, "sample-01").expect("partial report");
        let radar = build_capability_radar(&report);
        let labels: Vec<&str> = radar.axes.iter().map(|a| a.axis_label.as_str()).collect();
        assert_eq!(
            labels,
            vec![
                "CPU Single-Core",
                "CPU Multi-Core",
                "Memory Bandwidth",
                "Memory Latency"
            ]
        );
    }

    #[test]
    fn builds_telemetry_timeline_aligned_by_relative_seconds_with_missing_sensor_tolerance() {
        let batches = sample_tuning_batches();
        let stream_a = vec![
            TelemetrySample {
                elapsed_ms: 10_000,
                workload_id: Some("cpu.fp64_gemm_mt.v1".into()),
                cpu_temp_c: Some(70.0),
                cpu_clock_mhz: Some(5000.0),
                cpu_power_w: Some(180.0),
                ..Default::default()
            },
            TelemetrySample {
                elapsed_ms: 11_000,
                workload_id: Some("cpu.fp64_gemm_mt.v1".into()),
                cpu_temp_c: Some(82.0),
                cpu_clock_mhz: Some(4950.0),
                cpu_power_w: Some(192.0),
                ..Default::default()
            },
            TelemetrySample {
                elapsed_ms: 12_000,
                workload_id: Some("other.workload".into()),
                cpu_temp_c: Some(45.0),
                ..Default::default()
            },
        ];
        // Batch 1 lacks CPU temp sensor completely -> should be skipped while preserving palette index for batch 2.
        let stream_b = vec![TelemetrySample {
            elapsed_ms: 500,
            workload_id: Some("cpu.fp64_gemm_mt.v1".into()),
            cpu_temp_c: None,
            cpu_power_w: Some(185.0),
            ..Default::default()
        }];
        let stream_c = vec![
            TelemetrySample {
                elapsed_ms: 2_500,
                workload_id: Some("cpu.fp64_gemm_mt.v1".into()),
                cpu_temp_c: Some(64.0),
                cpu_effective_clock_mhz: Some(5220.0),
                cpu_power_w: Some(170.0),
                ..Default::default()
            },
            TelemetrySample {
                elapsed_ms: 3_500,
                workload_id: Some("cpu.fp64_gemm_mt.v1".into()),
                cpu_temp_c: Some(76.0),
                cpu_effective_clock_mhz: Some(5210.0),
                cpu_power_w: Some(175.0),
                ..Default::default()
            },
        ];

        let refs: Vec<(&BenchmarkBatch, &[TelemetrySample])> = vec![
            (&batches[0], &stream_a),
            (&batches[1], &stream_b),
            (&batches[2], &stream_c),
        ];

        let chart = build_telemetry_timeline_chart(
            &refs,
            Some("cpu.fp64_gemm_mt.v1"),
            TelemetryTimelineMetric::CpuTempC,
        )
        .expect("telemetry temp timeline");

        assert_eq!(chart.unit_symbol, "°C");
        assert_eq!(chart.direction, ScoreDirection::LowerIsBetter);
        assert_eq!(chart.x_labels, vec!["0s", "1s"]);
        assert_eq!(chart.series.len(), 2);
        assert_eq!(chart.series[0].batch_id, "sample-01");
        assert_eq!(chart.series[0].color_hex, BATCH_PALETTE_HEX[0]);
        assert_eq!(chart.series[1].batch_id, "sample-03");
        assert_eq!(chart.series[1].color_hex, BATCH_PALETTE_HEX[2]);
        assert!((chart.y_min - 64.0).abs() < 1e-6);
        assert!((chart.y_max - 82.0).abs() < 1e-6);

        // GPU temp absent across all streams -> returns None without panicking.
        assert!(
            build_telemetry_timeline_chart(
                &refs,
                Some("cpu.fp64_gemm_mt.v1"),
                TelemetryTimelineMetric::GpuTempC,
            )
            .is_none()
        );

        let avail = list_available_telemetry_metrics(&refs, Some("cpu.fp64_gemm_mt.v1"));
        assert_eq!(
            avail,
            vec![
                TelemetryTimelineMetric::CpuTempC,
                TelemetryTimelineMetric::CpuClockMhz,
                TelemetryTimelineMetric::CpuPowerW,
            ]
        );
    }

    #[test]
    fn selectors_hover_alignment_and_upgraded_sample_dataset_cover_all_four_charts() {
        let batches = sample_tuning_batches();
        let report = sample_comparison_report();
        let sample_streams = sample_telemetry_streams();

        // 1. Grouped bar + tooltip formatting
        let bar_model = build_grouped_bar_chart(&report);
        assert!(bar_model.rows.len() >= 8);
        let gemm_bar = &bar_model.rows[1].bars[2];
        let bar_tooltip = format_bar_tooltip_rows(gemm_bar, Lang::En);
        assert!(bar_tooltip.iter().any(|r| r.label == "Raw Value"));
        assert!(bar_tooltip.iter().any(|r| r.label == "Score"));
        assert!(bar_tooltip.iter().any(|r| r.label == "Perf / Watt"));
        assert!(bar_tooltip.iter().any(|r| r.label == "Peak Temp"));
        assert!(bar_tooltip.iter().any(|r| r.label == "CCD Delta"));

        // 2. Curve workloads + multi-line hover alignment + telemetry timelines
        let curve_opts = list_curve_workloads(&batches);
        assert_eq!(curve_opts.len(), 2);
        assert_eq!(curve_opts[0].workload_id, "cpu.thread_scaling.v1");
        assert_eq!(curve_opts[1].workload_id, "mem.cache_latency_ladder.v1");

        let scaling_chart =
            build_series_line_chart(&batches, "cpu.thread_scaling.v1").expect("thread scaling");
        assert_eq!(scaling_chart.series.len(), 3);
        let hover_slice = align_line_hover_slice(&scaling_chart, 5, Some("sample-01"), Lang::En)
            .expect("hover slice at 32T");
        assert_eq!(hover_slice.x_label, "32T");
        assert_eq!(hover_slice.entries.len(), 3);
        assert_eq!(hover_slice.entries[0].delta_text.as_deref(), Some("Base"));
        assert!(
            hover_slice.entries[2]
                .delta_text
                .as_deref()
                .unwrap()
                .starts_with('+')
        );

        let stream_refs: Vec<(&BenchmarkBatch, &[TelemetrySample])> = batches
            .iter()
            .map(|b| {
                let s = sample_streams.get(&b.id).map(Vec::as_slice).unwrap_or(&[]);
                (b, s)
            })
            .collect();
        for metric in TelemetryTimelineMetric::ALL {
            let timeline = build_telemetry_timeline_chart(&stream_refs, None, metric)
                .unwrap_or_else(|| panic!("sample telemetry missing {metric:?}"));
            assert_eq!(timeline.series.len(), 3);
            assert!(timeline.x_labels.len() >= 10);
        }

        // 3. Six-dimension capability radar
        let radar = build_capability_radar(&report);
        assert_eq!(radar.axes.len(), 6);

        // 4. Scatter workloads + efficiency scatter + tooltip formatting
        let scatter_opts = list_scatter_workloads(&batches);
        assert!(scatter_opts.len() >= 6);
        let scatter =
            build_efficiency_scatter(&batches, "gpu.fp32_compute.v1").expect("gpu scatter");
        assert_eq!(scatter.points.len(), 3);
        let scatter_rows = format_scatter_tooltip_rows(&scatter.points[2], Lang::En);
        assert!(scatter_rows.iter().any(|r| r.label == "Perf / Watt"));
        assert!(scatter_rows.iter().any(|r| r.label == "Avg Power"));
        assert!(scatter_rows.iter().any(|r| r.label == "Peak Temp"));
    }

    fn row_signature(model: &GroupedBarChartModel) -> Vec<(String, Vec<(String, u32)>)> {
        model
            .rows
            .iter()
            .map(|r| {
                (
                    r.workload_id.clone(),
                    r.bars
                        .iter()
                        .map(|b| (b.batch_id.clone(), b.color_hex))
                        .collect(),
                )
            })
            .collect()
    }

    #[test]
    fn stable_grouped_bar_layout_is_invariant_to_baseline_choice() {
        let batches = sample_tuning_batches();
        let ids: Vec<String> = batches.iter().map(|b| b.id.clone()).collect();
        let reference =
            build_stable_grouped_bar_chart(&compare_batches(&batches, &ids[0]).unwrap(), &batches);
        assert!(!reference.rows.is_empty());
        for base in &ids {
            let report = compare_batches(&batches, base).unwrap();
            let model = build_stable_grouped_bar_chart(&report, &batches);
            assert_eq!(row_signature(&model), row_signature(&reference));
            // Only deltas/significance move with the baseline; fill ratios stay identical.
            for (a, b) in model.rows.iter().zip(&reference.rows) {
                for (x, y) in a.bars.iter().zip(&b.bars) {
                    assert!((x.fill_ratio - y.fill_ratio).abs() < 1e-12);
                    assert_eq!(x.display_value, y.display_value);
                }
            }
            let base_bars: Vec<&BarSeriesItem> = model
                .rows
                .iter()
                .flat_map(|r| r.bars.iter())
                .filter(|b| &b.batch_id == base)
                .collect();
            assert!(
                base_bars
                    .iter()
                    .all(|b| b.significance == Significance::Baseline)
            );
        }
    }

    #[test]
    fn stable_grouped_bar_keeps_rows_missing_from_baseline_and_groups_by_subsystem() {
        let mut batches = sample_tuning_batches();
        // Baseline candidate (batch 0) lacks the GPU FP32 workload entirely.
        batches[0]
            .results
            .retain(|r| r.workload_id != "gpu.fp32_compute.v1");
        let order = stable_workload_order(&batches);
        assert!(order.contains(&"gpu.fp32_compute.v1".to_string()));
        let ranks: Vec<u8> = order
            .iter()
            .map(|wid| {
                let sub = batches
                    .iter()
                    .flat_map(|b| b.results.iter())
                    .find(|r| &r.workload_id == wid)
                    .unwrap()
                    .subsystem;
                subsystem_rank(sub)
            })
            .collect();
        assert!(ranks.windows(2).all(|w| w[0] <= w[1]), "grouped: {ranks:?}");

        let report_a = compare_batches(&batches, &batches[0].id).unwrap();
        let report_b = compare_batches(&batches, &batches[2].id).unwrap();
        let model_a = build_stable_grouped_bar_chart(&report_a, &batches);
        let model_b = build_stable_grouped_bar_chart(&report_b, &batches);
        assert_eq!(row_signature(&model_a), row_signature(&model_b));

        let gpu_a = model_a
            .rows
            .iter()
            .find(|r| r.workload_id == "gpu.fp32_compute.v1")
            .expect("row kept even though baseline lacks it");
        assert!(!gpu_a.baseline_present);
        assert_eq!(gpu_a.bars.len(), 2);
        assert_eq!(gpu_a.bars[0].color_hex, BATCH_PALETTE_HEX[1]);
        assert_eq!(gpu_a.bars[1].color_hex, BATCH_PALETTE_HEX[2]);
        assert!(
            gpu_a
                .bars
                .iter()
                .all(|b| b.significance == Significance::WithinNoise)
        );

        let gpu_b = model_b
            .rows
            .iter()
            .find(|r| r.workload_id == "gpu.fp32_compute.v1")
            .unwrap();
        assert!(gpu_b.baseline_present);
        assert_eq!(stable_workload_order(&[]), Vec::<String>::new());
    }

    #[test]
    fn points_are_displayed_as_rounded_integers_but_data_keeps_precision() {
        assert_eq!(format_metric(1234.56, MetricUnit::Points), "1235 pts");
        assert_eq!(
            format_metric_localized(Lang::Zh, 1234.4, MetricUnit::Points),
            "1234 分"
        );
        assert_eq!(
            format_metric_localized(Lang::Zh, 88.26, MetricUnit::GbPerSec),
            "88.3 GB/s"
        );
        let report = sample_comparison_report();
        let txt = render_comparison_text(&report);
        let composite_line = txt
            .lines()
            .find(|l| l.contains("pts") && l.trim_start().starts_with("- "))
            .expect("composite line");
        assert!(
            !composite_line.contains(".0 pts") && !composite_line.contains(".5 pts"),
            "composite printed with decimals: {composite_line}"
        );
        // Underlying report data keeps full floating point precision.
        assert!(
            report
                .composite_deltas
                .iter()
                .filter_map(|(_, _, s, _)| *s)
                .any(|s| s.fract() != 0.0)
        );
    }
}
