use crate::app::{CaliperApp, NoticeTone, ROUNDS_PRESETS, RunModeChoice};
use crate::ui::{
    Lang, SegmentItem, caption, card, chip, divider, field, page, page_header, segmented, t, tf,
};
use caliper_core::{CustomPreset, STRESS_MINUTE_PRESETS, StressIntensity, StressTarget};
use caliper_view_logic::format_preset_subtitle;
use gpui_kit::component::button::*;
use gpui_kit::component::input::Input;
use gpui_kit::component::switch::Switch;
use gpui_kit::component::{IconName, *};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

pub fn render(app: &CaliperApp, cx: &mut Context<CaliperApp>) -> impl IntoElement {
    let lang = app.lang;
    let is_stress = app.run_mode == RunModeChoice::Stress;

    let mut col = page()
        .child(page_header(t(lang, "Run Benchmark"), None, cx))
        .child(render_mode_bar(app, cx));

    if is_stress {
        col = col
            .child(render_stress_setup_card(app, cx))
            .child(render_run_launch_card(app, true, cx));
    } else {
        col = col
            .child(render_presets_card(app, cx))
            .child(render_run_launch_card(app, false, cx));
    }

    if !app.run_notices.is_empty() {
        col = col.child(render_idle_notices(app, cx));
    }
    col
}

fn render_mode_bar(app: &CaliperApp, cx: &mut Context<CaliperApp>) -> impl IntoElement {
    let lang = app.lang;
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
    div()
        .h_flex()
        .flex_wrap()
        .items_center()
        .justify_between()
        .gap_3()
        .child(mode_ctl)
        .child(caption(mode_description(lang, app.run_mode), cx))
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

fn stress_target_description(lang: Lang, target: StressTarget) -> &'static str {
    match target {
        StressTarget::Cpu => t(
            lang,
            "Sustained FP64 SIMD burn with continuous self-checks.",
        ),
        StressTarget::Gpu => t(lang, "Continuous FP32 FMA compute burn on the GPU."),
        StressTarget::CpuGpu => t(
            lang,
            "CPU and GPU at full load together for worst-case heat and power.",
        ),
    }
}

fn stress_intensity_description(lang: Lang, intensity: StressIntensity) -> &'static str {
    match intensity {
        StressIntensity::Standard => t(
            lang,
            "Heavy AVX2 all-core load for cooler, thermal paste, and fan-curve comparisons.",
        ),
        StressIntensity::Maximum => t(
            lang,
            "Widest SIMD (AVX-512) FMA burn to saturate PPT limits and validate overclock stability.",
        ),
        StressIntensity::Thermal => t(
            lang,
            "All-core L1-resident SIMD rotation saturating PPT ceiling to test 95 °C full-core cooling capacity.",
        ),
        StressIntensity::Hotspot => t(
            lang,
            "Concentrated single-CCD L1 rotation at high boost voltage for 95 °C hotspot and thermal-interface testing.",
        ),
    }
}

fn render_stress_setup_card(app: &CaliperApp, cx: &mut Context<CaliperApp>) -> impl IntoElement {
    let lang = app.lang;
    let theme = cx.theme();
    let (primary, border, fg, muted, hover_bg, danger_color) = (
        theme.primary,
        theme.border,
        theme.foreground,
        theme.muted_foreground,
        theme.muted.opacity(0.45),
        theme.danger,
    );
    let disabled = app.is_running;

    let mut targets = div().h_flex().flex_wrap().gap_2p5().w_full();
    for (idx, target) in StressTarget::ALL.into_iter().enumerate() {
        let selected = app.stress_target == target;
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

        let mut tile = div()
            .id(("stress-target-card", idx))
            .v_flex()
            .flex_1()
            .min_w(px(210.0))
            .gap_1p5()
            .px_3p5()
            .py_3()
            .rounded_md()
            .border_1()
            .child(
                div().h_flex().items_center().gap_2().child(radio).child(
                    div()
                        .text_sm()
                        .font_semibold()
                        .text_color(fg)
                        .child(t(lang, target.label())),
                ),
            )
            .child(
                div()
                    .text_xs()
                    .text_color(muted)
                    .child(stress_target_description(lang, target)),
            );

        if !disabled {
            tile = tile
                .cursor_pointer()
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.set_stress_target(target, cx);
                }));
        }
        let styled = if selected {
            tile.bg(linear_gradient(
                180.0,
                linear_color_stop(primary.opacity(0.14), 0.0),
                linear_color_stop(primary.opacity(0.04), 1.0),
            ))
            .border_color(primary.opacity(0.55))
            .shadow_xs()
        } else {
            tile.border_color(border.opacity(0.65))
                .hover(move |s| s.bg(hover_bg).border_color(primary.opacity(0.35)))
        };
        targets = targets.child(styled);
    }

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

    let mut body = card(cx)
        .gap_3()
        .child(caption(t(lang, "Stress target"), cx))
        .child(targets);

    if app.stress_target.includes_cpu() {
        let mut tiers = div().v_flex().gap_2p5().w_full();
        for (row_idx, chunk) in StressIntensity::ALL.chunks(2).enumerate() {
            let mut row = div().h_flex().gap_2p5().w_full();
            for (col_idx, &tier) in chunk.iter().enumerate() {
                let idx = row_idx * 2 + col_idx;
                row = row.child(render_stress_intensity_tile(app, idx, tier, disabled, cx));
            }
            tiers = tiers.child(row);
        }
        body = body
            .child(divider(cx))
            .child(caption(t(lang, "CPU intensity"), cx))
            .child(tiers);
    }

    body = body.child(divider(cx)).child(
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
                        .disabled(disabled),
                    cx,
                )),
            )
            .child(quick_chips),
    );

    if let Some(err_key) = app.run_mode_error {
        body = body.child(
            div()
                .text_xs()
                .text_color(danger_color)
                .child(t(lang, err_key)),
        );
    }
    body
}

fn render_stress_intensity_tile(
    app: &CaliperApp,
    idx: usize,
    tier: StressIntensity,
    disabled: bool,
    cx: &mut Context<CaliperApp>,
) -> impl IntoElement {
    let lang = app.lang;
    let theme = cx.theme();
    let (fg, muted, border, primary, hover_bg) = (
        theme.foreground,
        theme.muted_foreground,
        theme.border,
        theme.primary,
        theme.muted.opacity(0.45),
    );
    let selected = app.stress_intensity == tier;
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

    let mut tile = div()
        .id(("stress-intensity-card", idx))
        .v_flex()
        .flex_1()
        .min_w_0()
        .gap_1()
        .px_3p5()
        .py_2p5()
        .rounded_md()
        .border_1()
        .child(
            div().h_flex().items_center().gap_2().child(radio).child(
                div()
                    .text_sm()
                    .font_semibold()
                    .text_color(fg)
                    .child(t(lang, tier.label())),
            ),
        )
        .child(
            div()
                .text_xs()
                .text_color(muted)
                .child(stress_intensity_description(lang, tier)),
        );

    if !disabled {
        tile = tile
            .cursor_pointer()
            .on_click(cx.listener(move |this, _, _, cx| {
                this.set_stress_intensity(tier, cx);
            }));
    }
    if selected {
        tile.bg(linear_gradient(
            180.0,
            linear_color_stop(primary.opacity(0.14), 0.0),
            linear_color_stop(primary.opacity(0.04), 1.0),
        ))
        .border_color(primary.opacity(0.55))
        .shadow_xs()
    } else {
        tile.border_color(border.opacity(0.65))
            .hover(move |s| s.bg(hover_bg).border_color(primary.opacity(0.35)))
    }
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
        row.bg(primary.opacity(0.09))
            .border_color(primary.opacity(0.5))
            .shadow_xs()
    } else {
        row.border_color(transparent_black())
            .hover(move |s| s.bg(hover_bg).border_color(border.opacity(0.45)))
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
            "Keeps the CPU, the GPU, or both at continuous full load with bit-exact self-checks to validate cooling and overclock stability.",
        ),
    }
}

fn render_run_launch_card(
    app: &CaliperApp,
    is_stress: bool,
    cx: &mut Context<CaliperApp>,
) -> impl IntoElement {
    let lang = app.lang;
    let danger_color = cx.theme().danger;
    let mut body = card(cx);

    if !is_stress && app.run_mode == RunModeChoice::Rounds {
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
        let mut rounds_box = div().v_flex().gap_2().child(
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
        if let Some(err_key) = app.run_mode_error {
            rounds_box = rounds_box.child(
                div()
                    .text_xs()
                    .text_color(danger_color)
                    .child(t(lang, err_key)),
            );
        }
        body = body.child(rounds_box).child(divider(cx));
    }

    let can_start = !app.is_running && (is_stress || app.selected_preset_id.is_some());
    let start_label = if app.is_running {
        t(lang, "Running…")
    } else if is_stress {
        t(lang, "Start stress test")
    } else {
        t(lang, "Start")
    };

    body.child(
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
                    .label(start_label)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.start_benchmark(cx);
                    })),
            ),
    )
}
