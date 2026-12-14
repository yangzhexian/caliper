pub mod cpu;
pub mod memory;

use caliper_core::{
    BenchmarkBatch, HardwareFingerprint, MetricUnit, SCHEMA_VERSION, ScenarioId, ScoreDirection,
    Subsystem, VerificationStatus, WorkloadResult, compute_sample_stats, find_scenario,
    normalized_score, weighted_geometric_mean,
};
use std::hint::black_box;
use std::thread;
use std::time::{Duration, Instant};
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;

#[derive(Debug, Clone)]
pub struct RunConfig {
    pub iterations: usize,
    pub quick: bool,
    pub cooldown_ms: u64,
    pub threads_override: Option<usize>,
}

impl Default for RunConfig {
    fn default() -> Self {
        Self {
            iterations: 3,
            quick: false,
            cooldown_ms: 300,
            threads_override: None,
        }
    }
}

#[derive(Debug, Clone)]
pub struct IterationMeasurement {
    pub value: f64,
    pub checksum: Option<String>,
    pub verification_ok: bool,
    pub expected_checksum: Option<String>,
}

pub trait Workload: Send + Sync {
    fn id(&self) -> &'static str;
    fn display_name(&self) -> &'static str;
    fn subsystem(&self) -> Subsystem;
    fn unit(&self) -> MetricUnit;
    fn direction(&self) -> ScoreDirection;
    /// Reference value corresponding to a normalized score of 1000.0.
    fn reference_value(&self) -> f64;
    fn run_iteration(&self, config: &RunConfig) -> IterationMeasurement;
}

pub fn builtin_workloads() -> Vec<Box<dyn Workload>> {
    vec![
        Box::new(cpu::ScalarBoostWorkload),
        Box::new(cpu::Fp64GemmMtWorkload),
        Box::new(memory::StreamTriadWorkload),
        Box::new(memory::PointerChaseLatencyWorkload),
    ]
}

pub fn find_workload(id: &str) -> Option<Box<dyn Workload>> {
    builtin_workloads().into_iter().find(|w| w.id() == id)
}

/// Executes a single workload using Warm-up -> N iterations -> stats & verification.
pub fn execute_workload(workload: &dyn Workload, config: &RunConfig) -> WorkloadResult {
    let iters = config.iterations.max(1);
    let started = Instant::now();

    // Warm-up iteration (discarded from score to prime caches and boost state).
    let warmup = workload.run_iteration(config);
    black_box(warmup.value);

    let mut samples = Vec::with_capacity(iters);
    let mut verification = VerificationStatus::NotApplicable;

    for _ in 0..iters {
        let m = workload.run_iteration(config);
        samples.push(m.value);
        if let Some(actual) = m.checksum {
            if !m.verification_ok {
                verification = VerificationStatus::Failed {
                    expected: m.expected_checksum.unwrap_or_else(|| "expected".into()),
                    actual,
                };
            } else if !matches!(verification, VerificationStatus::Failed { .. }) {
                verification = VerificationStatus::Passed { checksum: actual };
            }
        }
    }

    let summary = compute_sample_stats(&samples);
    let score = normalized_score(
        summary.primary(),
        workload.reference_value(),
        workload.direction(),
    );

    WorkloadResult {
        workload_id: workload.id().to_string(),
        display_name: workload.display_name().to_string(),
        subsystem: workload.subsystem(),
        unit: workload.unit(),
        direction: workload.direction(),
        samples,
        summary,
        normalized_score: score,
        duration_ms: started.elapsed().as_millis() as u64,
        verification,
        telemetry: None,
        series_points: vec![],
    }
}

/// Runs all workloads configured for a scenario and returns a complete `BenchmarkBatch`.
pub fn run_scenario(
    scenario_id: ScenarioId,
    label: impl Into<String>,
    tags: Vec<String>,
    notes: impl Into<String>,
    hardware: HardwareFingerprint,
    config: &RunConfig,
    mut on_progress: impl FnMut(&str, usize, usize),
) -> BenchmarkBatch {
    let profile = find_scenario(scenario_id)
        .unwrap_or_else(|| find_scenario(ScenarioId::OverclockTuning).expect("builtin scenario"));
    let total = profile.workloads.len();
    let mut results = Vec::with_capacity(total);
    let mut weighted_scores = Vec::with_capacity(total);
    let mut warnings = Vec::new();

    for (idx, item) in profile.workloads.iter().enumerate() {
        on_progress(&item.workload_id, idx + 1, total);
        if let Some(workload) = find_workload(&item.workload_id) {
            let res = execute_workload(workload.as_ref(), config);
            if matches!(res.verification, VerificationStatus::Failed { .. }) {
                warnings.push(format!(
                    "Verification failed on {} — check CPU CO undervolt or RAM stability!",
                    res.workload_id
                ));
            }
            if res.summary.count > 1 && res.summary.cv_percent >= 3.5 {
                warnings.push(format!(
                    "High run variance on {} (CV = {:.2}%) — possible thermal throttling or background load.",
                    res.workload_id, res.summary.cv_percent
                ));
            }
            weighted_scores.push((res.normalized_score, item.weight));
            results.push(res);

            if idx + 1 < total && config.cooldown_ms > 0 && !config.quick {
                thread::sleep(Duration::from_millis(config.cooldown_ms));
            }
        }
    }

    let now = OffsetDateTime::now_utc();
    let created_at_utc = now
        .format(&Rfc3339)
        .unwrap_or_else(|_| "1970-01-01T00:00:00Z".into());
    let stamp = format!(
        "{:04}{:02}{:02}-{:02}{:02}{:02}",
        now.year(),
        u8::from(now.month()),
        now.day(),
        now.hour(),
        now.minute(),
        now.second()
    );
    let suffix = (now.unix_timestamp_nanos() as u64) & 0xFFFF;
    let id = format!("{stamp}-{suffix:04x}");

    BenchmarkBatch {
        schema_version: SCHEMA_VERSION,
        id,
        label: label.into(),
        tags,
        notes: notes.into(),
        scenario_id: profile.id,
        created_at_utc,
        app_version: env!("CARGO_PKG_VERSION").to_string(),
        hardware,
        results,
        composite_score: weighted_geometric_mean(&weighted_scores),
        warnings,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn executes_overclock_tuning_quick_scenario_with_valid_checksums() {
        let cfg = RunConfig {
            iterations: 1,
            quick: true,
            cooldown_ms: 0,
            threads_override: Some(2),
        };
        let batch = run_scenario(
            ScenarioId::OverclockTuning,
            "unit-test",
            vec!["test".into()],
            "",
            HardwareFingerprint::default(),
            &cfg,
            |_, _, _| {},
        );
        assert_eq!(batch.results.len(), 4);
        assert!(batch.composite_score.unwrap_or(0.0) > 0.0);
        for res in &batch.results {
            assert!(!matches!(
                res.verification,
                VerificationStatus::Failed { .. }
            ));
            assert!(res.summary.primary() > 0.0);
        }
    }
}
