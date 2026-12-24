pub mod baselines;
pub mod compare;
pub mod config;
pub mod data_dir;
pub mod model;
pub mod presets;
pub mod regression;
pub mod run_strategy;
pub mod scenarios;
pub mod stats;
pub mod storage;
pub mod stress;
pub mod telemetry;

pub use baselines::{
    BASELINE_REFERENCE_PROFILE, BASELINE_REFERENCE_SPEC, BASELINE_VERSION,
    BaselineReferenceProfile, WORKLOAD_BASELINES, WorkloadBaseline, all_baselines, lookup_baseline,
    recompute_composite_score, recompute_normalized_score,
};
pub use compare::{
    BatchDelta, ComparisonReport, HardwareDiffItem, Significance, WorkloadComparisonRow,
    compare_batches, diff_hardware, hardware_fingerprint_entries,
};
pub use config::{
    AppConfig, LanguagePreference, ThemePreference, app_config_path, load_app_config,
    save_app_config,
};
pub use data_dir::{
    DATA_DIR_ENV_VAR, DataDirResolution, DataDirSource, LegacyImportReport, count_batch_files,
    default_data_dir, dir_is_writable, import_legacy_batches, legacy_data_dir, resolve_data_dir,
    resolve_default_data_dir,
};
pub use model::{
    BenchmarkBatch, HardwareFingerprint, MetricUnit, SCHEMA_VERSION, SampleStats, ScenarioId,
    ScoreDirection, SeriesPoint, Subsystem, TelemetrySample, TelemetrySummary, VerificationStatus,
    WorkloadResult,
};
pub use presets::{CustomPreset, PresetCatalog, PresetError, PresetStore};
pub use regression::{
    DesktopProbeSummary, RegressionIoError, RegressionReport, RegressionThresholds,
    RegressionVerdict, WorkloadRegressionEntry, evaluate_regression, format_regression_markdown,
    load_desktop_probe, load_regression_report, save_regression_report_atomic, save_text_atomic,
};
pub use run_strategy::{
    MAX_RUN_ROUNDS, MAX_STRESS_MINUTES, MIN_RUN_ROUNDS, MIN_STRESS_MINUTES, RunProfile, RunStrategy,
};
pub use scenarios::{ScenarioProfile, ScenarioWorkloadWeight, builtin_scenarios, find_scenario};
pub use stats::{compute_sample_stats, normalized_score, weighted_geometric_mean};
pub use storage::{BatchStore, StorageError};
pub use stress::{
    DEFAULT_STRESS_MINUTES, STRESS_CPU_HOTSPOT_WORKLOAD_ID, STRESS_CPU_MAX_WORKLOAD_ID,
    STRESS_CPU_STANDARD_WORKLOAD_ID, STRESS_CPU_THERMAL_WORKLOAD_ID, STRESS_CPU_WORKLOAD_ID,
    STRESS_DUAL_PROGRESS_ID, STRESS_GPU_WORKLOAD_ID, STRESS_MINUTE_PRESETS, STRESS_WINDOW_SECS,
    StressIntensity, StressReference, StressTarget, is_stress_workload,
    stress_intensity_for_workload, stress_reference,
};
pub use telemetry::{
    ActiveTelemetryWindow, CLOCK_STRETCH_MIN_UTIL_PCT, CLOCK_STRETCH_RATIO_THRESHOLD,
    PREFLIGHT_IDLE_CPU_WARN_PCT, TelemetryProvider, WorkloadTelemetryCapture,
    detect_clock_stretching, steady_state_window_samples, summarize_telemetry_samples,
};
