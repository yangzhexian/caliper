use crate::simd::{SimdIsa, detect_best_isa};
use crate::{IterationMeasurement, RunConfig, Workload};
use caliper_core::{MetricUnit, ScoreDirection, SeriesPoint, Subsystem};
use std::collections::BTreeMap;
use std::hint::black_box;
use std::sync::Barrier;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::thread;
use std::time::Instant;

pub(crate) const BLOCK_PAIRS: usize = 512;
pub(crate) const ROTATION_ROUNDS: usize = 2048;
const SUB_PASSES_PER_BLOCK: usize = 4;
/// Each complex/2D rotation step performs 4 multiplies + 2 add/sub = 6 FLOPs per pair.
const FLOPS_PER_BLOCK: f64 = (BLOCK_PAIRS * ROTATION_ROUNDS * SUB_PASSES_PER_BLOCK * 6) as f64;
pub(crate) const SCALING_RESIDUAL_LIMIT: f64 = 1e-11;
const NORMAL_BLOCKS_PER_THREAD: usize = 1024;
const QUICK_BLOCKS_PER_THREAD: usize = 2;

/// Stepped CPU thread-scaling sweep (`1 -> 2 -> 4 -> 8 -> 16 -> LogicalMax`) executing
/// deterministic SIMD FP64 orthogonal 2D rotations with analytical residual verification.
pub struct CpuThreadScalingWorkload;

impl Workload for CpuThreadScalingWorkload {
    fn id(&self) -> &'static str {
        "cpu.thread_scaling.v1"
    }

    fn display_name(&self) -> &'static str {
        "CPU Thread Scaling Sweep (1T -> MaxT)"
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
        crate::baseline_reference_value(self.id())
    }

    fn run_iteration(&self, config: &RunConfig) -> IterationMeasurement {
        let isa = detect_best_isa();
        let max_threads = config
            .threads_override
            .unwrap_or_else(|| {
                thread::available_parallelism()
                    .map(|n| n.get())
                    .unwrap_or(4)
            })
            .max(1);
        let tiers = build_thread_tiers(max_threads);
        let blocks_per_thread = if config.quick {
            QUICK_BLOCKS_PER_THREAD
        } else {
            NORMAL_BLOCKS_PER_THREAD
        };

        let plan = RotationPlan::new(BLOCK_PAIRS, ROTATION_ROUNDS);
        let mut tier_results: Vec<(usize, f64)> = Vec::with_capacity(tiers.len());
        let mut series_points: Vec<SeriesPoint> = Vec::with_capacity(tiers.len());
        let mut worst_rel_err = 0.0_f64;

        for &t in &tiers {
            let total_blocks = blocks_per_thread * t;
            let measurement = measure_tier(&plan, t, total_blocks, isa);
            worst_rel_err = max_or_non_finite(worst_rel_err, measurement.worst_rel_err);
            tier_results.push((t, measurement.gflops));
            series_points.push(SeriesPoint {
                x_label: format!("{t}T"),
                x_value: t as f64,
                y_value: measurement.gflops,
            });
        }

        let extra_metrics = compute_scaling_metrics(&tier_results, worst_rel_err);
        let max_gflops = extra_metrics
            .get("max_thread_gflops")
            .copied()
            .unwrap_or(0.0);
        let mp_ratio = extra_metrics.get("mp_ratio").copied().unwrap_or(0.0);
        let verification_ok = worst_rel_err.is_finite() && worst_rel_err < SCALING_RESIDUAL_LIMIT;

        let mut attributes = BTreeMap::new();
        attributes.insert("simd_isa".into(), isa.as_str().into());

        IterationMeasurement {
            checksum: Some(format!(
                "mp={mp_ratio:.2}x, max_rel_err={worst_rel_err:.2e}, isa={}",
                isa.as_str()
            )),
            verification_ok,
            expected_checksum: Some(format!("max_rel_err<{SCALING_RESIDUAL_LIMIT:.0e}")),
            series_points,
            attributes,
            extra_metrics,
            ..IterationMeasurement::new(max_gflops)
        }
    }
}

/// Builds the strictly increasing, deduplicated thread sweep tiers from
/// `[1, 2, 4, 8, 16, LogicalMax]` capped at `max_threads` (always containing `1` and `max_threads`).
pub(crate) fn build_thread_tiers(max_threads: usize) -> Vec<usize> {
    let max_t = max_threads.max(1);
    const BASE_TIERS: [usize; 5] = [1, 2, 4, 8, 16];
    let mut tiers: Vec<usize> = BASE_TIERS.into_iter().filter(|&t| t <= max_t).collect();
    if tiers.last().copied() != Some(max_t) {
        tiers.push(max_t);
    }
    tiers
}

/// Computes derived multi-thread scaling ratios and cross-CCD / SMT efficiency percentages.
pub(crate) fn compute_scaling_metrics(
    tiers: &[(usize, f64)],
    worst_rel_err: f64,
) -> BTreeMap<String, f64> {
    let mut metrics = BTreeMap::new();
    let Some(&(max_threads, max_gflops)) = tiers.last() else {
        metrics.insert("residual_rel_err".into(), worst_rel_err);
        return metrics;
    };

    let t1_gflops = tiers
        .iter()
        .find(|(t, _)| *t == 1)
        .map(|(_, g)| *g)
        .unwrap_or_else(|| tiers[0].1);
    let mp_ratio = if t1_gflops > 0.0 && max_gflops.is_finite() {
        max_gflops / t1_gflops
    } else {
        0.0
    };
    let linear_eff_pct = if max_threads > 0 {
        (mp_ratio / (max_threads as f64)) * 100.0
    } else {
        0.0
    };

    metrics.insert("single_thread_gflops".into(), t1_gflops);
    metrics.insert("max_thread_gflops".into(), max_gflops);
    metrics.insert("mp_ratio".into(), mp_ratio);
    metrics.insert("linear_scaling_efficiency_pct".into(), linear_eff_pct);
    metrics.insert("residual_rel_err".into(), worst_rel_err);

    let t8 = tiers.iter().find(|(t, _)| *t == 8).map(|(_, g)| *g);
    let t16 = tiers.iter().find(|(t, _)| *t == 16).map(|(_, g)| *g);
    if let (Some(g8), Some(g16)) = (t8, t16)
        && g8 > 0.0
    {
        metrics.insert("cross_ccd_8t_to_16t_pct".into(), (g16 / (2.0 * g8)) * 100.0);
    }
    if max_threads > 16
        && let Some(g16) = t16
        && g16 > 0.0
    {
        metrics.insert("smt_16t_to_max_pct".into(), (max_gflops / g16) * 100.0);
    }

    metrics
}

#[derive(Debug, Clone)]
pub(crate) struct RotationPlan {
    pub(crate) pairs: usize,
    pub(crate) rounds: usize,
    pub(crate) init_x: Vec<f64>,
    pub(crate) init_y: Vec<f64>,
    pub(crate) cos_t: Vec<f64>,
    pub(crate) sin_t: Vec<f64>,
    expected_x: Vec<f64>,
    expected_y: Vec<f64>,
    max_radius: f64,
}

impl RotationPlan {
    pub(crate) fn new(pairs: usize, rounds: usize) -> Self {
        assert!(
            pairs > 0 && pairs.is_multiple_of(32),
            "pairs must be a multiple of 32"
        );
        assert!(rounds > 0, "rounds must be > 0");

        let mut init_x = vec![0.0_f64; pairs];
        let mut init_y = vec![0.0_f64; pairs];
        let mut cos_t = vec![0.0_f64; pairs];
        let mut sin_t = vec![0.0_f64; pairs];
        let mut expected_x = vec![0.0_f64; pairs];
        let mut expected_y = vec![0.0_f64; pairs];

        let mut rng = 0x243F_6A88_85A3_08D3_u64 ^ (pairs as u64);
        let mut max_radius = 1.0_f64;

        for i in 0..pairs {
            rng = splitmix64(rng);
            let x0 = 0.5 + unit_f64(rng);
            rng = splitmix64(rng);
            let y0 = 0.5 + unit_f64(rng);
            let theta = 0.001_37 + 0.000_713 * ((i + 1) as f64);
            let (s, c) = theta.sin_cos();
            let (s_total, c_total) = ((rounds as f64) * theta).sin_cos();

            init_x[i] = x0;
            init_y[i] = y0;
            cos_t[i] = c;
            sin_t[i] = s;
            expected_x[i] = x0 * c_total - y0 * s_total;
            expected_y[i] = x0 * s_total + y0 * c_total;
            max_radius = max_radius.max(x0.hypot(y0));
        }

        Self {
            pairs,
            rounds,
            init_x,
            init_y,
            cos_t,
            sin_t,
            expected_x,
            expected_y,
            max_radius,
        }
    }
}

struct TierMeasurement {
    gflops: f64,
    worst_rel_err: f64,
}

fn measure_tier(
    plan: &RotationPlan,
    threads: usize,
    total_blocks: usize,
    requested_isa: SimdIsa,
) -> TierMeasurement {
    let isa = requested_isa.resolve_supported();
    let workers = threads.max(1);

    if workers == 1 {
        let mut work_x = vec![0.0_f64; plan.pairs];
        let mut work_y = vec![0.0_f64; plan.pairs];
        let start = Instant::now();
        let mut worst_err = 0.0_f64;
        for _ in 0..total_blocks {
            let err = execute_rotation_block(plan, &mut work_x, &mut work_y, isa);
            worst_err = max_or_non_finite(worst_err, err);
        }
        let elapsed_s = start.elapsed().as_secs_f64().max(1e-9);
        black_box(work_x[0] + work_y[0]);
        let gflops = (total_blocks as f64 * FLOPS_PER_BLOCK) / elapsed_s / 1e9;
        return TierMeasurement {
            gflops,
            worst_rel_err: worst_err,
        };
    }

    let next_block = AtomicUsize::new(0);
    let start_barrier = Barrier::new(workers + 1);
    let end_barrier = Barrier::new(workers + 1);
    let mut worker_errs = vec![0.0_f64; workers];
    let mut elapsed_s = 1e-9_f64;

    thread::scope(|s| {
        let next_ref = &next_block;
        let start_b = &start_barrier;
        let end_b = &end_barrier;

        for err_slot in &mut worker_errs {
            s.spawn(move || {
                let mut work_x = vec![0.0_f64; plan.pairs];
                let mut work_y = vec![0.0_f64; plan.pairs];
                let mut local_worst = 0.0_f64;

                start_b.wait();
                while next_ref.fetch_add(1, Ordering::Relaxed) < total_blocks {
                    let err = execute_rotation_block(plan, &mut work_x, &mut work_y, isa);
                    local_worst = max_or_non_finite(local_worst, err);
                }
                black_box(work_x[0] + work_y[0]);
                *err_slot = local_worst;
                end_b.wait();
            });
        }

        start_barrier.wait();
        let start = Instant::now();
        end_barrier.wait();
        elapsed_s = start.elapsed().as_secs_f64().max(1e-9);
    });

    let worst_rel_err = worker_errs.into_iter().fold(0.0_f64, max_or_non_finite);
    let gflops = (total_blocks as f64 * FLOPS_PER_BLOCK) / elapsed_s / 1e9;
    TierMeasurement {
        gflops,
        worst_rel_err,
    }
}

fn execute_rotation_block(
    plan: &RotationPlan,
    work_x: &mut [f64],
    work_y: &mut [f64],
    isa: SimdIsa,
) -> f64 {
    let mut worst_err = 0.0_f64;
    let init_x = black_box(&plan.init_x);
    let init_y = black_box(&plan.init_y);
    let cos_t = black_box(&plan.cos_t);
    let sin_t = black_box(&plan.sin_t);

    for pass in 0..SUB_PASSES_PER_BLOCK {
        // Exact dyadic power-of-two scale factors (1.0, 1.0625, 1.125, 1.1875) introduce zero rounding error.
        let scale = 1.0 + (pass as f64) * 0.0625;
        for i in 0..plan.pairs {
            work_x[i] = init_x[i] * scale;
            work_y[i] = init_y[i] * scale;
        }

        rotate_pairs_dispatch(work_x, work_y, cos_t, sin_t, plan.rounds, isa);
        black_box(work_x[0]);
        black_box(work_y[0]);

        let rel_err = verify_rotated_pairs(plan, work_x, work_y, scale);
        worst_err = max_or_non_finite(worst_err, rel_err);
    }

    worst_err
}

pub(crate) fn verify_rotated_pairs(
    plan: &RotationPlan,
    work_x: &[f64],
    work_y: &[f64],
    scale: f64,
) -> f64 {
    let mut max_abs_err = 0.0_f64;
    for i in 0..plan.pairs {
        let rx = work_x[i];
        let ry = work_y[i];
        if !rx.is_finite() || !ry.is_finite() {
            return f64::NAN;
        }
        let ex = plan.expected_x[i] * scale;
        let ey = plan.expected_y[i] * scale;
        let err = (rx - ex).abs().max((ry - ey).abs());
        if err > max_abs_err {
            max_abs_err = err;
        }
    }
    max_abs_err / (plan.max_radius * scale).max(1.0)
}

pub(crate) fn rotate_pairs_dispatch(
    work_x: &mut [f64],
    work_y: &mut [f64],
    cos_t: &[f64],
    sin_t: &[f64],
    rounds: usize,
    requested_isa: SimdIsa,
) {
    let n = work_x.len();
    assert_eq!(work_y.len(), n);
    assert_eq!(cos_t.len(), n);
    assert_eq!(sin_t.len(), n);
    assert!(n.is_multiple_of(32));

    let isa = requested_isa.resolve_supported();
    match isa {
        #[cfg(target_arch = "x86_64")]
        SimdIsa::Avx512f => {
            assert!(SimdIsa::Avx512f.is_supported());
            // SAFETY: CPU feature `avx512f` and exact slice lengths (multiple of 32) were asserted above.
            unsafe { rotate_pairs_avx512(work_x, work_y, cos_t, sin_t, rounds) };
        }
        #[cfg(target_arch = "x86_64")]
        SimdIsa::Avx2Fma => {
            assert!(SimdIsa::Avx2Fma.is_supported());
            // SAFETY: CPU features `avx2` + `fma` and exact slice lengths (multiple of 8) were asserted above.
            unsafe { rotate_pairs_avx2(work_x, work_y, cos_t, sin_t, rounds) };
        }
        _ => rotate_pairs_scalar(work_x, work_y, cos_t, sin_t, rounds),
    }
}

fn rotate_pairs_scalar(
    work_x: &mut [f64],
    work_y: &mut [f64],
    cos_t: &[f64],
    sin_t: &[f64],
    rounds: usize,
) {
    let n = work_x.len();
    for base in (0..n).step_by(4) {
        let mut x0 = work_x[base];
        let mut x1 = work_x[base + 1];
        let mut x2 = work_x[base + 2];
        let mut x3 = work_x[base + 3];

        let mut y0 = work_y[base];
        let mut y1 = work_y[base + 1];
        let mut y2 = work_y[base + 2];
        let mut y3 = work_y[base + 3];

        let c0 = cos_t[base];
        let c1 = cos_t[base + 1];
        let c2 = cos_t[base + 2];
        let c3 = cos_t[base + 3];

        let s0 = sin_t[base];
        let s1 = sin_t[base + 1];
        let s2 = sin_t[base + 2];
        let s3 = sin_t[base + 3];

        for _ in 0..rounds {
            let nx0 = x0.mul_add(c0, -(y0 * s0));
            let ny0 = x0.mul_add(s0, y0 * c0);
            let nx1 = x1.mul_add(c1, -(y1 * s1));
            let ny1 = x1.mul_add(s1, y1 * c1);
            let nx2 = x2.mul_add(c2, -(y2 * s2));
            let ny2 = x2.mul_add(s2, y2 * c2);
            let nx3 = x3.mul_add(c3, -(y3 * s3));
            let ny3 = x3.mul_add(s3, y3 * c3);

            x0 = nx0;
            y0 = ny0;
            x1 = nx1;
            y1 = ny1;
            x2 = nx2;
            y2 = ny2;
            x3 = nx3;
            y3 = ny3;
        }

        work_x[base] = x0;
        work_x[base + 1] = x1;
        work_x[base + 2] = x2;
        work_x[base + 3] = x3;
        work_y[base] = y0;
        work_y[base + 1] = y1;
        work_y[base + 2] = y2;
        work_y[base + 3] = y3;
    }
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2,fma")]
unsafe fn rotate_pairs_avx2(
    work_x: &mut [f64],
    work_y: &mut [f64],
    cos_t: &[f64],
    sin_t: &[f64],
    rounds: usize,
) {
    use std::arch::x86_64::{
        _mm256_fmadd_pd, _mm256_fmsub_pd, _mm256_loadu_pd, _mm256_mul_pd, _mm256_storeu_pd,
    };

    let n = work_x.len();
    let x_ptr = work_x.as_mut_ptr();
    let y_ptr = work_y.as_mut_ptr();
    let c_ptr = cos_t.as_ptr();
    let s_ptr = sin_t.as_ptr();

    for base in (0..n).step_by(8) {
        unsafe {
            let mut x0 = _mm256_loadu_pd(x_ptr.add(base));
            let mut x1 = _mm256_loadu_pd(x_ptr.add(base + 4));
            let mut y0 = _mm256_loadu_pd(y_ptr.add(base));
            let mut y1 = _mm256_loadu_pd(y_ptr.add(base + 4));

            let c0 = _mm256_loadu_pd(c_ptr.add(base));
            let c1 = _mm256_loadu_pd(c_ptr.add(base + 4));
            let s0 = _mm256_loadu_pd(s_ptr.add(base));
            let s1 = _mm256_loadu_pd(s_ptr.add(base + 4));

            for _ in 0..rounds {
                let nx0 = _mm256_fmsub_pd(x0, c0, _mm256_mul_pd(y0, s0));
                let ny0 = _mm256_fmadd_pd(x0, s0, _mm256_mul_pd(y0, c0));
                let nx1 = _mm256_fmsub_pd(x1, c1, _mm256_mul_pd(y1, s1));
                let ny1 = _mm256_fmadd_pd(x1, s1, _mm256_mul_pd(y1, c1));

                x0 = nx0;
                y0 = ny0;
                x1 = nx1;
                y1 = ny1;
            }

            _mm256_storeu_pd(x_ptr.add(base), x0);
            _mm256_storeu_pd(x_ptr.add(base + 4), x1);
            _mm256_storeu_pd(y_ptr.add(base), y0);
            _mm256_storeu_pd(y_ptr.add(base + 4), y1);
        }
    }
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx512f")]
unsafe fn rotate_pairs_avx512(
    work_x: &mut [f64],
    work_y: &mut [f64],
    cos_t: &[f64],
    sin_t: &[f64],
    rounds: usize,
) {
    use std::arch::x86_64::{
        _mm512_fmadd_pd, _mm512_fmsub_pd, _mm512_loadu_pd, _mm512_mul_pd, _mm512_storeu_pd,
    };

    let n = work_x.len();
    let x_ptr = work_x.as_mut_ptr();
    let y_ptr = work_y.as_mut_ptr();
    let c_ptr = cos_t.as_ptr();
    let s_ptr = sin_t.as_ptr();

    for base in (0..n).step_by(32) {
        unsafe {
            let mut x0 = _mm512_loadu_pd(x_ptr.add(base));
            let mut x1 = _mm512_loadu_pd(x_ptr.add(base + 8));
            let mut x2 = _mm512_loadu_pd(x_ptr.add(base + 16));
            let mut x3 = _mm512_loadu_pd(x_ptr.add(base + 24));

            let mut y0 = _mm512_loadu_pd(y_ptr.add(base));
            let mut y1 = _mm512_loadu_pd(y_ptr.add(base + 8));
            let mut y2 = _mm512_loadu_pd(y_ptr.add(base + 16));
            let mut y3 = _mm512_loadu_pd(y_ptr.add(base + 24));

            let c0 = _mm512_loadu_pd(c_ptr.add(base));
            let c1 = _mm512_loadu_pd(c_ptr.add(base + 8));
            let c2 = _mm512_loadu_pd(c_ptr.add(base + 16));
            let c3 = _mm512_loadu_pd(c_ptr.add(base + 24));

            let s0 = _mm512_loadu_pd(s_ptr.add(base));
            let s1 = _mm512_loadu_pd(s_ptr.add(base + 8));
            let s2 = _mm512_loadu_pd(s_ptr.add(base + 16));
            let s3 = _mm512_loadu_pd(s_ptr.add(base + 24));

            for _ in 0..rounds {
                let nx0 = _mm512_fmsub_pd(x0, c0, _mm512_mul_pd(y0, s0));
                let ny0 = _mm512_fmadd_pd(x0, s0, _mm512_mul_pd(y0, c0));
                let nx1 = _mm512_fmsub_pd(x1, c1, _mm512_mul_pd(y1, s1));
                let ny1 = _mm512_fmadd_pd(x1, s1, _mm512_mul_pd(y1, c1));
                let nx2 = _mm512_fmsub_pd(x2, c2, _mm512_mul_pd(y2, s2));
                let ny2 = _mm512_fmadd_pd(x2, s2, _mm512_mul_pd(y2, c2));
                let nx3 = _mm512_fmsub_pd(x3, c3, _mm512_mul_pd(y3, s3));
                let ny3 = _mm512_fmadd_pd(x3, s3, _mm512_mul_pd(y3, c3));

                x0 = nx0;
                y0 = ny0;
                x1 = nx1;
                y1 = ny1;
                x2 = nx2;
                y2 = ny2;
                x3 = nx3;
                y3 = ny3;
            }

            _mm512_storeu_pd(x_ptr.add(base), x0);
            _mm512_storeu_pd(x_ptr.add(base + 8), x1);
            _mm512_storeu_pd(x_ptr.add(base + 16), x2);
            _mm512_storeu_pd(x_ptr.add(base + 24), x3);

            _mm512_storeu_pd(y_ptr.add(base), y0);
            _mm512_storeu_pd(y_ptr.add(base + 8), y1);
            _mm512_storeu_pd(y_ptr.add(base + 16), y2);
            _mm512_storeu_pd(y_ptr.add(base + 24), y3);
        }
    }
}

#[inline]
fn max_or_non_finite(a: f64, b: f64) -> f64 {
    if !a.is_finite() || !b.is_finite() {
        f64::NAN
    } else {
        a.max(b)
    }
}

#[inline]
fn splitmix64(mut x: u64) -> u64 {
    x = x.wrapping_add(0x9E37_79B9_7F4A_7C15);
    let mut z = x;
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}

#[inline]
fn unit_f64(bits: u64) -> f64 {
    ((bits >> 11) as f64) * (1.0 / ((1_u64 << 53) as f64))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::simd::supported_isas;

    #[test]
    fn thread_tiers_cover_boundary_counts_strictly_increasing() {
        assert_eq!(build_thread_tiers(0), vec![1]);
        assert_eq!(build_thread_tiers(1), vec![1]);
        assert_eq!(build_thread_tiers(4), vec![1, 2, 4]);
        assert_eq!(build_thread_tiers(6), vec![1, 2, 4, 6]);
        assert_eq!(build_thread_tiers(8), vec![1, 2, 4, 8]);
        assert_eq!(build_thread_tiers(12), vec![1, 2, 4, 8, 12]);
        assert_eq!(build_thread_tiers(16), vec![1, 2, 4, 8, 16]);
        assert_eq!(build_thread_tiers(32), vec![1, 2, 4, 8, 16, 32]);
    }

    #[test]
    fn scaling_metrics_compute_mp_ratio_cross_ccd_and_smt_efficiency() {
        let tiers_32 = vec![
            (1, 100.0),
            (2, 196.0),
            (4, 384.0),
            (8, 720.0),
            (16, 1368.0),
            (32, 1504.8),
        ];
        let m32 = compute_scaling_metrics(&tiers_32, 1e-13);
        assert!((m32["single_thread_gflops"] - 100.0).abs() < 1e-9);
        assert!((m32["max_thread_gflops"] - 1504.8).abs() < 1e-9);
        assert!((m32["mp_ratio"] - 15.048).abs() < 1e-9);
        assert!((m32["linear_scaling_efficiency_pct"] - (15.048 / 32.0 * 100.0)).abs() < 1e-9);
        assert!((m32["cross_ccd_8t_to_16t_pct"] - 95.0).abs() < 1e-9);
        assert!((m32["smt_16t_to_max_pct"] - 110.0).abs() < 1e-9);
        assert!((m32["residual_rel_err"] - 1e-13).abs() < 1e-24);

        // 8-thread CPU has neither cross-CCD 8T->16T nor SMT >16T metric.
        let tiers_8 = vec![(1, 100.0), (2, 195.0), (4, 380.0), (8, 720.0)];
        let m8 = compute_scaling_metrics(&tiers_8, 2e-13);
        assert!((m8["mp_ratio"] - 7.2).abs() < 1e-9);
        assert!((m8["linear_scaling_efficiency_pct"] - 90.0).abs() < 1e-9);
        assert!(!m8.contains_key("cross_ccd_8t_to_16t_pct"));
        assert!(!m8.contains_key("smt_16t_to_max_pct"));

        // 16-thread CPU has cross-CCD 8T->16T but no SMT >16T metric.
        let tiers_16 = vec![(1, 100.0), (2, 195.0), (4, 380.0), (8, 720.0), (16, 1368.0)];
        let m16 = compute_scaling_metrics(&tiers_16, 2e-13);
        assert!((m16["cross_ccd_8t_to_16t_pct"] - 95.0).abs() < 1e-9);
        assert!(!m16.contains_key("smt_16t_to_max_pct"));
    }

    #[test]
    fn cross_isa_rotation_equivalence_and_corruption_detection() {
        let plan = RotationPlan::new(BLOCK_PAIRS, ROTATION_ROUNDS);
        let mut scalar_x = plan.init_x.clone();
        let mut scalar_y = plan.init_y.clone();
        rotate_pairs_dispatch(
            &mut scalar_x,
            &mut scalar_y,
            &plan.cos_t,
            &plan.sin_t,
            plan.rounds,
            SimdIsa::Scalar,
        );
        let scalar_err = verify_rotated_pairs(&plan, &scalar_x, &scalar_y, 1.0);
        assert!(
            scalar_err < SCALING_RESIDUAL_LIMIT,
            "scalar rotation error too high: {scalar_err:e}"
        );

        for isa in supported_isas() {
            if isa == SimdIsa::Scalar {
                continue;
            }
            let mut simd_x = plan.init_x.clone();
            let mut simd_y = plan.init_y.clone();
            rotate_pairs_dispatch(
                &mut simd_x,
                &mut simd_y,
                &plan.cos_t,
                &plan.sin_t,
                plan.rounds,
                isa,
            );
            let simd_err = verify_rotated_pairs(&plan, &simd_x, &simd_y, 1.0);
            assert!(
                simd_err < SCALING_RESIDUAL_LIMIT,
                "{} rotation error too high: {simd_err:e}",
                isa.as_str()
            );

            let max_diff = scalar_x
                .iter()
                .zip(simd_x.iter())
                .chain(scalar_y.iter().zip(simd_y.iter()))
                .map(|(&a, &b)| (a - b).abs())
                .fold(0.0_f64, f64::max);
            assert!(
                max_diff < 1e-12,
                "scalar vs {} max diff = {max_diff:e}",
                isa.as_str()
            );
        }

        // Inject a small arithmetic corruption and NaN to verify detection.
        let mut bad_x = scalar_x.clone();
        bad_x[17] += 1e-9;
        assert!(verify_rotated_pairs(&plan, &bad_x, &scalar_y, 1.0) >= SCALING_RESIDUAL_LIMIT);

        let mut nan_y = scalar_y;
        nan_y[5] = f64::NAN;
        assert!(verify_rotated_pairs(&plan, &scalar_x, &nan_y, 1.0).is_nan());
    }

    #[test]
    fn workload_quick_execution_produces_verified_series_and_metrics() {
        let cfg = RunConfig {
            iterations: 2,
            quick: true,
            cooldown_ms: 0,
            threads_override: Some(6),
            ..RunConfig::default()
        };
        let res = crate::execute_workload(&CpuThreadScalingWorkload, &cfg);
        assert!(matches!(
            res.verification,
            caliper_core::VerificationStatus::Passed { .. }
        ));
        assert_eq!(res.series_points.len(), 4);
        assert_eq!(
            res.series_points
                .iter()
                .map(|p| p.x_label.as_str())
                .collect::<Vec<_>>(),
            vec!["1T", "2T", "4T", "6T"]
        );
        assert!(res.attributes.contains_key("simd_isa"));
        assert!(res.extra_metrics["single_thread_gflops"] > 0.0);
        assert!(res.extra_metrics["max_thread_gflops"] > 0.0);
        assert!(res.extra_metrics["mp_ratio"] > 0.0);
        assert!(res.extra_metrics["residual_rel_err"] < SCALING_RESIDUAL_LIMIT);
    }
}
