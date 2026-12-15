use crate::components;
use crate::pages;
use crate::runner::{RunEvent, RunRequest, spawn_scenario_run};
use caliper_core::{
    AppConfig, BatchStore, BenchmarkBatch, ComparisonReport, HardwareFingerprint, ScenarioId,
    TelemetrySample, TelemetrySummary, ThemePreference, compare_batches, default_data_dir,
    find_scenario, load_app_config, save_app_config,
};
use caliper_telemetry::{
    ARGUS_HIST_SOURCE, CorrelateOptions, batch_time_window_utc, collect_hardware_fingerprint,
    correlate_batch_telemetry, default_argus_history_dir, find_argus_hist_files_for_window,
    merge_telemetry_streams, parse_argus_hist_file,
};
use caliper_view_logic::{
    ScatterXAxis, TelemetryTimelineMetric, collect_unique_tags, format_tags,
    normalize_optional_setting, parse_cooldown_ms, parse_tags, resolve_batch_label,
    sample_telemetry_streams, sample_tuning_batches,
};
use caliper_workloads::RunConfig;
use gpui_kit::component::button::*;
use gpui_kit::component::input::InputState;
use gpui_kit::component::label::Label;
use gpui_kit::component::scroll::ScrollableElement;
use gpui_kit::component::separator::Separator;
use gpui_kit::component::*;
use gpui_kit::*;
use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

pub const MIN_COMPARE_BATCHES: usize = 2;
pub const MAX_COMPARE_BATCHES: usize = 6;
const DEFAULT_COMPARE_COUNT: usize = 4;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum ActiveTab {
    Run,
    Compare,
    Batches,
    Settings,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum CompareChartMode {
    GroupedBar,
    MultiLine,
    Radar,
    Scatter,
}

#[derive(Clone, PartialEq, Eq)]
pub enum LineChartSource {
    Workload(String),
    Telemetry(TelemetryTimelineMetric),
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum NoticeTone {
    Info,
    Success,
    Warning,
    Error,
}

enum ArgusImportOutcome {
    Matched {
        batch_id: String,
        matched_samples: usize,
        matched_workloads: usize,
        total_workloads: usize,
        file_count: usize,
    },
    NoMatch {
        message: String,
    },
    Failed {
        message: String,
    },
}

struct SmokeStep {
    tab: ActiveTab,
    theme: ThemePreference,
    mode: CompareChartMode,
    line_src: Option<LineChartSource>,
    x_axis: ScatterXAxis,
    diff_pair: Option<(&'static str, &'static str)>,
    diff_only_changed: bool,
}

pub struct CaliperApp {
    pub active_tab: ActiveTab,
    pub data_dir: PathBuf,
    pub config: AppConfig,
    pub hardware: HardwareFingerprint,
    pub hardware_ready: bool,
    pub persisted_batches: Vec<BenchmarkBatch>,
    sample_batches: Vec<BenchmarkBatch>,
    sample_telemetry_cache: BTreeMap<String, Vec<TelemetrySample>>,
    pub telemetry_stream_cache: HashMap<String, Vec<TelemetrySample>>,
    pub selected_compare_ids: Vec<String>,
    pub baseline_batch_id: Option<String>,
    pub force_sample_preview: bool,
    pub compare_chart_mode: CompareChartMode,
    pub selected_line_source: Option<LineChartSource>,
    pub selected_scatter_workload: Option<String>,
    pub scatter_x_axis: ScatterXAxis,

    pub selected_scenario: ScenarioId,
    pub label_input: Entity<InputState>,
    pub tags_input: Entity<InputState>,
    pub notes_input: Entity<InputState>,
    pub run_quick_mode: bool,
    pub run_enable_telemetry: bool,
    pub is_running: bool,
    pub run_completed: bool,
    pub run_step: usize,
    pub run_total: usize,
    pub run_current_workload: Option<String>,
    pub live_telemetry: Option<TelemetrySummary>,
    pub last_completed_batch: Option<BenchmarkBatch>,
    pub last_run_error: Option<String>,
    pub last_saved_notice: Option<String>,
    active_run_task: Option<Task<()>>,

    pub cooldown_input: Entity<InputState>,
    pub storage_dir_input: Entity<InputState>,
    pub gpu_filter_input: Entity<InputState>,
    pub argus_dir_input: Entity<InputState>,
    pub settings_notice: Option<String>,

    pub batch_search_input: Entity<InputState>,
    pub batch_filter_scenario: Option<ScenarioId>,
    pub batch_filter_tag: Option<String>,
    pub editing_batch_id: Option<String>,
    pub edit_label_input: Entity<InputState>,
    pub edit_tags_input: Entity<InputState>,
    pub edit_notes_input: Entity<InputState>,
    pub pending_delete_batch_id: Option<String>,
    pub argus_importing_batch_id: Option<String>,
    pub batches_notice: Option<(String, NoticeTone)>,

    pub diff_baseline_id: Option<String>,
    pub diff_target_id: Option<String>,
    pub diff_drawer_open: bool,
    pub diff_only_changed: bool,

    _appearance_sub: Subscription,
    _batch_search_sub: Subscription,
    _hardware_task: Option<Task<()>>,
    _argus_import_task: Option<Task<()>>,
}

impl CaliperApp {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let data_dir = default_data_dir();
        let config = load_app_config(&data_dir).unwrap_or_default();
        apply_theme_preference(config.theme, window, cx);

        let persisted_batches = BatchStore::open(&data_dir)
            .and_then(|s| s.load_all())
            .unwrap_or_default();
        let sample_batches = sample_tuning_batches();
        let sample_telemetry_cache = sample_telemetry_streams();

        let label_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("BIOS 1402 | EXPO 6000 | CO -15"));
        let tags_input = cx.new(|cx| {
            InputState::new(window, cx).placeholder("bios:1402, ram:expo6000, pbo:co-15")
        });
        let notes_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("Optional tuning notes (cooling, fan curve, Vcore...)")
        });

        let cooldown_default = config.cooldown_ms.to_string();
        let storage_default = config.storage_dir.clone().unwrap_or_default();
        let gpu_default = config.gpu_adapter_filter.clone().unwrap_or_default();
        let argus_default = config.argus_history_dir.clone().unwrap_or_default();

        let cooldown_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("500")
                .default_value(cooldown_default)
        });
        let storage_dir_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("Default: system temp dir")
                .default_value(storage_default)
        });
        let gpu_filter_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("e.g. RTX 5070 or Radeon")
                .default_value(gpu_default)
        });
        let argus_dir_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("%LOCALAPPDATA%\\dev.argus.taskmanager\\history")
                .default_value(argus_default)
        });
        let batch_search_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("Search label, notes, tag, ID, CPU, BIOS, RAM MT/s...")
        });
        let edit_label_input = cx.new(|cx| InputState::new(window, cx).placeholder("Batch label"));
        let edit_tags_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("bios:1402, ram:expo6000"));
        let edit_notes_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("Optional tuning notes"));
        let batch_search_sub = cx.observe(&batch_search_input, |_, _, cx| cx.notify());

        let weak_for_appearance = cx.entity().downgrade();
        let appearance_sub = window.observe_window_appearance(move |window, cx| {
            let follow_system = weak_for_appearance
                .upgrade()
                .map(|entity| entity.read(cx).config.theme == ThemePreference::System)
                .unwrap_or(false);
            if follow_system {
                apply_theme_preference(ThemePreference::System, window, cx);
            }
        });

        let hardware_task = cx.spawn(async move |this, cx| {
            let detected = cx
                .background_executor()
                .spawn(async move { collect_hardware_fingerprint() })
                .await;
            let _ = this.update(cx, |app, cx| {
                app.hardware = detected;
                app.hardware_ready = true;
                cx.notify();
            });
        });

        let logical = std::thread::available_parallelism()
            .map(|n| n.get() as u32)
            .unwrap_or(1);
        let hardware = HardwareFingerprint {
            cpu_model: "Detecting host hardware...".into(),
            physical_cores: (logical / 2).max(1),
            logical_processors: logical,
            os_version: std::env::consts::OS.to_string(),
            ..Default::default()
        };

        let mut app = Self {
            active_tab: ActiveTab::Run,
            data_dir,
            run_quick_mode: config.quick_mode,
            run_enable_telemetry: config.enable_telemetry,
            config,
            hardware,
            hardware_ready: false,
            persisted_batches,
            sample_batches,
            sample_telemetry_cache,
            telemetry_stream_cache: HashMap::new(),
            selected_compare_ids: Vec::new(),
            baseline_batch_id: None,
            force_sample_preview: false,
            compare_chart_mode: CompareChartMode::GroupedBar,
            selected_line_source: None,
            selected_scatter_workload: None,
            scatter_x_axis: ScatterXAxis::AvgPowerW,
            selected_scenario: ScenarioId::OverclockTuning,
            label_input,
            tags_input,
            notes_input,
            is_running: false,
            run_completed: false,
            run_step: 0,
            run_total: 0,
            run_current_workload: None,
            live_telemetry: None,
            last_completed_batch: None,
            last_run_error: None,
            last_saved_notice: None,
            active_run_task: None,
            cooldown_input,
            storage_dir_input,
            gpu_filter_input,
            argus_dir_input,
            settings_notice: None,
            batch_search_input,
            batch_filter_scenario: None,
            batch_filter_tag: None,
            editing_batch_id: None,
            edit_label_input,
            edit_tags_input,
            edit_notes_input,
            pending_delete_batch_id: None,
            argus_importing_batch_id: None,
            batches_notice: None,
            diff_baseline_id: None,
            diff_target_id: None,
            diff_drawer_open: false,
            diff_only_changed: false,
            _appearance_sub: appearance_sub,
            _batch_search_sub: batch_search_sub,
            _hardware_task: Some(hardware_task),
            _argus_import_task: None,
        };
        app.sync_compare_selection();
        app
    }

    /// Returns the active batch pool (persisted vs sample preview) and whether sample mode is active.
    pub fn compare_pool(&self) -> (&[BenchmarkBatch], bool) {
        if !self.force_sample_preview && self.persisted_batches.len() >= MIN_COMPARE_BATCHES {
            (&self.persisted_batches, false)
        } else {
            (&self.sample_batches, true)
        }
    }

    /// Returns the currently selected `2..=6` batches in deterministic pool order.
    pub fn selected_compare_batches(&self) -> (Vec<BenchmarkBatch>, bool) {
        let (pool, using_sample) = self.compare_pool();
        let selected: Vec<BenchmarkBatch> = pool
            .iter()
            .filter(|b| self.selected_compare_ids.iter().any(|id| id == &b.id))
            .cloned()
            .collect();
        if selected.len() >= MIN_COMPARE_BATCHES {
            (selected, using_sample)
        } else {
            let take = pool.len().min(DEFAULT_COMPARE_COUNT);
            let start = pool.len().saturating_sub(take);
            (pool[start..].to_vec(), using_sample)
        }
    }

    pub fn active_baseline_id<'a>(&self, selected: &'a [BenchmarkBatch]) -> Option<&'a str> {
        if let Some(ref bid) = self.baseline_batch_id
            && let Some(found) = selected.iter().find(|b| &b.id == bid)
        {
            return Some(found.id.as_str());
        }
        selected.first().map(|b| b.id.as_str())
    }

    pub fn current_report(&self) -> Option<ComparisonReport> {
        let (selected, _) = self.selected_compare_batches();
        let base_id = self.active_baseline_id(&selected)?;
        compare_batches(&selected, base_id)
    }

    /// Returns cached in-memory telemetry streams for `selected` batches.
    /// Never performs disk I/O (safe to call from `Render::render`).
    pub fn cached_telemetry_streams<'a>(
        &'a self,
        selected: &'a [BenchmarkBatch],
        using_sample: bool,
    ) -> Vec<(&'a BenchmarkBatch, &'a [TelemetrySample])> {
        selected
            .iter()
            .map(|batch| {
                let slice = if using_sample {
                    self.sample_telemetry_cache
                        .get(&batch.id)
                        .map(Vec::as_slice)
                        .unwrap_or(&[])
                } else {
                    self.telemetry_stream_cache
                        .get(&batch.id)
                        .map(Vec::as_slice)
                        .unwrap_or(&[])
                };
                (batch, slice)
            })
            .collect()
    }

    fn sync_compare_selection(&mut self) {
        let (pool, using_sample) = self.compare_pool();
        let valid_ids: Vec<String> = pool.iter().map(|b| b.id.clone()).collect();
        self.selected_compare_ids
            .retain(|id| valid_ids.iter().any(|v| v == id));

        if self.selected_compare_ids.len() < MIN_COMPARE_BATCHES {
            let take = valid_ids.len().min(DEFAULT_COMPARE_COUNT);
            let start = valid_ids.len().saturating_sub(take);
            self.selected_compare_ids = valid_ids[start..].to_vec();
        } else if self.selected_compare_ids.len() > MAX_COMPARE_BATCHES {
            self.selected_compare_ids.truncate(MAX_COMPARE_BATCHES);
        }

        let base_valid = self
            .baseline_batch_id
            .as_ref()
            .is_some_and(|bid| self.selected_compare_ids.iter().any(|id| id == bid));
        if !base_valid {
            self.baseline_batch_id = self.selected_compare_ids.first().cloned();
        }

        if !using_sample {
            let ids = self.selected_compare_ids.clone();
            self.ensure_telemetry_cached_for(&ids);
        }
    }

    fn ensure_telemetry_cached_for(&mut self, batch_ids: &[String]) {
        let missing: Vec<String> = batch_ids
            .iter()
            .filter(|id| !self.telemetry_stream_cache.contains_key(*id))
            .cloned()
            .collect();
        if missing.is_empty() {
            return;
        }
        let Ok(store) = BatchStore::open(&self.data_dir) else {
            return;
        };
        for id in missing {
            let samples = store.load_telemetry_stream(&id).unwrap_or_default();
            self.telemetry_stream_cache.insert(id, samples);
        }
    }

    pub fn toggle_compare_batch(&mut self, batch_id: String, cx: &mut Context<Self>) {
        if let Some(pos) = self
            .selected_compare_ids
            .iter()
            .position(|id| id == &batch_id)
        {
            if self.selected_compare_ids.len() <= MIN_COMPARE_BATCHES {
                return;
            }
            self.selected_compare_ids.remove(pos);
            if self.baseline_batch_id.as_deref() == Some(batch_id.as_str()) {
                self.baseline_batch_id = self.selected_compare_ids.first().cloned();
            }
        } else {
            if self.selected_compare_ids.len() >= MAX_COMPARE_BATCHES {
                return;
            }
            self.selected_compare_ids.push(batch_id.clone());
            if !self.compare_pool().1 {
                self.ensure_telemetry_cached_for(&[batch_id]);
            }
        }
        cx.notify();
    }

    pub fn set_baseline_batch(&mut self, batch_id: String, cx: &mut Context<Self>) {
        if !self.selected_compare_ids.iter().any(|id| id == &batch_id) {
            if self.selected_compare_ids.len() >= MAX_COMPARE_BATCHES {
                if let Some(drop_pos) = self
                    .selected_compare_ids
                    .iter()
                    .rposition(|id| self.baseline_batch_id.as_deref() != Some(id.as_str()))
                {
                    self.selected_compare_ids.remove(drop_pos);
                } else {
                    self.selected_compare_ids.pop();
                }
            }
            self.selected_compare_ids.push(batch_id.clone());
        }
        self.baseline_batch_id = Some(batch_id.clone());
        if !self.compare_pool().1 {
            self.ensure_telemetry_cached_for(&[batch_id]);
        }
        cx.notify();
    }

    pub fn toggle_sample_preview(&mut self, cx: &mut Context<Self>) {
        self.force_sample_preview = !self.force_sample_preview;
        self.selected_compare_ids.clear();
        self.baseline_batch_id = None;
        self.selected_line_source = None;
        self.selected_scatter_workload = None;
        self.sync_compare_selection();
        cx.notify();
    }

    pub fn focus_batch_in_compare(&mut self, batch_id: String, cx: &mut Context<Self>) {
        if self.persisted_batches.len() >= MIN_COMPARE_BATCHES {
            self.force_sample_preview = false;
            self.sync_compare_selection();
            self.set_baseline_batch(batch_id, cx);
        }
        self.active_tab = ActiveTab::Compare;
        cx.notify();
    }

    pub fn reload_batches(&mut self, cx: &mut Context<Self>) {
        if let Ok(loaded) = BatchStore::open(&self.data_dir).and_then(|s| s.load_all()) {
            self.persisted_batches = loaded;
            self.telemetry_stream_cache.clear();
            self.prune_stale_batch_ui_state();
            self.sync_compare_selection();
            cx.notify();
        }
    }

    /// Looks up a batch by ID across persisted batches first, then built-in sample batches.
    pub fn find_batch_by_id(&self, id: &str) -> Option<&BenchmarkBatch> {
        self.persisted_batches
            .iter()
            .find(|b| b.id == id)
            .or_else(|| self.sample_batches.iter().find(|b| b.id == id))
    }

    pub fn open_hardware_diff_drawer(
        &mut self,
        baseline_id: String,
        target_id: String,
        cx: &mut Context<Self>,
    ) {
        self.diff_baseline_id = Some(baseline_id);
        self.diff_target_id = Some(target_id);
        self.diff_drawer_open = true;
        cx.notify();
    }

    pub fn close_hardware_diff_drawer(&mut self, cx: &mut Context<Self>) {
        self.diff_drawer_open = false;
        cx.notify();
    }

    pub fn swap_hardware_diff_pair(&mut self, cx: &mut Context<Self>) {
        std::mem::swap(&mut self.diff_baseline_id, &mut self.diff_target_id);
        cx.notify();
    }

    pub fn select_diff_baseline(&mut self, batch_id: String, cx: &mut Context<Self>) {
        if self.diff_target_id.as_deref() == Some(batch_id.as_str()) {
            self.diff_target_id = None;
        }
        self.diff_baseline_id = Some(batch_id);
        if self.diff_baseline_id.is_some() && self.diff_target_id.is_some() {
            self.diff_drawer_open = true;
        }
        cx.notify();
    }

    pub fn select_diff_target(&mut self, batch_id: String, cx: &mut Context<Self>) {
        if self.diff_baseline_id.as_deref() == Some(batch_id.as_str()) {
            self.diff_baseline_id = None;
        }
        self.diff_target_id = Some(batch_id);
        if self.diff_baseline_id.is_some() && self.diff_target_id.is_some() {
            self.diff_drawer_open = true;
        }
        cx.notify();
    }

    pub fn clear_diff_selection(&mut self, cx: &mut Context<Self>) {
        self.diff_baseline_id = None;
        self.diff_target_id = None;
        self.diff_drawer_open = false;
        cx.notify();
    }

    pub fn clear_batch_filters(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.batch_search_input
            .update(cx, |state, cx| state.set_value("", window, cx));
        self.batch_filter_scenario = None;
        self.batch_filter_tag = None;
        cx.notify();
    }

    pub fn begin_edit_batch(
        &mut self,
        batch_id: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(batch) = self.persisted_batches.iter().find(|b| b.id == batch_id) else {
            return;
        };
        let label = batch.label.clone();
        let tags = format_tags(&batch.tags);
        let notes = batch.notes.clone();
        self.edit_label_input
            .update(cx, |state, cx| state.set_value(label, window, cx));
        self.edit_tags_input
            .update(cx, |state, cx| state.set_value(tags, window, cx));
        self.edit_notes_input
            .update(cx, |state, cx| state.set_value(notes, window, cx));
        self.editing_batch_id = Some(batch_id);
        self.pending_delete_batch_id = None;
        cx.notify();
    }

    pub fn cancel_edit_batch(&mut self, cx: &mut Context<Self>) {
        self.editing_batch_id = None;
        cx.notify();
    }

    pub fn save_edit_batch(&mut self, cx: &mut Context<Self>) {
        let Some(batch_id) = self.editing_batch_id.clone() else {
            return;
        };
        let raw_label = self.edit_label_input.read(cx).value().trim().to_string();
        let fallback_label = self
            .persisted_batches
            .iter()
            .find(|b| b.id == batch_id)
            .map(|b| b.label.clone())
            .unwrap_or_else(|| batch_id.clone());
        let label = if raw_label.is_empty() {
            fallback_label
        } else {
            raw_label
        };
        let tags = parse_tags(&self.edit_tags_input.read(cx).value());
        let notes = self.edit_notes_input.read(cx).value().trim().to_string();

        match BatchStore::open(&self.data_dir)
            .and_then(|store| store.update_metadata(&batch_id, label, tags, notes))
        {
            Ok(Some(updated)) => {
                if let Some(slot) = self.persisted_batches.iter_mut().find(|b| b.id == batch_id) {
                    *slot = updated.clone();
                }
                self.editing_batch_id = None;
                self.prune_stale_batch_ui_state();
                self.sync_compare_selection();
                self.batches_notice = Some((
                    format!("Updated metadata for '{}'.", updated.label),
                    NoticeTone::Success,
                ));
            }
            Ok(None) => {
                self.editing_batch_id = None;
                self.batches_notice = Some((
                    format!("Batch '{batch_id}' no longer exists on disk."),
                    NoticeTone::Warning,
                ));
            }
            Err(err) => {
                self.batches_notice = Some((
                    format!("Failed to save batch metadata: {err}"),
                    NoticeTone::Error,
                ));
            }
        }
        cx.notify();
    }

    pub fn request_delete_batch(&mut self, batch_id: String, cx: &mut Context<Self>) {
        if self.editing_batch_id.as_deref() == Some(batch_id.as_str()) {
            self.editing_batch_id = None;
        }
        self.pending_delete_batch_id = Some(batch_id);
        cx.notify();
    }

    pub fn cancel_delete_batch(&mut self, cx: &mut Context<Self>) {
        self.pending_delete_batch_id = None;
        cx.notify();
    }

    pub fn confirm_delete_batch(&mut self, batch_id: String, cx: &mut Context<Self>) {
        let deleted_label = self
            .persisted_batches
            .iter()
            .find(|b| b.id == batch_id)
            .map(|b| b.label.clone())
            .unwrap_or_else(|| batch_id.clone());

        match BatchStore::open(&self.data_dir).and_then(|store| store.delete(&batch_id)) {
            Ok(true) => {
                self.persisted_batches.retain(|b| b.id != batch_id);
                self.telemetry_stream_cache.remove(&batch_id);
                self.pending_delete_batch_id = None;
                if self.editing_batch_id.as_deref() == Some(batch_id.as_str()) {
                    self.editing_batch_id = None;
                }
                self.prune_stale_batch_ui_state();
                self.sync_compare_selection();
                self.batches_notice = Some((
                    format!("Deleted '{deleted_label}' and cleaned up companion telemetry."),
                    NoticeTone::Success,
                ));
            }
            Ok(false) => {
                self.pending_delete_batch_id = None;
                self.batches_notice = Some((
                    format!("Batch '{batch_id}' was already removed."),
                    NoticeTone::Warning,
                ));
            }
            Err(err) => {
                self.pending_delete_batch_id = None;
                self.batches_notice = Some((
                    format!("Failed to delete batch '{batch_id}': {err}"),
                    NoticeTone::Error,
                ));
            }
        }
        cx.notify();
    }

    pub fn open_batches_data_dir(&mut self, cx: &mut Context<Self>) {
        let batches_dir = self.data_dir.join("batches");
        let _ = std::fs::create_dir_all(&batches_dir);

        #[cfg(target_os = "windows")]
        let result = std::process::Command::new("explorer.exe")
            .arg(&batches_dir)
            .spawn();
        #[cfg(not(target_os = "windows"))]
        let result: std::io::Result<std::process::Child> = Err(std::io::Error::new(
            std::io::ErrorKind::Unsupported,
            "Opening data folder is only supported on Windows",
        ));

        match result {
            Ok(_) => {
                self.batches_notice = Some((
                    format!("Opened {}", batches_dir.display()),
                    NoticeTone::Info,
                ));
            }
            Err(err) => {
                self.batches_notice = Some((
                    format!("Could not open {}: {err}", batches_dir.display()),
                    NoticeTone::Error,
                ));
            }
        }
        cx.notify();
    }

    pub fn import_argus_for_batch(&mut self, batch_id: String, cx: &mut Context<Self>) {
        if self.argus_importing_batch_id.is_some() {
            return;
        }
        let argus_dir = self
            .config
            .argus_history_dir
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(default_argus_history_dir);
        let data_dir = self.data_dir.clone();

        self.argus_importing_batch_id = Some(batch_id.clone());
        self.batches_notice = Some((
            format!("Scanning Argus .hist logs in {}...", argus_dir.display()),
            NoticeTone::Info,
        ));
        cx.notify();

        let task = cx.spawn(async move |this, cx| {
            let outcome = cx
                .background_executor()
                .spawn(async move { run_argus_import_job(data_dir, argus_dir, batch_id) })
                .await;
            let _ = this.update(cx, |app, cx| {
                app.apply_argus_import_outcome(outcome);
                cx.notify();
            });
        });
        self._argus_import_task = Some(task);
    }

    fn apply_argus_import_outcome(&mut self, outcome: ArgusImportOutcome) {
        self.argus_importing_batch_id = None;
        self._argus_import_task = None;

        match outcome {
            ArgusImportOutcome::Matched {
                batch_id,
                matched_samples,
                matched_workloads,
                total_workloads,
                file_count,
            } => {
                if let Ok(loaded) = BatchStore::open(&self.data_dir).and_then(|s| s.load_all()) {
                    self.persisted_batches = loaded;
                }
                self.telemetry_stream_cache.remove(&batch_id);
                self.sync_compare_selection();
                self.batches_notice = Some((
                    format!(
                        "Linked Argus telemetry: {matched_samples} sample(s) across {matched_workloads}/{total_workloads} workloads from {file_count} .hist file(s)."
                    ),
                    NoticeTone::Success,
                ));
            }
            ArgusImportOutcome::NoMatch { message } => {
                self.batches_notice = Some((message, NoticeTone::Warning));
            }
            ArgusImportOutcome::Failed { message } => {
                self.batches_notice = Some((message, NoticeTone::Error));
            }
        }
    }

    fn prune_stale_batch_ui_state(&mut self) {
        if let Some(ref tag) = self.batch_filter_tag {
            let available = collect_unique_tags(&self.persisted_batches);
            if !available.iter().any(|t| t.eq_ignore_ascii_case(tag)) {
                self.batch_filter_tag = None;
            }
        }
        if self
            .diff_baseline_id
            .as_deref()
            .is_some_and(|id| self.find_batch_by_id(id).is_none())
        {
            self.diff_baseline_id = None;
        }
        if self
            .diff_target_id
            .as_deref()
            .is_some_and(|id| self.find_batch_by_id(id).is_none())
        {
            self.diff_target_id = None;
        }
        if self.diff_baseline_id.is_none() || self.diff_target_id.is_none() {
            self.diff_drawer_open = false;
        }
    }

    /// Automated smoke walkthrough (`--smoke-compare`): cycles all 4 pages, all 4 Compare chart
    /// modes, and the Hardware Diff drawer (both diff & zero-diff) across Dark and Light themes
    /// on the real GPU renderer, then exits cleanly.
    pub fn start_smoke_compare_walkthrough(&mut self, cx: &mut Context<Self>) {
        let steps = build_smoke_walkthrough_steps();
        let task = cx.spawn(async move |this, cx| {
            for step in steps {
                let _ = this.update(cx, |app, cx| {
                    app.active_tab = step.tab;
                    if !app.compare_pool().1 {
                        app.force_sample_preview = true;
                        app.sync_compare_selection();
                    }
                    app.compare_chart_mode = step.mode;
                    app.selected_line_source = step.line_src;
                    app.scatter_x_axis = step.x_axis;
                    app.diff_only_changed = step.diff_only_changed;
                    match step.diff_pair {
                        Some((a, b)) => {
                            app.diff_baseline_id = Some(a.to_string());
                            app.diff_target_id = Some(b.to_string());
                            app.diff_drawer_open = true;
                        }
                        None => {
                            app.diff_drawer_open = false;
                        }
                    }
                    let target_mode = match step.theme {
                        ThemePreference::Light => ThemeMode::Light,
                        _ => ThemeMode::Dark,
                    };
                    Theme::change(target_mode, None, cx);
                    cx.notify();
                });
                cx.background_executor()
                    .timer(std::time::Duration::from_millis(100))
                    .await;
            }
            cx.update(|cx| cx.quit());
        });
        task.detach();
    }

    pub fn set_theme_preference(
        &mut self,
        pref: ThemePreference,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.config.theme = pref;
        apply_theme_preference(pref, window, cx);
        self.persist_config("Theme preference saved.");
        cx.notify();
    }

    pub fn toggle_dark_light(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let next = if cx.theme().is_dark() {
            ThemePreference::Light
        } else {
            ThemePreference::Dark
        };
        self.set_theme_preference(next, window, cx);
    }

    pub fn set_default_iterations(&mut self, iterations: usize, cx: &mut Context<Self>) {
        self.config.default_iterations = iterations.clamp(1, 20);
        self.persist_config("Default iterations updated.");
        cx.notify();
    }

    pub fn set_default_quick_mode(&mut self, quick: bool, cx: &mut Context<Self>) {
        self.config.quick_mode = quick;
        if !self.is_running {
            self.run_quick_mode = quick;
        }
        self.persist_config("Default Quick Mode updated.");
        cx.notify();
    }

    pub fn set_default_telemetry(&mut self, enabled: bool, cx: &mut Context<Self>) {
        self.config.enable_telemetry = enabled;
        if !self.is_running {
            self.run_enable_telemetry = enabled;
        }
        self.persist_config("Default Live Telemetry updated.");
        cx.notify();
    }

    pub fn save_settings_from_inputs(&mut self, cx: &mut Context<Self>) {
        let cooldown_raw = self.cooldown_input.read(cx).value().to_string();
        let storage_raw = self.storage_dir_input.read(cx).value().to_string();
        let gpu_raw = self.gpu_filter_input.read(cx).value().to_string();
        let argus_raw = self.argus_dir_input.read(cx).value().to_string();

        self.config.cooldown_ms = parse_cooldown_ms(&cooldown_raw, self.config.cooldown_ms);
        self.config.storage_dir = normalize_optional_setting(&storage_raw);
        self.config.gpu_adapter_filter = normalize_optional_setting(&gpu_raw);
        self.config.argus_history_dir = normalize_optional_setting(&argus_raw);

        self.persist_config("All settings saved to config.json.");
        cx.notify();
    }

    pub fn reset_default_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.config = AppConfig::default();
        if !self.is_running {
            self.run_quick_mode = self.config.quick_mode;
            self.run_enable_telemetry = self.config.enable_telemetry;
        }
        let cooldown_str = self.config.cooldown_ms.to_string();
        self.cooldown_input
            .update(cx, |state, cx| state.set_value(cooldown_str, window, cx));
        self.storage_dir_input
            .update(cx, |state, cx| state.set_value("", window, cx));
        self.gpu_filter_input
            .update(cx, |state, cx| state.set_value("", window, cx));
        self.argus_dir_input
            .update(cx, |state, cx| state.set_value("", window, cx));
        apply_theme_preference(self.config.theme, window, cx);
        self.persist_config("Restored default settings.");
        cx.notify();
    }

    fn persist_config(&mut self, success_msg: &str) {
        match save_app_config(&self.data_dir, &self.config) {
            Ok(_) => self.settings_notice = Some(success_msg.to_string()),
            Err(err) => self.settings_notice = Some(format!("Failed to save config.json: {err}")),
        }
    }

    pub fn start_benchmark(&mut self, cx: &mut Context<Self>) {
        if self.is_running {
            return;
        }

        let scenario = find_scenario(self.selected_scenario)
            .unwrap_or_else(|| find_scenario(ScenarioId::OverclockTuning).expect("builtin"));
        let raw_label = self.label_input.read(cx).value().to_string();
        let raw_tags = self.tags_input.read(cx).value().to_string();
        let notes = self.notes_input.read(cx).value().trim().to_string();

        let label = resolve_batch_label(&raw_label, &scenario.name, self.run_quick_mode);
        let tags = parse_tags(&raw_tags);
        let run_config = RunConfig {
            iterations: if self.run_quick_mode {
                1
            } else {
                self.config.default_iterations.clamp(1, 20)
            },
            quick: self.run_quick_mode,
            cooldown_ms: if self.run_quick_mode {
                0
            } else {
                self.config.cooldown_ms
            },
            threads_override: None,
            soak_duration_secs: None,
            storage_dir: self.config.storage_dir.as_ref().map(PathBuf::from),
            gpu_adapter_filter: self.config.gpu_adapter_filter.clone(),
        };

        self.is_running = true;
        self.run_completed = false;
        self.run_step = 0;
        self.run_total = scenario.workloads.len();
        self.run_current_workload = None;
        self.live_telemetry = None;
        self.last_run_error = None;
        self.last_saved_notice = None;
        cx.notify();

        let request = RunRequest {
            scenario_id: scenario.id,
            label,
            tags,
            notes,
            hardware: self.hardware.clone(),
            hardware_ready: self.hardware_ready,
            run_config,
            enable_telemetry: self.run_enable_telemetry,
        };
        let rx = Arc::new(Mutex::new(spawn_scenario_run(request)));

        let task = cx.spawn(async move |this, cx| {
            loop {
                let rx_clone = Arc::clone(&rx);
                let next_event = cx
                    .background_executor()
                    .spawn(async move { rx_clone.lock().ok().and_then(|g| g.recv().ok()) })
                    .await;

                let Some(event) = next_event else {
                    let _ = this.update(cx, |app, cx| {
                        app.is_running = false;
                        app.active_run_task = None;
                        cx.notify();
                    });
                    break;
                };

                let finished = matches!(event, RunEvent::Completed(_) | RunEvent::Failed(_));
                let updated = this.update(cx, |app, cx| {
                    app.handle_run_event(event);
                    cx.notify();
                });

                if finished || updated.is_err() {
                    break;
                }
            }
        });
        self.active_run_task = Some(task);
    }

    fn handle_run_event(&mut self, event: RunEvent) {
        match event {
            RunEvent::Progress {
                workload_id,
                step,
                total,
            } => {
                self.run_current_workload = Some(workload_id);
                self.run_step = step;
                self.run_total = total;
            }
            RunEvent::Telemetry(summary) => {
                self.live_telemetry = Some(*summary);
            }
            RunEvent::Completed(output) => {
                self.finish_run_with_output(*output);
            }
            RunEvent::Failed(err) => {
                self.is_running = false;
                self.active_run_task = None;
                self.last_run_error = Some(err);
            }
        }
    }

    fn finish_run_with_output(&mut self, output: caliper_workloads::BatchRunOutput) {
        self.is_running = false;
        self.run_completed = true;
        self.active_run_task = None;
        self.run_current_workload = None;
        self.run_step = self.run_total;

        if self.live_telemetry.is_none() {
            self.live_telemetry = output
                .batch
                .results
                .iter()
                .rev()
                .find_map(|r| r.telemetry.clone());
        }

        match BatchStore::open(&self.data_dir) {
            Ok(store) => {
                let mut notice_parts = Vec::new();
                match store.save(&output.batch) {
                    Ok(path) => {
                        notice_parts.push(format!("Saved batch to {}", path.display()));
                    }
                    Err(err) => {
                        self.last_run_error = Some(format!("Failed to save batch JSON: {err}"));
                    }
                }
                if !output.telemetry_samples.is_empty() {
                    match store.save_telemetry_stream(&output.batch.id, &output.telemetry_samples) {
                        Ok(_) => {
                            notice_parts.push(format!(
                                "{} telemetry samples persisted",
                                output.telemetry_samples.len()
                            ));
                        }
                        Err(err) => {
                            self.last_run_error =
                                Some(format!("Failed to save telemetry stream: {err}"));
                        }
                    }
                }
                if !notice_parts.is_empty() {
                    self.last_saved_notice = Some(notice_parts.join(" · "));
                }
                if let Ok(all) = store.load_all() {
                    self.persisted_batches = all;
                    if !output.telemetry_samples.is_empty() {
                        self.telemetry_stream_cache
                            .insert(output.batch.id.clone(), output.telemetry_samples);
                    }
                    self.sync_compare_selection();
                }
            }
            Err(err) => {
                self.last_run_error = Some(format!("Failed to open batch store: {err}"));
            }
        }

        self.last_completed_batch = Some(output.batch);
    }

    fn render_sidebar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let is_dark = theme.is_dark();
        let theme_btn_label = if is_dark {
            "Switch to Light"
        } else {
            "Switch to Dark"
        };

        let nav_items = [
            ("nav-run", "Run", ActiveTab::Run),
            ("nav-compare", "Compare", ActiveTab::Compare),
            ("nav-batches", "Batches", ActiveTab::Batches),
            ("nav-settings", "Settings", ActiveTab::Settings),
        ];

        let mut nav_list = div().v_flex().gap_1();
        for (id, title, tab) in nav_items {
            let active = self.active_tab == tab;
            let mut btn = Button::new(id).w_full().label(title);
            if active {
                btn = btn.primary();
            } else {
                btn = btn.ghost();
            }
            nav_list = nav_list.child(btn.on_click(cx.listener(move |this, _, _, cx| {
                this.active_tab = tab;
                cx.notify();
            })));
        }

        div()
            .v_flex()
            .w(px(232.0))
            .h_full()
            .p_4()
            .justify_between()
            .bg(theme.sidebar)
            .border_r_1()
            .border_color(theme.sidebar_border)
            .child(
                div()
                    .v_flex()
                    .gap_4()
                    .child(
                        div()
                            .v_flex()
                            .gap_1()
                            .child(
                                Label::new("CALIPER")
                                    .text_lg()
                                    .font_semibold()
                                    .text_color(theme.sidebar_foreground),
                            )
                            .child(
                                Label::new("Hardware Benchmark & Tuning")
                                    .text_xs()
                                    .text_color(theme.muted_foreground),
                            ),
                    )
                    .child(nav_list),
            )
            .child(
                div()
                    .v_flex()
                    .gap_3()
                    .child(Separator::horizontal())
                    .child(
                        div()
                            .v_flex()
                            .gap_1()
                            .child(
                                Label::new(format!(
                                    "{}C / {}T · {} batches",
                                    self.hardware.physical_cores,
                                    self.hardware.logical_processors,
                                    self.persisted_batches.len()
                                ))
                                .text_xs()
                                .text_color(theme.muted_foreground),
                            )
                            .child(
                                Label::new(format!("Theme: {}", self.config.theme.display_name()))
                                    .text_xs()
                                    .text_color(theme.muted_foreground),
                            ),
                    )
                    .child(
                        Button::new("sidebar-theme-toggle")
                            .outline()
                            .small()
                            .w_full()
                            .label(theme_btn_label)
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.toggle_dark_light(window, cx);
                            })),
                    ),
            )
    }
}

impl Render for CaliperApp {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let content = match self.active_tab {
            ActiveTab::Run => pages::run::render(self, cx).into_any_element(),
            ActiveTab::Compare => pages::compare::render(self, cx).into_any_element(),
            ActiveTab::Batches => pages::batches::render(self, cx).into_any_element(),
            ActiveTab::Settings => pages::settings::render(self, cx).into_any_element(),
        };

        let theme = cx.theme();
        let mut root = div()
            .h_flex()
            .size_full()
            .bg(theme.background)
            .text_color(theme.foreground)
            .child(self.render_sidebar(cx))
            .child(
                div()
                    .id("main-scroll-pane")
                    .flex_1()
                    .h_full()
                    .overflow_y_scrollbar()
                    .child(content),
            );

        if self.diff_drawer_open
            && let Some(drawer) = components::hardware_diff_drawer::render(self, cx)
        {
            root = root.child(drawer);
        }

        root
    }
}

fn run_argus_import_job(
    data_dir: PathBuf,
    argus_path: PathBuf,
    batch_id: String,
) -> ArgusImportOutcome {
    let store = match BatchStore::open(&data_dir) {
        Ok(s) => s,
        Err(err) => {
            return ArgusImportOutcome::Failed {
                message: format!("Failed to open batch store: {err}"),
            };
        }
    };
    let mut batch = match store.load_by_id(&batch_id) {
        Ok(Some(b)) => b,
        Ok(None) => {
            return ArgusImportOutcome::Failed {
                message: format!("Batch '{batch_id}' not found on disk."),
            };
        }
        Err(err) => {
            return ArgusImportOutcome::Failed {
                message: format!("Failed to load batch '{batch_id}': {err}"),
            };
        }
    };

    let Some((start_utc, end_utc)) = batch_time_window_utc(&batch) else {
        return ArgusImportOutcome::Failed {
            message: format!("Batch '{}' has no valid UTC timestamp window.", batch.id),
        };
    };

    let files = if argus_path.is_dir() {
        find_argus_hist_files_for_window(&argus_path, start_utc, end_utc)
    } else if argus_path.is_file() {
        vec![argus_path.clone()]
    } else {
        return ArgusImportOutcome::NoMatch {
            message: format!(
                "Argus history path not found: {} (configure it in Settings).",
                argus_path.display()
            ),
        };
    };

    if files.is_empty() {
        return ArgusImportOutcome::NoMatch {
            message: format!(
                "No Argus .hist files matched UTC window {}..{} in {}.",
                start_utc.date(),
                end_utc.date(),
                argus_path.display()
            ),
        };
    }

    let mut imported = Vec::new();
    for file in &files {
        match parse_argus_hist_file(file) {
            Ok(mut samples) => imported.append(&mut samples),
            Err(err) => {
                return ArgusImportOutcome::Failed {
                    message: format!("Failed to parse {}: {err}", file.display()),
                };
            }
        }
    }

    let (report, matched_samples) = correlate_batch_telemetry(
        &mut batch,
        &imported,
        ARGUS_HIST_SOURCE,
        CorrelateOptions::default(),
    );
    if report.matched_workloads == 0 {
        return ArgusImportOutcome::NoMatch {
            message: format!(
                "Parsed {} Argus sample(s) from {} file(s), but none overlapped '{}' time windows.",
                report.imported_total_samples,
                files.len(),
                batch.label
            ),
        };
    }

    let existing_stream = store.load_telemetry_stream(&batch.id).unwrap_or_default();
    let merged_stream = merge_telemetry_streams(&existing_stream, &matched_samples, false);
    if let Err(err) = store.save_telemetry_stream(&batch.id, &merged_stream) {
        return ArgusImportOutcome::Failed {
            message: format!("Failed to save merged telemetry stream: {err}"),
        };
    }
    if let Err(err) = store.save(&batch) {
        return ArgusImportOutcome::Failed {
            message: format!("Failed to save correlated batch: {err}"),
        };
    }

    ArgusImportOutcome::Matched {
        batch_id: batch.id,
        matched_samples: report.matched_samples,
        matched_workloads: report.matched_workloads,
        total_workloads: report.total_workloads,
        file_count: files.len(),
    }
}

fn build_smoke_walkthrough_steps() -> Vec<SmokeStep> {
    let mk = |tab, theme, mode, line_src, x_axis, diff_pair, diff_only_changed| SmokeStep {
        tab,
        theme,
        mode,
        line_src,
        x_axis,
        diff_pair,
        diff_only_changed,
    };

    vec![
        mk(
            ActiveTab::Run,
            ThemePreference::Dark,
            CompareChartMode::GroupedBar,
            None,
            ScatterXAxis::AvgPowerW,
            None,
            false,
        ),
        mk(
            ActiveTab::Compare,
            ThemePreference::Dark,
            CompareChartMode::GroupedBar,
            None,
            ScatterXAxis::AvgPowerW,
            None,
            false,
        ),
        mk(
            ActiveTab::Compare,
            ThemePreference::Dark,
            CompareChartMode::MultiLine,
            Some(LineChartSource::Workload("cpu.thread_scaling.v1".into())),
            ScatterXAxis::AvgPowerW,
            None,
            false,
        ),
        mk(
            ActiveTab::Compare,
            ThemePreference::Dark,
            CompareChartMode::MultiLine,
            Some(LineChartSource::Workload(
                "mem.cache_latency_ladder.v1".into(),
            )),
            ScatterXAxis::AvgPowerW,
            None,
            false,
        ),
        mk(
            ActiveTab::Compare,
            ThemePreference::Dark,
            CompareChartMode::MultiLine,
            Some(LineChartSource::Telemetry(
                TelemetryTimelineMetric::CpuTempC,
            )),
            ScatterXAxis::AvgPowerW,
            None,
            false,
        ),
        mk(
            ActiveTab::Compare,
            ThemePreference::Dark,
            CompareChartMode::Radar,
            None,
            ScatterXAxis::AvgPowerW,
            None,
            false,
        ),
        mk(
            ActiveTab::Compare,
            ThemePreference::Dark,
            CompareChartMode::Scatter,
            None,
            ScatterXAxis::AvgPowerW,
            None,
            false,
        ),
        mk(
            ActiveTab::Compare,
            ThemePreference::Dark,
            CompareChartMode::Scatter,
            None,
            ScatterXAxis::PeakTempC,
            Some(("sample-01", "sample-03")),
            false,
        ),
        mk(
            ActiveTab::Batches,
            ThemePreference::Dark,
            CompareChartMode::GroupedBar,
            None,
            ScatterXAxis::AvgPowerW,
            Some(("sample-01", "sample-03")),
            true,
        ),
        mk(
            ActiveTab::Batches,
            ThemePreference::Dark,
            CompareChartMode::GroupedBar,
            None,
            ScatterXAxis::AvgPowerW,
            Some(("sample-02", "sample-03")),
            false,
        ),
        mk(
            ActiveTab::Settings,
            ThemePreference::Dark,
            CompareChartMode::GroupedBar,
            None,
            ScatterXAxis::AvgPowerW,
            None,
            false,
        ),
        mk(
            ActiveTab::Run,
            ThemePreference::Light,
            CompareChartMode::GroupedBar,
            None,
            ScatterXAxis::AvgPowerW,
            None,
            false,
        ),
        mk(
            ActiveTab::Compare,
            ThemePreference::Light,
            CompareChartMode::GroupedBar,
            None,
            ScatterXAxis::AvgPowerW,
            Some(("sample-01", "sample-03")),
            false,
        ),
        mk(
            ActiveTab::Compare,
            ThemePreference::Light,
            CompareChartMode::MultiLine,
            Some(LineChartSource::Telemetry(
                TelemetryTimelineMetric::CpuPowerW,
            )),
            ScatterXAxis::AvgPowerW,
            None,
            false,
        ),
        mk(
            ActiveTab::Compare,
            ThemePreference::Light,
            CompareChartMode::Radar,
            None,
            ScatterXAxis::AvgPowerW,
            None,
            false,
        ),
        mk(
            ActiveTab::Compare,
            ThemePreference::Light,
            CompareChartMode::Scatter,
            None,
            ScatterXAxis::AvgPowerW,
            None,
            false,
        ),
        mk(
            ActiveTab::Compare,
            ThemePreference::Light,
            CompareChartMode::Scatter,
            None,
            ScatterXAxis::PeakTempC,
            None,
            false,
        ),
        mk(
            ActiveTab::Batches,
            ThemePreference::Light,
            CompareChartMode::GroupedBar,
            None,
            ScatterXAxis::AvgPowerW,
            Some(("sample-01", "sample-03")),
            false,
        ),
        mk(
            ActiveTab::Settings,
            ThemePreference::Light,
            CompareChartMode::GroupedBar,
            None,
            ScatterXAxis::AvgPowerW,
            None,
            false,
        ),
    ]
}

pub fn apply_theme_preference(pref: ThemePreference, window: &mut Window, cx: &mut App) {
    let mode = match pref {
        ThemePreference::System => ThemeMode::from(window.appearance()),
        ThemePreference::Dark => ThemeMode::Dark,
        ThemePreference::Light => ThemeMode::Light,
    };
    Theme::change(mode, Some(window), cx);
}
