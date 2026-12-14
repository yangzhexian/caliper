use crate::{IterationMeasurement, RunConfig, Workload};
use caliper_core::{MetricUnit, ScoreDirection, Subsystem};
use std::collections::BTreeMap;
use std::hint::black_box;
use std::thread;
use std::time::Instant;

/// Single-thread scalar ALU + FMA dependency chain testing peak single-core boost & IPC.
pub struct ScalarBoostWorkload;

impl Workload for ScalarBoostWorkload {
    fn id(&self) -> &'static str {
        "cpu.scalar_boost.v1"
    }

    fn display_name(&self) -> &'static str {
        "CPU Single-Core Boost (Scalar + FMA)"
    }

    fn subsystem(&self) -> Subsystem {
        Subsystem::Cpu
    }

    fn unit(&self) -> MetricUnit {
        MetricUnit::Points
    }

    fn direction(&self) -> ScoreDirection {
        ScoreDirection::HigherIsBetter
    }

    fn reference_value(&self) -> f64 {
        1000.0
    }

    fn run_iteration(&self, config: &RunConfig) -> IterationMeasurement {
        let rounds: u64 = if config.quick { 8_000_000 } else { 25_000_000 };
        let start = Instant::now();

        let mut x0: f64 = black_box(1.000_000_1);
        let mut x1: f64 = black_box(0.999_999_7);
        let mut h: u64 = black_box(0x9E37_79B9_7F4A_7C15);

        for i in 0..rounds {
            // Interleaved FP64 FMA + 64-bit integer mixing to stress ALU/FPU front-end.
            x0 = x0.mul_add(1.000_000_000_3, x1 * 0.000_000_000_7 + 1e-12);
            x1 = x1.mul_add(0.999_999_999_7, x0 * 0.000_000_000_3);
            h = h.wrapping_mul(6364136223846793005).wrapping_add(i | 1);
            h ^= h >> 33;
        }

        let elapsed_s = start.elapsed().as_secs_f64().max(1e-9);
        let final_hash = h ^ x0.to_bits() ^ x1.to_bits();
        black_box(final_hash);

        // Normalize throughput relative to 25M rounds in ~0.08s (~312M rounds/s => 1000 pts).
        let throughput_m_per_s = (rounds as f64 / elapsed_s) / 1_000_000.0;
        let points = (throughput_m_per_s / 312.5) * 1000.0;

        IterationMeasurement {
            value: points,
            checksum: Some(format!("{final_hash:016x}")),
            verification_ok: true,
            expected_checksum: None,
            attributes: BTreeMap::new(),
            extra_metrics: BTreeMap::new(),
        }
    }
}

/// Multi-threaded blocked FP64 dense matrix multiply (`C = A * B`) with deterministic checksum.
pub struct Fp64GemmMtWorkload;

impl Workload for Fp64GemmMtWorkload {
    fn id(&self) -> &'static str {
        "cpu.fp64_gemm_mt.v1"
    }

    fn display_name(&self) -> &'static str {
        "CPU Multi-Core FP64 GEMM (Verified)"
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
        120.0
    }

    fn run_iteration(&self, config: &RunConfig) -> IterationMeasurement {
        let threads = config.threads_override.unwrap_or_else(|| {
            thread::available_parallelism()
                .map(|n| n.get())
                .unwrap_or(4)
        });
        let n: usize = if config.quick { 256 } else { 512 };
        let repeats: usize = if config.quick { 2 } else { 3 };

        // Construct deterministic matrices with known analytical sum property:
        // A[i, k] = ((i + k) % 13) as f64 * 0.125
        // B[k, j] = 1.0  => each element C[i, j] = sum_k A[i, k] (exact in binary floating-point!)
        let mut a = vec![0.0_f64; n * n];
        let mut b = vec![0.0_f64; n * n];
        let mut expected_sum = 0.0_f64;

        for i in 0..n {
            let mut row_sum = 0.0_f64;
            for k in 0..n {
                let val = ((i + k) % 13) as f64 * 0.125;
                a[i * n + k] = val;
                row_sum += val;
            }
            // Column j of B has value (1.0 + (j % 4) as f64 * 0.25), exact power-of-two fractions!
            for j in 0..n {
                let scale = 1.0 + (j % 4) as f64 * 0.25;
                expected_sum += row_sum * scale;
            }
        }
        for k in 0..n {
            for j in 0..n {
                b[k * n + j] = 1.0 + (j % 4) as f64 * 0.25;
            }
        }

        let start = Instant::now();
        let mut last_sum = 0.0_f64;

        for _ in 0..repeats {
            let mut c = vec![0.0_f64; n * n];
            let chunk_rows = n.div_ceil(threads).max(1);
            let a_ref = &a;
            let b_ref = &b;

            thread::scope(|s| {
                for (t_idx, c_chunk) in c.chunks_mut(chunk_rows * n).enumerate() {
                    let row_start = t_idx * chunk_rows;
                    let row_count = c_chunk.len() / n;
                    s.spawn(move || {
                        blocked_gemm_rows(a_ref, b_ref, c_chunk, n, row_start, row_count);
                    });
                }
            });

            last_sum = c.iter().sum::<f64>();
            black_box(last_sum);
        }

        let elapsed_s = start.elapsed().as_secs_f64().max(1e-9);
        let flops = 2.0 * (n as f64).powi(3) * (repeats as f64);
        let gflops = (flops / elapsed_s) / 1e9;

        let rel_err = (last_sum - expected_sum).abs() / expected_sum.abs().max(1.0);
        let verification_ok = rel_err < 1e-12;

        IterationMeasurement {
            value: gflops,
            checksum: Some(format!("sum={last_sum:.4} (rel_err={rel_err:.2e})")),
            verification_ok,
            expected_checksum: Some(format!("sum={expected_sum:.4}")),
            attributes: BTreeMap::new(),
            extra_metrics: BTreeMap::new(),
        }
    }
}

fn blocked_gemm_rows(
    a: &[f64],
    b: &[f64],
    c_chunk: &mut [f64],
    n: usize,
    row_start: usize,
    row_count: usize,
) {
    const BS: usize = 32;
    for ii in (0..row_count).step_by(BS) {
        let i_end = (ii + BS).min(row_count);
        for kk in (0..n).step_by(BS) {
            let k_end = (kk + BS).min(n);
            for jj in (0..n).step_by(BS) {
                let j_end = (jj + BS).min(n);
                for i_local in ii..i_end {
                    let a_row = (row_start + i_local) * n;
                    let c_row = i_local * n;
                    for k in kk..k_end {
                        let a_ik = a[a_row + k];
                        let b_row = k * n;
                        for j in jj..j_end {
                            c_chunk[c_row + j] += a_ik * b[b_row + j];
                        }
                    }
                }
            }
        }
    }
}
