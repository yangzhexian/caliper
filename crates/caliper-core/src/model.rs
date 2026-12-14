use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// Current persisted schema version. Additive changes must keep compatibility with v1.
pub const SCHEMA_VERSION: u32 = 1;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Subsystem {
    Cpu,
    Memory,
    Gpu,
    Storage,
    System,
}

impl Subsystem {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Cpu => "cpu",
            Self::Memory => "memory",
            Self::Gpu => "gpu",
            Self::Storage => "storage",
            Self::System => "system",
        }
    }

    pub fn parse(input: &str) -> Option<Self> {
        match input.trim().to_ascii_lowercase().as_str() {
            "cpu" => Some(Self::Cpu),
            "memory" | "mem" | "ram" => Some(Self::Memory),
            "gpu" => Some(Self::Gpu),
            "storage" | "disk" | "ssd" => Some(Self::Storage),
            "system" => Some(Self::System),
            _ => None,
        }
    }

    pub fn display_name(self) -> &'static str {
        match self {
            Self::Cpu => "CPU",
            Self::Memory => "Memory",
            Self::Gpu => "GPU",
            Self::Storage => "Storage",
            Self::System => "System",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MetricUnit {
    Gflops,
    GbPerSec,
    MbPerSec,
    Nanoseconds,
    Iops,
    TokensPerSec,
    Fps,
    Points,
    Seconds,
}

impl MetricUnit {
    pub fn symbol(self) -> &'static str {
        match self {
            Self::Gflops => "GFLOP/s",
            Self::GbPerSec => "GB/s",
            Self::MbPerSec => "MB/s",
            Self::Nanoseconds => "ns",
            Self::Iops => "IOPS",
            Self::TokensPerSec => "tok/s",
            Self::Fps => "FPS",
            Self::Points => "pts",
            Self::Seconds => "s",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ScoreDirection {
    HigherIsBetter,
    LowerIsBetter,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ScenarioId {
    Gaming,
    VideoRendering,
    ScientificComputing,
    DeepLearning,
    OverclockTuning,
    Custom,
}

impl ScenarioId {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Gaming => "gaming",
            Self::VideoRendering => "video_rendering",
            Self::ScientificComputing => "scientific_computing",
            Self::DeepLearning => "deep_learning",
            Self::OverclockTuning => "overclock_tuning",
            Self::Custom => "custom",
        }
    }

    pub fn parse(input: &str) -> Option<Self> {
        match input.trim().to_ascii_lowercase().as_str() {
            "gaming" => Some(Self::Gaming),
            "video_rendering" | "video" | "rendering" => Some(Self::VideoRendering),
            "scientific_computing" | "science" | "scientific" => Some(Self::ScientificComputing),
            "deep_learning" | "dl" | "ai" => Some(Self::DeepLearning),
            "overclock_tuning" | "tuning" | "overclock" | "oc" => Some(Self::OverclockTuning),
            "custom" => Some(Self::Custom),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct HardwareFingerprint {
    pub cpu_model: String,
    pub physical_cores: u32,
    pub logical_processors: u32,
    pub motherboard_vendor: String,
    pub motherboard_product: String,
    pub bios_version: String,
    pub memory_total_gib: f64,
    pub memory_configured_mt_s: Option<u32>,
    pub memory_dimm_count: Option<u32>,
    pub gpu_adapters: Vec<String>,
    pub storage_devices: Vec<String>,
    pub os_version: String,
    pub power_plan: String,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SampleStats {
    pub count: usize,
    pub mean: f64,
    pub median: f64,
    pub trimmed_mean: f64,
    pub min: f64,
    pub max: f64,
    pub std_dev: f64,
    pub cv_percent: f64,
    pub p95: f64,
}

impl SampleStats {
    /// Primary representative metric used for scoring and multi-batch deltas.
    pub fn primary(&self) -> f64 {
        if self.count >= 5 {
            self.trimmed_mean
        } else {
            self.median
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum VerificationStatus {
    Passed { checksum: String },
    Failed { expected: String, actual: String },
    NotApplicable,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct TelemetrySummary {
    pub avg_cpu_temp_c: Option<f64>,
    pub peak_cpu_temp_c: Option<f64>,
    pub avg_cpu_power_w: Option<f64>,
    pub peak_cpu_power_w: Option<f64>,
    pub avg_cpu_clock_mhz: Option<f64>,
    pub avg_effective_clock_mhz: Option<f64>,
    pub avg_gpu_temp_c: Option<f64>,
    pub avg_gpu_power_w: Option<f64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SeriesPoint {
    pub x_label: String,
    pub x_value: f64,
    pub y_value: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WorkloadResult {
    pub workload_id: String,
    pub display_name: String,
    pub subsystem: Subsystem,
    pub unit: MetricUnit,
    pub direction: ScoreDirection,
    pub samples: Vec<f64>,
    pub summary: SampleStats,
    pub normalized_score: f64,
    pub duration_ms: u64,
    pub verification: VerificationStatus,
    #[serde(default)]
    pub telemetry: Option<TelemetrySummary>,
    #[serde(default)]
    pub series_points: Vec<SeriesPoint>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub attributes: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub extra_metrics: BTreeMap<String, f64>,
}

impl WorkloadResult {
    /// Returns performance-per-watt if CPU or GPU average power telemetry is available.
    pub fn perf_per_watt(&self) -> Option<f64> {
        let tel = self.telemetry.as_ref()?;
        let watts = match self.subsystem {
            Subsystem::Gpu => tel.avg_gpu_power_w.or(tel.avg_cpu_power_w),
            _ => tel.avg_cpu_power_w,
        }?;
        if watts > 1.0 && self.normalized_score.is_finite() {
            Some(self.normalized_score / watts)
        } else {
            None
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BenchmarkBatch {
    pub schema_version: u32,
    pub id: String,
    pub label: String,
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(default)]
    pub notes: String,
    pub scenario_id: ScenarioId,
    pub created_at_utc: String,
    pub app_version: String,
    #[serde(default)]
    pub hardware: HardwareFingerprint,
    pub results: Vec<WorkloadResult>,
    #[serde(default)]
    pub composite_score: Option<f64>,
    #[serde(default)]
    pub warnings: Vec<String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn deserializes_legacy_v1_workload_result_without_attributes_or_extra_metrics() {
        let legacy_json = r#"{
            "workload_id": "cpu.fp64_gemm_mt.v1",
            "display_name": "CPU Multi-Core FP64 GEMM (Verified)",
            "subsystem": "cpu",
            "unit": "gflops",
            "direction": "higher_is_better",
            "samples": [120.0],
            "summary": { "count": 1, "mean": 120.0, "median": 120.0, "trimmed_mean": 120.0, "min": 120.0, "max": 120.0, "std_dev": 0.0, "cv_percent": 0.0, "p95": 120.0 },
            "normalized_score": 1000.0,
            "duration_ms": 500,
            "verification": { "status": "passed", "checksum": "ok" }
        }"#;

        let res: WorkloadResult = serde_json::from_str(legacy_json).expect("legacy v1 json");
        assert!(res.attributes.is_empty());
        assert!(res.extra_metrics.is_empty());
    }

    #[test]
    fn subsystem_as_str_and_parse_cover_all_variants_aliases_and_invalid_inputs() {
        let cases = [
            ("cpu", Subsystem::Cpu),
            ("  CPU  ", Subsystem::Cpu),
            ("memory", Subsystem::Memory),
            ("mem", Subsystem::Memory),
            ("RAM", Subsystem::Memory),
            ("gpu", Subsystem::Gpu),
            ("storage", Subsystem::Storage),
            ("disk", Subsystem::Storage),
            ("SSD", Subsystem::Storage),
            ("system", Subsystem::System),
        ];
        for (raw, expected) in cases {
            assert_eq!(Subsystem::parse(raw), Some(expected), "input={raw}");
        }

        for variant in [
            Subsystem::Cpu,
            Subsystem::Memory,
            Subsystem::Gpu,
            Subsystem::Storage,
            Subsystem::System,
        ] {
            assert_eq!(Subsystem::parse(variant.as_str()), Some(variant));
        }

        for invalid in ["", "  ", "nvme", "network", "all", "cpu,storage"] {
            assert_eq!(Subsystem::parse(invalid), None, "invalid={invalid}");
        }
    }
}
