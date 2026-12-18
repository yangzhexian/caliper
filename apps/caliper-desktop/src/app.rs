use crate::components;
use crate::pages;
use crate::runner::{RunEvent, RunRequest, RunTarget, spawn_scenario_run};
use crate::ui::{Lang, t, tf};
use caliper_core::{
    AppConfig, BatchStore, BenchmarkBatch, ComparisonReport, CustomPreset, DataDirSource,
    HardwareFingerprint, LanguagePreference, PresetStore, ScenarioId, ScenarioWorkloadWeight,
    TelemetrySample, TelemetrySummary, ThemePreference, compare_batches, count_batch_files,
    find_scenario, import_legacy_batches, legacy_data_dir, load_app_config, resolve_data_dir,
    save_app_config,
};
use caliper_telemetry::{
    ARGUS_HIST_SOURCE, CorrelateOptions, batch_time_window_utc, collect_hardware_fingerprint,
    correlate_batch_telemetry, default_argus_history_dir, find_argus_hist_files_for_window,
    merge_telemetry_streams, parse_argus_hist_file,
};
use caliper_view_logic::{
    ExportThemePreference, ExportWriteSummary, PresetFormInput, PresetValidationError,
    ReportFormat, ReportInput, ReportOptions, ScatterXAxis, TITLE_BAR_HEIGHT,
    TelemetryTimelineMetric, collect_unique_tags, current_export_timestamp_utc,
    default_export_target, equalize_preset_weights, export_format, export_markdown, format_tags,
    normalize_optional_setting, parse_cooldown_ms, parse_tags, resolve_batch_label,
    sample_telemetry_streams, sample_tuning_batches, scenario_title, step_editable_weight,
    template_from_builtin_scenario, trf, unique_clone_preset_name, validate_and_build_preset,
    weights_to_editable_points, write_report_bundle_atomic,
};
use caliper_workloads::RunConfig;
use gpui_kit::component::input::InputState;
use gpui_kit::component::label::Label;
use gpui_kit::component::scroll::ScrollableElement;
use gpui_kit::component::{Icon, IconName, TitleBar, *};
use gpui_kit::*;
use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

pub const MIN_COMPARE_BATCHES: usize = 2;
pub const MAX_COMPARE_BATCHES: usize = 6;
const DEFAULT_COMPARE_COUNT: usize = 4;

const PRIMARY_NAV_ITEMS: [(&str, IconName, ActiveTab); 3] = [
    ("nav-run", IconName::Play, ActiveTab::Run),
    ("nav-compare", IconName::ChartPie, ActiveTab::Compare),
    ("nav-batches", IconName::Inbox, ActiveTab::Batches),
];
const FOOTER_NAV_ITEM: (&str, IconName, ActiveTab) =
    ("nav-settings", IconName::Settings, ActiveTab::Settings);

/// Command line options forwarded from `main`.
#[derive(Debug, Clone, Default)]
pub struct LaunchOptions {
    pub smoke_compare: bool,
    pub data_dir: Option<PathBuf>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ActiveTab {
    Run,
    Compare,
    Batches,
    Settings,
}

impl ActiveTab {
    pub fn title(self, lang: Lang) -> &'static str {
        match self {
            Self::Run => t(lang, "Run"),
            Self::Compare => t(lang, "Compare"),
            Self::Batches => t(lang, "Batches"),
            Self::Settings => t(lang, "Settings"),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum RightDrawer {
    HardwareDiff,
    PresetEditor,
    ReportExport,
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub enum SelectedRunTarget {
    Builtin(ScenarioId),
    CustomPreset(String),
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum CompareChartMode {
    GroupedBar,
    MultiLine,
    Radar,
    Scatter,
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub enum LineChartSource {
    Workload(String),
    Telemetry(TelemetryTimelineMetric),
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum NoticeTone {
    Info,
    Success,
    Warning,
    Error,
}

/// Language-neutral notification: an English template key plus positional arguments, rendered
/// in the active language at display time (so switching language never leaves stale copy).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Notice {
    pub key: &'static str,
    pub args: Vec<String>,
    pub tone: NoticeTone,
}

impl Notice {
    fn with(key: &'static str, args: Vec<String>, tone: NoticeTone) -> Self {
        Self { key, args, tone }
    }
    pub fn info(key: &'static str, args: Vec<String>) -> Self {
        Self::with(key, args, NoticeTone::Info)
    }
    pub fn success(key: &'static str, args: Vec<String>) -> Self {
        Self::with(key, args, NoticeTone::Success)
    }
    pub fn warning(key: &'static str, args: Vec<String>) -> Self {
        Self::with(key, args, NoticeTone::Warning)
    }
    pub fn error(key: &'static str, args: Vec<String>) -> Self {
        Self::with(key, args, NoticeTone::Error)
    }
    pub fn render(&self, lang: Lang) -> String {
        let refs: Vec<&dyn std::fmt::Display> = self
            .args
            .iter()
            .map(|a| a as &dyn std::fmt::Display)
            .collect();
        trf(lang, self.key, &refs)
    }
}

enum ArgusImportOutcome {
    Matched {
        batch_id: String,
        matched_samples: usize,
        matched_workloads: usize,
        total_workloads: usize,
        file_count: usize,
    },
    Unmatched(Notice),
}

#[derive(Clone)]
struct SmokeStep {
    tab: ActiveTab,
    lang: Lang,
    theme: ThemePreference,
    mode: CompareChartMode,
    line_src: Option<LineChartSource>,
    x_axis: ScatterXAxis,
    drawer: Option<RightDrawer>,
    diff_pair: Option<(&'static str, &'static str)>,
    diff_only_changed: bool,
    baseline: Option<&'static str>,
}

pub struct CaliperApp {
    pub active_tab: ActiveTab,
    pub lang: Lang,
    pub data_dir: PathBuf,
    pub data_dir_source: DataDirSource,
    pub legacy_dir: Option<PathBuf>,
    pub legacy_batch_count: usize,
    pub config: AppConfig,
    pub hardware: HardwareFingerprint,
    pub hardware_ready: bool,
    pub persisted_batches: Vec<BenchmarkBatch>,
    pub viewport_w: f32,
    pub viewport_h: f32,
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

    pub custom_presets: Vec<CustomPreset>,
    pub selected_run_target: SelectedRunTarget,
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
    pub run_notices: Vec<Notice>,
    active_run_task: Option<Task<()>>,

    pub preset_editing_id: Option<String>,
    pub preset_name_input: Entity<InputState>,
    pub preset_desc_input: Entity<InputState>,
    pub preset_iters_input: Entity<InputState>,
    pub preset_cooldown_input: Entity<InputState>,
    pub preset_soak_input: Entity<InputState>,
    pub preset_draft_workloads: Vec<ScenarioWorkloadWeight>,
    pub preset_editor_error: Option<PresetValidationError>,
    pub pending_delete_preset_id: Option<String>,

    pub export_format: ReportFormat,
    pub export_theme: ExportThemePreference,
    pub export_lang: Lang,
    pub export_title_input: Entity<InputState>,
    pub export_include_telemetry: bool,
    pub export_in_progress: bool,
    pub export_notice: Option<Notice>,
    pub last_export_summary: Option<ExportWriteSummary>,
    _export_task: Option<Task<()>>,

    pub cooldown_input: Entity<InputState>,
    pub storage_dir_input: Entity<InputState>,
    pub gpu_filter_input: Entity<InputState>,
    pub argus_dir_input: Entity<InputState>,
    pub settings_notice: Option<Notice>,

    pub batch_search_input: Entity<InputState>,
    pub batch_filter_scenario: Option<ScenarioId>,
    pub batch_filter_tag: Option<String>,
    pub editing_batch_id: Option<String>,
    pub edit_label_input: Entity<InputState>,
    pub edit_tags_input: Entity<InputState>,
    pub edit_notes_input: Entity<InputState>,
    pub pending_delete_batch_id: Option<String>,
    pub argus_importing_batch_id: Option<String>,
    pub batches_notice: Option<Notice>,

    pub active_drawer: Option<RightDrawer>,
    pub diff_baseline_id: Option<String>,
    pub diff_target_id: Option<String>,
    pub diff_only_changed: bool,

    _appearance_sub: Subscription,
    _batch_search_sub: Subscription,
    _hardware_task: Option<Task<()>>,
    _argus_import_task: Option<Task<()>>,
}

fn system_locale() -> Option<String> {
    sys_locale::get_locale()
}

fn input(
    window: &mut Window,
    cx: &mut Context<CaliperApp>,
    placeholder: &str,
    value: Option<String>,
) -> Entity<InputState> {
    let placeholder = placeholder.to_string();
    cx.new(move |cx| {
        let state = InputState::new(window, cx).placeholder(placeholder);
        match value {
            Some(v) => state.default_value(v),
            None => state,
        }
    })
}

impl CaliperApp {
    pub fn new(launch: LaunchOptions, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let resolution = resolve_data_dir(launch.data_dir.clone());
        let data_dir = resolution.path;
        let config = load_app_config(&data_dir).unwrap_or_default();
        let lang = Lang::resolve(config.language, system_locale().as_deref());
        apply_theme_preference(config.theme, window, cx);

        let legacy_dir = legacy_data_dir().filter(|dir| dir != &data_dir);
        let legacy_batch_count = legacy_dir.as_deref().map(count_batch_files).unwrap_or(0);

        let persisted_batches = BatchStore::open(&data_dir)
            .and_then(|s| s.load_all())
            .unwrap_or_default();
        let custom_presets = PresetStore::open(&data_dir).list().unwrap_or_default();
        let sample_batches = sample_tuning_batches();
        let sample_telemetry_cache = sample_telemetry_streams();

        let label_input = input(
            window,
            cx,
            t(lang, "e.g. BIOS 1402 | EXPO 6000 | CO -15"),
            None,
        );
        let tags_input = input(window, cx, t(lang, "e.g. bios:1402, ram:expo6000"), None);
        let notes_input = input(window, cx, t(lang, "Cooling, fan curve, voltage…"), None);
        let preset_name_input = input(window, cx, t(lang, "e.g. Daily CPU + Memory Tuning"), None);
        let preset_desc_input = input(window, cx, t(lang, "Short note about this preset…"), None);
        let preset_iters_input = input(window, cx, "3", Some("3".to_string()));
        let preset_cooldown_input = input(window, cx, "500", Some("500".to_string()));
        let preset_soak_input = input(window, cx, t(lang, "Default"), None);
        let export_title_input = input(window, cx, t(lang, "Auto-generated title"), None);
        let cooldown_input = input(window, cx, "500", Some(config.cooldown_ms.to_string()));
        let storage_dir_input = input(
            window,
            cx,
            t(lang, "Default: system temp directory"),
            config.storage_dir.clone(),
        );
        let gpu_filter_input = input(
            window,
            cx,
            t(lang, "e.g. RTX 5070 or Radeon"),
            config.gpu_adapter_filter.clone(),
        );
        let argus_dir_input = input(
            window,
            cx,
            &default_argus_history_dir().display().to_string(),
            config.argus_history_dir.clone(),
        );
        let batch_search_input = input(
            window,
            cx,
            t(lang, "Search name, notes, tags, CPU, BIOS…"),
            None,
        );
        let edit_label_input = input(window, cx, t(lang, "Batch name"), None);
        let edit_tags_input = input(window, cx, t(lang, "Tags, comma separated"), None);
        let edit_notes_input = input(window, cx, t(lang, "Notes"), None);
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
            physical_cores: (logical / 2).max(1),
            logical_processors: logical,
            os_version: std::env::consts::OS.to_string(),
            ..Default::default()
        };

        let mut app = Self {
            active_tab: ActiveTab::Run,
            lang,
            data_dir,
            data_dir_source: resolution.source,
            legacy_dir,
            legacy_batch_count,
            run_quick_mode: config.quick_mode,
            run_enable_telemetry: config.enable_telemetry,
            config,
            hardware,
            hardware_ready: false,
            persisted_batches,
            viewport_w: 1280.0,
            viewport_h: 800.0,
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
            custom_presets,
            selected_run_target: SelectedRunTarget::Builtin(ScenarioId::OverclockTuning),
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
            run_notices: Vec::new(),
            active_run_task: None,
            preset_editing_id: None,
            preset_name_input,
            preset_desc_input,
            preset_iters_input,
            preset_cooldown_input,
            preset_soak_input,
            preset_draft_workloads: Vec::new(),
            preset_editor_error: None,
            pending_delete_preset_id: None,
            export_format: ReportFormat::Bundle,
            export_theme: ExportThemePreference::FollowApp,
            export_lang: lang,
            export_title_input,
            export_include_telemetry: true,
            export_in_progress: false,
            export_notice: None,
            last_export_summary: None,
            _export_task: None,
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
            active_drawer: None,
            diff_baseline_id: None,
            diff_target_id: None,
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

    pub fn is_drawer_open(&self) -> bool {
        self.active_drawer.is_some()
    }

    pub fn is_diff_drawer_open(&self) -> bool {
        self.active_drawer == Some(RightDrawer::HardwareDiff)
    }

    pub fn set_active_tab(&mut self, tab: ActiveTab, cx: &mut Context<Self>) {
        self.active_tab = tab;
        match self.active_drawer {
            Some(RightDrawer::PresetEditor) if tab != ActiveTab::Run => {
                self.active_drawer = None;
            }
            Some(RightDrawer::ReportExport) if tab != ActiveTab::Compare => {
                self.active_drawer = None;
            }
            _ => {}
        }
        cx.notify();
    }

    pub fn close_right_drawer(&mut self, cx: &mut Context<Self>) {
        self.active_drawer = None;
        cx.notify();
    }

    pub fn focus_batch_in_compare(&mut self, batch_id: String, cx: &mut Context<Self>) {
        if self.persisted_batches.len() >= MIN_COMPARE_BATCHES {
            self.force_sample_preview = false;
            self.sync_compare_selection();
            self.set_baseline_batch(batch_id, cx);
        }
        self.set_active_tab(ActiveTab::Compare, cx);
    }

    pub fn reload_custom_presets(&mut self) {
        self.custom_presets = PresetStore::open(&self.data_dir).list().unwrap_or_default();
        if let SelectedRunTarget::CustomPreset(ref pid) = self.selected_run_target
            && !self.custom_presets.iter().any(|p| p.id == *pid)
        {
            self.selected_run_target = SelectedRunTarget::Builtin(ScenarioId::OverclockTuning);
        }
        if let Some(ref del_id) = self.pending_delete_preset_id
            && !self.custom_presets.iter().any(|p| p.id == *del_id)
        {
            self.pending_delete_preset_id = None;
        }
    }

    pub fn reload_batches(&mut self, cx: &mut Context<Self>) {
        self.reload_custom_presets();
        match BatchStore::open(&self.data_dir).and_then(|s| s.load_all()) {
            Ok(loaded) => {
                self.persisted_batches = loaded;
                self.telemetry_stream_cache.clear();
                self.prune_stale_batch_ui_state();
                self.sync_compare_selection();
                self.batches_notice = Some(Notice::info(
                    "Reloaded {0} batches.",
                    vec![self.persisted_batches.len().to_string()],
                ));
            }
            Err(err) => {
                self.batches_notice = Some(Notice::error(
                    "Could not read the batch store: {0}",
                    vec![err.to_string()],
                ));
            }
        }
        cx.notify();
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
        self.active_drawer = Some(RightDrawer::HardwareDiff);
        cx.notify();
    }

    pub fn close_hardware_diff_drawer(&mut self, cx: &mut Context<Self>) {
        if self.active_drawer == Some(RightDrawer::HardwareDiff) {
            self.active_drawer = None;
        }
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
            self.active_drawer = Some(RightDrawer::HardwareDiff);
        }
        cx.notify();
    }

    pub fn select_diff_target(&mut self, batch_id: String, cx: &mut Context<Self>) {
        if self.diff_baseline_id.as_deref() == Some(batch_id.as_str()) {
            self.diff_baseline_id = None;
        }
        self.diff_target_id = Some(batch_id);
        if self.diff_baseline_id.is_some() && self.diff_target_id.is_some() {
            self.active_drawer = Some(RightDrawer::HardwareDiff);
        }
        cx.notify();
    }

    pub fn clear_diff_selection(&mut self, cx: &mut Context<Self>) {
        self.diff_baseline_id = None;
        self.diff_target_id = None;
        if self.active_drawer == Some(RightDrawer::HardwareDiff) {
            self.active_drawer = None;
        }
        cx.notify();
    }

    pub fn open_new_preset_editor(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.is_running {
            return;
        }
        self.preset_editing_id = None;
        self.preset_editor_error = None;
        self.pending_delete_preset_id = None;
        self.preset_name_input
            .update(cx, |s, cx| s.set_value("", window, cx));
        self.preset_desc_input
            .update(cx, |s, cx| s.set_value("", window, cx));
        let default_iters = self.config.default_iterations.clamp(1, 20).to_string();
        let default_cd = self.config.cooldown_ms.to_string();
        self.preset_iters_input
            .update(cx, |s, cx| s.set_value(default_iters, window, cx));
        self.preset_cooldown_input
            .update(cx, |s, cx| s.set_value(default_cd, window, cx));
        self.preset_soak_input
            .update(cx, |s, cx| s.set_value("", window, cx));
        self.preset_draft_workloads.clear();
        self.active_drawer = Some(RightDrawer::PresetEditor);
        cx.notify();
    }

    pub fn open_edit_preset_editor(
        &mut self,
        preset_id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.is_running {
            return;
        }
        let Some(preset) = self
            .custom_presets
            .iter()
            .find(|p| p.id == preset_id)
            .cloned()
        else {
            return;
        };
        self.preset_editing_id = Some(preset.id.clone());
        self.preset_editor_error = None;
        self.pending_delete_preset_id = None;
        self.preset_name_input
            .update(cx, |s, cx| s.set_value(preset.name.clone(), window, cx));
        self.preset_desc_input.update(cx, |s, cx| {
            s.set_value(preset.description.clone(), window, cx)
        });
        let iters = preset.default_iterations.to_string();
        let cd = preset.cooldown_ms.to_string();
        let soak = preset
            .soak_duration_secs
            .map_or_else(String::new, |v| v.to_string());
        self.preset_iters_input
            .update(cx, |s, cx| s.set_value(iters, window, cx));
        self.preset_cooldown_input
            .update(cx, |s, cx| s.set_value(cd, window, cx));
        self.preset_soak_input
            .update(cx, |s, cx| s.set_value(soak, window, cx));
        self.preset_draft_workloads = weights_to_editable_points(&preset.workloads);
        self.active_drawer = Some(RightDrawer::PresetEditor);
        cx.notify();
    }

    pub fn apply_builtin_scenario_template(
        &mut self,
        scenario_id: ScenarioId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some((workloads, iters, cooldown_ms)) = template_from_builtin_scenario(scenario_id)
        else {
            return;
        };
        self.preset_draft_workloads = workloads;
        self.preset_iters_input
            .update(cx, |s, cx| s.set_value(iters.to_string(), window, cx));
        self.preset_cooldown_input
            .update(cx, |s, cx| s.set_value(cooldown_ms.to_string(), window, cx));
        if self.preset_name_input.read(cx).value().trim().is_empty() {
            let suggested = unique_clone_preset_name(scenario_id, &self.custom_presets, self.lang);
            self.preset_name_input
                .update(cx, |s, cx| s.set_value(suggested, window, cx));
        }
        self.preset_editor_error = None;
        cx.notify();
    }

    pub fn clone_builtin_scenario_to_preset(
        &mut self,
        scenario_id: ScenarioId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.is_running {
            return;
        }
        let suggested = unique_clone_preset_name(scenario_id, &self.custom_presets, self.lang);
        let store = PresetStore::open(&self.data_dir);
        match store.clone_from_scenario(scenario_id, suggested) {
            Ok(cloned) => {
                self.reload_custom_presets();
                self.selected_run_target = SelectedRunTarget::CustomPreset(cloned.id.clone());
                self.run_notices = vec![Notice::success(
                    "Cloned preset “{0}”.",
                    vec![cloned.name.clone()],
                )];
                self.open_edit_preset_editor(&cloned.id, window, cx);
            }
            Err(err) => {
                self.run_notices = vec![Notice::error(
                    "Could not clone preset: {0}",
                    vec![err.to_string()],
                )];
                cx.notify();
            }
        }
    }

    pub fn toggle_preset_draft_workload(&mut self, workload_id: &str, cx: &mut Context<Self>) {
        if let Some(pos) = self
            .preset_draft_workloads
            .iter()
            .position(|w| w.workload_id == workload_id)
        {
            self.preset_draft_workloads.remove(pos);
        } else {
            let default_weight = if self.preset_draft_workloads.is_empty() {
                10.0
            } else {
                let sum: f64 = self.preset_draft_workloads.iter().map(|w| w.weight).sum();
                (sum / self.preset_draft_workloads.len() as f64)
                    .round()
                    .clamp(1.0, 100.0)
            };
            self.preset_draft_workloads.push(ScenarioWorkloadWeight {
                workload_id: workload_id.to_string(),
                weight: default_weight,
            });
        }
        self.preset_editor_error = None;
        cx.notify();
    }

    pub fn step_preset_draft_weight(
        &mut self,
        workload_id: &str,
        increase: bool,
        cx: &mut Context<Self>,
    ) {
        if let Some(item) = self
            .preset_draft_workloads
            .iter_mut()
            .find(|w| w.workload_id == workload_id)
        {
            item.weight = step_editable_weight(item.weight, increase);
            self.preset_editor_error = None;
            cx.notify();
        }
    }

    pub fn equalize_preset_draft_weights(&mut self, cx: &mut Context<Self>) {
        equalize_preset_weights(&mut self.preset_draft_workloads);
        self.preset_editor_error = None;
        cx.notify();
    }

    pub fn save_preset_editor(&mut self, cx: &mut Context<Self>) {
        let form = PresetFormInput {
            editing_id: self.preset_editing_id.clone(),
            name: self.preset_name_input.read(cx).value().to_string(),
            description: self.preset_desc_input.read(cx).value().to_string(),
            workloads: self.preset_draft_workloads.clone(),
            iterations_raw: self.preset_iters_input.read(cx).value().to_string(),
            cooldown_ms_raw: self.preset_cooldown_input.read(cx).value().to_string(),
            soak_secs_raw: self.preset_soak_input.read(cx).value().to_string(),
        };

        let validated = match validate_and_build_preset(&form, &self.custom_presets) {
            Ok(preset) => preset,
            Err(err) => {
                self.preset_editor_error = Some(err);
                cx.notify();
                return;
            }
        };

        let store = PresetStore::open(&self.data_dir);
        match store.upsert(validated) {
            Ok(saved) => {
                self.reload_custom_presets();
                self.selected_run_target = SelectedRunTarget::CustomPreset(saved.id);
                self.preset_editing_id = None;
                self.preset_editor_error = None;
                self.active_drawer = None;
                self.run_notices = vec![Notice::success("Saved preset “{0}”.", vec![saved.name])];
            }
            Err(err) => {
                self.run_notices = vec![Notice::error(
                    "Could not save preset: {0}",
                    vec![err.to_string()],
                )];
            }
        }
        cx.notify();
    }

    pub fn request_delete_preset(&mut self, preset_id: String, cx: &mut Context<Self>) {
        if self.is_running {
            return;
        }
        self.pending_delete_preset_id = Some(preset_id);
        cx.notify();
    }

    pub fn cancel_delete_preset(&mut self, cx: &mut Context<Self>) {
        self.pending_delete_preset_id = None;
        cx.notify();
    }

    pub fn confirm_delete_preset(&mut self, preset_id: String, cx: &mut Context<Self>) {
        let deleted_name = self
            .custom_presets
            .iter()
            .find(|p| p.id == preset_id)
            .map(|p| p.name.clone())
            .unwrap_or_else(|| preset_id.clone());

        let store = PresetStore::open(&self.data_dir);
        match store.delete(&preset_id) {
            Ok(_) => {
                if self.preset_editing_id.as_deref() == Some(preset_id.as_str())
                    && self.active_drawer == Some(RightDrawer::PresetEditor)
                {
                    self.active_drawer = None;
                    self.preset_editing_id = None;
                }
                self.pending_delete_preset_id = None;
                self.reload_custom_presets();
                self.run_notices =
                    vec![Notice::success("Deleted preset “{0}”.", vec![deleted_name])];
            }
            Err(err) => {
                self.pending_delete_preset_id = None;
                self.run_notices = vec![Notice::error(
                    "Could not delete preset: {0}",
                    vec![err.to_string()],
                )];
            }
        }
        cx.notify();
    }

    pub fn open_export_drawer(&mut self, cx: &mut Context<Self>) {
        if self.active_drawer == Some(RightDrawer::ReportExport) {
            self.active_drawer = None;
        } else {
            self.export_lang = self.lang;
            self.export_notice = None;
            self.active_drawer = Some(RightDrawer::ReportExport);
        }
        cx.notify();
    }

    pub fn export_telemetry_streams_map(
        &self,
        selected: &[BenchmarkBatch],
        using_sample: bool,
    ) -> BTreeMap<String, Vec<TelemetrySample>> {
        let mut map = BTreeMap::new();
        for (batch, slice) in self.cached_telemetry_streams(selected, using_sample) {
            if !slice.is_empty() {
                map.insert(batch.id.clone(), slice.to_vec());
            }
        }
        map
    }

    pub fn build_report_options(&self, cx: &App, has_telemetry: bool) -> ReportOptions {
        let app_is_dark = cx.theme().mode.is_dark();
        let raw_title = self.export_title_input.read(cx).value().trim().to_string();
        ReportOptions {
            lang: self.export_lang,
            theme: self.export_theme.resolve(app_is_dark),
            title: (!raw_title.is_empty()).then_some(raw_title),
            include_telemetry_timeline: self.export_include_telemetry && has_telemetry,
            png_scale: 2.0,
            include_csv_bom: true,
            generated_at_utc: None,
        }
    }

    pub fn copy_comparison_markdown(&mut self, cx: &mut Context<Self>) {
        let (selected, using_sample) = self.selected_compare_batches();
        let Some(report) = self.current_report() else {
            return;
        };
        let streams = self.export_telemetry_streams_map(&selected, using_sample);
        let opts = self.build_report_options(cx, !streams.is_empty());
        let input = ReportInput {
            batches: &selected,
            report: &report,
            telemetry_streams: (!streams.is_empty()).then_some(&streams),
        };
        match export_markdown(&input, &opts, &[]) {
            Ok(md) => {
                cx.write_to_clipboard(ClipboardItem::new_string(md));
                self.export_notice = Some(Notice::success("Markdown copied to clipboard.", vec![]));
            }
            Err(err) => {
                self.export_notice =
                    Some(Notice::error("Export failed: {0}", vec![err.to_string()]));
            }
        }
        cx.notify();
    }

    pub fn start_report_export(&mut self, cx: &mut Context<Self>) {
        if self.export_in_progress {
            return;
        }
        let (selected, using_sample) = self.selected_compare_batches();
        let Some(report) = self.current_report() else {
            return;
        };
        let streams = self.export_telemetry_streams_map(&selected, using_sample);
        let options = self.build_report_options(cx, !streams.is_empty());
        let format = self.export_format;
        let data_dir = self.data_dir.clone();

        self.export_in_progress = true;
        self.export_notice = None;
        cx.notify();

        let task = cx.spawn(async move |this, cx| {
            let outcome = cx
                .background_executor()
                .spawn(async move {
                    spawn_report_export_thread(data_dir, selected, report, streams, options, format)
                })
                .await;

            let _ = this.update(cx, |app, cx| {
                app.export_in_progress = false;
                app._export_task = None;
                match outcome {
                    Ok(summary) => {
                        app.last_export_summary = Some(summary);
                        app.export_notice = None;
                    }
                    Err(err_msg) => {
                        app.export_notice =
                            Some(Notice::error("Export failed: {0}", vec![err_msg]));
                    }
                }
                cx.notify();
            });
        });
        self._export_task = Some(task);
    }

    pub fn open_export_dir(&mut self, cx: &mut Context<Self>) {
        let dir = self
            .last_export_summary
            .as_ref()
            .map(|s| s.open_dir.clone())
            .unwrap_or_else(|| self.data_dir.join("exports"));
        let _ = std::fs::create_dir_all(&dir);
        if let Err(err) = open_directory_in_shell(&dir) {
            self.export_notice = Some(Notice::error(
                "Could not open {0}: {1}",
                vec![dir.display().to_string(), err.to_string()],
            ));
            cx.notify();
        }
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
                self.batches_notice = Some(Notice::success("Saved “{0}”.", vec![updated.label]));
            }
            Ok(None) => {
                self.editing_batch_id = None;
                self.batches_notice = Some(Notice::warning(
                    "Batch {0} no longer exists on disk.",
                    vec![batch_id],
                ));
            }
            Err(err) => {
                self.batches_notice = Some(Notice::error(
                    "Could not save changes: {0}",
                    vec![err.to_string()],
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
                self.batches_notice = Some(Notice::success("Deleted “{0}”.", vec![deleted_label]));
            }
            Ok(false) => {
                self.pending_delete_batch_id = None;
                self.batches_notice = Some(Notice::warning(
                    "Batch {0} no longer exists on disk.",
                    vec![batch_id],
                ));
            }
            Err(err) => {
                self.pending_delete_batch_id = None;
                self.batches_notice = Some(Notice::error(
                    "Could not delete the batch: {0}",
                    vec![err.to_string()],
                ));
            }
        }
        cx.notify();
    }

    pub fn open_data_dir(&mut self, cx: &mut Context<Self>) {
        let dir = self.data_dir.clone();
        let _ = std::fs::create_dir_all(dir.join("batches"));

        if let Err(err) = open_directory_in_shell(&dir) {
            self.batches_notice = Some(Notice::error(
                "Could not open {0}: {1}",
                vec![dir.display().to_string(), err.to_string()],
            ));
        }
        cx.notify();
    }

    pub fn import_legacy_data(&mut self, cx: &mut Context<Self>) {
        let Some(legacy) = self.legacy_dir.clone() else {
            return;
        };
        match import_legacy_batches(&legacy, &self.data_dir) {
            Ok(report) => {
                if let Ok(loaded) = BatchStore::open(&self.data_dir).and_then(|s| s.load_all()) {
                    self.persisted_batches = loaded;
                    self.telemetry_stream_cache.clear();
                    self.prune_stale_batch_ui_state();
                    self.sync_compare_selection();
                }
                self.settings_notice = Some(Notice::success(
                    "Imported {0} batches ({1} already present, {2} unreadable).",
                    vec![
                        report.copied.to_string(),
                        report.skipped_existing.to_string(),
                        report.skipped_invalid.to_string(),
                    ],
                ));
            }
            Err(err) => {
                self.settings_notice =
                    Some(Notice::error("Import failed: {0}", vec![err.to_string()]));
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
        self.batches_notice = Some(Notice::info(
            "Scanning Argus history in {0}…",
            vec![argus_dir.display().to_string()],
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
                self.batches_notice = Some(Notice::success(
                    "Linked {0} Argus samples to {1}/{2} tests from {3} files.",
                    vec![
                        matched_samples.to_string(),
                        matched_workloads.to_string(),
                        total_workloads.to_string(),
                        file_count.to_string(),
                    ],
                ));
            }
            ArgusImportOutcome::Unmatched(notice) => {
                self.batches_notice = Some(notice);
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
        if (self.diff_baseline_id.is_none() || self.diff_target_id.is_none())
            && self.active_drawer == Some(RightDrawer::HardwareDiff)
        {
            self.active_drawer = None;
        }
    }

    /// Automated smoke walkthrough (`--smoke-compare`): cycles all 4 pages, all 4 Compare chart
    /// modes (incl. baseline switching), the Preset Editor drawer, the Export Report drawer, and
    /// the Hardware Diff drawer (diff & zero-diff, incl. mutual exclusion with Export) across
    /// both languages and both themes on the real GPU renderer, then exits cleanly.
    /// Language/theme changes here are in-memory only and never written to `config.json`.
    pub fn start_smoke_compare_walkthrough(&mut self, cx: &mut Context<Self>) {
        let steps = build_smoke_walkthrough_steps();
        let task = cx.spawn(async move |this, cx| {
            for step in steps {
                let _ = this.update(cx, |app, cx| {
                    app.active_tab = step.tab;
                    app.lang = step.lang;
                    app.export_lang = step.lang;
                    if !app.compare_pool().1 {
                        app.force_sample_preview = true;
                        app.sync_compare_selection();
                    }
                    if let Some(base) = step.baseline {
                        app.baseline_batch_id = Some(base.to_string());
                    }
                    app.compare_chart_mode = step.mode;
                    app.selected_line_source = step.line_src.clone();
                    app.scatter_x_axis = step.x_axis;
                    app.diff_only_changed = step.diff_only_changed;
                    match step.drawer {
                        Some(RightDrawer::HardwareDiff) => {
                            if let Some((a, b)) = step.diff_pair {
                                app.diff_baseline_id = Some(a.to_string());
                                app.diff_target_id = Some(b.to_string());
                            }
                            app.active_drawer = Some(RightDrawer::HardwareDiff);
                        }
                        Some(RightDrawer::PresetEditor) => {
                            if app.preset_draft_workloads.is_empty()
                                && let Some((workloads, _, _)) =
                                    template_from_builtin_scenario(ScenarioId::OverclockTuning)
                            {
                                app.preset_draft_workloads = workloads;
                            }
                            app.active_drawer = Some(RightDrawer::PresetEditor);
                        }
                        Some(RightDrawer::ReportExport) => {
                            app.active_drawer = Some(RightDrawer::ReportExport);
                        }
                        None => {
                            app.active_drawer = None;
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
                    .timer(std::time::Duration::from_millis(90))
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
        self.persist_config();
        cx.notify();
    }

    pub fn set_language_preference(
        &mut self,
        pref: LanguagePreference,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.config.language = pref;
        self.lang = Lang::resolve(pref, system_locale().as_deref());
        self.apply_input_placeholders(window, cx);
        self.persist_config();
        cx.notify();
    }

    fn apply_input_placeholders(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let lang = self.lang;
        let pairs: [(&Entity<InputState>, &'static str); 13] = [
            (
                &self.label_input,
                t(lang, "e.g. BIOS 1402 | EXPO 6000 | CO -15"),
            ),
            (&self.tags_input, t(lang, "e.g. bios:1402, ram:expo6000")),
            (&self.notes_input, t(lang, "Cooling, fan curve, voltage…")),
            (
                &self.preset_name_input,
                t(lang, "e.g. Daily CPU + Memory Tuning"),
            ),
            (
                &self.preset_desc_input,
                t(lang, "Short note about this preset…"),
            ),
            (&self.preset_soak_input, t(lang, "Default")),
            (&self.export_title_input, t(lang, "Auto-generated title")),
            (
                &self.storage_dir_input,
                t(lang, "Default: system temp directory"),
            ),
            (&self.gpu_filter_input, t(lang, "e.g. RTX 5070 or Radeon")),
            (
                &self.batch_search_input,
                t(lang, "Search name, notes, tags, CPU, BIOS…"),
            ),
            (&self.edit_label_input, t(lang, "Batch name")),
            (&self.edit_tags_input, t(lang, "Tags, comma separated")),
            (&self.edit_notes_input, t(lang, "Notes")),
        ];
        for (entity, text) in pairs {
            entity.update(cx, |state, cx| state.set_placeholder(text, window, cx));
        }
    }

    pub fn set_default_iterations(&mut self, iterations: usize, cx: &mut Context<Self>) {
        self.config.default_iterations = iterations.clamp(1, 20);
        self.persist_config();
        cx.notify();
    }

    pub fn set_default_quick_mode(&mut self, quick: bool, cx: &mut Context<Self>) {
        self.config.quick_mode = quick;
        if !self.is_running {
            self.run_quick_mode = quick;
        }
        self.persist_config();
        cx.notify();
    }

    pub fn set_default_telemetry(&mut self, enabled: bool, cx: &mut Context<Self>) {
        self.config.enable_telemetry = enabled;
        if !self.is_running {
            self.run_enable_telemetry = enabled;
        }
        self.persist_config();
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

        if self.persist_config() {
            self.settings_notice = Some(Notice::success("Settings saved.", vec![]));
        }
        cx.notify();
    }

    pub fn reset_default_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let language = self.config.language;
        self.config = AppConfig {
            language,
            ..AppConfig::default()
        };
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
        if self.persist_config() {
            self.settings_notice = Some(Notice::success("Defaults restored.", vec![]));
        }
        cx.notify();
    }

    /// Persists `config.json`; returns `false` (and sets an error notice) on failure.
    fn persist_config(&mut self) -> bool {
        match save_app_config(&self.data_dir, &self.config) {
            Ok(_) => true,
            Err(err) => {
                self.settings_notice = Some(Notice::error(
                    "Could not save config.json: {0}",
                    vec![err.to_string()],
                ));
                false
            }
        }
    }

    pub fn start_benchmark(&mut self, cx: &mut Context<Self>) {
        if self.is_running {
            return;
        }

        let raw_label = self.label_input.read(cx).value().to_string();
        let raw_tags = self.tags_input.read(cx).value().to_string();
        let notes = self.notes_input.read(cx).value().trim().to_string();

        let (target, title, total_workloads, default_iters, default_cooldown, soak_override) =
            match &self.selected_run_target {
                SelectedRunTarget::Builtin(sid) => {
                    let scenario = find_scenario(*sid).unwrap_or_else(|| {
                        find_scenario(ScenarioId::OverclockTuning).expect("builtin")
                    });
                    (
                        RunTarget::Builtin(scenario.id),
                        scenario_title(self.lang, scenario.id).to_string(),
                        scenario.workloads.len(),
                        self.config.default_iterations.clamp(1, 20),
                        self.config.cooldown_ms,
                        None,
                    )
                }
                SelectedRunTarget::CustomPreset(pid) => {
                    let Some(preset) = self.custom_presets.iter().find(|p| p.id == *pid).cloned()
                    else {
                        self.run_notices = vec![Notice::warning(
                            "Selected preset is no longer available.",
                            vec![],
                        )];
                        self.selected_run_target =
                            SelectedRunTarget::Builtin(ScenarioId::OverclockTuning);
                        cx.notify();
                        return;
                    };
                    let title = preset.name.clone();
                    let count = preset.workloads.len();
                    let iters = preset.default_iterations.clamp(1, 20);
                    let cd = preset.cooldown_ms;
                    let soak = preset.soak_duration_secs;
                    (
                        RunTarget::CustomPreset(preset),
                        title,
                        count,
                        iters,
                        cd,
                        soak,
                    )
                }
            };

        let fallback_label = if self.run_quick_mode {
            tf(self.lang, "{0} · Quick", &[&title])
        } else {
            title
        };
        let label = resolve_batch_label(&raw_label, &fallback_label, false);
        let tags = parse_tags(&raw_tags);
        let run_config = RunConfig {
            iterations: if self.run_quick_mode {
                1
            } else {
                default_iters
            },
            quick: self.run_quick_mode,
            cooldown_ms: if self.run_quick_mode {
                0
            } else {
                default_cooldown
            },
            threads_override: None,
            soak_duration_secs: soak_override,
            storage_dir: self.config.storage_dir.as_ref().map(PathBuf::from),
            gpu_adapter_filter: self.config.gpu_adapter_filter.clone(),
        };

        self.is_running = true;
        self.run_completed = false;
        self.run_step = 0;
        self.run_total = total_workloads;
        self.run_current_workload = None;
        self.live_telemetry = None;
        self.run_notices.clear();
        if self.active_drawer == Some(RightDrawer::PresetEditor) {
            self.active_drawer = None;
        }
        cx.notify();

        let request = RunRequest {
            target,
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
            RunEvent::Failed(notice) => {
                self.is_running = false;
                self.active_run_task = None;
                self.run_notices.push(notice);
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
                if let Err(err) = store.save(&output.batch) {
                    self.run_notices.push(Notice::error(
                        "Could not save the batch: {0}",
                        vec![err.to_string()],
                    ));
                }
                if !output.telemetry_samples.is_empty()
                    && let Err(err) =
                        store.save_telemetry_stream(&output.batch.id, &output.telemetry_samples)
                {
                    self.run_notices.push(Notice::error(
                        "Could not save the telemetry stream: {0}",
                        vec![err.to_string()],
                    ));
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
                self.run_notices.push(Notice::error(
                    "Could not open the batch store: {0}",
                    vec![err.to_string()],
                ));
            }
        }

        self.last_completed_batch = Some(output.batch);
    }

    fn render_title_bar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let (bar_bg, bar_border, fg, primary, primary_fg) = (
            theme.sidebar,
            theme.sidebar_border,
            theme.foreground,
            theme.primary,
            theme.primary_foreground,
        );

        let brand = div()
            .h_flex()
            .items_center()
            .gap_2()
            .child(
                div()
                    .flex_none()
                    .size(px(18.0))
                    .rounded(px(5.0))
                    .bg(primary)
                    .h_flex()
                    .items_center()
                    .justify_center()
                    .text_size(px(11.0))
                    .font_bold()
                    .text_color(primary_fg)
                    .child("C"),
            )
            .child(
                Label::new("Caliper")
                    .text_sm()
                    .font_semibold()
                    .text_color(fg),
            );

        TitleBar::new()
            .h(px(TITLE_BAR_HEIGHT))
            .bg(bar_bg)
            .border_color(bar_border)
            .child(brand)
    }

    fn render_nav_item(
        &self,
        id: &'static str,
        icon: IconName,
        tab: ActiveTab,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let lang = self.lang;
        let theme = cx.theme();
        let (fg, accent, accent_fg, primary) = (
            theme.sidebar_foreground,
            theme.sidebar_accent,
            theme.sidebar_accent_foreground,
            theme.primary,
        );

        let active = self.active_tab == tab;
        let mut item = div()
            .id(id)
            .h_flex()
            .items_center()
            .gap_2p5()
            .h(px(34.0))
            .px_3()
            .rounded_md()
            .cursor_pointer()
            .text_sm()
            .child(Icon::new(icon).small())
            .child(tab.title(lang));
        item = if active {
            item.bg(accent).text_color(accent_fg).font_medium().child(
                div()
                    .ml_auto()
                    .flex_none()
                    .w(px(3.0))
                    .h(px(14.0))
                    .rounded_full()
                    .bg(primary),
            )
        } else {
            item.text_color(fg.opacity(0.72))
                .hover(move |s| s.bg(accent.opacity(0.55)).text_color(fg))
        };
        item.on_click(cx.listener(move |this, _, _, cx| {
            this.set_active_tab(tab, cx);
        }))
    }

    fn render_sidebar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let (bg, border) = (theme.sidebar, theme.sidebar_border);

        let mut primary_nav = div().v_flex().gap_0p5();
        for (id, icon, tab) in PRIMARY_NAV_ITEMS {
            primary_nav = primary_nav.child(self.render_nav_item(id, icon, tab, cx));
        }

        let (settings_id, settings_icon, settings_tab) = FOOTER_NAV_ITEM;
        let footer_nav = div()
            .v_flex()
            .pt_2()
            .border_t_1()
            .border_color(border.opacity(0.6))
            .child(self.render_nav_item(settings_id, settings_icon, settings_tab, cx));

        div()
            .v_flex()
            .flex_none()
            .w(px(caliper_view_logic::SIDEBAR_WIDTH))
            .h_full()
            .px_3()
            .py_4()
            .justify_between()
            .bg(bg)
            .border_r_1()
            .border_color(border)
            .child(primary_nav)
            .child(footer_nav)
    }
}

impl Render for CaliperApp {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let viewport = window.viewport_size();
        self.viewport_w = viewport.width.as_f32();
        self.viewport_h = viewport.height.as_f32();

        let content = match self.active_tab {
            ActiveTab::Run => pages::run::render(self, cx).into_any_element(),
            ActiveTab::Compare => pages::compare::render(self, cx).into_any_element(),
            ActiveTab::Batches => pages::batches::render(self, cx).into_any_element(),
            ActiveTab::Settings => pages::settings::render(self, cx).into_any_element(),
        };
        let title_bar = self.render_title_bar(cx).into_any_element();
        let sidebar = self.render_sidebar(cx).into_any_element();
        let drawer = match self.active_drawer {
            Some(RightDrawer::HardwareDiff) => components::hardware_diff_drawer::render(self, cx),
            Some(RightDrawer::PresetEditor) => {
                Some(components::preset_editor_drawer::render(self, cx))
            }
            Some(RightDrawer::ReportExport) => components::export_drawer::render(self, cx),
            None => None,
        };

        let theme = cx.theme();
        let mut body = div()
            .h_flex()
            .flex_1()
            .min_h_0()
            .w_full()
            .child(sidebar)
            .child(
                div()
                    .id("main-scroll-pane")
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .overflow_x_hidden()
                    .overflow_y_scrollbar()
                    .child(content),
            );
        if let Some(drawer) = drawer {
            body = body.child(drawer);
        }

        div()
            .v_flex()
            .size_full()
            .bg(theme.background)
            .text_color(theme.foreground)
            .child(title_bar)
            .child(body)
    }
}

fn run_argus_import_job(
    data_dir: PathBuf,
    argus_path: PathBuf,
    batch_id: String,
) -> ArgusImportOutcome {
    let failed = |key: &'static str, args: Vec<String>| {
        ArgusImportOutcome::Unmatched(Notice::error(key, args))
    };
    let store = match BatchStore::open(&data_dir) {
        Ok(s) => s,
        Err(err) => return failed("Could not open the batch store: {0}", vec![err.to_string()]),
    };
    let mut batch = match store.load_by_id(&batch_id) {
        Ok(Some(b)) => b,
        Ok(None) => return failed("Batch {0} no longer exists on disk.", vec![batch_id]),
        Err(err) => return failed("Could not read the batch store: {0}", vec![err.to_string()]),
    };

    let Some((start_utc, end_utc)) = batch_time_window_utc(&batch) else {
        return failed(
            "Batch {0} has no valid time window.",
            vec![batch.id.clone()],
        );
    };

    let files = if argus_path.is_dir() {
        find_argus_hist_files_for_window(&argus_path, start_utc, end_utc)
    } else if argus_path.is_file() {
        vec![argus_path.clone()]
    } else {
        return ArgusImportOutcome::Unmatched(Notice::warning(
            "Argus history not found at {0}. Set the path in Settings.",
            vec![argus_path.display().to_string()],
        ));
    };

    if files.is_empty() {
        return ArgusImportOutcome::Unmatched(Notice::warning(
            "No Argus history overlaps this batch ({0} – {1}).",
            vec![start_utc.date().to_string(), end_utc.date().to_string()],
        ));
    }

    let mut imported = Vec::new();
    for file in &files {
        match parse_argus_hist_file(file) {
            Ok(mut samples) => imported.append(&mut samples),
            Err(err) => {
                return failed(
                    "Could not parse {0}: {1}",
                    vec![file.display().to_string(), err.to_string()],
                );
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
        return ArgusImportOutcome::Unmatched(Notice::warning(
            "Parsed {0} Argus samples from {1} files, but none overlap the test windows.",
            vec![
                report.imported_total_samples.to_string(),
                files.len().to_string(),
            ],
        ));
    }

    let existing_stream = store.load_telemetry_stream(&batch.id).unwrap_or_default();
    let merged_stream = merge_telemetry_streams(&existing_stream, &matched_samples, false);
    if let Err(err) = store.save_telemetry_stream(&batch.id, &merged_stream) {
        return failed(
            "Could not save the telemetry stream: {0}",
            vec![err.to_string()],
        );
    }
    if let Err(err) = store.save(&batch) {
        return failed("Could not save the batch: {0}", vec![err.to_string()]);
    }

    ArgusImportOutcome::Matched {
        batch_id: batch.id,
        matched_samples: report.matched_samples,
        matched_workloads: report.matched_workloads,
        total_workloads: report.total_workloads,
        file_count: files.len(),
    }
}

fn open_directory_in_shell(dir: &std::path::Path) -> std::io::Result<std::process::Child> {
    #[cfg(target_os = "windows")]
    {
        std::process::Command::new("explorer.exe").arg(dir).spawn()
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = dir;
        Err(std::io::Error::new(
            std::io::ErrorKind::Unsupported,
            "explorer.exe unavailable",
        ))
    }
}

/// Runs report rendering (including 2× PNG `resvg` font loading and rasterization) and atomic
/// disk persistence on a dedicated background OS thread so the 120 FPS UI thread never stalls.
fn spawn_report_export_thread(
    data_dir: PathBuf,
    batches: Vec<BenchmarkBatch>,
    report: ComparisonReport,
    telemetry_streams: BTreeMap<String, Vec<TelemetrySample>>,
    options: ReportOptions,
    format: ReportFormat,
) -> Result<ExportWriteSummary, String> {
    let handle = std::thread::Builder::new()
        .name("caliper-report-export".into())
        .spawn(move || -> Result<ExportWriteSummary, String> {
            let input = ReportInput {
                batches: &batches,
                report: &report,
                telemetry_streams: (!telemetry_streams.is_empty()).then_some(&telemetry_streams),
            };
            let bundle = export_format(&input, &options, format).map_err(|e| e.to_string())?;
            let stamp = current_export_timestamp_utc();
            let target = default_export_target(&data_dir, format, &stamp);
            write_report_bundle_atomic(&target, format, &bundle).map_err(|e| e.to_string())
        })
        .map_err(|e| e.to_string())?;

    handle
        .join()
        .map_err(|_| "report export worker panicked".to_string())?
}

fn build_smoke_walkthrough_steps() -> Vec<SmokeStep> {
    let mut steps = Vec::new();
    for lang in [Lang::Zh, Lang::En] {
        for theme in [ThemePreference::Dark, ThemePreference::Light] {
            let base = SmokeStep {
                tab: ActiveTab::Run,
                lang,
                theme,
                mode: CompareChartMode::GroupedBar,
                line_src: None,
                x_axis: ScatterXAxis::AvgPowerW,
                drawer: None,
                diff_pair: None,
                diff_only_changed: false,
                baseline: Some("sample-01"),
            };
            let compare = |mode: CompareChartMode| SmokeStep {
                tab: ActiveTab::Compare,
                mode,
                ..base.clone()
            };
            steps.push(base.clone());
            // Run page with Preset Editor drawer open
            steps.push(SmokeStep {
                drawer: Some(RightDrawer::PresetEditor),
                ..base.clone()
            });
            steps.push(compare(CompareChartMode::GroupedBar));
            // Compare page with Export Report drawer open
            steps.push(SmokeStep {
                drawer: Some(RightDrawer::ReportExport),
                ..compare(CompareChartMode::GroupedBar)
            });
            steps.push(SmokeStep {
                baseline: Some("sample-03"),
                ..compare(CompareChartMode::GroupedBar)
            });
            for src in [
                LineChartSource::Workload("cpu.thread_scaling.v1".into()),
                LineChartSource::Workload("mem.cache_latency_ladder.v1".into()),
                LineChartSource::Telemetry(TelemetryTimelineMetric::CpuTempC),
            ] {
                steps.push(SmokeStep {
                    line_src: Some(src),
                    ..compare(CompareChartMode::MultiLine)
                });
            }
            steps.push(compare(CompareChartMode::Radar));
            // Mutual exclusion & Radar resize: Export drawer -> Hardware Diff drawer
            steps.push(SmokeStep {
                drawer: Some(RightDrawer::ReportExport),
                ..compare(CompareChartMode::Radar)
            });
            steps.push(SmokeStep {
                drawer: Some(RightDrawer::HardwareDiff),
                diff_pair: Some(("sample-01", "sample-03")),
                ..compare(CompareChartMode::Radar)
            });
            steps.push(compare(CompareChartMode::Scatter));
            steps.push(SmokeStep {
                x_axis: ScatterXAxis::PeakTempC,
                drawer: Some(RightDrawer::HardwareDiff),
                diff_pair: Some(("sample-01", "sample-03")),
                ..compare(CompareChartMode::Scatter)
            });
            steps.push(SmokeStep {
                tab: ActiveTab::Batches,
                drawer: Some(RightDrawer::HardwareDiff),
                diff_pair: Some(("sample-01", "sample-03")),
                diff_only_changed: true,
                ..base.clone()
            });
            steps.push(SmokeStep {
                tab: ActiveTab::Batches,
                drawer: Some(RightDrawer::HardwareDiff),
                diff_pair: Some(("sample-02", "sample-03")),
                ..base.clone()
            });
            steps.push(SmokeStep {
                tab: ActiveTab::Settings,
                ..base.clone()
            });
        }
    }
    steps
}

pub fn apply_theme_preference(pref: ThemePreference, window: &mut Window, cx: &mut App) {
    let mode = match pref {
        ThemePreference::System => ThemeMode::from(window.appearance()),
        ThemePreference::Dark => ThemeMode::Dark,
        ThemePreference::Light => ThemeMode::Light,
    };
    Theme::change(mode, Some(window), cx);
}

#[cfg(test)]
mod tests {
    // Explicit imports: a glob of `super::*` would pull GPUI's `test` macro over `#[test]`.
    use super::{
        ActiveTab, CompareChartMode, FOOTER_NAV_ITEM, Lang, Notice, PRIMARY_NAV_ITEMS,
        ReportFormat, ReportOptions, RightDrawer, SmokeStep, ThemePreference,
        build_smoke_walkthrough_steps, spawn_report_export_thread,
    };

    #[test]
    fn sidebar_places_core_tabs_at_top_and_settings_in_footer() {
        let primary_tabs: Vec<ActiveTab> = PRIMARY_NAV_ITEMS.iter().map(|(_, _, t)| *t).collect();
        assert_eq!(
            primary_tabs,
            vec![ActiveTab::Run, ActiveTab::Compare, ActiveTab::Batches]
        );
        assert_eq!(FOOTER_NAV_ITEM.2, ActiveTab::Settings);
        assert!(!primary_tabs.contains(&ActiveTab::Settings));

        let mut ids: Vec<&str> = PRIMARY_NAV_ITEMS.iter().map(|(id, _, _)| *id).collect();
        ids.push(FOOTER_NAV_ITEM.0);
        let unique: std::collections::HashSet<&str> = ids.iter().copied().collect();
        assert_eq!(unique.len(), 4);
    }

    #[test]
    fn smoke_walkthrough_covers_both_languages_themes_pages_and_charts() {
        let steps = build_smoke_walkthrough_steps();
        for lang in [Lang::Zh, Lang::En] {
            for theme in [ThemePreference::Dark, ThemePreference::Light] {
                let subset: Vec<&SmokeStep> = steps
                    .iter()
                    .filter(|s| s.lang == lang && s.theme == theme)
                    .collect();
                for tab in [
                    ActiveTab::Run,
                    ActiveTab::Compare,
                    ActiveTab::Batches,
                    ActiveTab::Settings,
                ] {
                    assert!(subset.iter().any(|s| s.tab == tab), "{tab:?} missing");
                }
                for mode in [
                    CompareChartMode::GroupedBar,
                    CompareChartMode::MultiLine,
                    CompareChartMode::Radar,
                    CompareChartMode::Scatter,
                ] {
                    assert!(
                        subset
                            .iter()
                            .any(|s| s.tab == ActiveTab::Compare && s.mode == mode)
                    );
                }
                assert!(
                    subset.iter().any(|s| {
                        s.tab == ActiveTab::Run && s.drawer == Some(RightDrawer::PresetEditor)
                    }),
                    "Run preset editor drawer must be exercised"
                );
                assert!(
                    subset.iter().any(|s| {
                        s.tab == ActiveTab::Compare && s.drawer == Some(RightDrawer::ReportExport)
                    }),
                    "Compare report export drawer must be exercised"
                );
                assert!(
                    subset.iter().any(|s| {
                        s.mode == CompareChartMode::Radar
                            && s.drawer == Some(RightDrawer::ReportExport)
                    }),
                    "radar must be exercised with the export drawer open"
                );
                assert!(
                    subset.iter().any(|s| {
                        s.mode == CompareChartMode::Radar
                            && s.drawer == Some(RightDrawer::HardwareDiff)
                    }),
                    "radar must be exercised with the hardware diff drawer open"
                );
                let bases: std::collections::HashSet<_> = subset
                    .iter()
                    .filter(|s| s.tab == ActiveTab::Compare)
                    .filter_map(|s| s.baseline)
                    .collect();
                assert!(bases.len() >= 2, "baseline switching must be exercised");
            }
        }
    }

    #[test]
    fn background_export_thread_writes_full_bundle_with_pngs_and_zero_tmp_files() {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let dir = std::env::temp_dir().join(format!(
            "caliper-desktop-export-bundle-{}-{nanos}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);

        let batches = caliper_view_logic::sample_tuning_batches();
        let report = caliper_core::compare_batches(&batches, &batches[0].id).expect("report");
        let streams = caliper_view_logic::sample_telemetry_streams();
        let opts = ReportOptions {
            lang: Lang::Zh,
            theme: caliper_view_logic::ReportTheme::Dark,
            ..Default::default()
        };

        let summary = spawn_report_export_thread(
            dir.clone(),
            batches,
            report,
            streams,
            opts,
            ReportFormat::Bundle,
        )
        .expect("bundle export");
        assert!(summary.output_path.is_dir());
        assert_eq!(summary.open_dir, summary.output_path);
        assert!(summary.output_path.join("report.md").exists());
        assert!(summary.output_path.join("report.html").exists());
        assert!(summary.output_path.join("summary.csv").exists());
        assert!(
            summary
                .output_path
                .join("charts")
                .join("grouped_bar.svg")
                .exists()
        );
        assert!(
            summary
                .output_path
                .join("charts")
                .join("grouped_bar.png")
                .exists()
        );
        assert!(summary.file_count >= 5);

        fn check_no_tmp(root: &std::path::Path) {
            for entry in std::fs::read_dir(root).unwrap().flatten() {
                let p = entry.path();
                if p.is_dir() {
                    check_no_tmp(&p);
                } else {
                    let name = p.file_name().and_then(|s| s.to_str()).unwrap_or_default();
                    assert!(!name.contains(".tmp"), "leftover tmp file: {name}");
                }
            }
        }
        check_no_tmp(&summary.output_path);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn notices_render_in_the_active_language() {
        let n = Notice::success("Deleted “{0}”.", vec!["Stock".into()]);
        assert_eq!(n.render(Lang::En), "Deleted “Stock”.");
        assert_eq!(n.render(Lang::Zh), "已删除“Stock”。");
    }
}
