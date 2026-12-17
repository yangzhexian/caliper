use crate::storage_io::{DirectIoFile, IoPhaseStats, IoRunParams, SECTOR_ALIGN, io_mode_label};
use crate::{IterationMeasurement, RunConfig, Workload};
use caliper_core::{MetricUnit, ScoreDirection, SeriesPoint, Subsystem};
use std::collections::BTreeMap;
use std::hint::black_box;
use std::path::Path;
use std::time::Duration;

const NORMAL_FILE_BYTES: u64 = 256 * 1024 * 1024;
const QUICK_FILE_BYTES: u64 = 32 * 1024 * 1024;
const SEQ_BLOCK_BYTES: usize = 1024 * 1024;

const SEED_SEQ_Q8T1: u64 = 0xA101_5E08_71C2_44B9;
const SEED_SEQ_Q1T1: u64 = 0xA102_5E01_71C2_44B9;
const SEED_RND_Q32T16: u64 = 0xB203_4B32_16F0_99D1;
const SEED_RND_Q1T1: u64 = 0xB204_4B01_01F0_99D1;
const SEED_MIXED_70R30W: u64 = 0xC305_7030_0804_EE17;
const WRITE_SEED_XOR: u64 = 0xA5A5_5A5A_1357_9BDF;

/// Sequential 1 MiB Q8T1 unbuffered Direct I/O read & write workload.
pub struct Seq1mQ8T1Workload;

impl Workload for Seq1mQ8T1Workload {
    fn id(&self) -> &'static str {
        "storage.seq1m_q8t1.v1"
    }

    fn display_name(&self) -> &'static str {
        "Storage Sequential 1 MiB (Q8T1)"
    }

    fn subsystem(&self) -> Subsystem {
        Subsystem::Storage
    }

    fn unit(&self) -> MetricUnit {
        MetricUnit::MbPerSec
    }

    fn direction(&self) -> ScoreDirection {
        ScoreDirection::HigherIsBetter
    }

    fn reference_value(&self) -> f64 {
        crate::baseline_reference_value(self.id())
    }

    fn run_warmup(&self, config: &RunConfig) {
        let warmup_cfg = warmup_config(config);
        black_box(self.run_iteration(&warmup_cfg).value);
    }

    fn run_iteration(&self, config: &RunConfig) -> IterationMeasurement {
        run_sequential_workload(config, 8, SEED_SEQ_Q8T1)
    }
}

/// Sequential 1 MiB Q1T1 unbuffered Direct I/O read & write workload.
pub struct Seq1mQ1T1Workload;

impl Workload for Seq1mQ1T1Workload {
    fn id(&self) -> &'static str {
        "storage.seq1m_q1t1.v1"
    }

    fn display_name(&self) -> &'static str {
        "Storage Sequential 1 MiB (Q1T1)"
    }

    fn subsystem(&self) -> Subsystem {
        Subsystem::Storage
    }

    fn unit(&self) -> MetricUnit {
        MetricUnit::MbPerSec
    }

    fn direction(&self) -> ScoreDirection {
        ScoreDirection::HigherIsBetter
    }

    fn reference_value(&self) -> f64 {
        crate::baseline_reference_value(self.id())
    }

    fn run_warmup(&self, config: &RunConfig) {
        let warmup_cfg = warmup_config(config);
        black_box(self.run_iteration(&warmup_cfg).value);
    }

    fn run_iteration(&self, config: &RunConfig) -> IterationMeasurement {
        run_sequential_workload(config, 1, SEED_SEQ_Q1T1)
    }
}

/// Random 4 KiB Q32T16 high-concurrency Direct I/O read & write workload.
pub struct Rnd4kQ32T16Workload;

impl Workload for Rnd4kQ32T16Workload {
    fn id(&self) -> &'static str {
        "storage.rnd4k_q32t16.v1"
    }

    fn display_name(&self) -> &'static str {
        "Storage Random 4 KiB (Q32T16)"
    }

    fn subsystem(&self) -> Subsystem {
        Subsystem::Storage
    }

    fn unit(&self) -> MetricUnit {
        MetricUnit::Iops
    }

    fn direction(&self) -> ScoreDirection {
        ScoreDirection::HigherIsBetter
    }

    fn reference_value(&self) -> f64 {
        crate::baseline_reference_value(self.id())
    }

    fn run_warmup(&self, config: &RunConfig) {
        let warmup_cfg = warmup_config(config);
        black_box(self.run_iteration(&warmup_cfg).value);
    }

    fn run_iteration(&self, config: &RunConfig) -> IterationMeasurement {
        run_rnd4k_q32t16(config)
    }
}

/// Random 4 KiB Q1T1 low-latency Direct I/O read & write workload with latency percentile curve.
pub struct Rnd4kQ1T1Workload;

impl Workload for Rnd4kQ1T1Workload {
    fn id(&self) -> &'static str {
        "storage.rnd4k_q1t1.v1"
    }

    fn display_name(&self) -> &'static str {
        "Storage Random 4 KiB (Q1T1)"
    }

    fn subsystem(&self) -> Subsystem {
        Subsystem::Storage
    }

    fn unit(&self) -> MetricUnit {
        MetricUnit::Iops
    }

    fn direction(&self) -> ScoreDirection {
        ScoreDirection::HigherIsBetter
    }

    fn reference_value(&self) -> f64 {
        crate::baseline_reference_value(self.id())
    }

    fn run_warmup(&self, config: &RunConfig) {
        let warmup_cfg = warmup_config(config);
        black_box(self.run_iteration(&warmup_cfg).value);
    }

    fn run_iteration(&self, config: &RunConfig) -> IterationMeasurement {
        run_rnd4k_q1t1(config)
    }
}

/// Mixed 70% random read / 30% random write 4 KiB Q8T4 Direct I/O workload.
pub struct Mixed70r30w4kWorkload;

impl Workload for Mixed70r30w4kWorkload {
    fn id(&self) -> &'static str {
        "storage.mixed_70r30w_4k.v1"
    }

    fn display_name(&self) -> &'static str {
        "Storage Mixed 70R/30W 4 KiB (Q8T4)"
    }

    fn subsystem(&self) -> Subsystem {
        Subsystem::Storage
    }

    fn unit(&self) -> MetricUnit {
        MetricUnit::Iops
    }

    fn direction(&self) -> ScoreDirection {
        ScoreDirection::HigherIsBetter
    }

    fn reference_value(&self) -> f64 {
        crate::baseline_reference_value(self.id())
    }

    fn run_warmup(&self, config: &RunConfig) {
        let warmup_cfg = warmup_config(config);
        black_box(self.run_iteration(&warmup_cfg).value);
    }

    fn run_iteration(&self, config: &RunConfig) -> IterationMeasurement {
        run_mixed_70r30w(config)
    }
}

fn warmup_config(config: &RunConfig) -> RunConfig {
    RunConfig {
        quick: true,
        ..config.clone()
    }
}

fn file_bytes_for_config(config: &RunConfig) -> u64 {
    if config.quick {
        QUICK_FILE_BYTES
    } else {
        NORMAL_FILE_BYTES
    }
}

fn base_attributes(dir: &Path) -> BTreeMap<String, String> {
    let mut attrs = BTreeMap::new();
    attrs.insert("io_mode".into(), io_mode_label().into());
    attrs.insert("storage_dir".into(), dir.display().to_string());
    attrs
}

fn io_error_measurement(dir: &Path, context: &str, err: &std::io::Error) -> IterationMeasurement {
    IterationMeasurement {
        value: 0.0,
        checksum: Some(format!("{context}: {err}")),
        verification_ok: false,
        expected_checksum: Some("direct_io=ok".into()),
        attributes: base_attributes(dir),
        ..IterationMeasurement::new(0.0)
    }
}

fn run_sequential_workload(
    config: &RunConfig,
    queue_depth: usize,
    read_seed: u64,
) -> IterationMeasurement {
    let dir = config.resolved_storage_dir();
    let file_bytes = file_bytes_for_config(config);
    let write_seed = read_seed ^ WRITE_SEED_XOR;

    let file = match DirectIoFile::create(&dir, file_bytes) {
        Ok(f) => f,
        Err(err) => return io_error_measurement(&dir, "create_direct_io_file", &err),
    };
    if let Err(err) = file.prefill(read_seed) {
        return io_error_measurement(&dir, "prefill", &err);
    }

    let chunks = file_bytes / SEQ_BLOCK_BYTES as u64;
    let read_params = IoRunParams {
        block_size: SEQ_BLOCK_BYTES,
        queue_depth,
        threads: 1,
        min_ops: chunks,
        max_ops: if config.quick { chunks * 2 } else { chunks * 4 },
        target_duration: Duration::from_millis(if config.quick { 200 } else { 1000 }),
        read_ratio_pct: 100,
        read_seed,
        write_seed,
        sequential: true,
        full_inline_verify: false,
    };
    let read_stats = match file.execute_io(&read_params) {
        Ok(s) => s,
        Err(err) => return io_error_measurement(&dir, "seq_read", &err),
    };

    let write_params = IoRunParams {
        block_size: SEQ_BLOCK_BYTES,
        queue_depth,
        threads: 1,
        min_ops: chunks,
        max_ops: if config.quick { chunks } else { chunks * 2 },
        target_duration: Duration::from_millis(if config.quick { 150 } else { 800 }),
        read_ratio_pct: 0,
        read_seed,
        write_seed,
        sequential: true,
        full_inline_verify: false,
    };
    let write_stats = match file.execute_io(&write_params) {
        Ok(s) => s,
        Err(err) => return io_error_measurement(&dir, "seq_write", &err),
    };

    let readback_samples = spread_file_samples(file.total_4k_blocks(), write_seed, 32);
    let readback = match file.verify_written_samples(&readback_samples) {
        Ok(r) => r,
        Err(err) => return io_error_measurement(&dir, "seq_readback_verify", &err),
    };

    let (verification_ok, checksum, expected_checksum) =
        summarize_two_phase_verification(&read_stats, &write_stats, readback);

    let read_mb_s = read_stats.read_mb_s();
    let mut extra_metrics = BTreeMap::new();
    extra_metrics.insert("read_mb_s".into(), read_mb_s);
    extra_metrics.insert("write_mb_s".into(), write_stats.write_mb_s());
    extra_metrics.insert("read_iops".into(), read_stats.read_iops());
    extra_metrics.insert("write_iops".into(), write_stats.write_iops());
    extra_metrics.insert("p99_read_lat_us".into(), read_stats.read_latency.p99_us);
    extra_metrics.insert("p99_write_lat_us".into(), write_stats.write_latency.p99_us);

    IterationMeasurement {
        value: read_mb_s,
        checksum: Some(checksum),
        verification_ok,
        expected_checksum: Some(expected_checksum),
        attributes: base_attributes(&dir),
        extra_metrics,
        ..IterationMeasurement::new(read_mb_s)
    }
}

fn run_rnd4k_q32t16(config: &RunConfig) -> IterationMeasurement {
    let dir = config.resolved_storage_dir();
    let file_bytes = file_bytes_for_config(config);
    let read_seed = SEED_RND_Q32T16;
    let write_seed = read_seed ^ WRITE_SEED_XOR;

    let file = match DirectIoFile::create(&dir, file_bytes) {
        Ok(f) => f,
        Err(err) => return io_error_measurement(&dir, "create_direct_io_file", &err),
    };
    if let Err(err) = file.prefill(read_seed) {
        return io_error_measurement(&dir, "prefill", &err);
    }

    let read_stats = match file.execute_io(&IoRunParams {
        block_size: SECTOR_ALIGN,
        queue_depth: 32,
        threads: 16,
        min_ops: if config.quick { 512 } else { 2_048 },
        max_ops: if config.quick { 32_768 } else { 500_000 },
        target_duration: Duration::from_millis(if config.quick { 200 } else { 1200 }),
        read_ratio_pct: 100,
        read_seed,
        write_seed,
        sequential: false,
        full_inline_verify: false,
    }) {
        Ok(s) => s,
        Err(err) => return io_error_measurement(&dir, "rnd4k_q32t16_read", &err),
    };

    let write_stats = match file.execute_io(&IoRunParams {
        block_size: SECTOR_ALIGN,
        queue_depth: 32,
        threads: 16,
        min_ops: if config.quick { 512 } else { 1_024 },
        max_ops: if config.quick { 8_192 } else { 65_536 },
        target_duration: Duration::from_millis(if config.quick { 150 } else { 1000 }),
        read_ratio_pct: 0,
        read_seed,
        write_seed,
        sequential: false,
        full_inline_verify: false,
    }) {
        Ok(s) => s,
        Err(err) => return io_error_measurement(&dir, "rnd4k_q32t16_write", &err),
    };

    let sample_limit = write_stats.written_samples.len().min(64);
    let readback = match file.verify_written_samples(&write_stats.written_samples[..sample_limit]) {
        Ok(r) => r,
        Err(err) => return io_error_measurement(&dir, "rnd4k_q32t16_verify", &err),
    };

    let (verification_ok, checksum, expected_checksum) =
        summarize_two_phase_verification(&read_stats, &write_stats, readback);

    let read_iops = read_stats.read_iops();
    let mut extra_metrics = BTreeMap::new();
    extra_metrics.insert("read_iops".into(), read_iops);
    extra_metrics.insert("write_iops".into(), write_stats.write_iops());
    extra_metrics.insert("read_mb_s".into(), read_stats.read_mb_s());
    extra_metrics.insert("write_mb_s".into(), write_stats.write_mb_s());
    extra_metrics.insert("p50_lat_us".into(), read_stats.read_latency.p50_us);
    extra_metrics.insert("p95_lat_us".into(), read_stats.read_latency.p95_us);
    extra_metrics.insert("p99_lat_us".into(), read_stats.read_latency.p99_us);

    IterationMeasurement {
        value: read_iops,
        checksum: Some(checksum),
        verification_ok,
        expected_checksum: Some(expected_checksum),
        attributes: base_attributes(&dir),
        extra_metrics,
        ..IterationMeasurement::new(read_iops)
    }
}

fn run_rnd4k_q1t1(config: &RunConfig) -> IterationMeasurement {
    let dir = config.resolved_storage_dir();
    let file_bytes = file_bytes_for_config(config);
    let read_seed = SEED_RND_Q1T1;
    let write_seed = read_seed ^ WRITE_SEED_XOR;

    let file = match DirectIoFile::create(&dir, file_bytes) {
        Ok(f) => f,
        Err(err) => return io_error_measurement(&dir, "create_direct_io_file", &err),
    };
    if let Err(err) = file.prefill(read_seed) {
        return io_error_measurement(&dir, "prefill", &err);
    }

    let read_stats = match file.execute_io(&IoRunParams {
        block_size: SECTOR_ALIGN,
        queue_depth: 1,
        threads: 1,
        min_ops: if config.quick { 128 } else { 256 },
        max_ops: if config.quick { 4_096 } else { 65_536 },
        target_duration: Duration::from_millis(if config.quick { 200 } else { 1000 }),
        read_ratio_pct: 100,
        read_seed,
        write_seed,
        sequential: false,
        full_inline_verify: true,
    }) {
        Ok(s) => s,
        Err(err) => return io_error_measurement(&dir, "rnd4k_q1t1_read", &err),
    };

    let write_stats = match file.execute_io(&IoRunParams {
        block_size: SECTOR_ALIGN,
        queue_depth: 1,
        threads: 1,
        min_ops: if config.quick { 128 } else { 256 },
        max_ops: if config.quick { 2_048 } else { 32_768 },
        target_duration: Duration::from_millis(if config.quick { 150 } else { 800 }),
        read_ratio_pct: 0,
        read_seed,
        write_seed,
        sequential: false,
        full_inline_verify: false,
    }) {
        Ok(s) => s,
        Err(err) => return io_error_measurement(&dir, "rnd4k_q1t1_write", &err),
    };

    let readback = match file.verify_written_samples(&write_stats.written_samples) {
        Ok(r) => r,
        Err(err) => return io_error_measurement(&dir, "rnd4k_q1t1_verify", &err),
    };

    let (verification_ok, checksum, expected_checksum) =
        summarize_two_phase_verification(&read_stats, &write_stats, readback);

    let read_iops = read_stats.read_iops();
    let lat = read_stats.read_latency;

    let mut attrs = base_attributes(&dir);
    attrs.insert("series_unit".into(), "us".into());

    let mut extra_metrics = BTreeMap::new();
    extra_metrics.insert("read_iops".into(), read_iops);
    extra_metrics.insert("write_iops".into(), write_stats.write_iops());
    extra_metrics.insert("read_mb_s".into(), read_stats.read_mb_s());
    extra_metrics.insert("write_mb_s".into(), write_stats.write_mb_s());
    extra_metrics.insert("avg_lat_us".into(), lat.avg_us);
    extra_metrics.insert("p50_lat_us".into(), lat.p50_us);
    extra_metrics.insert("p95_lat_us".into(), lat.p95_us);
    extra_metrics.insert("p99_lat_us".into(), lat.p99_us);

    let series_points = vec![
        SeriesPoint {
            x_label: "P50".into(),
            x_value: 50.0,
            y_value: lat.p50_us,
        },
        SeriesPoint {
            x_label: "P90".into(),
            x_value: 90.0,
            y_value: lat.p90_us,
        },
        SeriesPoint {
            x_label: "P95".into(),
            x_value: 95.0,
            y_value: lat.p95_us,
        },
        SeriesPoint {
            x_label: "P99".into(),
            x_value: 99.0,
            y_value: lat.p99_us,
        },
        SeriesPoint {
            x_label: "P99.9".into(),
            x_value: 99.9,
            y_value: lat.p999_us,
        },
    ];

    IterationMeasurement {
        value: read_iops,
        checksum: Some(checksum),
        verification_ok,
        expected_checksum: Some(expected_checksum),
        series_points,
        attributes: attrs,
        extra_metrics,
    }
}

fn run_mixed_70r30w(config: &RunConfig) -> IterationMeasurement {
    let dir = config.resolved_storage_dir();
    let file_bytes = file_bytes_for_config(config);
    let base_seed = SEED_MIXED_70R30W;
    let write_seed = base_seed ^ WRITE_SEED_XOR;

    let file = match DirectIoFile::create(&dir, file_bytes) {
        Ok(f) => f,
        Err(err) => return io_error_measurement(&dir, "create_direct_io_file", &err),
    };
    if let Err(err) = file.prefill(base_seed) {
        return io_error_measurement(&dir, "prefill", &err);
    }

    let stats = match file.execute_io(&IoRunParams {
        block_size: SECTOR_ALIGN,
        queue_depth: 8,
        threads: 4,
        min_ops: if config.quick { 256 } else { 1_024 },
        max_ops: if config.quick { 16_384 } else { 200_000 },
        target_duration: Duration::from_millis(if config.quick { 200 } else { 1200 }),
        read_ratio_pct: 70,
        read_seed: base_seed,
        write_seed,
        sequential: false,
        full_inline_verify: true,
    }) {
        Ok(s) => s,
        Err(err) => return io_error_measurement(&dir, "mixed_70r30w", &err),
    };

    let sample_limit = stats.written_samples.len().min(64);
    let readback = match file.verify_written_samples(&stats.written_samples[..sample_limit]) {
        Ok(r) => r,
        Err(err) => return io_error_measurement(&dir, "mixed_readback_verify", &err),
    };

    let (verification_ok, checksum, expected_checksum) = match (stats.verification_ok, readback) {
        (true, Ok(rb_digest)) => (
            true,
            format!(
                "digest={:016x}, r_ops={}, w_ops={}",
                stats.digest ^ rb_digest,
                stats.read_ops,
                stats.write_ops
            ),
            "blocks=verified, readback=exact".into(),
        ),
        (false, _) => (
            false,
            stats
                .failed_detail
                .clone()
                .unwrap_or_else(|| "mixed read verification mismatch".into()),
            "blocks=verified, readback=exact".into(),
        ),
        (true, Err(detail)) => (false, detail, "blocks=verified, readback=exact".into()),
    };

    let total_iops = stats.total_iops();
    let mut extra_metrics = BTreeMap::new();
    extra_metrics.insert("total_iops".into(), total_iops);
    extra_metrics.insert("read_iops".into(), stats.read_iops());
    extra_metrics.insert("write_iops".into(), stats.write_iops());
    extra_metrics.insert("total_mb_s".into(), stats.total_mb_s());
    extra_metrics.insert("p99_read_lat_us".into(), stats.read_latency.p99_us);
    extra_metrics.insert("p99_write_lat_us".into(), stats.write_latency.p99_us);

    IterationMeasurement {
        value: total_iops,
        checksum: Some(checksum),
        verification_ok,
        expected_checksum: Some(expected_checksum),
        attributes: base_attributes(&dir),
        extra_metrics,
        ..IterationMeasurement::new(total_iops)
    }
}

fn spread_file_samples(total_blocks: u64, seed: u64, max_samples: usize) -> Vec<(u64, u64)> {
    if total_blocks == 0 || max_samples == 0 {
        return Vec::new();
    }
    let count = max_samples.min(total_blocks as usize);
    let mut out = Vec::with_capacity(count);
    for i in 0..count {
        let block = if count == 1 {
            0
        } else {
            ((total_blocks - 1) * (i as u64)) / ((count - 1) as u64)
        };
        out.push((block, seed));
    }
    out
}

fn summarize_two_phase_verification(
    read_stats: &IoPhaseStats,
    write_stats: &IoPhaseStats,
    readback: Result<u64, String>,
) -> (bool, String, String) {
    let expected = "read_blocks=verified, write_readback=exact".to_string();
    if !read_stats.verification_ok {
        return (
            false,
            read_stats
                .failed_detail
                .clone()
                .unwrap_or_else(|| "read block verification mismatch".into()),
            expected,
        );
    }
    if !write_stats.verification_ok {
        return (
            false,
            write_stats
                .failed_detail
                .clone()
                .unwrap_or_else(|| "write phase error".into()),
            expected,
        );
    }
    match readback {
        Ok(rb_digest) => (
            true,
            format!(
                "digest={:016x}, r_ops={}, w_ops={}",
                read_stats.digest ^ rb_digest,
                read_stats.read_ops,
                write_stats.write_ops
            ),
            expected,
        ),
        Err(detail) => (false, detail, expected),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::execute_workload;
    use caliper_core::VerificationStatus;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU64, Ordering};

    static STORAGE_TEST_SEQ: AtomicU64 = AtomicU64::new(1);

    fn temp_storage_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "caliper-storage-wl-{name}-{}-{}",
            std::process::id(),
            STORAGE_TEST_SEQ.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir_all(&dir).expect("create storage dir");
        dir
    }

    #[test]
    fn all_five_storage_workloads_execute_verify_and_leave_zero_tmp_files() {
        let dir = temp_storage_dir("all5");
        let cfg = RunConfig {
            iterations: 1,
            quick: true,
            cooldown_ms: 0,
            storage_dir: Some(dir.clone()),
            ..RunConfig::default()
        };

        let seq8 = execute_workload(&Seq1mQ8T1Workload, &cfg);
        assert!(matches!(
            seq8.verification,
            VerificationStatus::Passed { .. }
        ));
        assert_eq!(
            seq8.attributes.get("io_mode").map(String::as_str),
            Some(io_mode_label())
        );
        assert!(seq8.extra_metrics["read_mb_s"] > 0.0);
        assert!(seq8.extra_metrics["write_mb_s"] > 0.0);
        assert!(seq8.extra_metrics.contains_key("p99_read_lat_us"));
        assert!(seq8.extra_metrics.contains_key("p99_write_lat_us"));

        let seq1 = execute_workload(&Seq1mQ1T1Workload, &cfg);
        assert!(matches!(
            seq1.verification,
            VerificationStatus::Passed { .. }
        ));
        assert!(seq1.extra_metrics["read_mb_s"] > 0.0);

        let rnd32 = execute_workload(&Rnd4kQ32T16Workload, &cfg);
        assert!(matches!(
            rnd32.verification,
            VerificationStatus::Passed { .. }
        ));
        assert!(rnd32.extra_metrics["read_iops"] > 0.0);
        assert!(rnd32.extra_metrics["write_iops"] > 0.0);
        assert!(rnd32.extra_metrics.contains_key("p50_lat_us"));
        assert!(rnd32.extra_metrics.contains_key("p95_lat_us"));
        assert!(rnd32.extra_metrics.contains_key("p99_lat_us"));

        let rnd1 = execute_workload(&Rnd4kQ1T1Workload, &cfg);
        assert!(matches!(
            rnd1.verification,
            VerificationStatus::Passed { .. }
        ));
        assert!(rnd1.extra_metrics["read_iops"] > 0.0);
        assert!(rnd1.extra_metrics.contains_key("avg_lat_us"));
        assert_eq!(rnd1.series_points.len(), 5);
        assert_eq!(rnd1.series_points[0].x_label, "P50");
        assert_eq!(rnd1.series_points[4].x_label, "P99.9");

        let mixed = execute_workload(&Mixed70r30w4kWorkload, &cfg);
        assert!(matches!(
            mixed.verification,
            VerificationStatus::Passed { .. }
        ));
        assert!(mixed.extra_metrics["total_iops"] > 0.0);
        assert!(mixed.extra_metrics["read_iops"] > 0.0);
        assert!(mixed.extra_metrics["write_iops"] > 0.0);
        assert!(mixed.extra_metrics["total_mb_s"] > 0.0);
        assert!(mixed.extra_metrics.contains_key("p99_read_lat_us"));
        assert!(mixed.extra_metrics.contains_key("p99_write_lat_us"));

        let remaining_tmp = std::fs::read_dir(&dir)
            .expect("read storage dir")
            .filter_map(Result::ok)
            .filter(|e| e.path().extension().and_then(|s| s.to_str()) == Some("tmp"))
            .count();
        assert_eq!(remaining_tmp, 0, "temp files leaked in {}", dir.display());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn tampered_readback_produces_failed_verification_status() {
        let dir = temp_storage_dir("tamper");
        let file = DirectIoFile::create(&dir, 4 * 1024 * 1024).expect("create 4 MiB file");
        let seed = 0xCAFE_1234_5678_90AB;
        file.prefill(seed).expect("prefill");

        // Corrupt a single byte in block 7 on disk.
        let mut buf = crate::storage_io::AlignedBuffer::new(SECTOR_ALIGN).expect("buf");
        file.read_block_raw(7, &mut buf).expect("read block 7");
        buf.as_mut_slice()[512] ^= 0x40;
        file.write_block_raw(7, &buf)
            .expect("write corrupted block 7");

        let read_stats = file
            .execute_io(&IoRunParams {
                block_size: SECTOR_ALIGN,
                queue_depth: 1,
                threads: 1,
                min_ops: 16,
                max_ops: 16,
                target_duration: Duration::ZERO,
                read_ratio_pct: 100,
                read_seed: seed,
                write_seed: seed ^ WRITE_SEED_XOR,
                sequential: true,
                full_inline_verify: true,
            })
            .expect("read io");
        assert!(!read_stats.verification_ok);

        struct TamperedMock {
            detail: String,
        }
        impl Workload for TamperedMock {
            fn id(&self) -> &'static str {
                "storage.tampered_mock.v1"
            }
            fn display_name(&self) -> &'static str {
                "Tampered Storage Mock"
            }
            fn subsystem(&self) -> Subsystem {
                Subsystem::Storage
            }
            fn unit(&self) -> MetricUnit {
                MetricUnit::Iops
            }
            fn direction(&self) -> ScoreDirection {
                ScoreDirection::HigherIsBetter
            }
            fn reference_value(&self) -> f64 {
                1000.0
            }
            fn run_iteration(&self, _config: &RunConfig) -> IterationMeasurement {
                let (ok, checksum, expected) = summarize_two_phase_verification(
                    &IoPhaseStats {
                        ops: 16,
                        read_ops: 16,
                        write_ops: 0,
                        read_bytes: 16 * SECTOR_ALIGN as u64,
                        write_bytes: 0,
                        elapsed_s: 0.01,
                        read_latency: Default::default(),
                        write_latency: Default::default(),
                        verification_ok: false,
                        failed_detail: Some(self.detail.clone()),
                        digest: 0,
                        written_samples: Vec::new(),
                    },
                    &IoPhaseStats {
                        ops: 0,
                        read_ops: 0,
                        write_ops: 0,
                        read_bytes: 0,
                        write_bytes: 0,
                        elapsed_s: 0.01,
                        read_latency: Default::default(),
                        write_latency: Default::default(),
                        verification_ok: true,
                        failed_detail: None,
                        digest: 0,
                        written_samples: Vec::new(),
                    },
                    Ok(0),
                );
                IterationMeasurement {
                    value: 100.0,
                    checksum: Some(checksum),
                    verification_ok: ok,
                    expected_checksum: Some(expected),
                    ..IterationMeasurement::new(100.0)
                }
            }
        }

        let res = execute_workload(
            &TamperedMock {
                detail: read_stats
                    .failed_detail
                    .clone()
                    .unwrap_or_else(|| "block=7 mismatch".into()),
            },
            &RunConfig {
                iterations: 1,
                quick: true,
                ..RunConfig::default()
            },
        );
        assert!(matches!(
            res.verification,
            VerificationStatus::Failed { .. }
        ));

        drop(file);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
