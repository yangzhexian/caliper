//! Strategy-aware suite execution (WP-504): custom rounds and time-bounded stress loops.
//!
//! Strategies never touch kernel code or scoring formulas. A stress loop simply runs the same
//! `warm-up -> 1 measured iteration` cycle for every workload, back-to-back, pass after pass, and
//! merges every pass's raw samples into one `WorkloadResult` per workload so the persisted
//! statistics are computed exactly like a single run with more iterations.

use crate::{
    BatchRunOutput, RunConfig, build_batch, collect_result_warnings,
    execute_workload_with_telemetry, find_workload,
};
use caliper_core::{
    CustomPreset, HardwareFingerprint, RunProfile, RunStrategy, ScenarioId, TelemetryProvider,
    TelemetrySample, VerificationStatus, WorkloadResult, compute_sample_stats, find_scenario,
    normalized_score, summarize_telemetry_samples, weighted_geometric_mean,
};
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::{Duration, Instant};

/// Progress snapshot emitted right before each workload executes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PlanProgress<'a> {
    pub workload_id: &'a str,
    /// 1-based position of the workload within the current pass.
    pub step: usize,
    /// Number of workloads in one pass.
    pub total: usize,
    /// 1-based suite pass (always `1` unless running a stress loop).
    pub pass: u32,
    /// Milliseconds since the run started.
    pub elapsed_ms: u64,
}

/// What to execute with a [`RunStrategy`].
#[derive(Debug, Clone, Copy)]
pub enum PlanTarget<'a> {
    Scenario(ScenarioId),
    Preset(&'a CustomPreset),
}

/// Result of a strategy-aware run.
#[derive(Debug, Clone)]
pub struct StrategyRunOutput {
    pub output: BatchRunOutput,
    pub completed_passes: u32,
    /// `true` when cancellation stopped the run before its natural end.
    pub stopped_early: bool,
    /// `true` when every planned workload produced at least one result.
    pub covered_all_workloads: bool,
}

/// Applies `strategy` to a base config (preset/default iterations and cooldown).
pub fn resolve_run_config(base: &RunConfig, strategy: RunStrategy) -> RunConfig {
    RunConfig {
        iterations: strategy.iterations(base.iterations),
        cooldown_ms: strategy.cooldown_ms(base.cooldown_ms),
        quick: strategy.is_quick(),
        ..base.clone()
    }
}

/// Runs `target` with `strategy`. `base_config.iterations` / `cooldown_ms` should hold the
/// preset (or scenario) defaults; the strategy decides the effective values.
///
/// `cancel` is polled before every workload; when set, the run stops after the workload in
/// flight finishes and returns whatever was measured with `stopped_early = true`.
#[allow(clippy::too_many_arguments)]
pub fn run_with_strategy(
    target: PlanTarget<'_>,
    label: impl Into<String>,
    tags: Vec<String>,
    notes: impl Into<String>,
    hardware: HardwareFingerprint,
    base_config: &RunConfig,
    strategy: RunStrategy,
    cancel: Option<&AtomicBool>,
    on_progress: impl FnMut(&PlanProgress<'_>),
    telemetry: Option<&dyn TelemetryProvider>,
) -> StrategyRunOutput {
    let config = resolve_run_config(base_config, strategy);
    let (scenario_id, preset_id, preset_name, plan, config) = match target {
        PlanTarget::Scenario(sid) => {
            let profile = find_scenario(sid).unwrap_or_else(|| {
                find_scenario(ScenarioId::OverclockTuning).expect("builtin scenario")
            });
            let plan: Vec<(String, f64)> = profile
                .workloads
                .iter()
                .map(|w| (w.workload_id.clone(), w.weight))
                .collect();
            (profile.id, None, None, plan, config)
        }
        PlanTarget::Preset(preset) => {
            let normalized = preset.normalized().unwrap_or_else(|_| preset.clone());
            let plan: Vec<(String, f64)> = normalized
                .workloads
                .iter()
                .map(|w| (w.workload_id.clone(), w.weight))
                .collect();
            let cfg = RunConfig {
                soak_duration_secs: config.soak_duration_secs.or(normalized.soak_duration_secs),
                ..config
            };
            let pid = (!normalized.id.is_empty()).then_some(normalized.id);
            let pname = (!normalized.name.is_empty()).then_some(normalized.name);
            (ScenarioId::Custom, pid, pname, plan, cfg)
        }
    };
    execute_plan(
        PlanMeta {
            scenario_id,
            preset_id,
            preset_name,
            label: label.into(),
            tags,
            notes: notes.into(),
            hardware,
        },
        &plan,
        &config,
        strategy,
        cancel,
        on_progress,
        telemetry,
    )
}

pub(crate) struct PlanMeta {
    pub scenario_id: ScenarioId,
    pub preset_id: Option<String>,
    pub preset_name: Option<String>,
    pub label: String,
    pub tags: Vec<String>,
    pub notes: String,
    pub hardware: HardwareFingerprint,
}

struct WorkloadSlot {
    result: WorkloadResult,
    samples: Vec<TelemetrySample>,
    passes: u32,
    reference: f64,
}

/// Core loop shared by every public run entry point.
pub(crate) fn execute_plan(
    meta: PlanMeta,
    plan: &[(String, f64)],
    config: &RunConfig,
    strategy: RunStrategy,
    cancel: Option<&AtomicBool>,
    mut on_progress: impl FnMut(&PlanProgress<'_>),
    telemetry: Option<&dyn TelemetryProvider>,
) -> StrategyRunOutput {
    let started = Instant::now();
    let total = plan.len();
    let deadline = strategy.stress_duration_secs().map(Duration::from_secs);
    let mut slots: Vec<Option<WorkloadSlot>> = (0..total).map(|_| None).collect();
    let mut warnings = Vec::new();
    let mut telemetry_samples = Vec::new();
    let mut stopped_early = false;
    let mut completed_passes = 0_u32;

    if let Some(provider) = telemetry {
        warnings.extend(provider.preflight_check());
    }

    let is_cancelled = || cancel.is_some_and(|c| c.load(Ordering::Relaxed));
    let deadline_reached = |started: &Instant| deadline.is_some_and(|d| started.elapsed() >= d);

    let mut pass = 0_u32;
    'passes: loop {
        pass += 1;
        let mut pass_complete = true;
        for (idx, (workload_id, _weight)) in plan.iter().enumerate() {
            if is_cancelled() {
                stopped_early = true;
                break 'passes;
            }
            // Pass 1 always covers every workload; later stress passes stop at the deadline.
            if pass > 1 && deadline_reached(&started) {
                pass_complete = false;
                break;
            }
            on_progress(&PlanProgress {
                workload_id,
                step: idx + 1,
                total,
                pass,
                elapsed_ms: started.elapsed().as_millis() as u64,
            });
            let Some(workload) = find_workload(workload_id) else {
                if pass == 1 {
                    warnings.push(format!("Requested workload '{workload_id}' was not found."));
                }
                continue;
            };
            let (res, capture) =
                execute_workload_with_telemetry(workload.as_ref(), config, telemetry);
            warnings.extend(capture.warnings);
            telemetry_samples.extend(capture.samples.iter().cloned());
            match slots[idx].as_mut() {
                None => {
                    slots[idx] = Some(WorkloadSlot {
                        result: res,
                        samples: capture.samples,
                        passes: 1,
                        reference: workload.reference_value(),
                    });
                }
                Some(slot) => merge_pass(slot, res, capture.samples),
            }

            let more_in_pass = idx + 1 < total;
            if more_in_pass && config.cooldown_ms > 0 && !config.quick && deadline.is_none() {
                thread::sleep(Duration::from_millis(config.cooldown_ms));
            }
        }
        if pass_complete {
            completed_passes = pass;
        }
        if deadline.is_none() || deadline_reached(&started) || !pass_complete {
            break;
        }
    }

    let covered_all_workloads = slots.iter().all(Option::is_some);
    let mut results = Vec::with_capacity(total);
    let mut weighted = Vec::with_capacity(total);
    for (slot, (_, weight)) in slots.into_iter().zip(plan.iter()) {
        if let Some(slot) = slot {
            collect_result_warnings(&slot.result, &mut warnings);
            weighted.push((slot.result.normalized_score, *weight));
            results.push(slot.result);
        }
    }
    if stopped_early {
        warnings.push("Run stopped early by the user.".to_string());
    }

    let mode = if config.quick && strategy == RunStrategy::Standard {
        "quick"
    } else {
        strategy.as_str()
    };
    let profile = RunProfile {
        mode: mode.to_string(),
        iterations: config.iterations.max(1).min(u32::MAX as usize) as u32,
        passes: completed_passes.max(u32::from(!results.is_empty())),
        target_duration_secs: strategy.stress_duration_secs(),
        elapsed_secs: started.elapsed().as_secs(),
        stopped_early,
        stress_target: None,
        stress_intensity: None,
    };

    let mut batch = build_batch(
        meta.scenario_id,
        meta.preset_id,
        meta.preset_name,
        meta.label,
        meta.tags,
        meta.notes,
        meta.hardware,
        results,
        weighted_geometric_mean(&weighted),
        warnings,
    );
    batch.run_profile = Some(profile);

    StrategyRunOutput {
        output: BatchRunOutput {
            batch,
            telemetry_samples,
        },
        completed_passes,
        stopped_early,
        covered_all_workloads,
    }
}

/// Folds another pass of the same workload into `slot` (samples concatenated, statistics and
/// score recomputed with the unchanged kernel reference value).
fn merge_pass(slot: &mut WorkloadSlot, next: WorkloadResult, capture: Vec<TelemetrySample>) {
    let prior_passes = f64::from(slot.passes);
    let acc = &mut slot.result;
    acc.samples.extend(next.samples.iter().copied());
    acc.summary = compute_sample_stats(&acc.samples);
    acc.normalized_score = normalized_score(acc.summary.primary(), slot.reference, acc.direction);
    acc.duration_ms = acc.duration_ms.saturating_add(next.duration_ms);
    if acc.started_at_utc.is_none() {
        acc.started_at_utc = next.started_at_utc;
    }
    if next.ended_at_utc.is_some() {
        acc.ended_at_utc = next.ended_at_utc;
    }
    match next.verification {
        failed @ VerificationStatus::Failed { .. } => acc.verification = failed,
        passed @ VerificationStatus::Passed { .. } => {
            if !matches!(acc.verification, VerificationStatus::Failed { .. }) {
                acc.verification = passed;
            }
        }
        VerificationStatus::NotApplicable => {}
    }
    for (k, v) in next.attributes {
        acc.attributes.insert(k, v);
    }
    for (k, v) in next.extra_metrics {
        let merged = match acc.extra_metrics.get(&k) {
            None => v,
            Some(&old) if k.ends_with("_err") => {
                if old.is_finite() && v.is_finite() {
                    old.max(v)
                } else {
                    f64::NAN
                }
            }
            Some(&old) => (old * prior_passes + v) / (prior_passes + 1.0),
        };
        acc.extra_metrics.insert(k, merged);
    }
    for pt in next.series_points {
        if let Some(existing) = acc
            .series_points
            .iter_mut()
            .find(|p| p.x_label == pt.x_label && p.x_value.total_cmp(&pt.x_value).is_eq())
        {
            existing.y_value =
                (existing.y_value * prior_passes + pt.y_value) / (prior_passes + 1.0);
        } else {
            acc.series_points.push(pt);
        }
    }

    let source = acc
        .telemetry
        .as_ref()
        .and_then(|t| t.source.clone())
        .or_else(|| next.telemetry.as_ref().and_then(|t| t.source.clone()))
        .unwrap_or_default();
    slot.samples.extend(capture);
    acc.telemetry = summarize_telemetry_samples(&slot.samples, &source)
        .or_else(|| acc.telemetry.take())
        .or(next.telemetry);
    slot.passes += 1;
}

#[cfg(test)]
mod tests {
    use super::*;
    use caliper_core::{MetricUnit, SampleStats, ScoreDirection, SeriesPoint, Subsystem};
    use std::collections::BTreeMap;

    fn result(samples: &[f64], verification: VerificationStatus) -> WorkloadResult {
        let summary = compute_sample_stats(samples);
        WorkloadResult {
            workload_id: "cpu.scalar_boost.v1".into(),
            display_name: "x".into(),
            subsystem: Subsystem::Cpu,
            unit: MetricUnit::Points,
            direction: ScoreDirection::HigherIsBetter,
            samples: samples.to_vec(),
            normalized_score: normalized_score(
                summary.primary(),
                100.0,
                ScoreDirection::HigherIsBetter,
            ),
            summary,
            duration_ms: 1000,
            verification,
            started_at_utc: Some("2026-12-18T00:00:00Z".into()),
            ended_at_utc: Some("2026-12-18T00:00:01Z".into()),
            telemetry: None,
            series_points: vec![SeriesPoint {
                x_label: "1T".into(),
                x_value: 1.0,
                y_value: samples[0],
            }],
            attributes: BTreeMap::new(),
            extra_metrics: BTreeMap::from([
                ("ratio".to_string(), samples[0]),
                ("residual_rel_err".to_string(), samples[0] / 1e6),
            ]),
        }
    }

    #[test]
    fn merge_pass_concatenates_samples_and_recomputes_score_with_same_reference() {
        let first = result(
            &[100.0],
            VerificationStatus::Passed {
                checksum: "a".into(),
            },
        );
        let mut slot = WorkloadSlot {
            result: first,
            samples: vec![TelemetrySample {
                cpu_temp_c: Some(70.0),
                ..Default::default()
            }],
            passes: 1,
            reference: 100.0,
        };
        merge_pass(
            &mut slot,
            result(
                &[120.0],
                VerificationStatus::Passed {
                    checksum: "b".into(),
                },
            ),
            vec![TelemetrySample {
                cpu_temp_c: Some(80.0),
                ..Default::default()
            }],
        );
        assert_eq!(slot.passes, 2);
        assert_eq!(slot.result.samples, vec![100.0, 120.0]);
        assert_eq!(slot.result.summary.count, 2);
        assert!((slot.result.summary.median - 110.0).abs() < 1e-9);
        assert!((slot.result.normalized_score - 1100.0).abs() < 1e-6);
        assert_eq!(slot.result.duration_ms, 2000);
        assert!((slot.result.extra_metrics["ratio"] - 110.0).abs() < 1e-9);
        assert!((slot.result.extra_metrics["residual_rel_err"] - 120.0 / 1e6).abs() < 1e-15);
        assert!((slot.result.series_points[0].y_value - 110.0).abs() < 1e-9);
        let tel = slot.result.telemetry.as_ref().expect("summary rebuilt");
        assert!((tel.peak_cpu_temp_c.unwrap() - 80.0).abs() < 1e-9);
        assert_eq!(tel.sample_count, Some(2));

        // A failed pass dominates verification for the whole merged result.
        merge_pass(
            &mut slot,
            result(
                &[90.0],
                VerificationStatus::Failed {
                    expected: "e".into(),
                    actual: "x".into(),
                },
            ),
            vec![],
        );
        assert!(matches!(
            slot.result.verification,
            VerificationStatus::Failed { .. }
        ));
        merge_pass(
            &mut slot,
            result(
                &[95.0],
                VerificationStatus::Passed {
                    checksum: "c".into(),
                },
            ),
            vec![],
        );
        assert!(matches!(
            slot.result.verification,
            VerificationStatus::Failed { .. }
        ));
        assert_eq!(slot.result.summary.count, 4);
        let _unused = SampleStats::default();
    }

    #[test]
    fn resolve_run_config_applies_strategy_policies() {
        let base = RunConfig {
            iterations: 4,
            cooldown_ms: 700,
            ..RunConfig::default()
        };
        let q = resolve_run_config(&base, RunStrategy::Quick);
        assert_eq!((q.iterations, q.cooldown_ms, q.quick), (1, 0, true));
        let s = resolve_run_config(&base, RunStrategy::Standard);
        assert_eq!((s.iterations, s.cooldown_ms, s.quick), (4, 700, false));
        let r = resolve_run_config(&base, RunStrategy::rounds(9));
        assert_eq!((r.iterations, r.cooldown_ms, r.quick), (9, 700, false));
        let st = resolve_run_config(&base, RunStrategy::stress_minutes(5));
        assert_eq!((st.iterations, st.cooldown_ms, st.quick), (1, 0, false));
    }

    #[test]
    fn cancelled_run_stops_before_first_workload_without_panicking() {
        let cancel = AtomicBool::new(true);
        let mut seen = 0;
        let out = run_with_strategy(
            PlanTarget::Scenario(ScenarioId::OverclockTuning),
            "cancelled",
            vec![],
            "",
            HardwareFingerprint::default(),
            &RunConfig::default(),
            RunStrategy::rounds(3),
            Some(&cancel),
            |_| seen += 1,
            None,
        );
        assert_eq!(seen, 0);
        assert!(out.stopped_early);
        assert!(!out.covered_all_workloads);
        assert_eq!(out.completed_passes, 0);
        assert!(out.output.batch.results.is_empty());
        let profile = out.output.batch.run_profile.expect("profile");
        assert!(profile.stopped_early);
        assert_eq!(profile.mode, "rounds");
        assert_eq!(profile.passes, 0);
    }

    #[test]
    fn short_stress_loop_repeats_suite_until_deadline_and_merges_passes() {
        let preset = CustomPreset::new(
            "Stress pair",
            "",
            vec![caliper_core::ScenarioWorkloadWeight {
                workload_id: "cpu.scalar_boost.v1".into(),
                weight: 1.0,
            }],
        );
        let base = RunConfig {
            iterations: 3,
            threads_override: Some(2),
            ..RunConfig::default()
        };
        let mut passes_seen = Vec::new();
        // 1 second target: enough for several scalar passes on any machine.
        let strategy = RunStrategy::Stress { duration_secs: 1 };
        let out = run_with_strategy(
            PlanTarget::Preset(&preset),
            "stress",
            vec![],
            "",
            HardwareFingerprint::default(),
            &base,
            strategy,
            None,
            |p| passes_seen.push(p.pass),
            None,
        );
        assert!(!out.stopped_early);
        assert!(out.covered_all_workloads);
        assert!(out.completed_passes >= 1);
        assert_eq!(passes_seen.first(), Some(&1));
        let batch = &out.output.batch;
        assert_eq!(batch.results.len(), 1);
        assert_eq!(batch.results[0].samples.len(), passes_seen.len());
        let profile = batch.run_profile.as_ref().expect("profile");
        assert_eq!(profile.mode, "stress");
        assert_eq!(profile.iterations, 1);
        assert_eq!(profile.target_duration_secs, Some(1));
        assert!(profile.elapsed_secs >= 1 || passes_seen.len() == 1);
        assert!(batch.composite_score.unwrap_or(0.0) > 0.0);
    }
}
