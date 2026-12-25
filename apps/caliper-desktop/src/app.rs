use crate::charts::live_stream::{LiveStreamFrame, LiveStreamSeries, LiveStreamView};
use crate::charts::views::{
    LiveLegendEntry, LiveProgressState, LiveProgressView, LiveTileSnapshot, LiveTilesState,
    LiveTilesView, PlotSlot, PlotSlotKey, PlotSlotView,
};
use crate::components;
use crate::pages;
use crate::runner::{RunEvent, RunRequest, RunTarget, spawn_scenario_run};
use crate::ui::{Lang, t, tf};
use caliper_core::{
    AppConfig, BatchStore, BenchmarkBatch, ComparisonReport, CustomPreset, DEFAULT_STRESS_MINUTES,
    DataDirSource, HardwareFingerprint, LanguagePreference, PresetStore, RunStrategy, ScenarioId,
    ScenarioWorkloadWeight, StressIntensity, StressTarget, TelemetrySample, ThemePreference,
    compare_batches, count_batch_files, import_legacy_batches, legacy_data_dir, load_app_config,
    resolve_data_dir, save_app_config,
};
use caliper_telemetry::{
    ARGUS_HIST_SOURCE, CorrelateOptions, ElevationError, PAWNIO_DOWNLOAD_URL, PawnIoStatus,
    batch_time_window_utc, build_relaunch_args, capture_foreground_hwnd,
    collect_hardware_fingerprint, correlate_batch_telemetry, default_argus_history_dir,
    find_argus_hist_files_for_window, is_process_elevated, merge_telemetry_streams,
    open_external_url, parse_argus_hist_file, probe_pawnio_status,
    relaunch_as_administrator_with_hwnd,
};
use caliper_view_logic::layout::CARD_PADDING_X;
use caliper_view_logic::{
    CompactComparisonModel, CompareMetric, DashboardState, EfficiencyScatterModel,
    ExportThemePreference, ExportWriteSummary, GroupedBarChartModel, LIVE_STREAM_GAP_MS,
    LiveTelemetryBuffer, MultiBatchLineChartModel, PresetFormInput, PresetValidationError,
    RadarAxis, RadarAxisLeader, RadarChartModel, ReportFormat, ReportInput, ReportOptions,
    ScatterXAxis, SensorComponent, TITLE_BAR_HEIGHT, TelemetryDimension, ThermalComparisonModel,
    TimedTelemetrySample, TrendKind, WorkloadOption, batch_scenario_key, build_capability_radar,
    build_compact_comparison, build_comparison_trend_chart, build_dense_series_grid,
    build_efficiency_scatter, build_live_dimension_chart, build_series_line_chart,
    build_stable_grouped_bar_chart, build_telemetry_timeline_chart_preparsed,
    build_thermal_comparison_preparsed, collect_unique_tags, compute_dashboard_progress,
    compute_plot_height, compute_radar_layout, current_export_timestamp_utc, default_export_target,
    describe_run_strategy, describe_stress_run_with_intensity, equalize_preset_weights,
    export_format, export_markdown, format_tags, list_curve_workloads, list_scatter_workloads,
    live_buffer_from_stream, live_readings, metric_available_preparsed, normalize_optional_setting,
    page_content_width, parse_cooldown_ms, parse_rounds_input, parse_stress_minutes_input,
    parse_tags, pick_quick_compare_baseline, preparse_telemetry_stream, resolve_batch_label,
    sample_telemetry_streams, sample_tuning_batches, scenario_title, smooth_stream_points,
    step_editable_weight, summarize_radar_leaders, template_from_builtin_scenario, tr, trf_owned,
    unique_clone_preset_name, validate_and_build_preset, weights_to_editable_points,
    write_report_bundle_atomic,
};
use caliper_workloads::{RunConfig, StressProgress};
use gpui_kit::component::input::InputState;
use gpui_kit::component::label::Label;
use gpui_kit::component::scroll::ScrollableElement;
use gpui_kit::component::{Icon, IconName, TitleBar, *};
use gpui_kit::*;
use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

pub const MIN_COMPARE_BATCHES: usize = 2;
pub const MAX_COMPARE_BATCHES: usize = 6;
const DEFAULT_COMPARE_COUNT: usize = 4;
const MAX_CACHED_TELEMETRY_BATCHES: usize = 12;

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
    pub no_auto_elevate: bool,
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

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum RunModeChoice {
    Quick,
    Standard,
    Rounds,
    Stress,
}

impl RunModeChoice {
    pub const ALL: [Self; 4] = [Self::Quick, Self::Standard, Self::Rounds, Self::Stress];

    pub fn label(self, lang: Lang) -> &'static str {
        match self {
            Self::Quick => t(lang, "Quick pass"),
            Self::Standard => t(lang, "Standard"),
            Self::Rounds => t(lang, "Custom rounds"),
            Self::Stress => t(lang, "Stress test"),
        }
    }
}

/// Quick round shortcuts offered next to the custom rounds input.
pub const ROUNDS_PRESETS: [u32; 3] = [3, 5, 10];

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum CompareChartMode {
    CompactTable,
    Trend,
    Thermals,
    MultiLine,
    Radar,
    Scatter,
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
        trf_owned(lang, self.key, &self.args)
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
    curve_workload: Option<&'static str>,
    x_axis: ScatterXAxis,
    drawer: Option<RightDrawer>,
    diff_pair: Option<(&'static str, &'static str)>,
    diff_only_changed: bool,
    baseline: Option<&'static str>,
    /// Run tab shows the live dashboard (fed with a recorded sample stream).
    dashboard: SmokeDashboard,
    /// Whether the Run tab lists presets or shows the empty template state.
    presets: SmokePresets,
    /// Preset editor shows the template chooser step instead of the form.
    template_step: bool,
    thermal_dimension: TelemetryDimension,
    thermal_component: SensorComponent,
    compare_metric: CompareMetric,
    trend_kind: TrendKind,
    run_mode: RunModeChoice,
    stress_target: StressTarget,
    stress_intensity: StressIntensity,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum SmokeDashboard {
    Off,
    Running,
    Finished,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum SmokePresets {
    Listed,
    Empty,
}

/// Cached telemetry stream with pre-parsed timestamps and LRU tracking to bound memory use.
pub struct CachedTelemetryStream {
    pub raw: Vec<TelemetrySample>,
    pub timed: Arc<[TimedTelemetrySample]>,
    last_used_seq: u64,
}

#[derive(Clone, PartialEq, Eq)]
struct CompareCacheKey {
    batches_rev: u64,
    using_sample: bool,
    selected_ids: Vec<String>,
    baseline_id: Option<String>,
    mode: CompareChartMode,
    compare_metric: CompareMetric,
    trend_kind: TrendKind,
    curve_workload: Option<String>,
    scatter_workload: Option<String>,
    thermal_dimension: TelemetryDimension,
    thermal_component: SensorComponent,
    lang: Lang,
}

/// Precomputed dense `[series_idx][tick_idx]` value grid shared via `Arc`.
pub type DenseSeriesGrid = Arc<[Vec<Option<f64>>]>;
/// Cached multi-series line chart model paired with its O(1) dense value grid.
pub type CachedLineChart = (Arc<MultiBatchLineChartModel>, DenseSeriesGrid);

/// Revision-cached Compare view models shared via `Arc` so mouse-move hover frames never re-run
/// `compare_batches`, batch cloning, or RFC-3339 telemetry timestamp parsing.
pub struct CompareViewCache {
    key: CompareCacheKey,
    pub rev: u64,
    pub selected: Arc<[BenchmarkBatch]>,
    pub baseline_id: String,
    pub report: Option<Arc<ComparisonReport>>,
    pub grouped_bar: Option<Arc<GroupedBarChartModel>>,
    pub compact_table: Option<Arc<CompactComparisonModel>>,
    pub trend: Option<CachedLineChart>,
    pub thermal_comparison: Option<Arc<ThermalComparisonModel>>,
    pub thermal_component_available: Vec<bool>,
    pub thermal_timeline: Option<CachedLineChart>,
    pub curve_workloads: Vec<WorkloadOption>,
    pub active_curve_workload: Option<String>,
    pub multi_line: Option<CachedLineChart>,
    pub radar: Option<(Arc<RadarChartModel>, Vec<RadarAxisLeader>)>,
    pub scatter_workloads: Vec<WorkloadOption>,
    pub active_scatter_workload: Option<String>,
    pub scatter: Option<Arc<EfficiencyScatterModel>>,
}

#[derive(Clone, PartialEq, Eq)]
struct LiveChartCacheKey {
    live_rev: u64,
    dimension: TelemetryDimension,
    lang: Lang,
}

struct LiveChartCache {
    key: LiveChartCacheKey,
    rev: u64,
    model: Option<Arc<MultiBatchLineChartModel>>,
    dense_ys: Option<DenseSeriesGrid>,
}

pub struct CaliperApp {
    pub active_tab: ActiveTab,
    pub lang: Lang,
    pub data_dir: PathBuf,
    pub data_dir_source: DataDirSource,
    launch_data_dir: Option<PathBuf>,
    pub is_elevated: bool,
    pub pawnio_status: PawnIoStatus,
    pub elevation_busy: bool,
    pub elevation_notice: Option<Notice>,
    _elevation_task: Option<Task<()>>,
    _pawnio_probe_task: Option<Task<()>>,
    pub legacy_dir: Option<PathBuf>,
    pub legacy_batch_count: usize,
    pub config: AppConfig,
    pub hardware: HardwareFingerprint,
    pub hardware_ready: bool,
    pub persisted_batches: Vec<BenchmarkBatch>,
    batches_rev: u64,
    pub viewport_w: f32,
    pub viewport_h: f32,
    sample_batches: Vec<BenchmarkBatch>,
    sample_telemetry_cache: BTreeMap<String, Vec<TelemetrySample>>,
    sample_timed_telemetry_cache: BTreeMap<String, Arc<[TimedTelemetrySample]>>,
    telemetry_stream_cache: HashMap<String, CachedTelemetryStream>,
    telemetry_lru_seq: u64,
    pub selected_compare_ids: Vec<String>,
    pub baseline_batch_id: Option<String>,
    pub force_sample_preview: bool,
    pub compare_chart_mode: CompareChartMode,
    pub compare_metric: CompareMetric,
    pub trend_kind: TrendKind,
    pub selected_curve_workload: Option<String>,
    pub selected_scatter_workload: Option<String>,
    pub scatter_x_axis: ScatterXAxis,
    pub thermal_dimension: TelemetryDimension,
    pub thermal_component: SensorComponent,
    compare_cache: Option<CompareViewCache>,
    compare_cache_rev: u64,
    pub compare_plot_view: Entity<PlotSlotView>,
    pub live_plot_view: Entity<PlotSlotView>,
    pub live_stream_view: Entity<LiveStreamView>,
    pub live_tiles_view: Entity<LiveTilesView>,
    pub live_progress_view: Entity<LiveProgressView>,
    live_buffer_rev: u64,
    /// Inputs used to build the last pushed `LiveTilesView` state; skips rebuilding all four
    /// dimension tiles, sparklines, and legend when only the elapsed clock changed.
    live_tiles_sync_key: Option<(u64, Lang, bool, TelemetryDimension)>,
    /// Inputs used to build the last pushed `LiveStreamView` frame; skips extracting and
    /// smoothing the recent ring on re-renders that did not land a new sample.
    live_stream_sync_key: Option<(u64, Lang, bool, TelemetryDimension)>,
    live_chart_cache: Option<LiveChartCache>,
    live_chart_rev: u64,

    pub custom_presets: Vec<CustomPreset>,
    pub selected_preset_id: Option<String>,
    pub label_input: Entity<InputState>,
    pub tags_input: Entity<InputState>,
    pub notes_input: Entity<InputState>,
    pub run_mode: RunModeChoice,
    pub stress_target: StressTarget,
    pub stress_intensity: StressIntensity,
    pub rounds_input: Entity<InputState>,
    pub stress_minutes_input: Entity<InputState>,
    pub run_mode_error: Option<&'static str>,
    pub run_enable_telemetry: bool,
    pub is_running: bool,
    pub run_completed: bool,
    pub run_step: usize,
    pub run_total: usize,
    pub run_pass: u32,
    pub run_elapsed_ms: u64,
    pub run_current_workload: Option<String>,
    pub run_strategy: RunStrategy,
    pub active_stress_target: Option<StressTarget>,
    pub active_stress_intensity: Option<StressIntensity>,
    pub stress_status: Option<StressProgress>,
    pub run_title: String,
    pub run_telemetry_active: bool,
    pub dashboard_open: bool,
    pub dashboard_dimension: TelemetryDimension,
    pub live_buffer: LiveTelemetryBuffer,
    pub stop_requested: bool,
    run_started_at: Option<Instant>,
    /// Burn clock origin for dedicated stress runs (anchored when `StressStatus` first reports
    /// active burn elapsed time, so setup/preflight overhead never causes progress/time to jump).
    stress_burn_started_at: Option<Instant>,
    run_cancel: Option<Arc<AtomicBool>>,
    pub last_completed_batch: Option<BenchmarkBatch>,
    pub run_notices: Vec<Notice>,
    active_run_task: Option<Task<()>>,
    _run_ticker: Option<Task<()>>,

    pub preset_editing_id: Option<String>,
    pub preset_template_step: bool,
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
    pub batch_filter_scenario_key: Option<String>,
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
        let launch_data_dir = launch.data_dir.clone();
        let is_elevated = is_process_elevated();
        let resolution = resolve_data_dir(launch.data_dir);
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
        let sample_timed_telemetry_cache: BTreeMap<String, Arc<[TimedTelemetrySample]>> =
            sample_telemetry_cache
                .iter()
                .map(|(k, v)| (k.clone(), Arc::from(preparse_telemetry_stream(v))))
                .collect();
        let compare_plot_view = cx.new(|_| PlotSlotView::new());
        let live_plot_view = cx.new(|_| PlotSlotView::new());
        let live_stream_view = cx.new(|_| LiveStreamView::new());
        let weak_for_tiles = cx.entity().downgrade();
        let live_tiles_view = cx.new(move |_| LiveTilesView::new(weak_for_tiles));
        let live_progress_view = cx.new(|_| LiveProgressView::new());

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
        let rounds_input = input(window, cx, "5", Some("5".to_string()));
        let default_stress = DEFAULT_STRESS_MINUTES.to_string();
        let stress_minutes_input = input(window, cx, &default_stress, Some(default_stress.clone()));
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
            let (detected, pawnio) = cx
                .background_executor()
                .spawn(async move { (collect_hardware_fingerprint(), probe_pawnio_status()) })
                .await;
            let _ = this.update(cx, |app, cx| {
                app.hardware = detected;
                app.hardware_ready = true;
                app.pawnio_status = pawnio;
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

        let selected_preset_id = custom_presets.first().map(|p| p.id.clone());
        let run_mode = if config.quick_mode {
            RunModeChoice::Quick
        } else {
            RunModeChoice::Standard
        };

        let mut app = Self {
            active_tab: ActiveTab::Run,
            lang,
            data_dir,
            data_dir_source: resolution.source,
            launch_data_dir,
            is_elevated,
            pawnio_status: PawnIoStatus::NotInstalled,
            elevation_busy: false,
            elevation_notice: None,
            _elevation_task: None,
            _pawnio_probe_task: None,
            legacy_dir,
            legacy_batch_count,
            run_mode,
            run_enable_telemetry: config.enable_telemetry,
            config,
            hardware,
            hardware_ready: false,
            persisted_batches,
            batches_rev: 1,
            viewport_w: 1280.0,
            viewport_h: 800.0,
            sample_batches,
            sample_telemetry_cache,
            sample_timed_telemetry_cache,
            telemetry_stream_cache: HashMap::new(),
            telemetry_lru_seq: 0,
            selected_compare_ids: Vec::new(),
            baseline_batch_id: None,
            force_sample_preview: false,
            compare_chart_mode: CompareChartMode::CompactTable,
            compare_metric: CompareMetric::Result,
            trend_kind: TrendKind::Scores,
            selected_curve_workload: None,
            selected_scatter_workload: None,
            scatter_x_axis: ScatterXAxis::AvgPowerW,
            thermal_dimension: TelemetryDimension::Temperature,
            thermal_component: SensorComponent::Cpu,
            compare_cache: None,
            compare_cache_rev: 0,
            compare_plot_view,
            live_plot_view,
            live_stream_view,
            live_tiles_view,
            live_progress_view,
            live_buffer_rev: 0,
            live_tiles_sync_key: None,
            live_stream_sync_key: None,
            live_chart_cache: None,
            live_chart_rev: 0,
            custom_presets,
            selected_preset_id,
            label_input,
            tags_input,
            notes_input,
            stress_target: StressTarget::Cpu,
            stress_intensity: StressIntensity::Standard,
            rounds_input,
            stress_minutes_input,
            run_mode_error: None,
            is_running: false,
            run_completed: false,
            run_step: 0,
            run_total: 0,
            run_pass: 0,
            run_elapsed_ms: 0,
            run_current_workload: None,
            run_strategy: RunStrategy::Standard,
            active_stress_target: None,
            active_stress_intensity: None,
            stress_status: None,
            run_title: String::new(),
            run_telemetry_active: false,
            dashboard_open: false,
            dashboard_dimension: TelemetryDimension::Temperature,
            live_buffer: LiveTelemetryBuffer::new(),
            stop_requested: false,
            run_started_at: None,
            stress_burn_started_at: None,
            run_cancel: None,
            last_completed_batch: None,
            run_notices: Vec::new(),
            active_run_task: None,
            _run_ticker: None,
            preset_editing_id: None,
            preset_template_step: false,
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
            batch_filter_scenario_key: None,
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

    /// Returns the selected batches, their comparison report, and the sample-data flag from the
    /// revision cache when it is still current. Drawers render on every app notification, so this
    /// avoids re-cloning batches and re-running `compare_batches` on each frame; falls back to a
    /// fresh computation when no cache exists yet.
    pub fn cached_compare_report(
        &self,
    ) -> Option<(Arc<[BenchmarkBatch]>, Arc<ComparisonReport>, bool)> {
        let (_, using_sample) = self.compare_pool();
        if let Some(cache) = self.compare_cache.as_ref()
            && let Some(report) = cache.report.as_ref()
            && self.compare_cache_inputs_match(&cache.key, using_sample)
        {
            return Some((
                Arc::clone(&cache.selected),
                Arc::clone(report),
                using_sample,
            ));
        }
        let (selected, using_sample) = self.selected_compare_batches();
        let base_id = self.active_baseline_id(&selected)?;
        let report = compare_batches(&selected, base_id)?;
        Some((Arc::from(selected), Arc::new(report), using_sample))
    }

    /// `true` when at least one selected batch has cached telemetry stream data. Checks the cached
    /// slices in place (no per-render telemetry cloning).
    pub fn has_exportable_telemetry(
        &self,
        selected: &[BenchmarkBatch],
        using_sample: bool,
    ) -> bool {
        if using_sample {
            selected.iter().any(|b| {
                self.sample_telemetry_cache
                    .get(&b.id)
                    .is_some_and(|s| !s.is_empty())
            })
        } else {
            selected.iter().any(|b| {
                self.telemetry_stream_cache
                    .get(&b.id)
                    .is_some_and(|entry| !entry.raw.is_empty())
            })
        }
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
                        .map(|entry| entry.raw.as_slice())
                        .unwrap_or(&[])
                };
                (batch, slice)
            })
            .collect()
    }

    /// Returns cached pre-parsed telemetry streams (zero RFC-3339 parsing on render/hover).
    fn cached_timed_telemetry_streams<'a>(
        &'a self,
        selected: &'a [BenchmarkBatch],
        using_sample: bool,
    ) -> Vec<(&'a BenchmarkBatch, &'a [TimedTelemetrySample])> {
        selected
            .iter()
            .map(|batch| {
                let slice: &[TimedTelemetrySample] = if using_sample {
                    self.sample_timed_telemetry_cache
                        .get(&batch.id)
                        .map(|a| a.as_ref())
                        .unwrap_or(&[])
                } else {
                    self.telemetry_stream_cache
                        .get(&batch.id)
                        .map(|entry| entry.timed.as_ref())
                        .unwrap_or(&[])
                };
                (batch, slice)
            })
            .collect()
    }

    pub fn compare_cache(&self) -> Option<&CompareViewCache> {
        self.compare_cache.as_ref()
    }

    pub fn cached_live_chart_model(&self) -> Option<&Arc<MultiBatchLineChartModel>> {
        self.live_chart_cache.as_ref()?.model.as_ref()
    }

    /// `true` when the active live dashboard dimension has at least one sensor channel with data.
    pub fn live_dimension_has_data(&self) -> bool {
        self.dashboard_dimension
            .metrics()
            .iter()
            .any(|&m| self.live_buffer.has_metric(m))
    }

    fn bump_batches_rev(&mut self) {
        self.batches_rev = self.batches_rev.wrapping_add(1).max(1);
    }

    fn insert_telemetry_cache_entry(&mut self, id: String, raw: Vec<TelemetrySample>) {
        self.telemetry_lru_seq = self.telemetry_lru_seq.wrapping_add(1);
        let seq = self.telemetry_lru_seq;
        let timed = Arc::from(preparse_telemetry_stream(&raw));
        self.telemetry_stream_cache.insert(
            id,
            CachedTelemetryStream {
                raw,
                timed,
                last_used_seq: seq,
            },
        );
        self.evict_telemetry_cache_lru();
    }

    fn evict_telemetry_cache_lru(&mut self) {
        while self.telemetry_stream_cache.len() > MAX_CACHED_TELEMETRY_BATCHES {
            let victim = self
                .telemetry_stream_cache
                .iter()
                .filter(|(id, _)| !self.selected_compare_ids.iter().any(|s| s == *id))
                .min_by_key(|(_, entry)| entry.last_used_seq)
                .map(|(id, _)| id.clone());
            let Some(victim_id) = victim else {
                break;
            };
            self.telemetry_stream_cache.remove(&victim_id);
        }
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

        if !using_sample && self.selection_needs_telemetry() {
            let ids = self.selected_compare_ids.clone();
            self.ensure_telemetry_cached_for(&ids);
        }
    }

    /// Telemetry streams are only consumed by the Thermals compare view and report exports;
    /// all other compare modes render from recorded results alone. Deferring the disk load avoids
    /// blocking startup and chip toggles on parsing multi-thousand-sample stream files.
    fn selection_needs_telemetry(&self) -> bool {
        self.compare_chart_mode == CompareChartMode::Thermals
            || self.active_drawer == Some(RightDrawer::ReportExport)
    }

    fn ensure_telemetry_cached_for(&mut self, batch_ids: &[String]) {
        let mut missing = Vec::new();
        for id in batch_ids {
            if let Some(entry) = self.telemetry_stream_cache.get_mut(id) {
                self.telemetry_lru_seq = self.telemetry_lru_seq.wrapping_add(1);
                entry.last_used_seq = self.telemetry_lru_seq;
            } else {
                missing.push(id.clone());
            }
        }
        if missing.is_empty() {
            return;
        }
        let Ok(store) = BatchStore::open(&self.data_dir) else {
            return;
        };
        for id in missing {
            let samples = store.load_telemetry_stream(&id).unwrap_or_default();
            self.insert_telemetry_cache_entry(id, samples);
        }
    }

    /// Returns `true` when the cached Compare view still matches every input without allocating
    /// (the stored key is only built when a rebuild is actually required).
    fn compare_cache_inputs_match(&self, key: &CompareCacheKey, using_sample: bool) -> bool {
        key.batches_rev == self.batches_rev
            && key.using_sample == using_sample
            && key.selected_ids == self.selected_compare_ids
            && key.baseline_id == self.baseline_batch_id
            && key.mode == self.compare_chart_mode
            && key.compare_metric == self.compare_metric
            && key.trend_kind == self.trend_kind
            && key.curve_workload == self.selected_curve_workload
            && key.scatter_workload == self.selected_scatter_workload
            && key.thermal_dimension == self.thermal_dimension
            && key.thermal_component == self.thermal_component
            && key.lang == self.lang
    }

    /// Rebuilds the revision-keyed [`CompareViewCache`] only when inputs changed, eliminating
    /// per-frame batch cloning, `compare_batches`, and timestamp parsing during chart hovers.
    fn ensure_compare_cache(&mut self) {
        let (_, using_sample) = self.compare_pool();
        if self
            .compare_cache
            .as_ref()
            .is_some_and(|c| self.compare_cache_inputs_match(&c.key, using_sample))
        {
            return;
        }
        let key = CompareCacheKey {
            batches_rev: self.batches_rev,
            using_sample,
            selected_ids: self.selected_compare_ids.clone(),
            baseline_id: self.baseline_batch_id.clone(),
            mode: self.compare_chart_mode,
            compare_metric: self.compare_metric,
            trend_kind: self.trend_kind,
            curve_workload: self.selected_curve_workload.clone(),
            scatter_workload: self.selected_scatter_workload.clone(),
            thermal_dimension: self.thermal_dimension,
            thermal_component: self.thermal_component,
            lang: self.lang,
        };

        let (selected_vec, using_sample) = self.selected_compare_batches();
        let baseline_id = self
            .active_baseline_id(&selected_vec)
            .unwrap_or_default()
            .to_string();
        let report = if !baseline_id.is_empty() {
            compare_batches(&selected_vec, &baseline_id).map(Arc::new)
        } else {
            None
        };

        let mut grouped_bar = None;
        let mut compact_table = None;
        let mut trend = None;
        let mut thermal_comparison = None;
        let mut thermal_component_available = Vec::new();
        let mut thermal_timeline = None;
        let mut curve_workloads = Vec::new();
        let mut active_curve_workload = None;
        let mut multi_line = None;
        let mut radar = None;
        let mut scatter_workloads = Vec::new();
        let mut active_scatter_workload = None;
        let mut scatter = None;

        if let Some(ref rep) = report {
            match self.compare_chart_mode {
                CompareChartMode::CompactTable => {
                    let grouped = build_stable_grouped_bar_chart(rep, &selected_vec);
                    let compact = build_compact_comparison(
                        self.lang,
                        &grouped,
                        rep,
                        &selected_vec,
                        self.compare_metric,
                    );
                    grouped_bar = Some(Arc::new(grouped));
                    compact_table = Some(Arc::new(compact));
                }
                CompareChartMode::Trend => {
                    trend = build_comparison_trend_chart(
                        self.lang,
                        rep,
                        &selected_vec,
                        self.trend_kind,
                    )
                    .map(|m| {
                        let dense = Arc::from(build_dense_series_grid(&m));
                        (Arc::new(m), dense)
                    });
                }
                CompareChartMode::Thermals => {
                    let timed_streams =
                        self.cached_timed_telemetry_streams(&selected_vec, using_sample);
                    thermal_comparison = Some(Arc::new(build_thermal_comparison_preparsed(
                        &timed_streams,
                        &baseline_id,
                    )));
                    let dim = self.thermal_dimension;
                    let metrics = dim.metrics();
                    let active_metric =
                        dim.metric_for(self.thermal_component).unwrap_or(metrics[0]);
                    thermal_component_available = metrics
                        .iter()
                        .map(|&m| metric_available_preparsed(&timed_streams, None, m))
                        .collect();
                    thermal_timeline = build_telemetry_timeline_chart_preparsed(
                        &timed_streams,
                        None,
                        active_metric,
                    )
                    .map(|m| {
                        let dense = Arc::from(build_dense_series_grid(&m));
                        (Arc::new(m), dense)
                    });
                }
                CompareChartMode::MultiLine => {
                    curve_workloads = list_curve_workloads(&selected_vec);
                    active_curve_workload = self
                        .selected_curve_workload
                        .as_ref()
                        .filter(|wid| curve_workloads.iter().any(|w| &w.workload_id == *wid))
                        .cloned()
                        .or_else(|| curve_workloads.first().map(|w| w.workload_id.clone()));
                    multi_line = active_curve_workload
                        .as_deref()
                        .and_then(|wid| build_series_line_chart(&selected_vec, wid))
                        .map(|m| {
                            let dense = Arc::from(build_dense_series_grid(&m));
                            (Arc::new(m), dense)
                        });
                }
                CompareChartMode::Radar => {
                    let model = build_capability_radar(rep);
                    let leaders = summarize_radar_leaders(&model);
                    radar = Some((Arc::new(model), leaders));
                }
                CompareChartMode::Scatter => {
                    scatter_workloads = list_scatter_workloads(&selected_vec);
                    active_scatter_workload = self
                        .selected_scatter_workload
                        .as_ref()
                        .filter(|wid| scatter_workloads.iter().any(|w| &w.workload_id == *wid))
                        .cloned()
                        .or_else(|| scatter_workloads.first().map(|w| w.workload_id.clone()));
                    scatter = active_scatter_workload
                        .as_deref()
                        .and_then(|wid| build_efficiency_scatter(&selected_vec, wid))
                        .map(Arc::new);
                }
            }
        }

        self.compare_cache_rev = self.compare_cache_rev.wrapping_add(1).max(1);
        self.compare_cache = Some(CompareViewCache {
            key,
            rev: self.compare_cache_rev,
            selected: Arc::from(selected_vec),
            baseline_id,
            report,
            grouped_bar,
            compact_table,
            trend,
            thermal_comparison,
            thermal_component_available,
            thermal_timeline,
            curve_workloads,
            active_curve_workload,
            multi_line,
            radar,
            scatter_workloads,
            active_scatter_workload,
            scatter,
        });
    }

    /// Synchronizes the isolated `.cached(...)` [`PlotSlotView`] for the Compare tab.
    fn sync_compare_plot_view(&mut self, cx: &mut Context<Self>) {
        let is_dark = cx.theme().mode.is_dark();
        let lang = self.lang;
        let plot_h = compute_plot_height(self.viewport_h);
        let Some(cache) = self.compare_cache.as_ref() else {
            self.compare_plot_view.update(cx, |v, cx| {
                v.set_slot(PlotSlotKey::empty(is_dark), PlotSlot::Empty, cx)
            });
            return;
        };

        let (key, slot) = match self.compare_chart_mode {
            CompareChartMode::Thermals => match cache.thermal_timeline.as_ref() {
                Some((model, dense)) => {
                    let id = format!("thermal-timeline-{}", model.workload_id);
                    let is_pct = model.unit_symbol == "%";
                    let model_arc = if is_pct {
                        let mut clamped = (**model).clone();
                        clamped.y_min = 0.0;
                        clamped.y_max = 100.0;
                        Arc::new(clamped)
                    } else {
                        Arc::clone(model)
                    };
                    let key = PlotSlotKey::multi_line(
                        &id, cache.rev, plot_h, lang, is_dark, true, false, is_pct, false,
                    );
                    let slot = PlotSlot::MultiLine {
                        id: SharedString::from(id),
                        model: model_arc,
                        dense_ys: Arc::clone(dense),
                        baseline_batch_id: Some(cache.baseline_id.clone()),
                        lang,
                        model_rev: cache.rev,
                        height: plot_h,
                        smooth: true,
                        fill_area: false,
                        exact_y_domain: is_pct,
                        live_tail_dot: false,
                    };
                    (key, slot)
                }
                None => (PlotSlotKey::empty(is_dark), PlotSlot::Empty),
            },
            CompareChartMode::MultiLine => match cache.multi_line.as_ref() {
                Some((model, dense)) => {
                    let id = format!("multi-line-{}", model.workload_id);
                    let smooth = model.workload_id.starts_with("cpu.thermal_soak.")
                        || model.workload_id.starts_with("telemetry.");
                    let key = PlotSlotKey::multi_line(
                        &id, cache.rev, plot_h, lang, is_dark, smooth, false, false, false,
                    );
                    let slot = PlotSlot::MultiLine {
                        id: SharedString::from(id),
                        model: Arc::clone(model),
                        dense_ys: Arc::clone(dense),
                        baseline_batch_id: Some(cache.baseline_id.clone()),
                        lang,
                        model_rev: cache.rev,
                        height: plot_h,
                        smooth,
                        fill_area: false,
                        exact_y_domain: false,
                        live_tail_dot: false,
                    };
                    (key, slot)
                }
                None => (PlotSlotKey::empty(is_dark), PlotSlot::Empty),
            },
            CompareChartMode::Scatter => match cache.scatter.as_ref() {
                Some(model)
                    if model
                        .points
                        .iter()
                        .any(|p| self.scatter_x_axis.extract(p).is_some()) =>
                {
                    let id = format!(
                        "efficiency-scatter-{}-{}",
                        model.workload_id,
                        self.scatter_x_axis.unit_symbol()
                    );
                    let key = PlotSlotKey::scatter(
                        &id,
                        cache.rev,
                        self.scatter_x_axis,
                        plot_h,
                        lang,
                        is_dark,
                    );
                    let slot = PlotSlot::Scatter {
                        id: SharedString::from(id),
                        model: Arc::clone(model),
                        x_axis: self.scatter_x_axis,
                        lang,
                        height: plot_h,
                    };
                    (key, slot)
                }
                _ => (PlotSlotKey::empty(is_dark), PlotSlot::Empty),
            },
            CompareChartMode::Radar => match cache.radar.as_ref() {
                Some((radar, _)) if radar.axes.len() >= 3 => {
                    let inner_w = page_content_width(self.viewport_w, self.is_drawer_open())
                        - CARD_PADDING_X * 2.0;
                    let layout = compute_radar_layout(inner_w, self.viewport_h);
                    let key = PlotSlotKey::radar(
                        cache.rev,
                        layout.chart_width,
                        layout.chart_height,
                        layout.outer_radius,
                        lang,
                        is_dark,
                    );
                    let localized_axes: Arc<[RadarAxis]> = radar
                        .axes
                        .iter()
                        .map(|a| RadarAxis {
                            axis_label: tr(lang, &a.axis_label).to_string(),
                            batch_values: a.batch_values.clone(),
                        })
                        .collect();
                    let slot = PlotSlot::Radar {
                        axes: localized_axes,
                        batch_labels: Arc::from(radar.batch_labels.clone()),
                        batch_colors: Arc::from(radar.batch_colors.clone()),
                        outer_radius: layout.outer_radius,
                        width: layout.chart_width,
                        height: layout.chart_height,
                    };
                    (key, slot)
                }
                _ => (PlotSlotKey::empty(is_dark), PlotSlot::Empty),
            },
            CompareChartMode::Trend => match cache.trend.as_ref() {
                Some((model, dense)) => {
                    let id = format!("compare-trend-{}", model.workload_id);
                    let key = PlotSlotKey::multi_line(
                        &id, cache.rev, plot_h, lang, is_dark, false, false, false, false,
                    );
                    let slot = PlotSlot::MultiLine {
                        id: SharedString::from(id),
                        model: Arc::clone(model),
                        dense_ys: Arc::clone(dense),
                        baseline_batch_id: None,
                        lang,
                        model_rev: cache.rev,
                        height: plot_h,
                        smooth: false,
                        fill_area: false,
                        exact_y_domain: false,
                        live_tail_dot: false,
                    };
                    (key, slot)
                }
                None => (PlotSlotKey::empty(is_dark), PlotSlot::Empty),
            },
            CompareChartMode::CompactTable => (PlotSlotKey::empty(is_dark), PlotSlot::Empty),
        };

        self.compare_plot_view
            .update(cx, |v, cx| v.set_slot(key, slot, cx));
    }

    fn ensure_live_chart_cache(&mut self) {
        let key = LiveChartCacheKey {
            live_rev: self.live_buffer_rev,
            dimension: self.dashboard_dimension,
            lang: self.lang,
        };
        if self.live_chart_cache.as_ref().is_some_and(|c| c.key == key) {
            return;
        }
        let built = if self.live_buffer.is_empty() {
            None
        } else {
            build_live_dimension_chart(self.lang, &self.live_buffer, self.dashboard_dimension)
        };
        let (model, dense_ys) = match built {
            Some(m) => {
                let dense = Arc::from(build_dense_series_grid(&m));
                (Some(Arc::new(m)), Some(dense))
            }
            None => (None, None),
        };
        self.live_chart_rev = self.live_chart_rev.wrapping_add(1).max(1);
        self.live_chart_cache = Some(LiveChartCache {
            key,
            rev: self.live_chart_rev,
            model,
            dense_ys,
        });
    }

    fn sync_live_progress_view(&self, cx: &mut Context<Self>) {
        let lang = self.lang;
        let is_dark = cx.theme().mode.is_dark();
        let progress = compute_dashboard_progress(
            lang,
            DashboardState {
                strategy: self.run_strategy,
                workload_id: self.run_current_workload.as_deref(),
                step: self.run_step,
                total: self.run_total,
                pass: self.run_pass,
                elapsed_ms: self.run_elapsed_ms,
                running: self.is_running,
                completed: self.run_completed,
            },
        );
        let strategy_text = if let Some(target) = self.active_stress_target {
            let secs = self
                .run_strategy
                .stress_duration_secs()
                .unwrap_or(DEFAULT_STRESS_MINUTES * 60);
            describe_stress_run_with_intensity(lang, target, self.active_stress_intensity, secs)
        } else {
            let preset_iters = self
                .selected_preset_id
                .as_deref()
                .and_then(|pid| self.custom_presets.iter().find(|p| p.id == pid))
                .map_or(self.config.default_iterations, |p| p.default_iterations);
            describe_run_strategy(lang, self.run_strategy, preset_iters)
        };
        let state = LiveProgressState {
            lang,
            is_dark,
            progress,
            strategy_text,
            stress_status: self.stress_status.clone(),
            run_notices: self.run_notices.clone(),
        };
        self.live_progress_view
            .update(cx, |v, cx| v.set_state(state, cx));
    }

    fn sync_live_tiles_view(&mut self, cx: &mut Context<Self>) {
        if !self.run_telemetry_active {
            return;
        }
        let lang = self.lang;
        let is_dark = cx.theme().mode.is_dark();
        let sync_key = (
            self.live_buffer_rev,
            lang,
            is_dark,
            self.dashboard_dimension,
        );
        if self.live_tiles_sync_key == Some(sync_key) {
            return;
        }
        self.live_tiles_sync_key = Some(sync_key);
        let has_samples = !self.live_buffer.is_empty();
        let tiles = TelemetryDimension::ALL
            .into_iter()
            .map(|dim| {
                let readings = live_readings(&self.live_buffer, dim);
                let sparklines = readings
                    .iter()
                    .filter(|r| r.available())
                    .map(|r| {
                        (
                            self.live_buffer.smoothed_sparkline_values(r.metric, 64),
                            r.metric.component().color_hex(),
                        )
                    })
                    .filter(|(vals, _)| vals.len() >= 2)
                    .collect();
                LiveTileSnapshot {
                    dim,
                    readings,
                    sparklines,
                    y_domain: self.live_buffer.stabilized_domain(dim),
                }
            })
            .collect();
        let active_dim = self.dashboard_dimension;
        let legend = active_dim
            .metrics()
            .iter()
            .filter(|&&m| self.live_buffer.has_metric(m))
            .map(|&m| {
                let comp = m.component();
                LiveLegendEntry {
                    label: tr(lang, comp.label()).to_string(),
                    color_hex: comp.color_hex(),
                    peak: self.live_buffer.peak(m),
                }
            })
            .collect();
        let state = LiveTilesState {
            lang,
            is_dark,
            has_samples,
            active_dim,
            tiles,
            legend,
            unit_symbol: active_dim.unit_symbol().to_string(),
        };
        self.live_tiles_view
            .update(cx, |v, cx| v.set_state(state, cx));
    }

    fn sync_live_stream_view(&mut self, cx: &mut Context<Self>) {
        let is_dark = cx.theme().mode.is_dark();
        if !self.is_running || !self.run_telemetry_active || self.live_buffer.is_empty() {
            self.live_stream_sync_key = None;
            self.live_stream_view.update(cx, |v, cx| v.clear(cx));
            return;
        }
        let dim = self.dashboard_dimension;
        let lang = self.lang;
        let sync_key = (self.live_buffer_rev, lang, is_dark, dim);
        if self.live_stream_sync_key == Some(sync_key) {
            return;
        }
        self.live_stream_sync_key = Some(sync_key);
        let series: Vec<LiveStreamSeries> = dim
            .metrics()
            .iter()
            .filter_map(|&m| {
                let raw = self.live_buffer.recent_series(m);
                if raw.is_empty() {
                    return None;
                }
                let smoothed = smooth_stream_points(&raw, LIVE_STREAM_GAP_MS);
                let comp = m.component();
                Some(LiveStreamSeries {
                    label: tr(lang, comp.label()).to_string(),
                    color_hex: comp.color_hex(),
                    points: Arc::from(smoothed),
                })
            })
            .collect();
        if series.is_empty() {
            self.live_stream_view.update(cx, |v, cx| v.clear(cx));
            return;
        }
        let dim_key = match dim {
            TelemetryDimension::Temperature => 0,
            TelemetryDimension::Power => 1,
            TelemetryDimension::Clock => 2,
            TelemetryDimension::Utilization => 3,
        };
        let frame = LiveStreamFrame {
            rev: self.live_buffer_rev,
            dimension_key: dim_key,
            lang,
            unit_symbol: dim.unit_symbol().to_string(),
            series,
            latest_ms: self.live_buffer.latest_t_ms().unwrap_or(0) as f64,
            target_domain: self.live_buffer.stabilized_domain(dim),
            run_started_at: self.run_started_at,
            live: self.is_running,
            is_dark,
        };
        self.live_stream_view
            .update(cx, |v, cx| v.set_frame(frame, cx));
    }

    fn sync_live_views(&mut self, cx: &mut Context<Self>) {
        self.sync_live_progress_view(cx);
        self.sync_live_tiles_view(cx);
        if self.is_running {
            self.sync_live_stream_view(cx);
            return;
        }
        self.live_stream_view.update(cx, |v, cx| v.clear(cx));
        self.ensure_live_chart_cache();
        let is_dark = cx.theme().mode.is_dark();
        let lang = self.lang;
        let plot_h = pages::run_dashboard::LIVE_PLOT_HEIGHT;
        let (key, slot) = match self.live_chart_cache.as_ref() {
            Some(cache)
                if cache.model.is_some()
                    && cache.dense_ys.is_some()
                    && self.run_telemetry_active =>
            {
                let model = cache.model.as_ref().unwrap();
                let dense = cache.dense_ys.as_ref().unwrap();
                let id = format!("dash-live-plot-{}", model.workload_id);
                let key = PlotSlotKey::multi_line(
                    &id, cache.rev, plot_h, lang, is_dark, true, true, true, false,
                );
                let slot = PlotSlot::MultiLine {
                    id: SharedString::from(id),
                    model: Arc::clone(model),
                    dense_ys: Arc::clone(dense),
                    baseline_batch_id: None,
                    lang,
                    model_rev: cache.rev,
                    height: plot_h,
                    smooth: true,
                    fill_area: true,
                    exact_y_domain: true,
                    live_tail_dot: false,
                };
                (key, slot)
            }
            _ => (PlotSlotKey::empty(is_dark), PlotSlot::Empty),
        };
        self.live_plot_view
            .update(cx, |v, cx| v.set_slot(key, slot, cx));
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
            if !self.compare_pool().1 && self.selection_needs_telemetry() {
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
        if !self.compare_pool().1 && self.selection_needs_telemetry() {
            self.ensure_telemetry_cached_for(&[batch_id]);
        }
        cx.notify();
    }

    pub fn toggle_sample_preview(&mut self, cx: &mut Context<Self>) {
        self.force_sample_preview = !self.force_sample_preview;
        self.selected_compare_ids.clear();
        self.baseline_batch_id = None;
        self.selected_curve_workload = None;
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
        let still_valid = self
            .selected_preset_id
            .as_ref()
            .is_some_and(|pid| self.custom_presets.iter().any(|p| p.id == *pid));
        if !still_valid {
            self.selected_preset_id = self.custom_presets.first().map(|p| p.id.clone());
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
                self.bump_batches_rev();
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
        self.preset_template_step = true;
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
        self.preset_template_step = false;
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
            let base = scenario_title(self.lang, scenario_id);
            let suggested = if self
                .custom_presets
                .iter()
                .any(|p| p.name.eq_ignore_ascii_case(base))
            {
                unique_clone_preset_name(scenario_id, &self.custom_presets, self.lang)
            } else {
                base.to_string()
            };
            self.preset_name_input
                .update(cx, |s, cx| s.set_value(suggested, window, cx));
        }
        self.preset_editor_error = None;
        self.preset_template_step = false;
        cx.notify();
    }

    /// Leaves the template chooser with an empty draft ("blank preset").
    pub fn start_blank_preset(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.preset_draft_workloads.clear();
        self.preset_name_input
            .update(cx, |s, cx| s.set_value("", window, cx));
        self.preset_editor_error = None;
        self.preset_template_step = false;
        cx.notify();
    }

    pub fn back_to_template_step(&mut self, cx: &mut Context<Self>) {
        if self.preset_editing_id.is_none() {
            self.preset_template_step = true;
            cx.notify();
        }
    }

    pub fn select_preset(&mut self, preset_id: String, cx: &mut Context<Self>) {
        if !self.is_running {
            self.selected_preset_id = Some(preset_id);
            self.run_notices.clear();
            cx.notify();
        }
    }

    pub fn set_run_mode(&mut self, mode: RunModeChoice, cx: &mut Context<Self>) {
        if !self.is_running {
            self.run_mode = mode;
            self.run_mode_error = None;
            cx.notify();
        }
    }

    pub fn set_rounds_value(&mut self, rounds: u32, window: &mut Window, cx: &mut Context<Self>) {
        self.rounds_input
            .update(cx, |s, cx| s.set_value(rounds.to_string(), window, cx));
        self.run_mode_error = None;
        cx.notify();
    }

    pub fn set_stress_target(&mut self, target: StressTarget, cx: &mut Context<Self>) {
        if !self.is_running {
            self.stress_target = target;
            self.run_mode_error = None;
            cx.notify();
        }
    }

    pub fn set_stress_intensity(&mut self, intensity: StressIntensity, cx: &mut Context<Self>) {
        if !self.is_running {
            self.stress_intensity = intensity;
            self.run_mode_error = None;
            cx.notify();
        }
    }

    pub fn set_stress_minutes(
        &mut self,
        minutes: u64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.stress_minutes_input
            .update(cx, |s, cx| s.set_value(minutes.to_string(), window, cx));
        self.run_mode_error = None;
        cx.notify();
    }

    pub fn set_compare_chart_mode(&mut self, mode: CompareChartMode, cx: &mut Context<Self>) {
        self.compare_chart_mode = mode;
        if mode == CompareChartMode::Thermals {
            if !self.compare_pool().1 {
                let (selected, _) = self.selected_compare_batches();
                let ids: Vec<String> = selected.into_iter().map(|b| b.id).collect();
                self.ensure_telemetry_cached_for(&ids);
            }
            self.prefer_available_thermal_component();
        }
        cx.notify();
    }

    pub fn set_compare_metric(&mut self, metric: CompareMetric, cx: &mut Context<Self>) {
        if self.compare_metric != metric {
            self.compare_metric = metric;
            cx.notify();
        }
    }

    pub fn set_trend_kind(&mut self, kind: TrendKind, cx: &mut Context<Self>) {
        if self.trend_kind != kind {
            self.trend_kind = kind;
            cx.notify();
        }
    }

    pub fn set_thermal_dimension(&mut self, dimension: TelemetryDimension, cx: &mut Context<Self>) {
        self.thermal_dimension = dimension;
        self.prefer_available_thermal_component();
        cx.notify();
    }

    pub fn set_thermal_component(&mut self, component: SensorComponent, cx: &mut Context<Self>) {
        self.thermal_component = component;
        cx.notify();
    }

    pub fn set_selected_curve_workload(&mut self, workload_id: String, cx: &mut Context<Self>) {
        self.selected_curve_workload = Some(workload_id);
        cx.notify();
    }

    pub fn set_selected_scatter_workload(&mut self, workload_id: String, cx: &mut Context<Self>) {
        self.selected_scatter_workload = Some(workload_id);
        cx.notify();
    }

    pub fn set_scatter_x_axis(&mut self, axis: ScatterXAxis, cx: &mut Context<Self>) {
        self.scatter_x_axis = axis;
        cx.notify();
    }

    pub fn set_dashboard_dimension(
        &mut self,
        dimension: TelemetryDimension,
        cx: &mut Context<Self>,
    ) {
        self.dashboard_dimension = dimension;
        cx.notify();
    }

    /// Keeps `thermal_component` if it exists in `thermal_dimension` and has data; otherwise
    /// prefers the first component in that dimension with live readings (e.g. GPU on native
    /// Windows where CPU temp needs PawnIO/Argus/HWiNFO), falling back to CPU.
    fn prefer_available_thermal_component(&mut self) {
        let dim = self.thermal_dimension;
        let (selected, using_sample) = self.selected_compare_batches();
        let streams = self.cached_timed_telemetry_streams(&selected, using_sample);
        if let Some(m) = dim.metric_for(self.thermal_component)
            && metric_available_preparsed(&streams, None, m)
        {
            return;
        }
        if let Some(first_with_data) = dim
            .metrics()
            .iter()
            .copied()
            .find(|&m| metric_available_preparsed(&streams, None, m))
        {
            self.thermal_component = first_with_data.component();
        } else if dim.metric_for(self.thermal_component).is_none() {
            self.thermal_component = SensorComponent::Cpu;
        }
    }

    /// Resolves the selected run mode and its inputs into a [`RunStrategy`].
    pub fn resolve_run_strategy(&self, cx: &App) -> Result<RunStrategy, &'static str> {
        match self.run_mode {
            RunModeChoice::Quick => Ok(RunStrategy::Quick),
            RunModeChoice::Standard => Ok(RunStrategy::Standard),
            RunModeChoice::Rounds => parse_rounds_input(&self.rounds_input.read(cx).value())
                .map(RunStrategy::rounds)
                .ok_or("Enter 1 to 50 rounds."),
            RunModeChoice::Stress => {
                parse_stress_minutes_input(&self.stress_minutes_input.read(cx).value())
                    .map(RunStrategy::stress_minutes)
                    .ok_or("Enter 1 to 480 minutes.")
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
                self.selected_preset_id = Some(saved.id);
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
            if !self.compare_pool().1 {
                let (selected, _) = self.selected_compare_batches();
                let ids: Vec<String> = selected.into_iter().map(|b| b.id).collect();
                self.ensure_telemetry_cached_for(&ids);
            }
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
        self.batch_filter_scenario_key = None;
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
                self.bump_batches_rev();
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
                self.bump_batches_rev();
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
                    self.bump_batches_rev();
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
                self.bump_batches_rev();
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
        if let Some(ref key) = self.batch_filter_scenario_key
            && !self
                .persisted_batches
                .iter()
                .any(|b| batch_scenario_key(b) == *key)
        {
            self.batch_filter_scenario_key = None;
        }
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

    /// Automated smoke walkthrough (`--smoke-compare`): cycles all 4 pages, the preset list (with
    /// and without presets) and every run mode, the live run dashboard (running and finished),
    /// the preset editor (template chooser and form), all 5 Compare chart modes including the
    /// thermal view across every sensor dimension and component, the Export and Hardware Diff
    /// drawers (also on the Batches page) across both languages and both themes on the real GPU
    /// renderer, then exits cleanly. Everything here is in-memory only: language/theme changes are
    /// never written to `config.json` and no preset or batch is persisted.
    pub fn start_smoke_compare_walkthrough(&mut self, cx: &mut Context<Self>) {
        let steps = build_smoke_walkthrough_steps();
        let user_presets = self.custom_presets.clone();
        let demo_presets = smoke_demo_presets();
        let user_batches = self.persisted_batches.clone();
        let demo_batches = smoke_demo_batches(&self.sample_batches);
        let demo_stream = self
            .sample_telemetry_cache
            .get("sample-03")
            .cloned()
            .unwrap_or_default();
        let demo_batch = self.sample_batches.last().cloned();
        let task = cx.spawn(async move |this, cx| {
            for step in steps {
                let _ = this.update(cx, |app, cx| {
                    app.active_tab = step.tab;
                    app.lang = step.lang;
                    app.export_lang = step.lang;
                    app.persisted_batches =
                        if step.tab == ActiveTab::Batches && user_batches.is_empty() {
                            demo_batches.clone()
                        } else {
                            user_batches.clone()
                        };
                    app.bump_batches_rev();
                    if !app.compare_pool().1 {
                        app.force_sample_preview = true;
                        app.sync_compare_selection();
                    }
                    if let Some(base) = step.baseline {
                        app.baseline_batch_id = Some(base.to_string());
                    }
                    app.custom_presets = match step.presets {
                        SmokePresets::Empty => Vec::new(),
                        SmokePresets::Listed if user_presets.is_empty() => demo_presets.clone(),
                        SmokePresets::Listed => user_presets.clone(),
                    };
                    app.selected_preset_id = app.custom_presets.first().map(|p| p.id.clone());
                    app.run_mode = step.run_mode;
                    app.stress_target = step.stress_target;
                    app.stress_intensity = step.stress_intensity;
                    app.compare_chart_mode = step.mode;
                    app.compare_metric = step.compare_metric;
                    app.trend_kind = step.trend_kind;
                    app.selected_curve_workload = step.curve_workload.map(str::to_string);
                    app.scatter_x_axis = step.x_axis;
                    app.diff_only_changed = step.diff_only_changed;
                    app.thermal_dimension = step.thermal_dimension;
                    app.dashboard_dimension = step.thermal_dimension;
                    app.thermal_component = step.thermal_component;
                    app.apply_smoke_dashboard(step.dashboard, &demo_stream, demo_batch.as_ref());
                    match step.drawer {
                        Some(RightDrawer::HardwareDiff) => {
                            if let Some((a, b)) = step.diff_pair {
                                app.diff_baseline_id = Some(a.to_string());
                                app.diff_target_id = Some(b.to_string());
                            }
                            app.active_drawer = Some(RightDrawer::HardwareDiff);
                        }
                        Some(RightDrawer::PresetEditor) => {
                            app.preset_template_step = step.template_step;
                            if !step.template_step
                                && app.preset_draft_workloads.is_empty()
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

    /// Puts the Run tab into a simulated dashboard state for the smoke walkthrough (no worker
    /// thread is started and nothing is saved).
    fn apply_smoke_dashboard(
        &mut self,
        state: SmokeDashboard,
        stream: &[TelemetrySample],
        batch: Option<&BenchmarkBatch>,
    ) {
        match state {
            SmokeDashboard::Off => {
                self.dashboard_open = false;
                self.is_running = false;
                self.run_completed = false;
                self.last_completed_batch = None;
            }
            SmokeDashboard::Running | SmokeDashboard::Finished => {
                if self.live_buffer.is_empty() {
                    self.live_buffer = live_buffer_from_stream(stream);
                    self.live_buffer_rev = self.live_buffer_rev.wrapping_add(1).max(1);
                }
                let finished = state == SmokeDashboard::Finished;
                self.dashboard_open = true;
                self.is_running = !finished;
                self.run_completed = finished;
                self.run_strategy = RunStrategy::stress_minutes(DEFAULT_STRESS_MINUTES);
                self.active_stress_target = Some(StressTarget::CpuGpu);
                self.active_stress_intensity = Some(StressIntensity::Maximum);
                self.stress_status = Some(StressProgress {
                    target: StressTarget::CpuGpu,
                    intensity: Some(StressIntensity::Maximum),
                    elapsed_ms: if finished { 600_000 } else { 254_000 },
                    duration_ms: 600_000,
                    cpu_gflops: Some(1548.6),
                    gpu_gflops: Some(28_710.0),
                    cpu_checks: 462_000,
                    cpu_errors: 0,
                    gpu_checks: 1_720,
                    gpu_errors: 0,
                    cpu_threads: 16,
                    gpu_unavailable: false,
                });
                self.run_title = "BIOS 1402 | EXPO 6000 + CO -15".into();
                self.run_total = 1;
                self.run_step = 1;
                self.run_pass = 0;
                self.run_elapsed_ms = if finished { 600_000 } else { 254_000 };
                self.run_current_workload =
                    (!finished).then(|| StressTarget::CpuGpu.progress_workload_id().to_string());
                self.run_telemetry_active = true;
                self.last_completed_batch = if finished { batch.cloned() } else { None };
            }
        }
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
            self.run_mode = if quick {
                RunModeChoice::Quick
            } else if self.run_mode == RunModeChoice::Quick {
                RunModeChoice::Standard
            } else {
                self.run_mode
            };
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

    pub fn set_run_as_admin(&mut self, enabled: bool, cx: &mut Context<Self>) {
        if enabled {
            if self.is_elevated {
                self.config.run_as_admin = true;
                if self.persist_config() {
                    self.elevation_notice = Some(Notice::success(
                        "Will launch as administrator on startup.",
                        vec![],
                    ));
                }
                cx.notify();
            } else {
                // Trigger Windows UAC immediately; `run_as_admin = true` is persisted only when
                // the user approves UAC so cancelling snaps the switch cleanly back to OFF.
                self.trigger_uac_elevation(true, cx);
            }
        } else {
            self.config.run_as_admin = false;
            if self.persist_config() {
                self.elevation_notice = Some(Notice::info(
                    "Startup administrator elevation disabled.",
                    vec![],
                ));
            }
            cx.notify();
        }
    }

    pub fn restart_as_administrator(&mut self, cx: &mut Context<Self>) {
        self.trigger_uac_elevation(false, cx);
    }

    fn trigger_uac_elevation(&mut self, persist_startup: bool, cx: &mut Context<Self>) {
        if self.is_elevated {
            self.elevation_notice = Some(Notice::info("Already running as administrator.", vec![]));
            cx.notify();
            return;
        }
        if self.is_running {
            self.elevation_notice = Some(Notice::warning(
                "Stop the active benchmark before restarting as administrator.",
                vec![],
            ));
            cx.notify();
            return;
        }
        if self.elevation_busy {
            return;
        }

        let owner_hwnd = capture_foreground_hwnd();
        let relaunch = build_relaunch_args(self.launch_data_dir.as_deref());
        self.elevation_busy = true;
        self.elevation_notice = Some(Notice::info("Waiting for Windows UAC…", vec![]));
        cx.notify();

        let task = cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    // Dedicated OS thread so ShellExecuteExW initializes a clean STA COM apartment
                    // without blocking GPUI's window message pump or polluting pool worker threads.
                    std::thread::Builder::new()
                        .name("caliper-uac".into())
                        .spawn(move || relaunch_as_administrator_with_hwnd(&relaunch, owner_hwnd))
                        .map_err(|e| ElevationError::Failed(e.to_string()))
                        .and_then(|handle| {
                            handle.join().unwrap_or_else(|_| {
                                Err(ElevationError::Failed("UAC worker panicked".into()))
                            })
                        })
                })
                .await;

            let _ = this.update(cx, |app, cx| {
                app.elevation_busy = false;
                app._elevation_task = None;
                match result {
                    Ok(()) => {
                        if persist_startup {
                            app.config.run_as_admin = true;
                            app.persist_config();
                        }
                        cx.quit();
                    }
                    Err(ElevationError::Cancelled) => {
                        app.elevation_notice = Some(Notice::warning(
                            "Administrator elevation was cancelled.",
                            vec![],
                        ));
                        cx.notify();
                    }
                    Err(err) => {
                        app.elevation_notice = Some(Notice::error(
                            "Could not restart as administrator: {0}",
                            vec![err.to_string()],
                        ));
                        cx.notify();
                    }
                }
            });
        });
        self._elevation_task = Some(task);
    }

    pub fn refresh_pawnio_status(&mut self, cx: &mut Context<Self>) {
        let task = cx.spawn(async move |this, cx| {
            let status = cx
                .background_executor()
                .spawn(async move { probe_pawnio_status() })
                .await;
            let _ = this.update(cx, |app, cx| {
                app.pawnio_status = status;
                app._pawnio_probe_task = None;
                cx.notify();
            });
        });
        self._pawnio_probe_task = Some(task);
    }

    pub fn open_pawnio_download(&mut self, cx: &mut Context<Self>) {
        if let Err(err) = open_external_url(PAWNIO_DOWNLOAD_URL) {
            self.elevation_notice = Some(Notice::error(
                "Could not open link: {0}",
                vec![err.to_string()],
            ));
            cx.notify();
        }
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
            self.run_mode = if self.config.quick_mode {
                RunModeChoice::Quick
            } else {
                RunModeChoice::Standard
            };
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
        let strategy = match self.resolve_run_strategy(cx) {
            Ok(s) => s,
            Err(key) => {
                self.run_mode_error = Some(key);
                cx.notify();
                return;
            }
        };

        let raw_label = self.label_input.read(cx).value().to_string();
        let raw_tags = self.tags_input.read(cx).value().to_string();
        let notes = self.notes_input.read(cx).value().trim().to_string();
        let tags = parse_tags(&raw_tags);

        let (
            target,
            fallback_label,
            run_config,
            run_total,
            initial_wl,
            stress_target,
            stress_intensity,
        ) = if self.run_mode == RunModeChoice::Stress {
            let duration_secs = strategy
                .stress_duration_secs()
                .unwrap_or(DEFAULT_STRESS_MINUTES * 60);
            let st = self.stress_target;
            let intensity = self.stress_intensity;
            let active_intensity = st.includes_cpu().then_some(intensity);
            let fallback =
                describe_stress_run_with_intensity(self.lang, st, active_intensity, duration_secs);
            let cfg = RunConfig {
                storage_dir: self.config.storage_dir.as_ref().map(PathBuf::from),
                gpu_adapter_filter: self.config.gpu_adapter_filter.clone(),
                ..RunConfig::default()
            };
            (
                RunTarget::Stress {
                    target: st,
                    intensity,
                    duration_secs,
                },
                fallback,
                cfg,
                1_usize,
                Some(
                    st.progress_workload_id_with_intensity(intensity)
                        .to_string(),
                ),
                Some(st),
                active_intensity,
            )
        } else {
            let Some(preset) = self
                .selected_preset_id
                .as_ref()
                .and_then(|pid| self.custom_presets.iter().find(|p| p.id == *pid))
                .cloned()
            else {
                self.run_notices =
                    vec![Notice::warning("Select or create a preset first.", vec![])];
                cx.notify();
                return;
            };
            let title = preset.name.clone();
            let fallback = match strategy {
                RunStrategy::Quick => tf(self.lang, "{0} (Quick)", &[&title]),
                _ => title,
            };
            let cfg = RunConfig {
                iterations: preset.default_iterations.clamp(1, 20),
                quick: false,
                cooldown_ms: preset.cooldown_ms,
                threads_override: None,
                soak_duration_secs: preset.soak_duration_secs,
                storage_dir: self.config.storage_dir.as_ref().map(PathBuf::from),
                gpu_adapter_filter: self.config.gpu_adapter_filter.clone(),
            };
            let total = preset.workloads.len();
            (
                RunTarget::CustomPreset(preset),
                fallback,
                cfg,
                total,
                None,
                None,
                None,
            )
        };

        let label = resolve_batch_label(&raw_label, &fallback_label, false);
        let cancel = Arc::new(AtomicBool::new(false));
        self.is_running = true;
        self.run_completed = false;
        self.run_step = usize::from(stress_target.is_some());
        self.run_total = run_total;
        self.run_pass = 0;
        self.run_elapsed_ms = 0;
        self.run_current_workload = initial_wl;
        self.run_strategy = strategy;
        self.active_stress_target = stress_target;
        self.active_stress_intensity = stress_intensity;
        self.stress_status = None;
        self.run_title = label.clone();
        self.run_telemetry_active = self.run_enable_telemetry;
        self.run_mode_error = None;
        self.dashboard_open = true;
        self.stop_requested = false;
        self.live_buffer.clear();
        self.live_buffer_rev = self.live_buffer_rev.wrapping_add(1).max(1);
        self.live_stream_view.update(cx, |v, cx| v.clear(cx));
        self.last_completed_batch = None;
        self.run_started_at = Some(Instant::now());
        self.stress_burn_started_at = None;
        self.run_cancel = Some(Arc::clone(&cancel));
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
            strategy,
            enable_telemetry: self.run_enable_telemetry,
            cancel,
        };
        let rx = Arc::new(Mutex::new(spawn_scenario_run(request)));

        let task = cx.spawn(async move |this, cx| {
            loop {
                let rx_clone = Arc::clone(&rx);
                let batch_events = cx
                    .background_executor()
                    .spawn(async move {
                        let guard = rx_clone.lock().ok()?;
                        let first = guard.recv().ok()?;
                        let mut batch = vec![first];
                        while let Ok(more) = guard.try_recv() {
                            batch.push(more);
                        }
                        Some(batch)
                    })
                    .await;

                let Some(events) = batch_events else {
                    let _ = this.update(cx, |app, cx| {
                        app.is_running = false;
                        app.active_run_task = None;
                        app._run_ticker = None;
                        app.live_stream_view.update(cx, |v, cx| v.clear(cx));
                        cx.notify();
                    });
                    break;
                };

                let finished = events
                    .iter()
                    .any(|e| matches!(e, RunEvent::Completed { .. } | RunEvent::Failed(_)));
                let updated = this.update(cx, |app, cx| {
                    let had_stream = !app.live_buffer.is_empty() && app.live_dimension_has_data();
                    for event in events {
                        app.handle_run_event(event);
                    }
                    let has_stream = !app.live_buffer.is_empty() && app.live_dimension_has_data();
                    // Push incremental 500 ms ticks only to isolated leaf views so the outer
                    // shell never re-renders while the live stream glides at vsync rate.
                    if finished || had_stream != has_stream {
                        cx.notify();
                    } else if app.active_tab == ActiveTab::Run && app.dashboard_open {
                        app.sync_live_views(cx);
                    }
                });

                if finished || updated.is_err() {
                    break;
                }
            }
        });
        self.active_run_task = Some(task);

        // 0.5 s (500 ms) ticker updates only the isolated `live_progress_view` while a run is
        // active (zero timers when idle) so progress/time stay aligned with 500 ms telemetry.
        let ticker = cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(crate::runner::LIVE_MONITOR_INTERVAL)
                    .await;
                let keep = this
                    .update(cx, |app, cx| {
                        if !app.is_running {
                            return false;
                        }
                        app.refresh_run_elapsed();
                        app.sync_live_progress_view(cx);
                        true
                    })
                    .unwrap_or(false);
                if !keep {
                    break;
                }
            }
        });
        self._run_ticker = Some(ticker);
    }

    fn refresh_run_elapsed(&mut self) {
        let cap_ms = self
            .active_stress_target
            .and_then(|_| self.run_strategy.stress_duration_secs())
            .map(|secs| secs.saturating_mul(1000));
        let candidate = if self.active_stress_target.is_some() {
            self.stress_burn_started_at
                .map(|start| start.elapsed().as_millis() as u64)
        } else {
            self.run_started_at
                .map(|start| start.elapsed().as_millis() as u64)
        };
        if let Some(raw_ms) = candidate {
            let bounded = cap_ms.map_or(raw_ms, |cap| raw_ms.min(cap));
            self.run_elapsed_ms = advance_monotonic_elapsed(self.run_elapsed_ms, bounded);
        }
    }

    /// Requests a graceful stop: the worker finishes the test in flight and returns.
    pub fn stop_benchmark(&mut self, cx: &mut Context<Self>) {
        if let Some(cancel) = self.run_cancel.as_ref()
            && self.is_running
        {
            cancel.store(true, Ordering::Relaxed);
            self.stop_requested = true;
            cx.notify();
        }
    }

    /// Leaves the finished dashboard and returns to the preset setup view.
    pub fn close_dashboard(&mut self, cx: &mut Context<Self>) {
        if !self.is_running {
            self.dashboard_open = false;
            cx.notify();
        }
    }

    /// One-click hand-off from a finished run to Compare: selects the new batch plus the most
    /// relevant earlier batch as baseline and opens the thermal view for stress runs.
    pub fn compare_last_run(&mut self, cx: &mut Context<Self>) {
        let Some(new_batch) = self.last_completed_batch.clone() else {
            self.set_active_tab(ActiveTab::Compare, cx);
            return;
        };
        if let Some(base_id) = pick_quick_compare_baseline(&self.persisted_batches, &new_batch.id) {
            self.force_sample_preview = false;
            self.selected_compare_ids = vec![base_id.clone(), new_batch.id.clone()];
            self.baseline_batch_id = Some(base_id);
            self.sync_compare_selection();
        }
        let is_stress = new_batch
            .run_profile
            .as_ref()
            .is_some_and(|p| p.is_stress());
        let mode = if is_stress {
            CompareChartMode::Thermals
        } else {
            CompareChartMode::CompactTable
        };
        self.set_compare_chart_mode(mode, cx);
        self.set_active_tab(ActiveTab::Compare, cx);
    }

    /// `true` when the finished run has an earlier batch to compare against.
    pub fn has_quick_compare_baseline(&self) -> bool {
        self.last_completed_batch
            .as_ref()
            .is_some_and(|b| pick_quick_compare_baseline(&self.persisted_batches, &b.id).is_some())
    }

    fn handle_run_event(&mut self, event: RunEvent) {
        match event {
            RunEvent::Progress {
                workload_id,
                step,
                total,
                pass,
                elapsed_ms,
            } => {
                self.run_current_workload = Some(workload_id);
                self.run_step = step;
                self.run_total = total;
                self.run_pass = pass;
                self.run_elapsed_ms = advance_monotonic_elapsed(self.run_elapsed_ms, elapsed_ms);
            }
            RunEvent::LiveSample(sample) => {
                let t_ms = self
                    .run_started_at
                    .map(|s| s.elapsed().as_millis() as u64)
                    .unwrap_or(0);
                self.refresh_run_elapsed();
                self.live_buffer.push(t_ms, *sample);
                self.live_buffer_rev = self.live_buffer_rev.wrapping_add(1).max(1);
            }
            RunEvent::StressStatus(status) => {
                if self.stress_burn_started_at.is_none() {
                    self.stress_burn_started_at =
                        Instant::now().checked_sub(Duration::from_millis(status.elapsed_ms));
                }
                let bounded = if status.duration_ms > 0 {
                    status.elapsed_ms.min(status.duration_ms)
                } else {
                    status.elapsed_ms
                };
                self.run_elapsed_ms = advance_monotonic_elapsed(self.run_elapsed_ms, bounded);
                self.stress_status = Some(*status);
            }
            RunEvent::Completed {
                output,
                stopped_early,
                covered_all,
            } => {
                self.finish_run_with_output(*output, stopped_early, covered_all);
            }
            RunEvent::Failed(notice) => {
                self.is_running = false;
                self.active_run_task = None;
                self._run_ticker = None;
                self.run_cancel = None;
                self.refresh_run_elapsed();
                self.run_notices.push(notice);
            }
        }
    }

    fn finish_run_with_output(
        &mut self,
        output: caliper_workloads::BatchRunOutput,
        stopped_early: bool,
        covered_all: bool,
    ) {
        self.is_running = false;
        self.active_run_task = None;
        self._run_ticker = None;
        self.run_cancel = None;
        self.run_current_workload = None;
        self.refresh_run_elapsed();
        if let Some(actual_ms) = output
            .batch
            .results
            .iter()
            .map(|r| r.duration_ms)
            .max()
            .filter(|&ms| ms > 0)
            && output
                .batch
                .run_profile
                .as_ref()
                .is_some_and(|p| p.is_dedicated_stress())
        {
            self.run_elapsed_ms = advance_monotonic_elapsed(self.run_elapsed_ms, actual_ms);
        }

        let is_dedicated_stress = output
            .batch
            .run_profile
            .as_ref()
            .is_some_and(|p| p.is_dedicated_stress());
        // Dedicated stress tests keep everything recorded even when stopped early; benchmark runs
        // require full coverage so incomplete passes never skew multi-batch comparisons.
        let keep = if is_dedicated_stress {
            !output.batch.results.is_empty()
        } else {
            !stopped_early || (self.run_strategy.is_stress() && covered_all)
        };
        if !keep {
            self.run_completed = false;
            self.run_notices.push(Notice::warning(
                if is_dedicated_stress {
                    "Stress test produced no data. Nothing was saved."
                } else {
                    "Run stopped. Nothing was saved because not every test finished."
                },
                vec![],
            ));
            return;
        }
        self.run_completed = true;
        self.run_step = self.run_total;
        if stopped_early {
            self.run_notices.push(Notice::info(
                if is_dedicated_stress {
                    "Stress test stopped early. The recorded data was saved."
                } else {
                    "Stress test stopped early. The completed passes were saved."
                },
                vec![],
            ));
        }
        if is_dedicated_stress {
            let total_errors: u64 = output
                .batch
                .results
                .iter()
                .filter_map(|r| r.extra_metrics.get("error_count"))
                .map(|v| (*v).max(0.0).round() as u64)
                .sum();
            if total_errors > 0 {
                self.run_notices.push(Notice::error(
                    "Stress test found {0} computation errors. The system is not stable at these settings.",
                    vec![total_errors.to_string()],
                ));
            } else {
                self.run_notices.push(Notice::success(
                    "Stress test passed with zero computation errors.",
                    vec![],
                ));
            }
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
                        self.insert_telemetry_cache_entry(
                            output.batch.id.clone(),
                            output.telemetry_samples,
                        );
                    }
                    self.bump_batches_rev();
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
                    .bg(linear_gradient(
                        135.0,
                        linear_color_stop(primary, 0.0),
                        linear_color_stop(theme.info, 1.0),
                    ))
                    .shadow_xs()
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
            .relative()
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
            let accent_bar = div()
                .absolute()
                .left(px(0.0))
                .top(px(8.0))
                .w(px(3.0))
                .h(px(18.0))
                .rounded_full()
                .bg(linear_gradient(
                    180.0,
                    linear_color_stop(primary, 0.0),
                    linear_color_stop(theme.info, 1.0),
                ));
            item.bg(accent)
                .text_color(accent_fg)
                .font_medium()
                .shadow_xs()
                .child(accent_bar)
        } else {
            item.text_color(fg.opacity(0.72))
                .hover(move |s| s.bg(accent.opacity(0.55)).text_color(fg).shadow_xs())
        };
        item.on_click(cx.listener(move |this, _, _, cx| {
            this.set_active_tab(tab, cx);
        }))
    }

    fn render_sidebar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let (bg, border, primary) = (theme.sidebar, theme.sidebar_border, theme.primary);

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

        let ambient = div()
            .absolute()
            .top_0()
            .left_0()
            .w_full()
            .h(px(220.0))
            .bg(linear_gradient(
                180.0,
                linear_color_stop(primary.opacity(0.10), 0.0),
                linear_color_stop(primary.opacity(0.0), 1.0),
            ));

        div()
            .relative()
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
            .child(ambient)
            .child(primary_nav)
            .child(footer_nav)
    }
}

impl Render for CaliperApp {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let viewport = window.viewport_size();
        self.viewport_w = viewport.width.as_f32();
        self.viewport_h = viewport.height.as_f32();

        match self.active_tab {
            ActiveTab::Compare => {
                self.ensure_compare_cache();
                self.sync_compare_plot_view(cx);
            }
            ActiveTab::Run if self.dashboard_open => {
                self.sync_live_views(cx);
            }
            _ => {}
        }

        let content = match self.active_tab {
            ActiveTab::Run if self.dashboard_open => {
                pages::run_dashboard::render(self, cx).into_any_element()
            }
            ActiveTab::Run => pages::run::render(self, cx).into_any_element(),
            ActiveTab::Compare => pages::compare::render(self, cx).into_any_element(),
            ActiveTab::Batches => pages::batches::render(self, cx).into_any_element(),
            ActiveTab::Settings => pages::settings::render(self, cx).into_any_element(),
        };
        let title_bar = self.render_title_bar(cx).into_any_element();
        let sidebar = self.render_sidebar(cx).into_any_element();
        let drawer = match self.active_drawer {
            Some(RightDrawer::HardwareDiff) => components::hardware_diff_drawer::render(self, cx)
                .map(|el| animate_drawer("drawer-hw-diff", el)),
            Some(RightDrawer::PresetEditor) => Some(animate_drawer(
                "drawer-preset-editor",
                components::preset_editor_drawer::render(self, cx),
            )),
            Some(RightDrawer::ReportExport) => components::export_drawer::render(self, cx)
                .map(|el| animate_drawer("drawer-report-export", el)),
            None => None,
        };

        let tab_tag: u8 = match self.active_tab {
            ActiveTab::Run => 0,
            ActiveTab::Compare => 1,
            ActiveTab::Batches => 2,
            ActiveTab::Settings => 3,
        };
        let page_transition =
            Animation::new(Duration::from_millis(220)).with_easing(ease_out_quint());
        let scroll_pane = div()
            .id("main-scroll-pane")
            .flex_1()
            .min_w_0()
            .h_full()
            .overflow_x_hidden()
            .overflow_y_scrollbar()
            .child(content)
            .with_animation(
                ("main-scroll-pane-fade", tab_tag as usize),
                page_transition,
                |el, delta| el.opacity(delta),
            );

        let theme = cx.theme();
        let mut body = div()
            .h_flex()
            .flex_1()
            .min_h_0()
            .w_full()
            .child(sidebar)
            .child(scroll_pane);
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

/// Wraps a right-hand drawer element in a subtle fade-in when it opens or switches kind.
fn animate_drawer(id: &'static str, el: AnyElement) -> AnyElement {
    div()
        .flex_none()
        .h_full()
        .child(el)
        .with_animation(
            id,
            Animation::new(Duration::from_millis(200)).with_easing(ease_out_quint()),
            |el, delta| el.opacity(delta),
        )
        .into_any_element()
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
                mode: CompareChartMode::CompactTable,
                curve_workload: None,
                x_axis: ScatterXAxis::AvgPowerW,
                drawer: None,
                diff_pair: None,
                diff_only_changed: false,
                baseline: Some("sample-01"),
                dashboard: SmokeDashboard::Off,
                presets: SmokePresets::Listed,
                template_step: false,
                thermal_dimension: TelemetryDimension::Temperature,
                thermal_component: SensorComponent::Cpu,
                compare_metric: CompareMetric::Result,
                trend_kind: TrendKind::Scores,
                run_mode: RunModeChoice::Standard,
                stress_target: StressTarget::Cpu,
                stress_intensity: StressIntensity::Standard,
            };
            let compare = |mode: CompareChartMode| SmokeStep {
                tab: ActiveTab::Compare,
                mode,
                ..base.clone()
            };
            // Run setup: preset list with every run mode + dedicated stress targets & intensities, then empty.
            for run_mode in RunModeChoice::ALL {
                steps.push(SmokeStep {
                    run_mode,
                    ..base.clone()
                });
            }
            for intensity in [
                StressIntensity::Maximum,
                StressIntensity::Thermal,
                StressIntensity::Hotspot,
            ] {
                steps.push(SmokeStep {
                    run_mode: RunModeChoice::Stress,
                    stress_target: StressTarget::Cpu,
                    stress_intensity: intensity,
                    ..base.clone()
                });
            }
            for target in [StressTarget::Gpu, StressTarget::CpuGpu] {
                steps.push(SmokeStep {
                    run_mode: RunModeChoice::Stress,
                    stress_target: target,
                    ..base.clone()
                });
            }
            steps.push(SmokeStep {
                presets: SmokePresets::Empty,
                ..base.clone()
            });
            // New preset: template chooser, then the form, both with the drawer open.
            steps.push(SmokeStep {
                drawer: Some(RightDrawer::PresetEditor),
                template_step: true,
                ..base.clone()
            });
            steps.push(SmokeStep {
                drawer: Some(RightDrawer::PresetEditor),
                ..base.clone()
            });
            // Live dashboard while running (every sensor dimension) and after finishing.
            for dim in TelemetryDimension::ALL {
                steps.push(SmokeStep {
                    dashboard: SmokeDashboard::Running,
                    thermal_dimension: dim,
                    ..base.clone()
                });
            }
            steps.push(SmokeStep {
                dashboard: SmokeDashboard::Finished,
                ..base.clone()
            });
            // Compact values table across metrics + baseline switching + Export drawer.
            steps.push(compare(CompareChartMode::CompactTable));
            steps.push(SmokeStep {
                compare_metric: CompareMetric::Score,
                ..compare(CompareChartMode::CompactTable)
            });
            steps.push(SmokeStep {
                compare_metric: CompareMetric::PeakTemp,
                baseline: Some("sample-03"),
                ..compare(CompareChartMode::CompactTable)
            });
            steps.push(SmokeStep {
                drawer: Some(RightDrawer::ReportExport),
                ..compare(CompareChartMode::CompactTable)
            });
            // Multi-batch trend line view across score delta, temperature, and power.
            for kind in TrendKind::ALL {
                steps.push(SmokeStep {
                    trend_kind: kind,
                    ..compare(CompareChartMode::Trend)
                });
            }
            // Thermal comparison + four-dimension timelines for every component.
            for dim in TelemetryDimension::ALL {
                for component in SensorComponent::ALL {
                    steps.push(SmokeStep {
                        thermal_dimension: dim,
                        thermal_component: component,
                        ..compare(CompareChartMode::Thermals)
                    });
                }
            }
            steps.push(SmokeStep {
                drawer: Some(RightDrawer::HardwareDiff),
                diff_pair: Some(("sample-01", "sample-03")),
                ..compare(CompareChartMode::Thermals)
            });
            for wid in ["cpu.thread_scaling.v1", "mem.cache_latency_ladder.v1"] {
                steps.push(SmokeStep {
                    curve_workload: Some(wid),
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
                ..base.clone()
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

/// In-memory presets (never persisted) used by the smoke walkthrough when the user has none.
fn smoke_demo_presets() -> Vec<CustomPreset> {
    caliper_view_logic::PRESET_TEMPLATE_SCENARIOS
        .iter()
        .take(3)
        .enumerate()
        .filter_map(|(idx, sid)| {
            let (workloads, iters, cooldown) = template_from_builtin_scenario(*sid)?;
            let mut preset = CustomPreset::new(
                caliper_view_logic::scenario_title(Lang::En, *sid),
                "",
                workloads,
            );
            preset.id = format!("smoke-demo-{idx}");
            preset.default_iterations = iters;
            preset.cooldown_ms = cooldown;
            Some(preset)
        })
        .collect()
}

/// In-memory batches spanning all 5 built-in scenarios plus a custom stress preset so the
/// `--smoke-compare` walkthrough exercises the wrapping filter chip bar with the drawer open.
fn smoke_demo_batches(samples: &[BenchmarkBatch]) -> Vec<BenchmarkBatch> {
    let Some(base) = samples.first() else {
        return Vec::new();
    };
    let scenarios = [
        (
            ScenarioId::OverclockTuning,
            None,
            "BIOS 1402 | CO -15",
            None,
        ),
        (ScenarioId::Gaming, None, "Gaming Baseline", None),
        (ScenarioId::VideoRendering, None, "Render Pass", None),
        (ScenarioId::ScientificComputing, None, "Science FP64", None),
        (ScenarioId::DeepLearning, None, "Local LLM", None),
        (
            ScenarioId::Custom,
            None,
            "10 min Dual Cooler Check",
            Some(caliper_core::RunProfile {
                mode: "stress".into(),
                iterations: 1,
                passes: 1,
                target_duration_secs: Some(600),
                elapsed_secs: 602,
                stopped_early: false,
                stress_target: Some(StressTarget::CpuGpu),
                stress_intensity: Some(StressIntensity::Maximum),
            }),
        ),
    ];
    scenarios
        .into_iter()
        .enumerate()
        .map(|(i, (sid, preset_name, label, profile))| {
            let mut b = base.clone();
            b.id = format!("smoke-batch-{i:02}");
            b.label = label.into();
            b.scenario_id = sid;
            b.preset_name = preset_name.map(str::to_string);
            b.run_profile = profile;
            b
        })
        .collect()
}

pub fn apply_theme_preference(pref: ThemePreference, window: &mut Window, cx: &mut App) {
    let mode = match pref {
        ThemePreference::System => ThemeMode::from(window.appearance()),
        ThemePreference::Dark => ThemeMode::Dark,
        ThemePreference::Light => ThemeMode::Light,
    };
    Theme::change(mode, Some(window), cx);
}

/// Ensures displayed run elapsed time and progress never move backward when updates arrive
/// from both the 500 ms UI ticker and background worker callbacks.
fn advance_monotonic_elapsed(current_ms: u64, candidate_ms: u64) -> u64 {
    current_ms.max(candidate_ms)
}

#[cfg(test)]
mod tests {
    // Explicit imports: a glob of `super::*` would pull GPUI's `test` macro over `#[test]`.
    use super::{
        ActiveTab, CompareChartMode, CompareMetric, FOOTER_NAV_ITEM, Lang, Notice,
        PRIMARY_NAV_ITEMS, ReportFormat, ReportOptions, RightDrawer, RunModeChoice,
        SensorComponent, SmokeDashboard, SmokePresets, SmokeStep, StressTarget, TelemetryDimension,
        ThemePreference, TrendKind, build_smoke_walkthrough_steps, smoke_demo_batches,
        smoke_demo_presets, spawn_report_export_thread,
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
                    CompareChartMode::CompactTable,
                    CompareChartMode::Trend,
                    CompareChartMode::Thermals,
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
                for kind in TrendKind::ALL {
                    assert!(
                        subset
                            .iter()
                            .any(|s| s.mode == CompareChartMode::Trend && s.trend_kind == kind)
                    );
                }
                for target in StressTarget::ALL {
                    assert!(subset.iter().any(|s| {
                        s.tab == ActiveTab::Run
                            && s.run_mode == RunModeChoice::Stress
                            && s.stress_target == target
                    }));
                }
                assert!(subset.iter().any(|s| {
                    s.mode == CompareChartMode::CompactTable
                        && s.compare_metric == CompareMetric::PeakTemp
                }));
                for dim in TelemetryDimension::ALL {
                    for component in SensorComponent::ALL {
                        assert!(
                            subset.iter().any(|s| {
                                s.mode == CompareChartMode::Thermals
                                    && s.tab == ActiveTab::Compare
                                    && s.thermal_dimension == dim
                                    && s.thermal_component == component
                            }),
                            "thermal timeline {dim:?}/{component:?} missing"
                        );
                    }
                    assert!(
                        subset.iter().any(|s| {
                            s.tab == ActiveTab::Run
                                && s.dashboard == SmokeDashboard::Running
                                && s.thermal_dimension == dim
                        }),
                        "live dashboard {dim:?} missing"
                    );
                }
                assert!(
                    subset
                        .iter()
                        .any(|s| s.dashboard == SmokeDashboard::Finished)
                );
                for run_mode in RunModeChoice::ALL {
                    assert!(subset.iter().any(|s| s.run_mode == run_mode));
                }
                assert!(subset.iter().any(|s| s.presets == SmokePresets::Empty));
                assert!(
                    subset.iter().any(|s| {
                        s.drawer == Some(RightDrawer::PresetEditor) && s.template_step
                    })
                );
                assert!(
                    subset.iter().any(|s| {
                        s.drawer == Some(RightDrawer::PresetEditor) && !s.template_step
                    })
                );
                assert!(
                    subset.iter().any(|s| {
                        s.tab == ActiveTab::Batches && s.drawer == Some(RightDrawer::HardwareDiff)
                    }),
                    "batches page must be exercised with the drawer open"
                );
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
    fn smoke_demo_presets_and_batches_cover_template_and_filter_bar_width() {
        let presets = smoke_demo_presets();
        assert_eq!(presets.len(), 3);
        let ids: std::collections::HashSet<_> = presets.iter().map(|p| p.id.clone()).collect();
        assert_eq!(ids.len(), 3);
        assert!(presets.iter().all(|p| !p.workloads.is_empty()));

        let samples = caliper_view_logic::sample_tuning_batches();
        let batches = smoke_demo_batches(&samples);
        let opts = caliper_view_logic::collect_scenario_filter_options(&batches, Lang::Zh);
        assert_eq!(opts.len(), 6);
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
        assert!(
            summary
                .output_path
                .join("charts")
                .join("thermal_comparison.svg")
                .exists()
        );
        assert!(
            summary
                .output_path
                .join("charts")
                .join("thermal_comparison.png")
                .exists()
        );
        assert!(
            summary
                .output_path
                .join("charts")
                .join("line_telemetry_cpu_temp_c.svg")
                .exists()
        );
        assert!(
            !summary
                .output_path
                .join("charts")
                .join("line_telemetry_board_temp_c.svg")
                .exists()
        );
        let md_text = std::fs::read_to_string(summary.output_path.join("report.md")).unwrap();
        assert!(md_text.contains("## 硬件温度监控对比"));
        assert!(md_text.contains("./charts/thermal_comparison.png"));
        let html_text = std::fs::read_to_string(summary.output_path.join("report.html")).unwrap();
        assert!(html_text.contains("硬件温度监控对比"));
        assert!(summary.file_count >= 7);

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

    #[test]
    fn monotonic_elapsed_never_jumps_backward_across_interleaved_sources() {
        let mut elapsed = 0_u64;
        // Simulate interleaved StressStatus (burn-origin) and ticker/sample updates.
        for candidate in [500, 1000, 950, 1500, 1420, 2000, 1980, 300_000] {
            let next = super::advance_monotonic_elapsed(elapsed, candidate);
            assert!(next >= elapsed, "elapsed jumped back: {elapsed} -> {next}");
            elapsed = next;
        }
        assert_eq!(elapsed, 300_000);
    }
}
