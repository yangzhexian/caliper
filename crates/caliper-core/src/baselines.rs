use crate::model::{BenchmarkBatch, MetricUnit, ScenarioId, ScoreDirection, WorkloadResult};
use crate::scenarios::{ScenarioWorkloadWeight, find_scenario};
use crate::stats::{normalized_score, weighted_geometric_mean};
use serde::Serialize;

/// Active version identifier for Caliper's reference scoring baseline registry.
pub const BASELINE_VERSION: &str = "caliper-ref-2026-v1";

/// Human-readable description of the `1000 pts` reference hardware class for [`BASELINE_VERSION`].
pub const BASELINE_REFERENCE_SPEC: &str = "Mainstream 8C/16T AVX2 CPU (~5.0 GHz boost) + Dual-Channel DDR5-5600 CL36 + Mainstream 200W dGPU (~22 TFLOP/s FP32, ~400 GB/s VRAM, PCIe 4.0 x16) + Mainstream PCIe 4.0 x4 NVMe SSD (= 1000 pts per workload)";

/// Reference hardware profile metadata for transparent reporting and documentation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct BaselineReferenceProfile {
    pub version: &'static str,
    pub cpu: &'static str,
    pub memory: &'static str,
    pub gpu: &'static str,
    pub storage: &'static str,
    pub anchor_points: u32,
}

/// Structured specification of the [`BASELINE_VERSION`] `1000 pts` reference platform.
pub const BASELINE_REFERENCE_PROFILE: BaselineReferenceProfile = BaselineReferenceProfile {
    version: BASELINE_VERSION,
    cpu: "Mainstream 8C/16T x86_64 AVX2+FMA desktop CPU (~5.0 GHz boost, e.g. Ryzen 7 7700 / Core i5-14600K class)",
    memory: "Dual-channel DDR5-5600 CL36 desktop memory (~89.6 GB/s theoretical peak)",
    gpu: "Mainstream 200W discrete GPU (~22 TFLOP/s FP32, ~400 GB/s sustained VRAM Triad, PCIe 4.0 x16, e.g. RTX 4060 Ti / RTX 4070 / RX 7700 XT class)",
    storage: "Mainstream PCIe 4.0 x4 NVMe TLC SSD (unbuffered Windows Direct I/O)",
    anchor_points: 1000,
};

/// Single workload entry in Caliper's versioned reference baseline registry.
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct WorkloadBaseline {
    pub workload_id: &'static str,
    pub reference_value: f64,
    pub unit: MetricUnit,
    pub direction: ScoreDirection,
    pub rationale: &'static str,
    pub is_legacy: bool,
}

/// Canonical registry of all 22 built-in workloads (20 active + 2 legacy compatibility entries)
/// anchored to [`BASELINE_VERSION`] (`1000 pts` = reference machine).
pub const WORKLOAD_BASELINES: &[WorkloadBaseline] = &[
    // --- CPU (6 active + 1 legacy) ---
    WorkloadBaseline {
        workload_id: "cpu.scalar_boost.v1",
        reference_value: 850.0,
        unit: MetricUnit::Points,
        direction: ScoreDirection::HigherIsBetter,
        rationale: "Mainstream ~5.0 GHz desktop single-core scalar ALU+FMA dependency chain (~266M rounds/s).",
        is_legacy: false,
    },
    WorkloadBaseline {
        workload_id: "cpu.fp64_gemm_mt.v1",
        reference_value: 120.0,
        unit: MetricUnit::Gflops,
        direction: ScoreDirection::HigherIsBetter,
        rationale: "Legacy scalar-loop FP64 GEMM kernel retained unchanged for M0 batch compatibility.",
        is_legacy: true,
    },
    WorkloadBaseline {
        workload_id: "cpu.fp64_gemm_mt.v2",
        reference_value: 450.0,
        unit: MetricUnit::Gflops,
        direction: ScoreDirection::HigherIsBetter,
        rationale: "8C/16T AVX2+FMA blocked FP64 DGEMM (~450 GFLOP/s sustained; 16C AVX-512 flagship ~2.7x).",
        is_legacy: false,
    },
    WorkloadBaseline {
        workload_id: "cpu.fft_fp64_mt.v1",
        reference_value: 60.0,
        unit: MetricUnit::Gflops,
        direction: ScoreDirection::HigherIsBetter,
        rationale: "8C/16T AVX2+FMA 64K-point complex Radix-2 FFT/IFFT with cache-pressure overhead (~60 GFLOP/s).",
        is_legacy: false,
    },
    WorkloadBaseline {
        workload_id: "cpu.thread_scaling.v1",
        reference_value: 700.0,
        unit: MetricUnit::Gflops,
        direction: ScoreDirection::HigherIsBetter,
        rationale: "8C/16T AVX2+FMA peak-thread FP64 2D rotation sweep (~700 GFLOP/s; 16C AVX-512 ~2.4x).",
        is_legacy: false,
    },
    WorkloadBaseline {
        workload_id: "cpu.compression_mix.v1",
        reference_value: 11_500.0,
        unit: MetricUnit::MbPerSec,
        direction: ScoreDirection::HigherIsBetter,
        rationale: "8C/16T multi-threaded LZ4 compression + integer hash + round-trip verify (~11.5 GB/s raw).",
        is_legacy: false,
    },
    WorkloadBaseline {
        workload_id: "cpu.thermal_soak.v1",
        reference_value: 11_000.0,
        unit: MetricUnit::MbPerSec,
        direction: ScoreDirection::HigherIsBetter,
        rationale: "8C/16T sustained thermal-soak LZ4+hash throughput (~4% sustained headroom below burst).",
        is_legacy: false,
    },
    // --- Memory (3 active + 1 legacy) ---
    WorkloadBaseline {
        workload_id: "mem.stream_triad.v1",
        reference_value: 46.0,
        unit: MetricUnit::GbPerSec,
        direction: ScoreDirection::HigherIsBetter,
        rationale: "Dual-channel DDR5-5600 sustained STREAM Triad (accounts for x86 write-allocate traffic).",
        is_legacy: false,
    },
    WorkloadBaseline {
        workload_id: "mem.pointer_chase_latency.v1",
        reference_value: 75.0,
        unit: MetricUnit::Nanoseconds,
        direction: ScoreDirection::LowerIsBetter,
        rationale: "Legacy single-buffer random pointer-chase kernel retained unchanged for M0 batch compatibility.",
        is_legacy: true,
    },
    WorkloadBaseline {
        workload_id: "mem.cache_latency_ladder.v1",
        reference_value: 88.0,
        unit: MetricUnit::Nanoseconds,
        direction: ScoreDirection::LowerIsBetter,
        rationale: "Dual-channel DDR5-5600 CL36 256 MiB Sattolo random chase (includes TLB/page-walk cost).",
        is_legacy: false,
    },
    WorkloadBaseline {
        workload_id: "llm.decode_q4_cpu.v1",
        reference_value: 13.0,
        unit: MetricUnit::TokensPerSec,
        direction: ScoreDirection::HigherIsBetter,
        rationale: "Dual-channel DDR5-5600 read-bound 8B Q4_0 GEMV (~59 GB/s effective / 4.52 GB = ~13 tok/s).",
        is_legacy: false,
    },
    // --- GPU (6 active) ---
    WorkloadBaseline {
        workload_id: "gpu.fp32_compute.v1",
        reference_value: 22_000.0,
        unit: MetricUnit::Gflops,
        direction: ScoreDirection::HigherIsBetter,
        rationale: "Mainstream 200W dGPU WGSL FP32 FMA compute throughput (~22 TFLOP/s effective).",
        is_legacy: false,
    },
    WorkloadBaseline {
        workload_id: "gpu.fp16_gemm.v1",
        reference_value: 9_500.0,
        unit: MetricUnit::Gflops,
        direction: ScoreDirection::HigherIsBetter,
        rationale: "Mainstream 200W dGPU shared-memory tiled WGSL FP16 GEMM (shader ALU path, ~9.5 TFLOP/s).",
        is_legacy: false,
    },
    WorkloadBaseline {
        workload_id: "gpu.vram_bandwidth.v1",
        reference_value: 400.0,
        unit: MetricUnit::GbPerSec,
        direction: ScoreDirection::HigherIsBetter,
        rationale: "Mainstream 200W dGPU sustained large-buffer VRAM STREAM Triad (~400 GB/s).",
        is_legacy: false,
    },
    WorkloadBaseline {
        workload_id: "gpu.pcie_transfer.v1",
        reference_value: 24.0,
        unit: MetricUnit::GbPerSec,
        direction: ScoreDirection::HigherIsBetter,
        rationale: "PCIe 4.0 x16 Host<->Device staging bidirectional average transfer bandwidth (~24 GB/s).",
        is_legacy: false,
    },
    WorkloadBaseline {
        workload_id: "gpu.frame_pacing_sim.v1",
        reference_value: 900.0,
        unit: MetricUnit::Fps,
        direction: ScoreDirection::HigherIsBetter,
        rationale: "Mainstream 200W dGPU 1080p 64-light compute frame-pacing simulation (~1.11 ms/frame = 900 FPS).",
        is_legacy: false,
    },
    WorkloadBaseline {
        workload_id: "llm.decode_q4_gpu.v1",
        reference_value: 88.0,
        unit: MetricUnit::TokensPerSec,
        direction: ScoreDirection::HigherIsBetter,
        rationale: "Mainstream 200W dGPU VRAM-bound 8B Q4_0 GEMV (~400 GB/s / 4.52 GB = ~88 tok/s).",
        is_legacy: false,
    },
    // --- Storage (5 active) ---
    WorkloadBaseline {
        workload_id: "storage.seq1m_q8t1.v1",
        reference_value: 6_000.0,
        unit: MetricUnit::MbPerSec,
        direction: ScoreDirection::HigherIsBetter,
        rationale: "Mainstream PCIe 4.0 x4 NVMe SSD unbuffered Direct I/O Seq1M Q8T1 read (~6000 MB/s).",
        is_legacy: false,
    },
    WorkloadBaseline {
        workload_id: "storage.seq1m_q1t1.v1",
        reference_value: 3_200.0,
        unit: MetricUnit::MbPerSec,
        direction: ScoreDirection::HigherIsBetter,
        rationale: "Mainstream PCIe 4.0 x4 NVMe SSD unbuffered Direct I/O Seq1M Q1T1 read (~3200 MB/s).",
        is_legacy: false,
    },
    WorkloadBaseline {
        workload_id: "storage.rnd4k_q32t16.v1",
        reference_value: 400_000.0,
        unit: MetricUnit::Iops,
        direction: ScoreDirection::HigherIsBetter,
        rationale: "Mainstream PCIe 4.0 x4 NVMe SSD high-QD random 4K Direct I/O read (~400K IOPS).",
        is_legacy: false,
    },
    WorkloadBaseline {
        workload_id: "storage.rnd4k_q1t1.v1",
        reference_value: 14_000.0,
        unit: MetricUnit::Iops,
        direction: ScoreDirection::HigherIsBetter,
        rationale: "Mainstream PCIe 4.0 x4 NVMe SSD synchronous Q1T1 random 4K Direct I/O read (~71 us avg).",
        is_legacy: false,
    },
    WorkloadBaseline {
        workload_id: "storage.mixed_70r30w_4k.v1",
        reference_value: 180_000.0,
        unit: MetricUnit::Iops,
        direction: ScoreDirection::HigherIsBetter,
        rationale: "Mainstream PCIe 4.0 x4 NVMe SSD 70R/30W mixed 4K Q8T4 Direct I/O total (~180K IOPS).",
        is_legacy: false,
    },
];

/// Returns all registered workload baselines (active and legacy) in canonical order.
pub fn all_baselines() -> &'static [WorkloadBaseline] {
    WORKLOAD_BASELINES
}

/// Looks up the reference baseline definition for a given `workload_id`.
pub fn lookup_baseline(workload_id: &str) -> Option<&'static WorkloadBaseline> {
    WORKLOAD_BASELINES
        .iter()
        .find(|entry| entry.workload_id == workload_id)
}

/// Recomputes a workload result's normalized `1000 pts` score from its raw primary measurement
/// under the current [`BASELINE_VERSION`] registry.
///
/// Falls back to `result.normalized_score` if `result.workload_id` is not registered.
pub fn recompute_normalized_score(result: &WorkloadResult) -> f64 {
    let Some(baseline) = lookup_baseline(&result.workload_id) else {
        if let Some(stress) = crate::stress::stress_reference(&result.workload_id) {
            return normalized_score(
                result.summary.primary(),
                stress.reference_value,
                stress.direction,
            );
        }
        return result.normalized_score;
    };
    normalized_score(
        result.summary.primary(),
        baseline.reference_value,
        baseline.direction,
    )
}

/// Recomputes a batch's weighted geometric mean composite score from raw workload measurements
/// under the current [`BASELINE_VERSION`] registry.
///
/// Weight resolution order:
/// 1. Explicit `weights` slice when `Some(ws)` and non-empty.
/// 2. Built-in scenario weights from [`find_scenario`] when `batch.scenario_id != ScenarioId::Custom`
///    and at least one batch result matches the scenario's active workload weights.
/// 3. Equal weight (`1.0`) across all results in `batch.results` (for custom presets without
///    explicit weights, ad-hoc workload lists, or pure legacy batches).
pub fn recompute_composite_score(
    batch: &BenchmarkBatch,
    weights: Option<&[ScenarioWorkloadWeight]>,
) -> Option<f64> {
    if batch.results.is_empty() {
        return None;
    }

    if let Some(explicit) = weights
        && !explicit.is_empty()
    {
        return weighted_score_with_table(&batch.results, explicit);
    }

    if batch.scenario_id != ScenarioId::Custom
        && let Some(profile) = find_scenario(batch.scenario_id)
        && let Some(score) = weighted_score_with_table(&batch.results, &profile.workloads)
    {
        return Some(score);
    }

    let equal_pairs: Vec<(f64, f64)> = batch
        .results
        .iter()
        .map(|r| (recompute_normalized_score(r), 1.0))
        .collect();
    weighted_geometric_mean(&equal_pairs)
}

fn weighted_score_with_table(
    results: &[WorkloadResult],
    weights: &[ScenarioWorkloadWeight],
) -> Option<f64> {
    let pairs: Vec<(f64, f64)> = results
        .iter()
        .filter_map(|r| {
            weights
                .iter()
                .find(|w| w.workload_id == r.workload_id)
                .map(|w| (recompute_normalized_score(r), w.weight))
        })
        .collect();
    weighted_geometric_mean(&pairs)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{HardwareFingerprint, SCHEMA_VERSION, Subsystem, VerificationStatus};
    use crate::scenarios::builtin_scenarios;
    use crate::stats::compute_sample_stats;
    use std::collections::{BTreeMap, HashSet};

    #[test]
    fn baseline_registry_covers_all_22_workloads_with_unique_ids_and_valid_values() {
        let all = all_baselines();
        assert_eq!(all.len(), 22);
        let active_count = all.iter().filter(|b| !b.is_legacy).count();
        let legacy_count = all.iter().filter(|b| b.is_legacy).count();
        assert_eq!(active_count, 20);
        assert_eq!(legacy_count, 2);

        let mut seen = HashSet::new();
        for b in all {
            assert!(
                seen.insert(b.workload_id),
                "duplicate baseline id {}",
                b.workload_id
            );
            assert!(
                b.reference_value.is_finite() && b.reference_value > 0.0,
                "invalid reference value for {}: {}",
                b.workload_id,
                b.reference_value
            );
            assert!(
                !b.rationale.trim().is_empty(),
                "empty rationale for {}",
                b.workload_id
            );
            assert_eq!(lookup_baseline(b.workload_id), Some(b));
        }

        // Legacy baselines remain strictly unchanged.
        assert_eq!(
            lookup_baseline("cpu.fp64_gemm_mt.v1")
                .unwrap()
                .reference_value,
            120.0
        );
        assert!(lookup_baseline("cpu.fp64_gemm_mt.v1").unwrap().is_legacy);
        assert_eq!(
            lookup_baseline("mem.pointer_chase_latency.v1")
                .unwrap()
                .reference_value,
            75.0
        );
        assert!(
            lookup_baseline("mem.pointer_chase_latency.v1")
                .unwrap()
                .is_legacy
        );

        // Every workload referenced by all 5 built-in scenarios exists and is active.
        for scenario in builtin_scenarios() {
            for w in &scenario.workloads {
                let entry = lookup_baseline(&w.workload_id).unwrap_or_else(|| {
                    panic!(
                        "scenario {} references unregistered workload {}",
                        scenario.id.as_str(),
                        w.workload_id
                    )
                });
                assert!(
                    !entry.is_legacy,
                    "scenario {} should not reference legacy workload {}",
                    scenario.id.as_str(),
                    w.workload_id
                );
            }
        }
    }

    #[test]
    fn recomputes_normalized_and_composite_scores_from_raw_measurements() {
        let frame_res = WorkloadResult {
            workload_id: "gpu.frame_pacing_sim.v1".into(),
            display_name: "GPU Frame Pacing".into(),
            subsystem: Subsystem::Gpu,
            unit: MetricUnit::Fps,
            direction: ScoreDirection::HigherIsBetter,
            samples: vec![900.0, 900.0, 900.0],
            summary: compute_sample_stats(&[900.0, 900.0, 900.0]),
            // Stale pre-calibration inflated score using old 180 FPS reference:
            normalized_score: 5000.0,
            duration_ms: 400,
            verification: VerificationStatus::Passed {
                checksum: "ok".into(),
            },
            started_at_utc: None,
            ended_at_utc: None,
            telemetry: None,
            series_points: vec![],
            attributes: BTreeMap::new(),
            extra_metrics: BTreeMap::new(),
        };
        assert!((recompute_normalized_score(&frame_res) - 1000.0).abs() < 1e-9);

        let lat_res = WorkloadResult {
            workload_id: "mem.cache_latency_ladder.v1".into(),
            display_name: "Cache Latency".into(),
            subsystem: Subsystem::Memory,
            unit: MetricUnit::Nanoseconds,
            direction: ScoreDirection::LowerIsBetter,
            samples: vec![44.0, 44.0, 44.0],
            summary: compute_sample_stats(&[44.0, 44.0, 44.0]),
            normalized_score: 1704.5,
            duration_ms: 400,
            verification: VerificationStatus::Passed {
                checksum: "ok".into(),
            },
            started_at_utc: None,
            ended_at_utc: None,
            telemetry: None,
            series_points: vec![],
            attributes: BTreeMap::new(),
            extra_metrics: BTreeMap::new(),
        };
        // 88 / 44 * 1000 = 2000
        assert!((recompute_normalized_score(&lat_res) - 2000.0).abs() < 1e-9);

        let batch = BenchmarkBatch {
            schema_version: SCHEMA_VERSION,
            id: "b-recomp".into(),
            label: "Recompute".into(),
            tags: vec![],
            notes: String::new(),
            scenario_id: ScenarioId::Custom,
            created_at_utc: "2026-12-17T00:00:00Z".into(),
            app_version: "0.1.0".into(),
            hardware: HardwareFingerprint::default(),
            results: vec![frame_res, lat_res],
            composite_score: Some(9999.0),
            warnings: vec![],
            baseline_version: None,
            preset_id: None,
            preset_name: None,
            run_profile: None,
        };
        // Equal weights geometric mean of 1000 and 2000 = sqrt(2_000_000)
        let equal_comp = recompute_composite_score(&batch, None).unwrap();
        assert!((equal_comp - (1000.0_f64 * 2000.0).sqrt()).abs() < 1e-9);

        // Explicit weights: 0.75 * ln(1000) + 0.25 * ln(2000)
        let explicit = vec![
            ScenarioWorkloadWeight {
                workload_id: "gpu.frame_pacing_sim.v1".into(),
                weight: 0.75,
            },
            ScenarioWorkloadWeight {
                workload_id: "mem.cache_latency_ladder.v1".into(),
                weight: 0.25,
            },
        ];
        let weighted_comp = recompute_composite_score(&batch, Some(&explicit)).unwrap();
        let expected = (0.75 * 1000.0_f64.ln() + 0.25 * 2000.0_f64.ln()).exp();
        assert!((weighted_comp - expected).abs() < 1e-9);
    }
}
