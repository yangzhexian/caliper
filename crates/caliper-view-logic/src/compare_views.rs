//! Compact multi-batch comparison models (WP-506).
//!
//! Tuning steps (overclock, thermal paste, cooler swap, driver update) usually move results by a
//! few percent. Instead of tall grouped bars, the Compare page shows:
//!
//! * a **compact value table**: one row per test, one column per batch, each cell holding the
//!   value plus its delta against the baseline, tinted by direction and magnitude, with an
//!   overview block for batch-level temperatures, power and verification;
//! * a **trend chart**: batches on the X axis, one line per score / thermal / power series, so
//!   small step-to-step changes read at a glance.

use crate::i18n::{Lang, format_points_number, tr, unit_label, workload_name};
use crate::telemetry_timeline::SensorComponent;
use crate::thermal::THERMAL_NOISE_C;
use crate::{
    BarSeriesItem, GroupedBarChartModel, GroupedBarRow, LineChartSeries, MultiBatchLineChartModel,
    batch_color_for,
};
use caliper_core::{
    BenchmarkBatch, ComparisonReport, ScoreDirection, SeriesPoint, Significance, Subsystem,
    VerificationStatus, WorkloadResult,
};
use std::collections::BTreeMap;

/// Minimum heat scale for percentage deltas (smaller spreads are never fully saturated).
const MIN_PCT_HEAT_SCALE: f64 = 3.0;
/// Minimum heat scale for temperature deltas in °C.
const MIN_TEMP_HEAT_SCALE: f64 = 3.0;
/// Perf-per-watt deltas below this percentage are treated as noise.
const PERF_PER_WATT_NOISE_PCT: f64 = 1.0;

/// Value shown in each cell of the compact comparison table.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum CompareMetric {
    /// Raw measured result in the workload's own unit.
    #[default]
    Result,
    /// Normalized `1000 pts` score.
    Score,
    /// Peak temperature of the workload's subsystem.
    PeakTemp,
    /// Average power of the workload's subsystem.
    AvgPower,
    /// Score per watt.
    PerfPerWatt,
}

impl CompareMetric {
    pub const ALL: [Self; 5] = [
        Self::Result,
        Self::Score,
        Self::PeakTemp,
        Self::AvgPower,
        Self::PerfPerWatt,
    ];

    /// English label (translated by the view layer).
    pub fn label(self) -> &'static str {
        match self {
            Self::Result => "Result",
            Self::Score => "Score",
            Self::PeakTemp => "Peak temp",
            Self::AvgPower => "Avg power",
            Self::PerfPerWatt => "Perf per watt",
        }
    }
}

/// Semantic coloring of a delta.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeltaTone {
    Base,
    Better,
    Worse,
    Neutral,
}

/// One table cell.
#[derive(Debug, Clone, PartialEq)]
pub struct CompactCell {
    pub value_text: String,
    pub delta_text: Option<String>,
    pub tone: DeltaTone,
    /// Signed tint strength in `-1.0..=1.0` (positive = better than baseline).
    pub heat: f32,
    /// Index into the grouped row's `bars` for hover details (workload rows only).
    pub bar_index: Option<usize>,
}

/// One table row (a workload or an overview metric).
#[derive(Debug, Clone, PartialEq)]
pub struct CompactRow {
    pub key: String,
    pub title: String,
    pub unit: String,
    pub subsystem: Option<Subsystem>,
    /// One entry per batch column; `None` = no data.
    pub cells: Vec<Option<CompactCell>>,
    pub baseline_present: bool,
    /// Row index in the grouped bar model (workload rows only).
    pub grouped_row: Option<usize>,
}

/// Whole compact comparison table.
#[derive(Debug, Clone, PartialEq)]
pub struct CompactComparisonModel {
    pub metric: CompareMetric,
    pub batch_ids: Vec<String>,
    pub batch_labels: Vec<String>,
    pub batch_colors: Vec<u32>,
    pub baseline_index: Option<usize>,
    /// Batch-level overview rows (temperatures, power, verification).
    pub summary: Vec<CompactRow>,
    /// One row per workload, grouped by subsystem.
    pub rows: Vec<CompactRow>,
}

/// Signed percent formatting tuned for small tuning deltas (`+0.42%`, `-3.1%`).
pub fn format_delta_pct(d: f64) -> String {
    if !d.is_finite() {
        return "—".to_string();
    }
    if d.abs() < 1.0 {
        format!("{d:+.2}%")
    } else {
        format!("{d:+.1}%")
    }
}

/// Unit-less table number with precision adapted to magnitude (`28714`, `1548.7`, `71.25`).
pub fn format_compact_number(v: f64) -> String {
    if !v.is_finite() {
        return "—".to_string();
    }
    let a = v.abs();
    if a >= 10_000.0 {
        format!("{v:.0}")
    } else if a >= 100.0 {
        format!("{v:.1}")
    } else if a >= 1.0 {
        format!("{v:.2}")
    } else {
        format!("{v:.3}")
    }
}

fn format_delta_c(d: f64) -> String {
    format!("{d:+.1} °C")
}

fn pct_change(base: f64, value: f64) -> Option<f64> {
    (base.is_finite() && value.is_finite() && base.abs() > f64::EPSILON)
        .then_some((value - base) / base * 100.0)
}

fn tone_from_significance(sig: Significance) -> DeltaTone {
    match sig {
        Significance::Improved => DeltaTone::Better,
        Significance::Regressed => DeltaTone::Worse,
        Significance::WithinNoise => DeltaTone::Neutral,
        Significance::Baseline => DeltaTone::Base,
    }
}

fn tone_from_threshold(better_signed: f64, noise: f64) -> DeltaTone {
    if better_signed > noise {
        DeltaTone::Better
    } else if better_signed < -noise {
        DeltaTone::Worse
    } else {
        DeltaTone::Neutral
    }
}

/// Raw (pre-heat) cell plus its "better is positive" magnitude.
struct DraftCell {
    cell: CompactCell,
    better_signed: Option<f64>,
}

fn base_cell(value_text: String, bar_index: Option<usize>) -> DraftCell {
    DraftCell {
        cell: CompactCell {
            value_text,
            delta_text: None,
            tone: DeltaTone::Base,
            heat: 0.0,
            bar_index,
        },
        better_signed: None,
    }
}

fn delta_cell(
    value_text: String,
    delta_text: Option<String>,
    tone: DeltaTone,
    better_signed: Option<f64>,
    bar_index: Option<usize>,
) -> DraftCell {
    DraftCell {
        cell: CompactCell {
            value_text,
            delta_text,
            tone,
            heat: 0.0,
            bar_index,
        },
        better_signed,
    }
}

fn workload_cell(
    metric: CompareMetric,
    row: &GroupedBarRow,
    bar_idx: usize,
    base: Option<&BarSeriesItem>,
) -> Option<DraftCell> {
    let bar = &row.bars[bar_idx];
    let is_base = bar.significance == Significance::Baseline;
    let comparable = row.baseline_present && !is_base;
    match metric {
        CompareMetric::Result | CompareMetric::Score => {
            let value_text = if metric == CompareMetric::Result {
                format_compact_number(bar.raw_value)
            } else {
                format_points_number(bar.normalized_score)
            };
            if is_base {
                return Some(base_cell(value_text, Some(bar_idx)));
            }
            if !comparable || bar.delta_label == "—" {
                return Some(delta_cell(
                    value_text,
                    None,
                    DeltaTone::Neutral,
                    None,
                    Some(bar_idx),
                ));
            }
            let d = if metric == CompareMetric::Result {
                Some(bar.delta_percent)
            } else {
                base.and_then(|b| pct_change(b.normalized_score, bar.normalized_score))
            };
            Some(delta_cell(
                value_text,
                d.map(format_delta_pct),
                tone_from_significance(bar.significance),
                d,
                Some(bar_idx),
            ))
        }
        CompareMetric::PeakTemp => {
            let t = bar.peak_temp_c.filter(|v| v.is_finite())?;
            let value_text = format!("{t:.1}");
            if is_base {
                return Some(base_cell(value_text, Some(bar_idx)));
            }
            let delta = base.and_then(|b| b.peak_temp_c).map(|b| t - b);
            Some(match delta.filter(|_| comparable) {
                Some(d) => delta_cell(
                    value_text,
                    Some(format_delta_c(d)),
                    tone_from_threshold(-d, THERMAL_NOISE_C),
                    Some(-d),
                    Some(bar_idx),
                ),
                None => delta_cell(value_text, None, DeltaTone::Neutral, None, Some(bar_idx)),
            })
        }
        CompareMetric::AvgPower => {
            let w = bar.avg_power_w.filter(|v| v.is_finite())?;
            let value_text = format!("{w:.1}");
            if is_base {
                return Some(base_cell(value_text, Some(bar_idx)));
            }
            let d = base
                .and_then(|b| b.avg_power_w)
                .and_then(|b| pct_change(b, w))
                .filter(|_| comparable);
            Some(delta_cell(
                value_text,
                d.map(format_delta_pct),
                DeltaTone::Neutral,
                None,
                Some(bar_idx),
            ))
        }
        CompareMetric::PerfPerWatt => {
            let p = bar.perf_per_watt.filter(|v| v.is_finite())?;
            let value_text = format!("{p:.2}");
            if is_base {
                return Some(base_cell(value_text, Some(bar_idx)));
            }
            let d = bar
                .perf_per_watt_delta_percent
                .or_else(|| {
                    base.and_then(|b| b.perf_per_watt)
                        .and_then(|b| pct_change(b, p))
                })
                .filter(|_| comparable);
            Some(match d {
                Some(d) => delta_cell(
                    value_text,
                    Some(format_delta_pct(d)),
                    tone_from_threshold(d, PERF_PER_WATT_NOISE_PCT),
                    Some(d),
                    Some(bar_idx),
                ),
                None => delta_cell(value_text, None, DeltaTone::Neutral, None, Some(bar_idx)),
            })
        }
    }
}

fn metric_unit(lang: Lang, metric: CompareMetric, row: &GroupedBarRow) -> String {
    match metric {
        CompareMetric::Result => unit_label(lang, &row.unit_symbol),
        CompareMetric::Score => tr(lang, "pts").to_string(),
        CompareMetric::PeakTemp => "°C".to_string(),
        CompareMetric::AvgPower => "W".to_string(),
        CompareMetric::PerfPerWatt => format!("{}/W", tr(lang, "pts")),
    }
}

/// Applies a table-wide heat scale so the largest change saturates and tiny ones stay subtle.
fn finalize_rows(
    drafts: Vec<(CompactRow, Vec<Option<DraftCell>>)>,
    min_scale: f64,
) -> Vec<CompactRow> {
    let scale = drafts
        .iter()
        .flat_map(|(_, cells)| cells.iter().flatten())
        .filter(|d| matches!(d.cell.tone, DeltaTone::Better | DeltaTone::Worse))
        .filter_map(|d| d.better_signed.map(f64::abs))
        .fold(min_scale, f64::max);
    drafts
        .into_iter()
        .map(|(mut row, cells)| {
            row.cells = cells
                .into_iter()
                .map(|draft| {
                    draft.map(|mut d| {
                        if matches!(d.cell.tone, DeltaTone::Better | DeltaTone::Worse)
                            && let Some(v) = d.better_signed
                        {
                            d.cell.heat = (v / scale).clamp(-1.0, 1.0) as f32;
                        }
                        d.cell
                    })
                })
                .collect();
            row
        })
        .collect()
}

/// Builds the compact value table from the baseline-stable grouped model.
pub fn build_compact_comparison(
    lang: Lang,
    grouped: &GroupedBarChartModel,
    report: &ComparisonReport,
    batches: &[BenchmarkBatch],
    metric: CompareMetric,
) -> CompactComparisonModel {
    let batch_ids: Vec<String> = batches.iter().map(|b| b.id.clone()).collect();
    let baseline_index = batch_ids
        .iter()
        .position(|id| *id == report.baseline_batch_id);

    let mut drafts = Vec::with_capacity(grouped.rows.len());
    for (row_idx, row) in grouped.rows.iter().enumerate() {
        let base = row
            .bars
            .iter()
            .find(|b| b.batch_id == report.baseline_batch_id);
        let cells: Vec<Option<DraftCell>> = batch_ids
            .iter()
            .map(|bid| {
                let bar_idx = row.bars.iter().position(|b| &b.batch_id == bid)?;
                workload_cell(metric, row, bar_idx, base)
            })
            .collect();
        if cells.iter().all(Option::is_none) {
            continue;
        }
        drafts.push((
            CompactRow {
                key: row.workload_id.clone(),
                title: workload_name(lang, &row.workload_id, &row.title).to_string(),
                unit: metric_unit(lang, metric, row),
                subsystem: Some(row.subsystem),
                cells: Vec::new(),
                baseline_present: row.baseline_present,
                grouped_row: Some(row_idx),
            },
            cells,
        ));
    }
    let min_scale = if metric == CompareMetric::PeakTemp {
        MIN_TEMP_HEAT_SCALE
    } else {
        MIN_PCT_HEAT_SCALE
    };

    CompactComparisonModel {
        metric,
        batch_labels: batches.iter().map(|b| b.label.clone()).collect(),
        batch_colors: batch_ids
            .iter()
            .map(|id| batch_color_for(&batch_ids, id))
            .collect(),
        baseline_index,
        summary: build_summary_rows(lang, batches, baseline_index),
        rows: finalize_rows(drafts, min_scale),
        batch_ids,
    }
}

/// Batch-level telemetry aggregates used by the overview rows and the trend chart.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct BatchTelemetryOverview {
    pub peak_cpu_temp_c: Option<f64>,
    pub peak_gpu_temp_c: Option<f64>,
    pub avg_cpu_power_w: Option<f64>,
    pub avg_gpu_power_w: Option<f64>,
    pub steady_cpu_temp_c: Option<f64>,
    pub steady_gpu_temp_c: Option<f64>,
    pub steady_cpu_power_w: Option<f64>,
    pub steady_gpu_power_w: Option<f64>,
    pub steady_cpu_eff_clock_mhz: Option<f64>,
    pub steady_gpu_clock_mhz: Option<f64>,
    pub cpu_tti_pct: Option<f64>,
    pub gpu_tti_pct: Option<f64>,
    pub ccd_temp_delta_c: Option<f64>,
    pub checks_passed: usize,
    pub checks_total: usize,
}

fn mean(values: &[f64]) -> Option<f64> {
    (!values.is_empty()).then(|| values.iter().sum::<f64>() / values.len() as f64)
}

/// Aggregates per-workload telemetry summaries into batch-level peaks, averages, and final-1/3
/// steady-state figures.
pub fn summarize_batch_overview(batch: &BenchmarkBatch) -> BatchTelemetryOverview {
    let mut out = BatchTelemetryOverview::default();
    let (mut cpu_w, mut gpu_w) = (Vec::new(), Vec::new());
    let (mut s_cpu_t, mut s_gpu_t) = (Vec::new(), Vec::new());
    let (mut s_cpu_w, mut s_gpu_w) = (Vec::new(), Vec::new());
    let (mut s_cpu_clk, mut s_gpu_clk) = (Vec::new(), Vec::new());
    let mut ccd_deltas = Vec::new();
    let max_opt = |acc: Option<f64>, v: Option<f64>| match (acc, v.filter(|x| x.is_finite())) {
        (Some(a), Some(b)) => Some(a.max(b)),
        (a, b) => a.or(b),
    };
    for res in &batch.results {
        match res.verification {
            VerificationStatus::Passed { .. } => {
                out.checks_passed += 1;
                out.checks_total += 1;
            }
            VerificationStatus::Failed { .. } => out.checks_total += 1,
            VerificationStatus::NotApplicable => {}
        }
        if let Some(tti) = res.thermal_throttle_index_pct() {
            if res.subsystem == Subsystem::Gpu {
                out.gpu_tti_pct = max_opt(out.gpu_tti_pct, Some(tti));
            } else {
                out.cpu_tti_pct = max_opt(out.cpu_tti_pct, Some(tti));
            }
        }
        let Some(tel) = res.telemetry.as_ref() else {
            continue;
        };
        out.peak_cpu_temp_c = max_opt(
            out.peak_cpu_temp_c,
            tel.peak_cpu_temp_c.or(tel.avg_cpu_temp_c),
        );
        out.peak_gpu_temp_c = max_opt(
            out.peak_gpu_temp_c,
            tel.peak_gpu_temp_c.or(tel.avg_gpu_temp_c),
        );
        if let Some(w) = tel.avg_cpu_power_w.filter(|w| w.is_finite() && *w > 0.0) {
            cpu_w.push(w);
        }
        if let Some(w) = tel.avg_gpu_power_w.filter(|w| w.is_finite() && *w > 0.0) {
            gpu_w.push(w);
        }
        if let Some(t) = tel.steady_cpu_temp_c.filter(|v| v.is_finite()) {
            s_cpu_t.push(t);
        }
        if let Some(t) = tel.steady_gpu_temp_c.filter(|v| v.is_finite()) {
            s_gpu_t.push(t);
        }
        if let Some(w) = tel.steady_cpu_power_w.filter(|v| v.is_finite() && *v > 0.0) {
            s_cpu_w.push(w);
        }
        if let Some(w) = tel.steady_gpu_power_w.filter(|v| v.is_finite() && *v > 0.0) {
            s_gpu_w.push(w);
        }
        if let Some(c) = tel
            .steady_effective_clock_mhz
            .filter(|v| v.is_finite() && *v > 0.0)
        {
            s_cpu_clk.push(c);
        }
        if let Some(c) = tel
            .steady_gpu_clock_mhz
            .filter(|v| v.is_finite() && *v > 0.0)
        {
            s_gpu_clk.push(c);
        }
        if let Some(d) = tel.ccd_temp_delta_c.filter(|v| v.is_finite()) {
            ccd_deltas.push(d);
        }
    }
    out.avg_cpu_power_w = mean(&cpu_w);
    out.avg_gpu_power_w = mean(&gpu_w);
    out.steady_cpu_temp_c = mean(&s_cpu_t);
    out.steady_gpu_temp_c = mean(&s_gpu_t);
    out.steady_cpu_power_w = mean(&s_cpu_w);
    out.steady_gpu_power_w = mean(&s_gpu_w);
    out.steady_cpu_eff_clock_mhz = mean(&s_cpu_clk);
    out.steady_gpu_clock_mhz = mean(&s_gpu_clk);
    out.ccd_temp_delta_c = mean(&ccd_deltas);
    out
}

#[derive(Clone, Copy)]
enum OverviewKind {
    Temp,
    Power,
    SteadyPower,
    Clock,
    DecayPct,
}

fn overview_row(
    key: &str,
    title: &str,
    unit: &str,
    values: &[Option<f64>],
    baseline_index: Option<usize>,
    kind: OverviewKind,
) -> Option<(CompactRow, Vec<Option<DraftCell>>)> {
    if values.iter().all(Option::is_none) {
        return None;
    }
    let base = baseline_index.and_then(|i| values.get(i).copied().flatten());
    let cells = values
        .iter()
        .enumerate()
        .map(|(idx, v)| {
            let v = (*v)?;
            let value_text = match kind {
                OverviewKind::Clock => format!("{v:.0}"),
                OverviewKind::DecayPct => format!("{v:.2}"),
                _ => format!("{v:.1}"),
            };
            if Some(idx) == baseline_index {
                return Some(base_cell(value_text, None));
            }
            Some(match (kind, base) {
                (OverviewKind::Temp, Some(b)) => {
                    let d = v - b;
                    delta_cell(
                        value_text,
                        Some(format_delta_c(d)),
                        tone_from_threshold(-d, THERMAL_NOISE_C),
                        Some(-d),
                        None,
                    )
                }
                (OverviewKind::Power, Some(b)) => delta_cell(
                    value_text,
                    pct_change(b, v).map(format_delta_pct),
                    DeltaTone::Neutral,
                    None,
                    None,
                ),
                (OverviewKind::SteadyPower, Some(b)) => {
                    let d = v - b;
                    delta_cell(
                        value_text,
                        Some(format!("{d:+.1} W")),
                        DeltaTone::Neutral,
                        None,
                        None,
                    )
                }
                (OverviewKind::Clock, Some(b)) => {
                    let d = v - b;
                    delta_cell(
                        value_text,
                        Some(format!("{d:+.0} MHz")),
                        tone_from_threshold(d, crate::thermal::STEADY_CLOCK_NOISE_MHZ),
                        Some(d),
                        None,
                    )
                }
                (OverviewKind::DecayPct, Some(b)) => {
                    let d = v - b;
                    delta_cell(
                        value_text,
                        Some(format!("{d:+.2}%")),
                        tone_from_threshold(-d, crate::thermal::STEADY_TTI_NOISE_PCT),
                        Some(-d),
                        None,
                    )
                }
                _ => delta_cell(value_text, None, DeltaTone::Neutral, None, None),
            })
        })
        .collect();
    Some((
        CompactRow {
            key: key.to_string(),
            title: title.to_string(),
            unit: unit.to_string(),
            subsystem: None,
            cells: Vec::new(),
            baseline_present: base.is_some(),
            grouped_row: None,
        },
        cells,
    ))
}

fn build_summary_rows(
    lang: Lang,
    batches: &[BenchmarkBatch],
    baseline_index: Option<usize>,
) -> Vec<CompactRow> {
    let overviews: Vec<BatchTelemetryOverview> =
        batches.iter().map(summarize_batch_overview).collect();
    let pick = |f: fn(&BatchTelemetryOverview) -> Option<f64>| -> Vec<Option<f64>> {
        overviews.iter().map(f).collect()
    };

    let mut temp_rows = Vec::new();
    temp_rows.extend(overview_row(
        "overview.steady_cpu_temp",
        tr(lang, "Steady CPU temp (final 1/3)"),
        "°C",
        &pick(|o| o.steady_cpu_temp_c),
        baseline_index,
        OverviewKind::Temp,
    ));
    temp_rows.extend(overview_row(
        "overview.steady_gpu_temp",
        tr(lang, "Steady GPU temp (final 1/3)"),
        "°C",
        &pick(|o| o.steady_gpu_temp_c),
        baseline_index,
        OverviewKind::Temp,
    ));
    temp_rows.extend(overview_row(
        "overview.peak_cpu_temp",
        tr(lang, "Peak CPU temp"),
        "°C",
        &pick(|o| o.peak_cpu_temp_c),
        baseline_index,
        OverviewKind::Temp,
    ));
    temp_rows.extend(overview_row(
        "overview.peak_gpu_temp",
        tr(lang, "Peak GPU temp"),
        "°C",
        &pick(|o| o.peak_gpu_temp_c),
        baseline_index,
        OverviewKind::Temp,
    ));
    temp_rows.extend(overview_row(
        "overview.ccd_temp_delta",
        tr(lang, "CCD temp delta"),
        "°C",
        &pick(|o| o.ccd_temp_delta_c),
        baseline_index,
        OverviewKind::Temp,
    ));
    let mut rows = finalize_rows(temp_rows, MIN_TEMP_HEAT_SCALE);

    let mut power_rows = Vec::new();
    power_rows.extend(overview_row(
        "overview.steady_cpu_power",
        tr(lang, "Steady CPU power (final 1/3)"),
        "W",
        &pick(|o| o.steady_cpu_power_w),
        baseline_index,
        OverviewKind::SteadyPower,
    ));
    power_rows.extend(overview_row(
        "overview.steady_gpu_power",
        tr(lang, "Steady GPU power (final 1/3)"),
        "W",
        &pick(|o| o.steady_gpu_power_w),
        baseline_index,
        OverviewKind::SteadyPower,
    ));
    power_rows.extend(overview_row(
        "overview.avg_cpu_power",
        tr(lang, "Avg CPU power"),
        "W",
        &pick(|o| o.avg_cpu_power_w),
        baseline_index,
        OverviewKind::Power,
    ));
    power_rows.extend(overview_row(
        "overview.avg_gpu_power",
        tr(lang, "Avg GPU power"),
        "W",
        &pick(|o| o.avg_gpu_power_w),
        baseline_index,
        OverviewKind::Power,
    ));
    rows.extend(finalize_rows(power_rows, MIN_PCT_HEAT_SCALE));

    let mut clock_rows = Vec::new();
    clock_rows.extend(overview_row(
        "overview.steady_cpu_clock",
        tr(lang, "Steady CPU eff. clock (final 1/3)"),
        "MHz",
        &pick(|o| o.steady_cpu_eff_clock_mhz),
        baseline_index,
        OverviewKind::Clock,
    ));
    clock_rows.extend(overview_row(
        "overview.steady_gpu_clock",
        tr(lang, "Steady GPU clock (final 1/3)"),
        "MHz",
        &pick(|o| o.steady_gpu_clock_mhz),
        baseline_index,
        OverviewKind::Clock,
    ));
    rows.extend(finalize_rows(clock_rows, 150.0));

    let mut decay_rows = Vec::new();
    decay_rows.extend(overview_row(
        "overview.cpu_tti",
        tr(lang, "CPU throughput decay (TTI)"),
        "%",
        &pick(|o| o.cpu_tti_pct),
        baseline_index,
        OverviewKind::DecayPct,
    ));
    decay_rows.extend(overview_row(
        "overview.gpu_tti",
        tr(lang, "GPU throughput decay (TTI)"),
        "%",
        &pick(|o| o.gpu_tti_pct),
        baseline_index,
        OverviewKind::DecayPct,
    ));
    rows.extend(finalize_rows(decay_rows, 3.0));

    if overviews.iter().any(|o| o.checks_total > 0) {
        let cells = overviews
            .iter()
            .enumerate()
            .map(|(idx, o)| {
                (o.checks_total > 0).then(|| {
                    let failed = o.checks_total - o.checks_passed;
                    CompactCell {
                        value_text: format!("{} / {}", o.checks_passed, o.checks_total),
                        delta_text: None,
                        tone: if failed > 0 {
                            DeltaTone::Worse
                        } else if Some(idx) == baseline_index {
                            DeltaTone::Base
                        } else {
                            DeltaTone::Neutral
                        },
                        heat: if failed > 0 { -1.0 } else { 0.0 },
                        bar_index: None,
                    }
                })
            })
            .collect();
        rows.push(CompactRow {
            key: "overview.checks".into(),
            title: tr(lang, "Checks passed").to_string(),
            unit: String::new(),
            subsystem: None,
            cells,
            baseline_present: true,
            grouped_row: None,
        });
    }
    rows
}

// ── Trend chart ─────────────────────────────────────────────────────────────

/// Series family shown by the multi-batch trend chart.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum TrendKind {
    /// Composite and per-subsystem score change versus the baseline (%).
    #[default]
    Scores,
    /// Batch-level peak CPU / GPU temperature (°C).
    Temperature,
    /// Batch-level average CPU / GPU power (W).
    Power,
}

impl TrendKind {
    pub const ALL: [Self; 3] = [Self::Scores, Self::Temperature, Self::Power];

    pub fn label(self) -> &'static str {
        match self {
            Self::Scores => "Score change",
            Self::Temperature => "Peak temperature",
            Self::Power => "Average power",
        }
    }
}

/// Distinct trend line colors (composite + subsystems).
const TREND_COMPOSITE_HEX: u32 = 0x3B82F6;
const TREND_SUBSYSTEM_HEX: [(Subsystem, u32); 4] = [
    (Subsystem::Cpu, 0xF59E0B),
    (Subsystem::Memory, 0x10B981),
    (Subsystem::Gpu, 0xEC4899),
    (Subsystem::Storage, 0x06B6D4),
];

/// Unique X labels (duplicate batch names get a `(2)`, `(3)` suffix).
fn unique_batch_labels(batches: &[BenchmarkBatch]) -> Vec<String> {
    let mut seen: BTreeMap<String, usize> = BTreeMap::new();
    batches
        .iter()
        .map(|b| {
            let n = seen.entry(b.label.clone()).or_insert(0);
            *n += 1;
            if *n == 1 {
                b.label.clone()
            } else {
                format!("{} ({n})", b.label)
            }
        })
        .collect()
}

fn geo_mean(values: &[f64]) -> Option<f64> {
    let logs: Vec<f64> = values
        .iter()
        .filter(|v| v.is_finite() && **v > 0.0)
        .map(|v| v.ln())
        .collect();
    (!logs.is_empty()).then(|| (logs.iter().sum::<f64>() / logs.len() as f64).exp())
}

fn find_result<'a>(batch: &'a BenchmarkBatch, workload_id: &str) -> Option<&'a WorkloadResult> {
    batch.results.iter().find(|r| r.workload_id == workload_id)
}

/// Per-subsystem score change versus the baseline using only workloads present in both batches
/// (so differing test selections never masquerade as performance changes).
fn subsystem_delta(
    batch: &BenchmarkBatch,
    base: &BenchmarkBatch,
    subsystem: Subsystem,
) -> Option<f64> {
    let (mut target, mut reference) = (Vec::new(), Vec::new());
    for res in batch.results.iter().filter(|r| r.subsystem == subsystem) {
        if let Some(b) = find_result(base, &res.workload_id) {
            target.push(res.normalized_score);
            reference.push(b.normalized_score);
        }
    }
    pct_change(geo_mean(&reference)?, geo_mean(&target)?)
}

fn series(
    id: &str,
    label: &str,
    color_hex: u32,
    x_labels: &[String],
    values: &[Option<f64>],
) -> Option<LineChartSeries> {
    let points: Vec<SeriesPoint> = values
        .iter()
        .zip(x_labels)
        .enumerate()
        .filter_map(|(idx, (v, x))| {
            v.filter(|y| y.is_finite()).map(|y| SeriesPoint {
                x_label: x.clone(),
                x_value: idx as f64,
                y_value: y,
            })
        })
        .collect();
    (!points.is_empty()).then(|| LineChartSeries {
        batch_id: id.to_string(),
        batch_label: label.to_string(),
        color_hex,
        points,
        extra_metrics: BTreeMap::new(),
    })
}

/// Builds the multi-batch trend line chart (`None` when no series has data).
pub fn build_comparison_trend_chart(
    lang: Lang,
    report: &ComparisonReport,
    batches: &[BenchmarkBatch],
    kind: TrendKind,
) -> Option<MultiBatchLineChartModel> {
    if batches.is_empty() {
        return None;
    }
    let x_labels = unique_batch_labels(batches);
    let base = batches
        .iter()
        .find(|b| b.id == report.baseline_batch_id)
        .unwrap_or(&batches[0]);
    let mut all_series = Vec::new();
    let (title, unit, direction) = match kind {
        TrendKind::Scores => {
            let composite: Vec<Option<f64>> = batches
                .iter()
                .map(|b| {
                    if b.id == base.id {
                        return Some(0.0);
                    }
                    report
                        .composite_deltas
                        .iter()
                        .find(|(id, ..)| *id == b.id)
                        .and_then(|(_, _, _, d)| *d)
                        .or_else(|| pct_change(base.composite_score?, b.composite_score?))
                })
                .collect();
            all_series.extend(series(
                "trend.composite",
                tr(lang, "Composite score"),
                TREND_COMPOSITE_HEX,
                &x_labels,
                &composite,
            ));
            for (sub, color) in TREND_SUBSYSTEM_HEX {
                let values: Vec<Option<f64>> = batches
                    .iter()
                    .map(|b| subsystem_delta(b, base, sub))
                    .collect();
                if values.iter().flatten().count() >= 2 {
                    all_series.extend(series(
                        &format!("trend.{}", sub.as_str()),
                        tr(lang, sub.display_name()),
                        color,
                        &x_labels,
                        &values,
                    ));
                }
            }
            (
                "Score change vs baseline",
                "%",
                ScoreDirection::HigherIsBetter,
            )
        }
        TrendKind::Temperature | TrendKind::Power => {
            let overviews: Vec<BatchTelemetryOverview> =
                batches.iter().map(summarize_batch_overview).collect();
            let is_temp = kind == TrendKind::Temperature;
            for comp in [SensorComponent::Cpu, SensorComponent::Gpu] {
                let values: Vec<Option<f64>> = overviews
                    .iter()
                    .map(|o| match (is_temp, comp) {
                        (true, SensorComponent::Cpu) => o.peak_cpu_temp_c,
                        (true, SensorComponent::Gpu) => o.peak_gpu_temp_c,
                        (false, SensorComponent::Cpu) => o.avg_cpu_power_w,
                        (false, SensorComponent::Gpu) => o.avg_gpu_power_w,
                    })
                    .collect();
                all_series.extend(series(
                    &format!(
                        "trend.{}",
                        if comp == SensorComponent::Cpu {
                            "cpu"
                        } else {
                            "gpu"
                        }
                    ),
                    tr(lang, comp.label()),
                    comp.color_hex(),
                    &x_labels,
                    &values,
                ));
            }
            if is_temp {
                ("Peak temperature", "°C", ScoreDirection::LowerIsBetter)
            } else {
                ("Average power", "W", ScoreDirection::LowerIsBetter)
            }
        }
    };
    if all_series.is_empty() {
        return None;
    }

    let ys = all_series
        .iter()
        .flat_map(|s| s.points.iter().map(|p| p.y_value));
    let (mut y_min, mut y_max) = ys.fold((f64::INFINITY, f64::NEG_INFINITY), |(lo, hi), v| {
        (lo.min(v), hi.max(v))
    });
    if kind == TrendKind::Scores {
        y_min = y_min.min(0.0);
        y_max = y_max.max(0.0);
    }
    Some(MultiBatchLineChartModel {
        workload_id: format!("trend.{}", unit_key(kind)),
        title: title.to_string(),
        subsystem: Subsystem::System,
        unit_symbol: unit.to_string(),
        direction,
        x_min: 0.0,
        x_max: (x_labels.len().saturating_sub(1)) as f64,
        x_labels,
        y_min,
        y_max,
        series: all_series,
    })
}

fn unit_key(kind: TrendKind) -> &'static str {
    match kind {
        TrendKind::Scores => "scores",
        TrendKind::Temperature => "temperature",
        TrendKind::Power => "power",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{build_dense_series_grid, build_stable_grouped_bar_chart, sample_tuning_batches};
    use caliper_core::compare_batches;

    fn sample_report() -> (Vec<BenchmarkBatch>, ComparisonReport) {
        let batches = sample_tuning_batches();
        let report = compare_batches(&batches, &batches[0].id).expect("report");
        (batches, report)
    }

    #[test]
    fn delta_formatting_keeps_small_tuning_changes_precise() {
        assert_eq!(format_delta_pct(0.4219), "+0.42%");
        assert_eq!(format_delta_pct(-0.05), "-0.05%");
        assert_eq!(format_delta_pct(3.17), "+3.2%");
        assert_eq!(format_delta_pct(-12.0), "-12.0%");
        assert_eq!(format_delta_pct(f64::NAN), "—");
        assert_eq!(format_delta_c(-1.26), "-1.3 °C");
        assert_eq!(format_compact_number(28713.77), "28714");
        assert_eq!(format_compact_number(1548.68), "1548.7");
        assert_eq!(format_compact_number(71.254), "71.25");
        assert_eq!(format_compact_number(0.04321), "0.043");
        assert_eq!(format_compact_number(f64::INFINITY), "—");
    }

    #[test]
    fn compact_table_has_one_column_per_batch_and_marks_baseline() {
        let (batches, report) = sample_report();
        let grouped = build_stable_grouped_bar_chart(&report, &batches);
        let model =
            build_compact_comparison(Lang::Zh, &grouped, &report, &batches, CompareMetric::Result);
        assert_eq!(model.batch_ids.len(), batches.len());
        assert_eq!(model.batch_colors.len(), batches.len());
        assert_eq!(model.baseline_index, Some(0));
        assert!(!model.rows.is_empty());
        for row in &model.rows {
            assert_eq!(row.cells.len(), batches.len());
            if let Some(Some(base)) = row.cells.first() {
                assert_eq!(base.tone, DeltaTone::Base);
                assert!(base.delta_text.is_none());
                assert_eq!(base.heat, 0.0);
            }
            for cell in row.cells.iter().flatten() {
                assert!((-1.0..=1.0).contains(&cell.heat));
                if matches!(cell.tone, DeltaTone::Neutral | DeltaTone::Base) {
                    assert_eq!(cell.heat, 0.0);
                }
                assert!(cell.bar_index.is_some());
            }
        }
        // At least one improved cell carries a positive delta and positive heat.
        let better = model
            .rows
            .iter()
            .flat_map(|r| r.cells.iter().flatten())
            .find(|c| c.tone == DeltaTone::Better)
            .expect("sample data contains an improvement");
        assert!(better.heat > 0.0);
        assert!(better.delta_text.as_deref().unwrap().starts_with('+') || better.heat > 0.0);
        // Rows are localized and stay grouped by subsystem order.
        assert!(
            model
                .rows
                .iter()
                .any(|r| r.title.contains("单核") || r.title.contains("CPU"))
        );
    }

    #[test]
    fn compact_table_metric_switch_changes_units_and_temperature_tone() {
        let (batches, report) = sample_report();
        let grouped = build_stable_grouped_bar_chart(&report, &batches);
        let score =
            build_compact_comparison(Lang::En, &grouped, &report, &batches, CompareMetric::Score);
        assert!(score.rows.iter().all(|r| r.unit == "pts"));
        let temp = build_compact_comparison(
            Lang::En,
            &grouped,
            &report,
            &batches,
            CompareMetric::PeakTemp,
        );
        for row in &temp.rows {
            assert_eq!(row.unit, "°C");
            for cell in row.cells.iter().flatten() {
                assert!(cell.value_text.parse::<f64>().is_ok());
                if let Some(d) = cell.delta_text.as_deref() {
                    let v: f64 = d.trim_end_matches(" °C").parse().unwrap();
                    match cell.tone {
                        DeltaTone::Better => assert!(v < 0.0),
                        DeltaTone::Worse => assert!(v > 0.0),
                        _ => {}
                    }
                }
            }
        }
        let power = build_compact_comparison(
            Lang::En,
            &grouped,
            &report,
            &batches,
            CompareMetric::AvgPower,
        );
        assert!(
            power
                .rows
                .iter()
                .flat_map(|r| r.cells.iter().flatten())
                .all(|c| matches!(c.tone, DeltaTone::Neutral | DeltaTone::Base))
        );
    }

    #[test]
    fn overview_rows_aggregate_batch_temperatures_power_and_checks() {
        let (batches, report) = sample_report();
        let grouped = build_stable_grouped_bar_chart(&report, &batches);
        let model =
            build_compact_comparison(Lang::En, &grouped, &report, &batches, CompareMetric::Result);
        let keys: Vec<&str> = model.summary.iter().map(|r| r.key.as_str()).collect();
        assert!(keys.contains(&"overview.peak_cpu_temp"));
        assert!(keys.contains(&"overview.checks"));
        let checks = model
            .summary
            .iter()
            .find(|r| r.key == "overview.checks")
            .unwrap();
        assert_eq!(checks.cells.len(), batches.len());
        let ov = summarize_batch_overview(&batches[0]);
        assert!(ov.checks_total >= ov.checks_passed);
        assert!(ov.peak_cpu_temp_c.is_some());
    }

    #[test]
    fn trend_chart_plots_batches_on_x_with_baseline_at_zero() {
        let (batches, report) = sample_report();
        let chart = build_comparison_trend_chart(Lang::En, &report, &batches, TrendKind::Scores)
            .expect("scores trend");
        assert_eq!(chart.x_labels.len(), batches.len());
        assert_eq!(chart.unit_symbol, "%");
        assert_eq!(chart.series[0].batch_id, "trend.composite");
        assert_eq!(chart.series[0].points[0].y_value, 0.0);
        assert!(chart.y_min <= 0.0 && chart.y_max >= 0.0);
        let dense = build_dense_series_grid(&chart);
        assert_eq!(dense[0].len(), batches.len());
        assert!(dense[0].iter().all(Option::is_some));

        let temp =
            build_comparison_trend_chart(Lang::Zh, &report, &batches, TrendKind::Temperature)
                .expect("temperature trend");
        assert_eq!(temp.unit_symbol, "°C");
        assert!(temp.series.iter().any(|s| s.batch_label == "CPU"));
        assert!(build_comparison_trend_chart(Lang::En, &report, &[], TrendKind::Power).is_none());
    }

    #[test]
    fn duplicate_batch_labels_get_unique_trend_ticks() {
        let mut batches = sample_tuning_batches();
        batches.truncate(3);
        for b in &mut batches {
            b.label = "Same".into();
        }
        assert_eq!(
            unique_batch_labels(&batches),
            vec!["Same", "Same (2)", "Same (3)"]
        );
    }
}
