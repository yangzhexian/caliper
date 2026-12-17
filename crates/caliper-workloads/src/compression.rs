use crate::{IterationMeasurement, RunConfig, Workload};
use caliper_core::{MetricUnit, ScoreDirection, SeriesPoint, Subsystem};
use std::collections::BTreeMap;
use std::hint::black_box;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Barrier, OnceLock};
use std::thread;
use std::time::{Duration, Instant};

const BLOCK_SIZE: usize = 64 * 1024;
const BLOCK_POOL_COUNT: usize = 16;
const SRC_HASH_SEED: u64 = 0x9E37_79B9_7F4A_7C15;

const LZ4_HASH_BITS: usize = 12;
const LZ4_HASH_SIZE: usize = 1 << LZ4_HASH_BITS;
const LZ4_MIN_MATCH: usize = 4;
const LZ4_MAX_DISTANCE: usize = 65_535;
const LZ4_MFLIMIT: usize = 12;
const LZ4_LAST_LITERALS: usize = 5;

const NORMAL_BLOCKS_PER_THREAD: usize = 10_240;
const QUICK_BLOCKS_PER_THREAD: usize = 32;

const DEFAULT_SOAK_SECS: u64 = 180;
const QUICK_SOAK_SECS: u64 = 4;
const NORMAL_WARMUP_MS: u64 = 1500;
const QUICK_WARMUP_MS: u64 = 200;

/// Multi-threaded LZ4 block compression + 64-bit integer mixing hash workload with
/// byte-exact round-trip decompression verification.
pub struct CompressionMixWorkload;

impl Workload for CompressionMixWorkload {
    fn id(&self) -> &'static str {
        "cpu.compression_mix.v1"
    }

    fn display_name(&self) -> &'static str {
        "CPU Multi-Core Compression + Hash Mix (LZ4)"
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
        crate::baseline_reference_value(self.id())
    }

    fn run_iteration(&self, config: &RunConfig) -> IterationMeasurement {
        let pool = shared_block_pool();
        let workers = resolve_threads(config);
        let blocks_per_thread = if config.quick {
            QUICK_BLOCKS_PER_THREAD
        } else {
            NORMAL_BLOCKS_PER_THREAD
        };
        let total_blocks = blocks_per_thread * workers;
        let run = execute_compression_batch(pool, workers, total_blocks);
        let mb_per_sec = (run.raw_bytes as f64) / run.elapsed_s / 1e6;
        let ratio = if run.comp_bytes > 0 {
            (run.raw_bytes as f64) / (run.comp_bytes as f64)
        } else {
            0.0
        };
        let verification_ok = run.all_ok && run.raw_bytes > 0 && run.comp_bytes > 0;

        let mut extra_metrics = BTreeMap::new();
        extra_metrics.insert("compression_ratio".into(), ratio);
        extra_metrics.insert("threads".into(), workers as f64);

        IterationMeasurement {
            checksum: Some(format!(
                "digest={:016x}, ratio={ratio:.2}x, blocks={total_blocks}",
                run.digest
            )),
            verification_ok,
            expected_checksum: Some("roundtrip=exact, src_digest=match".into()),
            extra_metrics,
            ..IterationMeasurement::new(mb_per_sec)
        }
    }
}

/// Fixed-duration sustained thermal soak workload driving continuous multi-threaded
/// LZ4 compression + integer hashing + round-trip verification across time windows,
/// reporting throughput time series and Thermal Throttle Index (TTI) decay.
pub struct ThermalSoakWorkload;

impl Workload for ThermalSoakWorkload {
    fn id(&self) -> &'static str {
        "cpu.thermal_soak.v1"
    }

    fn display_name(&self) -> &'static str {
        "CPU Sustained Thermal Soak (Compression + Hash)"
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
        crate::baseline_reference_value(self.id())
    }

    fn is_sustained(&self) -> bool {
        true
    }

    fn run_warmup(&self, config: &RunConfig) {
        let pool = shared_block_pool();
        let workers = resolve_threads(config);
        let warmup_ms = if config.quick {
            QUICK_WARMUP_MS
        } else {
            NORMAL_WARMUP_MS
        };
        let warmup_win = [SoakWindowSpec {
            label: "warmup".into(),
            end_secs: (warmup_ms as f64) / 1000.0,
            duration_ms: warmup_ms,
        }];
        let outcome = execute_thermal_soak_windows(pool, workers, &warmup_win);
        black_box(outcome.digest ^ outcome.total_raw_bytes);
    }

    fn run_iteration(&self, config: &RunConfig) -> IterationMeasurement {
        let pool = shared_block_pool();
        let workers = resolve_threads(config);
        let total_secs = resolve_soak_duration_secs(config);
        let windows = plan_soak_windows(total_secs);
        let outcome = execute_thermal_soak_windows(pool, workers, &windows);
        build_thermal_soak_measurement(&outcome, total_secs, workers)
    }
}

#[derive(Debug, Clone)]
pub(crate) struct MultimodalBlockPool {
    pub(crate) blocks: Vec<Vec<u8>>,
    pub(crate) src_hashes: Vec<u64>,
}

impl MultimodalBlockPool {
    pub(crate) fn new(count: usize, block_size: usize) -> Self {
        let mut blocks = Vec::with_capacity(count);
        let mut src_hashes = Vec::with_capacity(count);
        for idx in 0..count {
            let block = generate_multimodal_block(idx as u64, block_size);
            let digest = hash_bytes_mix64(&block, SRC_HASH_SEED);
            blocks.push(block);
            src_hashes.push(digest);
        }
        Self { blocks, src_hashes }
    }
}

fn shared_block_pool() -> &'static MultimodalBlockPool {
    static POOL: OnceLock<MultimodalBlockPool> = OnceLock::new();
    POOL.get_or_init(|| MultimodalBlockPool::new(BLOCK_POOL_COUNT, BLOCK_SIZE))
}

fn resolve_threads(config: &RunConfig) -> usize {
    config
        .threads_override
        .unwrap_or_else(|| {
            thread::available_parallelism()
                .map(|n| n.get())
                .unwrap_or(4)
        })
        .max(1)
}

pub(crate) fn resolve_soak_duration_secs(config: &RunConfig) -> u64 {
    if let Some(secs) = config.soak_duration_secs {
        secs.max(1)
    } else if config.quick {
        QUICK_SOAK_SECS
    } else {
        DEFAULT_SOAK_SECS
    }
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct SoakWindowSpec {
    pub(crate) label: String,
    pub(crate) end_secs: f64,
    pub(crate) duration_ms: u64,
}

/// Partitions a total soak duration into contiguous measurement windows (always `>= 3`).
pub(crate) fn plan_soak_windows(total_secs: u64) -> Vec<SoakWindowSpec> {
    let total = total_secs.max(1);
    if total < 3 {
        let total_ms = total * 1000;
        let base_ms = total_ms / 3;
        let rem_ms = total_ms % 3;
        let mut windows = Vec::with_capacity(3);
        let mut elapsed_ms = 0u64;
        for idx in 0..3 {
            let dur_ms = base_ms + if idx == 2 { rem_ms } else { 0 };
            elapsed_ms += dur_ms;
            let end_secs = (elapsed_ms as f64) / 1000.0;
            windows.push(SoakWindowSpec {
                label: format!("{end_secs:.1}s"),
                end_secs,
                duration_ms: dur_ms,
            });
        }
        return windows;
    }

    if total >= 180 && total.is_multiple_of(60) {
        let count = total / 60;
        return (1..=count)
            .map(|m| SoakWindowSpec {
                label: format!("{m}m"),
                end_secs: (m * 60) as f64,
                duration_ms: 60_000,
            })
            .collect();
    }

    let step_secs = if total >= 45 {
        15
    } else if total >= 15 {
        5
    } else if total >= 9 {
        3
    } else if total >= 6 {
        2
    } else {
        1
    };

    let mut windows = Vec::new();
    let mut start = 0u64;
    while start < total {
        let mut end = (start + step_secs).min(total);
        // Merge a tiny trailing remainder into the final window so every slice stays well-sampled.
        if total > end && (total - end) < (step_secs / 2).max(1) {
            end = total;
        }
        windows.push(SoakWindowSpec {
            label: format!("{start}-{end}s"),
            end_secs: end as f64,
            duration_ms: (end - start) * 1000,
        });
        start = end;
    }
    windows
}

/// Computes Thermal Throttle Index (TTI) percentage:
/// `((first_window - last_window) / first_window) * 100.0`.
/// Positive values indicate performance decay as the system heats up.
pub(crate) fn compute_thermal_throttle_index_pct(first_window: f64, last_window: f64) -> f64 {
    if !first_window.is_finite() || !last_window.is_finite() || first_window <= 0.0 {
        return 0.0;
    }
    ((first_window - last_window) / first_window) * 100.0
}

struct BatchRunOutcome {
    raw_bytes: u64,
    comp_bytes: u64,
    elapsed_s: f64,
    digest: u64,
    all_ok: bool,
}

struct WorkerScratch {
    hash_table: [u32; LZ4_HASH_SIZE],
    compressed: Vec<u8>,
    decompressed: Vec<u8>,
}

impl WorkerScratch {
    fn new(block_size: usize) -> Self {
        Self {
            hash_table: [u32::MAX; LZ4_HASH_SIZE],
            compressed: Vec::with_capacity(block_size + (block_size / 255) + 64),
            decompressed: Vec::with_capacity(block_size),
        }
    }
}

fn process_block_task(
    pool: &MultimodalBlockPool,
    task_id: usize,
    scratch: &mut WorkerScratch,
) -> (u64, u64, u64, bool) {
    let idx = task_id % pool.blocks.len();
    let src = black_box(pool.blocks[idx].as_slice());
    let expected_src_hash = pool.src_hashes[idx];

    lz4_compress_block(src, &mut scratch.compressed, &mut scratch.hash_table);
    let comp_len = scratch.compressed.len() as u64;
    let comp_hash = hash_bytes_mix64(
        black_box(scratch.compressed.as_slice()),
        (task_id as u64).wrapping_mul(0x517C_C1B7_2722_0A95) ^ SRC_HASH_SEED,
    );
    let roundtrip_ok = verify_compressed_roundtrip(
        src,
        &scratch.compressed,
        expected_src_hash,
        &mut scratch.decompressed,
    );
    (src.len() as u64, comp_len, comp_hash, roundtrip_ok)
}

fn execute_compression_batch(
    pool: &MultimodalBlockPool,
    workers: usize,
    total_blocks: usize,
) -> BatchRunOutcome {
    let block_size = pool.blocks.first().map_or(BLOCK_SIZE, Vec::len);
    if workers == 1 {
        let mut scratch = WorkerScratch::new(block_size);
        let mut raw_bytes = 0u64;
        let mut comp_bytes = 0u64;
        let mut digest = 0u64;
        let mut all_ok = true;

        let start = Instant::now();
        for task_id in 0..total_blocks {
            let (raw, comp, h, ok) = process_block_task(pool, task_id, &mut scratch);
            raw_bytes += raw;
            comp_bytes += comp;
            digest ^= h.rotate_left((task_id & 63) as u32);
            all_ok &= ok;
        }
        let elapsed_s = start.elapsed().as_secs_f64().max(1e-9);
        black_box(digest);
        return BatchRunOutcome {
            raw_bytes,
            comp_bytes,
            elapsed_s,
            digest,
            all_ok,
        };
    }

    let next_block = AtomicUsize::new(0);
    let start_barrier = Barrier::new(workers + 1);
    let end_barrier = Barrier::new(workers + 1);
    let mut worker_stats = vec![(0u64, 0u64, 0u64, true); workers];
    let mut elapsed_s = 1e-9_f64;

    thread::scope(|s| {
        let next_ref = &next_block;
        let start_b = &start_barrier;
        let end_b = &end_barrier;

        for slot in &mut worker_stats {
            s.spawn(move || {
                let mut scratch = WorkerScratch::new(block_size);
                let mut raw_bytes = 0u64;
                let mut comp_bytes = 0u64;
                let mut digest = 0u64;
                let mut local_ok = true;

                start_b.wait();
                loop {
                    let task_id = next_ref.fetch_add(1, Ordering::Relaxed);
                    if task_id >= total_blocks {
                        break;
                    }
                    let (raw, comp, h, ok) = process_block_task(pool, task_id, &mut scratch);
                    raw_bytes += raw;
                    comp_bytes += comp;
                    digest ^= h.rotate_left((task_id & 63) as u32);
                    local_ok &= ok;
                }
                black_box(digest);
                *slot = (raw_bytes, comp_bytes, digest, local_ok);
                end_b.wait();
            });
        }

        start_barrier.wait();
        let start = Instant::now();
        end_barrier.wait();
        elapsed_s = start.elapsed().as_secs_f64().max(1e-9);
    });

    let mut raw_bytes = 0u64;
    let mut comp_bytes = 0u64;
    let mut digest = 0u64;
    let mut all_ok = true;
    for (r, c, d, ok) in worker_stats {
        raw_bytes += r;
        comp_bytes += c;
        digest ^= d;
        all_ok &= ok;
    }

    BatchRunOutcome {
        raw_bytes,
        comp_bytes,
        elapsed_s,
        digest,
        all_ok,
    }
}

struct WindowSample {
    label: String,
    end_secs: f64,
    mb_per_sec: f64,
}

struct ThermalSoakOutcome {
    windows: Vec<WindowSample>,
    total_raw_bytes: u64,
    total_comp_bytes: u64,
    total_elapsed_s: f64,
    digest: u64,
    all_ok: bool,
}

fn execute_thermal_soak_windows(
    pool: &MultimodalBlockPool,
    workers: usize,
    specs: &[SoakWindowSpec],
) -> ThermalSoakOutcome {
    let block_size = pool.blocks.first().map_or(BLOCK_SIZE, Vec::len);
    let win_start = Barrier::new(workers + 1);
    let win_end = Barrier::new(workers + 1);
    let stop_window = AtomicBool::new(false);
    let win_raw = AtomicU64::new(0);
    let win_comp = AtomicU64::new(0);
    let win_digest = AtomicU64::new(0);
    let win_ok = AtomicBool::new(true);

    let mut samples = Vec::with_capacity(specs.len());
    let mut total_raw = 0u64;
    let mut total_comp = 0u64;
    let mut total_elapsed_s = 0.0_f64;
    let mut combined_digest = 0u64;
    let mut all_ok = true;

    thread::scope(|s| {
        let start_b = &win_start;
        let end_b = &win_end;
        let stop_ref = &stop_window;
        let raw_ref = &win_raw;
        let comp_ref = &win_comp;
        let digest_ref = &win_digest;
        let ok_ref = &win_ok;
        let num_windows = specs.len();

        for worker_id in 0..workers {
            s.spawn(move || {
                let mut scratch = WorkerScratch::new(block_size);
                let mut seq = worker_id.wrapping_mul(17);

                for _ in 0..num_windows {
                    start_b.wait();
                    let mut local_raw = 0u64;
                    let mut local_comp = 0u64;
                    let mut local_digest = 0u64;
                    let mut local_ok = true;

                    loop {
                        let (r, c, h, ok) = process_block_task(pool, seq, &mut scratch);
                        local_raw += r;
                        local_comp += c;
                        local_digest ^= h.rotate_left((seq & 63) as u32);
                        local_ok &= ok;
                        seq = seq.wrapping_add(1);
                        if stop_ref.load(Ordering::Relaxed) {
                            break;
                        }
                    }

                    raw_ref.fetch_add(local_raw, Ordering::Relaxed);
                    comp_ref.fetch_add(local_comp, Ordering::Relaxed);
                    digest_ref.fetch_xor(local_digest, Ordering::Relaxed);
                    if !local_ok {
                        ok_ref.store(false, Ordering::Relaxed);
                    }
                    end_b.wait();
                }
            });
        }

        for spec in specs {
            win_raw.store(0, Ordering::Relaxed);
            win_comp.store(0, Ordering::Relaxed);
            win_digest.store(0, Ordering::Relaxed);
            win_ok.store(true, Ordering::Relaxed);
            stop_window.store(false, Ordering::Release);

            win_start.wait();
            let t0 = Instant::now();
            thread::sleep(Duration::from_millis(spec.duration_ms));
            stop_window.store(true, Ordering::Release);
            win_end.wait();
            let elapsed_s = t0.elapsed().as_secs_f64().max(1e-9);

            let r = win_raw.load(Ordering::Relaxed);
            let c = win_comp.load(Ordering::Relaxed);
            let d = win_digest.load(Ordering::Relaxed);
            let ok = win_ok.load(Ordering::Relaxed);

            total_raw += r;
            total_comp += c;
            total_elapsed_s += elapsed_s;
            combined_digest ^= d;
            all_ok &= ok;

            samples.push(WindowSample {
                label: spec.label.clone(),
                end_secs: spec.end_secs,
                mb_per_sec: (r as f64) / elapsed_s / 1e6,
            });
        }
    });

    ThermalSoakOutcome {
        windows: samples,
        total_raw_bytes: total_raw,
        total_comp_bytes: total_comp,
        total_elapsed_s,
        digest: combined_digest,
        all_ok,
    }
}

fn build_thermal_soak_measurement(
    outcome: &ThermalSoakOutcome,
    planned_soak_secs: u64,
    workers: usize,
) -> IterationMeasurement {
    let series_points: Vec<SeriesPoint> = outcome
        .windows
        .iter()
        .map(|w| SeriesPoint {
            x_label: w.label.clone(),
            x_value: w.end_secs,
            y_value: w.mb_per_sec,
        })
        .collect();

    let first_window = outcome.windows.first().map_or(0.0, |w| w.mb_per_sec);
    let last_window = outcome.windows.last().map_or(0.0, |w| w.mb_per_sec);
    let min_window = outcome
        .windows
        .iter()
        .map(|w| w.mb_per_sec)
        .fold(f64::INFINITY, f64::min);
    let min_window = if min_window.is_finite() {
        min_window
    } else {
        0.0
    };
    let tti_pct = compute_thermal_throttle_index_pct(first_window, last_window);
    let overall_mb_s = if outcome.total_elapsed_s > 0.0 {
        (outcome.total_raw_bytes as f64) / outcome.total_elapsed_s / 1e6
    } else {
        0.0
    };
    let ratio = if outcome.total_comp_bytes > 0 {
        (outcome.total_raw_bytes as f64) / (outcome.total_comp_bytes as f64)
    } else {
        0.0
    };
    let verification_ok =
        outcome.all_ok && outcome.total_raw_bytes > 0 && outcome.total_comp_bytes > 0;

    let mut extra_metrics = BTreeMap::new();
    extra_metrics.insert("thermal_throttle_index_pct".into(), tti_pct);
    extra_metrics.insert("first_window_mb_s".into(), first_window);
    extra_metrics.insert("last_window_mb_s".into(), last_window);
    extra_metrics.insert("min_window_mb_s".into(), min_window);
    extra_metrics.insert("soak_duration_secs".into(), planned_soak_secs as f64);
    extra_metrics.insert("compression_ratio".into(), ratio);
    extra_metrics.insert("threads".into(), workers as f64);

    IterationMeasurement {
        checksum: Some(format!(
            "tti={tti_pct:+.2}%, ratio={ratio:.2}x, digest={:016x}, windows={}",
            outcome.digest,
            series_points.len()
        )),
        verification_ok,
        expected_checksum: Some("roundtrip=exact, src_digest=match".into()),
        series_points,
        extra_metrics,
        ..IterationMeasurement::new(overall_mb_s)
    }
}

/// Generates a deterministic multimodal payload mixing:
/// 1) structured media frame/tile headers,
/// 2) structured ASCII metadata & delta-encoded counters,
/// 3) quantized smooth video residual tiles, and
/// 4) high-entropy SplitMix64 pseudo-random payload (preventing trivial zero/RLE shortcuts).
pub(crate) fn generate_multimodal_block(block_idx: u64, size: usize) -> Vec<u8> {
    let mut out = vec![0u8; size];
    let q = size / 4;
    fill_structured_headers(&mut out[..q], block_idx);
    fill_text_metadata(&mut out[q..2 * q], block_idx);
    fill_video_residual_tiles(&mut out[2 * q..3 * q], block_idx);
    fill_high_entropy_zone(&mut out[3 * q..], block_idx);
    out
}

fn fill_structured_headers(zone: &mut [u8], block_idx: u64) {
    let mut seed = 0x243F_6A88_85A3_08D3_u64 ^ block_idx.wrapping_mul(0x9E37_79B9);
    for (rec_idx, chunk) in zone.chunks_mut(32).enumerate() {
        let template = [
            b'C', b'A', b'L', b'P', 0x01, 0x04, 0x10, 0x00, 0x80, 0x07, 0x38, 0x04, 0x18, 0x00,
            0x20, 0x00, b'F', b'R', b'A', b'M', b'E', b'_', b'H', b'D', 0xAA, 0x55, 0x0F, 0xF0,
            0x00, 0x00, 0x00, 0x00,
        ];
        let copy_len = chunk.len().min(template.len());
        chunk[..copy_len].copy_from_slice(&template[..copy_len]);
        if chunk.len() >= 32 {
            let tile_id = ((rec_idx as u32) ^ ((block_idx as u32) << 8)).to_le_bytes();
            chunk[12..16].copy_from_slice(&tile_id);
            seed = splitmix64(seed ^ (rec_idx as u64));
            let tag = ((seed as u32) & 0x00FF_FFFF).to_le_bytes();
            chunk[28..32].copy_from_slice(&tag);
        }
    }
}

fn fill_text_metadata(zone: &mut [u8], block_idx: u64) {
    let mut pos = 0usize;
    let mut line = 0u32;
    while pos < zone.len() {
        let qp = 18 + ((line.wrapping_add(block_idx as u32)) % 14);
        let mv_x = ((line.wrapping_mul(3) ^ (block_idx as u32)) % 64) as i32 - 32;
        let mv_y = ((line.wrapping_mul(5).wrapping_add(block_idx as u32)) % 64) as i32 - 32;
        let record =
            format!("frame={block_idx:02} mb={line:04} qp={qp:02} mv=({mv_x:+03},{mv_y:+03})\n");
        let bytes = record.as_bytes();
        let take = bytes.len().min(zone.len() - pos);
        zone[pos..pos + take].copy_from_slice(&bytes[..take]);
        pos += take;
        line = line.wrapping_add(1);
    }
}

fn fill_video_residual_tiles(zone: &mut [u8], block_idx: u64) {
    let mut prev = (block_idx.wrapping_mul(29) & 0xFF) as u8;
    for (i, slot) in zone.iter_mut().enumerate() {
        let tile = (i >> 6) as u64;
        let x = (i & 7) as u64;
        let y = ((i >> 3) & 7) as u64;
        let delta =
            ((x.wrapping_mul(3) + y.wrapping_mul(5) + (tile & 3) + (block_idx & 7)) & 7) as u8;
        let next = prev.wrapping_add(delta).wrapping_sub(3);
        *slot = next;
        prev = next;
    }
}

fn fill_high_entropy_zone(zone: &mut [u8], block_idx: u64) {
    let mut state = 0xD1B5_4A32_D192_ED03_u64 ^ block_idx.wrapping_mul(0xBF58_476D_1CE4_E5B9);
    let mut pos = 0usize;
    while pos + 8 <= zone.len() {
        state = splitmix64(state);
        zone[pos..pos + 8].copy_from_slice(&state.to_le_bytes());
        pos += 8;
    }
    if pos < zone.len() {
        state = splitmix64(state);
        let tail = state.to_le_bytes();
        let rem = zone.len() - pos;
        zone[pos..].copy_from_slice(&tail[..rem]);
    }
}

/// Pure-Rust standard LZ4 block compressor with L1-resident 4096-entry hash table.
pub(crate) fn lz4_compress_block(
    src: &[u8],
    dst: &mut Vec<u8>,
    hash_table: &mut [u32; LZ4_HASH_SIZE],
) {
    dst.clear();
    if src.is_empty() {
        return;
    }
    if src.len() < LZ4_MFLIMIT {
        emit_lz4_last_literals(dst, src);
        return;
    }

    hash_table.fill(u32::MAX);
    let mf_limit = src.len() - LZ4_MFLIMIT;
    let match_limit = src.len() - LZ4_LAST_LITERALS;
    let mut anchor = 0usize;
    let mut ip = 0usize;
    let mut miss_streak = 0usize;

    while ip < mf_limit {
        let seq = read_u32_le(src, ip);
        let h = lz4_hash4(seq);
        let cand = hash_table[h] as usize;
        hash_table[h] = ip as u32;

        if cand >= ip || ip - cand > LZ4_MAX_DISTANCE || read_u32_le(src, cand) != seq {
            let step = 1 + (miss_streak >> 6);
            miss_streak += 1;
            ip += step;
            continue;
        }

        miss_streak = 0;
        let match_len = extend_lz4_match(src, cand, ip, match_limit);
        emit_lz4_sequence(dst, &src[anchor..ip], ip - cand, match_len);
        ip += match_len;
        anchor = ip;

        if ip >= 2 && ip < mf_limit {
            let prev_h = lz4_hash4(read_u32_le(src, ip - 2));
            hash_table[prev_h] = (ip - 2) as u32;
        }
    }

    emit_lz4_last_literals(dst, &src[anchor..]);
}

#[inline]
fn read_u32_le(data: &[u8], offset: usize) -> u32 {
    u32::from_le_bytes([
        data[offset],
        data[offset + 1],
        data[offset + 2],
        data[offset + 3],
    ])
}

#[inline]
fn lz4_hash4(seq: u32) -> usize {
    (seq.wrapping_mul(2_654_435_761) >> (32 - LZ4_HASH_BITS)) as usize
}

fn extend_lz4_match(src: &[u8], cand: usize, ip: usize, match_limit: usize) -> usize {
    let mut len = LZ4_MIN_MATCH;
    while ip + len + 8 <= match_limit {
        let a = u64::from_le_bytes(src[cand + len..cand + len + 8].try_into().unwrap());
        let b = u64::from_le_bytes(src[ip + len..ip + len + 8].try_into().unwrap());
        let diff = a ^ b;
        if diff != 0 {
            return len + (diff.trailing_zeros() as usize / 8);
        }
        len += 8;
    }
    while ip + len < match_limit && src[cand + len] == src[ip + len] {
        len += 1;
    }
    len
}

fn emit_lz4_sequence(dst: &mut Vec<u8>, literals: &[u8], offset: usize, match_len: usize) {
    let lit_len = literals.len();
    let match_code = match_len - LZ4_MIN_MATCH;
    let token = ((lit_len.min(15) as u8) << 4) | (match_code.min(15) as u8);
    dst.push(token);
    if lit_len >= 15 {
        write_lz4_ext_len(dst, lit_len - 15);
    }
    dst.extend_from_slice(literals);
    dst.extend_from_slice(&(offset as u16).to_le_bytes());
    if match_code >= 15 {
        write_lz4_ext_len(dst, match_code - 15);
    }
}

fn emit_lz4_last_literals(dst: &mut Vec<u8>, literals: &[u8]) {
    let lit_len = literals.len();
    let token = (lit_len.min(15) as u8) << 4;
    dst.push(token);
    if lit_len >= 15 {
        write_lz4_ext_len(dst, lit_len - 15);
    }
    dst.extend_from_slice(literals);
}

fn write_lz4_ext_len(dst: &mut Vec<u8>, mut rem: usize) {
    while rem >= 255 {
        dst.push(255);
        rem -= 255;
    }
    dst.push(rem as u8);
}

/// Pure-Rust standard LZ4 block decompressor with strict bounds validation.
pub(crate) fn lz4_decompress_block(
    src: &[u8],
    dst: &mut Vec<u8>,
    expected_len: usize,
) -> Result<(), &'static str> {
    dst.clear();
    if src.is_empty() {
        return if expected_len == 0 {
            Ok(())
        } else {
            Err("empty compressed block")
        };
    }

    let mut ip = 0usize;
    while ip < src.len() {
        let token = src[ip];
        ip += 1;

        let mut lit_len = (token >> 4) as usize;
        if lit_len == 15 {
            lit_len += read_lz4_ext_len(src, &mut ip)?;
        }
        if ip.checked_add(lit_len).is_none_or(|end| end > src.len()) {
            return Err("literal slice out of bounds");
        }
        if dst.len() + lit_len > expected_len {
            return Err("decompressed output exceeds expected length");
        }
        dst.extend_from_slice(&src[ip..ip + lit_len]);
        ip += lit_len;

        if ip == src.len() {
            break;
        }

        if ip + 2 > src.len() {
            return Err("truncated match offset");
        }
        let offset = u16::from_le_bytes([src[ip], src[ip + 1]]) as usize;
        ip += 2;
        if offset == 0 || offset > dst.len() {
            return Err("invalid match offset");
        }

        let mut match_len = (token & 0x0F) as usize + LZ4_MIN_MATCH;
        if (token & 0x0F) == 15 {
            match_len += read_lz4_ext_len(src, &mut ip)?;
        }
        if dst.len() + match_len > expected_len {
            return Err("match copy exceeds expected length");
        }

        copy_lz4_match(dst, offset, match_len);
    }

    if dst.len() != expected_len {
        return Err("decompressed length mismatch");
    }
    Ok(())
}

fn read_lz4_ext_len(src: &[u8], ip: &mut usize) -> Result<usize, &'static str> {
    let mut sum = 0usize;
    loop {
        let b = *src.get(*ip).ok_or("truncated extended length")?;
        *ip += 1;
        sum = sum
            .checked_add(b as usize)
            .ok_or("extended length overflow")?;
        if b != 255 {
            return Ok(sum);
        }
    }
}

fn copy_lz4_match(dst: &mut Vec<u8>, offset: usize, match_len: usize) {
    let start = dst.len() - offset;
    if offset >= match_len {
        dst.extend_from_within(start..start + match_len);
    } else {
        for i in 0..match_len {
            let byte = dst[start + i];
            dst.push(byte);
        }
    }
}

/// Byte-exact round-trip verification: decompresses `compressed`, verifies exact byte
/// equality with `src`, and validates the source digest matches `expected_src_hash`.
pub(crate) fn verify_compressed_roundtrip(
    src: &[u8],
    compressed: &[u8],
    expected_src_hash: u64,
    decompressed: &mut Vec<u8>,
) -> bool {
    if lz4_decompress_block(compressed, decompressed, src.len()).is_err() {
        return false;
    }
    if decompressed.as_slice() != src {
        return false;
    }
    hash_bytes_mix64(decompressed, SRC_HASH_SEED) == expected_src_hash
}

/// Deterministic 4-lane 64-bit integer mixing hash (multiply/rotate/XOR avalanche).
pub(crate) fn hash_bytes_mix64(data: &[u8], seed: u64) -> u64 {
    const P1: u64 = 0x9E37_79B1_85EB_CA87;
    const P2: u64 = 0xC2B2_AE3D_27D4_EB4F;
    const P3: u64 = 0x1656_67B1_9E37_79F9;
    const P4: u64 = 0x85EB_CA77_C2B2_AE63;

    let mut v1 = seed.wrapping_add(P1).wrapping_add(P2);
    let mut v2 = seed.wrapping_add(P2);
    let mut v3 = seed;
    let mut v4 = seed.wrapping_sub(P1);

    let mut pos = 0usize;
    while pos + 32 <= data.len() {
        let k1 = u64::from_le_bytes(data[pos..pos + 8].try_into().unwrap());
        let k2 = u64::from_le_bytes(data[pos + 8..pos + 16].try_into().unwrap());
        let k3 = u64::from_le_bytes(data[pos + 16..pos + 24].try_into().unwrap());
        let k4 = u64::from_le_bytes(data[pos + 24..pos + 32].try_into().unwrap());

        v1 = v1
            .wrapping_add(k1.wrapping_mul(P2))
            .rotate_left(31)
            .wrapping_mul(P1);
        v2 = v2
            .wrapping_add(k2.wrapping_mul(P2))
            .rotate_left(31)
            .wrapping_mul(P1);
        v3 = v3
            .wrapping_add(k3.wrapping_mul(P2))
            .rotate_left(31)
            .wrapping_mul(P1);
        v4 = v4
            .wrapping_add(k4.wrapping_mul(P2))
            .rotate_left(31)
            .wrapping_mul(P1);
        pos += 32;
    }

    let mut acc = v1
        .rotate_left(1)
        .wrapping_add(v2.rotate_left(7))
        .wrapping_add(v3.rotate_left(12))
        .wrapping_add(v4.rotate_left(18))
        .wrapping_add(data.len() as u64);

    while pos + 8 <= data.len() {
        let k = u64::from_le_bytes(data[pos..pos + 8].try_into().unwrap());
        acc ^= k.wrapping_mul(P2).rotate_left(31).wrapping_mul(P1);
        acc = acc.rotate_left(27).wrapping_mul(P1).wrapping_add(P4);
        pos += 8;
    }

    for &b in &data[pos..] {
        acc ^= (b as u64).wrapping_mul(P3);
        acc = acc.rotate_left(11).wrapping_mul(P1);
    }

    splitmix64(acc ^ (data.len() as u64).wrapping_mul(P4))
}

#[inline]
fn splitmix64(mut x: u64) -> u64 {
    x = x.wrapping_add(0x9E37_79B9_7F4A_7C15);
    let mut z = x;
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}

#[cfg(test)]
mod tests {
    use super::*;
    use caliper_core::VerificationStatus;

    #[test]
    fn lz4_multimodal_roundtrip_succeeds_and_tampering_triggers_failure() {
        let pool = MultimodalBlockPool::new(4, BLOCK_SIZE);
        let mut scratch = WorkerScratch::new(BLOCK_SIZE);

        for (idx, src) in pool.blocks.iter().enumerate() {
            lz4_compress_block(src, &mut scratch.compressed, &mut scratch.hash_table);
            let ratio = (src.len() as f64) / (scratch.compressed.len() as f64);
            assert!(
                ratio > 1.3 && ratio < 4.5,
                "unexpected multimodal compression ratio {ratio:.2}x on block {idx}"
            );
            assert!(verify_compressed_roundtrip(
                src,
                &scratch.compressed,
                pool.src_hashes[idx],
                &mut scratch.decompressed,
            ));
        }

        // Tamper 1 byte in compressed stream -> must fail round-trip verification.
        let src = &pool.blocks[0];
        lz4_compress_block(src, &mut scratch.compressed, &mut scratch.hash_table);
        let mut tampered = scratch.compressed.clone();
        let mid = tampered.len() / 2;
        tampered[mid] ^= 0xFF;
        assert!(!verify_compressed_roundtrip(
            src,
            &tampered,
            pool.src_hashes[0],
            &mut scratch.decompressed,
        ));

        // Tamper expected source digest -> must fail verification even when bytes match.
        assert!(!verify_compressed_roundtrip(
            src,
            &scratch.compressed,
            pool.src_hashes[0] ^ 1,
            &mut scratch.decompressed,
        ));

        // Propagate tampered failure through execute_workload -> VerificationStatus::Failed.
        struct TamperedCompressionMock;
        impl Workload for TamperedCompressionMock {
            fn id(&self) -> &'static str {
                "test.tampered_compression.v1"
            }
            fn display_name(&self) -> &'static str {
                "Tampered Compression"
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
            fn run_iteration(&self, _config: &RunConfig) -> IterationMeasurement {
                let pool = shared_block_pool();
                let mut scratch = WorkerScratch::new(BLOCK_SIZE);
                lz4_compress_block(
                    &pool.blocks[0],
                    &mut scratch.compressed,
                    &mut scratch.hash_table,
                );
                let last = scratch.compressed.len() - 1;
                scratch.compressed[last] ^= 0x01;
                let ok = verify_compressed_roundtrip(
                    &pool.blocks[0],
                    &scratch.compressed,
                    pool.src_hashes[0],
                    &mut scratch.decompressed,
                );
                IterationMeasurement {
                    checksum: Some("tampered".into()),
                    verification_ok: ok,
                    expected_checksum: Some("roundtrip=exact, src_digest=match".into()),
                    ..IterationMeasurement::new(1000.0)
                }
            }
        }

        let cfg = RunConfig {
            iterations: 1,
            quick: true,
            cooldown_ms: 0,
            threads_override: Some(1),
            ..RunConfig::default()
        };
        let res = crate::execute_workload(&TamperedCompressionMock, &cfg);
        assert!(matches!(
            res.verification,
            VerificationStatus::Failed { .. }
        ));
    }

    #[test]
    fn lz4_handles_edge_cases_including_rle_overlap_and_short_inputs() {
        let mut table = [u32::MAX; LZ4_HASH_SIZE];
        let mut comp = Vec::new();
        let mut decomp = Vec::new();

        let cases: Vec<Vec<u8>> = vec![
            vec![],
            b"abc".to_vec(),
            b"short-11-by".to_vec(),
            vec![0x5Au8; 4096], // overlapping offset=1 RLE match
            (0..2048).map(|i| (i % 3) as u8).collect(), // offset=3 overlapping match
        ];

        for src in cases {
            lz4_compress_block(&src, &mut comp, &mut table);
            let h = hash_bytes_mix64(&src, SRC_HASH_SEED);
            assert!(verify_compressed_roundtrip(&src, &comp, h, &mut decomp));
        }
    }

    #[test]
    fn thermal_throttle_index_handles_decay_steady_and_zero_boundaries() {
        // Positive thermal decay: 5000 -> 4500 = +10.0%
        let decay = compute_thermal_throttle_index_pct(5000.0, 4500.0);
        assert!((decay - 10.0).abs() < 1e-9);

        // No decay: 5000 -> 5000 = 0.0%
        let flat = compute_thermal_throttle_index_pct(5000.0, 5000.0);
        assert!(flat.abs() < 1e-9);

        // Slight ramp-up: 5000 -> 5100 = -2.0%
        let boost = compute_thermal_throttle_index_pct(5000.0, 5100.0);
        assert!((boost + 2.0).abs() < 1e-9);

        // Zero / negative / non-finite first_window safely returns 0.0
        assert_eq!(compute_thermal_throttle_index_pct(0.0, 4500.0), 0.0);
        assert_eq!(compute_thermal_throttle_index_pct(-10.0, 4500.0), 0.0);
        assert_eq!(compute_thermal_throttle_index_pct(f64::NAN, 4500.0), 0.0);
        assert_eq!(
            compute_thermal_throttle_index_pct(5000.0, f64::INFINITY),
            0.0
        );
    }

    #[test]
    fn plan_soak_windows_always_produces_at_least_three_contiguous_windows() {
        for secs in [1u64, 2, 3, 4, 6, 15, 45, 120, 180, 600] {
            let windows = plan_soak_windows(secs);
            assert!(
                windows.len() >= 3,
                "expected >= 3 windows for {secs}s, got {}",
                windows.len()
            );
            let total_ms: u64 = windows.iter().map(|w| w.duration_ms).sum();
            assert_eq!(total_ms, secs * 1000, "duration sum mismatch for {secs}s");
            assert!((windows.last().unwrap().end_secs - (secs as f64)).abs() < 1e-6);
        }

        let w180 = plan_soak_windows(180);
        assert_eq!(
            w180.iter().map(|w| w.label.as_str()).collect::<Vec<_>>(),
            vec!["1m", "2m", "3m"]
        );

        let w15 = plan_soak_windows(15);
        assert_eq!(
            w15.iter().map(|w| w.label.as_str()).collect::<Vec<_>>(),
            vec!["0-5s", "5-10s", "10-15s"]
        );
    }

    #[test]
    fn compression_mix_quick_execution_passes_verification_with_ratio_and_threads() {
        let cfg = RunConfig {
            iterations: 2,
            quick: true,
            cooldown_ms: 0,
            threads_override: Some(2),
            ..RunConfig::default()
        };
        let res = crate::execute_workload(&CompressionMixWorkload, &cfg);
        assert!(matches!(
            res.verification,
            VerificationStatus::Passed { .. }
        ));
        assert!(res.summary.primary() > 0.0);
        assert!(res.extra_metrics["compression_ratio"] > 1.3);
        assert!((res.extra_metrics["threads"] - 2.0).abs() < 1e-9);
    }

    #[test]
    fn thermal_soak_quick_execution_produces_series_points_and_tti() {
        let cfg = RunConfig {
            iterations: 3, // must NOT multiply sustained soak runtime
            quick: true,
            cooldown_ms: 0,
            threads_override: Some(2),
            ..RunConfig::default()
        };
        let res = crate::execute_workload(&ThermalSoakWorkload, &cfg);
        assert!(matches!(
            res.verification,
            VerificationStatus::Passed { .. }
        ));
        assert!(
            res.series_points.len() >= 3,
            "expected >= 3 soak windows, got {}",
            res.series_points.len()
        );
        assert_eq!(res.samples.len(), res.series_points.len());
        assert!(res.summary.primary() > 0.0);
        assert!(res.extra_metrics["first_window_mb_s"] > 0.0);
        assert!(res.extra_metrics["last_window_mb_s"] > 0.0);
        assert!(res.extra_metrics["min_window_mb_s"] > 0.0);
        assert!(res.extra_metrics["thermal_throttle_index_pct"].is_finite());
        assert!((res.extra_metrics["soak_duration_secs"] - (QUICK_SOAK_SECS as f64)).abs() < 1e-9);
    }
}
