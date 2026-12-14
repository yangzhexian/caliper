pub mod compare;
pub mod model;
pub mod scenarios;
pub mod stats;
pub mod storage;

pub use compare::{
    BatchDelta, ComparisonReport, HardwareDiffItem, Significance, WorkloadComparisonRow,
    compare_batches, diff_hardware,
};
pub use model::{
    BenchmarkBatch, HardwareFingerprint, MetricUnit, SCHEMA_VERSION, SampleStats, ScenarioId,
    ScoreDirection, SeriesPoint, Subsystem, TelemetrySummary, VerificationStatus, WorkloadResult,
};
pub use scenarios::{ScenarioProfile, ScenarioWorkloadWeight, builtin_scenarios, find_scenario};
pub use stats::{compute_sample_stats, normalized_score, weighted_geometric_mean};
pub use storage::{BatchStore, StorageError, default_data_dir};
