use crate::app::{
    ActiveTab, CaliperApp, CompareChartMode, LineChartSource, MAX_COMPARE_BATCHES,
    MIN_COMPARE_BATCHES,
};
use crate::charts::capability_radar::render_capability_radar_card;
use crate::charts::efficiency_scatter::render_efficiency_scatter_card;
use crate::charts::grouped_bar::render_grouped_bar_card;
use crate::charts::multi_line::render_multi_line_card;
use crate::charts::{hex_hsla, short_batch_label};
use crate::pages::{page_header, section_title, surface_card};
use caliper_core::{BenchmarkBatch, ComparisonReport};
use caliper_view_logic::{
    BATCH_PALETTE_HEX, ScatterXAxis, TelemetryTimelineMetric, build_capability_radar,
    build_efficiency_scatter, build_grouped_bar_chart, build_series_line_chart,
    build_telemetry_timeline_chart, list_available_telemetry_metrics, list_curve_workloads,
    list_scatter_workloads,
};
use gpui_kit::component::button::*;
use gpui_kit::component::label::Label;
use gpui_kit::component::tag::Tag;
use gpui_kit::component::*;
use gpui_kit::*;

pub fn render(app: &CaliperApp, cx: &mut Context<CaliperApp>) -> impl IntoElement {
    let (pool, using_sample) = app.compare_pool();
    let (selected, _) = app.selected_compare_batches();
    let Some(report) = app.current_report() else {
        return render_empty_state(cx).into_any_element();
    };
    let baseline_id = app.active_baseline_id(&selected).unwrap_or_default();

    let subtitle = if using_sample {
        "Previewing enriched sample tuning batches — toggle live runs or run new scenarios on the Run tab."
    } else {
        "Select 2–6 batches below to compare performance, scaling curves, capability radar, and Perf/Watt efficiency."
    };

    let mut page = div()
        .v_flex()
        .w_full()
        .p_6()
        .gap_5()
        .child(render_compare_header(
            app,
            &selected,
            baseline_id,
            subtitle,
            using_sample,
            cx,
        ))
        .child(render_batch_selector(pool, &selected, baseline_id, cx));

    if !report.composite_deltas.is_empty() {
        page = page.child(render_composite_strip(&report, cx));
    }

    if !report.warnings.is_empty() {
        page = page.child(render_warnings_banner(&report, cx));
    }

    if !report.hardware_diffs.is_empty() {
        page = page.child(render_hardware_diff_banner(&report, cx));
    }

    page = page
        .child(render_chart_mode_tabs(app.compare_chart_mode, cx))
        .child(render_active_chart_section(
            app,
            &selected,
            &report,
            baseline_id,
            using_sample,
            cx,
        ));

    page.into_any_element()
}

fn render_empty_state(cx: &mut Context<CaliperApp>) -> impl IntoElement {
    div()
        .v_flex()
        .w_full()
        .p_6()
        .gap_4()
        .child(page_header(
            "Multi-Batch Comparison",
            "No benchmark batches are available yet.",
            cx,
        ))
        .child(
            surface_card(cx)
                .child(
                    Label::new("Run at least two benchmark batches to compare tuning results.")
                        .text_sm()
                        .text_color(cx.theme().muted_foreground),
                )
                .child(
                    div().child(
                        Button::new("empty-go-run")
                            .primary()
                            .label("Go to Run")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.active_tab = ActiveTab::Run;
                                cx.notify();
                            })),
                    ),
                ),
        )
}

fn render_compare_header(
    app: &CaliperApp,
    selected: &[BenchmarkBatch],
    baseline_id: &str,
    subtitle: &'static str,
    using_sample: bool,
    cx: &mut Context<CaliperApp>,
) -> impl IntoElement {
    let mut actions = div().h_flex().items_center().gap_2().flex_wrap();
    if let Some(target) = selected.iter().find(|b| b.id != baseline_id) {
        let base_id = baseline_id.to_string();
        let target_id = target.id.clone();
        let diff_label = if app.diff_drawer_open {
            "Hide Hardware Diff"
        } else {
            "Hardware Diff"
        };
        actions = actions.child(
            Button::new("compare-header-hw-diff")
                .outline()
                .small()
                .label(diff_label)
                .on_click(cx.listener(move |this, _, _, cx| {
                    if this.diff_drawer_open {
                        this.close_hardware_diff_drawer(cx);
                    } else {
                        this.open_hardware_diff_drawer(base_id.clone(), target_id.clone(), cx);
                    }
                })),
        );
    }
    if app.persisted_batches.len() >= MIN_COMPARE_BATCHES {
        let toggle_label = if using_sample {
            "Back to Live Batches"
        } else {
            "Preview Sample Dataset"
        };
        actions = actions.child(
            Button::new("compare-toggle-sample")
                .outline()
                .small()
                .label(toggle_label)
                .on_click(cx.listener(|this, _, _, cx| {
                    this.toggle_sample_preview(cx);
                })),
        );
    }

    if using_sample {
        actions = actions.child(Tag::warning().outline().small().child("Sample Preview"));
    } else {
        actions = actions.child(Tag::success().outline().small().child("Live Batches"));
    }

    div()
        .h_flex()
        .items_center()
        .justify_between()
        .gap_4()
        .child(page_header("Multi-Batch Comparison", subtitle, cx))
        .child(actions)
}

fn render_batch_selector(
    pool: &[BenchmarkBatch],
    selected: &[BenchmarkBatch],
    baseline_id: &str,
    cx: &mut Context<CaliperApp>,
) -> impl IntoElement {
    let theme = cx.theme();
    let selected_count = selected.len();

    let mut pills = div().h_flex().gap_2().flex_wrap();
    for (idx, batch) in pool.iter().enumerate() {
        let sel_pos = selected.iter().position(|s| s.id == batch.id);
        let is_selected = sel_pos.is_some();
        let is_base = batch.id == baseline_id;
        let color_hex = sel_pos.map(|p| BATCH_PALETTE_HEX[p % BATCH_PALETTE_HEX.len()]);

        let id_for_toggle = batch.id.clone();
        let id_for_base = batch.id.clone();

        let toggle_prefix = if is_selected { "✓ " } else { "+ " };
        let toggle_label = format!("{toggle_prefix}{}", short_batch_label(&batch.label, 28));
        let mut toggle_btn = Button::new(("compare-sel-btn", idx))
            .small()
            .label(toggle_label);
        if is_selected {
            toggle_btn = toggle_btn.outline();
        } else {
            toggle_btn = toggle_btn.ghost();
        }
        let toggle_disabled = (is_selected && selected_count <= MIN_COMPARE_BATCHES)
            || (!is_selected && selected_count >= MAX_COMPARE_BATCHES);
        toggle_btn = toggle_btn.disabled(toggle_disabled);

        let mut base_btn = Button::new(("compare-base-btn", idx))
            .small()
            .label(if is_base { "BASE" } else { "Set Base" });
        if is_base {
            base_btn = base_btn.primary();
        } else {
            base_btn = base_btn.ghost();
        }

        let mut pill = div()
            .h_flex()
            .items_center()
            .gap_1()
            .px_2()
            .py_1()
            .rounded_md()
            .bg(theme.background)
            .border_1()
            .border_color(if is_base {
                theme.info
            } else if is_selected {
                theme.border
            } else {
                theme.muted
            });

        if let Some(hex) = color_hex {
            pill = pill.child(div().size(px(8.0)).rounded_full().bg(hex_hsla(hex)));
        }

        pill = pill
            .child(toggle_btn.on_click(cx.listener(move |this, _, _, cx| {
                this.toggle_compare_batch(id_for_toggle.clone(), cx);
            })))
            .child(base_btn.on_click(cx.listener(move |this, _, _, cx| {
                this.set_baseline_batch(id_for_base.clone(), cx);
            })));

        pills = pills.child(pill);
    }

    surface_card(cx)
        .child(
            div()
                .h_flex()
                .items_center()
                .justify_between()
                .gap_2()
                .child(section_title("Selected Batches & Baseline Anchor", cx))
                .child(
                    Label::new(format!(
                        "{selected_count} / {MAX_COMPARE_BATCHES} selected (min {MIN_COMPARE_BATCHES})"
                    ))
                    .text_xs()
                    .text_color(theme.muted_foreground),
                ),
        )
        .child(pills)
}

fn render_composite_strip(report: &ComparisonReport, cx: &App) -> impl IntoElement {
    let theme = cx.theme();
    let mut strip = div().h_flex().gap_3().flex_wrap();
    for (idx, (_, label, score, delta)) in report.composite_deltas.iter().enumerate() {
        let color_hex = BATCH_PALETTE_HEX[idx % BATCH_PALETTE_HEX.len()];
        let score_txt = score.map_or_else(|| "n/a".into(), |v| format!("{v:.1} pts"));
        let delta_txt = match delta {
            Some(d) if d.abs() < 1e-6 => "BASE".to_string(),
            Some(d) => format!("{d:+.2}%"),
            None => String::new(),
        };
        let delta_color = match *delta {
            Some(d) if d.abs() < 1e-6 => theme.info,
            Some(d) if d > 0.5 => theme.success,
            Some(d) if d < -0.5 => theme.danger,
            _ => theme.muted_foreground,
        };
        strip = strip.child(
            div()
                .v_flex()
                .px_3()
                .py_2()
                .gap_1()
                .rounded_md()
                .bg(theme.background)
                .border_1()
                .border_color(theme.border)
                .child(
                    div()
                        .h_flex()
                        .items_center()
                        .gap_1p5()
                        .child(div().size(px(8.0)).rounded_full().bg(hex_hsla(color_hex)))
                        .child(
                            Label::new(label.clone())
                                .text_xs()
                                .text_color(theme.muted_foreground),
                        ),
                )
                .child(
                    div()
                        .h_flex()
                        .items_baseline()
                        .gap_2()
                        .child(
                            Label::new(score_txt)
                                .text_sm()
                                .font_semibold()
                                .text_color(theme.foreground),
                        )
                        .child(Label::new(delta_txt).text_xs().text_color(delta_color)),
                ),
        );
    }

    surface_card(cx)
        .child(section_title("Composite Score Summary", cx))
        .child(strip)
}

fn render_warnings_banner(report: &ComparisonReport, cx: &App) -> impl IntoElement {
    let theme = cx.theme();
    let mut list = div().v_flex().gap_1();
    for warn in report.warnings.iter().take(4) {
        list = list.child(Label::new(warn.clone()).text_xs().text_color(theme.danger));
    }

    surface_card(cx)
        .border_color(theme.danger)
        .child(
            div()
                .h_flex()
                .items_center()
                .gap_2()
                .child(Tag::danger().small().child("CLOCK STRETCHING / WARNING"))
                .child(
                    Label::new(format!("{} diagnostic alert(s)", report.warnings.len()))
                        .text_xs()
                        .font_semibold()
                        .text_color(theme.danger),
                ),
        )
        .child(list)
}

fn render_hardware_diff_banner(
    report: &ComparisonReport,
    cx: &mut Context<CaliperApp>,
) -> impl IntoElement {
    let theme = cx.theme();
    let mut list = div().v_flex().gap_1();
    for diff in report.hardware_diffs.iter().take(4) {
        list = list.child(
            Label::new(format!(
                "[{}] {}: '{}' -> '{}'",
                diff.target_label, diff.field, diff.baseline_value, diff.target_value
            ))
            .text_xs()
            .text_color(theme.warning),
        );
    }

    let base_id = report.baseline_batch_id.clone();
    let target_id = report
        .hardware_diffs
        .first()
        .map(|d| d.target_batch_id.clone())
        .or_else(|| {
            report
                .batch_ids
                .iter()
                .find(|id| **id != report.baseline_batch_id)
                .cloned()
        })
        .unwrap_or_else(|| base_id.clone());

    surface_card(cx)
        .border_color(theme.warning)
        .child(
            div()
                .h_flex()
                .items_center()
                .justify_between()
                .gap_3()
                .child(
                    Label::new(format!(
                        "Hardware & Environment Differences Detected ({})",
                        report.hardware_diffs.len()
                    ))
                    .text_xs()
                    .font_semibold()
                    .text_color(theme.warning),
                )
                .child(
                    Button::new("compare-open-hw-diff")
                        .outline()
                        .small()
                        .label("Inspect Hardware Diff ->")
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.open_hardware_diff_drawer(base_id.clone(), target_id.clone(), cx);
                        })),
                ),
        )
        .child(list)
}

fn render_chart_mode_tabs(
    active: CompareChartMode,
    cx: &mut Context<CaliperApp>,
) -> impl IntoElement {
    let tabs = [
        ("chart-tab-bar", "Grouped Bar", CompareChartMode::GroupedBar),
        (
            "chart-tab-line",
            "Scaling & Telemetry Curves",
            CompareChartMode::MultiLine,
        ),
        (
            "chart-tab-radar",
            "Capability Radar (6D)",
            CompareChartMode::Radar,
        ),
        (
            "chart-tab-scatter",
            "Efficiency Scatter",
            CompareChartMode::Scatter,
        ),
    ];

    let mut row = div().h_flex().gap_2().flex_wrap();
    for (id, label, mode) in tabs {
        let mut btn = Button::new(id).small().label(label);
        if active == mode {
            btn = btn.primary();
        } else {
            btn = btn.outline();
        }
        row = row.child(btn.on_click(cx.listener(move |this, _, _, cx| {
            this.compare_chart_mode = mode;
            cx.notify();
        })));
    }
    row
}

fn render_active_chart_section(
    app: &CaliperApp,
    selected: &[BenchmarkBatch],
    report: &ComparisonReport,
    baseline_id: &str,
    using_sample: bool,
    cx: &mut Context<CaliperApp>,
) -> impl IntoElement {
    match app.compare_chart_mode {
        CompareChartMode::GroupedBar => render_grouped_bar_section(report, cx).into_any_element(),
        CompareChartMode::MultiLine => {
            render_multi_line_section(app, selected, baseline_id, using_sample, cx)
                .into_any_element()
        }
        CompareChartMode::Radar => {
            let radar = build_capability_radar(report);
            render_capability_radar_card(radar, cx).into_any_element()
        }
        CompareChartMode::Scatter => render_scatter_section(app, selected, cx).into_any_element(),
    }
}

fn render_grouped_bar_section(report: &ComparisonReport, cx: &App) -> impl IntoElement {
    let chart = build_grouped_bar_chart(report);
    if chart.rows.is_empty() {
        return surface_card(cx).child(
            Label::new("Selected batches have no overlapping workloads to compare.")
                .text_xs()
                .text_color(cx.theme().muted_foreground),
        );
    }
    let mut rows_el = div().v_flex().gap_3();
    for (idx, row) in chart.rows.into_iter().enumerate() {
        rows_el = rows_el.child(render_grouped_bar_card(row, idx, cx));
    }
    rows_el
}

fn render_multi_line_section(
    app: &CaliperApp,
    selected: &[BenchmarkBatch],
    baseline_id: &str,
    using_sample: bool,
    cx: &mut Context<CaliperApp>,
) -> impl IntoElement {
    let curve_workloads = list_curve_workloads(selected);
    let streams = app.cached_telemetry_streams(selected, using_sample);
    let telemetry_metrics = list_available_telemetry_metrics(&streams, None);

    let resolved_source = resolve_line_source(
        app.selected_line_source.as_ref(),
        &curve_workloads,
        &telemetry_metrics,
    );

    let mut selector_pills = div().h_flex().gap_2().flex_wrap();
    for (idx, opt) in curve_workloads.iter().enumerate() {
        let is_active = matches!(
            &resolved_source,
            Some(LineChartSource::Workload(wid)) if wid == &opt.workload_id
        );
        let wid = opt.workload_id.clone();
        let mut btn = Button::new(("line-src-wl", idx))
            .small()
            .label(short_batch_label(&opt.title, 30));
        btn = if is_active {
            btn.primary()
        } else {
            btn.outline()
        };
        selector_pills = selector_pills.child(btn.on_click(cx.listener(move |this, _, _, cx| {
            this.selected_line_source = Some(LineChartSource::Workload(wid.clone()));
            cx.notify();
        })));
    }

    for (idx, &metric) in telemetry_metrics.iter().enumerate() {
        let is_active = matches!(
            &resolved_source,
            Some(LineChartSource::Telemetry(m)) if *m == metric
        );
        let mut btn = Button::new(("line-src-tel", idx))
            .small()
            .label(format!("Telemetry: {}", metric.label()));
        btn = if is_active {
            btn.primary()
        } else {
            btn.outline()
        };
        selector_pills = selector_pills.child(btn.on_click(cx.listener(move |this, _, _, cx| {
            this.selected_line_source = Some(LineChartSource::Telemetry(metric));
            cx.notify();
        })));
    }

    let chart_model = match &resolved_source {
        Some(LineChartSource::Workload(wid)) => build_series_line_chart(selected, wid),
        Some(LineChartSource::Telemetry(metric)) => {
            build_telemetry_timeline_chart(&streams, None, *metric)
        }
        None => None,
    };

    let mut section = div().v_flex().gap_3();
    if !curve_workloads.is_empty() || !telemetry_metrics.is_empty() {
        section = section.child(
            surface_card(cx)
                .child(section_title("Curve / Telemetry Channel", cx))
                .child(selector_pills),
        );
    }

    match chart_model {
        Some(model) => section.child(render_multi_line_card(
            model,
            Some(baseline_id.to_string()),
            cx,
        )),
        None => section.child(
            surface_card(cx).child(
                Label::new(
                    "No series curves (thread scaling, cache ladder, thermal soak) or .tel.jsonl telemetry streams were found in the selected batches.",
                )
                .text_xs()
                .text_color(cx.theme().muted_foreground),
            ),
        ),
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
    let scatter_workloads = list_scatter_workloads(selected);
    let active_wid = app
        .selected_scatter_workload
        .as_ref()
        .filter(|wid| scatter_workloads.iter().any(|w| &w.workload_id == *wid))
        .cloned()
        .or_else(|| scatter_workloads.first().map(|w| w.workload_id.clone()));

    let mut wl_pills = div().h_flex().gap_2().flex_wrap();
    for (idx, opt) in scatter_workloads.iter().enumerate() {
        let is_active = active_wid.as_deref() == Some(opt.workload_id.as_str());
        let wid = opt.workload_id.clone();
        let mut btn = Button::new(("scatter-wl-btn", idx))
            .small()
            .label(short_batch_label(&opt.title, 28));
        btn = if is_active {
            btn.primary()
        } else {
            btn.outline()
        };
        wl_pills = wl_pills.child(btn.on_click(cx.listener(move |this, _, _, cx| {
            this.selected_scatter_workload = Some(wid.clone());
            cx.notify();
        })));
    }

    let x_axis_controls = div()
        .h_flex()
        .items_center()
        .gap_2()
        .child(
            Label::new("X-Axis:")
                .text_xs()
                .text_color(cx.theme().muted_foreground),
        )
        .child({
            let mut btn = Button::new("scatter-x-power")
                .small()
                .label("Avg Power (W)");
            btn = if app.scatter_x_axis == ScatterXAxis::AvgPowerW {
                btn.primary()
            } else {
                btn.outline()
            };
            btn.on_click(cx.listener(|this, _, _, cx| {
                this.scatter_x_axis = ScatterXAxis::AvgPowerW;
                cx.notify();
            }))
        })
        .child({
            let mut btn = Button::new("scatter-x-temp")
                .small()
                .label("Peak Temp (°C)");
            btn = if app.scatter_x_axis == ScatterXAxis::PeakTempC {
                btn.primary()
            } else {
                btn.outline()
            };
            btn.on_click(cx.listener(|this, _, _, cx| {
                this.scatter_x_axis = ScatterXAxis::PeakTempC;
                cx.notify();
            }))
        });

    let mut section = div().v_flex().gap_3();
    if !scatter_workloads.is_empty() {
        section = section.child(
            surface_card(cx)
                .child(
                    div()
                        .h_flex()
                        .items_center()
                        .justify_between()
                        .gap_3()
                        .flex_wrap()
                        .child(section_title("Workload & Efficiency Axis", cx))
                        .child(x_axis_controls),
                )
                .child(wl_pills),
        );
    }

    let scatter_model = active_wid
        .as_deref()
        .and_then(|wid| build_efficiency_scatter(selected, wid));

    match scatter_model {
        Some(model) => section.child(render_efficiency_scatter_card(model, app.scatter_x_axis, cx)),
        None => section.child(
            surface_card(cx).child(
                Label::new(
                    "No power or temperature telemetry summaries were found in the selected batches. Enable Live Telemetry on the Run tab (or preview the Sample Dataset).",
                )
                .text_xs()
                .text_color(cx.theme().muted_foreground),
            ),
        ),
    }
}
