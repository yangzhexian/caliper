use crate::app::CaliperApp;
use crate::charts::views::cached_box_style;
use crate::ui::{Lang, caption, card, divider, format_short_timestamp, page, page_header, t, tf};
use caliper_core::{BenchmarkBatch, VerificationStatus, WorkloadResult};
use caliper_view_logic::{
    batch_scenario_caption, format_metric_localized, format_points_number, workload_name,
};
use gpui_kit::component::button::*;
use gpui_kit::component::{IconName, *};
use gpui_kit::*;

pub const LIVE_PLOT_HEIGHT: f32 = 232.0;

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
        // Isolated 500 ms progress + stress status card.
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
    } else if app.is_running {
        if app.live_dimension_has_data() {
            // Isolated Argus-style smooth scrolling view: repaints at display refresh rate
            // without ever invalidating the outer dashboard or KPI tiles.
            app.live_stream_view
                .clone()
                .cached(cached_box_style(None, LIVE_PLOT_HEIGHT))
                .into_any_element()
        } else {
            div()
                .py_4()
                .child(caption(
                    t(lang, "No data for this sensor in the selected batches."),
                    cx,
                ))
                .into_any_element()
        }
    } else if app.cached_live_chart_model().is_some() {
        // After completion, show the full-run interactive plot across the entire session.
        app.live_plot_view
            .clone()
            .cached(cached_box_style(None, LIVE_PLOT_HEIGHT))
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
        // Isolated 500 ms KPI tiles + sparklines + chart header/legend view.
        .child(app.live_tiles_view.clone())
        .child(chart_section)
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
