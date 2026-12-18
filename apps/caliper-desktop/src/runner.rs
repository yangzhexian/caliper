use crate::app::Notice;
use caliper_core::{
    ActiveTelemetryWindow, CustomPreset, HardwareFingerprint, ScenarioId, TelemetryProvider,
    TelemetrySummary, WorkloadTelemetryCapture,
};
use caliper_telemetry::{LiveTelemetryProvider, collect_hardware_fingerprint};
use caliper_workloads::{
    BatchRunOutput, RunConfig, run_custom_preset_with_telemetry, run_scenario_with_telemetry,
};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::Path;
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

const MIN_TELEMETRY_EMIT_INTERVAL: Duration = Duration::from_secs(1);

/// Benchmark target dispatched to the background worker thread.
#[derive(Debug, Clone)]
pub enum RunTarget {
    Builtin(ScenarioId),
    CustomPreset(CustomPreset),
}

pub struct RunRequest {
    pub target: RunTarget,
    pub label: String,
    pub tags: Vec<String>,
    pub notes: String,
    pub hardware: HardwareFingerprint,
    pub hardware_ready: bool,
    pub run_config: RunConfig,
    pub enable_telemetry: bool,
}

pub enum RunEvent {
    Progress {
        workload_id: String,
        step: usize,
        total: usize,
    },
    Telemetry(Box<TelemetrySummary>),
    Completed(Box<BatchRunOutput>),
    Failed(Notice),
}

/// Wraps `LiveTelemetryProvider` and forwards throttled (>= 1 s) telemetry summaries to the UI.
struct ObservingTelemetryProvider {
    inner: LiveTelemetryProvider,
    tx: Sender<RunEvent>,
    last_emit: Arc<Mutex<Option<Instant>>>,
}

impl ObservingTelemetryProvider {
    fn new(inner: LiveTelemetryProvider, tx: Sender<RunEvent>) -> Self {
        Self {
            inner,
            tx,
            last_emit: Arc::new(Mutex::new(None)),
        }
    }
}

impl TelemetryProvider for ObservingTelemetryProvider {
    fn preflight_check(&self) -> Vec<String> {
        self.inner.preflight_check()
    }

    fn start_window(&self, workload_id: &str) -> Option<Box<dyn ActiveTelemetryWindow>> {
        let inner = self.inner.start_window(workload_id)?;
        Some(Box::new(ObservingTelemetryWindow {
            inner,
            tx: self.tx.clone(),
            last_emit: Arc::clone(&self.last_emit),
        }))
    }
}

struct ObservingTelemetryWindow {
    inner: Box<dyn ActiveTelemetryWindow>,
    tx: Sender<RunEvent>,
    last_emit: Arc<Mutex<Option<Instant>>>,
}

impl ActiveTelemetryWindow for ObservingTelemetryWindow {
    fn stop(self: Box<Self>) -> WorkloadTelemetryCapture {
        let capture = self.inner.stop();
        if let Some(summary) = capture.summary.clone() {
            let should_emit = {
                let mut guard = self.last_emit.lock().unwrap_or_else(|e| e.into_inner());
                let now = Instant::now();
                let ready = guard
                    .map(|prev| now.duration_since(prev) >= MIN_TELEMETRY_EMIT_INTERVAL)
                    .unwrap_or(true);
                if ready {
                    *guard = Some(now);
                }
                ready
            };
            if should_emit {
                let _ = self.tx.send(RunEvent::Telemetry(Box::new(summary)));
            }
        }
        capture
    }
}

/// Launches a scenario benchmark on a dedicated background OS thread and streams progress events.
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
        let live = LiveTelemetryProvider::new()
            .with_gpu_filter(request.run_config.gpu_adapter_filter.clone());
        ObservingTelemetryProvider::new(live, tx.clone())
    });
    let provider_ref = provider.as_ref().map(|p| p as &dyn TelemetryProvider);

    let progress_tx = tx.clone();
    let outcome = catch_unwind(AssertUnwindSafe(move || match request.target {
        RunTarget::Builtin(scenario_id) => run_scenario_with_telemetry(
            scenario_id,
            request.label,
            request.tags,
            request.notes,
            hardware,
            &request.run_config,
            |wid, step, total| {
                let _ = progress_tx.send(RunEvent::Progress {
                    workload_id: wid.to_string(),
                    step,
                    total,
                });
            },
            provider_ref,
        ),
        RunTarget::CustomPreset(preset) => run_custom_preset_with_telemetry(
            &preset,
            request.label,
            request.tags,
            request.notes,
            hardware,
            &request.run_config,
            |wid, step, total| {
                let _ = progress_tx.send(RunEvent::Progress {
                    workload_id: wid.to_string(),
                    step,
                    total,
                });
            },
            provider_ref,
        ),
    }));

    match outcome {
        Ok(output) => {
            let _ = tx.send(RunEvent::Completed(Box::new(output)));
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
    use std::time::{SystemTime, UNIX_EPOCH};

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
            run_config: RunConfig {
                iterations: 1,
                quick: true,
                cooldown_ms: 0,
                threads_override: Some(2),
                ..RunConfig::default()
            },
            enable_telemetry: true,
        };

        let rx = spawn_scenario_run(request);
        let mut progress_steps = Vec::new();
        let mut completed = None;

        while let Ok(event) = rx.recv() {
            match event {
                RunEvent::Progress { step, total, .. } => progress_steps.push((step, total)),
                RunEvent::Telemetry(_) => {}
                RunEvent::Completed(output) => {
                    completed = Some(*output);
                    break;
                }
                RunEvent::Failed(err) => panic!("runner failed unexpectedly: {err:?}"),
            }
        }

        assert_eq!(progress_steps.len(), 7);
        assert_eq!(progress_steps.first(), Some(&(1, 7)));
        assert_eq!(progress_steps.last(), Some(&(7, 7)));

        let output = completed.expect("runner emitted Completed event");
        assert_eq!(output.batch.label, "desktop-runner-smoke");
        assert_eq!(output.batch.results.len(), 7);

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
    fn background_runner_executes_custom_preset_with_metadata_and_baseline() {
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

        let reloaded = preset_store.list().expect("reload presets");
        assert_eq!(reloaded.len(), 1);
        assert_eq!(reloaded[0].id, saved_preset.id);

        let request = RunRequest {
            target: RunTarget::CustomPreset(saved_preset.clone()),
            label: "custom-preset-smoke".into(),
            tags: vec!["wp503".into()],
            notes: String::new(),
            hardware: HardwareFingerprint::default(),
            hardware_ready: true,
            run_config: RunConfig {
                iterations: 1,
                quick: true,
                cooldown_ms: 0,
                threads_override: Some(2),
                ..RunConfig::default()
            },
            enable_telemetry: false,
        };

        let rx = spawn_scenario_run(request);
        let mut steps = Vec::new();
        let mut completed = None;
        while let Ok(event) = rx.recv() {
            match event {
                RunEvent::Progress { step, total, .. } => steps.push((step, total)),
                RunEvent::Telemetry(_) => {}
                RunEvent::Completed(output) => {
                    completed = Some(*output);
                    break;
                }
                RunEvent::Failed(err) => panic!("custom preset runner failed: {err:?}"),
            }
        }

        assert_eq!(steps, vec![(1, 2), (2, 2)]);
        let output = completed.expect("completed");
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
        assert!(output.batch.composite_score.unwrap_or(0.0) > 0.0);

        let _ = std::fs::remove_dir_all(&tmp_dir);
    }
}
