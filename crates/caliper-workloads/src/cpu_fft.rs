use crate::simd::{SimdIsa, detect_best_isa};
use crate::{IterationMeasurement, RunConfig, Workload};
use caliper_core::{MetricUnit, ScoreDirection, Subsystem};
use std::collections::BTreeMap;
use std::f64::consts::TAU;
use std::hint::black_box;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::thread;
use std::time::Instant;

const FFT_RESIDUAL_LIMIT: f64 = 1e-11;
const BLOCK_ROUND_TRIPS: usize = 16;

/// Multi-threaded FP64 complex Radix-2 Cooley-Tukey FFT benchmark with AVX-512 / AVX2+FMA / Scalar
/// butterfly dispatch and dual Parseval + IFFT round-trip numerical self-verification.
pub struct Fp64FftMtWorkload;

impl Workload for Fp64FftMtWorkload {
    fn id(&self) -> &'static str {
        "cpu.fft_fp64_mt.v1"
    }

    fn display_name(&self) -> &'static str {
        "CPU Multi-Core FP64 FFT (SIMD Verified)"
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
        let threads = config.threads_override.unwrap_or_else(|| {
            thread::available_parallelism()
                .map(|n| n.get())
                .unwrap_or(4)
        });
        let n: usize = if config.quick { 16_384 } else { 65_536 };
        let total_blocks: usize = if config.quick { 4 } else { 640 };
        let total_round_trips = total_blocks * BLOCK_ROUND_TRIPS;
        let workers = threads.clamp(1, total_blocks);

        let plan = FftPlan::new(n);
        let mut states: Vec<WorkerFftState> = (0..workers)
            .map(|t| WorkerFftState::new(n, t as u64))
            .collect();
        let next_block = AtomicUsize::new(0);

        let start = Instant::now();
        if workers == 1 {
            execute_worker_fft(&plan, &mut states[0], &next_block, total_blocks, isa);
        } else {
            let plan_ref = &plan;
            let next_ref = &next_block;
            thread::scope(|s| {
                for state in &mut states {
                    s.spawn(move || {
                        execute_worker_fft(plan_ref, state, next_ref, total_blocks, isa);
                    });
                }
            });
        }
        let elapsed_s = start.elapsed().as_secs_f64().max(1e-9);

        let mut worst_parseval = 0.0_f64;
        let mut worst_ifft = 0.0_f64;
        for st in &states {
            worst_parseval = max_or_non_finite(worst_parseval, st.worst_parseval_err);
            worst_ifft = max_or_non_finite(worst_ifft, st.worst_ifft_err);
            black_box(st.work_re[0]);
        }

        // Each round-trip executes 1 forward FFT + 1 inverse IFFT = 2 * 5 * N * log2(N) FLOPs.
        let flops_per_transform = 5.0 * (n as f64) * (plan.log2_n as f64);
        let total_flops = flops_per_transform * 2.0 * (total_round_trips as f64);
        let gflops = (total_flops / elapsed_s) / 1e9;

        let check = FftVerification::from_errors(worst_parseval, worst_ifft);

        let mut attributes = BTreeMap::new();
        attributes.insert("simd_isa".into(), isa.as_str().into());
        let mut extra_metrics = BTreeMap::new();
        extra_metrics.insert("ifft_max_rel_err".into(), check.ifft_max_rel_err);
        extra_metrics.insert("parseval_rel_err".into(), check.parseval_rel_err);

        IterationMeasurement {
            checksum: Some(format!(
                "ifft={:.2e}, parseval={:.2e}, isa={}",
                check.ifft_max_rel_err,
                check.parseval_rel_err,
                isa.as_str()
            )),
            verification_ok: check.passed,
            expected_checksum: Some(format!(
                "ifft<{FFT_RESIDUAL_LIMIT:.0e}, parseval<{FFT_RESIDUAL_LIMIT:.0e}"
            )),
            attributes,
            extra_metrics,
            ..IterationMeasurement::new(gflops)
        }
    }
}

struct WorkerFftState {
    orig_re: Vec<f64>,
    orig_im: Vec<f64>,
    work_re: Vec<f64>,
    work_im: Vec<f64>,
    input_energy: f64,
    input_max_mag: f64,
    worst_parseval_err: f64,
    worst_ifft_err: f64,
}

impl WorkerFftState {
    fn new(n: usize, seed_id: u64) -> Self {
        let (orig_re, orig_im) = generate_deterministic_signal(n, seed_id);
        let input_energy = signal_energy(&orig_re, &orig_im);
        let input_max_mag = signal_max_magnitude(&orig_re, &orig_im).max(1.0);
        let work_re = orig_re.clone();
        let work_im = orig_im.clone();
        Self {
            orig_re,
            orig_im,
            work_re,
            work_im,
            input_energy,
            input_max_mag,
            worst_parseval_err: 0.0,
            worst_ifft_err: 0.0,
        }
    }
}

fn execute_worker_fft(
    plan: &FftPlan,
    state: &mut WorkerFftState,
    next_block: &AtomicUsize,
    total_blocks: usize,
    isa: SimdIsa,
) {
    while next_block.fetch_add(1, Ordering::Relaxed) < total_blocks {
        state.work_re.copy_from_slice(&state.orig_re);
        state.work_im.copy_from_slice(&state.orig_im);

        for _ in 0..BLOCK_ROUND_TRIPS.saturating_sub(1) {
            fft_in_place(plan, &mut state.work_re, &mut state.work_im, false, isa);
            fft_in_place(plan, &mut state.work_re, &mut state.work_im, true, isa);
        }

        // Final forward + inverse pair in this block undergoes both Parseval and IFFT checks.
        fft_in_place(plan, &mut state.work_re, &mut state.work_im, false, isa);
        let parseval_err =
            compute_parseval_rel_err(&state.work_re, &state.work_im, state.input_energy);

        fft_in_place(plan, &mut state.work_re, &mut state.work_im, true, isa);
        let ifft_err = compute_ifft_max_rel_err(
            &state.orig_re,
            &state.orig_im,
            &state.work_re,
            &state.work_im,
            state.input_max_mag,
        );

        state.worst_parseval_err = max_or_non_finite(state.worst_parseval_err, parseval_err);
        state.worst_ifft_err = max_or_non_finite(state.worst_ifft_err, ifft_err);
    }
}

/// Precomputed bit-reversal and per-stage contiguous twiddle tables for power-of-two Radix-2 FFT.
#[derive(Debug, Clone)]
pub(crate) struct FftPlan {
    pub(crate) n: usize,
    pub(crate) log2_n: u32,
    bit_rev: Vec<usize>,
    stage_offsets: Vec<usize>,
    tw_re: Vec<f64>,
    tw_im_fwd: Vec<f64>,
    tw_im_inv: Vec<f64>,
}

impl FftPlan {
    pub(crate) fn new(n: usize) -> Self {
        assert!(
            n >= 2 && n.is_power_of_two(),
            "FFT length must be a power of two >= 2"
        );
        let log2_n = n.trailing_zeros();

        let mut bit_rev = vec![0usize; n];
        for (i, slot) in bit_rev.iter_mut().enumerate() {
            *slot = i.reverse_bits() >> (usize::BITS - log2_n);
        }

        let mut stage_offsets = Vec::with_capacity(log2_n as usize);
        let mut tw_re = Vec::with_capacity(n - 1);
        let mut tw_im_fwd = Vec::with_capacity(n - 1);
        let mut tw_im_inv = Vec::with_capacity(n - 1);

        for stage in 0..log2_n {
            let half = 1usize << stage;
            let len = half << 1;
            stage_offsets.push(tw_re.len());
            let step = -TAU / (len as f64);
            for j in 0..half {
                let angle = step * (j as f64);
                let (sin_v, cos_v) = angle.sin_cos();
                tw_re.push(cos_v);
                tw_im_fwd.push(sin_v);
                tw_im_inv.push(-sin_v);
            }
        }

        Self {
            n,
            log2_n,
            bit_rev,
            stage_offsets,
            tw_re,
            tw_im_fwd,
            tw_im_inv,
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct FftVerification {
    pub(crate) parseval_rel_err: f64,
    pub(crate) ifft_max_rel_err: f64,
    pub(crate) passed: bool,
}

impl FftVerification {
    pub(crate) fn from_errors(parseval_rel_err: f64, ifft_max_rel_err: f64) -> Self {
        let passed = parseval_rel_err.is_finite()
            && ifft_max_rel_err.is_finite()
            && parseval_rel_err < FFT_RESIDUAL_LIMIT
            && ifft_max_rel_err < FFT_RESIDUAL_LIMIT;
        Self {
            parseval_rel_err,
            ifft_max_rel_err,
            passed,
        }
    }
}

/// Evaluates dual Parseval energy conservation and IFFT reconstruction residual checks.
#[cfg(test)]
pub(crate) fn verify_fft_roundtrip(
    orig_re: &[f64],
    orig_im: &[f64],
    freq_re: &[f64],
    freq_im: &[f64],
    recon_re: &[f64],
    recon_im: &[f64],
) -> FftVerification {
    let input_energy = signal_energy(orig_re, orig_im);
    let input_max_mag = signal_max_magnitude(orig_re, orig_im).max(1.0);
    let parseval_rel_err = compute_parseval_rel_err(freq_re, freq_im, input_energy);
    let ifft_max_rel_err =
        compute_ifft_max_rel_err(orig_re, orig_im, recon_re, recon_im, input_max_mag);
    FftVerification::from_errors(parseval_rel_err, ifft_max_rel_err)
}

/// Safe public-within-crate in-place Radix-2 FFT/IFFT with explicit SIMD ISA dispatch.
pub(crate) fn fft_in_place(
    plan: &FftPlan,
    re: &mut [f64],
    im: &mut [f64],
    inverse: bool,
    requested_isa: SimdIsa,
) {
    let n = plan.n;
    assert_eq!(re.len(), n, "real slice length must match FFT plan");
    assert_eq!(im.len(), n, "imag slice length must match FFT plan");
    let isa = requested_isa.resolve_supported();

    for (i, &j) in plan.bit_rev.iter().enumerate() {
        if i < j {
            re.swap(i, j);
            im.swap(i, j);
        }
    }

    // Stage 0 (half = 1, W = 1 + 0i): pure add/sub butterfly.
    butterfly_stage_radix2_unit(re, im);

    if n >= 4 {
        // Stage 1 (half = 2, W0 = 1, W1 = +-i): multiply-free butterfly.
        butterfly_stage_half2(re, im, inverse);
    }

    let tw_im = if inverse {
        &plan.tw_im_inv
    } else {
        &plan.tw_im_fwd
    };

    for stage in 2..plan.log2_n as usize {
        let half = 1usize << stage;
        let off = plan.stage_offsets[stage];
        let wr = &plan.tw_re[off..off + half];
        let wi = &tw_im[off..off + half];
        dispatch_butterfly_stage(re, im, wr, wi, half, isa);
    }

    if inverse {
        let inv_n = 1.0 / (n as f64);
        for x in re.iter_mut() {
            *x *= inv_n;
        }
        for y in im.iter_mut() {
            *y *= inv_n;
        }
    }
}

fn butterfly_stage_radix2_unit(re: &mut [f64], im: &mut [f64]) {
    let n = re.len();
    for i in (0..n).step_by(2) {
        let u_r = re[i];
        let v_r = re[i + 1];
        re[i] = u_r + v_r;
        re[i + 1] = u_r - v_r;

        let u_i = im[i];
        let v_i = im[i + 1];
        im[i] = u_i + v_i;
        im[i + 1] = u_i - v_i;
    }
}

fn butterfly_stage_half2(re: &mut [f64], im: &mut [f64], inverse: bool) {
    let n = re.len();
    let sign = if inverse { 1.0 } else { -1.0 };
    for i in (0..n).step_by(4) {
        // j = 0: W = (1, 0)
        let u0_r = re[i];
        let u0_i = im[i];
        let v0_r = re[i + 2];
        let v0_i = im[i + 2];
        re[i] = u0_r + v0_r;
        im[i] = u0_i + v0_i;
        re[i + 2] = u0_r - v0_r;
        im[i + 2] = u0_i - v0_i;

        // j = 1: W = (0, sign) => v * W = (-sign * v_im, sign * v_re)
        let u1_r = re[i + 1];
        let u1_i = im[i + 1];
        let v1_r = re[i + 3];
        let v1_i = im[i + 3];
        let t_r = -sign * v1_i;
        let t_i = sign * v1_r;
        re[i + 1] = u1_r + t_r;
        im[i + 1] = u1_i + t_i;
        re[i + 3] = u1_r - t_r;
        im[i + 3] = u1_i - t_i;
    }
}

fn dispatch_butterfly_stage(
    re: &mut [f64],
    im: &mut [f64],
    wr: &[f64],
    wi: &[f64],
    half: usize,
    isa: SimdIsa,
) {
    assert_eq!(re.len(), im.len());
    assert_eq!(wr.len(), half);
    assert_eq!(wi.len(), half);
    assert!(half >= 4 && re.len().is_multiple_of(half * 2));

    match isa {
        #[cfg(target_arch = "x86_64")]
        SimdIsa::Avx512f if half >= 8 => {
            assert!(SimdIsa::Avx512f.is_supported());
            assert!(half.is_multiple_of(8));
            // SAFETY: CPU feature `avx512f` and exact slice/alignment lengths were asserted above.
            unsafe { butterfly_stage_avx512(re, im, wr, wi, half) };
        }
        #[cfg(target_arch = "x86_64")]
        SimdIsa::Avx512f if SimdIsa::Avx2Fma.is_supported() => {
            assert!(half.is_multiple_of(4));
            // SAFETY: CPU features `avx2` + `fma` and exact slice lengths were asserted above.
            unsafe { butterfly_stage_avx2(re, im, wr, wi, half) };
        }
        #[cfg(target_arch = "x86_64")]
        SimdIsa::Avx2Fma => {
            assert!(SimdIsa::Avx2Fma.is_supported());
            assert!(half.is_multiple_of(4));
            // SAFETY: CPU features `avx2` + `fma` and exact slice lengths were asserted above.
            unsafe { butterfly_stage_avx2(re, im, wr, wi, half) };
        }
        _ => butterfly_stage_scalar(re, im, wr, wi, half),
    }
}

fn butterfly_stage_scalar(re: &mut [f64], im: &mut [f64], wr: &[f64], wi: &[f64], half: usize) {
    let len = half * 2;
    let n = re.len();
    for start in (0..n).step_by(len) {
        let (re_head, re_tail) = re[start..start + len].split_at_mut(half);
        let (im_head, im_tail) = im[start..start + len].split_at_mut(half);
        for j in 0..half {
            let vr = re_tail[j];
            let vi = im_tail[j];
            let w_r = wr[j];
            let w_i = wi[j];
            let tr = vr * w_r - vi * w_i;
            let ti = vr * w_i + vi * w_r;
            let ur = re_head[j];
            let ui = im_head[j];
            re_head[j] = ur + tr;
            im_head[j] = ui + ti;
            re_tail[j] = ur - tr;
            im_tail[j] = ui - ti;
        }
    }
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2,fma")]
unsafe fn butterfly_stage_avx2(
    re: &mut [f64],
    im: &mut [f64],
    wr: &[f64],
    wi: &[f64],
    half: usize,
) {
    use std::arch::x86_64::{
        _mm256_add_pd, _mm256_fmadd_pd, _mm256_fmsub_pd, _mm256_loadu_pd, _mm256_mul_pd,
        _mm256_storeu_pd, _mm256_sub_pd,
    };

    let len = half * 2;
    let n = re.len();
    let re_ptr = re.as_mut_ptr();
    let im_ptr = im.as_mut_ptr();
    let wr_ptr = wr.as_ptr();
    let wi_ptr = wi.as_ptr();

    for start in (0..n).step_by(len) {
        for j in (0..half).step_by(4) {
            unsafe {
                let u_idx = start + j;
                let v_idx = u_idx + half;

                let ur = _mm256_loadu_pd(re_ptr.add(u_idx));
                let ui = _mm256_loadu_pd(im_ptr.add(u_idx));
                let vr = _mm256_loadu_pd(re_ptr.add(v_idx));
                let vi = _mm256_loadu_pd(im_ptr.add(v_idx));
                let w_r = _mm256_loadu_pd(wr_ptr.add(j));
                let w_i = _mm256_loadu_pd(wi_ptr.add(j));

                let tr = _mm256_fmsub_pd(vr, w_r, _mm256_mul_pd(vi, w_i));
                let ti = _mm256_fmadd_pd(vr, w_i, _mm256_mul_pd(vi, w_r));

                _mm256_storeu_pd(re_ptr.add(u_idx), _mm256_add_pd(ur, tr));
                _mm256_storeu_pd(im_ptr.add(u_idx), _mm256_add_pd(ui, ti));
                _mm256_storeu_pd(re_ptr.add(v_idx), _mm256_sub_pd(ur, tr));
                _mm256_storeu_pd(im_ptr.add(v_idx), _mm256_sub_pd(ui, ti));
            }
        }
    }
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx512f")]
unsafe fn butterfly_stage_avx512(
    re: &mut [f64],
    im: &mut [f64],
    wr: &[f64],
    wi: &[f64],
    half: usize,
) {
    use std::arch::x86_64::{
        _mm512_add_pd, _mm512_fmadd_pd, _mm512_fmsub_pd, _mm512_loadu_pd, _mm512_mul_pd,
        _mm512_storeu_pd, _mm512_sub_pd,
    };

    let len = half * 2;
    let n = re.len();
    let re_ptr = re.as_mut_ptr();
    let im_ptr = im.as_mut_ptr();
    let wr_ptr = wr.as_ptr();
    let wi_ptr = wi.as_ptr();

    for start in (0..n).step_by(len) {
        for j in (0..half).step_by(8) {
            unsafe {
                let u_idx = start + j;
                let v_idx = u_idx + half;

                let ur = _mm512_loadu_pd(re_ptr.add(u_idx));
                let ui = _mm512_loadu_pd(im_ptr.add(u_idx));
                let vr = _mm512_loadu_pd(re_ptr.add(v_idx));
                let vi = _mm512_loadu_pd(im_ptr.add(v_idx));
                let w_r = _mm512_loadu_pd(wr_ptr.add(j));
                let w_i = _mm512_loadu_pd(wi_ptr.add(j));

                let tr = _mm512_fmsub_pd(vr, w_r, _mm512_mul_pd(vi, w_i));
                let ti = _mm512_fmadd_pd(vr, w_i, _mm512_mul_pd(vi, w_r));

                _mm512_storeu_pd(re_ptr.add(u_idx), _mm512_add_pd(ur, tr));
                _mm512_storeu_pd(im_ptr.add(u_idx), _mm512_add_pd(ui, ti));
                _mm512_storeu_pd(re_ptr.add(v_idx), _mm512_sub_pd(ur, tr));
                _mm512_storeu_pd(im_ptr.add(v_idx), _mm512_sub_pd(ui, ti));
            }
        }
    }
}

fn generate_deterministic_signal(n: usize, seed_id: u64) -> (Vec<f64>, Vec<f64>) {
    let mut re = vec![0.0_f64; n];
    let mut im = vec![0.0_f64; n];
    let mut rng = 0x9E37_79B9_7F4A_7C15_u64 ^ seed_id.wrapping_mul(0xD1B5_4A32_D192_ED03);
    let freq_a = ((seed_id as usize % 7) + 3) as f64;
    let freq_b = ((seed_id as usize % 13) + 19) as f64;
    let inv_n = 1.0 / (n as f64);

    for i in 0..n {
        let t = (i as f64) * inv_n;
        rng = splitmix64(rng);
        let noise_r = signed_unit_f64(rng) * 0.35;
        rng = splitmix64(rng);
        let noise_i = signed_unit_f64(rng) * 0.35;
        re[i] = (TAU * freq_a * t).cos() + 0.5 * (TAU * freq_b * t).sin() + noise_r;
        im[i] = 0.75 * (TAU * freq_a * t).sin() - 0.25 * (TAU * freq_b * t).cos() + noise_i;
    }
    (re, im)
}

fn signal_energy(re: &[f64], im: &[f64]) -> f64 {
    re.iter().zip(im.iter()).map(|(&r, &i)| r * r + i * i).sum()
}

fn signal_max_magnitude(re: &[f64], im: &[f64]) -> f64 {
    re.iter()
        .zip(im.iter())
        .map(|(&r, &i)| r.hypot(i))
        .fold(0.0_f64, f64::max)
}

fn compute_parseval_rel_err(freq_re: &[f64], freq_im: &[f64], input_energy: f64) -> f64 {
    let n = freq_re.len() as f64;
    let mut freq_energy = 0.0_f64;
    for (&r, &i) in freq_re.iter().zip(freq_im.iter()) {
        if !r.is_finite() || !i.is_finite() {
            return f64::NAN;
        }
        freq_energy += r * r + i * i;
    }
    ((freq_energy / n) - input_energy).abs() / input_energy.abs().max(1.0)
}

fn compute_ifft_max_rel_err(
    orig_re: &[f64],
    orig_im: &[f64],
    recon_re: &[f64],
    recon_im: &[f64],
    input_max_mag: f64,
) -> f64 {
    let scale = input_max_mag.max(1.0);
    let mut max_err = 0.0_f64;
    for idx in 0..orig_re.len() {
        let rr = recon_re[idx];
        let ri = recon_im[idx];
        if !rr.is_finite() || !ri.is_finite() {
            return f64::NAN;
        }
        let err = (rr - orig_re[idx]).hypot(ri - orig_im[idx]) / scale;
        if err > max_err {
            max_err = err;
        }
    }
    max_err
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
fn signed_unit_f64(bits: u64) -> f64 {
    (((bits >> 11) as f64) * (2.0 / ((1_u64 << 53) as f64))) - 1.0
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::simd::supported_isas;

    #[test]
    fn cross_isa_fft_equivalence_matches_within_1e_12() {
        let n = 4096;
        let plan = FftPlan::new(n);
        let (orig_re, orig_im) = generate_deterministic_signal(n, 42);

        let mut scalar_re = orig_re.clone();
        let mut scalar_im = orig_im.clone();
        fft_in_place(
            &plan,
            &mut scalar_re,
            &mut scalar_im,
            false,
            SimdIsa::Scalar,
        );

        let mut scalar_back_re = scalar_re.clone();
        let mut scalar_back_im = scalar_im.clone();
        fft_in_place(
            &plan,
            &mut scalar_back_re,
            &mut scalar_back_im,
            true,
            SimdIsa::Scalar,
        );
        let scalar_check = verify_fft_roundtrip(
            &orig_re,
            &orig_im,
            &scalar_re,
            &scalar_im,
            &scalar_back_re,
            &scalar_back_im,
        );
        assert!(scalar_check.passed);

        let freq_scale = signal_max_magnitude(&scalar_re, &scalar_im).max(1.0);
        for isa in supported_isas() {
            if isa == SimdIsa::Scalar {
                continue;
            }
            let mut simd_re = orig_re.clone();
            let mut simd_im = orig_im.clone();
            fft_in_place(&plan, &mut simd_re, &mut simd_im, false, isa);

            let max_fwd_diff = scalar_re
                .iter()
                .zip(scalar_im.iter())
                .zip(simd_re.iter().zip(simd_im.iter()))
                .map(|((&sr, &si), (&vr, &vi))| (sr - vr).hypot(si - vi) / freq_scale)
                .fold(0.0_f64, f64::max);
            assert!(
                max_fwd_diff < 1e-12,
                "FFT scalar vs {} forward max rel diff = {max_fwd_diff:e}",
                isa.as_str()
            );

            let mut recon_re = simd_re.clone();
            let mut recon_im = simd_im.clone();
            fft_in_place(&plan, &mut recon_re, &mut recon_im, true, isa);
            let check =
                verify_fft_roundtrip(&orig_re, &orig_im, &simd_re, &simd_im, &recon_re, &recon_im);
            assert!(
                check.passed,
                "{} FFT roundtrip failed: parseval={:e}, ifft={:e}",
                isa.as_str(),
                check.parseval_rel_err,
                check.ifft_max_rel_err
            );
        }
    }

    #[test]
    fn analytical_spectrum_matches_unit_impulse_and_pure_sinusoid() {
        let n = 1024;
        let plan = FftPlan::new(n);
        let isa = detect_best_isa();

        // 1) Unit impulse delta[0] = 1 => flat spectrum X[k] = 1 + 0i for all k.
        let mut imp_re = vec![0.0_f64; n];
        let mut imp_im = vec![0.0_f64; n];
        imp_re[0] = 1.0;
        fft_in_place(&plan, &mut imp_re, &mut imp_im, false, isa);
        for k in 0..n {
            assert!(
                (imp_re[k] - 1.0).abs() < 1e-12,
                "impulse re[{k}] = {}",
                imp_re[k]
            );
            assert!(imp_im[k].abs() < 1e-12, "impulse im[{k}] = {}", imp_im[k]);
        }

        // 2) Pure real cosine cos(2*pi*k0*i/N) with amplitude A => peaks of A*N/2 at k0 and N-k0.
        let k0 = 37usize;
        let amp = 2.5_f64;
        let mut sin_re = vec![0.0_f64; n];
        let mut sin_im = vec![0.0_f64; n];
        for (i, slot) in sin_re.iter_mut().enumerate() {
            *slot = amp * (TAU * (k0 as f64) * (i as f64) / (n as f64)).cos();
        }
        fft_in_place(&plan, &mut sin_re, &mut sin_im, false, isa);

        let expected_peak = amp * (n as f64) * 0.5;
        let (peak_bin, peak_mag) = sin_re
            .iter()
            .zip(sin_im.iter())
            .take(n / 2)
            .enumerate()
            .map(|(k, (&r, &i))| (k, r.hypot(i)))
            .max_by(|a, b| a.1.total_cmp(&b.1))
            .unwrap();
        assert_eq!(peak_bin, k0);
        assert!((peak_mag - expected_peak).abs() / expected_peak < 1e-12);
        assert!(
            (sin_re[n - k0].hypot(sin_im[n - k0]) - expected_peak).abs() / expected_peak < 1e-12
        );
        for k in 0..n {
            if k != k0 && k != n - k0 {
                assert!(
                    sin_re[k].hypot(sin_im[k]) < 1e-10,
                    "unexpected leakage at bin {k}"
                );
            }
        }
    }

    #[test]
    fn perturbed_fft_output_triggers_verification_failure() {
        let n = 1024;
        let plan = FftPlan::new(n);
        let isa = detect_best_isa();
        let (orig_re, orig_im) = generate_deterministic_signal(n, 7);

        let mut freq_re = orig_re.clone();
        let mut freq_im = orig_im.clone();
        fft_in_place(&plan, &mut freq_re, &mut freq_im, false, isa);

        let mut recon_re = freq_re.clone();
        let mut recon_im = freq_im.clone();
        fft_in_place(&plan, &mut recon_re, &mut recon_im, true, isa);
        assert!(
            verify_fft_roundtrip(&orig_re, &orig_im, &freq_re, &freq_im, &recon_re, &recon_im)
                .passed
        );

        // Perturb reconstructed signal slightly above 1e-11 threshold.
        let mut bad_recon = recon_re.clone();
        bad_recon[123] += 1e-9;
        let check_ifft = verify_fft_roundtrip(
            &orig_re, &orig_im, &freq_re, &freq_im, &bad_recon, &recon_im,
        );
        assert!(!check_ifft.passed);

        // Perturb frequency energy to violate Parseval's theorem.
        let mut bad_freq = freq_re;
        bad_freq[10] += 1e-3;
        let check_parseval = verify_fft_roundtrip(
            &orig_re, &orig_im, &bad_freq, &freq_im, &recon_re, &recon_im,
        );
        assert!(!check_parseval.passed);
    }
}
