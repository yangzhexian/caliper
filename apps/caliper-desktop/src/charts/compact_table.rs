//! Compact multi-batch numeric comparison matrix (WP-506).
//!
//! Replaces the tall horizontal grouped bar layout with a dense single-screen table: one row per
//! test (and top overview rows for temperatures, power, and verification), one column per batch,
//! showing the exact tabular value plus high-precision Delta% with soft heat tinting.

use crate::app::CaliperApp;
use crate::charts::render_tooltip_detail_rows;
use crate::ui::{Lang, SegmentItem, caption, card, divider, ellipsize, segmented, swatch, t};
use caliper_core::Subsystem;
use caliper_view_logic::{
    CompactCell, CompactComparisonModel, CompactRow, CompareMetric, DeltaTone,
    GroupedBarChartModel, format_bar_tooltip_rows, subsystem_name,
};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::*;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::sync::Arc;

/// Renders the compact numeric comparison card with an in-card metric switcher and lazy hover
/// tooltips preserving every detailed metric (raw value, score, CV%, power, temp, perf/W).
pub fn render_compact_table_card(
    lang: Lang,
    model: Arc<CompactComparisonModel>,
    grouped: Arc<GroupedBarChartModel>,
    cx: &mut Context<CaliperApp>,
) -> impl IntoElement {
    let metric_items = CompareMetric::ALL
        .iter()
        .map(|m| SegmentItem::new(t(lang, m.label()), model.metric == *m))
        .collect();
    let metric_ctl = segmented(
        "compare-metric-seg",
        metric_items,
        |this: &mut CaliperApp, idx, _, cx| {
            this.set_compare_metric(CompareMetric::ALL[idx], cx);
        },
        cx,
    );

    let toolbar = div()
        .h_flex()
        .flex_wrap()
        .items_center()
        .justify_between()
        .gap_3()
        .child(metric_ctl)
        .child(caption(
            t(
                lang,
                "Changes versus the base batch. Green is better, red is worse.",
            ),
            cx,
        ));

    let batch_count = model.batch_labels.len();
    let test_col_w = if batch_count >= 5 { 196.0 } else { 232.0 };
    let mut table = div()
        .v_flex()
        .w_full()
        .min_w_0()
        .child(render_column_header(lang, &model, test_col_w, cx));

    if !model.summary.is_empty() {
        table = table.child(
            div()
                .pt_2()
                .pb_1()
                .px_1p5()
                .child(caption(t(lang, "Overview"), cx)),
        );
        for (idx, row) in model.summary.iter().enumerate() {
            table = table.child(render_table_row(
                lang,
                &grouped,
                row,
                test_col_w,
                1000 + idx,
                cx,
            ));
        }
    }

    if model.rows.is_empty() {
        table = table.child(div().py_6().px_1p5().child(caption(
            t(lang, "No data for this metric in the selected batches."),
            cx,
        )));
    } else {
        let mut current_subsystem: Option<Subsystem> = None;
        for (idx, row) in model.rows.iter().enumerate() {
            if current_subsystem != row.subsystem {
                current_subsystem = row.subsystem;
                if idx > 0 || !model.summary.is_empty() {
                    table = table.child(div().pt_2().child(divider(cx)));
                }
                if let Some(sub) = row.subsystem {
                    table = table.child(
                        div()
                            .pt_2()
                            .pb_1()
                            .px_1p5()
                            .child(caption(subsystem_name(lang, sub), cx)),
                    );
                }
            }
            table = table.child(render_table_row(lang, &grouped, row, test_col_w, idx, cx));
        }
    }

    card(cx).gap_2p5().child(toolbar).child(table)
}

fn render_column_header(
    lang: Lang,
    model: &CompactComparisonModel,
    test_col_w: f32,
    cx: &App,
) -> Div {
    let theme = cx.theme();
    let mut header = div()
        .h_flex()
        .items_center()
        .gap_1p5()
        .h(px(30.0))
        .px_1p5()
        .rounded_md()
        .bg(linear_gradient(
            90.0,
            linear_color_stop(theme.muted.opacity(0.55), 0.0),
            linear_color_stop(theme.muted.opacity(0.3), 1.0),
        ))
        .border_1()
        .border_color(theme.border.opacity(0.45))
        .shadow_xs()
        .child(
            div()
                .flex_none()
                .w(px(test_col_w))
                .text_xs()
                .font_medium()
                .text_color(theme.muted_foreground)
                .child(t(lang, "Test")),
        );

    for (idx, label) in model.batch_labels.iter().enumerate() {
        let color = model.batch_colors.get(idx).copied().unwrap_or(0x3B82F6);
        let is_base = model.baseline_index == Some(idx);
        let mut col = div()
            .h_flex()
            .flex_1()
            .min_w(px(96.0))
            .items_center()
            .justify_end()
            .gap_1p5()
            .px_2()
            .child(swatch(color, 7.0))
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .text_xs()
                    .font_medium()
                    .text_color(if is_base {
                        theme.foreground
                    } else {
                        theme.muted_foreground
                    })
                    .child(ellipsize(label, 22)),
            );
        if is_base {
            col = col.child(
                div()
                    .flex_none()
                    .px_1()
                    .py(px(1.0))
                    .rounded(px(3.0))
                    .bg(theme.primary.opacity(0.16))
                    .text_size(px(10.0))
                    .font_medium()
                    .text_color(theme.primary)
                    .child(t(lang, "Base")),
            );
        }
        header = header.child(col);
    }
    header
}

fn render_table_row(
    lang: Lang,
    grouped: &Arc<GroupedBarChartModel>,
    row: &CompactRow,
    test_col_w: f32,
    row_key: usize,
    cx: &App,
) -> impl IntoElement {
    let theme = cx.theme();
    let hover_bg = theme.muted.opacity(0.28);

    let mut label_col = div()
        .h_flex()
        .flex_none()
        .w(px(test_col_w))
        .min_w_0()
        .items_baseline()
        .gap_1p5()
        .child(
            div()
                .min_w_0()
                .truncate()
                .text_xs()
                .font_medium()
                .text_color(theme.foreground)
                .child(row.title.clone()),
        );
    if !row.unit.is_empty() {
        label_col = label_col.child(
            div()
                .flex_none()
                .text_size(px(11.0))
                .text_color(theme.muted_foreground)
                .child(row.unit.clone()),
        );
    }
    if !row.baseline_present {
        label_col = label_col.child(
            div()
                .flex_none()
                .size(px(5.0))
                .rounded_full()
                .bg(theme.warning),
        );
    }

    let mut line = div()
        .id(("compact-row", row_key))
        .h_flex()
        .items_center()
        .gap_1p5()
        .h(px(28.0))
        .px_1p5()
        .rounded(px(4.0))
        .hover(move |s| s.bg(hover_bg))
        .child(label_col);

    for (col_idx, cell_opt) in row.cells.iter().enumerate() {
        let cell_id = ("compact-cell", row_key * 16 + col_idx);
        let cell_el = match cell_opt {
            Some(cell) => render_value_cell(
                lang,
                cell_id,
                cell,
                row.grouped_row,
                Arc::clone(grouped),
                cx,
            )
            .into_any_element(),
            None => div()
                .flex_1()
                .min_w(px(96.0))
                .px_2()
                .text_right()
                .text_xs()
                .text_color(theme.muted_foreground.opacity(0.6))
                .child("—")
                .into_any_element(),
        };
        line = line.child(cell_el);
    }
    line
}

fn render_value_cell(
    lang: Lang,
    id: (&'static str, usize),
    cell: &CompactCell,
    grouped_row: Option<usize>,
    grouped: Arc<GroupedBarChartModel>,
    cx: &App,
) -> impl IntoElement {
    let theme = cx.theme();
    let delta_color = match cell.tone {
        DeltaTone::Better => theme.success,
        DeltaTone::Worse => theme.danger,
        DeltaTone::Base => theme.info,
        DeltaTone::Neutral => theme.muted_foreground,
    };
    let bg = if cell.heat > 0.0 {
        theme.success.opacity(0.06 + 0.14 * cell.heat)
    } else if cell.heat < 0.0 {
        theme.danger.opacity(0.06 + 0.14 * cell.heat.abs())
    } else if cell.tone == DeltaTone::Base {
        theme.primary.opacity(0.07)
    } else {
        transparent_black()
    };
    let delta_bg = match cell.tone {
        DeltaTone::Better => theme.success.opacity(0.14),
        DeltaTone::Worse => theme.danger.opacity(0.14),
        DeltaTone::Base => theme.info.opacity(0.14),
        DeltaTone::Neutral => theme.muted.opacity(0.4),
    };
    let value_weight = matches!(cell.tone, DeltaTone::Better | DeltaTone::Base);

    let stretch_suspect = grouped_row
        .zip(cell.bar_index)
        .and_then(|(ri, bi)| grouped.rows.get(ri)?.bars.get(bi))
        .is_some_and(|b| b.clock_stretching_suspect);

    let mut box_el = div()
        .id(id)
        .h_flex()
        .flex_1()
        .min_w(px(96.0))
        .h(px(23.0))
        .px_2()
        .rounded(px(4.0))
        .bg(bg)
        .items_baseline()
        .justify_end()
        .gap_1p5()
        .when(stretch_suspect, |d| {
            d.child(
                div()
                    .flex_none()
                    .size(px(5.0))
                    .rounded_full()
                    .bg(theme.danger),
            )
        })
        .child(
            div()
                .text_xs()
                .font_medium()
                .when(value_weight, |d| d.font_semibold())
                .text_color(theme.foreground)
                .child(cell.value_text.clone()),
        );

    if let Some(ref delta) = cell.delta_text {
        box_el = box_el.child(
            div()
                .flex_none()
                .px_1()
                .py(px(1.0))
                .rounded(px(4.0))
                .bg(delta_bg)
                .text_size(px(11.0))
                .font_medium()
                .text_color(delta_color)
                .child(delta.clone()),
        );
    }

    if let Some((ri, bi)) = grouped_row.zip(cell.bar_index) {
        box_el = box_el.tooltip(move |window, cx| {
            let grouped = Arc::clone(&grouped);
            Tooltip::element(move |_, cx| {
                if let Some(bar) = grouped.rows.get(ri).and_then(|r| r.bars.get(bi)) {
                    let rows = format_bar_tooltip_rows(bar, lang);
                    render_tooltip_detail_rows(bar.batch_label.clone(), bar.color_hex, &rows, cx)
                } else {
                    div()
                }
            })
            .build(window, cx)
        });
    }
    box_el
}
