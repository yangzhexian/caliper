use crate::simd::{SimdIsa, detect_best_isa};
use crate::{IterationMeasurement, RunConfig, Workload};
use caliper_core::{MetricUnit, ScoreDirection, Subsystem};
use std::collections::BTreeMap;
use std::hint::black_box;
use std::thread;
use std::time::Instant;

const MC: usize = 64;
const KC: usize = 128;
const NC: usize = 128;
const GEMM_RESIDUAL_LIMIT: f64 = 1e-12;

/// Multi-threaded SIMD FP64 GEMM (`C = A * B`) with runtime AVX-512 / AVX2+FMA / Scalar dispatch
/// and Freivalds + spot-check residual verification.
pub struct Fp64GemmSimdWorkload;

impl Workload for Fp64GemmSimdWorkload {
    fn id(&self) -> &'static str {
        "cpu.fp64_gemm_mt.v2"
    }

    fn display_name(&self) -> &'static str {
        "CPU Multi-Core FP64 GEMM (SIMD Verified)"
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
        let n: usize = if config.quick { 512 } else { 1024 };
        let repeats: usize = if config.quick { 4 } else { 320 };

        let problem = GemmProblem::deterministic(n);
        let mut c = vec![0.0_f64; n * n];

        let start = Instant::now();
        gemm_parallel_repeated(
            black_box(&problem.a),
            black_box(&problem.b),
            &mut c,
            n,
            threads,
            repeats,
            isa,
        );
        let elapsed_s = start.elapsed().as_secs_f64().max(1e-9);
        black_box(c[0]);

        let flops = 2.0 * (n as f64).powi(3) * (repeats as f64);
        let gflops = (flops / elapsed_s) / 1e9;
        let check = verify_gemm_result(&problem, &c);

        let mut attributes = BTreeMap::new();
        attributes.insert("simd_isa".into(), isa.as_str().into());
        let mut extra_metrics = BTreeMap::new();
        extra_metrics.insert("residual_rel_err".into(), check.residual_rel_err);

        IterationMeasurement {
            checksum: Some(format!(
                "wsum={:.4} (rel_err={:.2e}, isa={})",
                check.actual_weighted_sum,
                check.residual_rel_err,
                isa.as_str()
            )),
            verification_ok: check.passed,
            expected_checksum: Some(format!(
                "wsum={:.4} (rel_err<{GEMM_RESIDUAL_LIMIT:.0e})",
                check.expected_weighted_sum
            )),
            attributes,
            extra_metrics,
            ..IterationMeasurement::new(gflops)
        }
    }
}

#[derive(Debug, Clone)]
pub(crate) struct GemmProblem {
    pub(crate) n: usize,
    pub(crate) a: Vec<f64>,
    pub(crate) b: Vec<f64>,
    pub(crate) weight_r: Vec<f64>,
    pub(crate) expected_cr: Vec<f64>,
    pub(crate) expected_weighted_sum: f64,
}

impl GemmProblem {
    pub(crate) fn deterministic(n: usize) -> Self {
        let mut a = vec![0.0_f64; n * n];
        let mut b = vec![0.0_f64; n * n];
        let mut weight_r = vec![0.0_f64; n];

        let mut rng_a = 0x243F_6A88_85A3_08D3_u64 ^ (n as u64);
        let mut rng_b = 0x1319_8A2E_0370_7344_u64 ^ ((n as u64).wrapping_mul(31));
        let mut rng_r = 0xA409_3822_299F_31D0_u64 ^ ((n as u64).wrapping_mul(131));

        for val in &mut a {
            rng_a = splitmix64(rng_a);
            *val = 0.25 + unit_f64(rng_a);
        }
        for val in &mut b {
            rng_b = splitmix64(rng_b);
            *val = 0.25 + unit_f64(rng_b);
        }
        for val in &mut weight_r {
            rng_r = splitmix64(rng_r);
            *val = 0.50 + unit_f64(rng_r);
        }

        // Exact O(n^2) reference vector: expected_cr = A * (B * weight_r).
        let mut br = vec![0.0_f64; n];
        for (k, br_k) in br.iter_mut().enumerate() {
            let b_row = &b[k * n..(k + 1) * n];
            let mut acc = 0.0_f64;
            for j in 0..n {
                acc += b_row[j] * weight_r[j];
            }
            *br_k = acc;
        }

        let mut expected_cr = vec![0.0_f64; n];
        let mut expected_weighted_sum = 0.0_f64;
        for (i, exp_i) in expected_cr.iter_mut().enumerate() {
            let a_row = &a[i * n..(i + 1) * n];
            let mut acc = 0.0_f64;
            for k in 0..n {
                acc += a_row[k] * br[k];
            }
            *exp_i = acc;
            expected_weighted_sum += acc;
        }

        Self {
            n,
            a,
            b,
            weight_r,
            expected_cr,
            expected_weighted_sum,
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct GemmVerification {
    pub(crate) actual_weighted_sum: f64,
    pub(crate) expected_weighted_sum: f64,
    pub(crate) residual_rel_err: f64,
    pub(crate) passed: bool,
}

/// Verifies `C = A * B` using both an O(n^2) Freivalds contraction covering every element
/// and direct spot-checks of sampled `(i, j)` entries against exact dot products.
pub(crate) fn verify_gemm_result(problem: &GemmProblem, c: &[f64]) -> GemmVerification {
    let n = problem.n;
    assert_eq!(c.len(), n * n);

    let mut actual_weighted_sum = 0.0_f64;
    let mut row_max_rel_err = 0.0_f64;

    for i in 0..n {
        let c_row = &c[i * n..(i + 1) * n];
        let mut row_dot = 0.0_f64;
        for (&v, &w) in c_row.iter().zip(problem.weight_r.iter()) {
            if !v.is_finite() {
                return GemmVerification {
                    actual_weighted_sum: f64::NAN,
                    expected_weighted_sum: problem.expected_weighted_sum,
                    residual_rel_err: f64::NAN,
                    passed: false,
                };
            }
            row_dot += v * w;
        }
        actual_weighted_sum += row_dot;
        let expected = problem.expected_cr[i];
        let err = (row_dot - expected).abs() / expected.abs().max(1.0);
        if err > row_max_rel_err {
            row_max_rel_err = err;
        }
    }

    let sum_rel_err = (actual_weighted_sum - problem.expected_weighted_sum).abs()
        / problem.expected_weighted_sum.abs().max(1.0);
    let spot_max_rel_err = spot_check_entries(problem, c);
    let residual_rel_err = row_max_rel_err.max(sum_rel_err).max(spot_max_rel_err);
    let passed = residual_rel_err.is_finite() && residual_rel_err < GEMM_RESIDUAL_LIMIT;

    GemmVerification {
        actual_weighted_sum,
        expected_weighted_sum: problem.expected_weighted_sum,
        residual_rel_err,
        passed,
    }
}

fn spot_check_entries(problem: &GemmProblem, c: &[f64]) -> f64 {
    let n = problem.n;
    let samples = 32usize.min(n * n);
    let mut rng = 0x517C_C1B7_2722_0A95_u64 ^ (n as u64);
    let mut max_err = 0.0_f64;

    for s in 0..samples {
        let (i, j) = match s {
            0 => (0, 0),
            1 => (n - 1, n - 1),
            2 => (0, n - 1),
            3 => (n - 1, 0),
            4 => (n / 2, n / 2),
            _ => {
                rng = splitmix64(rng);
                let i = (rng as usize) % n;
                rng = splitmix64(rng);
                let j = (rng as usize) % n;
                (i, j)
            }
        };

        let mut exact = 0.0_f64;
        let a_row = &problem.a[i * n..(i + 1) * n];
        for (k, &a_val) in a_row.iter().enumerate() {
            exact += a_val * problem.b[k * n + j];
        }
        let err = (c[i * n + j] - exact).abs() / exact.abs().max(1.0);
        if err > max_err {
            max_err = err;
        }
    }
    max_err
}

/// Safe public-within-crate entry point executing `C = A * B` once with an explicit SIMD ISA.
#[cfg(test)]
pub(crate) fn gemm_parallel(
    a: &[f64],
    b: &[f64],
    c: &mut [f64],
    n: usize,
    threads: usize,
    requested_isa: SimdIsa,
) {
    gemm_parallel_repeated(a, b, c, n, threads, 1, requested_isa);
}

/// Safe entry point executing `C = A * B` for `repeats` iterations while reusing worker threads
/// and per-thread packed B buffers to eliminate thread-spawn jitter.
pub(crate) fn gemm_parallel_repeated(
    a: &[f64],
    b: &[f64],
    c: &mut [f64],
    n: usize,
    threads: usize,
    repeats: usize,
    requested_isa: SimdIsa,
) {
    assert_eq!(a.len(), n * n, "matrix A length must equal n*n");
    assert_eq!(b.len(), n * n, "matrix B length must equal n*n");
    assert_eq!(c.len(), n * n, "matrix C length must equal n*n");
    if n == 0 || repeats == 0 {
        return;
    }

    let isa = requested_isa.resolve_supported();
    let workers = threads.clamp(1, n);
    let chunk_rows = n.div_ceil(workers).max(1);

    if workers == 1 {
        gemm_row_band_repeated(a, b, c, n, 0, n, repeats, isa);
        return;
    }

    thread::scope(|s| {
        for (t_idx, c_chunk) in c.chunks_mut(chunk_rows * n).enumerate() {
            let row_start = t_idx * chunk_rows;
            let row_count = c_chunk.len() / n;
            s.spawn(move || {
                gemm_row_band_repeated(a, b, c_chunk, n, row_start, row_count, repeats, isa);
            });
        }
    });
}

fn kernel_tile_shape(isa: SimdIsa) -> (usize, usize) {
    match isa {
        #[cfg(target_arch = "x86_64")]
        SimdIsa::Avx512f => (8, 16),
        #[cfg(target_arch = "x86_64")]
        SimdIsa::Avx2Fma => (4, 8),
        _ => (4, 4),
    }
}

/// Reusable per-thread GEMM packing buffer (WP-507) so sustained stress loops never hit the
/// Windows process heap lock on every iteration.
pub(crate) struct GemmScratch {
    b_packed: Vec<f64>,
}

impl GemmScratch {
    pub(crate) fn for_isa(isa: SimdIsa) -> Self {
        let (_, nr) = kernel_tile_shape(isa.resolve_supported());
        Self {
            b_packed: vec![0.0_f64; KC * NC.div_ceil(nr) * nr],
        }
    }

    #[cfg(test)]
    pub(crate) fn ptr(&self) -> *const f64 {
        self.b_packed.as_ptr()
    }
}

/// Immutable, pre-packed copy of `B` across all `(jc, pc)` macro-tiles (WP-507), shared read-only
/// by CPU Maximum burn workers to eliminate per-rep packing traffic and saturate FMA pipelines.
pub(crate) struct PrepackedMatrixB {
    n: usize,
    isa: SimdIsa,
    mr: usize,
    nr: usize,
    /// Flat packed storage indexed by `(jc_idx * kc_blocks + pc_idx)` via `tile_offsets`.
    data: Vec<f64>,
    tile_offsets: Vec<(usize, usize)>,
    kc_blocks: usize,
}

impl PrepackedMatrixB {
    pub(crate) fn pack(b: &[f64], n: usize, requested_isa: SimdIsa) -> Self {
        assert_eq!(b.len(), n * n, "matrix B length must equal n*n");
        let isa = requested_isa.resolve_supported();
        let (mr, nr) = kernel_tile_shape(isa);
        let nc_blocks = n.div_ceil(NC);
        let kc_blocks = n.div_ceil(KC);
        let mut data = Vec::with_capacity(n.div_ceil(nr) * nr * n);
        let mut tile_offsets = Vec::with_capacity(nc_blocks * kc_blocks);

        for jc in (0..n).step_by(NC) {
            let nc = (n - jc).min(NC);
            let panels = nc.div_ceil(nr);
            for pc in (0..n).step_by(KC) {
                let kc = (n - pc).min(KC);
                let len = panels * kc * nr;
                let start = data.len();
                data.resize(start + len, 0.0);
                pack_b_panels(b, &mut data[start..start + len], n, pc, kc, jc, nc, nr);
                tile_offsets.push((start, len));
            }
        }

        Self {
            n,
            isa,
            mr,
            nr,
            data,
            tile_offsets,
            kc_blocks,
        }
    }
}

/// Single-thread accumulated GEMM (`C = repeats * (A * B)`) reusing `scratch` with zero heap
/// allocations. Used by the WP-507 Standard CPU burn loop.
pub(crate) fn gemm_single_thread_accumulated_with_scratch(
    a: &[f64],
    b: &[f64],
    c: &mut [f64],
    n: usize,
    repeats: usize,
    requested_isa: SimdIsa,
    scratch: &mut GemmScratch,
) {
    assert_eq!(a.len(), n * n, "matrix A length must equal n*n");
    assert_eq!(b.len(), n * n, "matrix B length must equal n*n");
    assert_eq!(c.len(), n * n, "matrix C length must equal n*n");
    if n == 0 || repeats == 0 {
        return;
    }

    let isa = requested_isa.resolve_supported();
    let (mr, nr) = kernel_tile_shape(isa);
    let required = KC * NC.div_ceil(nr) * nr;
    debug_assert!(scratch.b_packed.len() >= required);
    let b_packed = &mut scratch.b_packed[..required];

    for rep in 0..repeats {
        let a_ref = black_box(a);
        let b_ref = black_box(b);
        for jc in (0..n).step_by(NC) {
            let nc = (n - jc).min(NC);
            for pc in (0..n).step_by(KC) {
                let kc = (n - pc).min(KC);
                let first_k = rep == 0 && pc == 0;
                pack_b_panels(b_ref, b_packed, n, pc, kc, jc, nc, nr);

                for ic in (0..n).step_by(MC) {
                    let mc = (n - ic).min(MC);
                    let tile = TileContext {
                        n,
                        row_start: ic,
                        c_row_offset: ic,
                        mc,
                        pc,
                        kc,
                        jc,
                        nc,
                        mr,
                        nr,
                        first_k,
                    };
                    compute_macro_tile(a_ref, b_packed, c, &tile, isa);
                }
            }
        }
        black_box(c[0]);
    }
}

/// Single-thread accumulated GEMM (`C = repeats * (A * B)`) against a pre-packed read-only `B`
/// matrix with zero heap allocations and zero inner-loop packing traffic. Used by WP-507 Maximum
/// CPU burn workers to saturate full SIMD FMA pipelines and package PPT.
pub(crate) fn gemm_single_thread_prepacked_accumulated(
    a: &[f64],
    b_prepacked: &PrepackedMatrixB,
    c: &mut [f64],
    repeats: usize,
) {
    let n = b_prepacked.n;
    assert_eq!(a.len(), n * n, "matrix A length must equal n*n");
    assert_eq!(c.len(), n * n, "matrix C length must equal n*n");
    if n == 0 || repeats == 0 {
        return;
    }

    let (mr, nr, isa) = (b_prepacked.mr, b_prepacked.nr, b_prepacked.isa);
    for rep in 0..repeats {
        let a_ref = black_box(a);
        for (jc_idx, jc) in (0..n).step_by(NC).enumerate() {
            let nc = (n - jc).min(NC);
            for (pc_idx, pc) in (0..n).step_by(KC).enumerate() {
                let kc = (n - pc).min(KC);
                let first_k = rep == 0 && pc == 0;
                let (off, len) = b_prepacked.tile_offsets[jc_idx * b_prepacked.kc_blocks + pc_idx];
                let b_packed = black_box(&b_prepacked.data[off..off + len]);

                for ic in (0..n).step_by(MC) {
                    let mc = (n - ic).min(MC);
                    let tile = TileContext {
                        n,
                        row_start: ic,
                        c_row_offset: ic,
                        mc,
                        pc,
                        kc,
                        jc,
                        nc,
                        mr,
                        nr,
                        first_k,
                    };
                    compute_macro_tile(a_ref, b_packed, c, &tile, isa);
                }
            }
        }
        black_box(c[0]);
    }
}

#[allow(clippy::too_many_arguments)]
fn gemm_row_band_repeated(
    a: &[f64],
    b: &[f64],
    c_chunk: &mut [f64],
    n: usize,
    row_start: usize,
    row_count: usize,
    repeats: usize,
    isa: SimdIsa,
) {
    let (mr, nr) = kernel_tile_shape(isa);
    let mut b_packed = vec![0.0_f64; KC * NC.div_ceil(nr) * nr];

    for _ in 0..repeats {
        let a_ref = black_box(a);
        let b_ref = black_box(b);
        for jc in (0..n).step_by(NC) {
            let nc = (n - jc).min(NC);
            for pc in (0..n).step_by(KC) {
                let kc = (n - pc).min(KC);
                let first_k = pc == 0;
                pack_b_panels(b_ref, &mut b_packed, n, pc, kc, jc, nc, nr);

                for ic in (0..row_count).step_by(MC) {
                    let mc = (row_count - ic).min(MC);
                    let tile = TileContext {
                        n,
                        row_start: row_start + ic,
                        c_row_offset: ic,
                        mc,
                        pc,
                        kc,
                        jc,
                        nc,
                        mr,
                        nr,
                        first_k,
                    };
                    compute_macro_tile(a_ref, &b_packed, c_chunk, &tile, isa);
                }
            }
        }
        black_box(c_chunk[0]);
    }
}

struct TileContext {
    n: usize,
    row_start: usize,
    c_row_offset: usize,
    mc: usize,
    pc: usize,
    kc: usize,
    jc: usize,
    nc: usize,
    mr: usize,
    nr: usize,
    first_k: bool,
}

#[allow(clippy::too_many_arguments)]
fn pack_b_panels(
    b: &[f64],
    b_packed: &mut [f64],
    n: usize,
    pc: usize,
    kc: usize,
    jc: usize,
    nc: usize,
    nr: usize,
) {
    let mut dst_idx = 0;
    for jp in (0..nc).step_by(nr) {
        let cols = (nc - jp).min(nr);
        let col_base = jc + jp;
        for k_off in 0..kc {
            let src_base = (pc + k_off) * n + col_base;
            b_packed[dst_idx..dst_idx + cols].copy_from_slice(&b[src_base..src_base + cols]);
            for pad in cols..nr {
                b_packed[dst_idx + pad] = 0.0;
            }
            dst_idx += nr;
        }
    }
}

fn compute_macro_tile(
    a: &[f64],
    b_packed: &[f64],
    c_chunk: &mut [f64],
    tile: &TileContext,
    isa: SimdIsa,
) {
    for (panel_idx, jp) in (0..tile.nc).step_by(tile.nr).enumerate() {
        let cols = (tile.nc - jp).min(tile.nr);
        let b_panel = &b_packed[panel_idx * tile.kc * tile.nr..(panel_idx + 1) * tile.kc * tile.nr];
        let col_start = tile.jc + jp;

        for i_off in (0..tile.mc).step_by(tile.mr) {
            let rows = (tile.mc - i_off).min(tile.mr);
            let a_row = tile.row_start + i_off;
            let c_row = tile.c_row_offset + i_off;

            if rows == tile.mr && cols == tile.nr {
                dispatch_full_microkernel(
                    a,
                    b_panel,
                    c_chunk,
                    MicroTile {
                        n: tile.n,
                        a_row,
                        c_row,
                        pc: tile.pc,
                        kc: tile.kc,
                        col_start,
                        first_k: tile.first_k,
                    },
                    isa,
                );
            } else {
                gemm_edge_scalar(
                    a,
                    b_panel,
                    c_chunk,
                    EdgeTile {
                        n: tile.n,
                        a_row,
                        c_row,
                        rows,
                        pc: tile.pc,
                        kc: tile.kc,
                        col_start,
                        cols,
                        nr: tile.nr,
                        first_k: tile.first_k,
                    },
                );
            }
        }
    }
}

#[derive(Clone, Copy)]
struct MicroTile {
    n: usize,
    a_row: usize,
    c_row: usize,
    pc: usize,
    kc: usize,
    col_start: usize,
    first_k: bool,
}

#[derive(Clone, Copy)]
struct EdgeTile {
    n: usize,
    a_row: usize,
    c_row: usize,
    rows: usize,
    pc: usize,
    kc: usize,
    col_start: usize,
    cols: usize,
    nr: usize,
    first_k: bool,
}

fn dispatch_full_microkernel(
    a: &[f64],
    b_panel: &[f64],
    c_chunk: &mut [f64],
    mt: MicroTile,
    isa: SimdIsa,
) {
    match isa {
        #[cfg(target_arch = "x86_64")]
        SimdIsa::Avx512f => {
            assert!(SimdIsa::Avx512f.is_supported());
            assert!(mt.kc > 0);
            assert!(a.len() >= (mt.a_row + 7) * mt.n + mt.pc + mt.kc);
            assert!(b_panel.len() >= mt.kc * 16);
            assert!(c_chunk.len() >= (mt.c_row + 7) * mt.n + mt.col_start + 16);
            // SAFETY: CPU feature `avx512f` and all slice bounds were asserted above.
            unsafe { microkernel_8x16_avx512(a, b_panel, c_chunk, mt) };
        }
        #[cfg(target_arch = "x86_64")]
        SimdIsa::Avx2Fma => {
            assert!(SimdIsa::Avx2Fma.is_supported());
            assert!(mt.kc > 0);
            assert!(a.len() >= (mt.a_row + 3) * mt.n + mt.pc + mt.kc);
            assert!(b_panel.len() >= mt.kc * 8);
            assert!(c_chunk.len() >= (mt.c_row + 3) * mt.n + mt.col_start + 8);
            // SAFETY: CPU features `avx2` + `fma` and all slice bounds were asserted above.
            unsafe { microkernel_4x8_avx2(a, b_panel, c_chunk, mt) };
        }
        _ => microkernel_4x4_scalar(a, b_panel, c_chunk, mt),
    }
}

fn gemm_edge_scalar(a: &[f64], b_panel: &[f64], c_chunk: &mut [f64], et: EdgeTile) {
    for r in 0..et.rows {
        let c_base = (et.c_row + r) * et.n + et.col_start;
        if et.first_k {
            c_chunk[c_base..c_base + et.cols].fill(0.0);
        }
        let a_base = (et.a_row + r) * et.n + et.pc;
        for k in 0..et.kc {
            let a_val = a[a_base + k];
            let b_base = k * et.nr;
            for j in 0..et.cols {
                c_chunk[c_base + j] += a_val * b_panel[b_base + j];
            }
        }
    }
}

fn microkernel_4x4_scalar(a: &[f64], b_panel: &[f64], c_chunk: &mut [f64], mt: MicroTile) {
    let mut acc = [[0.0_f64; 4]; 4];
    if !mt.first_k {
        for (r, row_acc) in acc.iter_mut().enumerate() {
            let c_base = (mt.c_row + r) * mt.n + mt.col_start;
            row_acc.copy_from_slice(&c_chunk[c_base..c_base + 4]);
        }
    }

    for k in 0..mt.kc {
        let b_base = k * 4;
        let b0 = b_panel[b_base];
        let b1 = b_panel[b_base + 1];
        let b2 = b_panel[b_base + 2];
        let b3 = b_panel[b_base + 3];

        for (r, row_acc) in acc.iter_mut().enumerate() {
            let a_val = a[(mt.a_row + r) * mt.n + mt.pc + k];
            row_acc[0] += a_val * b0;
            row_acc[1] += a_val * b1;
            row_acc[2] += a_val * b2;
            row_acc[3] += a_val * b3;
        }
    }

    for (r, row_acc) in acc.iter().enumerate() {
        let c_base = (mt.c_row + r) * mt.n + mt.col_start;
        c_chunk[c_base..c_base + 4].copy_from_slice(row_acc);
    }
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2,fma")]
unsafe fn microkernel_4x8_avx2(a: &[f64], b_panel: &[f64], c_chunk: &mut [f64], mt: MicroTile) {
    use std::arch::x86_64::{
        __m256d, _mm256_fmadd_pd, _mm256_loadu_pd, _mm256_set1_pd, _mm256_setzero_pd,
        _mm256_storeu_pd,
    };

    let c_ptr = c_chunk.as_mut_ptr();
    let a_ptr = a.as_ptr();
    let b_ptr = b_panel.as_ptr();

    let mut acc: [[__m256d; 2]; 4] = unsafe {
        if mt.first_k {
            let z = _mm256_setzero_pd();
            [[z; 2]; 4]
        } else {
            let mut init = [[_mm256_setzero_pd(); 2]; 4];
            for (r, row_acc) in init.iter_mut().enumerate() {
                let row_ptr = c_ptr.add((mt.c_row + r) * mt.n + mt.col_start);
                row_acc[0] = _mm256_loadu_pd(row_ptr);
                row_acc[1] = _mm256_loadu_pd(row_ptr.add(4));
            }
            init
        }
    };

    for k in 0..mt.kc {
        unsafe {
            let bk = b_ptr.add(k * 8);
            let b0 = _mm256_loadu_pd(bk);
            let b1 = _mm256_loadu_pd(bk.add(4));
            for (r, row_acc) in acc.iter_mut().enumerate() {
                let av = _mm256_set1_pd(*a_ptr.add((mt.a_row + r) * mt.n + mt.pc + k));
                row_acc[0] = _mm256_fmadd_pd(av, b0, row_acc[0]);
                row_acc[1] = _mm256_fmadd_pd(av, b1, row_acc[1]);
            }
        }
    }

    for (r, row_acc) in acc.iter().enumerate() {
        unsafe {
            let row_ptr = c_ptr.add((mt.c_row + r) * mt.n + mt.col_start);
            _mm256_storeu_pd(row_ptr, row_acc[0]);
            _mm256_storeu_pd(row_ptr.add(4), row_acc[1]);
        }
    }
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx512f")]
unsafe fn microkernel_8x16_avx512(a: &[f64], b_panel: &[f64], c_chunk: &mut [f64], mt: MicroTile) {
    use std::arch::x86_64::{
        __m512d, _mm512_fmadd_pd, _mm512_loadu_pd, _mm512_set1_pd, _mm512_setzero_pd,
        _mm512_storeu_pd,
    };

    let c_ptr = c_chunk.as_mut_ptr();
    let a_ptr = a.as_ptr();
    let b_ptr = b_panel.as_ptr();

    let mut acc: [[__m512d; 2]; 8] = unsafe {
        if mt.first_k {
            let z = _mm512_setzero_pd();
            [[z; 2]; 8]
        } else {
            let mut init = [[_mm512_setzero_pd(); 2]; 8];
            for (r, row_acc) in init.iter_mut().enumerate() {
                let row_ptr = c_ptr.add((mt.c_row + r) * mt.n + mt.col_start);
                row_acc[0] = _mm512_loadu_pd(row_ptr);
                row_acc[1] = _mm512_loadu_pd(row_ptr.add(8));
            }
            init
        }
    };

    for k in 0..mt.kc {
        unsafe {
            let bk = b_ptr.add(k * 16);
            let b0 = _mm512_loadu_pd(bk);
            let b1 = _mm512_loadu_pd(bk.add(8));
            for (r, row_acc) in acc.iter_mut().enumerate() {
                let av = _mm512_set1_pd(*a_ptr.add((mt.a_row + r) * mt.n + mt.pc + k));
                row_acc[0] = _mm512_fmadd_pd(av, b0, row_acc[0]);
                row_acc[1] = _mm512_fmadd_pd(av, b1, row_acc[1]);
            }
        }
    }

    for (r, row_acc) in acc.iter().enumerate() {
        unsafe {
            let row_ptr = c_ptr.add((mt.c_row + r) * mt.n + mt.col_start);
            _mm512_storeu_pd(row_ptr, row_acc[0]);
            _mm512_storeu_pd(row_ptr.add(8), row_acc[1]);
        }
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
    fn cross_isa_gemm_equivalence_matches_within_1e_12() {
        for &n in &[19usize, 64, 144] {
            let problem = GemmProblem::deterministic(n);
            let mut scalar_c = vec![0.0_f64; n * n];
            gemm_parallel(&problem.a, &problem.b, &mut scalar_c, n, 2, SimdIsa::Scalar);

            let scalar_check = verify_gemm_result(&problem, &scalar_c);
            assert!(
                scalar_check.passed,
                "scalar GEMM failed verification for n={n}: rel_err={:e}",
                scalar_check.residual_rel_err
            );

            for isa in supported_isas() {
                if isa == SimdIsa::Scalar {
                    continue;
                }
                let mut simd_c = vec![0.0_f64; n * n];
                gemm_parallel(&problem.a, &problem.b, &mut simd_c, n, 2, isa);

                let simd_check = verify_gemm_result(&problem, &simd_c);
                assert!(
                    simd_check.passed,
                    "{} GEMM failed verification for n={n}: rel_err={:e}",
                    isa.as_str(),
                    simd_check.residual_rel_err
                );

                let mut max_rel_diff = 0.0_f64;
                for (&s, &v) in scalar_c.iter().zip(simd_c.iter()) {
                    let diff = (s - v).abs() / s.abs().max(1.0);
                    if diff > max_rel_diff {
                        max_rel_diff = diff;
                    }
                }
                assert!(
                    max_rel_diff < 1e-12,
                    "scalar vs {} max rel diff = {max_rel_diff:e} for n={n}",
                    isa.as_str()
                );
            }
        }
    }

    #[test]
    fn perturbed_gemm_output_triggers_verification_failure() {
        let n = 64;
        let problem = GemmProblem::deterministic(n);
        let mut c = vec![0.0_f64; n * n];
        gemm_parallel(&problem.a, &problem.b, &mut c, n, 2, detect_best_isa());
        assert!(verify_gemm_result(&problem, &c).passed);

        // Inject a small single-element arithmetic error (simulating PBO CO undervolt glitch).
        let mut corrupted = c.clone();
        corrupted[17 * n + 23] += 1e-6;
        let check = verify_gemm_result(&problem, &corrupted);
        assert!(
            !check.passed,
            "expected verification failure, got rel_err={:e}",
            check.residual_rel_err
        );

        // Inject NaN.
        let mut nan_c = c;
        nan_c[3 * n + 5] = f64::NAN;
        assert!(!verify_gemm_result(&problem, &nan_c).passed);
    }

    #[test]
    fn scratch_and_prepacked_accumulated_gemm_are_bit_identical_and_zero_reallocation() {
        let n = 128;
        let problem = GemmProblem::deterministic(n);
        for isa in supported_isas() {
            let mut scratch = GemmScratch::for_isa(isa);
            let initial_ptr = scratch.ptr();
            let prepacked = PrepackedMatrixB::pack(&problem.b, n, isa);

            for &reps in &[1usize, 4, 16] {
                let mut c_scratch = vec![0.0_f64; n * n];
                let mut c_prepacked = vec![0.0_f64; n * n];
                gemm_single_thread_accumulated_with_scratch(
                    &problem.a,
                    &problem.b,
                    &mut c_scratch,
                    n,
                    reps,
                    isa,
                    &mut scratch,
                );
                gemm_single_thread_prepacked_accumulated(
                    &problem.a,
                    &prepacked,
                    &mut c_prepacked,
                    reps,
                );
                assert_eq!(
                    scratch.ptr(),
                    initial_ptr,
                    "scratch buffer must never reallocate in the hot path"
                );
                assert_eq!(
                    c_scratch.iter().map(|v| v.to_bits()).collect::<Vec<_>>(),
                    c_prepacked.iter().map(|v| v.to_bits()).collect::<Vec<_>>(),
                    "scratch vs prepacked must be bit-identical for {} reps={reps}",
                    isa.as_str()
                );

                let inv = 1.0 / (reps as f64);
                let scaled: Vec<f64> = c_prepacked.iter().map(|&v| v * inv).collect();
                let check = verify_gemm_result(&problem, &scaled);
                assert!(
                    check.passed,
                    "accumulated GEMM ({}, reps={reps}) failed Freivalds check: rel_err={:e}",
                    isa.as_str(),
                    check.residual_rel_err
                );
            }
        }
    }
}
