use crate::app::CaliperApp;
use crate::ui::{Lang, SegmentItem, caption, segmented, t, tf};
use caliper_core::BenchmarkBatch;
use caliper_view_logic::{
    DRAWER_WIDTH, DiffSeverity, HardwareDiffRow, HardwareDiffSummary, build_hardware_diff_rows,
    hardware_field_name, hardware_value,
};
use gpui_kit::component::button::*;
use gpui_kit::component::scroll::ScrollableElement;
use gpui_kit::component::{IconName, *};
use gpui_kit::*;

/// Renders the fixed-width right-hand Hardware Fingerprint Diff drawer (Batches & Compare).
pub fn render(app: &CaliperApp, cx: &mut Context<CaliperApp>) -> Option<AnyElement> {
    let lang = app.lang;
    let base_id = app.diff_baseline_id.as_deref()?;
    let target_id = app.diff_target_id.as_deref()?;
    let baseline = app.find_batch_by_id(base_id)?;
    let target = app.find_batch_by_id(target_id)?;

    let summary = build_hardware_diff_rows(&baseline.hardware, &target.hardware);
    let header = render_header(lang, baseline, target, &summary, app.diff_only_changed, cx)
        .into_any_element();
    let rows = render_rows(lang, &summary, app.diff_only_changed, cx).into_any_element();
    let theme = cx.theme();

    Some(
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
            .child(rows)
            .into_any_element(),
    )
}

fn render_header(
    lang: Lang,
    baseline: &BenchmarkBatch,
    target: &BenchmarkBatch,
    summary: &HardwareDiffSummary,
    only_changed: bool,
    cx: &mut Context<CaliperApp>,
) -> impl IntoElement {
    let filter = segmented(
        "hw-diff-filter",
        vec![
            SegmentItem::new(
                tf(lang, "Changed ({0})", &[&summary.changed_count]),
                only_changed,
            ),
            SegmentItem::new(tf(lang, "All ({0})", &[&summary.rows.len()]), !only_changed),
        ],
        |this: &mut CaliperApp, idx, _, _| this.diff_only_changed = idx == 0,
        cx,
    );

    let theme = cx.theme();
    let (fg, success, warning, danger) =
        (theme.foreground, theme.success, theme.warning, theme.danger);
    let (status_color, status_text) = if summary.is_controlled_match() {
        (
            success,
            t(lang, "Identical hardware — a controlled A/B comparison.").to_string(),
        )
    } else {
        (
            if summary.critical_count > 0 {
                danger
            } else {
                warning
            },
            tf(
                lang,
                "{0} of {1} fields differ. Check them before attributing score changes.",
                &[&summary.changed_count, &summary.rows.len()],
            ),
        )
    };

    let pair_row = |tag: &'static str, batch: &BenchmarkBatch, tag_color: Hsla| {
        div()
            .h_flex()
            .items_center()
            .gap_2()
            .min_w_0()
            .child(
                div()
                    .flex_none()
                    .w(px(18.0))
                    .text_xs()
                    .font_semibold()
                    .text_color(tag_color)
                    .child(tag),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_sm()
                    .text_color(fg)
                    .child(batch.label.clone()),
            )
    };

    div()
        .v_flex()
        .gap_3()
        .px_4()
        .pt_4()
        .pb_3()
        .border_b_1()
        .border_color(theme.sidebar_border)
        .child(
            div()
                .h_flex()
                .items_center()
                .justify_between()
                .child(
                    div()
                        .text_sm()
                        .font_semibold()
                        .text_color(fg)
                        .child(t(lang, "Hardware diff")),
                )
                .child(
                    div()
                        .h_flex()
                        .items_center()
                        .gap_1()
                        .child(
                            Button::new("hw-diff-swap-btn")
                                .ghost()
                                .small()
                                .icon(IconName::Replace)
                                .tooltip(t(lang, "Swap A and B"))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.swap_hardware_diff_pair(cx);
                                })),
                        )
                        .child(
                            Button::new("hw-diff-close-btn")
                                .ghost()
                                .small()
                                .icon(IconName::Close)
                                .tooltip(t(lang, "Close"))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.close_hardware_diff_drawer(cx);
                                })),
                        ),
                ),
        )
        .child(
            div()
                .v_flex()
                .gap_1()
                .child(pair_row("A", baseline, theme.info))
                .child(pair_row("B", target, warning)),
        )
        .child(
            div()
                .h_flex()
                .items_start()
                .gap_2()
                .child(
                    div()
                        .flex_none()
                        .mt(px(5.0))
                        .size(px(7.0))
                        .rounded_full()
                        .bg(status_color),
                )
                .child(
                    div()
                        .flex_1()
                        .text_xs()
                        .text_color(theme.muted_foreground)
                        .child(status_text),
                ),
        )
        .child(div().h_flex().child(filter))
}

fn render_rows(
    lang: Lang,
    summary: &HardwareDiffSummary,
    only_changed: bool,
    cx: &App,
) -> impl IntoElement {
    let visible = summary.visible_rows(only_changed);
    let mut list = div()
        .id("hw-diff-drawer-scroll")
        .flex_1()
        .min_h_0()
        .overflow_y_scrollbar()
        .px_4()
        .py_3()
        .v_flex()
        .gap_1();

    if visible.is_empty() {
        return list.child(caption(t(lang, "No differences."), cx));
    }
    for row in visible {
        list = list.child(render_row(lang, row, cx));
    }
    list
}

fn render_row(lang: Lang, row: &HardwareDiffRow, cx: &App) -> impl IntoElement {
    let theme = cx.theme();
    let accent = match row.severity {
        DiffSeverity::Critical => theme.danger,
        DiffSeverity::Warning => theme.warning,
        DiffSeverity::Info => theme.border,
    };

    let mut values = div().v_flex().gap_0p5().min_w_0().text_xs();
    if row.changed {
        values = values
            .child(
                div()
                    .h_flex()
                    .gap_2()
                    .child(
                        div()
                            .flex_none()
                            .w(px(12.0))
                            .text_color(theme.info)
                            .child("A"),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_color(theme.muted_foreground)
                            .child(hardware_value(lang, &row.baseline_value)),
                    ),
            )
            .child(
                div()
                    .h_flex()
                    .gap_2()
                    .child(div().flex_none().w(px(12.0)).text_color(accent).child("B"))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .font_medium()
                            .text_color(theme.foreground)
                            .child(hardware_value(lang, &row.target_value)),
                    ),
            );
    } else {
        values = values.child(
            div()
                .text_color(theme.muted_foreground)
                .child(hardware_value(lang, &row.baseline_value)),
        );
    }

    div()
        .h_flex()
        .items_start()
        .gap_3()
        .py_2()
        .child(
            div()
                .flex_none()
                .w(px(3.0))
                .h(px(if row.changed { 34.0 } else { 16.0 }))
                .rounded_full()
                .bg(accent),
        )
        .child(
            div()
                .v_flex()
                .flex_1()
                .min_w_0()
                .gap_1()
                .child(
                    div()
                        .text_xs()
                        .font_medium()
                        .text_color(if row.changed {
                            theme.foreground
                        } else {
                            theme.muted_foreground
                        })
                        .child(hardware_field_name(lang, &row.field).to_string()),
                )
                .child(values),
        )
}
