use crate::app::{CaliperApp, NoticeTone, ROUNDS_PRESETS, RunModeChoice, STRESS_MINUTE_PRESETS};
use crate::ui::{
    Lang, SegmentItem, caption, card, chip, divider, field, page, page_header, segmented, t, tf,
};
use caliper_core::CustomPreset;
use caliper_view_logic::format_preset_subtitle;
use gpui_kit::component::button::*;
use gpui_kit::component::input::Input;
use gpui_kit::component::switch::Switch;
use gpui_kit::component::{IconName, *};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

pub fn render(app: &CaliperApp, cx: &mut Context<CaliperApp>) -> impl IntoElement {
    let lang = app.lang;
    let mut col = page()
        .child(page_header(t(lang, "Run Benchmark"), None, cx))
        .child(render_presets_card(app, cx))
        .child(render_run_config(app, cx));

    if !app.run_notices.is_empty() {
        col = col.child(render_idle_notices(app, cx));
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

fn render_presets_card(app: &CaliperApp, cx: &mut Context<CaliperApp>) -> impl IntoElement {
    let lang = app.lang;
    let header = div()
        .h_flex()
        .items_center()
        .justify_between()
        .gap_2()
        .child(caption(t(lang, "My presets"), cx))
        .child(
            Button::new("run-new-preset-btn")
                .outline()
                .xsmall()
                .icon(IconName::Plus)
                .disabled(app.is_running)
                .label(t(lang, "New preset"))
                .on_click(cx.listener(|this, _, window, cx| {
                    this.open_new_preset_editor(window, cx);
                })),
        );

    if app.custom_presets.is_empty() {
        return card(cx)
            .gap_3()
            .child(header)
            .child(caption(
                t(
                    lang,
                    "Create a preset to start. Pick a built-in template or start from scratch.",
                ),
                cx,
            ))
            .child(
                div().h_flex().child(
                    Button::new("run-empty-new-preset-btn")
                        .primary()
                        .small()
                        .icon(IconName::Plus)
                        .disabled(app.is_running)
                        .label(t(lang, "New preset"))
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.open_new_preset_editor(window, cx);
                        })),
                ),
            );
    }

    let mut list = div().v_flex().gap_1();
    for (idx, preset) in app.custom_presets.iter().enumerate() {
        list = list.child(render_preset_row(app, idx, preset, cx));
    }

    card(cx).gap_2().child(header).child(list)
}

fn render_preset_row(
    app: &CaliperApp,
    idx: usize,
    preset: &CustomPreset,
    cx: &mut Context<CaliperApp>,
) -> impl IntoElement {
    let lang = app.lang;
    let theme = cx.theme();
    let selected = app.selected_preset_id.as_deref() == Some(preset.id.as_str());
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
                this.select_preset(id_select.clone(), cx);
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

fn mode_description(lang: Lang, mode: RunModeChoice) -> &'static str {
    match mode {
        RunModeChoice::Quick => t(
            lang,
            "One measured round per test with lighter workloads for a fast sanity check.",
        ),
        RunModeChoice::Standard => t(lang, "Uses the preset's own rounds and cooldown."),
        RunModeChoice::Rounds => t(
            lang,
            "More rounds reduce noise and reveal run-to-run drift.",
        ),
        RunModeChoice::Stress => t(
            lang,
            "Loops the whole preset with no cooldown until time runs out, exposing heat soak and sustained clocks.",
        ),
    }
}

fn render_run_config(app: &CaliperApp, cx: &mut Context<CaliperApp>) -> impl IntoElement {
    let lang = app.lang;
    let danger_color = cx.theme().danger;
    let mode_items = RunModeChoice::ALL
        .iter()
        .map(|m| SegmentItem::new(m.label(lang), app.run_mode == *m))
        .collect();
    let mode_ctl = segmented(
        "run-mode-seg",
        mode_items,
        |this: &mut CaliperApp, idx, _, cx| {
            this.set_run_mode(RunModeChoice::ALL[idx], cx);
        },
        cx,
    );

    let mut mode_section = div()
        .v_flex()
        .gap_2()
        .child(caption(t(lang, "Run mode"), cx))
        .child(div().h_flex().flex_wrap().child(mode_ctl))
        .child(caption(mode_description(lang, app.run_mode), cx));

    if app.run_mode == RunModeChoice::Rounds {
        let cur_raw = app.rounds_input.read(cx).value().trim().to_string();
        let mut quick_chips = div().h_flex().items_center().gap_1p5().flex_wrap();
        for &r in &ROUNDS_PRESETS {
            let active = cur_raw == r.to_string();
            quick_chips = quick_chips.child(
                chip(
                    ("run-rounds-chip", r as usize),
                    tf(lang, "{0}×", &[&r]),
                    active,
                    cx,
                )
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.set_rounds_value(r, window, cx);
                })),
            );
        }
        mode_section = mode_section.child(
            div()
                .h_flex()
                .flex_wrap()
                .items_end()
                .gap_3()
                .child(
                    div().w(px(140.0)).child(field(
                        t(lang, "Rounds per test"),
                        Input::new(&app.rounds_input)
                            .small()
                            .disabled(app.is_running),
                        cx,
                    )),
                )
                .child(quick_chips),
        );
    } else if app.run_mode == RunModeChoice::Stress {
        let cur_raw = app.stress_minutes_input.read(cx).value().trim().to_string();
        let mut quick_chips = div().h_flex().items_center().gap_1p5().flex_wrap();
        for &m in &STRESS_MINUTE_PRESETS {
            let active = cur_raw == m.to_string();
            quick_chips = quick_chips.child(
                chip(
                    ("run-stress-chip", m as usize),
                    tf(lang, "{0} min", &[&m]),
                    active,
                    cx,
                )
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.set_stress_minutes(m, window, cx);
                })),
            );
        }
        mode_section = mode_section.child(
            div()
                .h_flex()
                .flex_wrap()
                .items_end()
                .gap_3()
                .child(
                    div().w(px(140.0)).child(field(
                        t(lang, "Duration (min)"),
                        Input::new(&app.stress_minutes_input)
                            .small()
                            .disabled(app.is_running),
                        cx,
                    )),
                )
                .child(quick_chips),
        );
    }

    if let Some(err_key) = app.run_mode_error {
        mode_section = mode_section.child(
            div()
                .text_xs()
                .text_color(danger_color)
                .child(t(lang, err_key)),
        );
    }

    let can_start = !app.is_running && app.selected_preset_id.is_some();

    card(cx)
        .child(mode_section)
        .child(divider(cx))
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
                    Switch::new("run-telemetry-switch")
                        .small()
                        .checked(app.run_enable_telemetry)
                        .disabled(app.is_running)
                        .label(t(lang, "Live telemetry"))
                        .on_click(cx.listener(|this, checked: &bool, _, cx| {
                            this.run_enable_telemetry = *checked;
                            cx.notify();
                        })),
                )
                .child(
                    Button::new("start-benchmark-btn")
                        .primary()
                        .icon(IconName::Play)
                        .loading(app.is_running)
                        .disabled(!can_start)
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
