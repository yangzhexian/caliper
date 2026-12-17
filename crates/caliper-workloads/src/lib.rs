pub mod compression;
pub mod cpu;
pub mod cpu_fft;
pub mod cpu_gemm;
pub mod cpu_scaling;
pub mod gpu;
pub mod gpu_context;
pub mod gpu_shaders;
pub mod llm_decode;
pub mod memory;
pub mod memory_ladder;
pub mod simd;
pub mod storage;
pub mod storage_io;

use caliper_core::{
    BASELINE_VERSION, BenchmarkBatch, CustomPreset, HardwareFingerprint, MetricUnit,
    SCHEMA_VERSION, ScenarioId, ScoreDirection, SeriesPoint, Subsystem, TelemetryProvider,
    TelemetrySample, VerificationStatus, WorkloadResult, WorkloadTelemetryCapture,
    compute_sample_stats, find_scenario, lookup_baseline, normalized_score,
    weighted_geometric_mean,
};
use std::collections::BTreeMap;
use std::hint::black_box;
use std::path::PathBuf;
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
    pub soak_duration_secs: Option<u64>,
    pub storage_dir: Option<PathBuf>,
    pub gpu_adapter_filter: Option<String>,
}

impl Default for RunConfig {
    fn default() -> Self {
        Self {
            iterations: 3,
            quick: false,
            cooldown_ms: 300,
            threads_override: None,
            soak_duration_secs: None,
            storage_dir: None,
            gpu_adapter_filter: None,
        }
    }
}

impl RunConfig {
    /// Returns the target directory for storage Direct I/O temporary test files,
    /// falling back to `<temp_dir>/caliper-storage-bench`.
    pub fn resolved_storage_dir(&self) -> PathBuf {
        self.storage_dir
            .clone()
            .unwrap_or_else(|| std::env::temp_dir().join("caliper-storage-bench"))
    }
}

#[derive(Debug, Clone)]
pub struct IterationMeasurement {
    pub value: f64,
    pub checksum: Option<String>,
    pub verification_ok: bool,
    pub expected_checksum: Option<String>,
    pub series_points: Vec<SeriesPoint>,
    pub attributes: BTreeMap<String, String>,
    pub extra_metrics: BTreeMap<String, f64>,
}

impl IterationMeasurement {
    /// Creates a measurement with empty metadata/series and `verification_ok = true`.
    pub fn new(value: f64) -> Self {
        Self {
            value,
            checksum: None,
            verification_ok: true,
            expected_checksum: None,
            series_points: Vec::new(),
            attributes: BTreeMap::new(),
            extra_metrics: BTreeMap::new(),
        }
    }
}

/// Resolves the canonical `1000 pts` reference value for a built-in workload ID from
/// `caliper_core`'s versioned baseline registry (`BASELINE_VERSION`).
pub(crate) fn baseline_reference_value(workload_id: &str) -> f64 {
    lookup_baseline(workload_id)
        .unwrap_or_else(|| {
            panic!(
                "builtin workload '{workload_id}' is missing from caliper_core baseline registry"
            )
        })
        .reference_value
}

pub trait Workload: Send + Sync {
    fn id(&self) -> &'static str;
    fn display_name(&self) -> &'static str;
    fn subsystem(&self) -> Subsystem;
    fn unit(&self) -> MetricUnit;
    fn direction(&self) -> ScoreDirection;
    /// Reference value corresponding to a normalized score of 1000.0.
    fn reference_value(&self) -> f64;
    /// Returns `true` for legacy workloads retained only for historical batch compatibility.
    fn is_legacy(&self) -> bool {
        false
    }
    /// Returns `true` for fixed-duration sustained workloads (e.g. thermal soak) that run
    /// one short warm-up plus a single full-duration pass rather than `1 + iterations` passes.
    fn is_sustained(&self) -> bool {
        false
    }
    /// Warm-up phase executed before formal measurement and discarded from scoring.
    fn run_warmup(&self, config: &RunConfig) {
        let warmup = self.run_iteration(config);
        black_box(warmup.value);
    }
    fn run_iteration(&self, config: &RunConfig) -> IterationMeasurement;
}

pub fn builtin_workloads() -> Vec<Box<dyn Workload>> {
    vec![
        Box::new(cpu::ScalarBoostWorkload),
        Box::new(cpu::Fp64GemmMtWorkload),
        Box::new(cpu_gemm::Fp64GemmSimdWorkload),
        Box::new(cpu_fft::Fp64FftMtWorkload),
        Box::new(cpu_scaling::CpuThreadScalingWorkload),
        Box::new(compression::CompressionMixWorkload),
        Box::new(compression::ThermalSoakWorkload),
        Box::new(memory::StreamTriadWorkload),
        Box::new(memory::PointerChaseLatencyWorkload),
        Box::new(memory_ladder::CacheLatencyLadderWorkload),
        Box::new(llm_decode::LlmDecodeQ4CpuWorkload),
        Box::new(gpu::GpuFp32ComputeWorkload),
        Box::new(gpu::GpuFp16GemmWorkload),
        Box::new(gpu::GpuVramBandwidthWorkload),
        Box::new(gpu::GpuPcieTransferWorkload),
        Box::new(gpu::GpuFramePacingSimWorkload),
        Box::new(llm_decode::LlmDecodeQ4GpuWorkload),
        Box::new(storage::Seq1mQ8T1Workload),
        Box::new(storage::Seq1mQ1T1Workload),
        Box::new(storage::Rnd4kQ32T16Workload),
        Box::new(storage::Rnd4kQ1T1Workload),
        Box::new(storage::Mixed70r30w4kWorkload),
    ]
}

/// Returns IDs of all active built-in workloads matching `subsystems`,
/// excluding legacy compatibility kernels and fixed-duration sustained soak workloads.
pub fn active_workloads_for_subsystems(subsystems: &[Subsystem]) -> Vec<String> {
    builtin_workloads()
        .into_iter()
        .filter(|w| !w.is_legacy() && !w.is_sustained() && subsystems.contains(&w.subsystem()))
        .map(|w| w.id().to_string())
        .collect()
}

pub fn find_workload(id: &str) -> Option<Box<dyn Workload>> {
    builtin_workloads().into_iter().find(|w| w.id() == id)
}

/// Output of a benchmark batch execution including captured live telemetry samples.
#[derive(Debug, Clone)]
pub struct BatchRunOutput {
    pub batch: BenchmarkBatch,
    pub telemetry_samples: Vec<TelemetrySample>,
}

/// Executes a single workload using Warm-up -> formal execution -> stats & verification.
/// Sustained workloads run one short `run_warmup` followed by a single fixed-duration
/// `run_iteration`, using the returned window `series_points` as `samples`.
pub fn execute_workload(workload: &dyn Workload, config: &RunConfig) -> WorkloadResult {
    execute_workload_with_telemetry(workload, config, None).0
}

/// Executes a single workload with an optional `TelemetryProvider`.
///
/// The telemetry sampling window starts immediately after `run_warmup` completes
/// and stops right after the final formal iteration, attaching `started_at_utc`,
/// `ended_at_utc`, and `telemetry` to the resulting `WorkloadResult`.
pub fn execute_workload_with_telemetry(
    workload: &dyn Workload,
    config: &RunConfig,
    telemetry: Option<&dyn TelemetryProvider>,
) -> (WorkloadResult, WorkloadTelemetryCapture) {
    let sustained = workload.is_sustained();
    let iters = if sustained {
        1
    } else {
        config.iterations.max(1)
    };
    let started = Instant::now();

    // Warm-up phase (discarded from score to prime caches and boost state).
    workload.run_warmup(config);

    let active_window = telemetry.and_then(|provider| provider.start_window(workload.id()));
    let started_at_utc = Some(utc_now_rfc3339());

    let mut samples = Vec::with_capacity(iters);
    let mut verification = VerificationStatus::NotApplicable;
    let mut attributes = BTreeMap::new();
    let mut extra_metric_samples: BTreeMap<String, Vec<f64>> = BTreeMap::new();
    let mut series_buckets: Vec<(String, f64, Vec<f64>)> = Vec::new();

    for _ in 0..iters {
        let m = workload.run_iteration(config);
        if sustained && !m.series_points.is_empty() {
            samples.extend(m.series_points.iter().map(|pt| pt.y_value));
        } else {
            samples.push(m.value);
        }
        update_verification(
            &mut verification,
            m.checksum,
            m.expected_checksum,
            m.verification_ok,
        );
        merge_iteration_metadata(
            &mut attributes,
            &mut extra_metric_samples,
            &mut series_buckets,
            m.attributes,
            m.extra_metrics,
            m.series_points,
        );
    }

    let ended_at_utc = Some(utc_now_rfc3339());
    let capture = active_window.map(|w| w.stop()).unwrap_or_default();

    let extra_metrics = aggregate_extra_metrics(extra_metric_samples);
    let series_points = aggregate_series_points(series_buckets);
    let summary = compute_sample_stats(&samples);
    let score = normalized_score(
        summary.primary(),
        workload.reference_value(),
        workload.direction(),
    );

    let result = WorkloadResult {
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
        started_at_utc,
        ended_at_utc,
        telemetry: capture.summary.clone(),
        series_points,
        attributes,
        extra_metrics,
    };

    (result, capture)
}

fn utc_now_rfc3339() -> String {
    OffsetDateTime::now_utc()
        .format(&Rfc3339)
        .unwrap_or_else(|_| "1970-01-01T00:00:00Z".into())
}

fn update_verification(
    verification: &mut VerificationStatus,
    checksum: Option<String>,
    expected_checksum: Option<String>,
    verification_ok: bool,
) {
    if let Some(actual) = checksum {
        if !verification_ok {
            *verification = VerificationStatus::Failed {
                expected: expected_checksum.unwrap_or_else(|| "expected".into()),
                actual,
            };
        } else if !matches!(verification, VerificationStatus::Failed { .. }) {
            *verification = VerificationStatus::Passed { checksum: actual };
        }
    } else if !verification_ok {
        *verification = VerificationStatus::Failed {
            expected: expected_checksum.unwrap_or_else(|| "expected".into()),
            actual: "verification failed".into(),
        };
    }
}

fn merge_iteration_metadata(
    attributes: &mut BTreeMap<String, String>,
    extra_metric_samples: &mut BTreeMap<String, Vec<f64>>,
    series_buckets: &mut Vec<(String, f64, Vec<f64>)>,
    iter_attrs: BTreeMap<String, String>,
    iter_metrics: BTreeMap<String, f64>,
    iter_series: Vec<SeriesPoint>,
) {
    for (k, v) in iter_attrs {
        attributes.insert(k, v);
    }
    for (k, v) in iter_metrics {
        extra_metric_samples.entry(k).or_default().push(v);
    }
    for pt in iter_series {
        let x_val = if pt.x_value == 0.0 { 0.0 } else { pt.x_value };
        if let Some((_, _, ys)) = series_buckets
            .iter_mut()
            .find(|(lbl, xv, _)| *lbl == pt.x_label && xv.total_cmp(&x_val).is_eq())
        {
            ys.push(pt.y_value);
        } else {
            series_buckets.push((pt.x_label, x_val, vec![pt.y_value]));
        }
    }
}

fn aggregate_extra_metrics(samples_by_key: BTreeMap<String, Vec<f64>>) -> BTreeMap<String, f64> {
    let mut aggregated = BTreeMap::new();
    for (k, vals) in samples_by_key {
        if vals.is_empty() {
            continue;
        }
        let value = if k.ends_with("_err") {
            vals.into_iter()
                .reduce(|acc, v| {
                    if !acc.is_finite() || !v.is_finite() {
                        f64::NAN
                    } else {
                        acc.max(v)
                    }
                })
                .unwrap_or(0.0)
        } else {
            compute_sample_stats(&vals).primary()
        };
        aggregated.insert(k, value);
    }
    aggregated
}

fn aggregate_series_points(buckets: Vec<(String, f64, Vec<f64>)>) -> Vec<SeriesPoint> {
    buckets
        .into_iter()
        .map(|(x_label, x_value, ys)| SeriesPoint {
            x_label,
            x_value,
            y_value: compute_sample_stats(&ys).primary(),
        })
        .collect()
}

/// Runs all workloads configured for a scenario and returns a complete `BenchmarkBatch`.
pub fn run_scenario(
    scenario_id: ScenarioId,
    label: impl Into<String>,
    tags: Vec<String>,
    notes: impl Into<String>,
    hardware: HardwareFingerprint,
    config: &RunConfig,
    on_progress: impl FnMut(&str, usize, usize),
) -> BenchmarkBatch {
    run_scenario_with_telemetry(
        scenario_id,
        label,
        tags,
        notes,
        hardware,
        config,
        on_progress,
        None,
    )
    .batch
}

/// Runs all workloads configured for a scenario with optional live telemetry capture.
pub fn run_scenario_with_telemetry(
    scenario_id: ScenarioId,
    label: impl Into<String>,
    tags: Vec<String>,
    notes: impl Into<String>,
    hardware: HardwareFingerprint,
    config: &RunConfig,
    on_progress: impl FnMut(&str, usize, usize),
    telemetry: Option<&dyn TelemetryProvider>,
) -> BatchRunOutput {
    let profile = find_scenario(scenario_id)
        .unwrap_or_else(|| find_scenario(ScenarioId::OverclockTuning).expect("builtin scenario"));
    let plan: Vec<(String, f64)> = profile
        .workloads
        .iter()
        .map(|w| (w.workload_id.clone(), w.weight))
        .collect();
    run_workload_plan(
        profile.id,
        None,
        None,
        &plan,
        label,
        tags,
        notes,
        hardware,
        config,
        on_progress,
        telemetry,
    )
}

/// Runs a saved `CustomPreset` using its configured workload weights and returns a `BenchmarkBatch`
/// tagged with `ScenarioId::Custom`, `preset_id`, `preset_name`, and `baseline_version`.
pub fn run_custom_preset(
    preset: &CustomPreset,
    label: impl Into<String>,
    tags: Vec<String>,
    notes: impl Into<String>,
    hardware: HardwareFingerprint,
    config: &RunConfig,
    on_progress: impl FnMut(&str, usize, usize),
) -> BenchmarkBatch {
    run_custom_preset_with_telemetry(
        preset,
        label,
        tags,
        notes,
        hardware,
        config,
        on_progress,
        None,
    )
    .batch
}

/// Runs a saved `CustomPreset` with optional live telemetry capture, applying the preset's
/// normalized workload weights and optional `soak_duration_secs` fallback.
#[allow(clippy::too_many_arguments)]
pub fn run_custom_preset_with_telemetry(
    preset: &CustomPreset,
    label: impl Into<String>,
    tags: Vec<String>,
    notes: impl Into<String>,
    hardware: HardwareFingerprint,
    config: &RunConfig,
    on_progress: impl FnMut(&str, usize, usize),
    telemetry: Option<&dyn TelemetryProvider>,
) -> BatchRunOutput {
    let normalized_preset = preset.normalized().unwrap_or_else(|_| preset.clone());
    let plan: Vec<(String, f64)> = normalized_preset
        .workloads
        .iter()
        .map(|w| (w.workload_id.clone(), w.weight))
        .collect();
    let effective_cfg = RunConfig {
        soak_duration_secs: config
            .soak_duration_secs
            .or(normalized_preset.soak_duration_secs),
        ..config.clone()
    };
    let preset_id = (!normalized_preset.id.is_empty()).then_some(normalized_preset.id);
    let preset_name = (!normalized_preset.name.is_empty()).then_some(normalized_preset.name);
    run_workload_plan(
        ScenarioId::Custom,
        preset_id,
        preset_name,
        &plan,
        label,
        tags,
        notes,
        hardware,
        &effective_cfg,
        on_progress,
        telemetry,
    )
}

/// Runs an explicit list of workload IDs with equal weights as a `ScenarioId::Custom` batch.
pub fn run_workloads(
    workload_ids: &[String],
    label: impl Into<String>,
    tags: Vec<String>,
    notes: impl Into<String>,
    hardware: HardwareFingerprint,
    config: &RunConfig,
    on_progress: impl FnMut(&str, usize, usize),
) -> BenchmarkBatch {
    run_workloads_with_telemetry(
        workload_ids,
        label,
        tags,
        notes,
        hardware,
        config,
        on_progress,
        None,
    )
    .batch
}

/// Runs an explicit list of workload IDs with optional live telemetry capture.
pub fn run_workloads_with_telemetry(
    workload_ids: &[String],
    label: impl Into<String>,
    tags: Vec<String>,
    notes: impl Into<String>,
    hardware: HardwareFingerprint,
    config: &RunConfig,
    on_progress: impl FnMut(&str, usize, usize),
    telemetry: Option<&dyn TelemetryProvider>,
) -> BatchRunOutput {
    let weight = if workload_ids.is_empty() {
        1.0
    } else {
        1.0 / (workload_ids.len() as f64)
    };
    let plan: Vec<(String, f64)> = workload_ids.iter().map(|id| (id.clone(), weight)).collect();
    run_workload_plan(
        ScenarioId::Custom,
        None,
        None,
        &plan,
        label,
        tags,
        notes,
        hardware,
        config,
        on_progress,
        telemetry,
    )
}

#[allow(clippy::too_many_arguments)]
fn run_workload_plan(
    scenario_id: ScenarioId,
    preset_id: Option<String>,
    preset_name: Option<String>,
    plan: &[(String, f64)],
    label: impl Into<String>,
    tags: Vec<String>,
    notes: impl Into<String>,
    hardware: HardwareFingerprint,
    config: &RunConfig,
    mut on_progress: impl FnMut(&str, usize, usize),
    telemetry: Option<&dyn TelemetryProvider>,
) -> BatchRunOutput {
    let total = plan.len();
    let mut results = Vec::with_capacity(total);
    let mut weighted_scores = Vec::with_capacity(total);
    let mut warnings = Vec::new();
    let mut telemetry_samples = Vec::new();

    if let Some(provider) = telemetry {
        warnings.extend(provider.preflight_check());
    }

    for (idx, (workload_id, weight)) in plan.iter().enumerate() {
        on_progress(workload_id, idx + 1, total);
        if let Some(workload) = find_workload(workload_id) {
            let (res, capture) =
                execute_workload_with_telemetry(workload.as_ref(), config, telemetry);
            warnings.extend(capture.warnings);
            telemetry_samples.extend(capture.samples);
            collect_result_warnings(&res, &mut warnings);
            weighted_scores.push((res.normalized_score, *weight));
            results.push(res);

            if idx + 1 < total && config.cooldown_ms > 0 && !config.quick {
                thread::sleep(Duration::from_millis(config.cooldown_ms));
            }
        } else {
            warnings.push(format!("Requested workload '{workload_id}' was not found."));
        }
    }

    let batch = build_batch(
        scenario_id,
        preset_id,
        preset_name,
        label.into(),
        tags,
        notes.into(),
        hardware,
        results,
        weighted_geometric_mean(&weighted_scores),
        warnings,
    );

    BatchRunOutput {
        batch,
        telemetry_samples,
    }
}

fn collect_result_warnings(res: &WorkloadResult, warnings: &mut Vec<String>) {
    if res.attributes.get("gpu_status").map(String::as_str) == Some("unavailable") {
        let reason = res
            .attributes
            .get("gpu_error")
            .map(String::as_str)
            .unwrap_or("no compatible GPU adapter found");
        warnings.push(format!(
            "GPU unavailable for {} — {reason}; skipped GPU execution.",
            res.workload_id
        ));
    }
    if matches!(res.verification, VerificationStatus::Failed { .. }) {
        let hint = match res.subsystem {
            Subsystem::Storage => "check storage integrity, drive health, or controller stability!",
            Subsystem::Gpu => "check GPU core/VRAM overclock, power limit, or driver stability!",
            _ => "check CPU CO undervolt or RAM stability!",
        };
        warnings.push(format!(
            "Verification failed on {} — {hint}",
            res.workload_id
        ));
    }
    if res.summary.count > 1 && res.summary.cv_percent >= 3.5 {
        warnings.push(format!(
            "High run variance on {} (CV = {:.2}%) — possible thermal throttling or background load.",
            res.workload_id, res.summary.cv_percent
        ));
    }
    if let Some(&tti) = res.extra_metrics.get("thermal_throttle_index_pct")
        && tti.is_finite()
        && tti >= 5.0
    {
        warnings.push(format!(
            "Thermal throttling detected on {} (Thermal Throttle Index = {:.2}% >= 5.0%) — check cooling, fan curve, or power limits.",
            res.workload_id, tti
        ));
    }
    if let Some(tel) = &res.telemetry
        && tel.clock_stretching_detected == Some(true)
    {
        let ratio_pct = tel.clock_stretch_ratio.unwrap_or(0.0) * 100.0;
        let rep = tel.avg_cpu_clock_mhz.unwrap_or(0.0);
        let eff = tel.avg_effective_clock_mhz.unwrap_or(0.0);
        warnings.push(format!(
            "Clock stretching detected on {} (effective {:.0} MHz vs reported {:.0} MHz, ratio {:.1}% < 94.0%) — check PBO Curve Optimizer undervolt or Vcore.",
            res.workload_id, eff, rep, ratio_pct
        ));
    }
}

#[allow(clippy::too_many_arguments)]
fn build_batch(
    scenario_id: ScenarioId,
    preset_id: Option<String>,
    preset_name: Option<String>,
    label: String,
    tags: Vec<String>,
    notes: String,
    hardware: HardwareFingerprint,
    results: Vec<WorkloadResult>,
    composite_score: Option<f64>,
    warnings: Vec<String>,
) -> BenchmarkBatch {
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
        label,
        tags,
        notes,
        scenario_id,
        created_at_utc,
        app_version: env!("CARGO_PKG_VERSION").to_string(),
        hardware,
        results,
        composite_score,
        warnings,
        baseline_version: Some(BASELINE_VERSION.to_string()),
        preset_id,
        preset_name,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct FailingMockWorkload;

    impl Workload for FailingMockWorkload {
        fn id(&self) -> &'static str {
            "test.failing_mock.v1"
        }

        fn display_name(&self) -> &'static str {
            "Failing Mock"
        }

        fn subsystem(&self) -> Subsystem {
            Subsystem::Cpu
        }

        fn unit(&self) -> MetricUnit {
            MetricUnit::Gflops
        }

        fn direction(&self) -> ScoreDirection {
            ScoreDirection::HigherIsBetter
        }

        fn reference_value(&self) -> f64 {
            100.0
        }

        fn run_iteration(&self, _config: &RunConfig) -> IterationMeasurement {
            let mut extra = BTreeMap::new();
            extra.insert("residual_rel_err".into(), 1e-6);
            IterationMeasurement {
                value: 100.0,
                checksum: Some("rel_err=1.00e-6".into()),
                verification_ok: false,
                expected_checksum: Some("rel_err<1e-12".into()),
                extra_metrics: extra,
                ..IterationMeasurement::new(100.0)
            }
        }
    }

    #[test]
    fn executes_overclock_tuning_quick_scenario_with_valid_checksums() {
        let cfg = RunConfig {
            iterations: 1,
            quick: true,
            cooldown_ms: 0,
            threads_override: Some(2),
            ..RunConfig::default()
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
        assert_eq!(batch.results.len(), 7);
        assert!(batch.composite_score.unwrap_or(0.0) > 0.0);
        for res in &batch.results {
            if res.subsystem == Subsystem::Gpu
                && res.attributes.get("gpu_status").map(String::as_str) == Some("unavailable")
            {
                assert!(matches!(
                    res.verification,
                    VerificationStatus::NotApplicable
                ));
                continue;
            }
            assert!(
                !matches!(res.verification, VerificationStatus::Failed { .. }),
                "workload {} failed verification: {:?}",
                res.workload_id,
                res.verification
            );
            if res.subsystem == Subsystem::Gpu {
                assert!(matches!(
                    res.verification,
                    VerificationStatus::Passed { .. }
                ));
            }
            assert!(res.summary.primary() > 0.0);
        }

        let gemm = batch
            .results
            .iter()
            .find(|r| r.workload_id == "cpu.fp64_gemm_mt.v2")
            .expect("gemm v2 present");
        assert!(gemm.attributes.contains_key("simd_isa"));
        assert!(gemm.extra_metrics["residual_rel_err"] < 1e-12);

        let fft = batch
            .results
            .iter()
            .find(|r| r.workload_id == "cpu.fft_fp64_mt.v1")
            .expect("fft v1 present");
        assert!(fft.attributes.contains_key("simd_isa"));
        assert!(fft.extra_metrics["ifft_max_rel_err"] < 1e-11);
        assert!(fft.extra_metrics["parseval_rel_err"] < 1e-11);

        let ladder = batch
            .results
            .iter()
            .find(|r| r.workload_id == "mem.cache_latency_ladder.v1")
            .expect("cache latency ladder v1 present");
        assert!(matches!(
            ladder.verification,
            VerificationStatus::Passed { .. }
        ));
        assert_eq!(ladder.series_points.len(), 8);
        assert!(ladder.extra_metrics["l1_16kib_ns"] > 0.0);
        assert!(ladder.extra_metrics["l2_256kib_ns"] > 0.0);
        assert!(ladder.extra_metrics["l3_32mib_ns"] > 0.0);
        assert!(ladder.extra_metrics["dram_256mib_ns"] > 0.0);
        assert!(ladder.extra_metrics["dram_to_l1_ratio"] > 1.0);
    }

    #[test]
    fn builtin_workloads_retains_legacy_and_registers_m1_and_storage_kernels() {
        assert!(find_workload("cpu.fp64_gemm_mt.v1").is_some());
        assert!(find_workload("cpu.fp64_gemm_mt.v2").is_some());
        assert!(find_workload("cpu.fft_fp64_mt.v1").is_some());
        assert!(find_workload("cpu.thread_scaling.v1").is_some());
        assert!(find_workload("cpu.compression_mix.v1").is_some());
        assert!(find_workload("cpu.thermal_soak.v1").is_some());
        assert!(find_workload("mem.pointer_chase_latency.v1").is_some());
        assert!(find_workload("mem.cache_latency_ladder.v1").is_some());
        assert!(find_workload("llm.decode_q4_cpu.v1").is_some());
        assert!(find_workload("gpu.fp32_compute.v1").is_some());
        assert!(find_workload("gpu.fp16_gemm.v1").is_some());
        assert!(find_workload("gpu.vram_bandwidth.v1").is_some());
        assert!(find_workload("gpu.pcie_transfer.v1").is_some());
        assert!(find_workload("gpu.frame_pacing_sim.v1").is_some());
        assert!(find_workload("llm.decode_q4_gpu.v1").is_some());
        assert!(find_workload("storage.seq1m_q8t1.v1").is_some());
        assert!(find_workload("storage.seq1m_q1t1.v1").is_some());
        assert!(find_workload("storage.rnd4k_q32t16.v1").is_some());
        assert!(find_workload("storage.rnd4k_q1t1.v1").is_some());
        assert!(find_workload("storage.mixed_70r30w_4k.v1").is_some());
        assert_eq!(builtin_workloads().len(), 22);

        let gpu_ids = active_workloads_for_subsystems(&[Subsystem::Gpu]);
        assert_eq!(
            gpu_ids,
            vec![
                "gpu.fp32_compute.v1",
                "gpu.fp16_gemm.v1",
                "gpu.vram_bandwidth.v1",
                "gpu.pcie_transfer.v1",
                "gpu.frame_pacing_sim.v1",
                "llm.decode_q4_gpu.v1",
            ]
        );

        let storage_ids = active_workloads_for_subsystems(&[Subsystem::Storage]);
        assert_eq!(
            storage_ids,
            vec![
                "storage.seq1m_q8t1.v1",
                "storage.seq1m_q1t1.v1",
                "storage.rnd4k_q32t16.v1",
                "storage.rnd4k_q1t1.v1",
                "storage.mixed_70r30w_4k.v1",
            ]
        );

        let cpu_mem_ids = active_workloads_for_subsystems(&[Subsystem::Cpu, Subsystem::Memory]);
        assert!(!cpu_mem_ids.iter().any(|id| id == "cpu.fp64_gemm_mt.v1"));
        assert!(
            !cpu_mem_ids
                .iter()
                .any(|id| id == "mem.pointer_chase_latency.v1")
        );
        assert!(!cpu_mem_ids.iter().any(|id| id == "cpu.thermal_soak.v1"));
        assert!(cpu_mem_ids.iter().any(|id| id == "cpu.fp64_gemm_mt.v2"));
        assert!(
            cpu_mem_ids
                .iter()
                .any(|id| id == "mem.cache_latency_ladder.v1")
        );
        assert!(cpu_mem_ids.iter().any(|id| id == "llm.decode_q4_cpu.v1"));
    }

    #[test]
    fn execute_workload_aggregates_series_points_and_extra_metrics_across_iterations() {
        use std::sync::atomic::{AtomicUsize, Ordering};

        struct MultiIterSeriesMock {
            calls: AtomicUsize,
        }

        impl Workload for MultiIterSeriesMock {
            fn id(&self) -> &'static str {
                "test.series_mock.v1"
            }

            fn display_name(&self) -> &'static str {
                "Series Mock"
            }

            fn subsystem(&self) -> Subsystem {
                Subsystem::Cpu
            }

            fn unit(&self) -> MetricUnit {
                MetricUnit::Gflops
            }

            fn direction(&self) -> ScoreDirection {
                ScoreDirection::HigherIsBetter
            }

            fn reference_value(&self) -> f64 {
                100.0
            }

            fn run_iteration(&self, _config: &RunConfig) -> IterationMeasurement {
                // Call 0 is warm-up (must be discarded); calls 1, 2, 3 are formal iterations.
                let idx = self.calls.fetch_add(1, Ordering::Relaxed);
                let (t1, t4, mp, err) = match idx {
                    0 => (999.0, 9999.0, 99.0, 1.0), // warm-up noise
                    1 => (100.0, 380.0, 3.80, 1e-13),
                    2 => (104.0, 416.0, 4.00, 5e-12), // worst error
                    _ => (102.0, 390.0, 3.82, 2e-13), // last iter should NOT overwrite median
                };

                let mut extra = BTreeMap::new();
                extra.insert("mp_ratio".into(), mp);
                extra.insert("residual_rel_err".into(), err);

                let mut attrs = BTreeMap::new();
                attrs.insert("simd_isa".into(), "avx2_fma".into());

                IterationMeasurement {
                    value: t4,
                    checksum: Some("ok".into()),
                    verification_ok: true,
                    expected_checksum: Some("ok".into()),
                    series_points: vec![
                        SeriesPoint {
                            x_label: "1T".into(),
                            x_value: 1.0,
                            y_value: t1,
                        },
                        SeriesPoint {
                            x_label: "4T".into(),
                            x_value: 4.0,
                            y_value: t4,
                        },
                    ],
                    attributes: attrs,
                    extra_metrics: extra,
                }
            }
        }

        let mock = MultiIterSeriesMock {
            calls: AtomicUsize::new(0),
        };
        let cfg = RunConfig {
            iterations: 3,
            quick: true,
            cooldown_ms: 0,
            threads_override: Some(4),
            ..RunConfig::default()
        };
        let res = execute_workload(&mock, &cfg);

        // Warm-up excluded; series order preserved; primary() for 3 iters is median.
        assert_eq!(res.series_points.len(), 2);
        assert_eq!(res.series_points[0].x_label, "1T");
        assert!((res.series_points[0].x_value - 1.0).abs() < 1e-12);
        assert!((res.series_points[0].y_value - 102.0).abs() < 1e-12);
        assert_eq!(res.series_points[1].x_label, "4T");
        assert!((res.series_points[1].x_value - 4.0).abs() < 1e-12);
        assert!((res.series_points[1].y_value - 390.0).abs() < 1e-12);

        // Non-error extra_metrics take median (3.82), NOT last/max; *_err takes worst-case max (5e-12).
        assert!((res.extra_metrics["mp_ratio"] - 3.82).abs() < 1e-12);
        assert!((res.extra_metrics["residual_rel_err"] - 5e-12).abs() < 1e-24);
        assert_eq!(
            res.attributes.get("simd_isa").map(String::as_str),
            Some("avx2_fma")
        );
    }

    #[test]
    fn execute_workload_marks_failed_verification() {
        let cfg = RunConfig {
            iterations: 1,
            quick: true,
            cooldown_ms: 0,
            threads_override: Some(1),
            ..RunConfig::default()
        };
        let res = execute_workload(&FailingMockWorkload, &cfg);
        assert!(matches!(
            res.verification,
            VerificationStatus::Failed { .. }
        ));
        assert_eq!(res.extra_metrics.get("residual_rel_err"), Some(&1e-6));
    }

    #[test]
    fn sustained_workload_runs_once_and_populates_samples_from_series_windows() {
        use std::sync::atomic::{AtomicUsize, Ordering};

        struct SustainedMock {
            warmup_calls: AtomicUsize,
            iter_calls: AtomicUsize,
            emit_series: bool,
            tti_pct: f64,
        }

        impl Workload for SustainedMock {
            fn id(&self) -> &'static str {
                "test.sustained_mock.v1"
            }
            fn display_name(&self) -> &'static str {
                "Sustained Mock"
            }
            fn subsystem(&self) -> Subsystem {
                Subsystem::Cpu
            }
            fn unit(&self) -> MetricUnit {
                MetricUnit::MbPerSec
            }
            fn direction(&self) -> ScoreDirection {
                ScoreDirection::HigherIsBetter
            }
            fn reference_value(&self) -> f64 {
                4000.0
            }
            fn is_sustained(&self) -> bool {
                true
            }
            fn run_warmup(&self, _config: &RunConfig) {
                self.warmup_calls.fetch_add(1, Ordering::Relaxed);
            }
            fn run_iteration(&self, _config: &RunConfig) -> IterationMeasurement {
                self.iter_calls.fetch_add(1, Ordering::Relaxed);
                let mut extra = BTreeMap::new();
                extra.insert("thermal_throttle_index_pct".into(), self.tti_pct);
                let series_points = if self.emit_series {
                    vec![
                        SeriesPoint {
                            x_label: "1m".into(),
                            x_value: 60.0,
                            y_value: 5000.0,
                        },
                        SeriesPoint {
                            x_label: "2m".into(),
                            x_value: 120.0,
                            y_value: 4800.0,
                        },
                        SeriesPoint {
                            x_label: "3m".into(),
                            x_value: 180.0,
                            y_value: 4600.0,
                        },
                    ]
                } else {
                    Vec::new()
                };
                IterationMeasurement {
                    value: 4800.0,
                    checksum: Some("ok".into()),
                    verification_ok: true,
                    expected_checksum: Some("ok".into()),
                    series_points,
                    extra_metrics: extra,
                    ..IterationMeasurement::new(4800.0)
                }
            }
        }

        let mock = SustainedMock {
            warmup_calls: AtomicUsize::new(0),
            iter_calls: AtomicUsize::new(0),
            emit_series: true,
            tti_pct: 8.0,
        };
        let cfg = RunConfig {
            iterations: 5,
            quick: true,
            cooldown_ms: 0,
            ..RunConfig::default()
        };
        let res = execute_workload(&mock, &cfg);
        assert_eq!(mock.warmup_calls.load(Ordering::Relaxed), 1);
        assert_eq!(mock.iter_calls.load(Ordering::Relaxed), 1);
        assert_eq!(res.samples, vec![5000.0, 4800.0, 4600.0]);
        assert_eq!(res.summary.count, 3);
        assert!((res.summary.median - 4800.0).abs() < 1e-9);
        assert!(res.summary.cv_percent > 0.0);

        let mut warnings = Vec::new();
        collect_result_warnings(&res, &mut warnings);
        assert!(
            warnings
                .iter()
                .any(|w| w.contains("Thermal throttling detected")),
            "expected thermal throttling warning for TTI=8.0%, got {warnings:?}"
        );

        // Fallback when sustained workload returns empty series_points + no warning when TTI < 5%.
        let fallback_mock = SustainedMock {
            warmup_calls: AtomicUsize::new(0),
            iter_calls: AtomicUsize::new(0),
            emit_series: false,
            tti_pct: 2.5,
        };
        let res2 = execute_workload(&fallback_mock, &cfg);
        assert_eq!(fallback_mock.iter_calls.load(Ordering::Relaxed), 1);
        assert_eq!(res2.samples, vec![4800.0]);
        let mut warnings2 = Vec::new();
        collect_result_warnings(&res2, &mut warnings2);
        assert!(
            !warnings2
                .iter()
                .any(|w| w.contains("Thermal throttling detected")),
            "unexpected thermal warning for TTI=2.5%: {warnings2:?}"
        );
    }

    #[test]
    fn gpu_unavailable_and_failed_verification_emit_expected_warnings() {
        struct UnavailableGpuMock;
        impl Workload for UnavailableGpuMock {
            fn id(&self) -> &'static str {
                "gpu.unavailable_mock.v1"
            }
            fn display_name(&self) -> &'static str {
                "Unavailable GPU Mock"
            }
            fn subsystem(&self) -> Subsystem {
                Subsystem::Gpu
            }
            fn unit(&self) -> MetricUnit {
                MetricUnit::Gflops
            }
            fn direction(&self) -> ScoreDirection {
                ScoreDirection::HigherIsBetter
            }
            fn reference_value(&self) -> f64 {
                1000.0
            }
            fn run_iteration(&self, _config: &RunConfig) -> IterationMeasurement {
                gpu_context::unavailable_gpu_measurement("headless test environment")
            }
        }

        let cfg = RunConfig {
            iterations: 1,
            quick: true,
            cooldown_ms: 0,
            ..RunConfig::default()
        };
        let res = execute_workload(&UnavailableGpuMock, &cfg);
        assert!(matches!(
            res.verification,
            VerificationStatus::NotApplicable
        ));
        assert_eq!(
            res.attributes.get("gpu_status").map(String::as_str),
            Some("unavailable")
        );

        let mut warnings = Vec::new();
        collect_result_warnings(&res, &mut warnings);
        assert!(
            warnings
                .iter()
                .any(|w| w.contains("GPU unavailable") && w.contains("headless test environment")),
            "expected unavailable GPU warning, got {warnings:?}"
        );

        let mut failed_res = res;
        failed_res.attributes.clear();
        failed_res.verification = VerificationStatus::Failed {
            expected: "rel_err<1e-5".into(),
            actual: "rel_err=1e-2".into(),
        };
        let mut fail_warnings = Vec::new();
        collect_result_warnings(&failed_res, &mut fail_warnings);
        assert!(
            fail_warnings
                .iter()
                .any(|w| w.contains("GPU core/VRAM overclock")),
            "expected GPU verification failure hint, got {fail_warnings:?}"
        );
    }

    #[test]
    fn telemetry_provider_hook_attaches_summary_timestamps_and_warnings() {
        use caliper_core::{ActiveTelemetryWindow, summarize_telemetry_samples};
        use std::sync::atomic::{AtomicUsize, Ordering};

        struct MockTelemetryProvider {
            preflight_util: f64,
            reported_mhz: f64,
            effective_mhz: f64,
            windows_started: AtomicUsize,
        }

        struct MockWindow {
            workload_id: String,
            reported_mhz: f64,
            effective_mhz: f64,
        }

        impl ActiveTelemetryWindow for MockWindow {
            fn stop(self: Box<Self>) -> WorkloadTelemetryCapture {
                let samples = vec![
                    TelemetrySample {
                        timestamp_utc: "2026-12-14T08:00:00.500Z".into(),
                        elapsed_ms: 500,
                        workload_id: Some(self.workload_id.clone()),
                        cpu_util_pct: Some(98.0),
                        cpu_clock_mhz: Some(self.reported_mhz),
                        cpu_effective_clock_mhz: Some(self.effective_mhz),
                        mem_used_gib: Some(15.5),
                        ..Default::default()
                    },
                    TelemetrySample {
                        timestamp_utc: "2026-12-14T08:00:01.000Z".into(),
                        elapsed_ms: 1000,
                        workload_id: Some(self.workload_id),
                        cpu_util_pct: Some(99.0),
                        cpu_clock_mhz: Some(self.reported_mhz),
                        cpu_effective_clock_mhz: Some(self.effective_mhz),
                        mem_used_gib: Some(15.6),
                        ..Default::default()
                    },
                ];
                let summary = summarize_telemetry_samples(&samples, "mock_telemetry");
                WorkloadTelemetryCapture {
                    summary,
                    samples,
                    warnings: Vec::new(),
                }
            }
        }

        impl TelemetryProvider for MockTelemetryProvider {
            fn preflight_check(&self) -> Vec<String> {
                if self.preflight_util > caliper_core::PREFLIGHT_IDLE_CPU_WARN_PCT {
                    vec![format!(
                        "Pre-flight idle CPU utilization is {:.1}% (> 10%)",
                        self.preflight_util
                    )]
                } else {
                    Vec::new()
                }
            }

            fn start_window(&self, workload_id: &str) -> Option<Box<dyn ActiveTelemetryWindow>> {
                self.windows_started.fetch_add(1, Ordering::Relaxed);
                Some(Box::new(MockWindow {
                    workload_id: workload_id.to_string(),
                    reported_mhz: self.reported_mhz,
                    effective_mhz: self.effective_mhz,
                }))
            }
        }

        let provider = MockTelemetryProvider {
            preflight_util: 18.5,
            reported_mhz: 5200.0,
            effective_mhz: 4650.0, // ratio ~0.894 < 0.94 -> triggers clock stretching
            windows_started: AtomicUsize::new(0),
        };
        let cfg = RunConfig {
            iterations: 1,
            quick: true,
            cooldown_ms: 0,
            threads_override: Some(2),
            ..RunConfig::default()
        };

        // Direct workload execution attaches timestamps, summary, and samples.
        let (single_res, single_cap) =
            execute_workload_with_telemetry(&FailingMockWorkload, &cfg, Some(&provider));
        assert!(single_res.started_at_utc.is_some());
        assert!(single_res.ended_at_utc.is_some());
        assert_eq!(single_cap.samples.len(), 2);
        let tel = single_res.telemetry.as_ref().expect("telemetry attached");
        assert_eq!(tel.clock_stretching_detected, Some(true));
        assert_eq!(tel.source.as_deref(), Some("mock_telemetry"));

        // Full batch plan emits both Pre-Flight (> 10%) warning and Clock Stretching warning.
        let out = run_workloads_with_telemetry(
            &["cpu.scalar_boost.v1".into()],
            "mock-tel-batch",
            vec![],
            "",
            HardwareFingerprint::default(),
            &cfg,
            |_, _, _| {},
            Some(&provider),
        );
        assert_eq!(out.batch.results.len(), 1);
        assert_eq!(out.telemetry_samples.len(), 2);
        assert!(provider.windows_started.load(Ordering::Relaxed) >= 2);
        assert!(
            out.batch
                .warnings
                .iter()
                .any(|w| w.contains("Pre-flight idle CPU") && w.contains("18.5%")),
            "expected preflight >10% warning, got {:?}",
            out.batch.warnings
        );
        assert!(
            out.batch
                .warnings
                .iter()
                .any(|w| w.contains("Clock stretching detected")),
            "expected clock stretching warning, got {:?}",
            out.batch.warnings
        );
    }

    #[test]
    fn all_builtin_workloads_match_registered_core_baselines_one_to_one() {
        let workloads = builtin_workloads();
        let baselines = caliper_core::all_baselines();
        assert_eq!(workloads.len(), baselines.len());

        for w in &workloads {
            let entry = lookup_baseline(w.id()).unwrap_or_else(|| {
                panic!(
                    "builtin workload '{}' missing from baseline registry",
                    w.id()
                )
            });
            assert_eq!(entry.unit, w.unit(), "unit mismatch for {}", w.id());
            assert_eq!(
                entry.direction,
                w.direction(),
                "direction mismatch for {}",
                w.id()
            );
            assert_eq!(
                entry.is_legacy,
                w.is_legacy(),
                "is_legacy mismatch for {}",
                w.id()
            );
            assert!(
                (w.reference_value() - entry.reference_value).abs() < 1e-12,
                "reference_value mismatch for {}",
                w.id()
            );
        }
    }

    #[test]
    fn run_custom_preset_with_telemetry_applies_weights_and_populates_batch_metadata() {
        use caliper_core::ScenarioWorkloadWeight;

        let preset = CustomPreset {
            id: "cpu-mem-quick".into(),
            name: "CPU + Memory Quick".into(),
            description: "Weighted custom suite".into(),
            workloads: vec![
                ScenarioWorkloadWeight {
                    workload_id: "cpu.scalar_boost.v1".into(),
                    weight: 0.75,
                },
                ScenarioWorkloadWeight {
                    workload_id: "mem.stream_triad.v1".into(),
                    weight: 0.25,
                },
            ],
            default_iterations: 1,
            cooldown_ms: 0,
            soak_duration_secs: None,
            created_at_utc: "2026-12-17T00:00:00Z".into(),
            updated_at_utc: "2026-12-17T00:00:00Z".into(),
        };
        let cfg = RunConfig {
            iterations: 1,
            quick: true,
            cooldown_ms: 0,
            threads_override: Some(2),
            ..RunConfig::default()
        };

        let out = run_custom_preset_with_telemetry(
            &preset,
            "preset-unit-test",
            vec!["custom".into()],
            "preset note",
            HardwareFingerprint::default(),
            &cfg,
            |_, _, _| {},
            None,
        );
        let batch = out.batch;
        assert_eq!(batch.scenario_id, ScenarioId::Custom);
        assert_eq!(batch.baseline_version.as_deref(), Some(BASELINE_VERSION));
        assert_eq!(batch.preset_id.as_deref(), Some("cpu-mem-quick"));
        assert_eq!(batch.preset_name.as_deref(), Some("CPU + Memory Quick"));
        assert_eq!(batch.display_scenario(), "CPU + Memory Quick");
        assert_eq!(batch.results.len(), 2);

        let expected_composite = weighted_geometric_mean(&[
            (batch.results[0].normalized_score, 0.75),
            (batch.results[1].normalized_score, 0.25),
        ])
        .expect("composite score");
        assert!((batch.composite_score.unwrap() - expected_composite).abs() < 1e-9);
    }
}
