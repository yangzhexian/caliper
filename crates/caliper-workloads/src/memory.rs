use crate::{IterationMeasurement, RunConfig, Workload};
use caliper_core::{MetricUnit, ScoreDirection, Subsystem};
use std::hint::black_box;
use std::thread;
use std::time::Instant;

/// Multi-threaded McCalpin STREAM Triad (`a[i] = b[i] + q * c[i]`) sustained DRAM bandwidth test.
pub struct StreamTriadWorkload;

impl Workload for StreamTriadWorkload {
    fn id(&self) -> &'static str {
        "mem.stream_triad.v1"
    }

    fn display_name(&self) -> &'static str {
        "Memory Sustained Bandwidth (STREAM Triad)"
    }

    fn subsystem(&self) -> Subsystem {
        Subsystem::Memory
    }

    fn unit(&self) -> MetricUnit {
        MetricUnit::GbPerSec
    }

    fn direction(&self) -> ScoreDirection {
        ScoreDirection::HigherIsBetter
    }

    fn reference_value(&self) -> f64 {
        crate::baseline_reference_value(self.id())
    }

    fn run_iteration(&self, config: &RunConfig) -> IterationMeasurement {
        let threads = config.threads_override.unwrap_or_else(|| {
            thread::available_parallelism()
                .map(|n| n.get())
                .unwrap_or(4)
        });
        // 3 arrays of f64: quick = 3 * 32 MiB = 96 MiB, normal = 3 * 96 MiB = 288 MiB (> 4x 64MB L3).
        let elems: usize = if config.quick {
            4 * 1024 * 1024
        } else {
            12 * 1024 * 1024
        };
        let passes: usize = if config.quick { 4 } else { 8 };
        let q: f64 = 3.0;

        let mut a = vec![0.0_f64; elems];
        let b = vec![1.5_f64; elems];
        let c = vec![2.5_f64; elems];
        let chunk_len = elems.div_ceil(threads).max(1);

        let start = Instant::now();
        for _ in 0..passes {
            thread::scope(|s| {
                for (idx, a_slice) in a.chunks_mut(chunk_len).enumerate() {
                    let offset = idx * chunk_len;
                    let len = a_slice.len();
                    let b_slice = &b[offset..offset + len];
                    let c_slice = &c[offset..offset + len];
                    s.spawn(move || {
                        for i in 0..len {
                            a_slice[i] = b_slice[i] + q * c_slice[i];
                        }
                    });
                }
            });
            black_box(a[0]);
        }

        let elapsed_s = start.elapsed().as_secs_f64().max(1e-9);
        // STREAM Triad counts 3 * sizeof(f64) = 24 bytes per element per pass.
        let bytes = (elems as f64) * 24.0 * (passes as f64);
        let gb_per_sec = bytes / elapsed_s / 1e9;

        // Spot-check analytical value: 1.5 + 3.0 * 2.5 = 9.0
        let expected = 9.0_f64;
        let ok = (a[0] - expected).abs() < 1e-12
            && (a[elems / 2] - expected).abs() < 1e-12
            && (a[elems - 1] - expected).abs() < 1e-12;

        IterationMeasurement {
            checksum: Some(format!("a[mid]={:.2}", a[elems / 2])),
            verification_ok: ok,
            expected_checksum: Some("a[mid]=9.00".into()),
            ..IterationMeasurement::new(gb_per_sec)
        }
    }
}

/// Cache-line width in bytes used to space pointer-chasing nodes.
pub(crate) const CACHE_LINE_BYTES: usize = 64;
/// Number of `usize` slots per 64-byte cache-line node (`8` on 64-bit targets).
pub(crate) const NODE_STRIDE_USIZES: usize = CACHE_LINE_BYTES / std::mem::size_of::<usize>();
/// Default deterministic seed preserved for `mem.pointer_chase_latency.v1`.
const POINTER_CHASE_SEED: u64 = 0xD1B5_4A32_D192_ED03;

/// Builds a 64-byte cache-line-aligned Sattolo single-cycle pointer chain of `nodes` entries.
///
/// Every active node at `i * NODE_STRIDE_USIZES` holds `next * NODE_STRIDE_USIZES` with
/// `next < nodes`, forming a single Hamiltonian cycle of length `nodes` (no self-loops or
/// sub-cycles for `nodes >= 2`) to defeat hardware stride and stream prefetchers.
pub(crate) fn build_sattolo_chain(nodes: usize, seed: u64) -> Vec<usize> {
    assert!(nodes > 0, "Sattolo pointer chain requires at least 1 node");
    let mut buf = vec![0usize; nodes * NODE_STRIDE_USIZES];

    // Sattolo's algorithm produces a single cyclic permutation visiting every node once.
    let mut perm: Vec<usize> = (0..nodes).collect();
    let mut rng: u64 = seed;
    for i in (1..nodes).rev() {
        rng = splitmix64(rng);
        let j = (rng as usize) % i;
        perm.swap(i, j);
    }
    for (i, &next) in perm.iter().enumerate() {
        buf[i * NODE_STRIDE_USIZES] = next * NODE_STRIDE_USIZES;
    }
    buf
}

/// Random pointer-chasing latency test across 64-byte cache lines (defeats hardware prefetchers).
pub struct PointerChaseLatencyWorkload;

impl Workload for PointerChaseLatencyWorkload {
    fn id(&self) -> &'static str {
        "mem.pointer_chase_latency.v1"
    }

    fn display_name(&self) -> &'static str {
        "Memory Random Access Latency (Pointer Chase)"
    }

    fn subsystem(&self) -> Subsystem {
        Subsystem::Memory
    }

    fn unit(&self) -> MetricUnit {
        MetricUnit::Nanoseconds
    }

    fn direction(&self) -> ScoreDirection {
        ScoreDirection::LowerIsBetter
    }

    fn reference_value(&self) -> f64 {
        crate::baseline_reference_value(self.id())
    }

    fn is_legacy(&self) -> bool {
        true
    }

    fn run_iteration(&self, config: &RunConfig) -> IterationMeasurement {
        // 64 bytes per node (1 cache line). Quick = 32 MiB, Normal = 128 MiB (> 64 MiB L3).
        let bytes = if config.quick {
            32 * 1024 * 1024
        } else {
            128 * 1024 * 1024
        };
        let nodes = bytes / CACHE_LINE_BYTES;
        let buf = build_sattolo_chain(nodes, POINTER_CHASE_SEED);

        let hops: usize = if config.quick { 2_000_000 } else { 6_000_000 };
        let start = Instant::now();
        let mut idx: usize = black_box(0);
        for _ in 0..hops {
            idx = buf[idx];
        }
        let elapsed_ns = start.elapsed().as_nanos() as f64;
        black_box(idx);

        let ns_per_access = elapsed_ns / hops as f64;
        IterationMeasurement {
            checksum: Some(format!("end_idx={idx}")),
            ..IterationMeasurement::new(ns_per_access)
        }
    }
}

#[inline]
pub(crate) fn splitmix64(mut x: u64) -> u64 {
    x = x.wrapping_add(0x9E37_79B9_7F4A_7C15);
    let mut z = x;
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sattolo_chain_forms_single_hamiltonian_cycle_with_valid_targets() {
        for &nodes in &[2_usize, 32, 256, 1024, 4096] {
            let buf = build_sattolo_chain(nodes, POINTER_CHASE_SEED ^ (nodes as u64));
            assert_eq!(buf.len(), nodes * NODE_STRIDE_USIZES);

            for node in 0..nodes {
                let pos = node * NODE_STRIDE_USIZES;
                let next = buf[pos];
                assert!(next < buf.len(), "target {next} out of bounds");
                assert!(
                    next.is_multiple_of(NODE_STRIDE_USIZES),
                    "target {next} not cache-line aligned"
                );
                assert_ne!(next, pos, "self-loop detected at node {node}");
            }

            let mut visited = vec![false; nodes];
            let mut idx = 0_usize;
            for step in 0..nodes {
                let node = idx / NODE_STRIDE_USIZES;
                assert!(
                    !visited[node],
                    "short sub-cycle detected at step {step} for nodes={nodes}"
                );
                visited[node] = true;
                idx = buf[idx];
            }
            assert_eq!(idx, 0, "cycle did not close at origin for nodes={nodes}");
            assert!(visited.into_iter().all(|v| v));
        }
    }
}
