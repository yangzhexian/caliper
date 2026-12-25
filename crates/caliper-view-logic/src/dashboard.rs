//! Real-time run dashboard view model (WP-504/WP-505): 500 ms live sensor buffer, display-only
//! smoothing, stabilized Y-axis domains, current/peak tiles, and four-dimension live charts.

use crate::MultiBatchLineChartModel;
use crate::i18n::{Lang, tr, trf, workload_name};
use crate::telemetry_timeline::{
    LineModelMeta, RawSeries, SensorComponent, TelemetryDimension, TelemetryTimelineMetric,
    assemble_time_model, format_clock_secs, smooth_display_values,
};
use caliper_core::{
    MAX_RUN_ROUNDS, MAX_STRESS_MINUTES, MIN_RUN_ROUNDS, MIN_STRESS_MINUTES, RunProfile,
    RunStrategy, ScoreDirection, StressIntensity, StressTarget, Subsystem, TelemetrySample,
};
use std::collections::{BTreeMap, VecDeque};

/// Unified live telemetry sampling and dashboard refresh interval (0.5 s / 500 ms).
pub const DEFAULT_LIVE_INTERVAL_MS: u64 = 500;

/// Maximum number of retained live points before the buffer halves its resolution.
pub const LIVE_BUFFER_CAPACITY: usize = 2048;

/// Full-resolution recent history kept for the smooth scrolling live chart (200 s at 500 ms),
/// independent of the whole-run buffer's adaptive downsampling.
pub const LIVE_RECENT_CAPACITY: usize = 400;

/// Base EMA smoothing weight applied to live display readouts at 500 ms cadence.
const DISPLAY_EMA_ALPHA: f64 = 0.45;
/// Accelerated EMA weight when a genuine load step exceeds 25% of the dimension's span.
const DISPLAY_EMA_STEP_ALPHA: f64 = 0.65;
/// Consecutive missing 500 ms ticks tolerated before clearing a live readout (`2` ticks = 1.0 s).
const MAX_DISPLAY_HOLD_MISSES: u8 = 2;

/// One retained live sample with its run-relative timestamp.
#[derive(Debug, Clone, PartialEq)]
pub struct LivePoint {
    pub t_ms: u64,
    pub sample: TelemetrySample,
}

/// Computes a calm, quantized Y-axis domain `(lo, hi)` for a live dashboard dimension so 0.5 s
/// refreshes never trigger jarring auto-scale renumbering. When `previous` is provided, bounds
/// expand monotonically (ratchet) for the duration of a run and reset on [`LiveTelemetryBuffer::clear`].
pub fn stabilized_dimension_domain(
    dimension: TelemetryDimension,
    raw_min: f64,
    raw_max: f64,
    previous: Option<(f64, f64)>,
) -> (f64, f64) {
    if dimension == TelemetryDimension::Utilization {
        return (0.0, 100.0);
    }
    let (r_min, r_max) = if raw_min.is_finite() && raw_max.is_finite() {
        (raw_min.min(raw_max), raw_min.max(raw_max))
    } else {
        return match dimension {
            TelemetryDimension::Temperature => (20.0, 100.0),
            TelemetryDimension::Power => (0.0, 200.0),
            TelemetryDimension::Clock => (1000.0, 6000.0),
            TelemetryDimension::Utilization => (0.0, 100.0),
        };
    };

    let (mut lo, mut hi) = match dimension {
        TelemetryDimension::Temperature => {
            let step = 10.0;
            let min_span = 40.0;
            let mut lo = (((r_min - 6.0) / step).floor() * step).max(0.0);
            let mut hi = ((r_max + 6.0) / step).ceil() * step;
            if hi - lo < min_span {
                let mid = ((r_min + r_max) * 0.5 / step).round() * step;
                lo = (mid - min_span * 0.5).max(0.0);
                hi = lo + min_span;
                if hi < r_max + 4.0 {
                    hi = ((r_max + 6.0) / step).ceil() * step;
                    lo = (hi - min_span).max(0.0);
                }
            }
            (lo, hi)
        }
        TelemetryDimension::Power => {
            let step = if r_max <= 80.0 { 25.0 } else { 50.0 };
            let min_hi = if r_max <= 40.0 { 50.0 } else { 100.0 };
            let hi = (((r_max * 1.15).max(min_hi)) / step).ceil() * step;
            (0.0, hi)
        }
        TelemetryDimension::Clock => {
            let step = 500.0;
            let min_span = 2000.0;
            let mut lo = (((r_min - 300.0) / step).floor() * step).max(0.0);
            let mut hi = ((r_max + 300.0) / step).ceil() * step;
            if hi - lo < min_span {
                let mid = ((r_min + r_max) * 0.5 / step).round() * step;
                lo = (mid - min_span * 0.5).max(0.0);
                hi = lo + min_span;
                if hi < r_max + 200.0 {
                    hi = ((r_max + 300.0) / step).ceil() * step;
                    lo = (hi - min_span).max(0.0);
                }
            }
            (lo, hi)
        }
        TelemetryDimension::Utilization => (0.0, 100.0),
    };

    if let Some((prev_lo, prev_hi)) = previous
        && prev_lo.is_finite()
        && prev_hi.is_finite()
        && prev_hi > prev_lo
    {
        lo = lo.min(prev_lo);
        hi = hi.max(prev_hi);
    }
    (lo, hi)
}

fn dimension_key(dim: TelemetryDimension) -> u8 {
    match dim {
        TelemetryDimension::Temperature => 0,
        TelemetryDimension::Power => 1,
        TelemetryDimension::Clock => 2,
        TelemetryDimension::Utilization => 3,
    }
}

fn step_jump_threshold(dim: TelemetryDimension) -> f64 {
    match dim {
        TelemetryDimension::Temperature => 12.0,
        TelemetryDimension::Power => 40.0,
        TelemetryDimension::Clock => 750.0,
        TelemetryDimension::Utilization => 25.0,
    }
}

/// Bounded live sensor history. Keeps full-run coverage at any duration by halving its
/// resolution whenever it fills up, while tracking exact raw peaks and display-only smoothing
/// state for every channel.
#[derive(Debug, Clone, Default)]
pub struct LiveTelemetryBuffer {
    points: Vec<LivePoint>,
    recent: VecDeque<LivePoint>,
    stride: u32,
    skipped: u32,
    peaks: BTreeMap<&'static str, f64>,
    display_ema: BTreeMap<&'static str, f64>,
    miss_streak: BTreeMap<&'static str, u8>,
    dim_domains: BTreeMap<u8, (f64, f64)>,
    total_seen: u64,
}

impl LiveTelemetryBuffer {
    pub fn new() -> Self {
        Self {
            stride: 1,
            ..Default::default()
        }
    }

    pub fn clear(&mut self) {
        *self = Self::new();
    }

    pub fn len(&self) -> usize {
        self.points.len()
    }

    pub fn is_empty(&self) -> bool {
        self.points.is_empty() && self.recent.is_empty()
    }

    /// Total samples pushed (including ones dropped by downsampling).
    pub fn total_seen(&self) -> u64 {
        self.total_seen
    }

    pub fn points(&self) -> &[LivePoint] {
        &self.points
    }

    /// Most recent sample (always exact, never downsampled). The recent ring holds every pushed
    /// sample, so its tail is the latest sample without storing an extra clone.
    pub fn latest(&self) -> Option<&TelemetrySample> {
        self.recent.back().map(|p| &p.sample)
    }

    /// Exact peak observed for `metric` over the whole run (never altered by visual smoothing).
    pub fn peak(&self, metric: TelemetryTimelineMetric) -> Option<f64> {
        self.peaks.get(metric.id()).copied()
    }

    /// Smoothed live display reading for `metric` (EMA with short-dropout hold for calm UI).
    pub fn display_value(&self, metric: TelemetryTimelineMetric) -> Option<f64> {
        self.display_ema.get(metric.id()).copied()
    }

    /// Sticky stabilized Y-axis domain `(lo, hi)` for `dimension`.
    pub fn stabilized_domain(&self, dimension: TelemetryDimension) -> (f64, f64) {
        if dimension == TelemetryDimension::Utilization {
            return (0.0, 100.0);
        }
        self.dim_domains
            .get(&dimension_key(dimension))
            .copied()
            .unwrap_or_else(|| stabilized_dimension_domain(dimension, f64::NAN, f64::NAN, None))
    }

    /// Appends a sample captured `t_ms` after run start. Per-core vectors are dropped to keep the
    /// buffer small. Raw values and exact peaks are preserved untouched; visual EMA and stabilized
    /// axis ranges are updated alongside.
    pub fn push(&mut self, t_ms: u64, mut sample: TelemetrySample) {
        if self.stride == 0 {
            self.stride = 1;
        }
        sample.per_core_util_pct = Vec::new();
        sample.per_core_clock_mhz = Vec::new();
        self.total_seen += 1;

        // Extract every channel once per sample; peaks, display EMA, and the stabilized
        // dimension domains below all reuse this fixed-size table instead of re-probing fields.
        let mut values = [None; TelemetryTimelineMetric::ALL.len()];
        for (slot, metric) in values.iter_mut().zip(TelemetryTimelineMetric::ALL) {
            *slot = metric.extract(&sample);
        }

        for (metric, value) in TelemetryTimelineMetric::ALL.into_iter().zip(values) {
            let key = metric.id();
            if let Some(v) = value {
                let entry = self.peaks.entry(key).or_insert(v);
                if v > *entry {
                    *entry = v;
                }
                let next_ema = match self.display_ema.get(key).copied() {
                    Some(prev) => {
                        let alpha = if (v - prev).abs() >= step_jump_threshold(metric.dimension()) {
                            DISPLAY_EMA_STEP_ALPHA
                        } else {
                            DISPLAY_EMA_ALPHA
                        };
                        prev + alpha * (v - prev)
                    }
                    None => v,
                };
                self.display_ema.insert(key, next_ema);
                self.miss_streak.insert(key, 0);
            } else {
                let misses = self.miss_streak.entry(key).or_insert(0);
                *misses = misses.saturating_add(1);
                if *misses > MAX_DISPLAY_HOLD_MISSES {
                    self.display_ema.remove(key);
                }
            }
        }

        for dim in TelemetryDimension::ALL {
            let mut lo = f64::INFINITY;
            let mut hi = f64::NEG_INFINITY;
            for (metric, value) in TelemetryTimelineMetric::ALL.into_iter().zip(values) {
                if metric.dimension() == dim
                    && let Some(v) = value
                {
                    lo = lo.min(v);
                    hi = hi.max(v);
                }
            }
            if lo.is_finite() && hi.is_finite() {
                let dk = dimension_key(dim);
                let prev = self.dim_domains.get(&dk).copied();
                let next = stabilized_dimension_domain(dim, lo, hi, prev);
                self.dim_domains.insert(dk, next);
            }
        }

        self.recent.push_back(LivePoint { t_ms, sample });
        while self.recent.len() > LIVE_RECENT_CAPACITY {
            self.recent.pop_front();
        }

        self.skipped += 1;
        if self.skipped < self.stride {
            return;
        }
        self.skipped = 0;
        // Clone only the (small, per-core-stripped) sample that survives downsampling.
        let downsampled = self
            .recent
            .back()
            .map(|p| p.sample.clone())
            .expect("sample was just pushed");
        self.points.push(LivePoint {
            t_ms,
            sample: downsampled,
        });
        if self.points.len() >= LIVE_BUFFER_CAPACITY {
            let mut keep = 0_usize;
            self.points.retain(|_| {
                keep += 1;
                keep % 2 == 1
            });
            self.stride = self.stride.saturating_mul(2);
        }
    }

    /// Raw `(seconds since run start, value)` points for `metric`.
    pub fn series(&self, metric: TelemetryTimelineMetric) -> Vec<(f64, f64)> {
        self.points
            .iter()
            .filter_map(|p| {
                metric
                    .extract(&p.sample)
                    .map(|v| (p.t_ms as f64 / 1000.0, v))
            })
            .collect()
    }

    /// Downsampled raw value history (at most `max_points` samples).
    pub fn sparkline_values(&self, metric: TelemetryTimelineMetric, max_points: usize) -> Vec<f64> {
        let raw: Vec<f64> = self
            .points
            .iter()
            .filter_map(|p| metric.extract(&p.sample))
            .collect();
        let cap = max_points.max(2);
        if raw.len() <= cap {
            return raw;
        }
        let step = (raw.len() - 1) as f64 / (cap - 1) as f64;
        (0..cap)
            .map(|i| raw[((i as f64 * step).round() as usize).min(raw.len() - 1)])
            .collect()
    }

    /// Smooth, display-only value history for KPI sparklines (zero-overshoot binomial filter).
    pub fn smoothed_sparkline_values(
        &self,
        metric: TelemetryTimelineMetric,
        max_points: usize,
    ) -> Vec<f64> {
        let raw = self.sparkline_values(metric, max_points);
        smooth_display_values(&raw, 2)
    }

    /// `true` when any retained or latest sample has a reading for `metric`.
    pub fn has_metric(&self, metric: TelemetryTimelineMetric) -> bool {
        self.peaks.contains_key(metric.id())
    }

    /// Full-resolution recent `(t_ms, value)` points for `metric` (never downsampled), used by
    /// the smooth scrolling live chart.
    pub fn recent_series(&self, metric: TelemetryTimelineMetric) -> Vec<(f64, f64)> {
        self.recent
            .iter()
            .filter_map(|p| metric.extract(&p.sample).map(|v| (p.t_ms as f64, v)))
            .collect()
    }

    /// Run-relative timestamp of the most recent sample.
    pub fn latest_t_ms(&self) -> Option<u64> {
        self.recent.back().map(|p| p.t_ms)
    }
}

/// Current (display-smoothed), raw current, exact peak, and normalized level fill for one live channel.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LiveReading {
    pub metric: TelemetryTimelineMetric,
    /// EMA-smoothed current value for calm 0.5 s dashboard readout.
    pub current: Option<f64>,
    /// Unmodified latest raw reading from the sensor backend.
    pub raw_current: Option<f64>,
    /// Exact unmodified peak observed over the run.
    pub peak: Option<f64>,
    /// Normalized bar fill fraction `0.0..=1.0` on the dimension's stabilized domain.
    pub fill_ratio: f32,
}

impl LiveReading {
    pub fn available(&self) -> bool {
        self.current.is_some() || self.raw_current.is_some() || self.peak.is_some()
    }
}

/// Current/peak readings for every channel of `dimension` (CPU, GPU order).
pub fn live_readings(
    buffer: &LiveTelemetryBuffer,
    dimension: TelemetryDimension,
) -> Vec<LiveReading> {
    let (dom_lo, dom_hi) = buffer.stabilized_domain(dimension);
    let span = (dom_hi - dom_lo).max(1e-6);
    dimension
        .metrics()
        .iter()
        .map(|&metric| {
            let raw_current = buffer.latest().and_then(|s| metric.extract(s));
            let current = buffer.display_value(metric).or(raw_current);
            let fill_ratio = current
                .map(|v| (((v - dom_lo) / span).clamp(0.0, 1.0)) as f32)
                .unwrap_or(0.0);
            LiveReading {
                metric,
                current,
                raw_current,
                peak: buffer.peak(metric),
                fill_ratio,
            }
        })
        .collect()
}

/// Formats a live reading with its unit (`71 °C`, `186 W`, `4.85 GHz`, `97%`), or `—`.
pub fn format_live_value(metric: TelemetryTimelineMetric, value: Option<f64>) -> String {
    let Some(v) = value.filter(|v| v.is_finite()) else {
        return "—".to_string();
    };
    match metric.dimension() {
        TelemetryDimension::Temperature => format!("{v:.0} °C"),
        TelemetryDimension::Power => format!("{v:.0} W"),
        TelemetryDimension::Clock if v >= 1000.0 => format!("{:.2} GHz", v / 1000.0),
        TelemetryDimension::Clock => format!("{v:.0} MHz"),
        TelemetryDimension::Utilization => format!("{v:.0}%"),
    }
}

/// Smooth live line chart for `dimension` with one series per hardware component,
/// stabilized Y-axis bounds, short-gap bridging, and exact raw peak annotations.
pub fn build_live_dimension_chart(
    lang: Lang,
    buffer: &LiveTelemetryBuffer,
    dimension: TelemetryDimension,
) -> Option<MultiBatchLineChartModel> {
    let raw: Vec<RawSeries> = dimension
        .metrics()
        .iter()
        .map(|&metric| {
            let component = metric.component();
            RawSeries {
                id: metric.id().to_string(),
                label: tr(lang, component.label()).to_string(),
                color_hex: component.color_hex(),
                points: buffer.series(metric),
                raw_peak: buffer.peak(metric),
            }
        })
        .collect();
    let direction = match dimension {
        TelemetryDimension::Clock | TelemetryDimension::Utilization => {
            ScoreDirection::HigherIsBetter
        }
        _ => ScoreDirection::LowerIsBetter,
    };
    let known_ticks_secs: Vec<f64> = buffer
        .points()
        .iter()
        .map(|p| p.t_ms as f64 / 1000.0)
        .collect();
    let mut model = assemble_time_model(
        raw,
        LineModelMeta {
            workload_id: format!("live.{}", dimension.label().to_ascii_lowercase()),
            title: dimension.label().to_string(),
            subsystem: Subsystem::System,
            unit_symbol: dimension.unit_symbol().to_string(),
            direction,
            smooth_passes: 2,
            max_gap_bridge: 2,
            known_ticks_secs,
        },
    )?;
    let (y_min, y_max) = buffer.stabilized_domain(dimension);
    model.y_min = y_min;
    model.y_max = y_max;
    Some(model)
}

/// Progress, status, and timing text for the run dashboard.
#[derive(Debug, Clone, PartialEq)]
pub struct DashboardProgress {
    /// `0.0..=100.0`.
    pub percent: f32,
    pub status_text: String,
    /// `3 / 7` (workload position within the current pass).
    pub step_label: String,
    /// `Pass 2` for stress loops.
    pub pass_label: Option<String>,
    /// `12:04` or `12:04 / 30:00` for stress loops.
    pub time_label: String,
    /// `Remaining 17:56` for stress loops.
    pub remaining_label: Option<String>,
}

/// Inputs describing the run state for [`compute_dashboard_progress`].
#[derive(Debug, Clone, Copy)]
pub struct DashboardState<'a> {
    pub strategy: RunStrategy,
    pub workload_id: Option<&'a str>,
    pub step: usize,
    pub total: usize,
    pub pass: u32,
    pub elapsed_ms: u64,
    pub running: bool,
    pub completed: bool,
}

pub fn compute_dashboard_progress(lang: Lang, st: DashboardState<'_>) -> DashboardProgress {
    let elapsed_secs = st.elapsed_ms / 1000;
    let target = st.strategy.stress_duration_secs();
    let time_label = match target {
        Some(t) => format!(
            "{} / {}",
            format_clock_secs(elapsed_secs.min(t)),
            format_clock_secs(t)
        ),
        None => format_clock_secs(elapsed_secs),
    };
    let total = st.total;
    let step = st.step.min(total);
    let step_label =
        if total > 0 && (st.running || st.completed) && !(target.is_some() && total <= 1) {
            format!("{} / {total}", if st.completed { total } else { step })
        } else {
            String::new()
        };
    let pass_label = (target.is_some() && st.pass > 0).then(|| trf(lang, "Pass {0}", &[&st.pass]));

    if st.completed {
        return DashboardProgress {
            percent: 100.0,
            status_text: tr(lang, "Completed").to_string(),
            step_label,
            pass_label,
            time_label: format_clock_secs(elapsed_secs),
            remaining_label: None,
        };
    }
    if !st.running {
        return DashboardProgress {
            percent: 0.0,
            status_text: tr(lang, "Ready").to_string(),
            step_label,
            pass_label: None,
            time_label,
            remaining_label: None,
        };
    }

    let percent = match target {
        Some(t) => ((st.elapsed_ms as f64 / (t as f64 * 1000.0)) * 100.0).clamp(0.0, 99.5) as f32,
        None if total > 0 => {
            ((step.saturating_sub(1) as f32 / total as f32) * 100.0).clamp(0.0, 99.0)
        }
        None => 0.0,
    };
    let status_text = match st.workload_id.map(str::trim).filter(|s| !s.is_empty()) {
        Some(wid) => trf(lang, "Running {0}", &[&workload_name(lang, wid, wid)]),
        None => tr(lang, "Preparing…").to_string(),
    };
    let remaining_label = target.map(|t| {
        trf(
            lang,
            "Remaining {0}",
            &[&format_clock_secs(t.saturating_sub(elapsed_secs))],
        )
    });

    DashboardProgress {
        percent,
        status_text,
        step_label,
        pass_label,
        time_label,
        remaining_label,
    }
}

/// Short localized description of a run strategy (`3 rounds per test`, `Stress test 30 min`).
pub fn describe_run_strategy(
    lang: Lang,
    strategy: RunStrategy,
    preset_iterations: usize,
) -> String {
    match strategy {
        RunStrategy::Quick => tr(lang, "Quick pass").to_string(),
        RunStrategy::Standard | RunStrategy::Rounds { .. } => trf(
            lang,
            "{0} rounds per test",
            &[&strategy.iterations(preset_iterations)],
        ),
        RunStrategy::Stress { duration_secs } => trf(
            lang,
            "Stress test {0} min",
            &[&(duration_secs.div_ceil(60))],
        ),
    }
}

/// Localized dedicated stress-test title (`CPU + GPU stress test`).
pub fn stress_test_title(lang: Lang, target: StressTarget) -> String {
    trf(lang, "{0} stress test", &[&tr(lang, target.label())])
}

/// Localized dedicated stress-test title including optional CPU intensity tier.
pub fn stress_test_title_with_intensity(
    lang: Lang,
    target: StressTarget,
    intensity: Option<StressIntensity>,
) -> String {
    match intensity.filter(|_| target.includes_cpu()) {
        Some(tier) => trf(
            lang,
            "{0} stress test ({1})",
            &[&tr(lang, target.label()), &tr(lang, tier.label())],
        ),
        None => stress_test_title(lang, target),
    }
}

/// Localized dedicated stress-test description with duration (`GPU stress test 10 min`).
pub fn describe_stress_run(lang: Lang, target: StressTarget, duration_secs: u64) -> String {
    trf(
        lang,
        "{0} stress test {1} min",
        &[&tr(lang, target.label()), &duration_secs.div_ceil(60)],
    )
}

/// Localized dedicated stress-test description including CPU intensity tier and duration.
pub fn describe_stress_run_with_intensity(
    lang: Lang,
    target: StressTarget,
    intensity: Option<StressIntensity>,
    duration_secs: u64,
) -> String {
    match intensity.filter(|_| target.includes_cpu()) {
        Some(tier) => trf(
            lang,
            "{0} stress test ({1}) {2} min",
            &[
                &tr(lang, target.label()),
                &tr(lang, tier.label()),
                &duration_secs.div_ceil(60),
            ],
        ),
        None => describe_stress_run(lang, target, duration_secs),
    }
}

/// Short localized description of a persisted run profile for batch lists, or `None` for
/// standard runs (nothing noteworthy to show).
pub fn describe_run_profile(lang: Lang, profile: Option<&RunProfile>) -> Option<String> {
    let p = profile?;
    match p.mode.as_str() {
        "stress" => {
            let secs = p.target_duration_secs.unwrap_or(p.elapsed_secs);
            if let Some(target) = p.stress_target {
                return Some(describe_stress_run_with_intensity(
                    lang,
                    target,
                    p.stress_intensity,
                    secs,
                ));
            }
            Some(trf(lang, "Stress test {0} min", &[&secs.div_ceil(60)]))
        }
        "rounds" => Some(trf(lang, "{0} rounds per test", &[&p.iterations])),
        "quick" => Some(tr(lang, "Quick pass").to_string()),
        _ => None,
    }
}

/// Parses the custom rounds input (`MIN_RUN_ROUNDS..=MAX_RUN_ROUNDS`).
pub fn parse_rounds_input(raw: &str) -> Option<u32> {
    raw.trim()
        .parse::<u32>()
        .ok()
        .filter(|v| (MIN_RUN_ROUNDS..=MAX_RUN_ROUNDS).contains(v))
}

/// Parses the stress duration input in minutes (`MIN_STRESS_MINUTES..=MAX_STRESS_MINUTES`).
pub fn parse_stress_minutes_input(raw: &str) -> Option<u64> {
    raw.trim()
        .parse::<u64>()
        .ok()
        .filter(|v| (MIN_STRESS_MINUTES..=MAX_STRESS_MINUTES).contains(v))
}

/// Builds a synthetic 500 ms live buffer from a recorded stream (used for previews and smoke tests).
pub fn live_buffer_from_stream(samples: &[TelemetrySample]) -> LiveTelemetryBuffer {
    let mut buf = LiveTelemetryBuffer::new();
    for (idx, s) in samples.iter().enumerate() {
        buf.push(idx as u64 * DEFAULT_LIVE_INTERVAL_MS, s.clone());
    }
    buf
}

/// `true` when the component exposes any channel in the buffer.
pub fn component_seen(buffer: &LiveTelemetryBuffer, component: SensorComponent) -> bool {
    TelemetryTimelineMetric::ALL
        .iter()
        .any(|m| m.component() == component && buffer.has_metric(*m))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample(temp: f64, gpu_util: Option<f64>) -> TelemetrySample {
        TelemetrySample {
            cpu_temp_c: Some(temp),
            cpu_power_w: Some(150.0),
            cpu_effective_clock_mhz: Some(4850.0),
            cpu_util_pct: Some(99.0),
            gpu_util_pct: gpu_util,
            per_core_util_pct: vec![1.0; 32],
            per_core_clock_mhz: vec![5000.0; 32],
            ..Default::default()
        }
    }

    #[test]
    fn buffer_tracks_peaks_strips_per_core_and_downsamples_when_full() {
        let mut buf = LiveTelemetryBuffer::new();
        assert!(buf.is_empty());
        for i in 0..(LIVE_BUFFER_CAPACITY as u64 * 3) {
            let temp = if i == 77 { 99.0 } else { 70.0 };
            buf.push(i * 500, sample(temp, None));
        }
        assert!(buf.len() < LIVE_BUFFER_CAPACITY);
        assert!(buf.len() > LIVE_BUFFER_CAPACITY / 4);
        assert_eq!(buf.total_seen(), LIVE_BUFFER_CAPACITY as u64 * 3);
        assert_eq!(buf.peak(TelemetryTimelineMetric::CpuTempC), Some(99.0));
        assert!(
            buf.points()
                .iter()
                .all(|p| p.sample.per_core_util_pct.is_empty())
        );
        // Coverage spans the whole run, not only the most recent window.
        assert_eq!(buf.points()[0].t_ms, 0);
        let last = buf.points().last().unwrap().t_ms;
        assert!(last > (LIVE_BUFFER_CAPACITY as u64 * 3 - 10) * 500);
        assert!(!buf.has_metric(TelemetryTimelineMetric::GpuTempC));
        assert!(!component_seen(&buf, SensorComponent::Gpu));
        assert!(component_seen(&buf, SensorComponent::Cpu));
        buf.clear();
        assert!(buf.is_empty());
    }

    #[test]
    fn readings_and_live_chart_degrade_gracefully_for_missing_sensors() {
        let mut buf = LiveTelemetryBuffer::new();
        buf.push(0, sample(65.0, Some(40.0)));
        buf.push(500, sample(72.0, Some(95.0)));
        let temps = live_readings(&buf, TelemetryDimension::Temperature);
        assert_eq!(temps.len(), 2);
        assert_eq!(temps[0].raw_current, Some(72.0));
        // Smoothed display value sits smoothly between 65.0 and 72.0 without modifying raw peak.
        let cur = temps[0].current.expect("smoothed current");
        assert!(cur > 65.0 && cur < 72.0);
        assert_eq!(temps[0].peak, Some(72.0));
        assert!((0.0..=1.0).contains(&temps[0].fill_ratio));
        assert!(!temps[1].available(), "no GPU temp sensor");
        assert_eq!(
            format_live_value(temps[0].metric, temps[0].raw_current),
            "72 °C"
        );
        assert_eq!(format_live_value(temps[1].metric, temps[1].current), "—");
        assert_eq!(
            format_live_value(TelemetryTimelineMetric::CpuClockMhz, Some(4850.0)),
            "4.85 GHz"
        );
        assert_eq!(
            format_live_value(TelemetryTimelineMetric::GpuClockMhz, Some(950.0)),
            "950 MHz"
        );
        assert_eq!(
            format_live_value(TelemetryTimelineMetric::GpuUtilPct, Some(96.6)),
            "97%"
        );

        let chart = build_live_dimension_chart(Lang::Zh, &buf, TelemetryDimension::Utilization)
            .expect("util chart");
        assert_eq!(chart.series.len(), 2);
        assert_eq!(chart.unit_symbol, "%");
        assert_eq!((chart.y_min, chart.y_max), (0.0, 100.0));
        let chart = build_live_dimension_chart(Lang::En, &buf, TelemetryDimension::Temperature)
            .expect("temp chart");
        assert_eq!(chart.series.len(), 1, "only CPU temp is present");
        assert_eq!(chart.series[0].batch_label, "CPU");
        assert_eq!(chart.series[0].extra_metrics["peak"], 72.0);
        assert!(chart.y_max - chart.y_min >= 40.0);
        assert!(
            build_live_dimension_chart(
                Lang::En,
                &LiveTelemetryBuffer::new(),
                TelemetryDimension::Power
            )
            .is_none()
        );
    }

    #[test]
    fn live_smoothing_stabilizes_y_domains_bridges_single_miss_and_preserves_raw_peaks() {
        let mut buf = LiveTelemetryBuffer::new();
        // 500 ms sequence with a single-tick dropout at t = 1000 ms and a peak at t = 1500 ms.
        buf.push(0, sample(62.0, Some(80.0)));
        buf.push(500, sample(68.0, Some(90.0)));
        buf.push(
            1000,
            TelemetrySample {
                cpu_temp_c: None, // transient single-tick sensor dropout
                cpu_power_w: Some(155.0),
                cpu_effective_clock_mhz: Some(4900.0),
                cpu_util_pct: Some(98.0),
                gpu_util_pct: Some(92.0),
                ..Default::default()
            },
        );
        buf.push(1500, sample(84.5, Some(95.0)));
        buf.push(2000, sample(71.0, Some(94.0)));

        // Raw peak is never reduced by smoothing.
        assert_eq!(buf.peak(TelemetryTimelineMetric::CpuTempC), Some(84.5));
        // Raw points remain untouched in the buffer.
        assert_eq!(
            buf.series(TelemetryTimelineMetric::CpuTempC),
            vec![(0.0, 62.0), (0.5, 68.0), (1.5, 84.5), (2.0, 71.0)]
        );
        // Live chart bridges the single 500 ms dropout at 1.0 s while reporting exact raw peak 84.5.
        let chart = build_live_dimension_chart(Lang::En, &buf, TelemetryDimension::Temperature)
            .expect("temp chart");
        assert_eq!(chart.series[0].points.len(), 5, "1-tick gap bridged");
        assert!((chart.series[0].extra_metrics["peak"] - 84.5).abs() < 1e-9);
        // Domain stays sticky and never shrinks when temperature drops back to 71 C.
        let dom_before = buf.stabilized_domain(TelemetryDimension::Temperature);
        buf.push(2500, sample(60.0, Some(88.0)));
        let dom_after = buf.stabilized_domain(TelemetryDimension::Temperature);
        assert!(dom_after.0 <= dom_before.0 && dom_after.1 >= dom_before.1);
        assert_eq!(
            buf.stabilized_domain(TelemetryDimension::Utilization),
            (0.0, 100.0)
        );
        // Sparkline smoothing preserves bounds without overshoot.
        let sp = buf.smoothed_sparkline_values(TelemetryTimelineMetric::CpuTempC, 16);
        assert!(sp.iter().all(|&v| (60.0..=84.5).contains(&v)));
    }

    #[test]
    fn dashboard_progress_handles_rounds_stress_idle_and_completion() {
        let base = DashboardState {
            strategy: RunStrategy::rounds(5),
            workload_id: Some("cpu.scalar_boost.v1"),
            step: 3,
            total: 5,
            pass: 1,
            elapsed_ms: 65_000,
            running: true,
            completed: false,
        };
        let p = compute_dashboard_progress(Lang::En, base);
        assert!((p.percent - 40.0).abs() < 1e-4);
        assert_eq!(p.step_label, "3 / 5");
        assert_eq!(p.time_label, "1:05");
        assert_eq!(p.status_text, "Running CPU Single-Core Boost");
        assert!(p.pass_label.is_none());
        assert!(p.remaining_label.is_none());

        let stress = compute_dashboard_progress(
            Lang::Zh,
            DashboardState {
                strategy: RunStrategy::stress_minutes(10),
                pass: 3,
                elapsed_ms: 150_000,
                ..base
            },
        );
        assert!((stress.percent - 25.0).abs() < 1e-3);
        assert_eq!(stress.time_label, "2:30 / 10:00");
        assert_eq!(stress.pass_label.as_deref(), Some("第 3 轮"));
        assert_eq!(stress.remaining_label.as_deref(), Some("剩余 7:30"));

        let overtime = compute_dashboard_progress(
            Lang::En,
            DashboardState {
                strategy: RunStrategy::stress_minutes(1),
                elapsed_ms: 75_000,
                ..base
            },
        );
        assert!(overtime.percent <= 99.5);
        assert_eq!(overtime.remaining_label.as_deref(), Some("Remaining 0:00"));

        let done = compute_dashboard_progress(
            Lang::En,
            DashboardState {
                running: false,
                completed: true,
                ..base
            },
        );
        assert_eq!(done.percent, 100.0);
        assert_eq!(done.step_label, "5 / 5");
        assert_eq!(done.status_text, "Completed");

        let idle = compute_dashboard_progress(
            Lang::En,
            DashboardState {
                running: false,
                total: 0,
                ..base
            },
        );
        assert_eq!(idle.percent, 0.0);
        assert_eq!(idle.step_label, "");
        assert_eq!(idle.status_text, "Ready");

        let preparing = compute_dashboard_progress(
            Lang::En,
            DashboardState {
                workload_id: None,
                total: 0,
                step: 0,
                ..base
            },
        );
        assert_eq!(preparing.status_text, "Preparing…");
        assert_eq!(preparing.percent, 0.0);
    }

    #[test]
    fn describes_strategies_profiles_and_parses_inputs_with_bounds() {
        assert_eq!(
            describe_run_strategy(Lang::En, RunStrategy::Standard, 3),
            "3 rounds per test"
        );
        assert_eq!(
            describe_run_strategy(Lang::Zh, RunStrategy::rounds(12), 3),
            "每项 12 轮"
        );
        assert_eq!(
            describe_run_strategy(Lang::En, RunStrategy::stress_minutes(30), 3),
            "Stress test 30 min"
        );
        assert_eq!(
            describe_run_strategy(Lang::Zh, RunStrategy::Quick, 3),
            "快速单轮"
        );

        let stress = RunProfile {
            mode: "stress".into(),
            iterations: 1,
            passes: 9,
            target_duration_secs: Some(1800),
            elapsed_secs: 1805,
            stopped_early: false,
            stress_target: None,
            stress_intensity: None,
        };
        assert_eq!(
            describe_run_profile(Lang::Zh, Some(&stress)).as_deref(),
            Some("长时压测 30 分钟")
        );
        let dedicated = RunProfile {
            target_duration_secs: Some(600),
            stress_target: Some(StressTarget::CpuGpu),
            stress_intensity: None,
            ..stress.clone()
        };
        assert_eq!(
            describe_run_profile(Lang::En, Some(&dedicated)).as_deref(),
            Some("CPU + GPU stress test 10 min")
        );
        assert_eq!(
            describe_run_profile(Lang::Zh, Some(&dedicated)).as_deref(),
            Some("CPU + GPU 压力测试 10 分钟")
        );
        let max_cpu = RunProfile {
            target_duration_secs: Some(600),
            stress_target: Some(StressTarget::Cpu),
            stress_intensity: Some(StressIntensity::Maximum),
            ..stress.clone()
        };
        assert_eq!(
            describe_run_profile(Lang::En, Some(&max_cpu)).as_deref(),
            Some("CPU stress test (Maximum burn) 10 min")
        );
        assert_eq!(
            describe_run_profile(Lang::Zh, Some(&max_cpu)).as_deref(),
            Some("CPU 压力测试（极限拷机）10 分钟")
        );
        assert_eq!(
            stress_test_title(Lang::Zh, StressTarget::Gpu),
            "GPU 压力测试"
        );
        let standard = RunProfile {
            mode: "standard".into(),
            ..stress.clone()
        };
        assert_eq!(describe_run_profile(Lang::En, Some(&standard)), None);
        assert_eq!(describe_run_profile(Lang::En, None), None);

        assert_eq!(parse_rounds_input(" 12 "), Some(12));
        assert_eq!(parse_rounds_input("0"), None);
        assert_eq!(parse_rounds_input("51"), None);
        assert_eq!(parse_rounds_input("abc"), None);
        assert_eq!(parse_stress_minutes_input("30"), Some(30));
        assert_eq!(parse_stress_minutes_input("0"), None);
        assert_eq!(parse_stress_minutes_input("481"), None);
        assert_eq!(parse_stress_minutes_input(""), None);
    }

    #[test]
    fn live_buffer_from_recorded_stream_replays_samples() {
        let samples = vec![sample(60.0, Some(10.0)), sample(80.0, Some(90.0))];
        let buf = live_buffer_from_stream(&samples);
        assert_eq!(buf.len(), 2);
        assert_eq!(buf.peak(TelemetryTimelineMetric::GpuUtilPct), Some(90.0));
        assert_eq!(
            buf.series(TelemetryTimelineMetric::CpuTempC),
            vec![(0.0, 60.0), (0.5, 80.0)]
        );
        assert_eq!(
            buf.sparkline_values(TelemetryTimelineMetric::CpuTempC, 16),
            vec![60.0, 80.0]
        );
    }

    #[test]
    fn recent_ring_stays_full_resolution_while_whole_run_buffer_downsamples() {
        let mut buf = LiveTelemetryBuffer::new();
        let total = LIVE_BUFFER_CAPACITY as u64 * 2;
        for i in 0..total {
            buf.push(i * 500, sample(60.0 + (i % 7) as f64, None));
        }
        let recent = buf.recent_series(TelemetryTimelineMetric::CpuTempC);
        assert_eq!(recent.len(), LIVE_RECENT_CAPACITY);
        // Consecutive 500 ms spacing (no stride) and ends at the newest sample.
        assert!(
            recent
                .windows(2)
                .all(|w| (w[1].0 - w[0].0 - 500.0).abs() < 1e-9)
        );
        assert_eq!(buf.latest_t_ms(), Some((total - 1) * 500));
        assert_eq!(recent.last().unwrap().0, ((total - 1) * 500) as f64);
        assert!(buf.len() < LIVE_BUFFER_CAPACITY);
        assert!(
            buf.recent_series(TelemetryTimelineMetric::GpuTempC)
                .is_empty()
        );
        buf.clear();
        assert_eq!(buf.latest_t_ms(), None);
    }

    #[test]
    fn dedicated_stress_progress_hides_single_step_counter() {
        let p = compute_dashboard_progress(
            Lang::En,
            DashboardState {
                strategy: RunStrategy::stress_minutes(10),
                workload_id: Some(caliper_core::STRESS_DUAL_PROGRESS_ID),
                step: 1,
                total: 1,
                pass: 0,
                elapsed_ms: 60_000,
                running: true,
                completed: false,
            },
        );
        assert_eq!(p.step_label, "");
        assert!(p.pass_label.is_none());
        assert_eq!(p.time_label, "1:00 / 10:00");
        assert_eq!(p.status_text, "Running CPU + GPU Stress Test");
        assert!((p.percent - 10.0).abs() < 1e-3);
    }
}
