use crate::app::Notice;
use caliper_core::{
    CustomPreset, HardwareFingerprint, RunStrategy, ScenarioId, StressIntensity, StressTarget,
    TelemetrySample,
};
use caliper_telemetry::{
    DEFAULT_SAMPLE_INTERVAL_MS, LiveSampleSink, LiveTelemetryProvider, collect_hardware_fingerprint,
};
use caliper_workloads::{
    BatchRunOutput, PlanTarget, RunConfig, StressProgress, StressRunConfig, run_sustained_stress,
    run_with_strategy,
};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::Path;
use std::sync::atomic::AtomicBool;
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

/// Unified live telemetry sampling and UI refresh cadence (0.5 s / 500 ms).
pub const LIVE_MONITOR_INTERVAL: Duration = Duration::from_millis(DEFAULT_SAMPLE_INTERVAL_MS);

/// Minimum burst guard for forwarding samples to the UI (400 ms). Allows 100% of regular 500 ms
/// ticks through even with ±20 ms Windows timer jitter while deduplicating sub-interval fallback
/// samples emitted right at short-workload boundaries.
const LIVE_FORWARD_BURST_GUARD: Duration = Duration::from_millis(400);

/// Jitter-tolerant cadence gate ensuring steady 500 ms UI updates without dropping frames.
#[derive(Debug, Default)]
struct LiveCadenceGate {
    last_emit: Option<Instant>,
}

impl LiveCadenceGate {
    fn should_emit(&mut self, now: Instant) -> bool {
        let ready = self
            .last_emit
            .is_none_or(|prev| now.duration_since(prev) >= LIVE_FORWARD_BURST_GUARD);
        if ready {
            self.last_emit = Some(now);
        }
        ready
    }
}

/// Benchmark target dispatched to the background worker thread.
#[derive(Debug, Clone)]
pub enum RunTarget {
    #[allow(dead_code)]
    Builtin(ScenarioId),
    CustomPreset(CustomPreset),
    /// Dedicated sustained CPU / GPU burn-in (WP-506 / WP-507).
    Stress {
        target: StressTarget,
        intensity: StressIntensity,
        duration_secs: u64,
    },
}

pub struct RunRequest {
    pub target: RunTarget,
    pub label: String,
    pub tags: Vec<String>,
    pub notes: String,
    pub hardware: HardwareFingerprint,
    pub hardware_ready: bool,
    /// Base config carrying the preset's default iterations and cooldown.
    pub run_config: RunConfig,
    pub strategy: RunStrategy,
    pub enable_telemetry: bool,
    /// Polled before every workload; set it to stop the run gracefully.
    pub cancel: Arc<AtomicBool>,
}

pub enum RunEvent {
    Progress {
        workload_id: String,
        step: usize,
        total: usize,
        pass: u32,
        elapsed_ms: u64,
    },
    LiveSample(Box<TelemetrySample>),
    /// Live throughput and self-check counters of a dedicated stress test.
    StressStatus(Box<StressProgress>),
    Completed {
        output: Box<BatchRunOutput>,
        stopped_early: bool,
        covered_all: bool,
    },
    Failed(Notice),
}

/// Builds a 500 ms live sample sink forwarding readings cleanly to the UI channel.
fn live_sink(tx: Sender<RunEvent>) -> LiveSampleSink {
    let gate: Mutex<LiveCadenceGate> = Mutex::new(LiveCadenceGate::default());
    Arc::new(move |sample: &TelemetrySample| {
        let ready = {
            let mut guard = gate.lock().unwrap_or_else(|e| e.into_inner());
            guard.should_emit(Instant::now())
        };
        if ready {
            let mut slim = sample.clone();
            slim.per_core_util_pct = Vec::new();
            slim.per_core_clock_mhz = Vec::new();
            let _ = tx.send(RunEvent::LiveSample(Box::new(slim)));
        }
    })
}

/// Launches a benchmark on a dedicated background OS thread and streams progress events.
pub fn spawn_scenario_run(request: RunRequest) -> Receiver<RunEvent> {
    let (tx, rx) = mpsc::channel();
    let worker_tx = tx.clone();

    let spawn_result = thread::Builder::new()
        .name("caliper-bench-runner".into())
        .spawn(move || execute_in_worker(request, worker_tx));

    if let Err(err) = spawn_result {
        let _ = tx.send(RunEvent::Failed(Notice::error(
            "Could not start the benchmark worker: {0}",
            vec![err.to_string()],
        )));
    }
    rx
}

fn execute_in_worker(request: RunRequest, tx: Sender<RunEvent>) {
    if let Some(ref storage_dir) = request.run_config.storage_dir
        && let Err(err) = prepare_storage_dir(storage_dir)
    {
        let _ = tx.send(RunEvent::Failed(err));
        return;
    }

    let hardware = if request.hardware_ready {
        request.hardware
    } else {
        collect_hardware_fingerprint()
    };

    let provider = request.enable_telemetry.then(|| {
        LiveTelemetryProvider::new()
            .with_interval(LIVE_MONITOR_INTERVAL)
            .with_gpu_filter(request.run_config.gpu_adapter_filter.clone())
            .with_live_sink(live_sink(tx.clone()))
    });
    // Start a single continuous 500 ms sampler session for the entire run so warm-ups, workload
    // switches, and cooldowns never cause live dashboard dropouts; falls back cleanly to per-window
    // sampling if unavailable and joins on Drop when the run ends.
    let session = provider
        .as_ref()
        .and_then(LiveTelemetryProvider::start_continuous_session);
    let provider_ref: Option<&dyn caliper_core::TelemetryProvider> = match (&session, &provider) {
        (Some(s), _) => Some(s as &dyn caliper_core::TelemetryProvider),
        (None, Some(p)) => Some(p as &dyn caliper_core::TelemetryProvider),
        (None, None) => None,
    };

    let progress_tx = tx.clone();
    let cancel = Arc::clone(&request.cancel);
    let outcome = catch_unwind(AssertUnwindSafe(move || {
        let target = match &request.target {
            RunTarget::Builtin(sid) => PlanTarget::Scenario(*sid),
            RunTarget::CustomPreset(preset) => PlanTarget::Preset(preset),
            RunTarget::Stress {
                target,
                intensity,
                duration_secs,
            } => {
                let config = StressRunConfig {
                    threads_override: request.run_config.threads_override,
                    gpu_adapter_filter: request.run_config.gpu_adapter_filter.clone(),
                    ..StressRunConfig::new(*target, Duration::from_secs((*duration_secs).max(1)))
                        .with_intensity(*intensity)
                };
                let progress_id = target.progress_workload_id_with_intensity(*intensity);
                return run_sustained_stress(
                    &config,
                    request.label,
                    request.tags,
                    request.notes,
                    hardware,
                    Some(cancel.as_ref()),
                    |p| {
                        let _ = progress_tx.send(RunEvent::Progress {
                            workload_id: progress_id.to_string(),
                            step: 1,
                            total: 1,
                            pass: 0,
                            elapsed_ms: p.elapsed_ms,
                        });
                        let _ = progress_tx.send(RunEvent::StressStatus(Box::new(p.clone())));
                    },
                    provider_ref,
                );
            }
        };
        run_with_strategy(
            target,
            request.label,
            request.tags,
            request.notes,
            hardware,
            &request.run_config,
            request.strategy,
            Some(cancel.as_ref()),
            |p| {
                let _ = progress_tx.send(RunEvent::Progress {
                    workload_id: p.workload_id.to_string(),
                    step: p.step,
                    total: p.total,
                    pass: p.pass,
                    elapsed_ms: p.elapsed_ms,
                });
            },
            provider_ref,
        )
    }));

    match outcome {
        Ok(out) => {
            let _ = tx.send(RunEvent::Completed {
                output: Box::new(out.output),
                stopped_early: out.stopped_early,
                covered_all: out.covered_all_workloads,
            });
        }
        Err(_) => {
            let _ = tx.send(RunEvent::Failed(Notice::error(
                "The benchmark worker crashed unexpectedly. Check system stability.",
                vec![],
            )));
        }
    }
}

fn prepare_storage_dir(dir: &Path) -> Result<(), Notice> {
    if dir.exists() && !dir.is_dir() {
        return Err(Notice::error(
            "Storage scratch path {0} is not a directory.",
            vec![dir.display().to_string()],
        ));
    }
    std::fs::create_dir_all(dir).map_err(|e| {
        Notice::error(
            "Could not create storage scratch directory {0}: {1}",
            vec![dir.display().to_string(), e.to_string()],
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use caliper_core::BatchStore;
    use std::sync::atomic::Ordering;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn quick_config() -> RunConfig {
        RunConfig {
            iterations: 1,
            quick: true,
            cooldown_ms: 0,
            threads_override: Some(2),
            ..RunConfig::default()
        }
    }

    fn collect(rx: Receiver<RunEvent>) -> (Vec<(usize, usize, u32)>, usize, Option<RunEvent>) {
        let mut steps = Vec::new();
        let mut live = 0;
        while let Ok(event) = rx.recv() {
            match event {
                RunEvent::Progress {
                    step, total, pass, ..
                } => steps.push((step, total, pass)),
                RunEvent::LiveSample(_) => live += 1,
                RunEvent::StressStatus(_) => {}
                done @ (RunEvent::Completed { .. } | RunEvent::Failed(_)) => {
                    return (steps, live, Some(done));
                }
            }
        }
        (steps, live, None)
    }

    #[test]
    fn prepare_storage_dir_rejects_regular_file_path() {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let file_path =
            std::env::temp_dir().join(format!("caliper-file-guard-{}-{nanos}", std::process::id()));
        std::fs::write(&file_path, b"not a dir").unwrap();

        let err = prepare_storage_dir(&file_path).unwrap_err();
        assert_eq!(err.key, "Storage scratch path {0} is not a directory.");
        assert!(err.render(crate::ui::Lang::Zh).contains("不是目录"));

        let _ = std::fs::remove_file(&file_path);
    }

    #[test]
    fn background_runner_streams_progress_and_completes_quick_batch() {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let tmp_dir = std::env::temp_dir().join(format!(
            "caliper-runner-test-{}-{nanos}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&tmp_dir);

        let request = RunRequest {
            target: RunTarget::Builtin(ScenarioId::OverclockTuning),
            label: "desktop-runner-smoke".into(),
            tags: vec!["wp401".into(), "quick".into()],
            notes: "automated runner test".into(),
            hardware: HardwareFingerprint::default(),
            hardware_ready: true,
            run_config: quick_config(),
            strategy: RunStrategy::Quick,
            enable_telemetry: true,
            cancel: Arc::new(AtomicBool::new(false)),
        };

        let (steps, _live, done) = collect(spawn_scenario_run(request));
        assert_eq!(steps.len(), 7);
        assert_eq!(steps.first(), Some(&(1, 7, 1)));
        assert_eq!(steps.last(), Some(&(7, 7, 1)));

        let Some(RunEvent::Completed {
            output,
            stopped_early,
            covered_all,
        }) = done
        else {
            panic!("runner did not complete");
        };
        assert!(!stopped_early);
        assert!(covered_all);
        assert_eq!(output.batch.label, "desktop-runner-smoke");
        assert_eq!(output.batch.results.len(), 7);
        assert_eq!(
            output.batch.run_profile.as_ref().map(|p| p.mode.as_str()),
            Some("quick")
        );

        let store = BatchStore::open(&tmp_dir).unwrap();
        let batch_path = store.save(&output.batch).unwrap();
        assert!(batch_path.exists());
        if !output.telemetry_samples.is_empty() {
            let tel_path = store
                .save_telemetry_stream(&output.batch.id, &output.telemetry_samples)
                .unwrap();
            assert!(tel_path.exists());
        }

        let loaded = store.load_all().unwrap();
        assert_eq!(loaded.len(), 1);
        assert_eq!(loaded[0].id, output.batch.id);

        let _ = std::fs::remove_dir_all(&tmp_dir);
    }

    #[test]
    fn background_runner_executes_custom_preset_rounds_with_metadata_and_baseline() {
        use caliper_core::{BASELINE_VERSION, PresetStore, ScenarioWorkloadWeight};

        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let tmp_dir = std::env::temp_dir().join(format!(
            "caliper-runner-preset-test-{}-{nanos}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&tmp_dir);

        let preset_store = PresetStore::open(&tmp_dir);
        let saved_preset = preset_store
            .upsert(CustomPreset::new(
                "Quick CPU Pair",
                "Scalar + GEMM",
                vec![
                    ScenarioWorkloadWeight {
                        workload_id: "cpu.scalar_boost.v1".into(),
                        weight: 0.4,
                    },
                    ScenarioWorkloadWeight {
                        workload_id: "cpu.fp64_gemm_mt.v2".into(),
                        weight: 0.6,
                    },
                ],
            ))
            .expect("save preset");

        let request = RunRequest {
            target: RunTarget::CustomPreset(saved_preset.clone()),
            label: "custom-preset-smoke".into(),
            tags: vec!["wp503".into()],
            notes: String::new(),
            hardware: HardwareFingerprint::default(),
            hardware_ready: true,
            run_config: quick_config(),
            strategy: RunStrategy::rounds(2),
            enable_telemetry: false,
            cancel: Arc::new(AtomicBool::new(false)),
        };

        let (steps, live, done) = collect(spawn_scenario_run(request));
        assert_eq!(steps, vec![(1, 2, 1), (2, 2, 1)]);
        assert_eq!(live, 0, "telemetry disabled -> no live samples");
        let Some(RunEvent::Completed { output, .. }) = done else {
            panic!("custom preset runner failed");
        };
        assert_eq!(output.batch.scenario_id, ScenarioId::Custom);
        assert_eq!(
            output.batch.preset_id.as_deref(),
            Some(saved_preset.id.as_str())
        );
        assert_eq!(output.batch.preset_name.as_deref(), Some("Quick CPU Pair"));
        assert_eq!(
            output.batch.baseline_version.as_deref(),
            Some(BASELINE_VERSION)
        );
        assert_eq!(output.batch.results.len(), 2);
        assert!(output.batch.results.iter().all(|r| r.samples.len() == 2));
        let profile = output.batch.run_profile.expect("profile");
        assert_eq!(profile.mode, "rounds");
        assert_eq!(profile.iterations, 2);
        assert!(output.batch.composite_score.unwrap_or(0.0) > 0.0);

        let _ = std::fs::remove_dir_all(&tmp_dir);
    }

    #[test]
    fn live_cadence_gate_forwards_every_500ms_tick_with_jitter_and_drops_sub_interval_bursts() {
        assert_eq!(LIVE_MONITOR_INTERVAL, Duration::from_millis(500));
        let mut gate = LiveCadenceGate::default();
        let t0 = Instant::now();
        assert!(gate.should_emit(t0));
        // Duplicate burst 120 ms later is suppressed.
        assert!(!gate.should_emit(t0 + Duration::from_millis(120)));
        // Jittered 500 ms ticks (485 ms, 515 ms, 495 ms) all pass through at full 2 Hz.
        assert!(gate.should_emit(t0 + Duration::from_millis(485)));
        assert!(gate.should_emit(t0 + Duration::from_millis(1000)));
        assert!(gate.should_emit(t0 + Duration::from_millis(1495)));
        assert!(gate.should_emit(t0 + Duration::from_millis(2000)));
    }

    #[test]
    fn background_runner_streams_dedicated_stress_status_and_completes() {
        let request = RunRequest {
            target: RunTarget::Stress {
                target: StressTarget::Cpu,
                intensity: StressIntensity::Standard,
                duration_secs: 1,
            },
            label: "stress-runner".into(),
            tags: vec![],
            notes: String::new(),
            hardware: HardwareFingerprint::default(),
            hardware_ready: true,
            run_config: RunConfig {
                threads_override: Some(2),
                ..quick_config()
            },
            strategy: RunStrategy::stress_minutes(1),
            enable_telemetry: false,
            cancel: Arc::new(AtomicBool::new(false)),
        };
        let rx = spawn_scenario_run(request);
        let mut statuses = Vec::new();
        let mut progress = Vec::new();
        let mut done = None;
        while let Ok(event) = rx.recv() {
            match event {
                RunEvent::StressStatus(p) => statuses.push(*p),
                RunEvent::Progress {
                    workload_id,
                    step,
                    total,
                    pass,
                    ..
                } => progress.push((workload_id, step, total, pass)),
                RunEvent::LiveSample(_) => {}
                other => {
                    done = Some(other);
                    break;
                }
            }
        }
        assert!(!statuses.is_empty());
        assert!(statuses.iter().all(|s| s.target == StressTarget::Cpu));
        assert!(progress.iter().all(|(id, step, total, pass)| id
            == caliper_core::STRESS_CPU_STANDARD_WORKLOAD_ID
            && (*step, *total, *pass) == (1, 1, 0)));
        let Some(RunEvent::Completed {
            output,
            stopped_early,
            covered_all,
        }) = done
        else {
            panic!("stress runner did not complete");
        };
        assert!(!stopped_early);
        assert!(covered_all);
        let profile = output.batch.run_profile.expect("profile");
        assert!(profile.is_dedicated_stress());
        assert_eq!(output.batch.results.len(), 1);
    }

    #[test]
    fn cancelled_runner_reports_stopped_early_without_results() {
        let cancel = Arc::new(AtomicBool::new(false));
        cancel.store(true, Ordering::Relaxed);
        let request = RunRequest {
            target: RunTarget::Builtin(ScenarioId::OverclockTuning),
            label: "cancel".into(),
            tags: vec![],
            notes: String::new(),
            hardware: HardwareFingerprint::default(),
            hardware_ready: true,
            run_config: quick_config(),
            strategy: RunStrategy::stress_minutes(5),
            enable_telemetry: false,
            cancel,
        };
        let (steps, _, done) = collect(spawn_scenario_run(request));
        assert!(steps.is_empty());
        let Some(RunEvent::Completed {
            output,
            stopped_early,
            covered_all,
        }) = done
        else {
            panic!("expected completion");
        };
        assert!(stopped_early);
        assert!(!covered_all);
        assert!(output.batch.results.is_empty());
    }
}
