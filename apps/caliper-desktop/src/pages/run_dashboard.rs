use crate::app::CaliperApp;
use crate::charts::views::{cached_box_style, render_multi_sparkline};
use crate::ui::{
    Lang, caption, card, divider, format_short_timestamp, hex_hsla, page, page_header, swatch, t,
    tf,
};
use caliper_core::{BenchmarkBatch, VerificationStatus, WorkloadResult};
use caliper_view_logic::{
    TelemetryDimension, batch_scenario_caption, format_live_value, format_metric_localized,
    format_points_number, live_readings, unit_label, workload_name,
};
use gpui_kit::component::button::*;
use gpui_kit::component::{IconName, *};
use gpui_kit::*;

pub const LIVE_PLOT_HEIGHT: f32 = 224.0;
const SPARKLINE_MAX_POINTS: usize = 64;
const SPARKLINE_HEIGHT: f32 = 26.0;

pub fn render(app: &CaliperApp, cx: &mut Context<CaliperApp>) -> impl IntoElement {
    let lang = app.lang;
    let title = if app.run_title.trim().is_empty() {
        t(lang, "Run Benchmark").to_string()
    } else {
        app.run_title.clone()
    };

    let mut col = page()
        .child(page_header(
            title,
            Some(render_header_actions(app, cx).into_any_element()),
            cx,
        ))
        // Isolated 1 Hz progress card view so timer ticks don't invalidate the live plot.
        .child(app.live_progress_view.clone())
        .child(render_live_sensors_card(app, cx));

    if let Some(ref batch) = app.last_completed_batch
        && !app.is_running
    {
        col = col.child(render_result_card(app, batch, cx));
    }
    col
}

fn render_header_actions(app: &CaliperApp, cx: &mut Context<CaliperApp>) -> impl IntoElement {
    let lang = app.lang;
    let mut actions = div().h_flex().items_center().gap_2();

    if app.is_running {
        actions = actions.child(
            Button::new("dash-stop-btn")
                .danger()
                .outline()
                .small()
                .loading(app.stop_requested)
                .disabled(app.stop_requested)
                .label(if app.stop_requested {
                    t(lang, "Stopping…")
                } else {
                    t(lang, "Stop")
                })
                .on_click(cx.listener(|this, _, _, cx| {
                    this.stop_benchmark(cx);
                })),
        );
    } else {
        actions = actions.child(
            Button::new("dash-back-setup-btn")
                .ghost()
                .small()
                .label(t(lang, "Back to setup"))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.close_dashboard(cx);
                })),
        );
        if app.last_completed_batch.is_some() {
            let compare_label = if app.has_quick_compare_baseline() {
                t(lang, "Compare with previous")
            } else {
                t(lang, "Open in Compare")
            };
            actions = actions.child(
                Button::new("dash-compare-primary-btn")
                    .primary()
                    .small()
                    .icon(IconName::ChartPie)
                    .label(compare_label)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.compare_last_run(cx);
                    })),
            );
        }
    }
    actions
}

fn render_live_sensors_card(app: &CaliperApp, cx: &mut Context<CaliperApp>) -> impl IntoElement {
    let lang = app.lang;

    if !app.run_telemetry_active {
        return card(cx)
            .gap_2()
            .child(caption(t(lang, "Live sensors"), cx))
            .child(caption(t(lang, "Live telemetry is off for this run."), cx));
    }

    let mut tiles = div().h_flex().flex_wrap().gap_2p5().w_full();
    for (idx, dim) in TelemetryDimension::ALL.into_iter().enumerate() {
        let active = app.dashboard_dimension == dim;
        tiles = tiles.child(render_dimension_tile(app, idx, dim, active, cx));
    }
    let theme = cx.theme();

    let chart_section = if app.live_buffer.is_empty() {
        div()
            .py_6()
            .child(caption(
                if app.is_running {
                    t(lang, "Waiting for the first sensor sample…")
                } else {
                    t(lang, "No sensor")
                },
                cx,
            ))
            .into_any_element()
    } else if let Some(model) = app.cached_live_chart_model() {
        let unit = unit_label(lang, &model.unit_symbol);
        let mut legend = div().h_flex().flex_wrap().items_center().gap_4();
        for s in &model.series {
            let mut item = div()
                .h_flex()
                .items_center()
                .gap_1p5()
                .text_xs()
                .child(swatch(s.color_hex, 8.0))
                .child(
                    div()
                        .text_color(theme.muted_foreground)
                        .child(s.batch_label.clone()),
                );
            if let Some(peak) = s.extra_metrics.get("peak") {
                item = item.child(
                    div()
                        .text_color(theme.foreground)
                        .child(format!("{} {peak:.1} {unit}", t(lang, "Peak"))),
                );
            }
            legend = legend.child(item);
        }

        div()
            .v_flex()
            .gap_2()
            .child(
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
                            .child(
                                div()
                                    .text_sm()
                                    .font_medium()
                                    .text_color(theme.foreground)
                                    .child(t(lang, app.dashboard_dimension.label())),
                            )
                            .child(caption(unit, cx)),
                    )
                    .child(legend),
            )
            .child(
                app.live_plot_view
                    .clone()
                    .cached(cached_box_style(None, LIVE_PLOT_HEIGHT)),
            )
            .into_any_element()
    } else {
        div()
            .py_4()
            .child(caption(
                t(lang, "No data for this sensor in the selected batches."),
                cx,
            ))
            .into_any_element()
    };

    card(cx)
        .gap_3()
        .child(caption(t(lang, "Live sensors"), cx))
        .child(tiles)
        .child(divider(cx))
        .child(chart_section)
}

fn render_dimension_tile(
    app: &CaliperApp,
    idx: usize,
    dim: TelemetryDimension,
    active: bool,
    cx: &mut Context<CaliperApp>,
) -> impl IntoElement {
    let lang = app.lang;
    let theme = cx.theme();
    let (primary, border, fg, muted, hover_bg) = (
        theme.primary,
        theme.border,
        theme.foreground,
        theme.muted_foreground,
        theme.muted.opacity(0.45),
    );
    let readings = live_readings(&app.live_buffer, dim);
    let has_samples = !app.live_buffer.is_empty();
    let y_domain = app.live_buffer.stabilized_domain(dim);

    // Collect smoothed sparklines for every available channel (CPU & GPU) on the stabilized domain.
    let sparkline_series: Vec<(Vec<f64>, u32)> = readings
        .iter()
        .filter(|r| r.available())
        .map(|r| {
            (
                app.live_buffer
                    .smoothed_sparkline_values(r.metric, SPARKLINE_MAX_POINTS),
                r.metric.component().color_hex(),
            )
        })
        .filter(|(vals, _)| vals.len() >= 2)
        .collect();

    let mut rows = div().v_flex().gap_2();
    for (r_idx, reading) in readings.iter().enumerate() {
        let comp = reading.metric.component();
        let comp_color = hex_hsla(comp.color_hex());
        let current_text = if reading.available() {
            format_live_value(reading.metric, reading.current)
        } else if has_samples {
            t(lang, "No sensor").to_string()
        } else {
            "—".to_string()
        };
        let peak_text = reading.peak.map(|p| {
            tf(
                lang,
                "Peak {0}",
                &[&format_live_value(reading.metric, Some(p))],
            )
        });

        let val_el = if r_idx == 0 && reading.available() {
            div()
                .text_base()
                .font_semibold()
                .text_color(fg)
                .child(current_text)
        } else {
            div()
                .text_sm()
                .font_semibold()
                .text_color(if reading.available() { fg } else { muted })
                .child(current_text)
        };

        let header_row = div()
            .h_flex()
            .items_center()
            .justify_between()
            .gap_2()
            .min_w_0()
            .child(
                div()
                    .h_flex()
                    .items_center()
                    .gap_1p5()
                    .min_w_0()
                    .child(swatch(comp.color_hex(), 7.0))
                    .child(
                        div()
                            .text_xs()
                            .text_color(muted)
                            .truncate()
                            .child(t(lang, comp.label())),
                    ),
            )
            .child(
                div()
                    .h_flex()
                    .flex_none()
                    .items_baseline()
                    .gap_1p5()
                    .child(val_el)
                    .children(
                        peak_text.map(|p| div().text_size(px(11.0)).text_color(muted).child(p)),
                    ),
            );

        // Sleek stabilized level indicator bar per channel.
        let level_bar = div()
            .w_full()
            .h(px(3.0))
            .rounded_full()
            .bg(theme.muted.opacity(0.45))
            .overflow_hidden()
            .children(reading.available().then(|| {
                let frac = reading.fill_ratio.clamp(0.02, 1.0);
                div()
                    .h_full()
                    .w(relative(frac))
                    .rounded_full()
                    .bg(comp_color.opacity(0.85))
            }));

        rows = rows.child(div().v_flex().gap_1().child(header_row).child(level_bar));
    }

    let mut tile = div()
        .id(("dash-dim-tile", idx))
        .v_flex()
        .flex_1()
        .min_w(px(200.0))
        .gap_2()
        .px_3()
        .py_2p5()
        .rounded_md()
        .border_1()
        .cursor_pointer()
        .child(
            div()
                .text_xs()
                .font_medium()
                .text_color(if active { fg } else { muted })
                .child(t(lang, dim.label())),
        )
        .child(rows)
        .on_click(cx.listener(move |this, _, _, cx| {
            this.set_dashboard_dimension(dim, cx);
        }));

    if !sparkline_series.is_empty() {
        tile = tile.child(render_multi_sparkline(
            sparkline_series,
            y_domain,
            SPARKLINE_HEIGHT,
        ));
    }

    if active {
        tile.bg(primary.opacity(0.08))
            .border_color(primary.opacity(0.55))
    } else {
        tile.bg(theme.background.opacity(0.35))
            .border_color(border.opacity(0.65))
            .hover(move |s| s.bg(hover_bg))
    }
}

fn render_result_card(
    app: &CaliperApp,
    batch: &BenchmarkBatch,
    cx: &mut Context<CaliperApp>,
) -> impl IntoElement {
    let lang = app.lang;
    let theme = cx.theme();
    let (fg, muted, warning) = (theme.foreground, theme.muted_foreground, theme.warning);
    let score = batch
        .composite_score
        .map_or_else(|| "—".to_string(), format_points_number);

    let mut sub_row = div().h_flex().flex_wrap().items_center().gap_3();
    if let Some(scen) = batch_scenario_caption(batch, lang) {
        sub_row = sub_row.child(caption(scen, cx));
    }
    sub_row = sub_row.child(caption(format_short_timestamp(&batch.created_at_utc), cx));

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
                .child(sub_row),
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

    let mut footer = div().h_flex().items_center().justify_between().gap_3();
    if !batch.warnings.is_empty() {
        let detail = batch.warnings.join("\n");
        footer = footer.child(
            div()
                .id("dash-run-warnings")
                .text_xs()
                .text_color(warning)
                .child(tf(lang, "{0} run notes", &[&batch.warnings.len()]))
                .tooltip(move |window, cx| {
                    gpui_kit::component::tooltip::Tooltip::new(detail.clone()).build(window, cx)
                }),
        );
    } else {
        footer = footer.child(div());
    }

    let compare_label = if app.has_quick_compare_baseline() {
        t(lang, "Compare with previous")
    } else {
        t(lang, "Open in Compare")
    };
    footer = footer.child(
        div()
            .h_flex()
            .items_center()
            .gap_2()
            .child(
                Button::new("dash-footer-back-btn")
                    .ghost()
                    .small()
                    .label(t(lang, "Back to setup"))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.close_dashboard(cx);
                    })),
            )
            .child(
                Button::new("dash-footer-compare-btn")
                    .primary()
                    .small()
                    .label(compare_label)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.compare_last_run(cx);
                    })),
            ),
    );

    card(cx).child(header).child(table).child(footer)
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
