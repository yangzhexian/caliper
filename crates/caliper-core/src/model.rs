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
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub avg_cpu_util_pct: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub avg_mem_used_gib: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub clock_stretch_ratio: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub clock_stretching_detected: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub peak_gpu_temp_c: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub peak_gpu_power_w: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub avg_gpu_clock_mhz: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub peak_gpu_mem_used_mib: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub avg_gpu_fan_pct: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ccd_temp_delta_c: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sample_count: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
    /// Deprecated in WP-505: retained solely for Schema v1 deserialization backward compatibility.
    /// New batches never populate or serialize motherboard temperature.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub avg_board_temp_c: Option<f64>,
    /// Deprecated in WP-505: retained solely for Schema v1 deserialization backward compatibility.
    /// New batches never populate or serialize motherboard temperature.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub peak_board_temp_c: Option<f64>,
    /// Average GPU engine utilization percentage.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub avg_gpu_util_pct: Option<f64>,
    /// Final-1/3 steady-state average CPU temperature (°C, WP-507).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub steady_cpu_temp_c: Option<f64>,
    /// Final-1/3 steady-state average CPU package power (W, WP-507).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub steady_cpu_power_w: Option<f64>,
    /// Final-1/3 steady-state average CPU effective clock (MHz, WP-507).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub steady_effective_clock_mhz: Option<f64>,
    /// Final-1/3 steady-state average GPU temperature (°C, WP-507).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub steady_gpu_temp_c: Option<f64>,
    /// Final-1/3 steady-state average GPU board power (W, WP-507).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub steady_gpu_power_w: Option<f64>,
    /// Final-1/3 steady-state average GPU core clock (MHz, WP-507).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub steady_gpu_clock_mhz: Option<f64>,
}

/// Single time-series telemetry sample serialized as one line in `<batch_id>.tel.jsonl`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct TelemetrySample {
    pub timestamp_utc: String,
    pub elapsed_ms: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workload_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cpu_util_pct: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cpu_clock_mhz: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cpu_effective_clock_mhz: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cpu_temp_c: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ccd_temp_delta_c: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cpu_power_w: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mem_used_gib: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gpu_temp_c: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gpu_power_w: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gpu_clock_mhz: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gpu_mem_used_mib: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gpu_fan_pct: Option<f64>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub per_core_util_pct: Vec<f64>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub per_core_clock_mhz: Vec<f64>,
    /// Deprecated in WP-505: retained solely for Schema v1 deserialization backward compatibility.
    /// New samples never populate or serialize motherboard temperature.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub board_temp_c: Option<f64>,
    /// GPU engine utilization percentage.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gpu_util_pct: Option<f64>,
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
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub started_at_utc: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ended_at_utc: Option<String>,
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
    /// Returns the representative average power draw in watts for this workload's subsystem.
    pub fn avg_power_w(&self) -> Option<f64> {
        let tel = self.telemetry.as_ref()?;
        let watts = match self.subsystem {
            Subsystem::Gpu => tel.avg_gpu_power_w.or(tel.avg_cpu_power_w),
            _ => tel.avg_cpu_power_w,
        }?;
        (watts.is_finite() && watts > 0.0).then_some(watts)
    }

    /// Returns the representative peak temperature in Celsius for this workload's subsystem.
    pub fn peak_temp_c(&self) -> Option<f64> {
        let tel = self.telemetry.as_ref()?;
        let temp = match self.subsystem {
            Subsystem::Gpu => tel
                .peak_gpu_temp_c
                .or(tel.avg_gpu_temp_c)
                .or(tel.peak_cpu_temp_c)
                .or(tel.avg_cpu_temp_c),
            _ => tel.peak_cpu_temp_c.or(tel.avg_cpu_temp_c),
        }?;
        temp.is_finite().then_some(temp)
    }

    /// Returns performance-per-watt if CPU or GPU average power telemetry is available.
    pub fn perf_per_watt(&self) -> Option<f64> {
        let watts = self.avg_power_w()?;
        if watts > 1.0 && self.normalized_score.is_finite() {
            Some(self.normalized_score / watts)
        } else {
            None
        }
    }

    /// Returns the final-1/3 steady-state average temperature (°C) for this workload's subsystem.
    pub fn steady_temp_c(&self) -> Option<f64> {
        let tel = self.telemetry.as_ref()?;
        let temp = match self.subsystem {
            Subsystem::Gpu => tel.steady_gpu_temp_c,
            _ => tel.steady_cpu_temp_c,
        }?;
        temp.is_finite().then_some(temp)
    }

    /// Returns the final-1/3 steady-state average power (W) for this workload's subsystem.
    pub fn steady_power_w(&self) -> Option<f64> {
        let tel = self.telemetry.as_ref()?;
        let watts = match self.subsystem {
            Subsystem::Gpu => tel.steady_gpu_power_w,
            _ => tel.steady_cpu_power_w,
        }?;
        (watts.is_finite() && watts > 0.0).then_some(watts)
    }

    /// Returns the final-1/3 steady-state effective clock (CPU) or core clock (GPU) in MHz.
    pub fn steady_effective_clock_mhz(&self) -> Option<f64> {
        let tel = self.telemetry.as_ref()?;
        let mhz = match self.subsystem {
            Subsystem::Gpu => tel.steady_gpu_clock_mhz,
            _ => tel.steady_effective_clock_mhz,
        }?;
        (mhz.is_finite() && mhz > 0.0).then_some(mhz)
    }

    /// Returns sustained throughput decay percentage (`thermal_throttle_index_pct`) when recorded.
    pub fn thermal_throttle_index_pct(&self) -> Option<f64> {
        self.extra_metrics
            .get("thermal_throttle_index_pct")
            .copied()
            .filter(|v| v.is_finite())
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
    /// Reference baseline registry version used to compute persisted normalized scores (e.g. `"caliper-ref-2026-v1"`).
    /// Absent (`None`) in legacy M0–M4 v1 batches.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub baseline_version: Option<String>,
    /// Optional custom preset ID when executed via a saved `CustomPreset`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preset_id: Option<String>,
    /// Optional human-readable custom preset name when executed via a saved `CustomPreset`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preset_name: Option<String>,
    /// How the run was scheduled (quick / standard / custom rounds / stress loop).
    /// Absent (`None`) in batches recorded before WP-504.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run_profile: Option<crate::run_strategy::RunProfile>,
}

impl BenchmarkBatch {
    /// Returns the custom preset name when present and non-empty, otherwise falls back to
    /// the canonical `scenario_id` string.
    pub fn display_scenario(&self) -> &str {
        self.preset_name
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| self.scenario_id.as_str())
    }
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
        assert!(res.started_at_utc.is_none());
        assert!(res.ended_at_utc.is_none());
        assert!(res.attributes.is_empty());
        assert!(res.extra_metrics.is_empty());
    }

    #[test]
    fn deserializes_legacy_v1_telemetry_summary_losslessly() {
        let legacy_tel = r#"{
            "avg_cpu_temp_c": 75.5,
            "peak_cpu_temp_c": 82.0,
            "avg_cpu_power_w": 172.0,
            "peak_cpu_power_w": 188.0,
            "avg_cpu_clock_mhz": 5125.0,
            "avg_effective_clock_mhz": 5050.0,
            "avg_gpu_temp_c": null,
            "avg_gpu_power_w": null
        }"#;

        let tel: TelemetrySummary = serde_json::from_str(legacy_tel).expect("legacy v1 telemetry");
        assert_eq!(tel.avg_cpu_temp_c, Some(75.5));
        assert_eq!(tel.peak_cpu_temp_c, Some(82.0));
        assert_eq!(tel.avg_cpu_clock_mhz, Some(5125.0));
        assert_eq!(tel.avg_effective_clock_mhz, Some(5050.0));
        assert!(tel.avg_cpu_util_pct.is_none());
        assert!(tel.avg_mem_used_gib.is_none());
        assert!(tel.clock_stretch_ratio.is_none());
        assert!(tel.clock_stretching_detected.is_none());
        assert!(tel.peak_gpu_temp_c.is_none());
        assert!(tel.sample_count.is_none());
        assert!(tel.source.is_none());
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

    #[test]
    fn deserializes_legacy_v1_benchmark_batch_without_baseline_or_preset_fields() {
        let legacy_batch_json = r#"{
            "schema_version": 1,
            "id": "20261214-160000-leg1",
            "label": "Legacy M4 Batch",
            "tags": ["bios:1402"],
            "notes": "Recorded before WP-501",
            "scenario_id": "overclock_tuning",
            "created_at_utc": "2026-12-14T08:00:00Z",
            "app_version": "0.1.0",
            "hardware": {
                "cpu_model": "AMD Ryzen 9 9950X",
                "physical_cores": 16,
                "logical_processors": 32,
                "bios_version": "1402"
            },
            "results": [],
            "composite_score": 1820.5,
            "warnings": []
        }"#;

        let batch: BenchmarkBatch =
            serde_json::from_str(legacy_batch_json).expect("legacy v1 batch json");
        assert_eq!(batch.schema_version, SCHEMA_VERSION);
        assert_eq!(batch.id, "20261214-160000-leg1");
        assert_eq!(batch.baseline_version, None);
        assert_eq!(batch.preset_id, None);
        assert_eq!(batch.preset_name, None);
        assert_eq!(batch.run_profile, None);
        assert_eq!(batch.display_scenario(), "overclock_tuning");

        let reserialized = serde_json::to_string(&batch).expect("serialize batch");
        assert!(!reserialized.contains("baseline_version"));
        assert!(!reserialized.contains("preset_id"));
        assert!(!reserialized.contains("preset_name"));
        assert!(!reserialized.contains("run_profile"));
    }

    #[test]
    fn legacy_v1_board_temp_fields_deserialize_losslessly_and_new_outputs_omit_them() {
        // Legacy v1 .tel.jsonl line with deprecated `board_temp_c` must deserialize without error.
        let legacy_board_line = r#"{"timestamp_utc":"2026-12-14T08:00:00Z","elapsed_ms":500,"cpu_temp_c":71.5,"board_temp_c":41.0,"gpu_util_pct":97.0}"#;
        let sample: TelemetrySample =
            serde_json::from_str(legacy_board_line).expect("legacy sample with board_temp_c");
        assert_eq!(sample.cpu_temp_c, Some(71.5));
        assert_eq!(sample.board_temp_c, Some(41.0));
        assert_eq!(sample.gpu_util_pct, Some(97.0));

        // Legacy v1 batch JSON with deprecated `avg_board_temp_c` / `peak_board_temp_c` must deserialize losslessly.
        let legacy_tel_json = r#"{"avg_cpu_temp_c":70.0,"peak_cpu_temp_c":78.5,"avg_board_temp_c":39.0,"peak_board_temp_c":43.5}"#;
        let tel: TelemetrySummary =
            serde_json::from_str(legacy_tel_json).expect("legacy summary with board temps");
        assert_eq!(tel.avg_cpu_temp_c, Some(70.0));
        assert_eq!(tel.peak_cpu_temp_c, Some(78.5));
        assert_eq!(tel.avg_board_temp_c, Some(39.0));
        assert_eq!(tel.peak_board_temp_c, Some(43.5));

        // Fresh samples and summaries omit deprecated motherboard temperature fields on disk.
        let fresh_sample = TelemetrySample {
            timestamp_utc: "2026-12-20T08:00:00Z".into(),
            elapsed_ms: 500,
            cpu_temp_c: Some(72.0),
            gpu_temp_c: Some(64.0),
            ..Default::default()
        };
        let fresh_sample_json = serde_json::to_string(&fresh_sample).unwrap();
        assert!(!fresh_sample_json.contains("board_temp_c"));

        let fresh_summary = TelemetrySummary {
            avg_cpu_temp_c: Some(72.0),
            peak_cpu_temp_c: Some(76.0),
            ..Default::default()
        };
        let fresh_summary_json = serde_json::to_string(&fresh_summary).unwrap();
        assert!(!fresh_summary_json.contains("avg_board_temp_c"));
        assert!(!fresh_summary_json.contains("peak_board_temp_c"));

        // Minimal v1 payloads lacking optional fields still deserialize cleanly.
        let minimal_line = r#"{"timestamp_utc":"2026-12-14T08:00:00Z","elapsed_ms":500}"#;
        let min_sample: TelemetrySample = serde_json::from_str(minimal_line).unwrap();
        assert!(min_sample.board_temp_c.is_none());
        assert!(min_sample.gpu_util_pct.is_none());

        let min_tel: TelemetrySummary = serde_json::from_str(r#"{"avg_cpu_temp_c":70.0}"#).unwrap();
        assert!(min_tel.avg_board_temp_c.is_none());
        assert!(min_tel.peak_board_temp_c.is_none());
        assert!(min_tel.avg_gpu_util_pct.is_none());
    }
}
