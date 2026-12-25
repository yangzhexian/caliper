//! Dedicated sustained CPU / GPU stress engine (WP-506 / WP-507).
//!
//! Unlike the WP-504 preset stress loop (which cycles through many different benchmark kernels),
//! this engine keeps the selected hardware under **one continuous, maximal load** for the whole
//! duration, which is what thermal-solution, power-limit, and undervolt/overclock stability
//! validation needs.
//!
//! * **CPU burn** (WP-507 / WP-508 zero-allocation hot path, cache-line isolated worker counters):
//!   - **Standard (`stress.cpu_burn_std.v2`)**: caps ISA at `AVX2+FMA` (256-bit) with a reusable
//!     per-thread `GemmScratch` buffer (zero heap allocs in loop) — realistic heavy all-core load
//!     for cooler/paste A/B without immediately slamming thermal walls.
//!   - **Maximum (`stress.cpu_burn_max.v2`)**: enables the widest available ISA (e.g. `AVX-512`
//!     512-bit FMA) against a shared read-only `PrepackedMatrixB` to eliminate inner-loop packing
//!     and push FMA pipelines and current/stability limits.
//!   - **Peak Thermal (`stress.cpu_burn_thermal.v1`)**: runs the L1D-resident SIMD orthogonal 2D
//!     rotation kernel across all logical processors (avoiding DGEMM's TDC current-wall voltage
//!     droop) to sustain package PPT ceiling and 95 °C full-core thermal equilibrium with per-pass
//!     analytical residual self-checks (`< 1e-11`).
//!   - **Single-CCD Hotspot (`stress.cpu_burn_hotspot.v1`)**: runs the same L1D-resident SIMD
//!     rotation kernel concentrated on a single core group / CCD (`min(physical_cores / 2, 8)`
//!     threads by default, overridable via `--threads`) with thread affinity pinning to reproduce
//!     high heat-flux 95 °C hotspots for thermal-interface and PBO mid-load validation.
//!   - Each worker accumulates a power-of-2 batch (`1..=32`, calibrated to ~12 ms) of
//!     `C += A * B` so no earlier pass is silently overwritten, then compares the full `C` matrix
//!     **bit-for-bit** against the verified golden result.
//! * **GPU burn**: the WGSL FP32 FMA kernel, auto-calibrated to ~6 ms per dispatch (well below the
//!   Windows TDR limit and short enough for the desktop compositor to interleave frames). Every
//!   dispatch writes its own buffer slot and every slot is read back and compared bit-for-bit
//!   against the golden per-workgroup sums.
//!
//! CPU burn threads run at `THREAD_PRIORITY_IDLE` with dynamic foreground priority boost disabled:
//! the load stays at ~99.5–100% when nothing else needs the CPU, while Windows input, mouse
//! clicks, DWM, the live GPUI dashboard, telemetry sampler, and GPU feeder preempt immediately
//! with zero UI stutter.
//! No existing benchmark kernel or score formula is modified.

use crate::cpu_gemm::{
    GemmProblem, GemmScratch, PrepackedMatrixB, gemm_single_thread_accumulated_with_scratch,
    gemm_single_thread_prepacked_accumulated, verify_gemm_result,
};
use crate::cpu_scaling::{
    BLOCK_PAIRS, ROTATION_ROUNDS, RotationPlan, SCALING_RESIDUAL_LIMIT, rotate_pairs_dispatch,
    verify_rotated_pairs,
};
use crate::gpu::{FP32_ALPHA, FP32_BETA, create_simple_compute_pipeline, verify_fp32_outputs};
use crate::gpu_context::{GpuContext, get_or_init_gpu_context};
use crate::gpu_shaders::{FP32_COMPUTE_WGSL, Fp32Params, expected_fp32_workgroup_sum};
use crate::simd::{SimdIsa, detect_best_isa};
use crate::strategy::StrategyRunOutput;
use crate::{BatchRunOutput, build_batch, collect_result_warnings, utc_now_rfc3339};
use caliper_core::{
    HardwareFingerprint, RunProfile, STRESS_CPU_HOTSPOT_WORKLOAD_ID, STRESS_CPU_MAX_WORKLOAD_ID,
    STRESS_CPU_STANDARD_WORKLOAD_ID, STRESS_CPU_THERMAL_WORKLOAD_ID, STRESS_GPU_WORKLOAD_ID,
    STRESS_WINDOW_SECS, ScenarioId, ScoreDirection, SeriesPoint, StressIntensity, StressTarget,
    Subsystem, TelemetryProvider, VerificationStatus, WorkloadResult, compute_sample_stats,
    normalized_score, stress_reference, weighted_geometric_mean,
};
use std::collections::{BTreeMap, VecDeque};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::thread;
use std::time::{Duration, Instant};
use wgpu::util::DeviceExt;

/// Matrix order of the per-thread DGEMM burn problem (`3 x 512 KiB`, L2/L3 resident).
pub const STRESS_GEMM_N: usize = 256;
/// Workgroups along X for the GPU burn dispatch (the shader derives `wg_id` from it).
const GPU_WG_X: u32 = 256;
/// FMA loop rounds per GPU thread and dispatch (`256` FLOPs per round).
const GPU_ROUNDS: u32 = 256;
/// Independent output slots (= dispatches) per GPU submit; every slot is verified.
/// Kept at 2 (~12 ms total submit) so WDDM can interleave desktop/GPUI frames smoothly while
/// holding GPU utilization >= 98%.
const GPU_SLOTS: u64 = 2;
/// Target duration of a single GPU dispatch after calibration.
const GPU_TARGET_DISPATCH_SECS: f64 = 0.006;
/// Upper bound for calibrated workgroup rows (keeps buffers small and dispatches bounded).
const GPU_WG_Y_MAX: u32 = 4096;
/// Monitor loop granularity: cancellation latency and progress cadence.
const MONITOR_TICK: Duration = Duration::from_millis(100);
/// Progress callback cadence (aligned with the 500 ms live telemetry cadence).
const PROGRESS_EVERY: Duration = Duration::from_millis(500);
/// Rolling span used for the instantaneous throughput readout.
const RATE_SPAN: Duration = Duration::from_millis(1500);
/// Target duration of one accumulated CPU GEMM batch before bit-exact check (~12 ms).
const CPU_TARGET_BATCH_SECS: f64 = 0.012;
/// Maximum power-of-2 GEMM repetitions accumulated per CPU verification batch.
const CPU_MAX_BATCH_REPS: usize = 32;
/// Maximum power-of-2 L1 rotation passes batched between atomic counter flushes (~12 ms).
const CPU_ROTATION_MAX_BATCH_REPS: usize = 128;
/// FLOPs executed by a single L1 orthogonal rotation pass (`512 pairs * 2048 rounds * 6 FLOPs`).
const FLOPS_PER_ROTATION_PASS: u64 = (BLOCK_PAIRS * ROTATION_ROUNDS * 6) as u64;

/// Planned thread count and core-group affinity for [`StressIntensity::Hotspot`] (WP-508).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HotspotTopologyPlan {
    /// Number of worker threads spawned for the hotspot burn.
    pub threads: usize,
    /// Number of physical cores in the target concentrated core group (e.g. 8 = single CCD on 16C).
    pub core_group_physical: usize,
    /// Number of logical processors in the target concentrated core group.
    pub core_group_logical: usize,
    /// Logical processor bitmask pinning workers to the first core group (`None` when all cores
    /// are used or when the group exceeds `usize::BITS`).
    pub affinity_mask: Option<usize>,
}

/// Computes the worker thread count and concentrated core-group affinity mask for
/// [`StressIntensity::Hotspot`].
///
/// Defaults to `min(physical_cores / 2, 8).max(1)` threads confined to the first physical core
/// group (e.g. 8 threads pinned to CCD0 on a 16C/32T dual-CCD Ryzen 9 9950X, 4T on 8C, 2T on 4C,
/// 1T on 1C), while honoring an explicit `threads_override` (e.g. CLI `--threads`).
pub fn plan_hotspot_topology(
    physical_cores: usize,
    logical_processors: usize,
    threads_override: Option<usize>,
) -> HotspotTopologyPlan {
    let logical = logical_processors.max(1);
    let physical = if physical_cores > 0 {
        physical_cores.min(logical)
    } else {
        logical
    };
    let smt = (logical / physical).max(1);
    let default_group_physical = (physical / 2).clamp(1, 8);
    let threads = threads_override
        .map(|t| t.max(1))
        .unwrap_or(default_group_physical);
    let core_group_physical = if threads <= default_group_physical {
        threads
    } else {
        threads.div_ceil(smt).min(physical)
    };
    let core_group_logical = (core_group_physical * smt).min(logical);
    let affinity_mask = if core_group_logical < logical && core_group_logical < usize::BITS as usize
    {
        Some((1usize << core_group_logical) - 1)
    } else {
        None
    };
    HotspotTopologyPlan {
        threads,
        core_group_physical,
        core_group_logical,
        affinity_mask,
    }
}

/// Selects the SIMD ISA used by CPU burn workers for a given intensity tier.
pub fn resolve_stress_cpu_isa(intensity: StressIntensity) -> SimdIsa {
    match intensity {
        StressIntensity::Standard => SimdIsa::Avx2Fma.resolve_supported(),
        StressIntensity::Maximum | StressIntensity::Thermal | StressIntensity::Hotspot => {
            detect_best_isa()
        }
    }
}

fn calibrate_power_of_two_reps(single_rep_secs: f64, max_reps: usize) -> usize {
    if !single_rep_secs.is_finite() || single_rep_secs <= 0.0 {
        return 1;
    }
    let target = (CPU_TARGET_BATCH_SECS / single_rep_secs)
        .round()
        .clamp(1.0, max_reps as f64) as usize;
    let mut reps = 1_usize;
    while reps * 2 <= target && reps < max_reps {
        reps *= 2;
    }
    reps
}

/// Calibrates a power-of-2 batch repetition count (`1..=32`) targeting [`CPU_TARGET_BATCH_SECS`]
/// per bit-exact verification cycle.
pub fn calibrate_cpu_batch_reps(single_rep_secs: f64) -> usize {
    calibrate_power_of_two_reps(single_rep_secs, CPU_MAX_BATCH_REPS)
}

/// Calibrates a power-of-2 rotation pass batch count (`1..=128`) targeting [`CPU_TARGET_BATCH_SECS`]
/// per atomic counter flush.
pub fn calibrate_rotation_batch_reps(single_pass_secs: f64) -> usize {
    calibrate_power_of_two_reps(single_pass_secs, CPU_ROTATION_MAX_BATCH_REPS)
}

/// Returns `true` when an L1 rotation pass's analytical residual failed validation.
pub fn rotation_residual_failed(rel_err: f64) -> bool {
    !rel_err.is_finite() || rel_err >= SCALING_RESIDUAL_LIMIT
}

/// What a sustained stress run should load and for how long.
#[derive(Debug, Clone)]
pub struct StressRunConfig {
    pub target: StressTarget,
    /// CPU stress intensity tier (ignored for GPU-only runs).
    pub intensity: StressIntensity,
    pub duration: Duration,
    /// Width of one persisted throughput window (defaults to [`STRESS_WINDOW_SECS`]).
    pub window: Duration,
    /// CPU burn threads (defaults to every logical processor).
    pub threads_override: Option<usize>,
    pub gpu_adapter_filter: Option<String>,
}

impl StressRunConfig {
    pub fn new(target: StressTarget, duration: Duration) -> Self {
        Self {
            target,
            intensity: StressIntensity::Standard,
            duration,
            window: Duration::from_secs(STRESS_WINDOW_SECS),
            threads_override: None,
            gpu_adapter_filter: None,
        }
    }

    pub fn with_intensity(mut self, intensity: StressIntensity) -> Self {
        self.intensity = intensity;
        self
    }
}

/// Live snapshot emitted every ~500 ms while the burn is running.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct StressProgress {
    pub target: StressTarget,
    pub intensity: Option<StressIntensity>,
    pub elapsed_ms: u64,
    pub duration_ms: u64,
    /// Instantaneous CPU throughput (GFLOP/s) over the last ~1.5 s.
    pub cpu_gflops: Option<f64>,
    /// Instantaneous GPU throughput (GFLOP/s) over the last ~1.5 s.
    pub gpu_gflops: Option<f64>,
    pub cpu_checks: u64,
    pub cpu_errors: u64,
    pub gpu_checks: u64,
    pub gpu_errors: u64,
    pub cpu_threads: usize,
    /// Set when the GPU could not be acquired (headless host, filter mismatch).
    pub gpu_unavailable: bool,
}

impl StressProgress {
    pub fn total_errors(&self) -> u64 {
        self.cpu_errors + self.gpu_errors
    }
}

/// 64-byte cache-line wrapper preventing false sharing across cores and CCDs.
#[repr(align(64))]
#[derive(Default)]
struct CachePadded<T>(T);

/// Per-worker cache-line-isolated CPU burn counters (written solely by its owning thread).
#[repr(align(64))]
#[derive(Default)]
struct CpuWorkerCounters {
    flops: AtomicU64,
    checks: AtomicU64,
    errors: AtomicU64,
}

/// Lock-free counters shared between burn workers and the monitor, padded to avoid false sharing.
struct Shared {
    stop: CachePadded<AtomicBool>,
    cpu_workers: Vec<CpuWorkerCounters>,
    cpu_golden_errors: CachePadded<AtomicU64>,
    gpu_flops: CachePadded<AtomicU64>,
    gpu_checks: CachePadded<AtomicU64>,
    gpu_errors: CachePadded<AtomicU64>,
    gpu_finished: CachePadded<AtomicBool>,
    cpu_first_error: Mutex<Option<String>>,
    gpu_first_error: Mutex<Option<String>>,
    gpu_unavailable: Mutex<Option<String>>,
    gpu_attributes: Mutex<BTreeMap<String, String>>,
}

impl Shared {
    fn new(cpu_worker_count: usize) -> Self {
        let mut cpu_workers = Vec::with_capacity(cpu_worker_count);
        for _ in 0..cpu_worker_count {
            cpu_workers.push(CpuWorkerCounters::default());
        }
        Self {
            stop: CachePadded(AtomicBool::new(false)),
            cpu_workers,
            cpu_golden_errors: CachePadded(AtomicU64::new(0)),
            gpu_flops: CachePadded(AtomicU64::new(0)),
            gpu_checks: CachePadded(AtomicU64::new(0)),
            gpu_errors: CachePadded(AtomicU64::new(0)),
            gpu_finished: CachePadded(AtomicBool::new(false)),
            cpu_first_error: Mutex::new(None),
            gpu_first_error: Mutex::new(None),
            gpu_unavailable: Mutex::new(None),
            gpu_attributes: Mutex::new(BTreeMap::new()),
        }
    }

    fn total_cpu_flops(&self) -> u64 {
        self.cpu_workers.iter().fold(0_u64, |acc, c| {
            acc.saturating_add(c.flops.load(Ordering::Relaxed))
        })
    }

    fn total_cpu_checks(&self) -> u64 {
        self.cpu_workers.iter().fold(0_u64, |acc, c| {
            acc.saturating_add(c.checks.load(Ordering::Relaxed))
        })
    }

    fn total_cpu_errors(&self) -> u64 {
        self.cpu_workers.iter().fold(
            self.cpu_golden_errors.0.load(Ordering::Relaxed),
            |acc, c| acc.saturating_add(c.errors.load(Ordering::Relaxed)),
        )
    }

    fn record_error(slot: &Mutex<Option<String>>, detail: String) {
        if let Ok(mut guard) = slot.lock()
            && guard.is_none()
        {
            *guard = Some(detail);
        }
    }

    fn take(slot: &Mutex<Option<String>>) -> Option<String> {
        slot.lock().ok().and_then(|mut g| g.take())
    }
}

#[derive(Clone, Copy)]
struct Snapshot {
    at: Instant,
    cpu_flops: u64,
    gpu_flops: u64,
}

/// Runs a dedicated sustained stress test and returns a persisted-ready batch.
///
/// `cancel` is polled every 100 ms; when set the burn stops immediately and everything recorded
/// so far (throughput windows, verification counters, telemetry) is kept with
/// `stopped_early = true`.
#[allow(clippy::too_many_arguments)]
pub fn run_sustained_stress(
    config: &StressRunConfig,
    label: impl Into<String>,
    tags: Vec<String>,
    notes: impl Into<String>,
    hardware: HardwareFingerprint,
    cancel: Option<&AtomicBool>,
    mut on_progress: impl FnMut(&StressProgress),
    telemetry: Option<&dyn TelemetryProvider>,
) -> StrategyRunOutput {
    let target = config.target;
    let intensity = config.intensity;
    let duration = config.duration.max(Duration::from_secs(1));
    let window = config.window.max(Duration::from_millis(100));
    let fallback_logical = thread::available_parallelism().map_or(4, |n| n.get());
    let detected_logical = if hardware.logical_processors > 0 {
        hardware.logical_processors as usize
    } else {
        fallback_logical
    };
    let detected_physical = if hardware.physical_cores > 0 {
        hardware.physical_cores as usize
    } else {
        detected_logical
    };
    let hotspot_plan = (intensity == StressIntensity::Hotspot).then(|| {
        plan_hotspot_topology(detected_physical, detected_logical, config.threads_override)
    });
    let threads = hotspot_plan
        .map(|p| p.threads)
        .unwrap_or_else(|| config.threads_override.unwrap_or(fallback_logical))
        .max(1);
    let isa = resolve_stress_cpu_isa(intensity);
    let mut warnings = Vec::new();
    if let Some(provider) = telemetry {
        warnings.extend(provider.preflight_check());
    }

    let shared = Shared::new(if target.includes_cpu() { threads } else { 0 });
    let prepared_cpu = target
        .includes_cpu()
        .then(|| prepare_cpu_burn(&shared, isa, intensity, hotspot_plan));

    let active_window = telemetry
        .and_then(|p| p.start_window(target.progress_workload_id_with_intensity(intensity)));
    let started_at_utc = utc_now_rfc3339();
    let started = Instant::now();
    let mut stopped_early = false;
    let mut cpu_windows: Vec<(f64, f64)> = Vec::new();
    let mut gpu_windows: Vec<(f64, f64)> = Vec::new();

    thread::scope(|scope| {
        if let Some(prep) = prepared_cpu.as_ref() {
            for worker in 0..threads {
                let shared = &shared;
                scope.spawn(move || cpu_burn_worker(worker, prep, shared));
            }
        }
        if target.includes_gpu() {
            let shared = &shared;
            let filter = config.gpu_adapter_filter.as_deref();
            scope.spawn(move || gpu_burn_worker(shared, filter));
        }

        let mut history: VecDeque<Snapshot> = VecDeque::new();
        let mut last_progress = started;
        let mut cpu_win = WindowTracker::default();
        let mut gpu_win = WindowTracker::default();
        loop {
            thread::sleep(MONITOR_TICK);
            let now = Instant::now();
            let snap = snapshot(&shared, now);
            history.push_back(snap);
            while history.len() > 2
                && history
                    .front()
                    .is_some_and(|s| now.duration_since(s.at) > RATE_SPAN)
            {
                history.pop_front();
            }
            cpu_win.observe(now, snap.cpu_flops, started, window, &mut cpu_windows);
            gpu_win.observe(now, snap.gpu_flops, started, window, &mut gpu_windows);

            let cancelled = cancel.is_some_and(|c| c.load(Ordering::Relaxed));
            let elapsed = now.duration_since(started);
            let gpu_only_dead =
                target == StressTarget::Gpu && shared.gpu_finished.0.load(Ordering::Relaxed);
            if now.duration_since(last_progress) >= PROGRESS_EVERY || cancelled {
                last_progress = now;
                on_progress(&progress_snapshot(
                    &shared, target, intensity, threads, &history, elapsed, duration,
                ));
            }
            if cancelled {
                stopped_early = true;
                break;
            }
            if elapsed >= duration || gpu_only_dead {
                break;
            }
        }
        shared.stop.0.store(true, Ordering::Relaxed);
        // Keep each trailing partial window when it covers at least 1 s of real load.
        let end = snapshot(&shared, Instant::now());
        cpu_win.finish(end.at, end.cpu_flops, started, &mut cpu_windows);
        gpu_win.finish(end.at, end.gpu_flops, started, &mut gpu_windows);
    });

    let elapsed = started.elapsed();
    let ended_at_utc = utc_now_rfc3339();
    let capture = active_window.map(|w| w.stop()).unwrap_or_default();
    warnings.extend(capture.warnings.iter().cloned());

    let mut results = Vec::new();
    let span = StressSpan {
        elapsed,
        started_at_utc: &started_at_utc,
        ended_at_utc: &ended_at_utc,
        telemetry: capture.summary.as_ref(),
    };
    if let Some(ref prep) = prepared_cpu {
        let mut attributes = BTreeMap::new();
        attributes.insert("simd_isa".into(), isa.as_str().into());
        attributes.insert("threads".into(), threads.to_string());
        attributes.insert("stress_target".into(), target.as_str().into());
        attributes.insert("stress_intensity".into(), intensity.as_str().into());
        match prep {
            PreparedCpuBurn::Dgemm(dgemm) => {
                attributes.insert("gemm_n".into(), STRESS_GEMM_N.to_string());
                attributes.insert("gemm_batch_reps".into(), dgemm.batch_reps.to_string());
            }
            PreparedCpuBurn::Rotation(rot) => {
                attributes.insert("rotation_pairs".into(), rot.plan.pairs.to_string());
                attributes.insert("rotation_rounds".into(), rot.plan.rounds.to_string());
                attributes.insert("rotation_batch_reps".into(), rot.batch_reps.to_string());
                if let Some(plan) = rot.hotspot_plan {
                    attributes.insert(
                        "core_group".into(),
                        format!("{}C/{}T", plan.core_group_physical, plan.core_group_logical),
                    );
                }
            }
        }
        let outcome = KernelOutcome {
            windows: &cpu_windows,
            total_flops: shared.total_cpu_flops(),
            checks: shared.total_cpu_checks(),
            errors: shared.total_cpu_errors(),
            first_error: Shared::take(&shared.cpu_first_error),
            attributes,
        };
        if let Some(res) = build_stress_result(intensity.cpu_workload_id(), &outcome, &span) {
            results.push(res);
        }
    }
    if target.includes_gpu() {
        if let Some(reason) = Shared::take(&shared.gpu_unavailable) {
            warnings.push(format!(
                "GPU unavailable for {STRESS_GPU_WORKLOAD_ID} — {reason}; skipped GPU stress."
            ));
        } else {
            let mut attributes = shared
                .gpu_attributes
                .lock()
                .map(|g| g.clone())
                .unwrap_or_default();
            attributes.insert("stress_target".into(), target.as_str().into());
            let outcome = KernelOutcome {
                windows: &gpu_windows,
                total_flops: shared.gpu_flops.0.load(Ordering::Relaxed),
                checks: shared.gpu_checks.0.load(Ordering::Relaxed),
                errors: shared.gpu_errors.0.load(Ordering::Relaxed),
                first_error: Shared::take(&shared.gpu_first_error),
                attributes,
            };
            if let Some(res) = build_stress_result(STRESS_GPU_WORKLOAD_ID, &outcome, &span) {
                results.push(res);
            }
        }
    }

    for res in &results {
        collect_result_warnings(res, &mut warnings);
    }
    if stopped_early {
        warnings.push("Stress test stopped early by the user.".to_string());
    }
    let weighted: Vec<(f64, f64)> = results.iter().map(|r| (r.normalized_score, 1.0)).collect();
    let covered = !results.is_empty();
    let mut batch = build_batch(
        ScenarioId::Custom,
        None,
        None,
        label.into(),
        tags,
        notes.into(),
        hardware,
        results,
        weighted_geometric_mean(&weighted),
        warnings,
    );
    batch.run_profile = Some(RunProfile {
        mode: "stress".into(),
        iterations: 1,
        passes: u32::from(covered),
        target_duration_secs: Some(duration.as_secs().max(1)),
        elapsed_secs: elapsed.as_secs(),
        stopped_early,
        stress_target: Some(target),
        stress_intensity: target.includes_cpu().then_some(intensity),
    });

    StrategyRunOutput {
        output: BatchRunOutput {
            batch,
            telemetry_samples: capture.samples,
        },
        completed_passes: u32::from(covered),
        stopped_early,
        covered_all_workloads: covered,
    }
}

fn snapshot(shared: &Shared, at: Instant) -> Snapshot {
    Snapshot {
        at,
        cpu_flops: shared.total_cpu_flops(),
        gpu_flops: shared.gpu_flops.0.load(Ordering::Relaxed),
    }
}

/// Per-kernel throughput window recorder. The first window opens at the first measured output,
/// so GPU calibration, shader compilation, and thread spin-up never dilute the time series.
#[derive(Default)]
struct WindowTracker {
    open: Option<(Instant, u64)>,
    closed_any: bool,
}

impl WindowTracker {
    fn observe(
        &mut self,
        now: Instant,
        flops: u64,
        started: Instant,
        window: Duration,
        out: &mut Vec<(f64, f64)>,
    ) {
        match self.open {
            None if flops > 0 => self.open = Some((now, flops)),
            Some((at, _)) if now.duration_since(at) >= window => {
                self.close(now, flops, started, out);
                self.open = Some((now, flops));
            }
            _ => {}
        }
    }

    fn finish(&mut self, now: Instant, flops: u64, started: Instant, out: &mut Vec<(f64, f64)>) {
        if let Some((at, _)) = self.open
            && (now.duration_since(at) >= Duration::from_secs(1) || !self.closed_any)
        {
            self.close(now, flops, started, out);
        }
        self.open = None;
    }

    fn close(&mut self, now: Instant, flops: u64, started: Instant, out: &mut Vec<(f64, f64)>) {
        let Some((at, base)) = self.open else {
            return;
        };
        let secs = now.duration_since(at).as_secs_f64();
        let delta = flops.saturating_sub(base);
        if secs > 1e-3 && delta > 0 {
            out.push((
                now.duration_since(started).as_secs_f64(),
                delta as f64 / secs / 1e9,
            ));
            self.closed_any = true;
        }
    }
}

fn rate_gflops(history: &VecDeque<Snapshot>, pick: impl Fn(&Snapshot) -> u64) -> Option<f64> {
    let (first, last) = (history.front()?, history.back()?);
    let secs = last.at.duration_since(first.at).as_secs_f64();
    if secs < 0.2 {
        return None;
    }
    let delta = pick(last).saturating_sub(pick(first));
    Some(delta as f64 / secs / 1e9)
}

fn progress_snapshot(
    shared: &Shared,
    target: StressTarget,
    intensity: StressIntensity,
    threads: usize,
    history: &VecDeque<Snapshot>,
    elapsed: Duration,
    duration: Duration,
) -> StressProgress {
    let gpu_unavailable = shared
        .gpu_unavailable
        .lock()
        .map(|g| g.is_some())
        .unwrap_or(false);
    StressProgress {
        target,
        intensity: target.includes_cpu().then_some(intensity),
        elapsed_ms: elapsed.as_millis() as u64,
        duration_ms: duration.as_millis() as u64,
        cpu_gflops: target
            .includes_cpu()
            .then(|| rate_gflops(history, |s| s.cpu_flops))
            .flatten(),
        gpu_gflops: (target.includes_gpu() && !gpu_unavailable)
            .then(|| rate_gflops(history, |s| s.gpu_flops))
            .flatten(),
        cpu_checks: shared.total_cpu_checks(),
        cpu_errors: shared.total_cpu_errors(),
        gpu_checks: shared.gpu_checks.0.load(Ordering::Relaxed),
        gpu_errors: shared.gpu_errors.0.load(Ordering::Relaxed),
        cpu_threads: if target.includes_cpu() { threads } else { 0 },
        gpu_unavailable,
    }
}

// ── CPU burn ────────────────────────────────────────────────────────────────

enum PreparedCpuBurn {
    Dgemm(PreparedDgemmBurn),
    Rotation(PreparedRotationBurn),
}

struct PreparedDgemmBurn {
    problem: GemmProblem,
    prepacked_b: Option<PrepackedMatrixB>,
    golden: Vec<f64>,
    isa: SimdIsa,
    batch_reps: usize,
}

struct PreparedRotationBurn {
    plan: RotationPlan,
    isa: SimdIsa,
    batch_reps: usize,
    hotspot_plan: Option<HotspotTopologyPlan>,
}

fn run_dgemm_burn_batch(
    prep: &PreparedDgemmBurn,
    c: &mut [f64],
    scratch: Option<&mut GemmScratch>,
) {
    match (&prep.prepacked_b, scratch) {
        (Some(prepacked), _) => {
            gemm_single_thread_prepacked_accumulated(
                std::hint::black_box(&prep.problem.a),
                prepacked,
                c,
                prep.batch_reps,
            );
        }
        (None, Some(buf)) => {
            gemm_single_thread_accumulated_with_scratch(
                std::hint::black_box(&prep.problem.a),
                std::hint::black_box(&prep.problem.b),
                c,
                prep.problem.n,
                prep.batch_reps,
                prep.isa,
                buf,
            );
        }
        (None, None) => {
            let mut fallback = GemmScratch::for_isa(prep.isa);
            gemm_single_thread_accumulated_with_scratch(
                std::hint::black_box(&prep.problem.a),
                std::hint::black_box(&prep.problem.b),
                c,
                prep.problem.n,
                prep.batch_reps,
                prep.isa,
                &mut fallback,
            );
        }
    }
}

fn prepare_cpu_burn(
    shared: &Shared,
    isa: SimdIsa,
    intensity: StressIntensity,
    hotspot_plan: Option<HotspotTopologyPlan>,
) -> PreparedCpuBurn {
    match intensity {
        StressIntensity::Standard | StressIntensity::Maximum => {
            PreparedCpuBurn::Dgemm(prepare_dgemm_burn(shared, isa, intensity))
        }
        StressIntensity::Thermal | StressIntensity::Hotspot => {
            PreparedCpuBurn::Rotation(prepare_rotation_burn(shared, isa, hotspot_plan))
        }
    }
}

/// Builds the shared DGEMM problem, calibrates power-of-2 batch repetitions, and computes a
/// golden accumulated `C = batch_reps * (A * B)` verified twice and checked via Freivalds.
fn prepare_dgemm_burn(
    shared: &Shared,
    isa: SimdIsa,
    intensity: StressIntensity,
) -> PreparedDgemmBurn {
    let n = STRESS_GEMM_N;
    let problem = GemmProblem::deterministic(n);
    let prepacked_b =
        (intensity == StressIntensity::Maximum).then(|| PrepackedMatrixB::pack(&problem.b, n, isa));
    let mut scratch = prepacked_b.is_none().then(|| GemmScratch::for_isa(isa));
    let mut probe_c = vec![0.0_f64; n * n];

    let run_one = |c: &mut [f64], scratch: &mut Option<GemmScratch>| {
        if let Some(ref prepacked) = prepacked_b {
            gemm_single_thread_prepacked_accumulated(&problem.a, prepacked, c, 1);
        } else if let Some(buf) = scratch.as_mut() {
            gemm_single_thread_accumulated_with_scratch(&problem.a, &problem.b, c, n, 1, isa, buf);
        }
    };
    run_one(&mut probe_c, &mut scratch);
    let t0 = Instant::now();
    run_one(&mut probe_c, &mut scratch);
    let batch_reps = calibrate_cpu_batch_reps(t0.elapsed().as_secs_f64());

    let mut prep = PreparedDgemmBurn {
        problem,
        prepacked_b,
        golden: vec![0.0_f64; n * n],
        isa,
        batch_reps,
    };

    let mut golden = vec![0.0_f64; n * n];
    let mut second = vec![0.0_f64; n * n];
    run_dgemm_burn_batch(&prep, &mut golden, scratch.as_mut());
    run_dgemm_burn_batch(&prep, &mut second, scratch.as_mut());

    let inv = 1.0 / (batch_reps as f64);
    let scaled: Vec<f64> = golden.iter().map(|&v| v * inv).collect();
    let check = verify_gemm_result(&prep.problem, &scaled);
    let mismatches = count_bit_mismatches(&golden, &second);
    if !check.passed || mismatches > 0 {
        shared.cpu_golden_errors.0.fetch_add(1, Ordering::Relaxed);
        Shared::record_error(
            &shared.cpu_first_error,
            format!(
                "golden pass: residual {:.2e}, {mismatches} differing elements",
                check.residual_rel_err
            ),
        );
    }
    prep.golden = golden;
    prep
}

/// Builds the L1D-resident SIMD orthogonal rotation problem, calibrates per-batch pass count
/// targeting ~12 ms, and validates the analytical rotation residual once before workers start.
fn prepare_rotation_burn(
    shared: &Shared,
    isa: SimdIsa,
    hotspot_plan: Option<HotspotTopologyPlan>,
) -> PreparedRotationBurn {
    let plan = RotationPlan::new(BLOCK_PAIRS, ROTATION_ROUNDS);
    let mut work_x = plan.init_x.clone();
    let mut work_y = plan.init_y.clone();

    // Warm up and time a single pass to calibrate batch_reps (~12 ms per counter flush).
    rotate_pairs_dispatch(
        &mut work_x,
        &mut work_y,
        &plan.cos_t,
        &plan.sin_t,
        plan.rounds,
        isa,
    );
    work_x.copy_from_slice(&plan.init_x);
    work_y.copy_from_slice(&plan.init_y);
    let t0 = Instant::now();
    rotate_pairs_dispatch(
        &mut work_x,
        &mut work_y,
        &plan.cos_t,
        &plan.sin_t,
        plan.rounds,
        isa,
    );
    let pass_secs = t0.elapsed().as_secs_f64();
    let rel_err = verify_rotated_pairs(&plan, &work_x, &work_y, 1.0);
    if rotation_residual_failed(rel_err) {
        shared.cpu_golden_errors.0.fetch_add(1, Ordering::Relaxed);
        Shared::record_error(
            &shared.cpu_first_error,
            format!("golden rotation pass: residual {rel_err:.2e}"),
        );
    }
    let batch_reps = calibrate_rotation_batch_reps(pass_secs);
    PreparedRotationBurn {
        plan,
        isa,
        batch_reps,
        hotspot_plan,
    }
}

fn cpu_burn_worker(worker: usize, prep: &PreparedCpuBurn, shared: &Shared) {
    match prep {
        PreparedCpuBurn::Dgemm(dgemm) => dgemm_burn_worker(worker, dgemm, shared),
        PreparedCpuBurn::Rotation(rot) => rotation_burn_worker(worker, rot, shared),
    }
}

fn dgemm_burn_worker(worker: usize, prep: &PreparedDgemmBurn, shared: &Shared) {
    lower_current_thread_priority();
    let n = prep.problem.n;
    let flops_per_batch = 2 * (n as u64).pow(3) * (prep.batch_reps as u64);
    // Pre-allocate all per-thread buffers once before the burn loop (zero hot-path allocations).
    let mut c = vec![0.0_f64; n * n];
    let mut scratch = prep
        .prepacked_b
        .is_none()
        .then(|| GemmScratch::for_isa(prep.isa));
    let counters = &shared.cpu_workers[worker];
    let mut local_flops = 0_u64;
    let mut local_checks = 0_u64;
    let mut local_errors = 0_u64;
    let started = Instant::now();

    while !shared.stop.0.load(Ordering::Relaxed) {
        run_dgemm_burn_batch(prep, &mut c, scratch.as_mut());
        let mismatches = count_bit_mismatches(std::hint::black_box(&c), &prep.golden);
        local_flops = local_flops.saturating_add(flops_per_batch);
        local_checks = local_checks.saturating_add(1);
        counters.flops.store(local_flops, Ordering::Relaxed);
        counters.checks.store(local_checks, Ordering::Relaxed);
        if mismatches > 0 {
            local_errors = local_errors.saturating_add(1);
            counters.errors.store(local_errors, Ordering::Relaxed);
            Shared::record_error(
                &shared.cpu_first_error,
                format!(
                    "thread {worker} at {:.1} s: {mismatches} of {} elements differ",
                    started.elapsed().as_secs_f64(),
                    c.len()
                ),
            );
        }
    }
}

fn rotation_burn_worker(worker: usize, prep: &PreparedRotationBurn, shared: &Shared) {
    lower_current_thread_priority();
    if let Some(mask) = prep.hotspot_plan.and_then(|p| p.affinity_mask) {
        apply_thread_affinity_mask(mask);
    }

    let pairs = prep.plan.pairs;
    let flops_per_batch = FLOPS_PER_ROTATION_PASS.saturating_mul(prep.batch_reps as u64);
    // Pre-allocate L1D-resident working slices once (2 x 4 KiB = 8 KiB + 8 KiB cos/sin = 16 KiB).
    let mut work_x = vec![0.0_f64; pairs];
    let mut work_y = vec![0.0_f64; pairs];
    let counters = &shared.cpu_workers[worker];
    let mut local_flops = 0_u64;
    let mut local_checks = 0_u64;
    let mut local_errors = 0_u64;
    let started = Instant::now();

    while !shared.stop.0.load(Ordering::Relaxed) {
        let init_x = std::hint::black_box(&prep.plan.init_x);
        let init_y = std::hint::black_box(&prep.plan.init_y);
        let cos_t = std::hint::black_box(&prep.plan.cos_t);
        let sin_t = std::hint::black_box(&prep.plan.sin_t);
        let mut batch_errors = 0_u64;
        let mut batch_worst_err = 0.0_f64;

        for rep in 0..prep.batch_reps {
            // Exact dyadic scales (1.0, 1.0625, 1.125, 1.1875) introduce zero rounding error.
            let scale = 1.0 + ((rep & 3) as f64) * 0.0625;
            for i in 0..pairs {
                work_x[i] = init_x[i] * scale;
                work_y[i] = init_y[i] * scale;
            }
            rotate_pairs_dispatch(
                &mut work_x,
                &mut work_y,
                cos_t,
                sin_t,
                prep.plan.rounds,
                prep.isa,
            );
            std::hint::black_box(work_x[0]);
            std::hint::black_box(work_y[0]);

            let rel_err = verify_rotated_pairs(&prep.plan, &work_x, &work_y, scale);
            if rotation_residual_failed(rel_err) {
                batch_errors = batch_errors.saturating_add(1);
                if !rel_err.is_finite() || rel_err > batch_worst_err {
                    batch_worst_err = rel_err;
                }
            }
        }

        local_flops = local_flops.saturating_add(flops_per_batch);
        local_checks = local_checks.saturating_add(prep.batch_reps as u64);
        counters.flops.store(local_flops, Ordering::Relaxed);
        counters.checks.store(local_checks, Ordering::Relaxed);
        if batch_errors > 0 {
            local_errors = local_errors.saturating_add(batch_errors);
            counters.errors.store(local_errors, Ordering::Relaxed);
            Shared::record_error(
                &shared.cpu_first_error,
                format!(
                    "thread {worker} at {:.1} s: rotation residual {batch_worst_err:.2e} >= {SCALING_RESIDUAL_LIMIT:.0e}",
                    started.elapsed().as_secs_f64()
                ),
            );
        }
    }
}

/// Counts elements whose IEEE-754 bit patterns differ (length mismatch counts as all differing).
pub fn count_bit_mismatches(actual: &[f64], golden: &[f64]) -> usize {
    if actual.len() != golden.len() {
        return actual.len().max(golden.len());
    }
    actual
        .iter()
        .zip(golden)
        .filter(|(a, g)| a.to_bits() != g.to_bits())
        .count()
}

#[cfg(windows)]
fn lower_current_thread_priority() {
    use windows_sys::Win32::System::Threading::{
        GetCurrentThread, SetThreadPriority, SetThreadPriorityBoost, THREAD_PRIORITY_IDLE,
    };
    // SAFETY: `GetCurrentThread` returns a pseudo-handle valid for the calling thread.
    // `THREAD_PRIORITY_IDLE` (base priority 1) with foreground priority boost disabled ensures
    // Windows input, mouse clicks, DWM, and the GPUI live dashboard preempt burn workers
    // immediately without stutter, while idle cycles still keep all cores saturated at ~100%.
    unsafe {
        let handle = GetCurrentThread();
        let _ = SetThreadPriority(handle, THREAD_PRIORITY_IDLE);
        let _ = SetThreadPriorityBoost(handle, 1);
    }
}

#[cfg(not(windows))]
fn lower_current_thread_priority() {}

#[cfg(windows)]
fn apply_thread_affinity_mask(mask: usize) {
    use windows_sys::Win32::System::Threading::{
        GetCurrentProcess, GetCurrentThread, GetProcessAffinityMask, SetThreadAffinityMask,
    };
    if mask == 0 {
        return;
    }
    let mut proc_mask: usize = 0;
    let mut sys_mask: usize = 0;
    // SAFETY: Valid pointers and pseudo-handles; intersects with current process affinity so
    // restricted environments never fail or panic.
    let effective = unsafe {
        if GetProcessAffinityMask(GetCurrentProcess(), &mut proc_mask, &mut sys_mask) != 0
            && proc_mask != 0
        {
            mask & proc_mask
        } else {
            mask
        }
    };
    if effective != 0 {
        unsafe {
            let _ = SetThreadAffinityMask(GetCurrentThread(), effective);
        }
    }
}

#[cfg(not(windows))]
fn apply_thread_affinity_mask(_mask: usize) {}

// ── GPU burn ────────────────────────────────────────────────────────────────

fn gpu_burn_worker(shared: &Shared, filter: Option<&str>) {
    let ctx = match get_or_init_gpu_context(filter) {
        Ok(ctx) => ctx,
        Err(reason) => {
            if let Ok(mut g) = shared.gpu_unavailable.lock() {
                *g = Some(reason);
            }
            shared.gpu_finished.0.store(true, Ordering::Relaxed);
            return;
        }
    };
    if let Ok(mut attrs) = shared.gpu_attributes.lock() {
        *attrs = ctx.base_attributes(false);
    }
    if let Err(err) = gpu_burn_loop(&ctx, shared) {
        // Device loss / TDR mid-burn is the strongest instability signal there is.
        shared.gpu_errors.0.fetch_add(1, Ordering::Relaxed);
        Shared::record_error(&shared.gpu_first_error, format!("GPU runtime error: {err}"));
    }
    shared.gpu_finished.0.store(true, Ordering::Relaxed);
}

/// Workgroup rows whose single dispatch lasts roughly [`GPU_TARGET_DISPATCH_SECS`].
pub fn calibrated_wg_rows(probe_rows: u32, probe_secs: f64) -> u32 {
    let secs = if probe_secs.is_finite() && probe_secs > 0.0 {
        probe_secs.max(1e-5)
    } else {
        return probe_rows.clamp(1, GPU_WG_Y_MAX);
    };
    let scaled = f64::from(probe_rows.max(1)) * (GPU_TARGET_DISPATCH_SECS / secs);
    (scaled.round() as u32).clamp(1, GPU_WG_Y_MAX)
}

fn fp32_bind_group(
    ctx: &GpuContext,
    pipeline: &wgpu::ComputePipeline,
    params: &wgpu::Buffer,
    out: &wgpu::Buffer,
    offset: u64,
    size: u64,
) -> wgpu::BindGroup {
    ctx.device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("stress-fp32-bg"),
        layout: &pipeline.get_bind_group_layout(0),
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: params.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                    buffer: out,
                    offset,
                    size: wgpu::BufferSize::new(size),
                }),
            },
        ],
    })
}

fn calibrate_gpu_rows(
    ctx: &GpuContext,
    pipeline: &wgpu::ComputePipeline,
    params: &wgpu::Buffer,
) -> Result<u32, String> {
    const PROBE_ROWS: u32 = 16;
    let size = u64::from(GPU_WG_X * PROBE_ROWS) * 4;
    let probe = ctx.device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("stress-fp32-probe"),
        size,
        usage: wgpu::BufferUsages::STORAGE,
        mapped_at_creation: false,
    });
    let bg = fp32_bind_group(ctx, pipeline, params, &probe, 0, size);
    let mut best = f64::INFINITY;
    for _ in 0..3 {
        let (secs, _) = ctx.time_compute_pass("stress-fp32-probe", None, |pass| {
            pass.set_pipeline(pipeline);
            pass.set_bind_group(0, &bg, &[]);
            pass.dispatch_workgroups(GPU_WG_X, PROBE_ROWS, 1);
        })?;
        best = best.min(secs);
    }
    Ok(calibrated_wg_rows(PROBE_ROWS, best))
}

fn gpu_burn_loop(ctx: &GpuContext, shared: &Shared) -> Result<(), String> {
    let pipeline = create_simple_compute_pipeline(ctx, "stress-fp32", FP32_COMPUTE_WGSL, "main");
    let params = Fp32Params {
        alpha: FP32_ALPHA,
        beta: FP32_BETA,
        rounds: GPU_ROUNDS,
        wg_x: GPU_WG_X,
    };
    let params_buf = ctx
        .device
        .create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("stress-fp32-params"),
            contents: bytemuck::bytes_of(&params),
            usage: wgpu::BufferUsages::UNIFORM,
        });

    let rows = calibrate_gpu_rows(ctx, &pipeline, &params_buf)?;
    let num_wgs = u64::from(GPU_WG_X) * u64::from(rows);
    let slot_bytes = num_wgs * 4;
    let align = u64::from(ctx.limits.min_storage_buffer_offset_alignment.max(4));
    let stride = slot_bytes.div_ceil(align) * align;
    let total_bytes = stride * GPU_SLOTS;
    let out = ctx.device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("stress-fp32-out"),
        size: total_bytes,
        usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC,
        mapped_at_creation: false,
    });
    let staging = ctx.device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("stress-fp32-staging"),
        size: total_bytes,
        usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    let bind_groups: Vec<wgpu::BindGroup> = (0..GPU_SLOTS)
        .map(|s| fp32_bind_group(ctx, &pipeline, &params_buf, &out, s * stride, slot_bytes))
        .collect();
    if let Ok(mut attrs) = shared.gpu_attributes.lock() {
        attrs.insert("gpu_wg_rows".into(), rows.to_string());
    }

    let flops_per_dispatch = num_wgs * 256 * 256 * u64::from(GPU_ROUNDS);
    let mut golden: Option<[u32; 8]> = None;
    let started = Instant::now();
    while !shared.stop.0.load(Ordering::Relaxed) {
        let mut encoder = ctx
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("stress-fp32-burn"),
            });
        {
            let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: Some("stress-fp32-burn"),
                timestamp_writes: None,
            });
            pass.set_pipeline(&pipeline);
            for bg in &bind_groups {
                pass.set_bind_group(0, bg, &[]);
                pass.dispatch_workgroups(GPU_WG_X, rows, 1);
            }
        }
        encoder.copy_buffer_to_buffer(&out, 0, &staging, 0, total_bytes);
        ctx.queue.submit(Some(encoder.finish()));
        let bytes = ctx.map_buffer_read_bytes(&staging, total_bytes)?;
        shared
            .gpu_flops
            .0
            .fetch_add(flops_per_dispatch * GPU_SLOTS, Ordering::Relaxed);

        for slot in 0..GPU_SLOTS as usize {
            let start = slot * stride as usize;
            let words = bytes_to_words(&bytes[start..start + slot_bytes as usize]);
            let gold = *golden.get_or_insert_with(|| derive_gpu_golden(&words, shared));
            let mismatches = count_gpu_mismatches(&words, &gold);
            shared.gpu_checks.0.fetch_add(1, Ordering::Relaxed);
            if mismatches > 0 {
                shared.gpu_errors.0.fetch_add(1, Ordering::Relaxed);
                Shared::record_error(
                    &shared.gpu_first_error,
                    format!(
                        "dispatch slot {slot} at {:.1} s: {mismatches} of {} workgroup sums differ",
                        started.elapsed().as_secs_f64(),
                        words.len()
                    ),
                );
            }
        }
    }
    Ok(())
}

fn bytes_to_words(bytes: &[u8]) -> Vec<u32> {
    bytes
        .as_chunks::<4>()
        .0
        .iter()
        .copied()
        .map(u32::from_le_bytes)
        .collect()
}

/// Golden per-class (`wg_id & 7`) sums: the first readback when it passes the analytic check,
/// otherwise the analytic expectation itself (and the failure is counted as an error).
fn derive_gpu_golden(words: &[u32], shared: &Shared) -> [u32; 8] {
    let floats: Vec<f32> = words.iter().map(|w| f32::from_bits(*w)).collect();
    let (rel_err, ok) = verify_fp32_outputs(&floats, FP32_ALPHA, GPU_ROUNDS);
    if ok && words.len() >= 8 {
        std::array::from_fn(|m| words[m])
    } else {
        shared.gpu_errors.0.fetch_add(1, Ordering::Relaxed);
        Shared::record_error(
            &shared.gpu_first_error,
            format!("golden readback failed analytic check (max rel err {rel_err:.2e})"),
        );
        std::array::from_fn(|m| {
            (expected_fp32_workgroup_sum(FP32_ALPHA, GPU_ROUNDS, m as u32) as f32).to_bits()
        })
    }
}

/// Counts workgroup sums whose bits differ from the golden value of their `wg_id & 7` class.
pub fn count_gpu_mismatches(words: &[u32], golden: &[u32; 8]) -> usize {
    words
        .iter()
        .enumerate()
        .filter(|(i, w)| **w != golden[i & 7])
        .count()
}

// ── Result assembly ─────────────────────────────────────────────────────────

struct StressSpan<'a> {
    elapsed: Duration,
    started_at_utc: &'a str,
    ended_at_utc: &'a str,
    telemetry: Option<&'a caliper_core::TelemetrySummary>,
}

struct KernelOutcome<'a> {
    windows: &'a [(f64, f64)],
    total_flops: u64,
    checks: u64,
    errors: u64,
    first_error: Option<String>,
    attributes: BTreeMap<String, String>,
}

/// Sustained-throughput decay in percent: first window versus the mean of the final third
/// (positive = throughput dropped as heat soaked in). `None` with fewer than 3 windows.
pub fn sustained_decay_pct(windows: &[f64]) -> Option<f64> {
    if windows.len() < 3 {
        return None;
    }
    let first = windows[0];
    if !first.is_finite() || first <= 0.0 {
        return None;
    }
    let tail_len = (windows.len() / 3).max(1);
    let tail = &windows[windows.len() - tail_len..];
    let tail_avg = tail.iter().sum::<f64>() / tail.len() as f64;
    Some((first - tail_avg) / first * 100.0)
}

fn format_window_label(secs: f64) -> String {
    let total = secs.max(0.0).round() as u64;
    format!("{}:{:02}", total / 60, total % 60)
}

fn build_stress_result(
    workload_id: &str,
    outcome: &KernelOutcome<'_>,
    span: &StressSpan<'_>,
) -> Option<WorkloadResult> {
    let reference = stress_reference(workload_id)?;
    if outcome.total_flops == 0 && outcome.errors == 0 {
        return None;
    }
    let mut samples: Vec<f64> = outcome.windows.iter().map(|(_, g)| *g).collect();
    if samples.is_empty() {
        let secs = span.elapsed.as_secs_f64().max(1e-3);
        samples.push(outcome.total_flops as f64 / secs / 1e9);
    }
    let summary = compute_sample_stats(&samples);
    let score = normalized_score(
        summary.primary(),
        reference.reference_value,
        reference.direction,
    );
    let is_rotation = matches!(
        workload_id,
        STRESS_CPU_THERMAL_WORKLOAD_ID | STRESS_CPU_HOTSPOT_WORKLOAD_ID
    );
    let check_noun = if is_rotation {
        "analytic residual checks"
    } else {
        "bit-exact checks"
    };
    let verification = if outcome.checks == 0 && outcome.errors == 0 {
        VerificationStatus::NotApplicable
    } else if outcome.errors == 0 {
        VerificationStatus::Passed {
            checksum: format!("{} {check_noun}, 0 errors", outcome.checks),
        }
    } else {
        VerificationStatus::Failed {
            expected: format!("0 errors in {} {check_noun}", outcome.checks),
            actual: format!(
                "{} errors ({})",
                outcome.errors,
                outcome
                    .first_error
                    .as_deref()
                    .unwrap_or("verification mismatch")
            ),
        }
    };

    let mut extra_metrics = BTreeMap::new();
    extra_metrics.insert("verified_checks".into(), outcome.checks as f64);
    extra_metrics.insert("error_count".into(), outcome.errors as f64);
    extra_metrics.insert("peak_gflops".into(), summary.max);
    if reference.subsystem == Subsystem::Gpu {
        extra_metrics.insert("tflops".into(), summary.primary() / 1000.0);
    }
    if let Some(decay) = sustained_decay_pct(&samples) {
        extra_metrics.insert("thermal_throttle_index_pct".into(), decay);
    }

    let display_name = match workload_id {
        STRESS_CPU_STANDARD_WORKLOAD_ID => "CPU Sustained Stress (Standard)",
        STRESS_CPU_MAX_WORKLOAD_ID => "CPU Sustained Stress (Maximum)",
        STRESS_CPU_THERMAL_WORKLOAD_ID => "CPU Sustained Stress (Peak Thermal)",
        STRESS_CPU_HOTSPOT_WORKLOAD_ID => "CPU Sustained Stress (Hotspot)",
        STRESS_GPU_WORKLOAD_ID => "GPU Sustained Stress (FP32 FMA)",
        _ => "CPU Sustained Stress (FP64 DGEMM)",
    };
    Some(WorkloadResult {
        workload_id: workload_id.to_string(),
        display_name: display_name.to_string(),
        subsystem: reference.subsystem,
        unit: reference.unit,
        direction: ScoreDirection::HigherIsBetter,
        samples,
        summary,
        normalized_score: score,
        duration_ms: span.elapsed.as_millis() as u64,
        verification,
        started_at_utc: Some(span.started_at_utc.to_string()),
        ended_at_utc: Some(span.ended_at_utc.to_string()),
        telemetry: span.telemetry.cloned(),
        series_points: outcome
            .windows
            .iter()
            .map(|(secs, gflops)| SeriesPoint {
                x_label: format_window_label(*secs),
                x_value: *secs,
                y_value: *gflops,
            })
            .collect(),
        attributes: outcome.attributes.clone(),
        extra_metrics,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn short_config(target: StressTarget, millis: u64) -> StressRunConfig {
        StressRunConfig {
            window: Duration::from_millis(250),
            threads_override: Some(2),
            ..StressRunConfig::new(target, Duration::from_millis(millis))
        }
    }

    #[test]
    fn bit_mismatch_counters_detect_single_ulp_and_gpu_class_errors() {
        let golden = vec![1.0_f64, 2.5, -3.25, 4.0];
        let mut actual = golden.clone();
        assert_eq!(count_bit_mismatches(&actual, &golden), 0);
        actual[2] = f64::from_bits(actual[2].to_bits() ^ 1);
        assert_eq!(count_bit_mismatches(&actual, &golden), 1);
        assert_eq!(count_bit_mismatches(&actual[..3], &golden), 4);

        let gold: [u32; 8] = std::array::from_fn(|m| 0x3F80_0000 + m as u32);
        let mut words: Vec<u32> = (0..32).map(|i| gold[i & 7]).collect();
        assert_eq!(count_gpu_mismatches(&words, &gold), 0);
        words[13] ^= 1;
        words[30] ^= 0x10;
        assert_eq!(count_gpu_mismatches(&words, &gold), 2);
    }

    #[test]
    fn calibration_and_decay_helpers_are_bounded() {
        assert_eq!(calibrated_wg_rows(16, 0.003), 32);
        assert_eq!(calibrated_wg_rows(16, 0.012), 8);
        assert_eq!(calibrated_wg_rows(16, 10.0), 1);
        assert_eq!(calibrated_wg_rows(16, 1e-9), GPU_WG_Y_MAX);
        assert_eq!(calibrated_wg_rows(16, f64::NAN), 16);

        assert_eq!(sustained_decay_pct(&[100.0, 99.0]), None);
        let decay = sustained_decay_pct(&[100.0, 98.0, 95.0, 92.0, 90.0, 90.0]).unwrap();
        assert!((decay - 10.0).abs() < 1e-9);
        assert!(sustained_decay_pct(&[100.0, 100.0, 100.0]).unwrap().abs() < 1e-12);
        assert_eq!(format_window_label(65.4), "1:05");
        assert_eq!(format_window_label(600.0), "10:00");
    }

    #[test]
    fn window_tracker_opens_at_first_output_and_keeps_meaningful_tail() {
        let t0 = Instant::now();
        let at = |ms: u64| t0 + Duration::from_millis(ms);
        let window = Duration::from_secs(5);
        let mut out = Vec::new();
        let mut tracker = WindowTracker::default();
        // 2 s of calibration with zero output never opens a window.
        tracker.observe(at(1000), 0, t0, window, &mut out);
        tracker.observe(at(2000), 0, t0, window, &mut out);
        assert!(tracker.open.is_none());
        // First output at 2.5 s opens the window; 10 GFLOP/s steady afterwards.
        tracker.observe(at(2500), 1_000_000_000, t0, window, &mut out);
        tracker.observe(at(7500), 51_000_000_000, t0, window, &mut out);
        assert_eq!(out.len(), 1);
        assert!((out[0].0 - 7.5).abs() < 1e-9);
        assert!((out[0].1 - 10.0).abs() < 1e-9);
        // 0.5 s tail is dropped, a 2 s tail is kept.
        let mut short_tail = out.clone();
        let mut t_short = WindowTracker {
            open: Some((at(7500), 51_000_000_000)),
            closed_any: true,
        };
        t_short.finish(at(8000), 56_000_000_000, t0, &mut short_tail);
        assert_eq!(short_tail.len(), 1);
        tracker.finish(at(9500), 71_000_000_000, t0, &mut out);
        assert_eq!(out.len(), 2);
        assert!((out[1].1 - 10.0).abs() < 1e-9);
        // A run shorter than one window still records its only (partial) window.
        let mut lone = Vec::new();
        let mut t_lone = WindowTracker::default();
        t_lone.observe(at(100), 1, t0, window, &mut lone);
        t_lone.finish(at(400), 3_000_000_001, t0, &mut lone);
        assert_eq!(lone.len(), 1);
    }

    #[test]
    fn short_cpu_burn_records_windows_verifies_bit_exact_and_builds_stress_batch() {
        let mut progress = Vec::new();
        let out = run_sustained_stress(
            &short_config(StressTarget::Cpu, 1300),
            "cpu burn",
            vec!["stress".into()],
            "",
            HardwareFingerprint::default(),
            None,
            |p| progress.push(p.clone()),
            None,
        );
        assert!(!out.stopped_early);
        assert!(out.covered_all_workloads);
        let batch = &out.output.batch;
        assert_eq!(batch.results.len(), 1);
        let res = &batch.results[0];
        assert_eq!(res.workload_id, STRESS_CPU_STANDARD_WORKLOAD_ID);
        assert!(res.samples.len() >= 3, "250 ms windows over 1.3 s");
        assert_eq!(res.series_points.len(), res.samples.len());
        assert!(res.summary.primary() > 0.0);
        assert!(matches!(
            res.verification,
            VerificationStatus::Passed { .. }
        ));
        assert!(res.extra_metrics["verified_checks"] >= 1.0);
        assert_eq!(res.extra_metrics["error_count"], 0.0);
        assert_eq!(res.attributes["threads"], "2");
        assert_eq!(res.attributes["stress_intensity"], "standard");
        let profile = batch.run_profile.as_ref().expect("profile");
        assert!(profile.is_dedicated_stress());
        assert_eq!(profile.stress_target, Some(StressTarget::Cpu));
        assert_eq!(profile.stress_intensity, Some(StressIntensity::Standard));
        assert_eq!(profile.target_duration_secs, Some(1));
        assert!(batch.composite_score.unwrap_or(0.0) > 0.0);

        assert!(!progress.is_empty());
        let last = progress.last().unwrap();
        assert_eq!(last.cpu_threads, 2);
        assert_eq!(last.intensity, Some(StressIntensity::Standard));
        assert!(last.cpu_gflops.unwrap_or(0.0) > 0.0);
        assert_eq!(last.gpu_gflops, None);
        assert_eq!(last.total_errors(), 0);
    }

    #[test]
    fn maximum_intensity_uses_distinct_workload_id_and_padded_counters() {
        assert_eq!(std::mem::align_of::<CpuWorkerCounters>(), 64);
        assert_eq!(std::mem::align_of::<CachePadded<AtomicBool>>(), 64);
        assert_eq!(calibrate_cpu_batch_reps(0.0003), 32);
        assert_eq!(calibrate_cpu_batch_reps(0.0007), 16);
        assert_eq!(calibrate_cpu_batch_reps(0.003), 4);
        assert_eq!(calibrate_cpu_batch_reps(0.05), 1);
        assert_eq!(calibrate_cpu_batch_reps(f64::NAN), 1);

        let cfg = short_config(StressTarget::Cpu, 1200).with_intensity(StressIntensity::Maximum);
        let out = run_sustained_stress(
            &cfg,
            "cpu max burn",
            vec![],
            "",
            HardwareFingerprint::default(),
            None,
            |_| {},
            None,
        );
        let batch = &out.output.batch;
        assert_eq!(batch.results.len(), 1);
        let res = &batch.results[0];
        assert_eq!(res.workload_id, STRESS_CPU_MAX_WORKLOAD_ID);
        assert_eq!(res.attributes["stress_intensity"], "maximum");
        assert!(
            res.attributes["gemm_batch_reps"]
                .parse::<usize>()
                .unwrap()
                .is_power_of_two()
        );
        assert!(matches!(
            res.verification,
            VerificationStatus::Passed { .. }
        ));
        let profile = batch.run_profile.as_ref().expect("profile");
        assert_eq!(profile.stress_intensity, Some(StressIntensity::Maximum));
    }

    #[test]
    fn cancelled_burn_stops_within_monitor_tick_and_keeps_recorded_data() {
        let cancel = AtomicBool::new(false);
        let started = Instant::now();
        let mut ticks = 0;
        let out = run_sustained_stress(
            &short_config(StressTarget::Cpu, 60_000),
            "cancel",
            vec![],
            "",
            HardwareFingerprint::default(),
            Some(&cancel),
            |_| {
                ticks += 1;
                if ticks >= 2 {
                    cancel.store(true, Ordering::Relaxed);
                }
            },
            None,
        );
        assert!(started.elapsed() < Duration::from_secs(10));
        assert!(out.stopped_early);
        let batch = &out.output.batch;
        assert_eq!(batch.results.len(), 1, "partial data is kept");
        assert!(batch.run_profile.as_ref().unwrap().stopped_early);
        assert!(batch.warnings.iter().any(|w| w.contains("stopped early")));
    }

    #[test]
    fn hotspot_topology_planning_handles_1c_4c_8c_16c_and_overrides() {
        // 1-core platform: 1 thread, no affinity restriction needed.
        let p1 = plan_hotspot_topology(1, 1, None);
        assert_eq!(p1.threads, 1);
        assert_eq!(p1.core_group_physical, 1);
        assert_eq!(p1.core_group_logical, 1);
        assert_eq!(p1.affinity_mask, None);

        // 4C/4T non-SMT: 2 threads pinned to logical 0..2.
        let p4 = plan_hotspot_topology(4, 4, None);
        assert_eq!(p4.threads, 2);
        assert_eq!(p4.core_group_physical, 2);
        assert_eq!(p4.core_group_logical, 2);
        assert_eq!(p4.affinity_mask, Some(0b11));

        // 4C/8T SMT: 2 threads pinned to first 2 physical cores (logical 0..4).
        let p4_smt = plan_hotspot_topology(4, 8, None);
        assert_eq!(p4_smt.threads, 2);
        assert_eq!(p4_smt.core_group_physical, 2);
        assert_eq!(p4_smt.core_group_logical, 4);
        assert_eq!(p4_smt.affinity_mask, Some(0xF));

        // 8C/16T SMT: 4 threads pinned to first 4 physical cores (logical 0..8).
        let p8 = plan_hotspot_topology(8, 16, None);
        assert_eq!(p8.threads, 4);
        assert_eq!(p8.core_group_physical, 4);
        assert_eq!(p8.core_group_logical, 8);
        assert_eq!(p8.affinity_mask, Some(0xFF));

        // 16C/32T dual-CCD (e.g. Ryzen 9 9950X): 8 threads pinned strictly to CCD0 (logical 0..16).
        let p16 = plan_hotspot_topology(16, 32, None);
        assert_eq!(p16.threads, 8);
        assert_eq!(p16.core_group_physical, 8);
        assert_eq!(p16.core_group_logical, 16);
        assert_eq!(p16.affinity_mask, Some(0xFFFF));

        // 24C/48T: capped at 8 physical cores (single CCD).
        let p24 = plan_hotspot_topology(24, 48, None);
        assert_eq!(p24.threads, 8);
        assert_eq!(p24.core_group_physical, 8);
        assert_eq!(p24.core_group_logical, 16);
        assert_eq!(p24.affinity_mask, Some(0xFFFF));

        // Explicit CLI --threads overrides on 16C/32T:
        let p16_4t = plan_hotspot_topology(16, 32, Some(4));
        assert_eq!(p16_4t.threads, 4);
        assert_eq!(p16_4t.core_group_physical, 4);
        assert_eq!(p16_4t.affinity_mask, Some(0xFF));

        let p16_16t = plan_hotspot_topology(16, 32, Some(16));
        assert_eq!(p16_16t.threads, 16);
        assert_eq!(p16_16t.core_group_physical, 8);
        assert_eq!(p16_16t.affinity_mask, Some(0xFFFF));

        let p16_32t = plan_hotspot_topology(16, 32, Some(32));
        assert_eq!(p16_32t.threads, 32);
        assert_eq!(p16_32t.affinity_mask, None);
    }

    #[test]
    fn thermal_and_hotspot_rotation_burns_verify_zero_errors_and_detect_tampering() {
        // Tampering check on analytical residual helper.
        let plan = RotationPlan::new(BLOCK_PAIRS, ROTATION_ROUNDS);
        let mut x = plan.init_x.clone();
        let mut y = plan.init_y.clone();
        let isa = resolve_stress_cpu_isa(StressIntensity::Thermal);
        rotate_pairs_dispatch(&mut x, &mut y, &plan.cos_t, &plan.sin_t, plan.rounds, isa);
        let clean_err = verify_rotated_pairs(&plan, &x, &y, 1.0);
        assert!(!rotation_residual_failed(clean_err));

        let mut tampered_x = x.clone();
        tampered_x[33] += 1e-8;
        assert!(rotation_residual_failed(verify_rotated_pairs(
            &plan,
            &tampered_x,
            &y,
            1.0
        )));
        assert!(rotation_residual_failed(f64::NAN));
        assert!(rotation_residual_failed(SCALING_RESIDUAL_LIMIT));

        // Sustained Peak Thermal run:
        let thermal_cfg =
            short_config(StressTarget::Cpu, 1200).with_intensity(StressIntensity::Thermal);
        let thermal_out = run_sustained_stress(
            &thermal_cfg,
            "cpu thermal burn",
            vec![],
            "",
            HardwareFingerprint::default(),
            None,
            |_| {},
            None,
        );
        let t_batch = &thermal_out.output.batch;
        assert_eq!(t_batch.results.len(), 1);
        let t_res = &t_batch.results[0];
        assert_eq!(t_res.workload_id, STRESS_CPU_THERMAL_WORKLOAD_ID);
        assert_eq!(t_res.attributes["stress_intensity"], "thermal");
        assert!(t_res.summary.primary() > 0.0);
        assert!(matches!(
            t_res.verification,
            VerificationStatus::Passed { .. }
        ));
        assert!(t_res.extra_metrics["verified_checks"] >= 1.0);
        assert_eq!(t_res.extra_metrics["error_count"], 0.0);
        assert_eq!(
            t_batch.run_profile.as_ref().unwrap().stress_intensity,
            Some(StressIntensity::Thermal)
        );

        // Sustained Single-CCD Hotspot run with explicit 16C/32T hardware fingerprint:
        let fp16 = HardwareFingerprint {
            physical_cores: 16,
            logical_processors: 32,
            ..HardwareFingerprint::default()
        };
        let hotspot_cfg = StressRunConfig {
            window: Duration::from_millis(250),
            threads_override: Some(2),
            ..StressRunConfig::new(StressTarget::Cpu, Duration::from_millis(1200))
                .with_intensity(StressIntensity::Hotspot)
        };
        let hotspot_out = run_sustained_stress(
            &hotspot_cfg,
            "cpu hotspot burn",
            vec![],
            "",
            fp16,
            None,
            |_| {},
            None,
        );
        let h_batch = &hotspot_out.output.batch;
        assert_eq!(h_batch.results.len(), 1);
        let h_res = &h_batch.results[0];
        assert_eq!(h_res.workload_id, STRESS_CPU_HOTSPOT_WORKLOAD_ID);
        assert_eq!(h_res.attributes["stress_intensity"], "hotspot");
        assert_eq!(h_res.attributes["threads"], "2");
        assert_eq!(h_res.attributes["core_group"], "2C/4T");
        assert!(h_res.summary.primary() > 0.0);
        assert!(matches!(
            h_res.verification,
            VerificationStatus::Passed { .. }
        ));
        assert_eq!(h_res.extra_metrics["error_count"], 0.0);
        assert_eq!(
            h_batch.run_profile.as_ref().unwrap().stress_intensity,
            Some(StressIntensity::Hotspot)
        );
    }

    #[test]
    fn gpu_burn_degrades_gracefully_without_matching_adapter() {
        let config = StressRunConfig {
            gpu_adapter_filter: Some("no-such-adapter-wp506".into()),
            ..short_config(StressTarget::Gpu, 800)
        };
        let out = run_sustained_stress(
            &config,
            "gpu missing",
            vec![],
            "",
            HardwareFingerprint::default(),
            None,
            |_| {},
            None,
        );
        assert!(out.output.batch.results.is_empty());
        assert!(!out.covered_all_workloads);
        assert!(
            out.output
                .batch
                .warnings
                .iter()
                .any(|w| w.contains("GPU unavailable"))
        );
    }

    #[cfg(windows)]
    #[test]
    fn burn_worker_priority_drops_to_idle_with_boost_disabled() {
        use windows_sys::Win32::System::Threading::{
            GetCurrentThread, GetThreadPriority, GetThreadPriorityBoost, THREAD_PRIORITY_IDLE,
        };
        let (prio, boost_disabled) = thread::spawn(|| {
            lower_current_thread_priority();
            let handle = unsafe { GetCurrentThread() };
            let prio = unsafe { GetThreadPriority(handle) };
            let mut disabled: i32 = 0;
            let ok = unsafe { GetThreadPriorityBoost(handle, &mut disabled) };
            (prio, ok != 0 && disabled != 0)
        })
        .join()
        .expect("worker priority check thread");
        assert_eq!(prio, THREAD_PRIORITY_IDLE);
        assert!(boost_disabled);
    }
}
