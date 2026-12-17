use crate::gpu_context::{
    GpuContext, TimestampQueryHelper, get_or_init_gpu_context, gpu_runtime_error_measurement,
    unavailable_gpu_measurement,
};
use crate::simd::{SimdIsa, detect_best_isa};
use crate::{IterationMeasurement, RunConfig, Workload};
use bytemuck::{Pod, Zeroable};
use caliper_core::{MetricUnit, ScoreDirection, Subsystem};
use std::collections::BTreeMap;
use std::hint::black_box;
use std::sync::Barrier;
use std::sync::atomic::{AtomicU32, AtomicUsize, Ordering};
use std::thread;
use std::time::Instant;
use wgpu::util::DeviceExt;

/// Number of 4-bit quantized weights per Q4_0 group block.
pub const Q4_GROUP_SIZE: usize = 32;
/// Quantized storage footprint per 32-weight block: 16B packed nibbles (`[u32; 4]`) + 4B `f32` scale.
pub const Q4_BLOCK_BYTES: usize = 20;
/// Reference Llama-3 8B Q4_0 parameter weight volume streamed per decoded token (4.52 GB).
pub const MODEL_8B_Q4_BYTES: f64 = 4_520_000_000.0;
/// Human-readable reference model weight size in GB (`4.52`).
pub const MODEL_8B_Q4_GB: f64 = 4.52;
/// Fixed model profile attribute tag for 8B Q4_0 decode kernels.
pub const MODEL_PROFILE_8B_Q4: &str = "8b_q4_0";

/// Hidden dimension `K` (multiple of 32). `8192 * 4B = 32 KiB`, keeping `x` hot in L1 cache.
const DEFAULT_K: usize = 8192;
const DEFAULT_BLOCKS_PER_ROW: usize = DEFAULT_K / Q4_GROUP_SIZE; // 256 blocks/row -> 5120 B/row

/// Dynamic row chunk granularity for CPU multi-threaded scheduling (64 * 4B = 256B, 4 cache lines).
const CPU_ROW_CHUNK: usize = 64;
/// CPU verification relative residual tolerance vs exact `f64` scalar reference.
const CPU_REL_ERR_LIMIT: f64 = 1e-4;
/// GPU verification relative residual tolerance vs exact `f64` scalar reference.
const GPU_REL_ERR_LIMIT: f64 = 1e-3;
/// Maximum rows verified against exact scalar reference per formal iteration (100% when `rows <= 512`).
const MAX_VERIFIED_ROWS: usize = 512;

/// Uniform parameters for `llm.decode_q4_gpu.v1`.
#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
pub struct LlmDecodeParams {
    pub rows: u32,
    pub blocks_per_row: u32,
    pub wg_x: u32,
    pub _pad: u32,
}

/// Pure standard WGSL Q4_0 quantized GEMV shader (`y = dequant(W_q4) * x`).
///
/// Layout matches GGML Q4_0 split low/high nibbles packed into 4 `u32` words (16B) + separate `f32`
/// block scale (4B). Each workgroup (`32 x 4 = 128` threads, 4 warps) collaboratively stages tiles
/// of `x` into `workgroup` shared memory and computes 16 rows (4 rows per warp), with 4 lanes per
/// Q4 block so every warp issues 100% coalesced 128-byte `quants` loads and reuses `x` in registers.
/// Uses no `enable f16;` extension so DX12 (FXC/DXC) and Vulkan compile cleanly without fallback.
pub const LLM_DECODE_Q4_WGSL: &str = r#"
struct LlmDecodeParams {
    rows: u32,
    blocks_per_row: u32,
    wg_x: u32,
    _pad: u32,
}

@group(0) @binding(0) var<uniform> params: LlmDecodeParams;
@group(0) @binding(1) var<storage, read> quants: array<u32>;
@group(0) @binding(2) var<storage, read> scales: array<f32>;
@group(0) @binding(3) var<storage, read> x_vec: array<vec4<f32>>;
@group(0) @binding(4) var<storage, read_write> y_out: array<f32>;

var<workgroup> shared_x: array<vec4<f32>, 256>;
var<workgroup> shared_red: array<vec4<f32>, 128>;

fn unpack_lo_nibble_vec4(word: u32) -> vec4<f32> {
    return vec4<f32>(
        f32(word & 0xFu),
        f32((word >> 8u) & 0xFu),
        f32((word >> 16u) & 0xFu),
        f32((word >> 24u) & 0xFu),
    ) - vec4<f32>(8.0);
}

fn unpack_hi_nibble_vec4(word: u32) -> vec4<f32> {
    return vec4<f32>(
        f32((word >> 4u) & 0xFu),
        f32((word >> 12u) & 0xFu),
        f32((word >> 20u) & 0xFu),
        f32((word >> 28u) & 0xFu),
    ) - vec4<f32>(8.0);
}

fn q4_word_dot(word: u32, x_lo: vec4<f32>, x_hi: vec4<f32>) -> f32 {
    return dot(unpack_lo_nibble_vec4(word), x_lo) + dot(unpack_hi_nibble_vec4(word), x_hi);
}

@compute @workgroup_size(32, 4, 1)
fn main(
    @builtin(workgroup_id) wg: vec3<u32>,
    @builtin(local_invocation_id) lid: vec3<u32>,
) {
    let wg_id = wg.y * params.wg_x + wg.x;
    let tid = lid.y * 32u + lid.x;
    let bpr = params.blocks_per_row;
    let bpr4 = bpr * 4u;
    let max_x_vec4 = bpr * 8u;

    let r0 = wg_id * 16u + lid.y * 4u;
    let r1 = r0 + 1u;
    let r2 = r0 + 2u;
    let r3 = r0 + 3u;
    let has0 = r0 < params.rows;
    let has1 = r1 < params.rows;
    let has2 = r2 < params.rows;
    let has3 = r3 < params.rows;

    let lane_blk = lid.x >> 2u;
    let wl = lid.x & 3u;

    var acc0: f32 = 0.0;
    var acc1: f32 = 0.0;
    var acc2: f32 = 0.0;
    var acc3: f32 = 0.0;

    var b_tile: u32 = 0u;
    loop {
        if (b_tile >= bpr) {
            break;
        }

        let x_tile_base = b_tile * 8u;
        if (x_tile_base + tid < max_x_vec4) {
            shared_x[tid] = x_vec[x_tile_base + tid];
        }
        if (x_tile_base + tid + 128u < max_x_vec4) {
            shared_x[tid + 128u] = x_vec[x_tile_base + tid + 128u];
        }
        workgroupBarrier();

        for (var chunk: u32 = 0u; chunk < 32u; chunk = chunk + 8u) {
            let b_local = chunk + lane_blk;
            let b_global = b_tile + b_local;
            if (b_global < bpr) {
                let x_lo = shared_x[b_local * 8u + wl];
                let x_hi = shared_x[b_local * 8u + 4u + wl];
                let word_off = b_global * 4u + wl;

                if (has0) {
                    let q0 = quants[r0 * bpr4 + word_off];
                    let s0 = scales[r0 * bpr + b_global];
                    acc0 = fma(q4_word_dot(q0, x_lo, x_hi), s0, acc0);
                }
                if (has1) {
                    let q1 = quants[r1 * bpr4 + word_off];
                    let s1 = scales[r1 * bpr + b_global];
                    acc1 = fma(q4_word_dot(q1, x_lo, x_hi), s1, acc1);
                }
                if (has2) {
                    let q2 = quants[r2 * bpr4 + word_off];
                    let s2 = scales[r2 * bpr + b_global];
                    acc2 = fma(q4_word_dot(q2, x_lo, x_hi), s2, acc2);
                }
                if (has3) {
                    let q3 = quants[r3 * bpr4 + word_off];
                    let s3 = scales[r3 * bpr + b_global];
                    acc3 = fma(q4_word_dot(q3, x_lo, x_hi), s3, acc3);
                }
            }
        }

        workgroupBarrier();
        b_tile = b_tile + 32u;
    }

    shared_red[tid] = vec4<f32>(acc0, acc1, acc2, acc3);
    workgroupBarrier();

    let warp_base = lid.y * 32u;
    var stride: u32 = 16u;
    loop {
        if (lid.x < stride) {
            shared_red[warp_base + lid.x] =
                shared_red[warp_base + lid.x] + shared_red[warp_base + lid.x + stride];
        }
        workgroupBarrier();
        if (stride == 1u) {
            break;
        }
        stride = stride >> 1u;
    }

    if (lid.x == 0u) {
        let res = shared_red[warp_base];
        if (has0) { y_out[r0] = res.x; }
        if (has1) { y_out[r1] = res.y; }
        if (has2) { y_out[r2] = res.z; }
        if (has3) { y_out[r3] = res.w; }
    }
}
"#;

/// Physical decode throughput metrics derived from real quantized bytes streamed and elapsed time.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DecodeThroughputMetrics {
    pub effective_bandwidth_gb_s: f64,
    pub tokens_per_sec: f64,
    pub tpot_ms: f64,
}

/// Computes physical bandwidth (`GB/s`), equivalent 8B Q4_0 decode speed (`tok/s`), and TPOT (`ms`).
pub fn compute_decode_metrics(
    total_quantized_weight_bytes_read: f64,
    elapsed_secs: f64,
) -> DecodeThroughputMetrics {
    let dt = elapsed_secs.max(1e-9);
    let bytes_per_sec = total_quantized_weight_bytes_read / dt;
    let effective_bandwidth_gb_s = bytes_per_sec / 1e9;
    let tokens_per_sec = bytes_per_sec / MODEL_8B_Q4_BYTES;
    let tpot_ms = if tokens_per_sec > 0.0 {
        1000.0 / tokens_per_sec
    } else {
        f64::INFINITY
    };
    DecodeThroughputMetrics {
        effective_bandwidth_gb_s,
        tokens_per_sec,
        tpot_ms,
    }
}

/// Deterministic SoA Q4_0 quantized GEMV problem shared by CPU SIMD and GPU WGSL kernels.
#[derive(Debug, Clone)]
pub struct Q4GemvProblem {
    pub rows: usize,
    pub k: usize,
    pub blocks_per_row: usize,
    /// Packed 4-bit nibbles: `rows * blocks_per_row` blocks of `[u32; 4]` (16 bytes each).
    pub quants: Vec<[u32; 4]>,
    /// Per-block dequantization scale: `rows * blocks_per_row` `f32` values (4 bytes each).
    pub scales: Vec<f32>,
    /// Input activation vector `x` of length `k`.
    pub x: Vec<f32>,
}

impl Q4GemvProblem {
    /// Total bytes of quantized weights (`quants + scales`) read per full GEMV pass.
    pub fn weight_bytes_per_pass(&self) -> usize {
        self.rows * self.blocks_per_row * Q4_BLOCK_BYTES
    }

    /// Deterministically generates a Q4_0 weight matrix (`rows x k`) and activation vector `x`.
    ///
    /// Parallelizes generation across `threads` so large 240-320 MiB buffers initialize rapidly
    /// with balanced page-fault distribution across cores.
    pub fn deterministic(rows: usize, k: usize, threads: usize) -> Self {
        assert!(
            k > 0 && k.is_multiple_of(Q4_GROUP_SIZE),
            "K ({k}) must be a positive multiple of {Q4_GROUP_SIZE}"
        );
        let blocks_per_row = k / Q4_GROUP_SIZE;
        let total_blocks = rows * blocks_per_row;

        let mut quants = vec![[0_u32; 4]; total_blocks];
        let mut scales = vec![0.0_f32; total_blocks];
        let x = generate_activation_vector(k);

        let workers = threads.clamp(1, rows.max(1));
        if workers == 1 || rows < 256 {
            fill_q4_row_range(&mut quants, &mut scales, 0, rows, blocks_per_row);
        } else {
            let chunk_rows = rows.div_ceil(workers).max(1);
            let chunk_blocks = chunk_rows * blocks_per_row;
            thread::scope(|s| {
                for (idx, (q_chunk, s_chunk)) in quants
                    .chunks_mut(chunk_blocks)
                    .zip(scales.chunks_mut(chunk_blocks))
                    .enumerate()
                {
                    let row_start = idx * chunk_rows;
                    let row_count = q_chunk.len() / blocks_per_row;
                    s.spawn(move || {
                        fill_q4_row_range(q_chunk, s_chunk, row_start, row_count, blocks_per_row);
                    });
                }
            });
        }

        Self {
            rows,
            k,
            blocks_per_row,
            quants,
            scales,
            x,
        }
    }
}

/// Packs 32 quantized nibbles (`0..=15`) into a GGML Q4_0 split low/high `[u32; 4]` block.
///
/// Weights `0..16` occupy the low nibble of bytes `0..16`; weights `16..32` occupy the high nibble.
pub fn pack_q4_block(nibbles: &[u8; Q4_GROUP_SIZE]) -> [u32; 4] {
    let mut words = [0_u32; 4];
    for (w, word) in words.iter_mut().enumerate() {
        let mut acc = 0_u32;
        for b in 0..4 {
            let idx = w * 4 + b;
            let lo = u32::from(nibbles[idx] & 0x0F);
            let hi = u32::from(nibbles[idx + 16] & 0x0F);
            acc |= (lo | (hi << 4)) << (b * 8);
        }
        *word = acc;
    }
    words
}

/// Unpacks a `[u32; 4]` Q4_0 block + `scale` into 32 dequantized `f32` weights `(q - 8) * scale`.
pub fn unpack_q4_block(words: [u32; 4], scale: f32) -> [f32; Q4_GROUP_SIZE] {
    let mut out = [0.0_f32; Q4_GROUP_SIZE];
    for (w, &word) in words.iter().enumerate() {
        for b in 0..4 {
            let byte = (word >> (b * 8)) & 0xFF;
            let lo = (byte & 0x0F) as i32 - 8;
            let hi = ((byte >> 4) & 0x0F) as i32 - 8;
            let idx = w * 4 + b;
            out[idx] = (lo as f32) * scale;
            out[idx + 16] = (hi as f32) * scale;
        }
    }
    out
}

fn generate_activation_vector(k: usize) -> Vec<f32> {
    let mut x = Vec::with_capacity(k);
    let mut state = 0x243F_6A88_85A3_08D3_u64 ^ (k as u64);
    for _ in 0..k {
        state = splitmix64(state);
        // Clean dyadic values in [-0.5, +0.49609375] with zero NaN/denormal risk.
        let q = ((state >> 56) as i32) - 128;
        x.push((q as f32) * (1.0 / 256.0));
    }
    x
}

fn fill_q4_row_range(
    quants: &mut [[u32; 4]],
    scales: &mut [f32],
    row_start: usize,
    row_count: usize,
    blocks_per_row: usize,
) {
    for local_r in 0..row_count {
        let row = row_start + local_r;
        let mut st =
            splitmix64(0x9E37_79B9_7F4A_7C15_u64 ^ ((row as u64).wrapping_mul(0xBF58_476D)));
        let base = local_r * blocks_per_row;
        for b in 0..blocks_per_row {
            let s0 = lcg_step(&mut st);
            let s1 = lcg_step(&mut st);
            let w0 = s0 as u32;
            let w1 = (s0 >> 32) as u32;
            let w2 = s1 as u32;
            let w3 = (s1 >> 32) as u32;
            quants[base + b] = [w0, w1, w2, w3];
            // Positive dyadic scales in [1/64, 15/128] (~0.0156..0.1172).
            let scale_step = ((s1 >> 20) & 0x0F) as u32;
            scales[base + b] = (2.0 + (scale_step as f32)) * (1.0 / 128.0);
        }
    }
}

/// Exact `f64`-accumulated scalar reference dot product for a single row of `problem`.
pub fn scalar_reference_gemv_row(problem: &Q4GemvProblem, row: usize) -> f64 {
    let bpr = problem.blocks_per_row;
    let base = row * bpr;
    let q_row = &problem.quants[base..base + bpr];
    let s_row = &problem.scales[base..base + bpr];
    let x = &problem.x;

    let mut total = 0.0_f64;
    for b in 0..bpr {
        let words = q_row[b];
        let x_blk = &x[b * Q4_GROUP_SIZE..(b + 1) * Q4_GROUP_SIZE];
        let mut bdot = 0.0_f64;
        for (w, &word) in words.iter().enumerate() {
            for byte_idx in 0..4 {
                let byte = (word >> (byte_idx * 8)) & 0xFF;
                let lo = (byte & 0x0F) as i32 - 8;
                let hi = ((byte >> 4) & 0x0F) as i32 - 8;
                let idx = w * 4 + byte_idx;
                bdot += f64::from(lo) * f64::from(x_blk[idx]);
                bdot += f64::from(hi) * f64::from(x_blk[idx + 16]);
            }
        }
        total += bdot * f64::from(s_row[b]);
    }
    total
}

/// Computes the exact `f64`-accumulated scalar reference GEMV output vector for all rows.
pub fn scalar_reference_gemv(problem: &Q4GemvProblem) -> Vec<f32> {
    (0..problem.rows)
        .map(|r| scalar_reference_gemv_row(problem, r) as f32)
        .collect()
}

/// Verification summary comparing actual GEMV output `y` against the shared exact scalar reference.
#[derive(Debug, Clone, Copy)]
pub struct Q4VerifySummary {
    pub checked_rows: usize,
    pub residual_rel_err: f64,
    pub checksum_sum: f64,
    pub passed: bool,
}

/// Verifies `y` against `scalar_reference_gemv_row`:
/// - Checks length and finiteness of **every** element in `y` (producing `checksum_sum`).
/// - Verifies all rows when `problem.rows <= max_checked_rows`, or `max_checked_rows` evenly
///   distributed deterministic rows spanning head, middle, and tail of the matrix.
pub fn verify_q4_gemv_output(
    problem: &Q4GemvProblem,
    y: &[f32],
    rel_err_limit: f64,
    max_checked_rows: usize,
) -> Q4VerifySummary {
    if y.len() != problem.rows || problem.rows == 0 {
        return Q4VerifySummary {
            checked_rows: 0,
            residual_rel_err: f64::INFINITY,
            checksum_sum: f64::NAN,
            passed: false,
        };
    }

    let mut checksum_sum = 0.0_f64;
    for (idx, &v) in y.iter().enumerate() {
        if !v.is_finite() {
            return Q4VerifySummary {
                checked_rows: 0,
                residual_rel_err: f64::INFINITY,
                checksum_sum: f64::NAN,
                passed: false,
            };
        }
        let weight = 1.0 + ((idx & 7) as f64) * 0.125;
        checksum_sum += f64::from(v) * weight;
    }

    let rows_to_check = select_verification_rows(problem.rows, max_checked_rows);
    let mut max_rel_err = 0.0_f64;
    for &row in &rows_to_check {
        let expected = scalar_reference_gemv_row(problem, row);
        let actual = f64::from(y[row]);
        let rel = (actual - expected).abs() / expected.abs().max(1.0);
        if rel > max_rel_err {
            max_rel_err = rel;
        }
    }

    let passed = max_rel_err.is_finite() && max_rel_err < rel_err_limit;
    Q4VerifySummary {
        checked_rows: rows_to_check.len(),
        residual_rel_err: max_rel_err,
        checksum_sum,
        passed,
    }
}

fn select_verification_rows(rows: usize, max_checked_rows: usize) -> Vec<usize> {
    let cap = max_checked_rows.max(1);
    if rows <= cap {
        return (0..rows).collect();
    }
    let mut selected = Vec::with_capacity(cap);
    for i in 0..cap {
        let row = if i + 1 == cap {
            rows - 1
        } else {
            (i * rows) / cap
        };
        if selected.last().copied() != Some(row) {
            selected.push(row);
        }
    }
    selected
}

// ---------------------------------------------------------------------------
// CPU Workload: llm.decode_q4_cpu.v1
// ---------------------------------------------------------------------------

/// CPU main-memory-bound simulated 8B Q4_0 LLM decode GEMV workload.
pub struct LlmDecodeQ4CpuWorkload;

impl Workload for LlmDecodeQ4CpuWorkload {
    fn id(&self) -> &'static str {
        "llm.decode_q4_cpu.v1"
    }

    fn display_name(&self) -> &'static str {
        "LLM Decode 8B Q4_0 GEMV (CPU RAM)"
    }

    fn subsystem(&self) -> Subsystem {
        Subsystem::Memory
    }

    fn unit(&self) -> MetricUnit {
        MetricUnit::TokensPerSec
    }

    fn direction(&self) -> ScoreDirection {
        ScoreDirection::HigherIsBetter
    }

    fn reference_value(&self) -> f64 {
        crate::baseline_reference_value(self.id())
    }

    fn run_warmup(&self, config: &RunConfig) {
        let warmup_cfg = RunConfig {
            quick: true,
            ..config.clone()
        };
        black_box(self.run_iteration(&warmup_cfg).value);
    }

    fn run_iteration(&self, config: &RunConfig) -> IterationMeasurement {
        let isa = detect_best_isa();
        let threads = config.threads_override.unwrap_or_else(|| {
            thread::available_parallelism()
                .map(|n| n.get())
                .unwrap_or(4)
        });
        // Normal: 65536 * 256 * 20B = 320 MiB (> 5x 64 MiB L3), 120 passes (~0.6-1.2s on DDR5).
        // Quick :  8192 * 256 * 20B =  40 MiB, 8 passes.
        let (rows, passes) = if config.quick {
            (8_192_usize, 8_usize)
        } else {
            (65_536_usize, 120_usize)
        };

        let problem = Q4GemvProblem::deterministic(rows, DEFAULT_K, threads);
        let (y, elapsed_s) = run_cpu_q4_gemv_passes(&problem, threads, passes, isa);
        black_box(y[0]);

        let total_bytes = (problem.weight_bytes_per_pass() as f64) * (passes as f64);
        let metrics = compute_decode_metrics(total_bytes, elapsed_s);
        let check = verify_q4_gemv_output(&problem, &y, CPU_REL_ERR_LIMIT, MAX_VERIFIED_ROWS);

        let mut attributes = BTreeMap::new();
        attributes.insert("simd_isa".into(), isa.as_str().into());
        attributes.insert("model_profile".into(), MODEL_PROFILE_8B_Q4.into());

        let mut extra_metrics = BTreeMap::new();
        extra_metrics.insert(
            "effective_bandwidth_gb_s".into(),
            metrics.effective_bandwidth_gb_s,
        );
        extra_metrics.insert("tpot_ms".into(), metrics.tpot_ms);
        extra_metrics.insert("model_weight_gb".into(), MODEL_8B_Q4_GB);
        extra_metrics.insert("residual_rel_err".into(), check.residual_rel_err);

        IterationMeasurement {
            value: metrics.tokens_per_sec,
            checksum: Some(format!(
                "wsum={:.4} (rel_err={:.2e}, checked={}, isa={})",
                check.checksum_sum,
                check.residual_rel_err,
                check.checked_rows,
                isa.as_str()
            )),
            verification_ok: check.passed,
            expected_checksum: Some(format!("rel_err<{CPU_REL_ERR_LIMIT:.0e}")),
            series_points: Vec::new(),
            attributes,
            extra_metrics,
        }
    }
}

/// Runs `passes` full GEMV sweeps on CPU using double-`Barrier` + `AtomicUsize` dynamic row-chunk
/// scheduling to eliminate multi-thread tail-latency jitter across 32+ logical threads.
pub fn run_cpu_q4_gemv_passes(
    problem: &Q4GemvProblem,
    threads: usize,
    passes: usize,
    requested_isa: SimdIsa,
) -> (Vec<f32>, f64) {
    let isa = requested_isa.resolve_supported();
    let rows = problem.rows;
    if rows == 0 || passes == 0 {
        return (vec![0.0_f32; rows], 1e-9);
    }

    let workers = threads.clamp(1, rows);
    if workers == 1 {
        let mut y = vec![0.0_f32; rows];
        let start = Instant::now();
        for _ in 0..passes {
            let p = black_box(problem);
            for (row, out) in y.iter_mut().enumerate() {
                *out = dot_q4_row_dispatch(p, row, isa);
            }
            black_box(y[0]);
        }
        return (y, start.elapsed().as_secs_f64().max(1e-9));
    }

    let y_bits: Vec<AtomicU32> = (0..rows).map(|_| AtomicU32::new(0)).collect();
    let next_row = AtomicUsize::new(0);
    let pass_start_barrier = Barrier::new(workers);
    let pass_end_barrier = Barrier::new(workers);
    let mut elapsed_s = 1e-9_f64;

    thread::scope(|s| {
        let mut handles = Vec::with_capacity(workers);
        for _ in 0..workers {
            let y_ref = &y_bits;
            let next_ref = &next_row;
            let start_bar = &pass_start_barrier;
            let end_bar = &pass_end_barrier;
            handles.push(s.spawn(move || -> Option<f64> {
                let is_timer = start_bar.wait().is_leader();
                let t0 = is_timer.then(Instant::now);

                for _ in 0..passes {
                    let p = black_box(problem);
                    loop {
                        let start = next_ref.fetch_add(CPU_ROW_CHUNK, Ordering::Relaxed);
                        if start >= rows {
                            break;
                        }
                        let end = (start + CPU_ROW_CHUNK).min(rows);
                        for (offset, cell) in y_ref[start..end].iter().enumerate() {
                            let val = dot_q4_row_dispatch(p, start + offset, isa);
                            cell.store(val.to_bits(), Ordering::Relaxed);
                        }
                    }

                    if end_bar.wait().is_leader() {
                        next_ref.store(0, Ordering::Relaxed);
                        black_box(y_ref[0].load(Ordering::Relaxed));
                    }
                    start_bar.wait();
                }

                t0.map(|t| t.elapsed().as_secs_f64().max(1e-9))
            }));
        }

        for h in handles {
            if let Ok(Some(dt)) = h.join() {
                elapsed_s = dt;
            }
        }
    });

    let y = y_bits
        .into_iter()
        .map(|cell| f32::from_bits(cell.into_inner()))
        .collect();
    (y, elapsed_s)
}

#[inline]
fn dot_q4_row_dispatch(problem: &Q4GemvProblem, row: usize, isa: SimdIsa) -> f32 {
    let bpr = problem.blocks_per_row;
    let base = row * bpr;
    let q_row = &problem.quants[base..base + bpr];
    let s_row = &problem.scales[base..base + bpr];
    let x = &problem.x;

    match isa {
        #[cfg(target_arch = "x86_64")]
        SimdIsa::Avx512f => {
            debug_assert!(SimdIsa::Avx512f.is_supported());
            debug_assert_eq!(q_row.len(), s_row.len());
            debug_assert!(x.len() >= q_row.len() * Q4_GROUP_SIZE);
            // SAFETY: CPU support for `avx512f` was verified by `resolve_supported()` and slice
            // bounds hold by `Q4GemvProblem::deterministic` invariants (`x.len() == bpr * 32`).
            unsafe { dot_q4_row_avx512(q_row, s_row, x) }
        }
        #[cfg(target_arch = "x86_64")]
        SimdIsa::Avx2Fma => {
            debug_assert!(SimdIsa::Avx2Fma.is_supported());
            debug_assert_eq!(q_row.len(), s_row.len());
            debug_assert!(x.len() >= q_row.len() * Q4_GROUP_SIZE);
            // SAFETY: CPU support for `avx2`+`fma` was verified by `resolve_supported()` and
            // slice bounds hold by `Q4GemvProblem::deterministic` invariants.
            unsafe { dot_q4_row_avx2(q_row, s_row, x) }
        }
        _ => dot_q4_row_scalar(q_row, s_row, x),
    }
}

fn dot_q4_row_scalar(q_row: &[[u32; 4]], s_row: &[f32], x: &[f32]) -> f32 {
    let mut acc = 0.0_f32;
    for (b, (&words, &scale)) in q_row.iter().zip(s_row.iter()).enumerate() {
        let x_blk = &x[b * Q4_GROUP_SIZE..(b + 1) * Q4_GROUP_SIZE];
        let mut bdot = 0.0_f32;
        for (w, &word) in words.iter().enumerate() {
            for byte_idx in 0..4 {
                let byte = (word >> (byte_idx * 8)) & 0xFF;
                let lo = ((byte & 0x0F) as i32 - 8) as f32;
                let hi = (((byte >> 4) & 0x0F) as i32 - 8) as f32;
                let idx = w * 4 + byte_idx;
                bdot = lo.mul_add(x_blk[idx], bdot);
                bdot = hi.mul_add(x_blk[idx + 16], bdot);
            }
        }
        acc = bdot.mul_add(scale, acc);
    }
    acc
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2,fma")]
unsafe fn dot_q4_row_avx2(q_row: &[[u32; 4]], s_row: &[f32], x: &[f32]) -> f32 {
    use std::arch::x86_64::{
        __m128i, _mm_add_ps, _mm_add_ss, _mm_and_si128, _mm_cvtss_f32, _mm_loadu_si128,
        _mm_movehl_ps, _mm_set1_epi8, _mm_shuffle_ps, _mm_srli_epi16, _mm_srli_si128, _mm_sub_epi8,
        _mm256_castps256_ps128, _mm256_cvtepi8_epi32, _mm256_cvtepi32_ps, _mm256_extractf128_ps,
        _mm256_fmadd_ps, _mm256_loadu_ps, _mm256_mul_ps, _mm256_set1_ps, _mm256_setzero_ps,
    };

    let q_ptr = q_row.as_ptr();
    let s_ptr = s_row.as_ptr();
    let x_ptr = x.as_ptr();
    let blocks = q_row.len();

    let mask_0f = _mm_set1_epi8(0x0F);
    let bias_8 = _mm_set1_epi8(8);
    let mut acc = _mm256_setzero_ps();

    for b in 0..blocks {
        // SAFETY: `b < blocks`, `s_row.len() == blocks`, and `x.len() >= blocks * 32`.
        unsafe {
            let raw = _mm_loadu_si128(q_ptr.add(b) as *const __m128i);
            let lo_i8 = _mm_sub_epi8(_mm_and_si128(raw, mask_0f), bias_8);
            let hi_i8 = _mm_sub_epi8(_mm_and_si128(_mm_srli_epi16::<4>(raw), mask_0f), bias_8);

            let w0 = _mm256_cvtepi32_ps(_mm256_cvtepi8_epi32(lo_i8));
            let w1 = _mm256_cvtepi32_ps(_mm256_cvtepi8_epi32(_mm_srli_si128::<8>(lo_i8)));
            let w2 = _mm256_cvtepi32_ps(_mm256_cvtepi8_epi32(hi_i8));
            let w3 = _mm256_cvtepi32_ps(_mm256_cvtepi8_epi32(_mm_srli_si128::<8>(hi_i8)));

            let xp = x_ptr.add(b * Q4_GROUP_SIZE);
            let mut bdot = _mm256_mul_ps(w0, _mm256_loadu_ps(xp));
            bdot = _mm256_fmadd_ps(w1, _mm256_loadu_ps(xp.add(8)), bdot);
            bdot = _mm256_fmadd_ps(w2, _mm256_loadu_ps(xp.add(16)), bdot);
            bdot = _mm256_fmadd_ps(w3, _mm256_loadu_ps(xp.add(24)), bdot);

            let sv = _mm256_set1_ps(*s_ptr.add(b));
            acc = _mm256_fmadd_ps(bdot, sv, acc);
        }
    }

    let hi = _mm256_extractf128_ps::<1>(acc);
    let lo = _mm256_castps256_ps128(acc);
    let sum4 = _mm_add_ps(lo, hi);
    let sum2 = _mm_add_ps(sum4, _mm_movehl_ps(sum4, sum4));
    let sum1 = _mm_add_ss(sum2, _mm_shuffle_ps::<0x55>(sum2, sum2));
    _mm_cvtss_f32(sum1)
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx512f")]
unsafe fn dot_q4_row_avx512(q_row: &[[u32; 4]], s_row: &[f32], x: &[f32]) -> f32 {
    use std::arch::x86_64::{
        __m128i, _mm_and_si128, _mm_loadu_si128, _mm_set1_epi8, _mm_srli_epi16, _mm_sub_epi8,
        _mm512_cvtepi8_epi32, _mm512_cvtepi32_ps, _mm512_fmadd_ps, _mm512_loadu_ps, _mm512_mul_ps,
        _mm512_reduce_add_ps, _mm512_set1_ps, _mm512_setzero_ps,
    };

    let q_ptr = q_row.as_ptr();
    let s_ptr = s_row.as_ptr();
    let x_ptr = x.as_ptr();
    let blocks = q_row.len();

    let mask_0f = _mm_set1_epi8(0x0F);
    let bias_8 = _mm_set1_epi8(8);
    let mut acc = _mm512_setzero_ps();

    for b in 0..blocks {
        // SAFETY: `b < blocks`, `s_row.len() == blocks`, and `x.len() >= blocks * 32`.
        unsafe {
            let raw = _mm_loadu_si128(q_ptr.add(b) as *const __m128i);
            let lo_i8 = _mm_sub_epi8(_mm_and_si128(raw, mask_0f), bias_8);
            let hi_i8 = _mm_sub_epi8(_mm_and_si128(_mm_srli_epi16::<4>(raw), mask_0f), bias_8);

            let w_lo = _mm512_cvtepi32_ps(_mm512_cvtepi8_epi32(lo_i8));
            let w_hi = _mm512_cvtepi32_ps(_mm512_cvtepi8_epi32(hi_i8));

            let xp = x_ptr.add(b * Q4_GROUP_SIZE);
            let mut bdot = _mm512_mul_ps(w_lo, _mm512_loadu_ps(xp));
            bdot = _mm512_fmadd_ps(w_hi, _mm512_loadu_ps(xp.add(16)), bdot);

            let sv = _mm512_set1_ps(*s_ptr.add(b));
            acc = _mm512_fmadd_ps(bdot, sv, acc);
        }
    }

    _mm512_reduce_add_ps(acc)
}

// ---------------------------------------------------------------------------
// GPU Workload: llm.decode_q4_gpu.v1
// ---------------------------------------------------------------------------

/// GPU VRAM-bandwidth-bound simulated 8B Q4_0 LLM decode GEMV workload (`wgpu` compute).
pub struct LlmDecodeQ4GpuWorkload;

impl Workload for LlmDecodeQ4GpuWorkload {
    fn id(&self) -> &'static str {
        "llm.decode_q4_gpu.v1"
    }

    fn display_name(&self) -> &'static str {
        "LLM Decode 8B Q4_0 GEMV (GPU VRAM)"
    }

    fn subsystem(&self) -> Subsystem {
        Subsystem::Gpu
    }

    fn unit(&self) -> MetricUnit {
        MetricUnit::TokensPerSec
    }

    fn direction(&self) -> ScoreDirection {
        ScoreDirection::HigherIsBetter
    }

    fn reference_value(&self) -> f64 {
        crate::baseline_reference_value(self.id())
    }

    fn run_warmup(&self, config: &RunConfig) {
        let warmup_cfg = RunConfig {
            quick: true,
            ..config.clone()
        };
        black_box(self.run_iteration(&warmup_cfg).value);
    }

    fn run_iteration(&self, config: &RunConfig) -> IterationMeasurement {
        let ctx = match get_or_init_gpu_context(config.gpu_adapter_filter.as_deref()) {
            Ok(ctx) => ctx,
            Err(reason) => return unavailable_gpu_measurement(&reason),
        };
        match run_llm_decode_gpu(&ctx, config) {
            Ok(measurement) => measurement,
            Err(err) => gpu_runtime_error_measurement(&ctx, "llm_decode_q4_gpu", &err),
        }
    }
}

fn clamp_gpu_decode_rows(ctx: &GpuContext, quick: bool) -> usize {
    // 1024 rows @ K=8192 -> 4 MiB quants + 1 MiB scales = 5 MiB total weights.
    // Normal target: 49,152 rows -> 192 MiB quants + 48 MiB scales = 240 MiB (> GPU L2).
    // Quick target :  7,168 rows ->  28 MiB quants +  7 MiB scales =  35 MiB.
    let target_rows: usize = if quick { 7_168 } else { 49_152 };
    let max_binding = ctx
        .limits
        .max_storage_buffer_binding_size
        .min(ctx.limits.max_buffer_size);
    let bytes_per_row_quants = (DEFAULT_BLOCKS_PER_ROW * 16) as u64;
    let max_rows = (max_binding / bytes_per_row_quants) as usize;
    let clamped = target_rows.min(max_rows);
    let aligned = (clamped / 256) * 256;
    aligned.max(256).min(max_rows.max(1))
}

fn dispatch_grid_2d(total_workgroups: u32, max_per_dim: u32) -> (u32, u32) {
    let cap = max_per_dim.max(1);
    if total_workgroups <= cap {
        (total_workgroups.max(1), 1)
    } else {
        let wg_x = cap.min(4096);
        let wg_y = total_workgroups.div_ceil(wg_x);
        (wg_x, wg_y)
    }
}

struct GpuDecodeRun {
    y_host: Vec<f32>,
    elapsed_secs: f64,
    used_timestamp_query: bool,
    total_dispatches: u32,
}

fn execute_gpu_q4_gemv(
    ctx: &GpuContext,
    problem: &Q4GemvProblem,
    chunks: u32,
    dispatches_per_chunk: u32,
) -> Result<GpuDecodeRun, String> {
    let total_workgroups = (problem.rows as u32).div_ceil(16);
    let (wg_x, wg_y) = dispatch_grid_2d(
        total_workgroups,
        ctx.limits.max_compute_workgroups_per_dimension,
    );
    let params = LlmDecodeParams {
        rows: problem.rows as u32,
        blocks_per_row: problem.blocks_per_row as u32,
        wg_x,
        _pad: 0,
    };

    let params_buf = ctx
        .device
        .create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("llm-q4-params"),
            contents: bytemuck::bytes_of(&params),
            usage: wgpu::BufferUsages::UNIFORM,
        });
    let quants_buf = ctx
        .device
        .create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("llm-q4-quants"),
            contents: bytemuck::cast_slice(&problem.quants),
            usage: wgpu::BufferUsages::STORAGE,
        });
    let scales_buf = ctx
        .device
        .create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("llm-q4-scales"),
            contents: bytemuck::cast_slice(&problem.scales),
            usage: wgpu::BufferUsages::STORAGE,
        });
    let x_buf = ctx
        .device
        .create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("llm-q4-x"),
            contents: bytemuck::cast_slice(&problem.x),
            usage: wgpu::BufferUsages::STORAGE,
        });
    let y_buf = ctx.device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("llm-q4-y"),
        size: (problem.rows * std::mem::size_of::<f32>()) as u64,
        usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC,
        mapped_at_creation: false,
    });

    let shader = ctx
        .device
        .create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("llm-decode-q4-shader"),
            source: wgpu::ShaderSource::Wgsl(LLM_DECODE_Q4_WGSL.into()),
        });
    let pipeline = ctx
        .device
        .create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
            label: Some("llm-decode-q4-pipeline"),
            layout: None,
            module: &shader,
            entry_point: Some("main"),
            compilation_options: wgpu::PipelineCompilationOptions::default(),
            cache: None,
        });
    let bind_group = ctx.device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("llm-decode-q4-bg"),
        layout: &pipeline.get_bind_group_layout(0),
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: params_buf.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: quants_buf.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 2,
                resource: scales_buf.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 3,
                resource: x_buf.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 4,
                resource: y_buf.as_entire_binding(),
            },
        ],
    });

    let ts = TimestampQueryHelper::new(ctx, "llm-decode-q4-ts");
    let mut total_secs = 0.0_f64;
    let mut all_used_ts = ts.is_some();

    for _ in 0..chunks {
        let (secs, used_ts) = ctx.time_compute_pass("llm-decode-q4-pass", ts.as_ref(), |pass| {
            pass.set_pipeline(&pipeline);
            pass.set_bind_group(0, &bind_group, &[]);
            for _ in 0..dispatches_per_chunk {
                pass.dispatch_workgroups(wg_x, wg_y, 1);
            }
        })?;
        total_secs += secs;
        all_used_ts &= used_ts;
    }

    let y_host = ctx.read_buffer_f32(&y_buf, 0, problem.rows)?;
    Ok(GpuDecodeRun {
        y_host,
        elapsed_secs: total_secs,
        used_timestamp_query: all_used_ts,
        total_dispatches: chunks * dispatches_per_chunk,
    })
}

fn run_llm_decode_gpu(
    ctx: &GpuContext,
    config: &RunConfig,
) -> Result<IterationMeasurement, String> {
    let rows = clamp_gpu_decode_rows(ctx, config.quick);
    let init_threads = thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(4);
    let problem = Q4GemvProblem::deterministic(rows, DEFAULT_K, init_threads);

    // Keep each compute pass chunk well inside Windows TDR (<2s even on low-bandwidth iGPUs).
    let (chunks, dispatches_per_chunk) = if config.quick {
        (1_u32, 4_u32)
    } else {
        (12_u32, 8_u32)
    };
    let run = execute_gpu_q4_gemv(ctx, &problem, chunks, dispatches_per_chunk)?;
    black_box(run.y_host[0]);

    let total_bytes = (problem.weight_bytes_per_pass() as f64) * f64::from(run.total_dispatches);
    let metrics = compute_decode_metrics(total_bytes, run.elapsed_secs);
    let check = verify_q4_gemv_output(&problem, &run.y_host, GPU_REL_ERR_LIMIT, MAX_VERIFIED_ROWS);

    let mut attributes = ctx.base_attributes(run.used_timestamp_query);
    attributes.insert("model_profile".into(), MODEL_PROFILE_8B_Q4.into());

    let mut extra_metrics = BTreeMap::new();
    extra_metrics.insert(
        "effective_bandwidth_gb_s".into(),
        metrics.effective_bandwidth_gb_s,
    );
    extra_metrics.insert("tpot_ms".into(), metrics.tpot_ms);
    extra_metrics.insert("model_weight_gb".into(), MODEL_8B_Q4_GB);
    extra_metrics.insert("residual_rel_err".into(), check.residual_rel_err);

    Ok(IterationMeasurement {
        value: metrics.tokens_per_sec,
        checksum: Some(format!(
            "wsum={:.4} (rel_err={:.2e}, checked={})",
            check.checksum_sum, check.residual_rel_err, check.checked_rows
        )),
        verification_ok: check.passed,
        expected_checksum: Some(format!("rel_err<{GPU_REL_ERR_LIMIT:.0e}")),
        series_points: Vec::new(),
        attributes,
        extra_metrics,
    })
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
fn lcg_step(state: &mut u64) -> u64 {
    *state = state
        .wrapping_mul(6_364_136_223_846_793_005)
        .wrapping_add(1_442_695_040_888_963_407);
    *state
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::execute_workload;
    use crate::simd::supported_isas;
    use caliper_core::VerificationStatus;

    #[test]
    fn q4_block_pack_unpack_roundtrip_matches_scalar_reference() {
        let mut nibbles = [0_u8; Q4_GROUP_SIZE];
        for (i, slot) in nibbles.iter_mut().enumerate() {
            *slot = ((i * 7 + 3) & 0x0F) as u8;
        }
        let scale = 0.0625_f32;
        let packed = pack_q4_block(&nibbles);
        let unpacked = unpack_q4_block(packed, scale);
        for i in 0..Q4_GROUP_SIZE {
            let expected = (i32::from(nibbles[i]) - 8) as f32 * scale;
            assert_eq!(unpacked[i], expected, "mismatch at weight {i}");
        }

        // Single-row single-block problem must match explicit dot(unpacked, x).
        let x: Vec<f32> = (0..Q4_GROUP_SIZE)
            .map(|i| ((i as f32) - 15.5) * 0.03125)
            .collect();
        let problem = Q4GemvProblem {
            rows: 1,
            k: Q4_GROUP_SIZE,
            blocks_per_row: 1,
            quants: vec![packed],
            scales: vec![scale],
            x: x.clone(),
        };
        let manual_dot: f64 = unpacked
            .iter()
            .zip(x.iter())
            .map(|(&w, &xv)| f64::from(w) * f64::from(xv))
            .sum();
        let ref_dot = scalar_reference_gemv_row(&problem, 0);
        assert!(
            (manual_dot - ref_dot).abs() < 1e-12,
            "manual={manual_dot}, ref={ref_dot}"
        );
    }

    #[test]
    fn decode_throughput_conversion_matches_8b_q4_physics() {
        // 45.2 GB/s effective bandwidth => exactly 10.0 tok/s => 100.0 ms TPOT.
        let m = compute_decode_metrics(45_200_000_000.0, 1.0);
        assert!((m.effective_bandwidth_gb_s - 45.2).abs() < 1e-12);
        assert!((m.tokens_per_sec - 10.0).abs() < 1e-12);
        assert!((m.tpot_ms - 100.0).abs() < 1e-12);

        // 452.0 GB/s effective bandwidth over 0.5s (226 GB read) => 100.0 tok/s => 10.0 ms TPOT.
        let m_gpu = compute_decode_metrics(226_000_000_000.0, 0.5);
        assert!((m_gpu.effective_bandwidth_gb_s - 452.0).abs() < 1e-12);
        assert!((m_gpu.tokens_per_sec - 100.0).abs() < 1e-12);
        assert!((m_gpu.tpot_ms - 10.0).abs() < 1e-12);
    }

    #[test]
    fn cpu_cross_isa_q4_gemv_matches_within_1e_5_and_catches_perturbation() {
        let problem = Q4GemvProblem::deterministic(256, 1024, 2);
        let reference = scalar_reference_gemv(&problem);

        let (scalar_y, _) = run_cpu_q4_gemv_passes(&problem, 2, 2, SimdIsa::Scalar);
        let scalar_check = verify_q4_gemv_output(&problem, &scalar_y, 1e-5, 512);
        assert!(
            scalar_check.passed,
            "scalar check failed: rel_err={:e}",
            scalar_check.residual_rel_err
        );
        assert_eq!(scalar_check.checked_rows, 256);

        for isa in supported_isas() {
            let (isa_y, _) = run_cpu_q4_gemv_passes(&problem, 4, 2, isa);
            let check = verify_q4_gemv_output(&problem, &isa_y, 1e-5, 512);
            assert!(
                check.passed,
                "{} check failed: rel_err={:e}",
                isa.as_str(),
                check.residual_rel_err
            );

            let mut max_rel_diff = 0.0_f64;
            for ((&a, &b), &r) in scalar_y.iter().zip(isa_y.iter()).zip(reference.iter()) {
                let diff = (f64::from(a) - f64::from(b)).abs() / f64::from(r).abs().max(1.0);
                if diff > max_rel_diff {
                    max_rel_diff = diff;
                }
            }
            assert!(
                max_rel_diff < 1e-5,
                "scalar vs {} max rel diff = {max_rel_diff:e}",
                isa.as_str()
            );
        }

        // Injecting a perturbation or NaN must fail verification immediately.
        let mut corrupted = scalar_y.clone();
        corrupted[137] += 1e-2;
        let bad_check = verify_q4_gemv_output(&problem, &corrupted, CPU_REL_ERR_LIMIT, 512);
        assert!(!bad_check.passed);

        let mut nan_y = scalar_y;
        nan_y[19] = f32::NAN;
        assert!(!verify_q4_gemv_output(&problem, &nan_y, CPU_REL_ERR_LIMIT, 512).passed);
    }

    #[test]
    fn gpu_q4_gemv_matches_cpu_reference_within_1e_3_or_degrades_gracefully() {
        let Ok(ctx) = get_or_init_gpu_context(None) else {
            let cfg = RunConfig {
                iterations: 1,
                quick: true,
                cooldown_ms: 0,
                ..RunConfig::default()
            };
            let res = execute_workload(&LlmDecodeQ4GpuWorkload, &cfg);
            assert_eq!(
                res.attributes.get("gpu_status").map(String::as_str),
                Some("unavailable")
            );
            assert!(matches!(
                res.verification,
                VerificationStatus::NotApplicable
            ));
            return;
        };

        let problem = Q4GemvProblem::deterministic(256, 2048, 2);
        let run = execute_gpu_q4_gemv(&ctx, &problem, 1, 2).expect("GPU Q4 GEMV execution");
        let check = verify_q4_gemv_output(&problem, &run.y_host, GPU_REL_ERR_LIMIT, 512);
        assert!(
            check.passed,
            "GPU Q4 GEMV failed verification: rel_err={:e}",
            check.residual_rel_err
        );
        assert_eq!(check.checked_rows, 256);

        // Perturbed GPU output must trigger failure.
        let mut corrupted = run.y_host;
        corrupted[42] += 0.25;
        let bad = verify_q4_gemv_output(&problem, &corrupted, GPU_REL_ERR_LIMIT, 512);
        assert!(!bad.passed);
    }

    #[test]
    fn quick_cpu_and_gpu_llm_decode_workloads_execute_end_to_end() {
        let cfg = RunConfig {
            iterations: 1,
            quick: true,
            cooldown_ms: 0,
            threads_override: Some(4),
            ..RunConfig::default()
        };

        let cpu_res = execute_workload(&LlmDecodeQ4CpuWorkload, &cfg);
        assert!(matches!(
            cpu_res.verification,
            VerificationStatus::Passed { .. }
        ));
        assert!(cpu_res.summary.primary() > 0.0);
        assert_eq!(
            cpu_res.attributes.get("model_profile").map(String::as_str),
            Some(MODEL_PROFILE_8B_Q4)
        );
        assert!(cpu_res.attributes.contains_key("simd_isa"));
        assert!(cpu_res.extra_metrics["effective_bandwidth_gb_s"] > 0.0);
        assert!(cpu_res.extra_metrics["tpot_ms"] > 0.0);
        assert!((cpu_res.extra_metrics["model_weight_gb"] - MODEL_8B_Q4_GB).abs() < 1e-12);
        assert!(cpu_res.extra_metrics["residual_rel_err"] < CPU_REL_ERR_LIMIT);

        let gpu_res = execute_workload(&LlmDecodeQ4GpuWorkload, &cfg);
        if gpu_res.attributes.get("gpu_status").map(String::as_str) == Some("unavailable") {
            assert!(matches!(
                gpu_res.verification,
                VerificationStatus::NotApplicable
            ));
        } else {
            assert!(matches!(
                gpu_res.verification,
                VerificationStatus::Passed { .. }
            ));
            assert!(gpu_res.summary.primary() > 0.0);
            assert_eq!(
                gpu_res.attributes.get("model_profile").map(String::as_str),
                Some(MODEL_PROFILE_8B_Q4)
            );
            assert!(gpu_res.attributes.contains_key("gpu_adapter"));
            assert!(gpu_res.extra_metrics["effective_bandwidth_gb_s"] > 0.0);
            assert!(gpu_res.extra_metrics["tpot_ms"] > 0.0);
            assert!((gpu_res.extra_metrics["model_weight_gb"] - MODEL_8B_Q4_GB).abs() < 1e-12);
            assert!(gpu_res.extra_metrics["residual_rel_err"] < GPU_REL_ERR_LIMIT);
        }
    }
}
