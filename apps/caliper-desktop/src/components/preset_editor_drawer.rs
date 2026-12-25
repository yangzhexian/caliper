use crate::app::CaliperApp;
use crate::ui::{Lang, caption, divider, field, t, tf};
use caliper_core::find_scenario;
use caliper_view_logic::{
    ActiveWorkloadEntry, DRAWER_WIDTH, PRESET_TEMPLATE_SCENARIOS, active_workload_catalog,
    compute_normalized_weight_shares, preset_contains_thermal_soak, preset_editor_subsystems,
    scenario_description, scenario_title, subsystem_name, workload_name,
};
use gpui_kit::component::button::*;
use gpui_kit::component::input::Input;
use gpui_kit::component::scroll::ScrollableElement;
use gpui_kit::component::{Icon, IconName, *};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

/// Renders the fixed-width right-hand Custom Preset Editor drawer (Run page).
///
/// New presets start at a template chooser (5 built-in templates or blank preset), then move to
/// the workload/parameter form with a Back button to re-pick a template.
pub fn render(app: &CaliperApp, cx: &mut Context<CaliperApp>) -> AnyElement {
    let lang = app.lang;
    let is_edit = app.preset_editing_id.is_some();
    let template_step = !is_edit && app.preset_template_step;

    let header = render_header(lang, is_edit, template_step, cx).into_any_element();
    let body = if template_step {
        render_template_chooser(lang, cx).into_any_element()
    } else {
        render_form_body(app, cx).into_any_element()
    };
    let footer = render_footer(app, template_step, cx).into_any_element();
    let theme = cx.theme();

    div()
        .v_flex()
        .flex_none()
        .w(px(DRAWER_WIDTH))
        .h_full()
        .bg(theme.sidebar)
        .border_l_1()
        .border_color(theme.sidebar_border)
        .shadow(vec![
            BoxShadow::new(px(-8.0), px(0.0), hsla(0.0, 0.0, 0.0, 0.12)).blur_radius(px(18.0)),
        ])
        .child(header)
        .child(body)
        .child(footer)
        .into_any_element()
}

fn render_header(
    lang: Lang,
    is_edit: bool,
    template_step: bool,
    cx: &mut Context<CaliperApp>,
) -> impl IntoElement {
    let theme = cx.theme();
    let title = if is_edit {
        t(lang, "Edit custom preset")
    } else if template_step {
        t(lang, "Choose a template")
    } else {
        t(lang, "New custom preset")
    };

    let mut left = div().h_flex().items_center().gap_1p5();
    if !is_edit && !template_step {
        left = left.child(
            Button::new("preset-editor-back-btn")
                .ghost()
                .xsmall()
                .label(t(lang, "Back"))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.back_to_template_step(cx);
                })),
        );
    }
    left = left.child(
        div()
            .text_sm()
            .font_semibold()
            .text_color(theme.foreground)
            .child(title),
    );

    div()
        .h_flex()
        .items_center()
        .justify_between()
        .px_4()
        .pt_4()
        .pb_3()
        .border_b_1()
        .border_color(theme.sidebar_border)
        .child(left)
        .child(
            Button::new("preset-editor-close-btn")
                .ghost()
                .small()
                .icon(IconName::Close)
                .tooltip(t(lang, "Close"))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.close_right_drawer(cx);
                })),
        )
}

fn render_template_chooser(lang: Lang, cx: &mut Context<CaliperApp>) -> impl IntoElement {
    let theme = cx.theme();
    let (fg, muted, border, hover_bg, primary) = (
        theme.foreground,
        theme.muted_foreground,
        theme.border,
        theme.muted.opacity(0.55),
        theme.primary,
    );

    let mut list = div()
        .id("preset-template-scroll")
        .flex_1()
        .min_h_0()
        .overflow_y_scrollbar()
        .px_4()
        .py_3()
        .v_flex()
        .gap_2()
        .child(caption(
            t(lang, "Start from a built-in template or a blank preset."),
            cx,
        ));

    for (idx, sid) in PRESET_TEMPLATE_SCENARIOS.into_iter().enumerate() {
        let count = find_scenario(sid).map_or(0, |p| p.workloads.len());
        let item = div()
            .id(("preset-tpl-card", idx))
            .v_flex()
            .gap_1()
            .px_3()
            .py_2p5()
            .rounded_md()
            .border_1()
            .border_color(border.opacity(0.75))
            .cursor_pointer()
            .hover(move |s| s.bg(hover_bg).border_color(primary.opacity(0.45)))
            .child(
                div()
                    .h_flex()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .child(
                        div()
                            .text_sm()
                            .font_medium()
                            .text_color(fg)
                            .child(scenario_title(lang, sid)),
                    )
                    .child(div().flex_none().text_xs().text_color(muted).child(tf(
                        lang,
                        "{0} tests",
                        &[&count],
                    ))),
            )
            .child(
                div()
                    .text_xs()
                    .text_color(muted)
                    .child(scenario_description(lang, sid)),
            )
            .on_click(cx.listener(move |this, _, window, cx| {
                this.apply_builtin_scenario_template(sid, window, cx);
            }));
        list = list.child(item);
    }

    let blank_card = div()
        .id("preset-tpl-blank")
        .v_flex()
        .gap_1()
        .px_3()
        .py_2p5()
        .rounded_md()
        .border_1()
        .border_color(border.opacity(0.75))
        .cursor_pointer()
        .hover(move |s| s.bg(hover_bg).border_color(primary.opacity(0.45)))
        .child(
            div()
                .h_flex()
                .items_center()
                .gap_1p5()
                .text_sm()
                .font_medium()
                .text_color(fg)
                .child(Icon::new(IconName::Plus).xsmall())
                .child(t(lang, "Blank preset")),
        )
        .child(
            div()
                .text_xs()
                .text_color(muted)
                .child(t(lang, "Start from scratch and pick tests yourself.")),
        )
        .on_click(cx.listener(|this, _, window, cx| {
            this.start_blank_preset(window, cx);
        }));

    list.child(divider(cx)).child(blank_card)
}

fn render_form_body(app: &CaliperApp, cx: &mut Context<CaliperApp>) -> impl IntoElement {
    let lang = app.lang;
    let has_soak = preset_contains_thermal_soak(&app.preset_draft_workloads);
    let shares = compute_normalized_weight_shares(&app.preset_draft_workloads);
    let catalog = active_workload_catalog();

    let mut params_row = div()
        .h_flex()
        .gap_2p5()
        .child(field(
            t(lang, "Iterations"),
            Input::new(&app.preset_iters_input).small(),
            cx,
        ))
        .child(field(
            t(lang, "Cooldown (ms)"),
            Input::new(&app.preset_cooldown_input).small(),
            cx,
        ));
    if has_soak {
        params_row = params_row.child(field(
            t(lang, "Soak duration (s)"),
            Input::new(&app.preset_soak_input).small(),
            cx,
        ));
    }

    let selected_count = app.preset_draft_workloads.len();
    let workloads_header = div()
        .h_flex()
        .items_center()
        .justify_between()
        .gap_2()
        .child(
            div()
                .h_flex()
                .items_center()
                .gap_2()
                .child(caption(t(lang, "Workloads"), cx))
                .child(caption(tf(lang, "{0} selected", &[&selected_count]), cx)),
        )
        .when(selected_count >= 2, |d| {
            d.child(
                Button::new("preset-equal-weights-btn")
                    .ghost()
                    .xsmall()
                    .label(t(lang, "Equal weights"))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.equalize_preset_draft_weights(cx);
                    })),
            )
        });

    let mut workload_groups = div().v_flex().gap_3();
    for (g_idx, sub) in preset_editor_subsystems().into_iter().enumerate() {
        let items: Vec<&ActiveWorkloadEntry> =
            catalog.iter().filter(|e| e.subsystem == sub).collect();
        if items.is_empty() {
            continue;
        }
        let mut group = div().v_flex().gap_1().child(
            div()
                .text_size(px(11.0))
                .font_medium()
                .text_color(cx.theme().muted_foreground)
                .child(subsystem_name(lang, sub)),
        );
        for (i_idx, entry) in items.into_iter().enumerate() {
            let pct = shares
                .iter()
                .find(|(id, _)| id == entry.workload_id)
                .map(|(_, p)| *p);
            group = group.child(render_workload_row(
                lang,
                entry,
                pct,
                g_idx * 32 + i_idx,
                cx,
            ));
        }
        workload_groups = workload_groups.child(group);
    }

    div()
        .id("preset-editor-scroll")
        .flex_1()
        .min_h_0()
        .overflow_y_scrollbar()
        .px_4()
        .py_3()
        .v_flex()
        .gap_3()
        .child(field(
            t(lang, "Preset name"),
            Input::new(&app.preset_name_input).small(),
            cx,
        ))
        .child(field(
            t(lang, "Description (optional)"),
            Input::new(&app.preset_desc_input).small(),
            cx,
        ))
        .child(params_row)
        .child(divider(cx))
        .child(workloads_header)
        .child(workload_groups)
}

fn render_workload_row(
    lang: Lang,
    entry: &ActiveWorkloadEntry,
    normalized_pct: Option<f64>,
    idx: usize,
    cx: &mut Context<CaliperApp>,
) -> impl IntoElement {
    let selected = normalized_pct.is_some();
    let theme = cx.theme();
    let (primary, primary_fg, border, fg, muted, hover_bg) = (
        theme.primary,
        theme.primary_foreground,
        theme.border,
        theme.foreground,
        theme.muted_foreground,
        theme.muted.opacity(0.45),
    );
    let wid_toggle = entry.workload_id;
    let wid_dec = entry.workload_id;
    let wid_inc = entry.workload_id;
    let title = workload_name(lang, entry.workload_id, entry.workload_id).to_string();

    let checkbox = div()
        .flex_none()
        .size(px(14.0))
        .rounded(px(3.0))
        .border_1()
        .border_color(if selected { primary } else { border })
        .h_flex()
        .items_center()
        .justify_center()
        .when(selected, |d| {
            d.bg(primary)
                .text_color(primary_fg)
                .child(Icon::new(IconName::Check).xsmall())
        });

    let toggle_area = div()
        .id(("preset-wl-toggle", idx))
        .h_flex()
        .flex_1()
        .min_w_0()
        .items_center()
        .gap_2()
        .cursor_pointer()
        .child(checkbox)
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .text_xs()
                .text_color(if selected { fg } else { muted })
                .child(title),
        )
        .on_click(cx.listener(move |this, _, _, cx| {
            this.toggle_preset_draft_workload(wid_toggle, cx);
        }));

    let mut row = div()
        .h_flex()
        .items_center()
        .gap_2()
        .px_2()
        .py(px(5.0))
        .rounded(px(5.0))
        .when(selected, |d| d.bg(primary.opacity(0.08)))
        .when(!selected, |d| d.hover(move |s| s.bg(hover_bg)))
        .child(toggle_area);

    if let Some(pct) = normalized_pct {
        let pct_label = format!("{pct:.0}%");
        row = row.child(
            div()
                .h_flex()
                .flex_none()
                .items_center()
                .gap_1()
                .child(
                    Button::new(("preset-wl-dec", idx))
                        .ghost()
                        .xsmall()
                        .icon(IconName::Minus)
                        .tooltip(t(lang, "Decrease weight"))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.step_preset_draft_weight(wid_dec, false, cx);
                        })),
                )
                .child(
                    div()
                        .w(px(32.0))
                        .text_center()
                        .text_size(px(11.0))
                        .font_medium()
                        .text_color(fg)
                        .child(pct_label),
                )
                .child(
                    Button::new(("preset-wl-inc", idx))
                        .ghost()
                        .xsmall()
                        .icon(IconName::Plus)
                        .tooltip(t(lang, "Increase weight"))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.step_preset_draft_weight(wid_inc, true, cx);
                        })),
                ),
        );
    }

    row
}

fn render_footer(
    app: &CaliperApp,
    template_step: bool,
    cx: &mut Context<CaliperApp>,
) -> impl IntoElement {
    let lang = app.lang;
    let theme = cx.theme();
    let mut footer = div()
        .v_flex()
        .gap_2()
        .px_4()
        .py_3()
        .border_t_1()
        .border_color(theme.sidebar_border);

    if !template_step && let Some(ref err) = app.preset_editor_error {
        footer = footer.child(
            div()
                .text_xs()
                .text_color(theme.danger)
                .child(err.localized_message(lang)),
        );
    }

    let mut row = div().h_flex().items_center().justify_end().gap_2().child(
        Button::new("preset-editor-cancel-btn")
            .ghost()
            .small()
            .label(t(lang, "Cancel"))
            .on_click(cx.listener(|this, _, _, cx| {
                this.close_right_drawer(cx);
            })),
    );
    if !template_step {
        row = row.child(
            Button::new("preset-editor-save-btn")
                .primary()
                .small()
                .label(t(lang, "Save preset"))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.save_preset_editor(cx);
                })),
        );
    }

    footer.child(row)
}
