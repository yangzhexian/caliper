pub mod compare;
pub mod config;
pub mod model;
pub mod scenarios;
pub mod stats;
pub mod storage;
pub mod telemetry;

pub use compare::{
    BatchDelta, ComparisonReport, HardwareDiffItem, Significance, WorkloadComparisonRow,
    compare_batches, diff_hardware, hardware_fingerprint_entries,
};
pub use config::{AppConfig, ThemePreference, app_config_path, load_app_config, save_app_config};
pub use model::{
    BenchmarkBatch, HardwareFingerprint, MetricUnit, SCHEMA_VERSION, SampleStats, ScenarioId,
    ScoreDirection, SeriesPoint, Subsystem, TelemetrySample, TelemetrySummary, VerificationStatus,
    WorkloadResult,
};
pub use scenarios::{ScenarioProfile, ScenarioWorkloadWeight, builtin_scenarios, find_scenario};
pub use stats::{compute_sample_stats, normalized_score, weighted_geometric_mean};
pub use storage::{BatchStore, StorageError, default_data_dir};
pub use telemetry::{
    ActiveTelemetryWindow, CLOCK_STRETCH_MIN_UTIL_PCT, CLOCK_STRETCH_RATIO_THRESHOLD,
    PREFLIGHT_IDLE_CPU_WARN_PCT, TelemetryProvider, WorkloadTelemetryCapture,
    detect_clock_stretching, summarize_telemetry_samples,
};
