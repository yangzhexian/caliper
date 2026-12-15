use crate::app::{ActiveTab, CaliperApp};
use crate::pages::{page_header, section_title, surface_card};
use caliper_core::{
    BenchmarkBatch, ScenarioProfile, VerificationStatus, WorkloadResult, builtin_scenarios,
};
use caliper_view_logic::{compute_run_progress, format_compact_telemetry_bar, format_metric};
use gpui_kit::component::button::*;
use gpui_kit::component::input::Input;
use gpui_kit::component::label::Label;
use gpui_kit::component::progress::Progress;
use gpui_kit::component::switch::Switch;
use gpui_kit::component::tag::Tag;
use gpui_kit::component::*;
use gpui_kit::*;

pub fn render(app: &CaliperApp, cx: &mut Context<CaliperApp>) -> impl IntoElement {
    let mut page = div()
        .v_flex()
        .w_full()
        .p_6()
        .gap_5()
        .child(page_header(
            "Benchmark Runner",
            "Choose a scenario profile, annotate your BIOS / tuning parameters, and capture a reproducible batch.",
            cx,
        ))
        .child(render_scenario_grid(app, cx))
        .child(render_batch_form(app, cx))
        .child(render_execution_panel(app, cx));

    if let Some(ref batch) = app.last_completed_batch {
        page = page.child(render_completed_summary(batch, cx));
    }

    page
}

fn render_scenario_grid(app: &CaliperApp, cx: &mut Context<CaliperApp>) -> impl IntoElement {
    let mut cards = div().v_flex().gap_3();
    for (idx, profile) in builtin_scenarios().into_iter().enumerate() {
        cards = cards.child(render_scenario_card(app, idx, profile, cx));
    }

    div()
        .v_flex()
        .gap_2()
        .child(section_title("Scenario Profiles (5 Built-in Suites)", cx))
        .child(cards)
}

fn render_scenario_card(
    app: &CaliperApp,
    idx: usize,
    profile: ScenarioProfile,
    cx: &mut Context<CaliperApp>,
) -> impl IntoElement {
    let theme = cx.theme();
    let selected = app.selected_scenario == profile.id;
    let border = if selected {
        theme.primary
    } else {
        theme.border
    };
    let bg = if selected {
        theme.secondary
    } else {
        theme.group_box
    };
    let sid = profile.id;

    let mut subsystem_tags = div().h_flex().gap_1().flex_wrap();
    for sub in &profile.focus_subsystems {
        subsystem_tags =
            subsystem_tags.child(Tag::secondary().small().outline().child(sub.display_name()));
    }

    let workload_summary: String = profile
        .workloads
        .iter()
        .map(|w| format!("{} ({:.0}%)", w.workload_id, w.weight * 100.0))
        .collect::<Vec<_>>()
        .join(" · ");

    let mut select_btn = Button::new(("scenario-select-btn", idx))
        .small()
        .disabled(app.is_running)
        .label(if selected { "Selected" } else { "Select" });
    if selected {
        select_btn = select_btn.primary();
    } else {
        select_btn = select_btn.outline();
    }

    div()
        .id(("scenario-card", idx))
        .v_flex()
        .p_4()
        .gap_2()
        .rounded_lg()
        .bg(bg)
        .border_1()
        .border_color(border)
        .child(
            div()
                .h_flex()
                .items_center()
                .justify_between()
                .gap_3()
                .child(
                    div()
                        .h_flex()
                        .items_center()
                        .gap_2()
                        .flex_wrap()
                        .child(
                            Label::new(format!("{} — {}", profile.title_zh, profile.name))
                                .text_sm()
                                .font_semibold()
                                .text_color(theme.foreground),
                        )
                        .child(subsystem_tags),
                )
                .child(select_btn.on_click(cx.listener(move |this, _, _, cx| {
                    if !this.is_running {
                        this.selected_scenario = sid;
                        cx.notify();
                    }
                }))),
        )
        .child(
            Label::new(profile.description)
                .text_xs()
                .text_color(theme.muted_foreground),
        )
        .child(
            Label::new(format!(
                "Workloads ({}): {}",
                profile.workloads.len(),
                workload_summary
            ))
            .text_xs()
            .text_color(theme.muted_foreground),
        )
}

fn render_batch_form(app: &CaliperApp, cx: &mut Context<CaliperApp>) -> impl IntoElement {
    let theme = cx.theme();
    let mode_label = if app.run_quick_mode {
        "Quick Mode (1 iter, no cooldown)"
    } else {
        "Standard Mode (configured iterations & cooldown)"
    };
    let telemetry_label = if app.run_enable_telemetry {
        "Live Telemetry Enabled (PDH + GPU)"
    } else {
        "Live Telemetry Disabled"
    };

    surface_card(cx)
        .child(section_title("Batch Metadata & Run Options", cx))
        .child(
            div()
                .h_flex()
                .gap_4()
                .child(
                    div()
                        .v_flex()
                        .flex_1()
                        .gap_1()
                        .child(
                            Label::new("Batch Label")
                                .text_xs()
                                .text_color(theme.muted_foreground),
                        )
                        .child(
                            Input::new(&app.label_input)
                                .small()
                                .disabled(app.is_running),
                        ),
                )
                .child(
                    div()
                        .v_flex()
                        .flex_1()
                        .gap_1()
                        .child(
                            Label::new("Tags (comma-separated)")
                                .text_xs()
                                .text_color(theme.muted_foreground),
                        )
                        .child(Input::new(&app.tags_input).small().disabled(app.is_running)),
                ),
        )
        .child(
            div()
                .v_flex()
                .gap_1()
                .child(
                    Label::new("Notes")
                        .text_xs()
                        .text_color(theme.muted_foreground),
                )
                .child(
                    Input::new(&app.notes_input)
                        .small()
                        .disabled(app.is_running),
                ),
        )
        .child(
            div()
                .h_flex()
                .items_center()
                .justify_between()
                .gap_4()
                .flex_wrap()
                .pt_2()
                .child(
                    div()
                        .h_flex()
                        .items_center()
                        .gap_6()
                        .flex_wrap()
                        .child(
                            Switch::new("run-quick-switch")
                                .small()
                                .checked(app.run_quick_mode)
                                .disabled(app.is_running)
                                .label(mode_label)
                                .on_click(cx.listener(|this, checked: &bool, _, cx| {
                                    this.run_quick_mode = *checked;
                                    cx.notify();
                                })),
                        )
                        .child(
                            Switch::new("run-telemetry-switch")
                                .small()
                                .checked(app.run_enable_telemetry)
                                .disabled(app.is_running)
                                .label(telemetry_label)
                                .on_click(cx.listener(|this, checked: &bool, _, cx| {
                                    this.run_enable_telemetry = *checked;
                                    cx.notify();
                                })),
                        ),
                )
                .child(
                    Button::new("start-benchmark-btn")
                        .primary()
                        .disabled(app.is_running)
                        .label(if app.is_running {
                            "Running Benchmark..."
                        } else {
                            "Start Benchmark"
                        })
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.start_benchmark(cx);
                        })),
                ),
        )
}

fn render_execution_panel(app: &CaliperApp, cx: &App) -> impl IntoElement {
    let theme = cx.theme();
    let progress = compute_run_progress(
        app.run_current_workload.as_deref(),
        app.run_step,
        app.run_total,
        app.is_running,
        app.run_completed,
    );
    let telemetry_line = format_compact_telemetry_bar(
        app.live_telemetry.as_ref(),
        app.run_enable_telemetry,
        app.is_running,
    );

    let mut card = surface_card(cx)
        .child(
            div()
                .h_flex()
                .items_center()
                .justify_between()
                .gap_2()
                .child(section_title("Execution Progress & Telemetry", cx))
                .child(
                    Tag::secondary()
                        .small()
                        .outline()
                        .child(progress.step_label),
                ),
        )
        .child(Progress::new("run-progress-bar").value(progress.percent))
        .child(
            Label::new(progress.status_text)
                .text_xs()
                .text_color(theme.foreground),
        )
        .child(
            div()
                .px_3()
                .py_2()
                .rounded_md()
                .bg(theme.background)
                .border_1()
                .border_color(theme.border)
                .child(
                    Label::new(telemetry_line)
                        .text_xs()
                        .text_color(theme.muted_foreground),
                ),
        );

    if let Some(ref notice) = app.last_saved_notice {
        card = card.child(
            Label::new(notice.clone())
                .text_xs()
                .text_color(theme.success),
        );
    }
    if let Some(ref err) = app.last_run_error {
        card = card.child(Label::new(err.clone()).text_xs().text_color(theme.danger));
    }

    card
}

fn render_completed_summary(
    batch: &BenchmarkBatch,
    cx: &mut Context<CaliperApp>,
) -> impl IntoElement {
    let theme = cx.theme();
    let score_txt = batch
        .composite_score
        .map_or_else(|| "n/a".into(), |s| format!("{s:.1} pts"));

    let mut rows = div().v_flex().gap_2();
    for res in &batch.results {
        rows = rows.child(render_result_row(res, cx));
    }

    let mut card = surface_card(cx)
        .child(
            div()
                .h_flex()
                .items_center()
                .justify_between()
                .gap_4()
                .child(
                    div()
                        .v_flex()
                        .gap_1()
                        .child(section_title(format!("Latest Result: {}", batch.label), cx))
                        .child(
                            Label::new(format!(
                                "Batch {} · Composite Score: {}",
                                batch.id, score_txt
                            ))
                            .text_xs()
                            .text_color(theme.muted_foreground),
                        ),
                )
                .child(
                    Button::new("run-open-compare-btn")
                        .primary()
                        .small()
                        .label("Compare Results")
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.active_tab = ActiveTab::Compare;
                            cx.notify();
                        })),
                ),
        )
        .child(rows);

    if !batch.warnings.is_empty() {
        let mut warns = div().v_flex().gap_1().pt_2();
        for w in &batch.warnings {
            warns = warns.child(
                Label::new(format!("Warning: {w}"))
                    .text_xs()
                    .text_color(theme.warning),
            );
        }
        card = card.child(warns);
    }

    card
}

fn render_result_row(res: &WorkloadResult, cx: &App) -> impl IntoElement {
    let theme = cx.theme();
    let verify_tag = match &res.verification {
        VerificationStatus::Passed { .. } => Tag::success().small().child("PASS"),
        VerificationStatus::Failed { .. } => Tag::danger().small().child("FAIL"),
        VerificationStatus::NotApplicable => Tag::secondary().small().outline().child("N/A"),
    };

    div()
        .h_flex()
        .items_center()
        .justify_between()
        .gap_3()
        .px_3()
        .py_2()
        .rounded_md()
        .bg(theme.background)
        .border_1()
        .border_color(theme.border)
        .child(
            div()
                .h_flex()
                .items_center()
                .gap_2()
                .child(
                    Tag::secondary()
                        .small()
                        .outline()
                        .child(res.subsystem.display_name()),
                )
                .child(
                    Label::new(res.display_name.clone())
                        .text_xs()
                        .font_semibold()
                        .text_color(theme.foreground),
                ),
        )
        .child(
            div()
                .h_flex()
                .items_center()
                .gap_3()
                .child(
                    Label::new(format_metric(res.summary.primary(), res.unit))
                        .text_xs()
                        .font_semibold()
                        .text_color(theme.foreground),
                )
                .child(
                    Label::new(format!(
                        "{:.0} pts · CV {:.1}% · {} ms",
                        res.normalized_score, res.summary.cv_percent, res.duration_ms
                    ))
                    .text_xs()
                    .text_color(theme.muted_foreground),
                )
                .child(verify_tag),
        )
}
