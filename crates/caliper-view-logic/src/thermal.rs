//! Hardware temperature comparison (WP-504/WP-505): CPU / GPU peak and average
//! temperatures per batch with deltas against the baseline, for cooler, paste, and fan-curve A/B.
//!
//! Sources, in priority order: the batch's `.tel.jsonl` stream, then the per-workload
//! `TelemetrySummary` values persisted in the batch. A component with no readable sensor is
//! reported as missing (never an error) so the UI can explain how to obtain it.

use crate::telemetry_timeline::{SensorComponent, TelemetryTimelineMetric, TimedTelemetrySample};
use crate::{BATCH_PALETTE_HEX, TooltipTone};
use caliper_core::{
    BenchmarkBatch, Subsystem, TelemetrySample, TelemetrySummary, steady_state_window_samples,
};
use serde::{Deserialize, Serialize};

/// Temperature delta (°C) below which a change is treated as measurement noise.
pub const THERMAL_NOISE_C: f64 = 0.5;
/// Steady clock delta (MHz) below which a change is treated as measurement noise.
pub const STEADY_CLOCK_NOISE_MHZ: f64 = 15.0;
/// Steady TTI delta (percentage points) below which a change is treated as noise.
pub const STEADY_TTI_NOISE_PCT: f64 = 0.5;

/// Where a batch's temperature figures came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ThermalSource {
    /// Time-series `.tel.jsonl` stream.
    Stream,
    /// Persisted per-workload telemetry summaries.
    Summary,
    /// No readable sensor for this component.
    Missing,
}

/// One batch's temperatures and final-1/3 steady-state metrics for one component.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ThermalCell {
    pub batch_id: String,
    pub batch_label: String,
    pub color_hex: u32,
    pub avg_c: Option<f64>,
    pub peak_c: Option<f64>,
    /// `peak - baseline peak` (negative = cooler than baseline).
    pub delta_peak_c: Option<f64>,
    /// `avg - baseline avg` (negative = cooler than baseline).
    pub delta_avg_c: Option<f64>,
    pub is_baseline: bool,
    pub source: ThermalSource,
    /// Final-1/3 steady-state average temperature (°C, WP-507).
    #[serde(default)]
    pub steady_temp_c: Option<f64>,
    /// `steady_temp_c - baseline steady_temp_c` (°C, negative = cooler).
    #[serde(default)]
    pub delta_steady_temp_c: Option<f64>,
    /// Final-1/3 steady-state average power (W, WP-507).
    #[serde(default)]
    pub steady_power_w: Option<f64>,
    /// `steady_power_w - baseline steady_power_w` (W).
    #[serde(default)]
    pub delta_steady_power_w: Option<f64>,
    /// Final-1/3 steady-state effective clock (CPU) or core clock (GPU) in MHz (WP-507).
    #[serde(default)]
    pub steady_clock_mhz: Option<f64>,
    /// `steady_clock_mhz - baseline steady_clock_mhz` (MHz, positive = higher sustained clock).
    #[serde(default)]
    pub delta_steady_clock_mhz: Option<f64>,
    /// Sustained throughput decay percentage (`thermal_throttle_index_pct`, WP-507).
    #[serde(default)]
    pub tti_pct: Option<f64>,
    /// `tti_pct - baseline tti_pct` (percentage points, negative = less throttling).
    #[serde(default)]
    pub delta_tti_pct: Option<f64>,
    /// Dual-CCD temperature delta (°C, CPU only).
    #[serde(default)]
    pub ccd_delta_c: Option<f64>,
}

impl ThermalCell {
    /// Semantic tone for the peak delta (cooler is better).
    pub fn delta_tone(&self) -> TooltipTone {
        match self.delta_peak_c {
            _ if self.is_baseline => TooltipTone::Info,
            Some(d) if d < -THERMAL_NOISE_C => TooltipTone::Positive,
            Some(d) if d > THERMAL_NOISE_C => TooltipTone::Negative,
            _ => TooltipTone::Neutral,
        }
    }

    /// Semantic tone for final-1/3 steady-state temperature delta (cooler is better).
    pub fn steady_temp_tone(&self) -> TooltipTone {
        match self.delta_steady_temp_c {
            _ if self.is_baseline => TooltipTone::Info,
            Some(d) if d < -THERMAL_NOISE_C => TooltipTone::Positive,
            Some(d) if d > THERMAL_NOISE_C => TooltipTone::Negative,
            _ => TooltipTone::Neutral,
        }
    }

    /// Semantic tone for final-1/3 steady-state clock delta (higher sustained clock is better).
    pub fn steady_clock_tone(&self) -> TooltipTone {
        match self.delta_steady_clock_mhz {
            _ if self.is_baseline => TooltipTone::Info,
            Some(d) if d > STEADY_CLOCK_NOISE_MHZ => TooltipTone::Positive,
            Some(d) if d < -STEADY_CLOCK_NOISE_MHZ => TooltipTone::Negative,
            _ => TooltipTone::Neutral,
        }
    }

    /// Semantic tone for throughput decay (TTI %) delta (lower decay is better).
    pub fn tti_tone(&self) -> TooltipTone {
        match self.delta_tti_pct {
            _ if self.is_baseline => TooltipTone::Info,
            Some(d) if d < -STEADY_TTI_NOISE_PCT => TooltipTone::Positive,
            Some(d) if d > STEADY_TTI_NOISE_PCT => TooltipTone::Negative,
            _ => TooltipTone::Neutral,
        }
    }

    pub fn has_steady_state(&self) -> bool {
        self.steady_temp_c.is_some()
            || self.steady_power_w.is_some()
            || self.steady_clock_mhz.is_some()
            || self.tti_pct.is_some()
    }
}

/// All batches' temperatures for one component.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ThermalComponentRow {
    pub component: SensorComponent,
    pub cells: Vec<ThermalCell>,
    /// `true` when at least one batch has a reading.
    pub available: bool,
    /// Shared bar scale lower bound (°C).
    pub scale_min_c: f64,
    /// Shared bar scale upper bound (°C).
    pub scale_max_c: f64,
}

impl ThermalComponentRow {
    /// Bar fill fraction in `0.0..=1.0` for a temperature on this row's shared scale.
    pub fn bar_fraction(&self, value_c: f64) -> f32 {
        let span = (self.scale_max_c - self.scale_min_c).max(1e-6);
        (((value_c - self.scale_min_c) / span).clamp(0.0, 1.0)) as f32
    }

    /// `true` when at least one batch has final-1/3 steady-state metrics for this component.
    pub fn has_steady_state(&self) -> bool {
        self.cells.iter().any(ThermalCell::has_steady_state)
    }
}

/// CPU and GPU temperature comparison across the selected batches.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ThermalComparisonModel {
    pub baseline_batch_id: String,
    pub rows: Vec<ThermalComponentRow>,
}

impl ThermalComparisonModel {
    pub fn row(&self, component: SensorComponent) -> Option<&ThermalComponentRow> {
        self.rows.iter().find(|r| r.component == component)
    }

    /// `true` when no component has any reading at all.
    pub fn is_empty(&self) -> bool {
        self.rows.iter().all(|r| !r.available)
    }

    /// `true` when any component has final-1/3 steady-state readings.
    pub fn has_steady_state(&self) -> bool {
        self.rows.iter().any(ThermalComponentRow::has_steady_state)
    }
}

/// English hint explaining how to obtain a missing sensor (translate with `tr`).
pub fn missing_sensor_hint(component: SensorComponent) -> &'static str {
    match component {
        SensorComponent::Cpu => {
            "No CPU temperature sensor was readable. Run as administrator with PawnIO, enable HWiNFO Shared Memory, or link Argus/HWiNFO logs."
        }
        SensorComponent::Gpu => {
            "No GPU temperature was reported by this adapter. Enable HWiNFO Shared Memory or link Argus/HWiNFO logs."
        }
    }
}

/// Builds the thermal comparison from pre-parsed [`TimedTelemetrySample`] streams.
pub fn build_thermal_comparison_preparsed(
    streams: &[(&BenchmarkBatch, &[TimedTelemetrySample])],
    baseline_id: &str,
) -> ThermalComparisonModel {
    let rows = SensorComponent::ALL
        .into_iter()
        .map(|component| build_row_preparsed(streams, baseline_id, component))
        .collect();
    ThermalComparisonModel {
        baseline_batch_id: baseline_id.to_string(),
        rows,
    }
}

/// Builds the thermal comparison for `streams` (palette index = position in `streams`).
pub fn build_thermal_comparison(
    streams: &[(&BenchmarkBatch, &[TelemetrySample])],
    baseline_id: &str,
) -> ThermalComparisonModel {
    let rows = SensorComponent::ALL
        .into_iter()
        .map(|component| build_row(streams, baseline_id, component))
        .collect();
    ThermalComparisonModel {
        baseline_batch_id: baseline_id.to_string(),
        rows,
    }
}

fn temp_metric(component: SensorComponent) -> TelemetryTimelineMetric {
    match component {
        SensorComponent::Cpu => TelemetryTimelineMetric::CpuTempC,
        SensorComponent::Gpu => TelemetryTimelineMetric::GpuTempC,
    }
}

fn summary_temps(
    summary: &TelemetrySummary,
    component: SensorComponent,
) -> (Option<f64>, Option<f64>) {
    match component {
        SensorComponent::Cpu => (summary.avg_cpu_temp_c, summary.peak_cpu_temp_c),
        SensorComponent::Gpu => (summary.avg_gpu_temp_c, summary.peak_gpu_temp_c),
    }
}

fn batch_temps_values(
    batch: &BenchmarkBatch,
    values: Vec<f64>,
    component: SensorComponent,
) -> (Option<f64>, Option<f64>, ThermalSource) {
    if !values.is_empty() {
        let avg = values.iter().sum::<f64>() / values.len() as f64;
        let peak = values.iter().copied().fold(f64::NEG_INFINITY, f64::max);
        return (Some(avg), Some(peak), ThermalSource::Stream);
    }

    let mut avg_sum = 0.0;
    let mut avg_n = 0_usize;
    let mut peak: Option<f64> = None;
    for tel in batch.results.iter().filter_map(|r| r.telemetry.as_ref()) {
        let (avg, pk) = summary_temps(tel, component);
        if let Some(a) = avg.filter(|v| v.is_finite()) {
            avg_sum += a;
            avg_n += 1;
        }
        if let Some(p) = pk.or(avg).filter(|v| v.is_finite()) {
            peak = Some(peak.map_or(p, |cur: f64| cur.max(p)));
        }
    }
    let avg = (avg_n > 0).then_some(avg_sum / avg_n as f64);
    if avg.is_none() && peak.is_none() {
        (None, None, ThermalSource::Missing)
    } else {
        (avg.or(peak), peak.or(avg), ThermalSource::Summary)
    }
}

fn batch_temps(
    batch: &BenchmarkBatch,
    samples: &[TelemetrySample],
    component: SensorComponent,
) -> (Option<f64>, Option<f64>, ThermalSource) {
    let metric = temp_metric(component);
    let values: Vec<f64> = samples.iter().filter_map(|s| metric.extract(s)).collect();
    batch_temps_values(batch, values, component)
}

#[derive(Default)]
struct SteadyExtras {
    steady_temp_c: Option<f64>,
    steady_power_w: Option<f64>,
    steady_clock_mhz: Option<f64>,
    tti_pct: Option<f64>,
    ccd_delta_c: Option<f64>,
}

fn mean_finite(iter: impl Iterator<Item = f64>) -> Option<f64> {
    let mut sum = 0.0_f64;
    let mut n = 0_usize;
    for v in iter {
        if v.is_finite() {
            sum += v;
            n += 1;
        }
    }
    (n > 0).then_some(sum / n as f64)
}

fn steady_tail_slice_timed(samples: &[TimedTelemetrySample]) -> &[TimedTelemetrySample] {
    if samples.len() < 3 {
        return &[];
    }
    if let (Some(first), Some(last)) = (samples[0].unix_ms, samples[samples.len() - 1].unix_ms)
        && last > first
    {
        let cutoff = first + ((last - first) * 2) / 3;
        if let Some(pos) = samples
            .iter()
            .position(|s| s.unix_ms.is_some_and(|t| t >= cutoff))
        {
            return &samples[pos..];
        }
    }
    let first_ms = samples[0].sample.elapsed_ms;
    let last_ms = samples[samples.len() - 1].sample.elapsed_ms;
    if last_ms > first_ms {
        let cutoff = first_ms + ((last_ms - first_ms) * 2) / 3;
        if let Some(pos) = samples.iter().position(|s| s.sample.elapsed_ms >= cutoff) {
            return &samples[pos..];
        }
    }
    let tail_len = (samples.len() / 3).max(1);
    &samples[samples.len() - tail_len..]
}

fn extract_batch_steady_extras_from_summary(
    batch: &BenchmarkBatch,
    component: SensorComponent,
) -> SteadyExtras {
    let want_sub = match component {
        SensorComponent::Cpu => Subsystem::Cpu,
        SensorComponent::Gpu => Subsystem::Gpu,
    };
    let mut t_vals = Vec::new();
    let mut p_vals = Vec::new();
    let mut c_vals = Vec::new();
    let mut ccd_vals = Vec::new();
    let mut tti_val: Option<f64> = None;

    for res in &batch.results {
        if res.subsystem == want_sub
            && let Some(tti) = res.thermal_throttle_index_pct()
        {
            tti_val = Some(tti_val.map_or(tti, |cur| cur.max(tti)));
        }
        let Some(tel) = res.telemetry.as_ref() else {
            continue;
        };
        match component {
            SensorComponent::Cpu => {
                if let Some(v) = tel.steady_cpu_temp_c {
                    t_vals.push(v);
                }
                if let Some(v) = tel.steady_cpu_power_w {
                    p_vals.push(v);
                }
                if let Some(v) = tel.steady_effective_clock_mhz {
                    c_vals.push(v);
                }
                if let Some(v) = tel.ccd_temp_delta_c {
                    ccd_vals.push(v);
                }
            }
            SensorComponent::Gpu => {
                if let Some(v) = tel.steady_gpu_temp_c {
                    t_vals.push(v);
                }
                if let Some(v) = tel.steady_gpu_power_w {
                    p_vals.push(v);
                }
                if let Some(v) = tel.steady_gpu_clock_mhz {
                    c_vals.push(v);
                }
            }
        }
    }

    SteadyExtras {
        steady_temp_c: mean_finite(t_vals.into_iter()),
        steady_power_w: mean_finite(p_vals.into_iter()),
        steady_clock_mhz: mean_finite(c_vals.into_iter()),
        tti_pct: tti_val,
        ccd_delta_c: mean_finite(ccd_vals.into_iter()),
    }
}

fn extract_steady_extras_from_samples<'a>(
    batch: &BenchmarkBatch,
    tail: impl Iterator<Item = &'a TelemetrySample> + Clone,
    all_samples: impl Iterator<Item = &'a TelemetrySample>,
    component: SensorComponent,
) -> SteadyExtras {
    let fallback = extract_batch_steady_extras_from_summary(batch, component);
    let (stream_temp, stream_power, stream_clock) = match component {
        SensorComponent::Cpu => (
            mean_finite(tail.clone().filter_map(|s| s.cpu_temp_c)),
            mean_finite(tail.clone().filter_map(|s| s.cpu_power_w)),
            mean_finite(tail.filter_map(|s| s.cpu_effective_clock_mhz)),
        ),
        SensorComponent::Gpu => (
            mean_finite(tail.clone().filter_map(|s| s.gpu_temp_c)),
            mean_finite(tail.clone().filter_map(|s| s.gpu_power_w)),
            mean_finite(tail.filter_map(|s| s.gpu_clock_mhz)),
        ),
    };
    let stream_ccd = if component == SensorComponent::Cpu {
        mean_finite(all_samples.filter_map(|s| s.ccd_temp_delta_c))
    } else {
        None
    };

    SteadyExtras {
        steady_temp_c: stream_temp.or(fallback.steady_temp_c),
        steady_power_w: stream_power.or(fallback.steady_power_w),
        steady_clock_mhz: stream_clock.or(fallback.steady_clock_mhz),
        tti_pct: fallback.tti_pct,
        ccd_delta_c: stream_ccd.or(fallback.ccd_delta_c),
    }
}

fn build_row_preparsed(
    streams: &[(&BenchmarkBatch, &[TimedTelemetrySample])],
    baseline_id: &str,
    component: SensorComponent,
) -> ThermalComponentRow {
    let metric = temp_metric(component);
    let cells: Vec<ThermalCell> = streams
        .iter()
        .enumerate()
        .map(|(idx, &(batch, samples))| {
            let values: Vec<f64> = samples
                .iter()
                .filter_map(|s| metric.extract(&s.sample))
                .collect();
            let (avg_c, peak_c, source) = batch_temps_values(batch, values, component);
            let tail = steady_tail_slice_timed(samples);
            let steady = extract_steady_extras_from_samples(
                batch,
                tail.iter().map(|t| &t.sample),
                samples.iter().map(|t| &t.sample),
                component,
            );
            ThermalCell {
                batch_id: batch.id.clone(),
                batch_label: batch.label.clone(),
                color_hex: BATCH_PALETTE_HEX[idx % BATCH_PALETTE_HEX.len()],
                avg_c,
                peak_c,
                delta_peak_c: None,
                delta_avg_c: None,
                is_baseline: batch.id == baseline_id,
                source,
                steady_temp_c: steady.steady_temp_c,
                delta_steady_temp_c: None,
                steady_power_w: steady.steady_power_w,
                delta_steady_power_w: None,
                steady_clock_mhz: steady.steady_clock_mhz,
                delta_steady_clock_mhz: None,
                tti_pct: steady.tti_pct,
                delta_tti_pct: None,
                ccd_delta_c: steady.ccd_delta_c,
            }
        })
        .collect();
    finalize_row(cells, component)
}

fn build_row(
    streams: &[(&BenchmarkBatch, &[TelemetrySample])],
    baseline_id: &str,
    component: SensorComponent,
) -> ThermalComponentRow {
    let cells: Vec<ThermalCell> = streams
        .iter()
        .enumerate()
        .map(|(idx, &(batch, samples))| {
            let (avg_c, peak_c, source) = batch_temps(batch, samples, component);
            let tail = steady_state_window_samples(samples);
            let steady =
                extract_steady_extras_from_samples(batch, tail.iter(), samples.iter(), component);
            ThermalCell {
                batch_id: batch.id.clone(),
                batch_label: batch.label.clone(),
                color_hex: BATCH_PALETTE_HEX[idx % BATCH_PALETTE_HEX.len()],
                avg_c,
                peak_c,
                delta_peak_c: None,
                delta_avg_c: None,
                is_baseline: batch.id == baseline_id,
                source,
                steady_temp_c: steady.steady_temp_c,
                delta_steady_temp_c: None,
                steady_power_w: steady.steady_power_w,
                delta_steady_power_w: None,
                steady_clock_mhz: steady.steady_clock_mhz,
                delta_steady_clock_mhz: None,
                tti_pct: steady.tti_pct,
                delta_tti_pct: None,
                ccd_delta_c: steady.ccd_delta_c,
            }
        })
        .collect();
    finalize_row(cells, component)
}

fn finalize_row(mut cells: Vec<ThermalCell>, component: SensorComponent) -> ThermalComponentRow {
    let (base_peak, base_avg, base_steady_temp, base_steady_power, base_steady_clock, base_tti) =
        cells
            .iter()
            .find(|c| c.is_baseline)
            .map(|c| {
                (
                    c.peak_c,
                    c.avg_c,
                    c.steady_temp_c,
                    c.steady_power_w,
                    c.steady_clock_mhz,
                    c.tti_pct,
                )
            })
            .unwrap_or((None, None, None, None, None, None));
    for cell in &mut cells {
        if cell.is_baseline {
            continue;
        }
        cell.delta_peak_c = cell.peak_c.zip(base_peak).map(|(v, b)| v - b);
        cell.delta_avg_c = cell.avg_c.zip(base_avg).map(|(v, b)| v - b);
        cell.delta_steady_temp_c = cell.steady_temp_c.zip(base_steady_temp).map(|(v, b)| v - b);
        cell.delta_steady_power_w = cell
            .steady_power_w
            .zip(base_steady_power)
            .map(|(v, b)| v - b);
        cell.delta_steady_clock_mhz = cell
            .steady_clock_mhz
            .zip(base_steady_clock)
            .map(|(v, b)| v - b);
        cell.delta_tti_pct = cell.tti_pct.zip(base_tti).map(|(v, b)| v - b);
    }

    let readings: Vec<f64> = cells
        .iter()
        .flat_map(|c| [c.avg_c, c.peak_c])
        .flatten()
        .collect();
    let available = !readings.is_empty();
    let (lo, hi) = if available {
        let lo = readings.iter().copied().fold(f64::INFINITY, f64::min);
        let hi = readings.iter().copied().fold(f64::NEG_INFINITY, f64::max);
        // Anchor bars near ambient so small but real deltas remain visible.
        let lo_c = (((lo - 15.0) / 5.0).floor() * 5.0).max(0.0);
        let hi_c = ((hi + 2.0) / 5.0).ceil() * 5.0;
        (lo_c, hi_c)
    } else {
        (0.0, 100.0)
    };

    ThermalComponentRow {
        component,
        cells,
        available,
        scale_min_c: lo,
        scale_max_c: hi.max(lo + 5.0),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{sample_telemetry_streams, sample_tuning_batches};

    #[test]
    fn sample_streams_cover_cpu_and_gpu_with_cooler_targets() {
        let batches = sample_tuning_batches();
        let streams = sample_telemetry_streams();
        let refs: Vec<(&BenchmarkBatch, &[TelemetrySample])> = batches
            .iter()
            .map(|b| (b, streams.get(&b.id).map(Vec::as_slice).unwrap_or(&[])))
            .collect();
        let model = build_thermal_comparison(&refs, "sample-01");
        assert_eq!(model.rows.len(), 2);
        assert!(!model.is_empty());
        for component in SensorComponent::ALL {
            let row = model.row(component).expect("row");
            assert!(row.available, "{component:?} should have sample readings");
            assert_eq!(row.cells.len(), 3);
            assert!(row.cells[0].is_baseline);
            assert_eq!(row.cells[0].delta_tone(), TooltipTone::Info);
            assert!(row.cells.iter().all(|c| c.source == ThermalSource::Stream));
            // sample-03 (CO -15 + better paste) runs cooler than the stock baseline.
            let d = row.cells[2].delta_peak_c.expect("delta");
            assert!(d < 0.0, "{component:?} delta {d}");
            assert_eq!(row.cells[2].delta_tone(), TooltipTone::Positive);
            for c in &row.cells {
                let f = row.bar_fraction(c.peak_c.unwrap());
                assert!((0.0..=1.0).contains(&f));
            }
        }
    }

    #[test]
    fn falls_back_to_summaries_and_reports_missing_sensor_gracefully() {
        let mut batches = sample_tuning_batches();
        // Clear GPU temp summaries to exercise graceful missing-sensor handling.
        for b in &mut batches {
            for r in &mut b.results {
                if let Some(tel) = r.telemetry.as_mut() {
                    tel.avg_gpu_temp_c = None;
                    tel.peak_gpu_temp_c = None;
                }
            }
        }
        let refs: Vec<(&BenchmarkBatch, &[TelemetrySample])> =
            batches.iter().map(|b| (b, &[][..])).collect();
        let model = build_thermal_comparison(&refs, "sample-02");
        let cpu = model.row(SensorComponent::Cpu).unwrap();
        assert!(cpu.available);
        assert!(cpu.cells.iter().all(|c| c.source == ThermalSource::Summary));
        assert!(cpu.cells[1].is_baseline);
        assert!(cpu.cells[0].delta_peak_c.unwrap() > 0.0);
        assert_eq!(cpu.cells[0].delta_tone(), TooltipTone::Negative);

        let gpu = model.row(SensorComponent::Gpu).unwrap();
        assert!(!gpu.available);
        assert!(gpu.cells.iter().all(|c| c.source == ThermalSource::Missing));
        assert!(gpu.cells.iter().all(|c| c.delta_peak_c.is_none()));
        assert!(gpu.scale_max_c > gpu.scale_min_c);
        assert!(!missing_sensor_hint(SensorComponent::Gpu).is_empty());
    }

    #[test]
    fn unknown_baseline_and_empty_input_never_panic() {
        let model = build_thermal_comparison(&[], "nope");
        assert!(model.is_empty());
        assert_eq!(model.rows.len(), 2);

        let batches = sample_tuning_batches();
        let refs: Vec<(&BenchmarkBatch, &[TelemetrySample])> =
            batches.iter().map(|b| (b, &[][..])).collect();
        let model = build_thermal_comparison(&refs, "missing-baseline");
        let gpu = model.row(SensorComponent::Gpu).unwrap();
        assert!(gpu.cells.iter().all(|c| c.delta_peak_c.is_none()));
        assert!(
            gpu.cells
                .iter()
                .all(|c| c.delta_tone() == TooltipTone::Neutral)
        );
    }

    #[test]
    fn computes_final_third_steady_state_temp_power_clock_and_deltas() {
        let mut batches = sample_tuning_batches();
        batches.truncate(2);
        batches[0].results[0]
            .extra_metrics
            .insert("thermal_throttle_index_pct".into(), 4.0);
        batches[1].results[0]
            .extra_metrics
            .insert("thermal_throttle_index_pct".into(), 1.5);

        // 6 samples each: ramp up during first 4, steady equilibrium during final 2 (indices 4 & 5).
        let mk_stream = |steady_t: f64, steady_w: f64, steady_clk: f64| -> Vec<TelemetrySample> {
            (0..6)
                .map(|i| {
                    let is_tail = i >= 4;
                    TelemetrySample {
                        elapsed_ms: i * 500,
                        cpu_temp_c: Some(if is_tail { steady_t } else { 70.0 }),
                        cpu_power_w: Some(if is_tail { steady_w } else { 140.0 }),
                        cpu_effective_clock_mhz: Some(if is_tail { steady_clk } else { 5200.0 }),
                        ccd_temp_delta_c: Some(3.5),
                        ..Default::default()
                    }
                })
                .collect()
        };
        let s0 = mk_stream(94.8, 175.0, 4800.0);
        let s1 = mk_stream(93.0, 200.0, 5020.0);
        let refs: Vec<(&BenchmarkBatch, &[TelemetrySample])> =
            vec![(&batches[0], &s0), (&batches[1], &s1)];

        let model = build_thermal_comparison(&refs, &batches[0].id);
        assert!(model.has_steady_state());
        let cpu = model.row(SensorComponent::Cpu).expect("cpu row");
        assert!(cpu.has_steady_state());
        let base = &cpu.cells[0];
        let tuned = &cpu.cells[1];
        assert!((base.steady_temp_c.unwrap() - 94.8).abs() < 1e-9);
        assert!((base.steady_power_w.unwrap() - 175.0).abs() < 1e-9);
        assert!((base.steady_clock_mhz.unwrap() - 4800.0).abs() < 1e-9);
        assert_eq!(base.tti_pct, Some(4.0));
        assert_eq!(base.ccd_delta_c, Some(3.5));

        assert!((tuned.steady_temp_c.unwrap() - 93.0).abs() < 1e-9);
        assert!((tuned.delta_steady_temp_c.unwrap() - (-1.8)).abs() < 1e-9);
        assert_eq!(tuned.steady_temp_tone(), TooltipTone::Positive);
        assert!((tuned.delta_steady_power_w.unwrap() - 25.0).abs() < 1e-9);
        assert!((tuned.delta_steady_clock_mhz.unwrap() - 220.0).abs() < 1e-9);
        assert_eq!(tuned.steady_clock_tone(), TooltipTone::Positive);
        assert!((tuned.delta_tti_pct.unwrap() - (-2.5)).abs() < 1e-9);
        assert_eq!(tuned.tti_tone(), TooltipTone::Positive);
    }
}
