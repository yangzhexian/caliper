use caliper_core::{
    BASELINE_VERSION, BenchmarkBatch, ComparisonReport, HardwareFingerprint, MetricUnit,
    SCHEMA_VERSION, ScenarioId, ScoreDirection, SeriesPoint, Subsystem, TelemetrySample,
    TelemetrySummary, VerificationStatus, WorkloadResult, compare_batches, compute_sample_stats,
    lookup_baseline, normalized_score, weighted_geometric_mean,
};
use std::collections::BTreeMap;

struct SampleTuningSpec {
    id: &'static str,
    label: &'static str,
    ram_mt: u32,
    power_plan: &'static str,
    sc: f64,
    gemm: f64,
    bw: f64,
    lat: f64,
    gpu_tflops: f64,
    gpu_vram_gb_s: f64,
    ssd_iops: f64,
    cpu_temp_c: f64,
    cpu_watts: f64,
    cpu_clock_mhz: f64,
    ccd_delta_c: f64,
    gpu_temp_c: f64,
    gpu_watts: f64,
    thread_scale: f64,
    ladder_ns: [f64; 8],
}

fn make_workload_result(
    wid: &str,
    name: &str,
    sub: Subsystem,
    unit: MetricUnit,
    dir: ScoreDirection,
    val: f64,
    ref_v: f64,
    telemetry: TelemetrySummary,
) -> WorkloadResult {
    let samples = vec![val * 0.996, val, val * 1.004];
    let summary = compute_sample_stats(&samples);
    let ref_v = lookup_baseline(wid)
        .map(|b| b.reference_value)
        .unwrap_or(ref_v);
    WorkloadResult {
        workload_id: wid.into(),
        display_name: name.into(),
        subsystem: sub,
        unit,
        direction: dir,
        samples,
        summary,
        normalized_score: normalized_score(val, ref_v, dir),
        duration_ms: 1500,
        verification: VerificationStatus::Passed {
            checksum: "verified".into(),
        },
        started_at_utc: None,
        ended_at_utc: None,
        telemetry: Some(telemetry),
        series_points: vec![],
        attributes: BTreeMap::new(),
        extra_metrics: BTreeMap::new(),
    }
}

fn build_thread_scaling_result(spec: &SampleTuningSpec, tel: TelemetrySummary) -> WorkloadResult {
    let base_curve = [
        ("1T", 1.0, 21.5),
        ("2T", 2.0, 42.2),
        ("4T", 4.0, 82.8),
        ("8T", 8.0, 158.0),
        ("16T", 16.0, 286.0),
        ("32T", 32.0, 344.0),
    ];
    let points: Vec<SeriesPoint> = base_curve
        .into_iter()
        .map(|(lbl, threads, gflops)| SeriesPoint {
            x_label: lbl.into(),
            x_value: threads,
            y_value: gflops * spec.thread_scale,
        })
        .collect();
    let max_val = points.last().map_or(344.0, |p| p.y_value);
    let single_val = points.first().map_or(21.5, |p| p.y_value);
    let mut res = make_workload_result(
        "cpu.thread_scaling.v1",
        "CPU Thread Scaling Sweep (1T -> 32T)",
        Subsystem::Cpu,
        MetricUnit::Gflops,
        ScoreDirection::HigherIsBetter,
        max_val,
        240.0,
        tel,
    );
    res.series_points = points;
    res.extra_metrics
        .insert("mp_ratio".into(), max_val / single_val);
    res
}

fn build_cache_ladder_result(spec: &SampleTuningSpec, tel: TelemetrySummary) -> WorkloadResult {
    let tiers = [
        ("16 KiB", 16.0),
        ("64 KiB", 64.0),
        ("256 KiB", 256.0),
        ("1 MiB", 1_024.0),
        ("8 MiB", 8_192.0),
        ("32 MiB", 32_768.0),
        ("128 MiB", 131_072.0),
        ("256 MiB", 262_144.0),
    ];
    let points: Vec<SeriesPoint> = tiers
        .into_iter()
        .zip(spec.ladder_ns)
        .map(|((lbl, kib), ns)| SeriesPoint {
            x_label: lbl.into(),
            x_value: kib,
            y_value: ns,
        })
        .collect();
    let dram = spec.ladder_ns[7];
    let mut res = make_workload_result(
        "mem.cache_latency_ladder.v1",
        "Cache & Memory Latency Ladder",
        Subsystem::Memory,
        MetricUnit::Nanoseconds,
        ScoreDirection::LowerIsBetter,
        dram,
        75.0,
        tel,
    );
    res.series_points = points;
    res.extra_metrics
        .insert("l1_16kib_ns".into(), spec.ladder_ns[0]);
    res.extra_metrics
        .insert("l3_32mib_ns".into(), spec.ladder_ns[5]);
    res.extra_metrics.insert("dram_256mib_ns".into(), dram);
    res
}

fn build_sample_batch(spec: &SampleTuningSpec) -> BenchmarkBatch {
    let cpu_tel = TelemetrySummary {
        avg_cpu_temp_c: Some(spec.cpu_temp_c - 4.0),
        peak_cpu_temp_c: Some(spec.cpu_temp_c),
        avg_cpu_power_w: Some(spec.cpu_watts),
        peak_cpu_power_w: Some(spec.cpu_watts + 6.0),
        avg_cpu_clock_mhz: Some(spec.cpu_clock_mhz),
        avg_effective_clock_mhz: Some(spec.cpu_clock_mhz - 35.0),
        ccd_temp_delta_c: Some(spec.ccd_delta_c),
        ..Default::default()
    };
    let mem_tel = TelemetrySummary {
        avg_cpu_temp_c: Some(spec.cpu_temp_c - 16.0),
        peak_cpu_temp_c: Some(spec.cpu_temp_c - 12.0),
        avg_cpu_power_w: Some((spec.cpu_watts * 0.56).round()),
        peak_cpu_power_w: Some((spec.cpu_watts * 0.62).round()),
        avg_cpu_clock_mhz: Some(spec.cpu_clock_mhz + 120.0),
        ccd_temp_delta_c: Some((spec.ccd_delta_c * 0.65).max(1.2)),
        ..Default::default()
    };
    let gpu_tel = TelemetrySummary {
        avg_cpu_temp_c: Some(58.0),
        peak_cpu_temp_c: Some(63.0),
        avg_cpu_power_w: Some(62.0),
        avg_gpu_temp_c: Some(spec.gpu_temp_c - 3.5),
        peak_gpu_temp_c: Some(spec.gpu_temp_c),
        avg_gpu_power_w: Some(spec.gpu_watts),
        peak_gpu_power_w: Some(spec.gpu_watts + 12.0),
        avg_gpu_clock_mhz: Some(2680.0 + (spec.thread_scale - 1.0) * 1400.0),
        ..Default::default()
    };
    let ssd_tel = TelemetrySummary {
        avg_cpu_temp_c: Some(52.0),
        peak_cpu_temp_c: Some(56.0),
        avg_cpu_power_w: Some(48.0),
        ..Default::default()
    };

    let results = vec![
        make_workload_result(
            "cpu.scalar_boost.v1",
            "CPU Single-Core Boost",
            Subsystem::Cpu,
            MetricUnit::Points,
            ScoreDirection::HigherIsBetter,
            spec.sc,
            1000.0,
            TelemetrySummary {
                avg_cpu_temp_c: Some(spec.cpu_temp_c - 22.0),
                peak_cpu_temp_c: Some(spec.cpu_temp_c - 17.0),
                avg_cpu_power_w: Some((spec.cpu_watts * 0.34).round()),
                peak_cpu_power_w: Some((spec.cpu_watts * 0.39).round()),
                avg_cpu_clock_mhz: Some(spec.cpu_clock_mhz + 420.0),
                ccd_temp_delta_c: Some(spec.ccd_delta_c * 0.5),
                ..Default::default()
            },
        ),
        make_workload_result(
            "cpu.fp64_gemm_mt.v1",
            "CPU Multi-Core FP64 GEMM",
            Subsystem::Cpu,
            MetricUnit::Gflops,
            ScoreDirection::HigherIsBetter,
            spec.gemm,
            120.0,
            cpu_tel.clone(),
        ),
        build_thread_scaling_result(spec, cpu_tel),
        make_workload_result(
            "mem.stream_triad.v1",
            "Memory STREAM Triad",
            Subsystem::Memory,
            MetricUnit::GbPerSec,
            ScoreDirection::HigherIsBetter,
            spec.bw,
            50.0,
            mem_tel.clone(),
        ),
        build_cache_ladder_result(spec, mem_tel.clone()),
        make_workload_result(
            "mem.pointer_chase_latency.v1",
            "Memory Random Latency",
            Subsystem::Memory,
            MetricUnit::Nanoseconds,
            ScoreDirection::LowerIsBetter,
            spec.lat,
            75.0,
            mem_tel,
        ),
        make_workload_result(
            "gpu.fp32_compute.v1",
            "GPU FP32 Compute Throughput",
            Subsystem::Gpu,
            MetricUnit::Gflops,
            ScoreDirection::HigherIsBetter,
            spec.gpu_tflops,
            18_000.0,
            gpu_tel.clone(),
        ),
        make_workload_result(
            "gpu.vram_bandwidth.v1",
            "GPU VRAM Sustained Bandwidth",
            Subsystem::Gpu,
            MetricUnit::GbPerSec,
            ScoreDirection::HigherIsBetter,
            spec.gpu_vram_gb_s,
            500.0,
            gpu_tel,
        ),
        make_workload_result(
            "storage.rnd4k_q32t16.v1",
            "Storage Random 4K Q32T16",
            Subsystem::Storage,
            MetricUnit::Iops,
            ScoreDirection::HigherIsBetter,
            spec.ssd_iops,
            150_000.0,
            ssd_tel,
        ),
    ];

    let composite = weighted_geometric_mean(&[
        (results[0].normalized_score, 0.18),
        (results[1].normalized_score, 0.24),
        (results[3].normalized_score, 0.14),
        (results[5].normalized_score, 0.14),
        (results[6].normalized_score, 0.18),
        (results[8].normalized_score, 0.12),
    ]);

    BenchmarkBatch {
        schema_version: SCHEMA_VERSION,
        id: spec.id.into(),
        label: spec.label.into(),
        tags: vec!["demo".into()],
        notes: "Sample tuning comparison batch".into(),
        scenario_id: ScenarioId::OverclockTuning,
        created_at_utc: "2026-12-14T08:00:00Z".into(),
        app_version: env!("CARGO_PKG_VERSION").into(),
        hardware: HardwareFingerprint {
            cpu_model: "AMD Ryzen 9 9950X 16-Core Processor".into(),
            physical_cores: 16,
            logical_processors: 32,
            motherboard_vendor: "ASUSTeK COMPUTER INC.".into(),
            motherboard_product: "TUF GAMING B850M-PLUS WIFI".into(),
            bios_version: "1402".into(),
            memory_total_gib: 64.0,
            memory_configured_mt_s: Some(spec.ram_mt),
            memory_dimm_count: Some(2),
            gpu_adapters: vec!["NVIDIA GeForce RTX 5070".into()],
            storage_devices: vec!["Samsung SSD 9100 PRO 1TB".into()],
            os_version: "Windows 11".into(),
            power_plan: spec.power_plan.into(),
        },
        results,
        composite_score: composite,
        warnings: vec![],
        baseline_version: Some(BASELINE_VERSION.into()),
        preset_id: None,
        preset_name: None,
        run_profile: None,
    }
}

/// Illustrative multi-batch tuning dataset used by the desktop preview when no local runs exist yet.
/// Covers all 6 capability radar dimensions, curve series, telemetry scatter, and hardware diffs.
pub fn sample_tuning_batches() -> Vec<BenchmarkBatch> {
    let specs = [
        SampleTuningSpec {
            id: "sample-01",
            label: "BIOS 1402 | Stock 4800",
            ram_mt: 4800,
            power_plan: "High Performance",
            sc: 1180.0,
            gemm: 192.0,
            bw: 56.2,
            lat: 81.5,
            gpu_tflops: 26_400.0,
            gpu_vram_gb_s: 618.0,
            ssd_iops: 198_000.0,
            cpu_temp_c: 95.5,
            cpu_watts: 196.0,
            cpu_clock_mhz: 4940.0,
            ccd_delta_c: 5.8,
            gpu_temp_c: 74.2,
            gpu_watts: 242.0,
            thread_scale: 1.00,
            ladder_ns: [0.85, 2.85, 2.95, 3.22, 10.8, 16.4, 80.2, 81.8],
        },
        SampleTuningSpec {
            id: "sample-02",
            label: "BIOS 1402 | EXPO 6000 + PTM7950",
            ram_mt: 6000,
            power_plan: "Balanced",
            sc: 1205.0,
            gemm: 201.0,
            bw: 71.4,
            lat: 66.8,
            gpu_tflops: 27_150.0,
            gpu_vram_gb_s: 632.0,
            ssd_iops: 206_500.0,
            cpu_temp_c: 86.2,
            cpu_watts: 195.0,
            cpu_clock_mhz: 5110.0,
            ccd_delta_c: 3.4,
            gpu_temp_c: 69.8,
            gpu_watts: 234.0,
            thread_scale: 1.05,
            ladder_ns: [0.82, 2.79, 2.88, 3.12, 10.4, 15.6, 66.1, 67.2],
        },
        SampleTuningSpec {
            id: "sample-03",
            label: "BIOS 1402 | EXPO 6000 + CO -15",
            ram_mt: 6000,
            power_plan: "Balanced",
            sc: 1242.0,
            gemm: 214.5,
            bw: 72.1,
            lat: 65.4,
            gpu_tflops: 28_050.0,
            gpu_vram_gb_s: 648.0,
            ssd_iops: 211_000.0,
            cpu_temp_c: 81.4,
            cpu_watts: 182.0,
            cpu_clock_mhz: 5265.0,
            ccd_delta_c: 2.6,
            gpu_temp_c: 65.4,
            gpu_watts: 212.0,
            thread_scale: 1.11,
            ladder_ns: [0.80, 2.74, 2.82, 3.04, 10.1, 15.0, 64.5, 65.6],
        },
    ];

    specs.iter().map(build_sample_batch).collect()
}

/// Companion `.tel.jsonl`-equivalent telemetry time-series streams for `sample_tuning_batches()`:
/// a 20 minute stress-style profile (one sample every 20 s) covering CPU / GPU / motherboard
/// temperature, power, clock, and utilization so every four-dimension view has data.
pub fn sample_telemetry_streams() -> BTreeMap<String, Vec<TelemetrySample>> {
    struct Profile {
        id: &'static str,
        cpu_temp_end: f64,
        cpu_clock_start: f64,
        cpu_clock_droop: f64,
        cpu_power: f64,
        ccd_delta: f64,
        gpu_temp_end: f64,
        gpu_power: f64,
        gpu_clock: f64,
        board_temp_end: f64,
    }

    let profiles = [
        Profile {
            id: "sample-01",
            cpu_temp_end: 95.5,
            cpu_clock_start: 5120.0,
            cpu_clock_droop: 210.0,
            cpu_power: 196.0,
            ccd_delta: 5.8,
            gpu_temp_end: 74.2,
            gpu_power: 242.0,
            gpu_clock: 2640.0,
            board_temp_end: 49.0,
        },
        Profile {
            id: "sample-02",
            cpu_temp_end: 86.2,
            cpu_clock_start: 5180.0,
            cpu_clock_droop: 85.0,
            cpu_power: 195.0,
            ccd_delta: 3.4,
            gpu_temp_end: 69.8,
            gpu_power: 234.0,
            gpu_clock: 2685.0,
            board_temp_end: 46.0,
        },
        Profile {
            id: "sample-03",
            cpu_temp_end: 81.4,
            cpu_clock_start: 5300.0,
            cpu_clock_droop: 45.0,
            cpu_power: 182.0,
            ccd_delta: 2.6,
            gpu_temp_end: 65.4,
            gpu_power: 212.0,
            gpu_clock: 2730.0,
            board_temp_end: 43.5,
        },
    ];

    const STEPS: u64 = 60;
    const STEP_SECS: u64 = 20;
    let mut out = BTreeMap::new();
    for p in profiles {
        let mut samples = Vec::with_capacity(STEPS as usize + 1);
        for step in 0..=STEPS {
            let frac = step as f64 / STEPS as f64;
            let ramp = 1.0 - (-3.2 * frac).exp();
            let ripple = ((step as f64) * 0.9).sin();
            let cpu_temp = 54.0 + (p.cpu_temp_end - 54.0) * ramp + 0.6 * ripple;
            let cpu_clock = p.cpu_clock_start - p.cpu_clock_droop * ramp;
            let cpu_power = p.cpu_power * (0.86 + 0.14 * ramp);
            let gpu_temp = 44.0 + (p.gpu_temp_end - 44.0) * ramp;
            let gpu_power = p.gpu_power * (0.82 + 0.18 * ramp);
            let board_temp = 33.0 + (p.board_temp_end - 33.0) * ramp;
            let secs = step * STEP_SECS;
            let workload = if step % 20 < 12 {
                "cpu.fp64_gemm_mt.v1"
            } else {
                "gpu.fp32_compute.v1"
            };
            samples.push(TelemetrySample {
                timestamp_utc: format!("2026-12-14T08:{:02}:{:02}Z", secs / 60, secs % 60),
                elapsed_ms: secs * 1000,
                workload_id: Some(workload.into()),
                cpu_util_pct: Some(97.5 + 1.5 * ripple),
                cpu_clock_mhz: Some(cpu_clock + 30.0),
                cpu_effective_clock_mhz: Some(cpu_clock),
                cpu_temp_c: Some(cpu_temp),
                ccd_temp_delta_c: Some(p.ccd_delta),
                cpu_power_w: Some(cpu_power),
                mem_used_gib: Some(18.4),
                gpu_temp_c: Some(gpu_temp),
                gpu_power_w: Some(gpu_power),
                gpu_clock_mhz: Some(p.gpu_clock - 40.0 * ramp),
                gpu_mem_used_mib: Some(4096.0),
                gpu_fan_pct: Some(52.0 + 18.0 * ramp),
                per_core_util_pct: vec![],
                per_core_clock_mhz: vec![],
                board_temp_c: Some(board_temp),
                gpu_util_pct: Some(94.0 + 4.0 * ramp),
            });
        }
        out.insert(p.id.to_string(), samples);
    }
    out
}

pub fn sample_comparison_report() -> ComparisonReport {
    let batches = sample_tuning_batches();
    compare_batches(&batches, "sample-01").expect("sample batches always compare")
}
