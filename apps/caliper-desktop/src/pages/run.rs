use crate::app::{ActiveTab, CaliperApp, NoticeTone, SelectedRunTarget};
use crate::ui::{
    Lang, caption, card, divider, field, format_short_timestamp, page, page_header, t, tf,
};
use caliper_core::{
    BenchmarkBatch, CustomPreset, ScenarioProfile, VerificationStatus, WorkloadResult,
    builtin_scenarios,
};
use caliper_view_logic::{
    batch_display_scenario, compute_run_progress, format_compact_telemetry_bar,
    format_metric_localized, format_points_number, format_preset_subtitle, scenario_description,
    scenario_title, workload_name,
};
use gpui_kit::component::button::*;
use gpui_kit::component::input::Input;
use gpui_kit::component::progress::Progress;
use gpui_kit::component::switch::Switch;
use gpui_kit::component::{IconName, *};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

pub fn render(app: &CaliperApp, cx: &mut Context<CaliperApp>) -> impl IntoElement {
    let lang = app.lang;
    let mut col = page()
        .child(page_header(t(lang, "Run Benchmark"), None, cx))
        .child(render_scenarios(app, cx))
        .child(render_batch_form(app, cx));

    if app.is_running || app.run_completed {
        col = col.child(render_progress(app, cx));
    } else if !app.run_notices.is_empty() {
        col = col.child(render_idle_notices(app, cx));
    }
    if let Some(ref batch) = app.last_completed_batch {
        col = col.child(render_result(lang, batch, cx));
    }
    col
}

fn render_idle_notices(app: &CaliperApp, cx: &App) -> impl IntoElement {
    let lang = app.lang;
    let theme = cx.theme();
    let mut box_div = div().v_flex().gap_1().px_1();
    for notice in &app.run_notices {
        let color = match notice.tone {
            NoticeTone::Error => theme.danger,
            NoticeTone::Warning => theme.warning,
            NoticeTone::Success => theme.success,
            NoticeTone::Info => theme.muted_foreground,
        };
        box_div = box_div.child(div().text_xs().text_color(color).child(notice.render(lang)));
    }
    box_div
}

fn render_scenarios(app: &CaliperApp, cx: &mut Context<CaliperApp>) -> impl IntoElement {
    let lang = app.lang;
    let mut list = div().v_flex().gap_1();
    for (idx, profile) in builtin_scenarios().into_iter().enumerate() {
        list = list.child(render_scenario_row(app, idx, profile, cx));
    }

    let header = div()
        .h_flex()
        .items_center()
        .justify_between()
        .gap_2()
        .child(caption(t(lang, "Scenario"), cx))
        .child(
            Button::new("run-new-preset-btn")
                .ghost()
                .xsmall()
                .icon(IconName::Plus)
                .disabled(app.is_running)
                .label(t(lang, "New preset"))
                .on_click(cx.listener(|this, _, window, cx| {
                    this.open_new_preset_editor(window, cx);
                })),
        );

    let mut body = card(cx).gap_2().child(header).child(list);

    if !app.custom_presets.is_empty() {
        let mut custom_list = div().v_flex().gap_1();
        for (idx, preset) in app.custom_presets.iter().enumerate() {
            custom_list = custom_list.child(render_custom_preset_row(app, idx, preset, cx));
        }
        body = body
            .child(divider(cx))
            .child(caption(t(lang, "Custom presets"), cx))
            .child(custom_list);
    }

    body
}

fn render_scenario_row(
    app: &CaliperApp,
    idx: usize,
    profile: ScenarioProfile,
    cx: &mut Context<CaliperApp>,
) -> impl IntoElement {
    let lang = app.lang;
    let theme = cx.theme();
    let selected = app.selected_run_target == SelectedRunTarget::Builtin(profile.id);
    let (primary, border, fg, muted, hover_bg) = (
        theme.primary,
        theme.border,
        theme.foreground,
        theme.muted_foreground,
        theme.muted.opacity(0.5),
    );
    let sid = profile.id;
    let disabled = app.is_running;

    let radio = div()
        .flex_none()
        .size(px(14.0))
        .rounded_full()
        .border_1()
        .border_color(if selected { primary } else { border })
        .h_flex()
        .items_center()
        .justify_center()
        .when(selected, |d| {
            d.child(div().size(px(6.0)).rounded_full().bg(primary))
        });

    let mut select_area = div()
        .id(("scenario-row", idx))
        .h_flex()
        .flex_1()
        .min_w_0()
        .items_center()
        .gap_3()
        .child(radio)
        .child(
            div()
                .v_flex()
                .flex_1()
                .min_w_0()
                .gap_0p5()
                .child(
                    div()
                        .text_sm()
                        .font_medium()
                        .text_color(fg)
                        .child(scenario_title(lang, profile.id)),
                )
                .child(
                    div()
                        .text_xs()
                        .text_color(muted)
                        .truncate()
                        .child(scenario_description(lang, profile.id)),
                ),
        )
        .child(div().flex_none().text_xs().text_color(muted).child(tf(
            lang,
            "{0} tests",
            &[&profile.workloads.len()],
        )));
    if !disabled {
        select_area = select_area
            .cursor_pointer()
            .on_click(cx.listener(move |this, _, _, cx| {
                if !this.is_running {
                    this.selected_run_target = SelectedRunTarget::Builtin(sid);
                    cx.notify();
                }
            }));
    }

    let row = div()
        .h_flex()
        .items_center()
        .gap_2()
        .px_3()
        .py(px(9.0))
        .rounded_md()
        .border_1()
        .child(select_area)
        .child(
            Button::new(("scenario-clone-btn", idx))
                .ghost()
                .xsmall()
                .icon(IconName::Copy)
                .disabled(disabled)
                .tooltip(t(lang, "Clone as custom preset"))
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.clone_builtin_scenario_to_preset(sid, window, cx);
                })),
        );
    if selected {
        row.bg(primary.opacity(0.08))
            .border_color(primary.opacity(0.45))
    } else {
        row.border_color(transparent_black())
            .hover(move |s| s.bg(hover_bg))
    }
}

fn render_custom_preset_row(
    app: &CaliperApp,
    idx: usize,
    preset: &CustomPreset,
    cx: &mut Context<CaliperApp>,
) -> impl IntoElement {
    let lang = app.lang;
    let theme = cx.theme();
    let selected = app.selected_run_target == SelectedRunTarget::CustomPreset(preset.id.clone());
    let is_pending_delete = app.pending_delete_preset_id.as_deref() == Some(preset.id.as_str());
    let (primary, border, fg, muted, hover_bg) = (
        theme.primary,
        theme.border,
        theme.foreground,
        theme.muted_foreground,
        theme.muted.opacity(0.5),
    );
    let disabled = app.is_running;
    let id_select = preset.id.clone();
    let id_edit = preset.id.clone();
    let id_del = preset.id.clone();
    let id_confirm = preset.id.clone();

    let radio = div()
        .flex_none()
        .size(px(14.0))
        .rounded_full()
        .border_1()
        .border_color(if selected { primary } else { border })
        .h_flex()
        .items_center()
        .justify_center()
        .when(selected, |d| {
            d.child(div().size(px(6.0)).rounded_full().bg(primary))
        });

    let mut select_area = div()
        .id(("custom-preset-row", idx))
        .h_flex()
        .flex_1()
        .min_w_0()
        .items_center()
        .gap_3()
        .child(radio)
        .child(
            div()
                .v_flex()
                .flex_1()
                .min_w_0()
                .gap_0p5()
                .child(
                    div()
                        .text_sm()
                        .font_medium()
                        .text_color(fg)
                        .truncate()
                        .child(preset.name.clone()),
                )
                .child(
                    div()
                        .text_xs()
                        .text_color(muted)
                        .truncate()
                        .child(format_preset_subtitle(lang, preset)),
                ),
        )
        .child(div().flex_none().text_xs().text_color(muted).child(tf(
            lang,
            "{0} tests",
            &[&preset.workloads.len()],
        )));
    if !disabled {
        select_area = select_area
            .cursor_pointer()
            .on_click(cx.listener(move |this, _, _, cx| {
                if !this.is_running {
                    this.selected_run_target = SelectedRunTarget::CustomPreset(id_select.clone());
                    cx.notify();
                }
            }));
    }

    let mut actions = div().h_flex().flex_none().items_center().gap_0p5();
    if is_pending_delete {
        actions = actions
            .child(
                Button::new(("preset-confirm-del", idx))
                    .danger()
                    .xsmall()
                    .disabled(disabled)
                    .label(t(lang, "Delete"))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.confirm_delete_preset(id_confirm.clone(), cx);
                    })),
            )
            .child(
                Button::new(("preset-cancel-del", idx))
                    .ghost()
                    .xsmall()
                    .label(t(lang, "Cancel"))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.cancel_delete_preset(cx);
                    })),
            );
    } else {
        actions = actions
            .child(
                Button::new(("preset-edit-btn", idx))
                    .ghost()
                    .xsmall()
                    .icon(IconName::Settings2)
                    .disabled(disabled)
                    .tooltip(t(lang, "Edit preset"))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.open_edit_preset_editor(&id_edit, window, cx);
                    })),
            )
            .child(
                Button::new(("preset-del-btn", idx))
                    .ghost()
                    .xsmall()
                    .icon(IconName::Delete)
                    .disabled(disabled)
                    .tooltip(t(lang, "Delete preset"))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.request_delete_preset(id_del.clone(), cx);
                    })),
            );
    }

    let row = div()
        .h_flex()
        .items_center()
        .gap_2()
        .px_3()
        .py(px(9.0))
        .rounded_md()
        .border_1()
        .child(select_area)
        .child(actions);

    if selected {
        row.bg(primary.opacity(0.08))
            .border_color(primary.opacity(0.45))
    } else {
        row.border_color(transparent_black())
            .hover(move |s| s.bg(hover_bg))
    }
}

fn render_batch_form(app: &CaliperApp, cx: &mut Context<CaliperApp>) -> impl IntoElement {
    let lang = app.lang;
    card(cx)
        .child(
            div()
                .h_flex()
                .gap_4()
                .child(field(
                    t(lang, "Batch name"),
                    Input::new(&app.label_input)
                        .small()
                        .disabled(app.is_running),
                    cx,
                ))
                .child(field(
                    t(lang, "Tags"),
                    Input::new(&app.tags_input).small().disabled(app.is_running),
                    cx,
                )),
        )
        .child(field(
            t(lang, "Notes"),
            Input::new(&app.notes_input)
                .small()
                .disabled(app.is_running),
            cx,
        ))
        .child(divider(cx))
        .child(
            div()
                .h_flex()
                .items_center()
                .justify_between()
                .gap_4()
                .child(
                    div()
                        .h_flex()
                        .items_center()
                        .gap_6()
                        .child(
                            Switch::new("run-quick-switch")
                                .small()
                                .checked(app.run_quick_mode)
                                .disabled(app.is_running)
                                .label(t(lang, "Quick mode"))
                                .tooltip(t(lang, "1 iteration, no cooldown"))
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
                                .label(t(lang, "Live telemetry"))
                                .on_click(cx.listener(|this, checked: &bool, _, cx| {
                                    this.run_enable_telemetry = *checked;
                                    cx.notify();
                                })),
                        ),
                )
                .child(
                    Button::new("start-benchmark-btn")
                        .primary()
                        .icon(IconName::Play)
                        .loading(app.is_running)
                        .disabled(app.is_running)
                        .label(if app.is_running {
                            t(lang, "Running…")
                        } else {
                            t(lang, "Start")
                        })
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.start_benchmark(cx);
                        })),
                ),
        )
}

fn render_progress(app: &CaliperApp, cx: &App) -> impl IntoElement {
    let lang = app.lang;
    let theme = cx.theme();
    let progress = compute_run_progress(
        lang,
        app.run_current_workload.as_deref(),
        app.run_step,
        app.run_total,
        app.is_running,
        app.run_completed,
    );
    let telemetry_line = format_compact_telemetry_bar(
        lang,
        app.live_telemetry.as_ref(),
        app.run_enable_telemetry,
        app.is_running,
    );

    let mut body = card(cx)
        .gap_3()
        .child(
            div()
                .h_flex()
                .items_center()
                .justify_between()
                .gap_3()
                .child(
                    div()
                        .text_sm()
                        .font_medium()
                        .text_color(theme.foreground)
                        .child(progress.status_text),
                )
                .child(caption(progress.step_label, cx)),
        )
        .child(Progress::new("run-progress-bar").value(progress.percent))
        .child(caption(telemetry_line, cx));

    for notice in &app.run_notices {
        let color = match notice.tone {
            NoticeTone::Error => theme.danger,
            NoticeTone::Warning => theme.warning,
            NoticeTone::Success => theme.success,
            NoticeTone::Info => theme.muted_foreground,
        };
        body = body.child(div().text_xs().text_color(color).child(notice.render(lang)));
    }
    body
}

fn render_result(
    lang: Lang,
    batch: &BenchmarkBatch,
    cx: &mut Context<CaliperApp>,
) -> impl IntoElement {
    let theme = cx.theme();
    let (fg, muted, warning) = (theme.foreground, theme.muted_foreground, theme.warning);
    let score = batch
        .composite_score
        .map_or_else(|| "—".to_string(), format_points_number);

    let header = div()
        .h_flex()
        .items_center()
        .justify_between()
        .gap_4()
        .child(
            div()
                .v_flex()
                .min_w_0()
                .gap_1()
                .child(
                    div()
                        .text_base()
                        .font_semibold()
                        .text_color(fg)
                        .truncate()
                        .child(batch.label.clone()),
                )
                .child(caption(
                    format!(
                        "{} · {}",
                        batch_display_scenario(batch, lang),
                        format_short_timestamp(&batch.created_at_utc)
                    ),
                    cx,
                )),
        )
        .child(
            div()
                .v_flex()
                .flex_none()
                .items_end()
                .child(div().text_3xl().font_semibold().text_color(fg).child(score))
                .child(caption(t(lang, "Composite score"), cx)),
        );

    let head = |label: &'static str| div().text_xs().text_color(muted).child(label);
    let mut table = div().v_flex().child(
        div()
            .h_flex()
            .gap_3()
            .pb_2()
            .child(head(t(lang, "Test")).flex_1())
            .child(head(t(lang, "Result")).w(px(130.0)).text_right())
            .child(head(t(lang, "Score")).w(px(64.0)).text_right())
            .child(head(t(lang, "CV")).w(px(56.0)).text_right())
            .child(head(t(lang, "Check")).w(px(44.0)).text_center()),
    );
    for res in &batch.results {
        table = table
            .child(divider(cx))
            .child(render_result_row(lang, res, cx));
    }

    let mut body = card(cx).child(header).child(table);

    let mut footer = div()
        .h_flex()
        .items_center()
        .justify_between()
        .gap_3()
        .child(div());
    if !batch.warnings.is_empty() {
        let detail = batch.warnings.join("\n");
        footer = footer.child(
            div()
                .id("run-warnings")
                .text_xs()
                .text_color(warning)
                .child(tf(lang, "{0} run notes", &[&batch.warnings.len()]))
                .tooltip(move |window, cx| {
                    gpui_kit::component::tooltip::Tooltip::new(detail.clone()).build(window, cx)
                }),
        );
    }
    footer = footer.child(
        Button::new("run-open-compare-btn")
            .outline()
            .small()
            .label(t(lang, "Compare results"))
            .on_click(cx.listener(|this, _, _, cx| {
                this.set_active_tab(ActiveTab::Compare, cx);
            })),
    );
    body = body.child(footer);
    body
}

fn render_result_row(lang: Lang, res: &WorkloadResult, cx: &App) -> impl IntoElement {
    let theme = cx.theme();
    let (check, check_color) = match &res.verification {
        VerificationStatus::Passed { .. } => ("✓", theme.success),
        VerificationStatus::Failed { .. } => ("✗", theme.danger),
        VerificationStatus::NotApplicable => ("—", theme.muted_foreground),
    };
    let cv_color = if res.summary.cv_percent > 2.5 {
        theme.warning
    } else {
        theme.muted_foreground
    };

    div()
        .h_flex()
        .items_center()
        .gap_3()
        .py_2()
        .text_sm()
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .text_color(theme.foreground)
                .child(workload_name(lang, &res.workload_id, &res.display_name).to_string()),
        )
        .child(
            div()
                .w(px(130.0))
                .text_right()
                .text_color(theme.foreground)
                .child(format_metric_localized(
                    lang,
                    res.summary.primary(),
                    res.unit,
                )),
        )
        .child(
            div()
                .w(px(64.0))
                .text_right()
                .font_medium()
                .text_color(theme.foreground)
                .child(format_points_number(res.normalized_score)),
        )
        .child(
            div()
                .w(px(56.0))
                .text_right()
                .text_xs()
                .text_color(cv_color)
                .child(format!("{:.1}%", res.summary.cv_percent)),
        )
        .child(
            div()
                .w(px(44.0))
                .text_center()
                .text_color(check_color)
                .child(check),
        )
}
