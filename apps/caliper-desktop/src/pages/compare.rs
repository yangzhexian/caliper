use crate::app::{
    ActiveTab, CaliperApp, CompareChartMode, LineChartSource, MAX_COMPARE_BATCHES,
    MIN_COMPARE_BATCHES,
};
use crate::charts::capability_radar::render_capability_radar_card;
use crate::charts::efficiency_scatter::render_efficiency_scatter_card;
use crate::charts::grouped_bar::render_grouped_bar_card;
use crate::charts::multi_line::render_multi_line_card;
use crate::ui::{
    Lang, SegmentItem, caption, card, chip, ellipsize, page, page_header, segmented, swatch, t, tf,
};
use caliper_core::{BenchmarkBatch, ComparisonReport};
use caliper_view_logic::{
    BATCH_PALETTE_HEX, ScatterXAxis, TelemetryTimelineMetric, build_capability_radar,
    build_efficiency_scatter, build_series_line_chart, build_stable_grouped_bar_chart,
    build_telemetry_timeline_chart, classify_comparison_warnings, format_batch_meta_tooltip,
    format_points_number, list_available_telemetry_metrics, list_curve_workloads,
    list_scatter_workloads, summarize_comparison_baseline, workload_name,
};
use gpui_kit::component::button::*;
use gpui_kit::component::tag::Tag;
use gpui_kit::component::{IconName, *};
use gpui_kit::*;

/// Width of a batch selector chip (fixed so toggling the baseline never reflows the row).
const BATCH_CHIP_WIDTH: f32 = 224.0;
/// Width of the baseline toggle slot inside a batch selector chip.
const BASE_SLOT_WIDTH: f32 = 58.0;
/// Width of the delta slot in composite score tiles.
const DELTA_SLOT_WIDTH: f32 = 64.0;

pub fn render(app: &CaliperApp, cx: &mut Context<CaliperApp>) -> impl IntoElement {
    let lang = app.lang;
    let (pool, using_sample) = app.compare_pool();
    let (selected, _) = app.selected_compare_batches();
    let Some(report) = app.current_report() else {
        return render_empty_state(lang, cx).into_any_element();
    };
    let baseline_id = app.active_baseline_id(&selected).unwrap_or_default();

    page()
        .child(page_header(
            t(lang, "Compare"),
            Some(
                render_header_actions(app, &selected, baseline_id, using_sample, cx)
                    .into_any_element(),
            ),
            cx,
        ))
        .child(render_batch_selector(
            lang,
            pool,
            &selected,
            baseline_id,
            cx,
        ))
        .child(render_composite_strip(lang, &selected, &report, cx))
        .child(render_insight_bar(app, &selected, baseline_id, &report, cx))
        .child(render_chart_mode_tabs(lang, app.compare_chart_mode, cx))
        .child(render_active_chart(
            app,
            &selected,
            &report,
            baseline_id,
            using_sample,
            cx,
        ))
        .into_any_element()
}

fn render_empty_state(lang: Lang, cx: &mut Context<CaliperApp>) -> impl IntoElement {
    page()
        .child(page_header(t(lang, "Compare"), None, cx))
        .child(
            card(cx)
                .items_start()
                .child(caption(
                    t(
                        lang,
                        "Run at least two benchmarks to compare tuning results.",
                    ),
                    cx,
                ))
                .child(
                    Button::new("empty-go-run")
                        .primary()
                        .small()
                        .label(t(lang, "Go to Run"))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.set_active_tab(ActiveTab::Run, cx);
                        })),
                ),
        )
}

fn render_header_actions(
    app: &CaliperApp,
    selected: &[BenchmarkBatch],
    baseline_id: &str,
    using_sample: bool,
    cx: &mut Context<CaliperApp>,
) -> impl IntoElement {
    let lang = app.lang;
    let mut actions = div().h_flex().items_center().gap_2();
    if using_sample {
        actions = actions.child(
            Tag::warning()
                .outline()
                .small()
                .child(t(lang, "Sample data")),
        );
    }
    if app.persisted_batches.len() >= MIN_COMPARE_BATCHES {
        actions = actions.child(
            Button::new("compare-toggle-sample")
                .ghost()
                .small()
                .label(if using_sample {
                    t(lang, "Back to my batches")
                } else {
                    t(lang, "View sample data")
                })
                .on_click(cx.listener(|this, _, _, cx| this.toggle_sample_preview(cx))),
        );
    }
    actions = actions.child(
        Button::new("compare-header-export")
            .outline()
            .small()
            .icon(IconName::FileText)
            .label(t(lang, "Export"))
            .on_click(cx.listener(|this, _, _, cx| {
                this.open_export_drawer(cx);
            })),
    );
    if let Some(target) = selected.iter().find(|b| b.id != baseline_id) {
        let base_id = baseline_id.to_string();
        let target_id = target.id.clone();
        actions = actions.child(
            Button::new("compare-header-hw-diff")
                .outline()
                .small()
                .icon(IconName::PanelRight)
                .label(t(lang, "Hardware diff"))
                .on_click(cx.listener(move |this, _, _, cx| {
                    if this.is_diff_drawer_open() {
                        this.close_hardware_diff_drawer(cx);
                    } else {
                        this.open_hardware_diff_drawer(base_id.clone(), target_id.clone(), cx);
                    }
                })),
        );
    }
    actions
}

fn render_batch_selector(
    lang: Lang,
    pool: &[BenchmarkBatch],
    selected: &[BenchmarkBatch],
    baseline_id: &str,
    cx: &mut Context<CaliperApp>,
) -> impl IntoElement {
    let theme = cx.theme();
    let (fg, muted, border, primary, primary_fg, hover_bg) = (
        theme.foreground,
        theme.muted_foreground,
        theme.border,
        theme.primary,
        theme.primary_foreground,
        theme.muted.opacity(0.6),
    );
    let selected_count = selected.len();

    let mut chips = div().h_flex().gap_2().flex_wrap();
    for (idx, batch) in pool.iter().enumerate() {
        let sel_pos = selected.iter().position(|s| s.id == batch.id);
        let is_selected = sel_pos.is_some();
        let is_base = batch.id == baseline_id;
        let color = sel_pos.map(|p| BATCH_PALETTE_HEX[p % BATCH_PALETTE_HEX.len()]);
        let toggle_disabled = (is_selected && selected_count <= MIN_COMPARE_BATCHES)
            || (!is_selected && selected_count >= MAX_COMPARE_BATCHES);

        let id_toggle = batch.id.clone();
        let id_base = batch.id.clone();

        let dot = match color {
            Some(hex) => swatch(hex, 8.0),
            None => div()
                .flex_none()
                .size(px(8.0))
                .rounded_full()
                .border_1()
                .border_color(muted),
        };

        let chip_tooltip = format_batch_meta_tooltip(batch, lang);
        let mut body = div()
            .id(("compare-chip-body", idx))
            .h_flex()
            .flex_1()
            .min_w_0()
            .items_center()
            .gap_2()
            .h_full()
            .pl_2p5()
            .child(dot)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_xs()
                    .text_color(if is_selected { fg } else { muted })
                    .child(batch.label.clone()),
            )
            .tooltip(move |window, cx| {
                gpui_kit::component::tooltip::Tooltip::new(chip_tooltip.clone()).build(window, cx)
            });
        if !toggle_disabled {
            body = body
                .cursor_pointer()
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.toggle_compare_batch(id_toggle.clone(), cx);
                }));
        }

        // Fixed-width baseline slot: identical footprint whether or not this chip is the base.
        let mut base_slot = div()
            .id(("compare-chip-base", idx))
            .flex_none()
            .w(px(BASE_SLOT_WIDTH))
            .h(px(20.0))
            .mr_1()
            .rounded(px(4.0))
            .h_flex()
            .items_center()
            .justify_center()
            .text_size(px(11.0));
        base_slot = if is_base {
            base_slot
                .bg(primary)
                .text_color(primary_fg)
                .font_medium()
                .child(t(lang, "Base"))
        } else {
            base_slot
                .text_color(muted.opacity(0.7))
                .cursor_pointer()
                .hover(move |s| s.bg(hover_bg).text_color(fg))
                .child(t(lang, "Set base"))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.set_baseline_batch(id_base.clone(), cx);
                }))
        };

        chips = chips.child(
            div()
                .h_flex()
                .flex_none()
                .items_center()
                .w(px(BATCH_CHIP_WIDTH))
                .h(px(30.0))
                .rounded_md()
                .border_1()
                .border_color(if is_base {
                    primary.opacity(0.6)
                } else if is_selected {
                    border
                } else {
                    border.opacity(0.45)
                })
                .child(body)
                .child(base_slot),
        );
    }

    card(cx)
        .py(px(10.0))
        .gap_2()
        .child(
            div()
                .h_flex()
                .items_center()
                .justify_between()
                .child(caption(t(lang, "Batches"), cx))
                .child(caption(
                    tf(
                        lang,
                        "{0} / {1} selected",
                        &[&selected_count, &MAX_COMPARE_BATCHES],
                    ),
                    cx,
                )),
        )
        .child(chips)
}

fn render_composite_strip(
    lang: Lang,
    selected: &[BenchmarkBatch],
    report: &ComparisonReport,
    cx: &App,
) -> impl IntoElement {
    let theme = cx.theme();
    let mut strip = div().h_flex().flex_wrap().gap_3().w_full();
    for (idx, (id, label, score, delta)) in report.composite_deltas.iter().enumerate() {
        let color_hex = BATCH_PALETTE_HEX[idx % BATCH_PALETTE_HEX.len()];
        let is_base = *id == report.baseline_batch_id;
        let tile_tooltip = selected
            .iter()
            .find(|b| &b.id == id)
            .map(|b| format_batch_meta_tooltip(b, lang));
        let (delta_txt, delta_color) = match *delta {
            _ if is_base => (t(lang, "Base").to_string(), theme.info),
            Some(d) => (
                format!("{d:+.1}%"),
                if d > 0.5 {
                    theme.success
                } else if d < -0.5 {
                    theme.danger
                } else {
                    theme.muted_foreground
                },
            ),
            None => ("—".to_string(), theme.muted_foreground),
        };
        let mut tile = div()
            .id(("compare-comp-tile", idx))
            .v_flex()
            .flex_1()
            .min_w(px(176.0))
            .gap_1()
            .px_3p5()
            .py_2p5()
            .rounded_lg()
            .bg(theme.group_box)
            .border_1()
            .border_color(theme.border.opacity(0.7))
            .child(
                div()
                    .h_flex()
                    .items_center()
                    .gap_1p5()
                    .min_w_0()
                    .child(swatch(color_hex, 8.0))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_xs()
                            .text_color(theme.muted_foreground)
                            .child(label.clone()),
                    ),
            )
            .child(
                div()
                    .h_flex()
                    .items_end()
                    .justify_between()
                    .gap_2()
                    .child(
                        div()
                            .text_xl()
                            .font_semibold()
                            .text_color(theme.foreground)
                            .child(score.map_or_else(|| "—".into(), format_points_number)),
                    )
                    .child(
                        div()
                            .flex_none()
                            .w(px(DELTA_SLOT_WIDTH))
                            .pb_0p5()
                            .text_right()
                            .text_xs()
                            .font_medium()
                            .text_color(delta_color)
                            .child(delta_txt),
                    ),
            );
        if let Some(tip) = tile_tooltip {
            tile = tile.tooltip(move |window, cx| {
                gpui_kit::component::tooltip::Tooltip::new(tip.clone()).build(window, cx)
            });
        }
        strip = strip.child(tile);
    }
    strip
}

/// Single fixed-height status line merging hardware-difference, cross-baseline recomputation,
/// clock-stretching, and scoring baseline transparency signals so switching the baseline never
/// adds or removes banners above the charts.
fn render_insight_bar(
    app: &CaliperApp,
    selected: &[BenchmarkBatch],
    baseline_id: &str,
    report: &ComparisonReport,
    cx: &mut Context<CaliperApp>,
) -> impl IntoElement {
    let lang = app.lang;
    let theme = cx.theme();
    let (success, warning, danger, info, muted) = (
        theme.success,
        theme.warning,
        theme.danger,
        theme.info,
        theme.muted_foreground,
    );

    let diff_fields: usize = {
        let mut fields: Vec<&str> = report
            .hardware_diffs
            .iter()
            .map(|d| d.field.as_str())
            .collect();
        fields.sort_unstable();
        fields.dedup();
        fields.len()
    };
    let warning_summary = classify_comparison_warnings(report, selected, lang);
    let baseline_info = summarize_comparison_baseline(selected, lang);

    let target_id = report
        .hardware_diffs
        .first()
        .map(|d| d.target_batch_id.clone())
        .or_else(|| {
            selected
                .iter()
                .find(|b| b.id != baseline_id)
                .map(|b| b.id.clone())
        });

    let mut row = div()
        .h_flex()
        .items_center()
        .gap_4()
        .h(px(32.0))
        .px_3p5()
        .rounded_md()
        .bg(theme.muted.opacity(0.45))
        .text_xs();

    let (hw_color, hw_text) = if diff_fields == 0 {
        (
            success,
            t(lang, "Hardware matches the baseline").to_string(),
        )
    } else {
        (
            warning,
            tf(
                lang,
                "{0} hardware fields differ from the baseline",
                &[&diff_fields],
            ),
        )
    };
    row = row.child(
        div()
            .h_flex()
            .items_center()
            .gap_2()
            .child(swatch_color(hw_color))
            .child(div().text_color(theme.foreground).child(hw_text)),
    );

    if let (Some(short), Some(detail)) = (
        warning_summary.baseline_mismatch_short,
        warning_summary.baseline_mismatch_detail,
    ) {
        row = row.child(
            div()
                .id("insight-baseline-mismatch")
                .h_flex()
                .items_center()
                .gap_2()
                .child(swatch_color(info))
                .child(div().text_color(info).child(short))
                .tooltip(move |window, cx| {
                    gpui_kit::component::tooltip::Tooltip::new(detail.clone()).build(window, cx)
                }),
        );
    }

    if warning_summary.clock_stretch_count > 0 {
        let stretch_detail = warning_summary.clock_stretch_details.join("\n");
        row = row.child(
            div()
                .id("insight-clock-stretch")
                .h_flex()
                .items_center()
                .gap_2()
                .child(swatch_color(danger))
                .child(div().text_color(danger).child(tf(
                    lang,
                    "{0} possible clock stretching",
                    &[&warning_summary.clock_stretch_count],
                )))
                .tooltip(move |window, cx| {
                    gpui_kit::component::tooltip::Tooltip::new(stretch_detail.clone())
                        .build(window, cx)
                }),
        );
    }

    let baseline_tip = baseline_info.tooltip_text;
    row = row.child(div().flex_1()).child(
        div()
            .id("insight-baseline-badge")
            .h_flex()
            .flex_none()
            .items_center()
            .gap_1()
            .text_color(muted)
            .child(Icon::new(IconName::Info).xsmall())
            .child(baseline_info.badge_label)
            .tooltip(move |window, cx| {
                gpui_kit::component::tooltip::Tooltip::new(baseline_tip.clone()).build(window, cx)
            }),
    );

    if let Some(target_id) = target_id {
        let base_id = baseline_id.to_string();
        row = row.child(
            div()
                .id("insight-open-diff")
                .flex_none()
                .text_color(muted)
                .cursor_pointer()
                .hover(|s| s.underline())
                .child(t(lang, "View details"))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.open_hardware_diff_drawer(base_id.clone(), target_id.clone(), cx);
                })),
        );
    }
    row
}

fn swatch_color(color: Hsla) -> Div {
    div().flex_none().size(px(7.0)).rounded_full().bg(color)
}

fn render_chart_mode_tabs(
    lang: Lang,
    active: CompareChartMode,
    cx: &mut Context<CaliperApp>,
) -> impl IntoElement {
    const MODES: [CompareChartMode; 4] = [
        CompareChartMode::GroupedBar,
        CompareChartMode::MultiLine,
        CompareChartMode::Radar,
        CompareChartMode::Scatter,
    ];
    let labels = [
        t(lang, "Scores"),
        t(lang, "Curves"),
        t(lang, "Radar"),
        t(lang, "Efficiency"),
    ];
    let items = MODES
        .iter()
        .zip(labels)
        .map(|(mode, label)| SegmentItem::new(label, *mode == active))
        .collect();
    div().h_flex().child(segmented(
        "chart-mode",
        items,
        |this: &mut CaliperApp, idx, _, _| this.compare_chart_mode = MODES[idx],
        cx,
    ))
}

fn render_active_chart(
    app: &CaliperApp,
    selected: &[BenchmarkBatch],
    report: &ComparisonReport,
    baseline_id: &str,
    using_sample: bool,
    cx: &mut Context<CaliperApp>,
) -> AnyElement {
    let lang = app.lang;
    match app.compare_chart_mode {
        CompareChartMode::GroupedBar => {
            let chart = build_stable_grouped_bar_chart(report, selected);
            if chart.rows.is_empty() {
                return card(cx)
                    .child(caption(t(lang, "The selected batches share no tests."), cx))
                    .into_any_element();
            }
            render_grouped_bar_card(lang, chart, cx).into_any_element()
        }
        CompareChartMode::MultiLine => {
            render_multi_line_section(app, selected, baseline_id, using_sample, cx)
                .into_any_element()
        }
        CompareChartMode::Radar => {
            let radar = build_capability_radar(report);
            render_capability_radar_card(
                lang,
                radar,
                app.viewport_w,
                app.viewport_h,
                app.is_drawer_open(),
                cx,
            )
            .into_any_element()
        }
        CompareChartMode::Scatter => render_scatter_section(app, selected, cx).into_any_element(),
    }
}

fn line_source_label(lang: Lang, src: &LineChartSource, title: &str) -> String {
    match src {
        LineChartSource::Workload(wid) => workload_name(lang, wid, title).to_string(),
        LineChartSource::Telemetry(metric) => {
            workload_name(lang, metric.id(), metric.label()).to_string()
        }
    }
}

fn render_multi_line_section(
    app: &CaliperApp,
    selected: &[BenchmarkBatch],
    baseline_id: &str,
    using_sample: bool,
    cx: &mut Context<CaliperApp>,
) -> impl IntoElement {
    let lang = app.lang;
    let curve_workloads = list_curve_workloads(selected);
    let streams = app.cached_telemetry_streams(selected, using_sample);
    let telemetry_metrics = list_available_telemetry_metrics(&streams, None);

    let resolved_source = resolve_line_source(
        app.selected_line_source.as_ref(),
        &curve_workloads,
        &telemetry_metrics,
    );

    let mut pickers = div().h_flex().gap_1p5().flex_wrap();
    for (idx, opt) in curve_workloads.iter().enumerate() {
        let src = LineChartSource::Workload(opt.workload_id.clone());
        let active = resolved_source.as_ref() == Some(&src);
        let label = line_source_label(lang, &src, &opt.title);
        pickers = pickers.child(chip(("line-src-wl", idx), label, active, cx).on_click(
            cx.listener(move |this, _, _, cx| {
                this.selected_line_source = Some(src.clone());
                cx.notify();
            }),
        ));
    }
    for (idx, &metric) in telemetry_metrics.iter().enumerate() {
        let src = LineChartSource::Telemetry(metric);
        let active = resolved_source.as_ref() == Some(&src);
        let label = line_source_label(lang, &src, metric.label());
        pickers = pickers.child(chip(("line-src-tel", idx), label, active, cx).on_click(
            cx.listener(move |this, _, _, cx| {
                this.selected_line_source = Some(LineChartSource::Telemetry(metric));
                cx.notify();
            }),
        ));
    }

    let chart_model = match &resolved_source {
        Some(LineChartSource::Workload(wid)) => build_series_line_chart(selected, wid),
        Some(LineChartSource::Telemetry(metric)) => {
            build_telemetry_timeline_chart(&streams, None, *metric)
        }
        None => None,
    };

    match chart_model {
        Some(model) => render_multi_line_card(
            lang,
            model,
            Some(baseline_id.to_string()),
            pickers,
            app.viewport_h,
            cx,
        )
        .into_any_element(),
        None => card(cx)
            .child(caption(
                t(lang, "No curve or telemetry data in the selected batches."),
                cx,
            ))
            .into_any_element(),
    }
}

fn resolve_line_source(
    current: Option<&LineChartSource>,
    curve_workloads: &[caliper_view_logic::WorkloadOption],
    telemetry_metrics: &[TelemetryTimelineMetric],
) -> Option<LineChartSource> {
    if let Some(src) = current {
        let valid = match src {
            LineChartSource::Workload(wid) => curve_workloads.iter().any(|w| &w.workload_id == wid),
            LineChartSource::Telemetry(m) => telemetry_metrics.contains(m),
        };
        if valid {
            return Some(src.clone());
        }
    }
    if let Some(first) = curve_workloads.first() {
        Some(LineChartSource::Workload(first.workload_id.clone()))
    } else {
        telemetry_metrics
            .first()
            .copied()
            .map(LineChartSource::Telemetry)
    }
}

fn render_scatter_section(
    app: &CaliperApp,
    selected: &[BenchmarkBatch],
    cx: &mut Context<CaliperApp>,
) -> impl IntoElement {
    let lang = app.lang;
    let scatter_workloads = list_scatter_workloads(selected);
    let active_wid = app
        .selected_scatter_workload
        .as_ref()
        .filter(|wid| scatter_workloads.iter().any(|w| &w.workload_id == *wid))
        .cloned()
        .or_else(|| scatter_workloads.first().map(|w| w.workload_id.clone()));

    let mut pickers = div().h_flex().gap_1p5().flex_wrap();
    for (idx, opt) in scatter_workloads.iter().enumerate() {
        let active = active_wid.as_deref() == Some(opt.workload_id.as_str());
        let wid = opt.workload_id.clone();
        let label = ellipsize(workload_name(lang, &opt.workload_id, &opt.title), 32);
        pickers = pickers.child(chip(("scatter-wl", idx), label, active, cx).on_click(
            cx.listener(move |this, _, _, cx| {
                this.selected_scatter_workload = Some(wid.clone());
                cx.notify();
            }),
        ));
    }

    let axis_items = vec![
        SegmentItem::new(
            t(lang, "Avg Power (W)"),
            app.scatter_x_axis == ScatterXAxis::AvgPowerW,
        ),
        SegmentItem::new(
            t(lang, "Peak Temp (°C)"),
            app.scatter_x_axis == ScatterXAxis::PeakTempC,
        ),
    ];
    let axis_toggle = segmented(
        "scatter-axis",
        axis_items,
        |this: &mut CaliperApp, idx, _, _| {
            this.scatter_x_axis = if idx == 0 {
                ScatterXAxis::AvgPowerW
            } else {
                ScatterXAxis::PeakTempC
            };
        },
        cx,
    );

    let scatter_model = active_wid
        .as_deref()
        .and_then(|wid| build_efficiency_scatter(selected, wid));

    match scatter_model {
        Some(model) => render_efficiency_scatter_card(
            lang,
            model,
            app.scatter_x_axis,
            axis_toggle,
            pickers,
            app.viewport_h,
            cx,
        )
        .into_any_element(),
        None => card(cx)
            .child(caption(
                t(
                    lang,
                    "No power or temperature telemetry in the selected batches.",
                ),
                cx,
            ))
            .into_any_element(),
    }
}
