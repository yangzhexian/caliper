use crate::memory::{CACHE_LINE_BYTES, NODE_STRIDE_USIZES, build_sattolo_chain};
use crate::{IterationMeasurement, RunConfig, Workload};
use caliper_core::{MetricUnit, ScoreDirection, SeriesPoint, Subsystem};
use std::collections::BTreeMap;
use std::hint::black_box;
use std::time::Instant;

const CHASE_UNROLL: usize = 32;
const LADDER_BASE_SEED: u64 = 0xA076_1D64_78BD_642F;
const FNV1A_OFFSET_BASIS: u64 = 0xCBF2_9CE4_8422_2325;
const FNV1A_PRIME: u64 = 0x0000_0100_0000_01B3;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct LadderTier {
    pub(crate) label: &'static str,
    pub(crate) kib: usize,
    pub(crate) normal_hops: usize,
    pub(crate) quick_hops: usize,
    pub(crate) warmup_hops: usize,
}

impl LadderTier {
    #[inline]
    pub(crate) const fn bytes(self) -> usize {
        self.kib * 1024
    }

    #[inline]
    pub(crate) const fn nodes(self) -> usize {
        self.bytes() / CACHE_LINE_BYTES
    }

    #[inline]
    pub(crate) const fn hops(self, quick: bool) -> usize {
        if quick {
            self.quick_hops
        } else {
            self.normal_hops
        }
    }

    #[inline]
    pub(crate) const fn seed(self) -> u64 {
        LADDER_BASE_SEED ^ (self.kib as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15)
    }
}

/// Standard 8-tier working set sweep from L1D (`16 KiB`) through L2/L3 to DRAM (`256 MiB`).
///
/// Every tier is a power-of-two byte size whose `nodes = bytes / 64` is a multiple of 32.
/// In normal mode every tier's hop count is an exact positive integer multiple of `nodes`,
/// so a valid Sattolo Hamiltonian cycle starting at `idx = 0` must terminate strictly at `0`.
pub(crate) const LADDER_TIERS: [LadderTier; 8] = [
    LadderTier {
        label: "16 KiB",
        kib: 16,
        normal_hops: 67_108_864, // 262,144 * 256 nodes (~50-80 ms)
        quick_hops: 1_048_576,   // 4,096 * 256 nodes
        warmup_hops: 65_536,
    },
    LadderTier {
        label: "64 KiB",
        kib: 64,
        normal_hops: 33_554_432, // 32,768 * 1,024 nodes (~80-115 ms)
        quick_hops: 524_288,     // 512 * 1,024 nodes
        warmup_hops: 65_536,
    },
    LadderTier {
        label: "256 KiB",
        kib: 256,
        normal_hops: 33_554_432, // 8,192 * 4,096 nodes (~85-120 ms)
        quick_hops: 524_288,     // 128 * 4,096 nodes
        warmup_hops: 65_536,
    },
    LadderTier {
        label: "1 MiB",
        kib: 1_024,
        normal_hops: 16_777_216, // 1,024 * 16,384 nodes (~55-120 ms)
        quick_hops: 262_144,     // 16 * 16,384 nodes
        warmup_hops: 65_536,
    },
    LadderTier {
        label: "8 MiB",
        kib: 8_192,
        normal_hops: 8_388_608, // 64 * 131,072 nodes (~75-110 ms)
        quick_hops: 262_144,    // 2 * 131,072 nodes
        warmup_hops: 131_072,
    },
    LadderTier {
        label: "32 MiB",
        kib: 32_768,
        normal_hops: 8_388_608, // 16 * 524,288 nodes (~100-200 ms)
        quick_hops: 524_288,    // 1 * 524,288 nodes
        warmup_hops: 524_288,
    },
    LadderTier {
        label: "128 MiB",
        kib: 131_072,
        normal_hops: 4_194_304, // 2 * 2,097,152 nodes (~270-380 ms)
        quick_hops: 262_144,    // < nodes; checked non-zero + hashed
        warmup_hops: 16_384,
    },
    LadderTier {
        label: "256 MiB",
        kib: 262_144,
        normal_hops: 4_194_304, // 1 * 4,194,304 nodes (~270-380 ms)
        quick_hops: 262_144,    // < nodes; checked non-zero + hashed
        warmup_hops: 16_384,
    },
];

/// Multi-level L1 -> L2 -> L3 -> DRAM Sattolo pointer-chasing latency ladder (`16 KiB -> 256 MiB`).
pub struct CacheLatencyLadderWorkload;

impl Workload for CacheLatencyLadderWorkload {
    fn id(&self) -> &'static str {
        "mem.cache_latency_ladder.v1"
    }

    fn display_name(&self) -> &'static str {
        "Cache & Memory Latency Ladder (16K-256M)"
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

    fn run_iteration(&self, config: &RunConfig) -> IterationMeasurement {
        let mut outcomes = Vec::with_capacity(LADDER_TIERS.len());
        for &tier in &LADDER_TIERS {
            // Allocate, measure, and drop each working-set buffer immediately to cap peak RAM.
            let buf = build_sattolo_chain(tier.nodes(), tier.seed());
            let outcome = measure_tier_with_buf(&buf, tier, config.quick);
            drop(buf);
            outcomes.push(outcome);
        }
        build_ladder_measurement(&outcomes)
    }
}

#[derive(Debug, Clone)]
pub(crate) struct TierOutcome {
    pub(crate) label: &'static str,
    pub(crate) kib: usize,
    pub(crate) nodes: usize,
    pub(crate) hops: usize,
    pub(crate) latency_ns: f64,
    pub(crate) end_idx: Option<usize>,
}

impl TierOutcome {
    #[inline]
    pub(crate) fn expects_closed_cycle(&self) -> bool {
        self.nodes > 0 && self.hops.is_multiple_of(self.nodes)
    }

    #[inline]
    pub(crate) fn is_verified(&self) -> bool {
        if !self.latency_ns.is_finite() || self.latency_ns <= 0.0 {
            return false;
        }
        match self.end_idx {
            None => false,
            Some(idx) if self.expects_closed_cycle() => idx == 0,
            Some(idx) => idx != 0,
        }
    }
}

/// Validates that every active stride-aligned pointer in `buf` stays in-bounds, preserves
/// stride alignment, and contains no self-loops (for `nodes > 1`).
pub(crate) fn is_valid_chain_buffer(buf: &[usize], stride: usize) -> bool {
    if stride == 0 || buf.is_empty() || !buf.len().is_multiple_of(stride) {
        return false;
    }
    let nodes = buf.len() / stride;
    for node in 0..nodes {
        let pos = node * stride;
        let next = buf[pos];
        if next >= buf.len() || !next.is_multiple_of(stride) {
            return false;
        }
        if nodes > 1 && next == pos {
            return false;
        }
    }
    true
}

/// Borrowed pointer-chasing buffer whose bounds, stride alignment, and non-self-loop
/// invariants have been verified once up front, enabling safe repeated unrolled chases.
pub(crate) struct ValidatedChain<'a> {
    buf: &'a [usize],
    stride: usize,
}

impl<'a> ValidatedChain<'a> {
    pub(crate) fn new(buf: &'a [usize], stride: usize) -> Option<Self> {
        if is_valid_chain_buffer(buf, stride) {
            Some(Self { buf, stride })
        } else {
            None
        }
    }

    pub(crate) fn chase(&self, start_idx: usize, hops: usize) -> Option<usize> {
        if !hops.is_multiple_of(CHASE_UNROLL)
            || start_idx >= self.buf.len()
            || !start_idx.is_multiple_of(self.stride)
        {
            return None;
        }
        // SAFETY: `ValidatedChain::new` proved every stride-aligned slot in `self.buf` points to
        // another stride-aligned index `< self.buf.len()`; `start_idx` is stride-aligned and
        // `< self.buf.len()`; `hops` is a multiple of `CHASE_UNROLL`.
        Some(unsafe { chase_unrolled_32(self.buf, start_idx, hops) })
    }
}

/// Executes `hops` strictly serial dependent pointer-chasing loads using 32-way manual unrolling.
///
/// # Safety
/// - `buf` must be non-empty and every index reachable from `start_idx` must stay strictly `< buf.len()`.
/// - `hops` must be a multiple of 32.
#[inline(never)]
unsafe fn chase_unrolled_32(buf: &[usize], start_idx: usize, hops: usize) -> usize {
    debug_assert!(!buf.is_empty());
    debug_assert!(start_idx < buf.len());
    debug_assert!(hops.is_multiple_of(CHASE_UNROLL));

    let mut idx = black_box(start_idx);
    let chunks = hops / CHASE_UNROLL;

    // SAFETY: Caller verified the closed index invariant `< buf.len()` for all reachable slots.
    // Every load strictly depends on the previous load so CPU out-of-order MLP cannot hide latency.
    unsafe {
        for _ in 0..chunks {
            idx = *buf.get_unchecked(idx);
            idx = *buf.get_unchecked(idx);
            idx = *buf.get_unchecked(idx);
            idx = *buf.get_unchecked(idx);
            idx = *buf.get_unchecked(idx);
            idx = *buf.get_unchecked(idx);
            idx = *buf.get_unchecked(idx);
            idx = *buf.get_unchecked(idx);
            idx = *buf.get_unchecked(idx);
            idx = *buf.get_unchecked(idx);
            idx = *buf.get_unchecked(idx);
            idx = *buf.get_unchecked(idx);
            idx = *buf.get_unchecked(idx);
            idx = *buf.get_unchecked(idx);
            idx = *buf.get_unchecked(idx);
            idx = *buf.get_unchecked(idx);
            idx = *buf.get_unchecked(idx);
            idx = *buf.get_unchecked(idx);
            idx = *buf.get_unchecked(idx);
            idx = *buf.get_unchecked(idx);
            idx = *buf.get_unchecked(idx);
            idx = *buf.get_unchecked(idx);
            idx = *buf.get_unchecked(idx);
            idx = *buf.get_unchecked(idx);
            idx = *buf.get_unchecked(idx);
            idx = *buf.get_unchecked(idx);
            idx = *buf.get_unchecked(idx);
            idx = *buf.get_unchecked(idx);
            idx = *buf.get_unchecked(idx);
            idx = *buf.get_unchecked(idx);
            idx = *buf.get_unchecked(idx);
            idx = *buf.get_unchecked(idx);
        }
    }
    black_box(idx)
}

pub(crate) fn measure_tier_with_buf(buf: &[usize], tier: LadderTier, quick: bool) -> TierOutcome {
    let nodes = tier.nodes();
    let hops = tier.hops(quick);
    let expected_len = nodes * NODE_STRIDE_USIZES;

    let Some(chain) = (buf.len() == expected_len)
        .then(|| ValidatedChain::new(buf, NODE_STRIDE_USIZES))
        .flatten()
    else {
        return TierOutcome {
            label: tier.label,
            kib: tier.kib,
            nodes,
            hops,
            latency_ns: 0.0,
            end_idx: None,
        };
    };

    // Lightweight per-tier warm-up: start halfway across the buffer for large DRAM tiers
    // so warm-up lines do not pre-populate L3 right along the `idx = 0` timed path.
    let warmup_hops = if quick {
        tier.warmup_hops.min(16_384)
    } else {
        tier.warmup_hops
    };
    let warm_start = (nodes / 2) * NODE_STRIDE_USIZES;
    let Some(warm_end) = chain.chase(warm_start, warmup_hops) else {
        return TierOutcome {
            label: tier.label,
            kib: tier.kib,
            nodes,
            hops,
            latency_ns: 0.0,
            end_idx: None,
        };
    };
    black_box(warm_end);

    let start = Instant::now();
    let end_idx = chain.chase(0, hops);
    let elapsed_ns = start.elapsed().as_nanos().max(1) as f64;
    black_box(end_idx);

    TierOutcome {
        label: tier.label,
        kib: tier.kib,
        nodes,
        hops,
        latency_ns: elapsed_ns / (hops as f64),
        end_idx,
    }
}

pub(crate) fn build_ladder_measurement(outcomes: &[TierOutcome]) -> IterationMeasurement {
    let series_points: Vec<SeriesPoint> = outcomes
        .iter()
        .map(|o| SeriesPoint {
            x_label: o.label.to_string(),
            x_value: o.kib as f64,
            y_value: o.latency_ns,
        })
        .collect();

    let mut closed_expected = 0_usize;
    let mut closed_passed = 0_usize;
    let mut all_ok = outcomes.len() == LADDER_TIERS.len();
    let mut hash = FNV1A_OFFSET_BASIS;

    for outcome in outcomes {
        if outcome.expects_closed_cycle() {
            closed_expected += 1;
            if outcome.end_idx == Some(0) && outcome.is_verified() {
                closed_passed += 1;
            }
        }
        if !outcome.is_verified() {
            all_ok = false;
        }
        hash = mix_fnv1a(hash, outcome.kib as u64);
        hash = mix_fnv1a(hash, outcome.end_idx.map_or(u64::MAX, |v| v as u64));
    }

    let extra_metrics = build_ladder_extra_metrics(outcomes);
    let dram_ns = extra_metrics
        .get("dram_256mib_ns")
        .copied()
        .or_else(|| outcomes.last().map(|o| o.latency_ns))
        .unwrap_or(0.0);

    let checksum = format!(
        "tiers={}, closed={closed_passed}/{closed_expected}, hash={hash:016x}",
        outcomes.len()
    );
    let expected_checksum = format!(
        "tiers={}, closed={closed_expected}/{closed_expected}",
        LADDER_TIERS.len()
    );

    IterationMeasurement {
        checksum: Some(checksum),
        verification_ok: all_ok,
        expected_checksum: Some(expected_checksum),
        series_points,
        extra_metrics,
        ..IterationMeasurement::new(dram_ns)
    }
}

fn build_ladder_extra_metrics(outcomes: &[TierOutcome]) -> BTreeMap<String, f64> {
    let mut metrics = BTreeMap::new();
    let find_ns = |kib: usize| {
        outcomes
            .iter()
            .find(|o| o.kib == kib)
            .map(|o| o.latency_ns)
            .unwrap_or(0.0)
    };

    let l1 = find_ns(16);
    let l2 = find_ns(256);
    let l3 = find_ns(32_768);
    let dram = find_ns(262_144);
    let ratio = if l1 > 0.0 && dram.is_finite() {
        dram / l1
    } else {
        0.0
    };

    metrics.insert("l1_16kib_ns".into(), l1);
    metrics.insert("l2_256kib_ns".into(), l2);
    metrics.insert("l3_32mib_ns".into(), l3);
    metrics.insert("dram_256mib_ns".into(), dram);
    metrics.insert("dram_to_l1_ratio".into(), ratio);
    metrics
}

#[inline]
fn mix_fnv1a(mut hash: u64, value: u64) -> u64 {
    for byte in value.to_le_bytes() {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(FNV1A_PRIME);
    }
    hash
}

#[cfg(test)]
mod tests {
    use super::*;
    use caliper_core::VerificationStatus;

    #[test]
    fn ladder_tiers_define_8_power_of_two_working_sets_with_exact_closure_hops() {
        assert_eq!(LADDER_TIERS.len(), 8);
        let expected_labels = [
            "16 KiB", "64 KiB", "256 KiB", "1 MiB", "8 MiB", "32 MiB", "128 MiB", "256 MiB",
        ];
        let expected_kib = [16, 64, 256, 1_024, 8_192, 32_768, 131_072, 262_144];

        for (idx, tier) in LADDER_TIERS.iter().enumerate() {
            assert_eq!(tier.label, expected_labels[idx]);
            assert_eq!(tier.kib, expected_kib[idx]);
            assert!(tier.kib.is_power_of_two());
            let nodes = tier.nodes();
            assert!(nodes.is_multiple_of(CHASE_UNROLL));
            assert!(tier.normal_hops.is_multiple_of(CHASE_UNROLL));
            assert!(tier.quick_hops.is_multiple_of(CHASE_UNROLL));
            assert!(tier.warmup_hops.is_multiple_of(CHASE_UNROLL));
            assert!(
                tier.normal_hops >= nodes && tier.normal_hops.is_multiple_of(nodes),
                "tier {} normal_hops must be a positive multiple of nodes",
                tier.label
            );
        }
    }

    #[test]
    fn validated_chase_closes_cycle_and_detects_tampering_without_panicking() {
        let tier = LADDER_TIERS[0]; // 16 KiB -> 256 nodes
        let nodes = tier.nodes();
        let buf = build_sattolo_chain(nodes, tier.seed());

        // Exact integer multiple of `nodes` returns strictly to 0.
        let chain = ValidatedChain::new(&buf, NODE_STRIDE_USIZES).expect("valid Sattolo chain");
        assert_eq!(chain.chase(0, nodes * 4), Some(0));
        let valid_outcome = measure_tier_with_buf(&buf, tier, true);
        assert_eq!(valid_outcome.end_idx, Some(0));
        assert!(valid_outcome.is_verified());

        // Tamper A: bypass one node to shorten the cycle from 256 to 255 (gcd(255, 256) == 1),
        // so `hops = k * 256` fails to return to 0 and triggers VerificationStatus::Failed.
        let mut short_cycle = buf.clone();
        let first = short_cycle[0];
        let second = short_cycle[first];
        let third = short_cycle[second];
        short_cycle[first] = third;
        let short_chain =
            ValidatedChain::new(&short_cycle, NODE_STRIDE_USIZES).expect("bounds still valid");
        let tampered_end = short_chain.chase(0, nodes);
        assert!(matches!(tampered_end, Some(idx) if idx != 0));

        let tampered_outcome = measure_tier_with_buf(&short_cycle, tier, true);
        assert!(!tampered_outcome.is_verified());

        // Feed tampered outcome through full measurement builder -> VerificationStatus::Failed.
        let mut outcomes: Vec<TierOutcome> = LADDER_TIERS
            .iter()
            .map(|&t| TierOutcome {
                label: t.label,
                kib: t.kib,
                nodes: t.nodes(),
                hops: t.normal_hops,
                latency_ns: 10.0,
                end_idx: Some(0),
            })
            .collect();
        outcomes[0] = tampered_outcome;
        let measurement = build_ladder_measurement(&outcomes);
        assert!(!measurement.verification_ok);

        struct TamperedLadderMock;
        impl Workload for TamperedLadderMock {
            fn id(&self) -> &'static str {
                "test.tampered_ladder.v1"
            }
            fn display_name(&self) -> &'static str {
                "Tampered Ladder"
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
                75.0
            }
            fn run_iteration(&self, _config: &RunConfig) -> IterationMeasurement {
                let mut bad_outcomes: Vec<TierOutcome> = LADDER_TIERS
                    .iter()
                    .map(|&t| TierOutcome {
                        label: t.label,
                        kib: t.kib,
                        nodes: t.nodes(),
                        hops: t.normal_hops,
                        latency_ns: 12.0,
                        end_idx: Some(0),
                    })
                    .collect();
                bad_outcomes[3].end_idx = Some(NODE_STRIDE_USIZES);
                build_ladder_measurement(&bad_outcomes)
            }
        }
        let res = crate::execute_workload(
            &TamperedLadderMock,
            &RunConfig {
                iterations: 1,
                quick: true,
                cooldown_ms: 0,
                threads_override: Some(1),
                ..RunConfig::default()
            },
        );
        assert!(matches!(
            res.verification,
            VerificationStatus::Failed { .. }
        ));

        // Tamper B: self-loop rejected before unsafe loop.
        let mut self_loop = buf.clone();
        self_loop[0] = 0;
        assert!(!is_valid_chain_buffer(&self_loop, NODE_STRIDE_USIZES));
        assert!(ValidatedChain::new(&self_loop, NODE_STRIDE_USIZES).is_none());

        // Tamper C: out-of-bounds target rejected safely without panic/UB.
        let mut oob = buf;
        oob[0] = oob.len();
        assert!(!is_valid_chain_buffer(&oob, NODE_STRIDE_USIZES));
        assert!(ValidatedChain::new(&oob, NODE_STRIDE_USIZES).is_none());
    }

    #[test]
    fn workload_quick_execution_outputs_all_8_tiers_verified_and_l1_faster_than_dram() {
        let cfg = RunConfig {
            iterations: 1,
            quick: true,
            cooldown_ms: 0,
            threads_override: Some(1),
            ..RunConfig::default()
        };
        let res = crate::execute_workload(&CacheLatencyLadderWorkload, &cfg);
        assert!(
            matches!(res.verification, VerificationStatus::Passed { .. }),
            "expected Passed verification, got {:?}",
            res.verification
        );
        assert_eq!(res.series_points.len(), 8);
        assert_eq!(res.series_points[0].x_label, "16 KiB");
        assert!((res.series_points[0].x_value - 16.0).abs() < 1e-9);
        assert_eq!(res.series_points[7].x_label, "256 MiB");
        assert!((res.series_points[7].x_value - 262_144.0).abs() < 1e-9);

        for pt in &res.series_points {
            assert!(
                pt.y_value.is_finite() && pt.y_value > 0.0,
                "invalid latency at {}: {}",
                pt.x_label,
                pt.y_value
            );
        }

        let l1 = res.extra_metrics["l1_16kib_ns"];
        let l2 = res.extra_metrics["l2_256kib_ns"];
        let l3 = res.extra_metrics["l3_32mib_ns"];
        let dram = res.extra_metrics["dram_256mib_ns"];
        let ratio = res.extra_metrics["dram_to_l1_ratio"];

        assert!(l1 > 0.0 && l2 > 0.0 && l3 > 0.0 && dram > 0.0);
        assert!(
            l1 * 2.0 < dram,
            "expected L1 16 KiB ({l1:.2} ns) to be significantly faster than DRAM 256 MiB ({dram:.2} ns)"
        );
        assert!(
            ratio > 2.0,
            "expected dram_to_l1_ratio > 2.0, got {ratio:.2}"
        );
        assert!((res.summary.primary() - dram).abs() < 1e-9);
    }
}
