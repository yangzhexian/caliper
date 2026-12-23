//! Dedicated sustained stress-test model (WP-506): CPU-only, GPU-only, or combined burn-in that
//! keeps the selected hardware at continuous full load for thermal and stability validation.
//!
//! Stress kernels are deliberately **not** part of [`crate::WORKLOAD_BASELINES`]: they are not
//! selectable inside presets and never influence scenario composite scores. Their own reference
//! values below only give sustained throughput a familiar `1000 pts` scale in comparisons.

use crate::model::{MetricUnit, ScoreDirection, Subsystem};
use serde::{Deserialize, Serialize};

/// Default stress duration in minutes.
pub const DEFAULT_STRESS_MINUTES: u64 = 10;
/// Quick duration shortcuts (minutes) offered by the desktop app.
pub const STRESS_MINUTE_PRESETS: [u64; 3] = [5, 10, 20];
/// Width of one throughput sampling window persisted as a time-series point (seconds).
pub const STRESS_WINDOW_SECS: u64 = 5;

/// Legacy WP-506 all-core FP64 DGEMM burn (kept read-only for historical batch compatibility).
pub const STRESS_CPU_WORKLOAD_ID: &str = "stress.cpu_burn.v1";
/// WP-507 standard steady all-core CPU stress (AVX2+FMA cap for cooler/paste A/B comparison).
pub const STRESS_CPU_STANDARD_WORKLOAD_ID: &str = "stress.cpu_burn_std.v2";
/// WP-507 maximum all-core CPU stress (widest available SIMD FMA for PPT/stability validation).
pub const STRESS_CPU_MAX_WORKLOAD_ID: &str = "stress.cpu_burn_max.v2";
/// WP-508 all-core peak-thermal CPU stress (L1-resident SIMD rotation saturating package PPT / 95 °C).
pub const STRESS_CPU_THERMAL_WORKLOAD_ID: &str = "stress.cpu_burn_thermal.v1";
/// WP-508 single-CCD / concentrated-core hotspot CPU stress (high heat-flux thermal-wall soak).
pub const STRESS_CPU_HOTSPOT_WORKLOAD_ID: &str = "stress.cpu_burn_hotspot.v1";
/// Sustained GPU FP32 FMA compute burn with bit-exact golden readback self-check.
pub const STRESS_GPU_WORKLOAD_ID: &str = "stress.gpu_burn.v1";
/// Progress identifier used while CPU and GPU burn simultaneously (never persisted as a result).
pub const STRESS_DUAL_PROGRESS_ID: &str = "stress.cpu_gpu_burn.v1";

/// CPU sustained stress intensity tier (WP-507 / WP-508).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum StressIntensity {
    /// Everyday heavy all-core load (AVX2+FMA cap), suited for thermal/cooler/paste comparisons.
    #[default]
    Standard,
    /// Widest available SIMD width (AVX-512 FMA where supported) for maximum current/stability burn.
    Maximum,
    /// All-core L1-resident SIMD rotation sustaining package PPT ceiling and 95 °C thermal wall.
    Thermal,
    /// Single-CCD / half-core L1-resident SIMD rotation concentrating boost voltage and heat flux.
    Hotspot,
}

impl StressIntensity {
    pub const ALL: [Self; 4] = [Self::Standard, Self::Maximum, Self::Thermal, Self::Hotspot];

    /// Stable machine identifier (`standard` / `maximum` / `thermal` / `hotspot`).
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Standard => "standard",
            Self::Maximum => "maximum",
            Self::Thermal => "thermal",
            Self::Hotspot => "hotspot",
        }
    }

    /// Parses `standard`, `maximum`, `thermal`, `hotspot` and common aliases (case-insensitive).
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "standard" | "std" | "normal" | "steady" => Some(Self::Standard),
            "max" | "maximum" | "extreme" | "full" => Some(Self::Maximum),
            "thermal" | "peak" | "peak_thermal" | "ppt" | "high_ppt" | "heat" => {
                Some(Self::Thermal)
            }
            "hotspot" | "hot" | "ccd" | "single_ccd" => Some(Self::Hotspot),
            _ => None,
        }
    }

    /// English display label (translated by the view layer).
    pub fn label(self) -> &'static str {
        match self {
            Self::Standard => "Standard steady",
            Self::Maximum => "Maximum burn",
            Self::Thermal => "Peak thermal",
            Self::Hotspot => "Single-CCD hotspot",
        }
    }

    /// Versioned workload ID for this CPU stress intensity tier.
    pub fn cpu_workload_id(self) -> &'static str {
        match self {
            Self::Standard => STRESS_CPU_STANDARD_WORKLOAD_ID,
            Self::Maximum => STRESS_CPU_MAX_WORKLOAD_ID,
            Self::Thermal => STRESS_CPU_THERMAL_WORKLOAD_ID,
            Self::Hotspot => STRESS_CPU_HOTSPOT_WORKLOAD_ID,
        }
    }
}

/// Returns the intensity tier encoded by a CPU stress `workload_id`, if any.
pub fn stress_intensity_for_workload(workload_id: &str) -> Option<StressIntensity> {
    match workload_id {
        STRESS_CPU_STANDARD_WORKLOAD_ID => Some(StressIntensity::Standard),
        STRESS_CPU_MAX_WORKLOAD_ID => Some(StressIntensity::Maximum),
        STRESS_CPU_THERMAL_WORKLOAD_ID => Some(StressIntensity::Thermal),
        STRESS_CPU_HOTSPOT_WORKLOAD_ID => Some(StressIntensity::Hotspot),
        _ => None,
    }
}

/// Which hardware a dedicated stress test keeps under continuous load.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum StressTarget {
    #[default]
    Cpu,
    Gpu,
    CpuGpu,
}

impl StressTarget {
    pub const ALL: [Self; 3] = [Self::Cpu, Self::Gpu, Self::CpuGpu];

    /// Stable machine identifier (`cpu` / `gpu` / `cpu_gpu`).
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Cpu => "cpu",
            Self::Gpu => "gpu",
            Self::CpuGpu => "cpu_gpu",
        }
    }

    /// Parses `cpu`, `gpu`, `cpu_gpu` / `both` / `all` / `dual` (case-insensitive).
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "cpu" => Some(Self::Cpu),
            "gpu" => Some(Self::Gpu),
            "cpu_gpu" | "cpu+gpu" | "both" | "all" | "dual" => Some(Self::CpuGpu),
            _ => None,
        }
    }

    /// English display label (translated by the view layer).
    pub fn label(self) -> &'static str {
        match self {
            Self::Cpu => "CPU",
            Self::Gpu => "GPU",
            Self::CpuGpu => "CPU + GPU",
        }
    }

    pub fn includes_cpu(self) -> bool {
        matches!(self, Self::Cpu | Self::CpuGpu)
    }

    pub fn includes_gpu(self) -> bool {
        matches!(self, Self::Gpu | Self::CpuGpu)
    }

    /// Workload ID reported in live progress for this target (defaults to Standard CPU tier).
    pub fn progress_workload_id(self) -> &'static str {
        self.progress_workload_id_with_intensity(StressIntensity::Standard)
    }

    /// Workload ID reported in live progress for this target and CPU intensity tier.
    pub fn progress_workload_id_with_intensity(self, intensity: StressIntensity) -> &'static str {
        match self {
            Self::Cpu => intensity.cpu_workload_id(),
            Self::Gpu => STRESS_GPU_WORKLOAD_ID,
            Self::CpuGpu => STRESS_DUAL_PROGRESS_ID,
        }
    }
}

/// Fixed scoring reference for a sustained stress kernel.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct StressReference {
    pub workload_id: &'static str,
    pub subsystem: Subsystem,
    pub unit: MetricUnit,
    pub direction: ScoreDirection,
    /// Sustained throughput equal to `1000 pts` on the reference machine.
    pub reference_value: f64,
}

const STRESS_REFERENCES: [StressReference; 6] = [
    StressReference {
        workload_id: STRESS_CPU_WORKLOAD_ID,
        subsystem: Subsystem::Cpu,
        unit: MetricUnit::Gflops,
        direction: ScoreDirection::HigherIsBetter,
        // Legacy WP-506 CPU burn reference retained unchanged for historical batch compatibility.
        reference_value: 400.0,
    },
    StressReference {
        workload_id: STRESS_CPU_STANDARD_WORKLOAD_ID,
        subsystem: Subsystem::Cpu,
        unit: MetricUnit::Gflops,
        direction: ScoreDirection::HigherIsBetter,
        // 8C/16T AVX2+FMA sustained heat-soaked DGEMM (~450 GFLOP/s).
        reference_value: 450.0,
    },
    StressReference {
        workload_id: STRESS_CPU_MAX_WORKLOAD_ID,
        subsystem: Subsystem::Cpu,
        unit: MetricUnit::Gflops,
        direction: ScoreDirection::HigherIsBetter,
        // 8C/16T widest-ISA sustained heat-soaked DGEMM (~500 GFLOP/s; 16C AVX-512 flagship ~4-5x).
        reference_value: 500.0,
    },
    StressReference {
        workload_id: STRESS_CPU_THERMAL_WORKLOAD_ID,
        subsystem: Subsystem::Cpu,
        unit: MetricUnit::Gflops,
        direction: ScoreDirection::HigherIsBetter,
        // 8C/16T AVX2+FMA sustained heat-soaked L1 orthogonal rotation (~680 GFLOP/s).
        reference_value: 680.0,
    },
    StressReference {
        workload_id: STRESS_CPU_HOTSPOT_WORKLOAD_ID,
        subsystem: Subsystem::Cpu,
        unit: MetricUnit::Gflops,
        direction: ScoreDirection::HigherIsBetter,
        // 8C/16T half-core / single-CCD sustained L1 orthogonal rotation (~350 GFLOP/s).
        reference_value: 350.0,
    },
    StressReference {
        workload_id: STRESS_GPU_WORKLOAD_ID,
        subsystem: Subsystem::Gpu,
        unit: MetricUnit::Gflops,
        direction: ScoreDirection::HigherIsBetter,
        // Mainstream 200W dGPU sustained WGSL FP32 FMA burn (~20 TFLOP/s heat-soaked).
        reference_value: 20_000.0,
    },
];

/// Reference definition for a stress workload ID, or `None` for regular workloads.
pub fn stress_reference(workload_id: &str) -> Option<&'static StressReference> {
    STRESS_REFERENCES
        .iter()
        .find(|r| r.workload_id == workload_id)
}

/// `true` when `workload_id` belongs to a dedicated stress kernel.
pub fn is_stress_workload(workload_id: &str) -> bool {
    workload_id.starts_with("stress.")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stress_target_round_trips_and_parses_aliases() {
        for t in StressTarget::ALL {
            assert_eq!(StressTarget::parse(t.as_str()), Some(t));
            let json = serde_json::to_string(&t).unwrap();
            assert_eq!(json, format!("\"{}\"", t.as_str()));
            assert_eq!(serde_json::from_str::<StressTarget>(&json).unwrap(), t);
        }
        assert_eq!(StressTarget::parse(" Both "), Some(StressTarget::CpuGpu));
        assert_eq!(StressTarget::parse("CPU+GPU"), Some(StressTarget::CpuGpu));
        assert_eq!(StressTarget::parse("ram"), None);
        assert!(StressTarget::Cpu.includes_cpu() && !StressTarget::Cpu.includes_gpu());
        assert!(!StressTarget::Gpu.includes_cpu() && StressTarget::Gpu.includes_gpu());
        assert!(StressTarget::CpuGpu.includes_cpu() && StressTarget::CpuGpu.includes_gpu());
        assert_eq!(
            StressTarget::CpuGpu.progress_workload_id(),
            STRESS_DUAL_PROGRESS_ID
        );
    }

    #[test]
    fn stress_intensity_round_trips_and_maps_distinct_versioned_workloads() {
        for tier in StressIntensity::ALL {
            assert_eq!(StressIntensity::parse(tier.as_str()), Some(tier));
            let json = serde_json::to_string(&tier).unwrap();
            assert_eq!(json, format!("\"{}\"", tier.as_str()));
            assert_eq!(
                serde_json::from_str::<StressIntensity>(&json).unwrap(),
                tier
            );
            assert_eq!(
                stress_intensity_for_workload(tier.cpu_workload_id()),
                Some(tier)
            );
            assert!(is_stress_workload(tier.cpu_workload_id()));
            assert!(stress_reference(tier.cpu_workload_id()).is_some());
        }
        assert_eq!(
            StressIntensity::parse("MAX"),
            Some(StressIntensity::Maximum)
        );
        assert_eq!(
            StressIntensity::parse("std"),
            Some(StressIntensity::Standard)
        );
        assert_eq!(
            StressIntensity::parse("peak_thermal"),
            Some(StressIntensity::Thermal)
        );
        assert_eq!(
            StressIntensity::parse("PPT"),
            Some(StressIntensity::Thermal)
        );
        assert_eq!(
            StressIntensity::parse("single_ccd"),
            Some(StressIntensity::Hotspot)
        );
        assert_eq!(
            StressIntensity::parse("ccd"),
            Some(StressIntensity::Hotspot)
        );
        assert_eq!(StressIntensity::parse("turbo"), None);

        let all_ids = [
            STRESS_CPU_WORKLOAD_ID,
            STRESS_CPU_STANDARD_WORKLOAD_ID,
            STRESS_CPU_MAX_WORKLOAD_ID,
            STRESS_CPU_THERMAL_WORKLOAD_ID,
            STRESS_CPU_HOTSPOT_WORKLOAD_ID,
        ];
        let unique: std::collections::HashSet<&str> = all_ids.into_iter().collect();
        assert_eq!(unique.len(), all_ids.len());
        assert_eq!(stress_intensity_for_workload(STRESS_CPU_WORKLOAD_ID), None);
        assert_eq!(
            StressTarget::Cpu.progress_workload_id_with_intensity(StressIntensity::Maximum),
            STRESS_CPU_MAX_WORKLOAD_ID
        );
        assert_eq!(
            StressTarget::Cpu.progress_workload_id_with_intensity(StressIntensity::Standard),
            STRESS_CPU_STANDARD_WORKLOAD_ID
        );
        assert_eq!(
            StressTarget::Cpu.progress_workload_id_with_intensity(StressIntensity::Thermal),
            STRESS_CPU_THERMAL_WORKLOAD_ID
        );
        assert_eq!(
            StressTarget::Cpu.progress_workload_id_with_intensity(StressIntensity::Hotspot),
            STRESS_CPU_HOTSPOT_WORKLOAD_ID
        );
    }

    #[test]
    fn stress_references_are_registered_outside_benchmark_baselines() {
        let legacy_cpu = stress_reference(STRESS_CPU_WORKLOAD_ID).expect("legacy v1 cpu ref");
        assert_eq!(legacy_cpu.subsystem, Subsystem::Cpu);
        assert_eq!(legacy_cpu.reference_value, 400.0);
        let std_cpu = stress_reference(STRESS_CPU_STANDARD_WORKLOAD_ID).expect("std v2 cpu ref");
        assert_eq!(std_cpu.subsystem, Subsystem::Cpu);
        let max_cpu = stress_reference(STRESS_CPU_MAX_WORKLOAD_ID).expect("max v2 cpu ref");
        assert_eq!(max_cpu.subsystem, Subsystem::Cpu);
        let thermal_cpu =
            stress_reference(STRESS_CPU_THERMAL_WORKLOAD_ID).expect("thermal v1 cpu ref");
        assert_eq!(thermal_cpu.subsystem, Subsystem::Cpu);
        let hotspot_cpu =
            stress_reference(STRESS_CPU_HOTSPOT_WORKLOAD_ID).expect("hotspot v1 cpu ref");
        assert_eq!(hotspot_cpu.subsystem, Subsystem::Cpu);
        let gpu = stress_reference(STRESS_GPU_WORKLOAD_ID).expect("gpu ref");
        assert_eq!(gpu.subsystem, Subsystem::Gpu);
        assert!(stress_reference("cpu.scalar_boost.v1").is_none());
        assert!(crate::lookup_baseline(STRESS_CPU_WORKLOAD_ID).is_none());
        assert!(crate::lookup_baseline(STRESS_CPU_STANDARD_WORKLOAD_ID).is_none());
        assert!(crate::lookup_baseline(STRESS_CPU_MAX_WORKLOAD_ID).is_none());
        assert!(crate::lookup_baseline(STRESS_CPU_THERMAL_WORKLOAD_ID).is_none());
        assert!(crate::lookup_baseline(STRESS_CPU_HOTSPOT_WORKLOAD_ID).is_none());
        assert!(is_stress_workload(STRESS_GPU_WORKLOAD_ID));
        assert!(!is_stress_workload("gpu.fp32_compute.v1"));
        assert_eq!(DEFAULT_STRESS_MINUTES, 10);
        assert!(STRESS_MINUTE_PRESETS.contains(&DEFAULT_STRESS_MINUTES));
    }
}
