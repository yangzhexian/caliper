use crate::pages;
use crate::runner::{RunEvent, RunRequest, spawn_scenario_run};
use caliper_core::{
    AppConfig, BatchStore, BenchmarkBatch, ComparisonReport, HardwareFingerprint, ScenarioId,
    TelemetrySummary, ThemePreference, compare_batches, default_data_dir, find_scenario,
    load_app_config, save_app_config,
};
use caliper_telemetry::collect_hardware_fingerprint;
use caliper_view_logic::{
    normalize_optional_setting, parse_cooldown_ms, parse_tags, resolve_batch_label,
    sample_tuning_batches,
};
use caliper_workloads::RunConfig;
use gpui_kit::component::button::*;
use gpui_kit::component::input::InputState;
use gpui_kit::component::label::Label;
use gpui_kit::component::scroll::ScrollableElement;
use gpui_kit::component::separator::Separator;
use gpui_kit::component::*;
use gpui_kit::*;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum ActiveTab {
    Run,
    Compare,
    Batches,
    Settings,
}

pub struct CaliperApp {
    pub active_tab: ActiveTab,
    pub data_dir: PathBuf,
    pub config: AppConfig,
    pub hardware: HardwareFingerprint,
    pub hardware_ready: bool,
    pub persisted_batches: Vec<BenchmarkBatch>,
    sample_batches: Vec<BenchmarkBatch>,
    pub baseline_idx: usize,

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

    _appearance_sub: Subscription,
    _hardware_task: Option<Task<()>>,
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

        Self {
            active_tab: ActiveTab::Run,
            data_dir,
            run_quick_mode: config.quick_mode,
            run_enable_telemetry: config.enable_telemetry,
            config,
            hardware,
            hardware_ready: false,
            persisted_batches,
            sample_batches,
            baseline_idx: 0,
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
            _appearance_sub: appearance_sub,
            _hardware_task: Some(hardware_task),
        }
    }

    pub fn compare_batches_slice(&self) -> (&[BenchmarkBatch], bool) {
        if self.persisted_batches.len() >= 2 {
            (&self.persisted_batches, false)
        } else {
            (&self.sample_batches, true)
        }
    }

    pub fn current_report(&self) -> Option<ComparisonReport> {
        let (batches, _) = self.compare_batches_slice();
        let idx = self.baseline_idx.min(batches.len().saturating_sub(1));
        let base = batches.get(idx)?;
        compare_batches(batches, &base.id)
    }

    pub fn reload_batches(&mut self, cx: &mut Context<Self>) {
        if let Ok(loaded) = BatchStore::open(&self.data_dir).and_then(|s| s.load_all()) {
            self.persisted_batches = loaded;
            let (batches, _) = self.compare_batches_slice();
            if self.baseline_idx >= batches.len() {
                self.baseline_idx = 0;
            }
            cx.notify();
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
        div()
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
            )
    }
}

pub fn apply_theme_preference(pref: ThemePreference, window: &mut Window, cx: &mut App) {
    let mode = match pref {
        ThemePreference::System => ThemeMode::from(window.appearance()),
        ThemePreference::Dark => ThemeMode::Dark,
        ThemePreference::Light => ThemeMode::Light,
    };
    Theme::change(mode, Some(window), cx);
}
