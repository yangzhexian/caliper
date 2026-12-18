//! Hardware temperature comparison (WP-504): CPU / GPU / motherboard peak and average
//! temperatures per batch with deltas against the baseline, for cooler, paste, and fan-curve A/B.
//!
//! Sources, in priority order: the batch's `.tel.jsonl` stream, then the per-workload
//! `TelemetrySummary` values persisted in the batch. A component with no readable sensor is
//! reported as missing (never an error) so the UI can explain how to obtain it.

use crate::telemetry_timeline::{SensorComponent, TelemetryTimelineMetric, TimedTelemetrySample};
use crate::{BATCH_PALETTE_HEX, TooltipTone};
use caliper_core::{BenchmarkBatch, TelemetrySample, TelemetrySummary};
use serde::{Deserialize, Serialize};

/// Temperature delta (°C) below which a change is treated as measurement noise.
pub const THERMAL_NOISE_C: f64 = 0.5;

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

/// One batch's temperatures for one component.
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
}

/// CPU, GPU, and motherboard temperature comparison across the selected batches.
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
        SensorComponent::Board => {
            "No motherboard temperature sensor was readable. Run as administrator with PawnIO, HWiNFO Shared Memory, or link Argus/HWiNFO logs."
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
        SensorComponent::Board => TelemetryTimelineMetric::BoardTempC,
    }
}

fn summary_temps(
    summary: &TelemetrySummary,
    component: SensorComponent,
) -> (Option<f64>, Option<f64>) {
    match component {
        SensorComponent::Cpu => (summary.avg_cpu_temp_c, summary.peak_cpu_temp_c),
        SensorComponent::Gpu => (summary.avg_gpu_temp_c, summary.peak_gpu_temp_c),
        SensorComponent::Board => (summary.avg_board_temp_c, summary.peak_board_temp_c),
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
    let avg = (avg_n > 0).then(|| avg_sum / avg_n as f64);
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
            }
        })
        .collect();
    finalize_row(cells, component)
}

fn finalize_row(mut cells: Vec<ThermalCell>, component: SensorComponent) -> ThermalComponentRow {
    let (base_peak, base_avg) = cells
        .iter()
        .find(|c| c.is_baseline)
        .map(|c| (c.peak_c, c.avg_c))
        .unwrap_or((None, None));
    for cell in &mut cells {
        if cell.is_baseline {
            continue;
        }
        cell.delta_peak_c = cell.peak_c.zip(base_peak).map(|(v, b)| v - b);
        cell.delta_avg_c = cell.avg_c.zip(base_avg).map(|(v, b)| v - b);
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
    fn sample_streams_cover_cpu_gpu_and_board_with_cooler_targets() {
        let batches = sample_tuning_batches();
        let streams = sample_telemetry_streams();
        let refs: Vec<(&BenchmarkBatch, &[TelemetrySample])> = batches
            .iter()
            .map(|b| (b, streams.get(&b.id).map(Vec::as_slice).unwrap_or(&[])))
            .collect();
        let model = build_thermal_comparison(&refs, "sample-01");
        assert_eq!(model.rows.len(), 3);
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
    fn falls_back_to_summaries_and_reports_missing_board_sensor_gracefully() {
        let batches = sample_tuning_batches();
        // No streams at all: CPU/GPU come from persisted summaries, board is missing.
        let refs: Vec<(&BenchmarkBatch, &[TelemetrySample])> =
            batches.iter().map(|b| (b, &[][..])).collect();
        let model = build_thermal_comparison(&refs, "sample-02");
        let cpu = model.row(SensorComponent::Cpu).unwrap();
        assert!(cpu.available);
        assert!(cpu.cells.iter().all(|c| c.source == ThermalSource::Summary));
        assert!(cpu.cells[1].is_baseline);
        assert!(cpu.cells[0].delta_peak_c.unwrap() > 0.0);
        assert_eq!(cpu.cells[0].delta_tone(), TooltipTone::Negative);

        let board = model.row(SensorComponent::Board).unwrap();
        assert!(!board.available);
        assert!(
            board
                .cells
                .iter()
                .all(|c| c.source == ThermalSource::Missing)
        );
        assert!(board.cells.iter().all(|c| c.delta_peak_c.is_none()));
        assert!(board.scale_max_c > board.scale_min_c);
        assert!(!missing_sensor_hint(SensorComponent::Board).is_empty());
    }

    #[test]
    fn unknown_baseline_and_empty_input_never_panic() {
        let model = build_thermal_comparison(&[], "nope");
        assert!(model.is_empty());
        assert_eq!(model.rows.len(), 3);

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
}
