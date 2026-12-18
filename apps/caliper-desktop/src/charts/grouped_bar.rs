use crate::charts::{render_tooltip_detail_rows, significance_color};
use crate::ui::{Lang, caption, card, divider, ellipsize, hex_hsla, swatch, t};
use caliper_core::{Significance, Subsystem};
use caliper_view_logic::{
    BarSeriesItem, GroupedBarChartModel, GroupedBarRow, direction_hint, format_bar_tooltip_rows,
    localize_display_value, subsystem_name, unit_label, workload_name,
};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::*;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::sync::Arc;

const LABEL_COL: f32 = 172.0;
const VALUE_COL: f32 = 116.0;
const DELTA_COL: f32 = 64.0;
const FLAG_COL: f32 = 10.0;

/// Renders all workloads of the comparison as compact, fixed-column horizontal bar rows.
///
/// Every column has a fixed width and row order comes from the baseline-independent
/// `build_stable_grouped_bar_chart`, so switching the baseline only changes delta text/colors.
pub fn render_grouped_bar_card(
    lang: Lang,
    chart: Arc<GroupedBarChartModel>,
    cx: &App,
) -> impl IntoElement {
    let mut body = card(cx).gap_0();
    let mut current_subsystem: Option<Subsystem> = None;
    for (row_idx, row) in chart.rows.iter().enumerate() {
        if current_subsystem != Some(row.subsystem) {
            current_subsystem = Some(row.subsystem);
            body = body.child(
                div()
                    .pt(px(if row_idx == 0 { 0.0 } else { 18.0 }))
                    .pb_1()
                    .child(caption(subsystem_name(lang, row.subsystem), cx)),
            );
        } else {
            body = body.child(div().py_1().child(divider(cx)));
        }
        body = body.child(render_workload_block(lang, &chart, row, row_idx, cx));
    }
    body
}

fn render_workload_block(
    lang: Lang,
    chart: &Arc<GroupedBarChartModel>,
    row: &GroupedBarRow,
    row_idx: usize,
    cx: &App,
) -> Div {
    let theme = cx.theme();
    let hint = t(lang, direction_hint(row.direction));
    let mut title_right = div().h_flex().items_center().gap_3();
    if !row.baseline_present {
        title_right = title_right.child(
            div()
                .text_xs()
                .text_color(theme.warning)
                .child(t(lang, "Not in baseline")),
        );
    }
    title_right = title_right.child(caption(hint, cx));

    let mut block = div().v_flex().gap_1p5().py_2().child(
        div()
            .h_flex()
            .items_center()
            .justify_between()
            .gap_3()
            .child(
                div()
                    .h_flex()
                    .items_baseline()
                    .gap_2()
                    .min_w_0()
                    .child(
                        div()
                            .text_sm()
                            .font_medium()
                            .text_color(theme.foreground)
                            .truncate()
                            .child(workload_name(lang, &row.workload_id, &row.title).to_string()),
                    )
                    .child(caption(unit_label(lang, &row.unit_symbol), cx)),
            )
            .child(title_right),
    );

    for (bar_idx, bar) in row.bars.iter().enumerate() {
        block = block.child(render_bar_line(
            lang,
            Arc::clone(chart),
            bar,
            row_idx,
            bar_idx,
            cx,
        ));
    }
    block
}

fn render_bar_line(
    lang: Lang,
    chart: Arc<GroupedBarChartModel>,
    bar: &BarSeriesItem,
    row_idx: usize,
    bar_idx: usize,
    cx: &App,
) -> impl IntoElement {
    let theme = cx.theme();
    let color = hex_hsla(bar.color_hex);
    let delta_text = match bar.significance {
        Significance::Baseline => t(lang, "Base").to_string(),
        _ if bar.delta_label == "—" => "—".to_string(),
        _ => format!("{:+.1}%", bar.delta_percent),
    };
    let delta_color = significance_color(bar.significance, cx);
    let ratio = bar.fill_ratio.clamp(0.0, 1.0) as f32;
    let hover_bg = theme.muted.opacity(0.35);

    div()
        .id(("bar-line", row_idx * 16 + bar_idx))
        .h_flex()
        .items_center()
        .gap_3()
        .h(px(22.0))
        .rounded(px(4.0))
        .hover(move |s| s.bg(hover_bg))
        .child(
            div()
                .h_flex()
                .flex_none()
                .items_center()
                .gap_2()
                .w(px(LABEL_COL))
                .child(swatch(bar.color_hex, 8.0))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_xs()
                        .text_color(theme.muted_foreground)
                        .child(ellipsize(&bar.batch_label, 30)),
                ),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .h(px(8.0))
                .rounded_full()
                .bg(theme.muted.opacity(0.6))
                .child(div().h_full().w(relative(ratio)).rounded_full().bg(color)),
        )
        .child(
            div()
                .flex_none()
                .w(px(VALUE_COL))
                .text_right()
                .text_xs()
                .font_medium()
                .text_color(theme.foreground)
                .child(localize_display_value(lang, &bar.display_value)),
        )
        .child(
            div()
                .flex_none()
                .w(px(DELTA_COL))
                .text_right()
                .text_xs()
                .font_medium()
                .text_color(delta_color)
                .child(delta_text),
        )
        .child(
            div()
                .flex_none()
                .w(px(FLAG_COL))
                .h_flex()
                .justify_center()
                .when(bar.clock_stretching_suspect, |d| {
                    d.child(div().size(px(6.0)).rounded_full().bg(theme.danger))
                }),
        )
        // Build tooltip detail rows lazily only on actual hover.
        .tooltip(move |window, cx| {
            let chart = Arc::clone(&chart);
            Tooltip::element(move |_, cx| {
                if let Some(bar) = chart.rows.get(row_idx).and_then(|r| r.bars.get(bar_idx)) {
                    let rows = format_bar_tooltip_rows(bar, lang);
                    render_tooltip_detail_rows(bar.batch_label.clone(), bar.color_hex, &rows, cx)
                } else {
                    div()
                }
            })
            .build(window, cx)
        })
}
