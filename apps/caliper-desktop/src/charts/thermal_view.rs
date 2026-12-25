use crate::app::{CaliperApp, NoticeTone};
use crate::charts::tone_color;
use crate::charts::views::{PlotSlotView, cached_box_style};
use crate::ui::{
    Lang, SegmentItem, caption, card, chip, divider, ellipsize, hex_hsla, segmented, swatch, t, tf,
};
use caliper_view_logic::{
    MultiBatchLineChartModel, TelemetryDimension, ThermalCell, ThermalComparisonModel,
    ThermalComponentRow, direction_hint, missing_sensor_hint, unit_label, workload_name,
};
use gpui_kit::component::button::*;
use gpui_kit::component::*;
use gpui_kit::*;
use std::sync::Arc;

const LABEL_COL: f32 = 176.0;
const PEAK_COL: f32 = 64.0;
const AVG_COL: f32 = 88.0;
const DELTA_COL: f32 = 72.0;

/// Pre-computed view snapshot for the Thermals tab, cached in [`CaliperApp`] so hover frames never
/// re-parse telemetry streams.
pub struct ThermalViewData {
    pub comparison: Arc<ThermalComparisonModel>,
    pub component_available: Vec<bool>,
    pub timeline_model: Option<Arc<MultiBatchLineChartModel>>,
    pub plot_height: f32,
}

/// Renders the dedicated Hardware Thermal Comparison + Four-Dimension Sensor Timeline view
/// inside the `Compare` page (`CompareChartMode::Thermals`).
pub fn render_thermal_section(
    app: &CaliperApp,
    data: &ThermalViewData,
    plot_view: Entity<PlotSlotView>,
    cx: &mut Context<CaliperApp>,
) -> impl IntoElement {
    div()
        .v_flex()
        .w_full()
        .min_w_0()
        .gap(px(14.0))
        .child(render_thermal_comparison_card(app, &data.comparison, cx))
        .child(render_sensor_timeline_card(app, data, plot_view, cx))
}

fn render_thermal_comparison_card(
    app: &CaliperApp,
    model: &ThermalComparisonModel,
    cx: &mut Context<CaliperApp>,
) -> impl IntoElement {
    let lang = app.lang;
    let is_elevated = app.is_elevated;
    let is_running = app.is_running;
    let elevation_busy = app.elevation_busy;
    let elevation_notice = app.elevation_notice.clone();
    let any_missing = model.rows.iter().any(|r| !r.available);

    let elevate_btn = (!is_elevated && any_missing).then(|| {
        Button::new("thermal-restart-admin-btn")
            .outline()
            .small()
            .loading(elevation_busy)
            .disabled(is_running || elevation_busy)
            .label(t(lang, "Restart as administrator"))
            .on_click(cx.listener(|this, _, _, cx| {
                this.restart_as_administrator(cx);
            }))
    });

    let theme = cx.theme();
    let header = div()
        .h_flex()
        .flex_wrap()
        .items_baseline()
        .justify_between()
        .gap_2()
        .child(
            div()
                .text_sm()
                .font_semibold()
                .text_color(theme.foreground)
                .child(t(lang, "Hardware temperatures")),
        )
        .child(caption(
            t(lang, "Peak and average per batch. Lower is better."),
            cx,
        ));

    let mut body = card(cx).gap_2().child(header);
    for (idx, row) in model.rows.iter().enumerate() {
        if idx > 0 {
            body = body.child(divider(cx));
        }
        body = body.child(render_component_row(lang, row, idx, cx));
    }

    if model.has_steady_state() {
        body = body
            .child(divider(cx))
            .child(render_steady_state_table(lang, model, cx));
    }

    if let Some(btn) = elevate_btn {
        let hint_text = if matches!(
            app.pawnio_status,
            caliper_telemetry::PawnIoStatus::Ready { .. }
                | caliper_telemetry::PawnIoStatus::NeedsAdmin
        ) {
            t(
                lang,
                "PawnIO driver is installed. Elevate as administrator to read live CPU temperatures.",
            )
        } else {
            t(
                lang,
                "Elevate to read ACPI and shared-memory CPU temperature sensors.",
            )
        };
        body = body.child(divider(cx)).child(
            div()
                .h_flex()
                .flex_wrap()
                .items_center()
                .justify_between()
                .gap_3()
                .pt_0p5()
                .child(caption(hint_text, cx))
                .child(btn),
        );
    }

    if let Some(ref notice) = elevation_notice {
        let color = match notice.tone {
            NoticeTone::Error => cx.theme().danger,
            NoticeTone::Warning => cx.theme().warning,
            NoticeTone::Success => cx.theme().success,
            NoticeTone::Info => cx.theme().muted_foreground,
        };
        body = body.child(div().text_xs().text_color(color).child(notice.render(lang)));
    }

    body
}

fn render_component_row(
    lang: Lang,
    row: &ThermalComponentRow,
    row_idx: usize,
    cx: &App,
) -> impl IntoElement {
    let theme = cx.theme();
    let mut section = div().v_flex().gap_1p5().py_1().child(
        div()
            .text_xs()
            .font_medium()
            .text_color(theme.foreground)
            .child(t(lang, row.component.label())),
    );

    if !row.available {
        return section.child(caption(t(lang, missing_sensor_hint(row.component)), cx));
    }

    for (cell_idx, cell) in row.cells.iter().enumerate() {
        section = section.child(render_thermal_cell(
            lang,
            row,
            cell,
            row_idx * 16 + cell_idx,
            cx,
        ));
    }
    section
}

fn render_steady_state_table(
    lang: Lang,
    model: &ThermalComparisonModel,
    cx: &App,
) -> impl IntoElement {
    let theme = cx.theme();
    let header = div()
        .h_flex()
        .flex_wrap()
        .items_baseline()
        .justify_between()
        .gap_2()
        .child(
            div()
                .text_xs()
                .font_semibold()
                .text_color(theme.foreground)
                .child(t(lang, "Steady-State Thermal Balance (Final 1/3)")),
        )
        .child(caption(
            t(
                lang,
                "Final-1/3 thermal equilibrium metrics separate cooler and undervolt gains even at a 95 °C thermal wall.",
            ),
            cx,
        ));

    let mut out = div().v_flex().gap_2().pt_1().child(header);
    for (r_idx, row) in model.rows.iter().enumerate() {
        if !row.has_steady_state() {
            continue;
        }
        let is_cpu = row.component == caliper_view_logic::SensorComponent::Cpu;
        let clk_col_title = if is_cpu {
            t(lang, "Steady eff. clock")
        } else {
            t(lang, "Steady clock")
        };

        let col_hdr = |label: &'static str, w: f32| {
            div()
                .flex_none()
                .w(px(w))
                .text_right()
                .text_size(px(11.0))
                .text_color(theme.muted_foreground)
                .child(label)
        };
        let mut tbl = div().v_flex().gap_1().child(
            div()
                .h_flex()
                .items_center()
                .gap_2()
                .px_1p5()
                .py_1()
                .rounded(px(4.0))
                .bg(linear_gradient(
                    90.0,
                    linear_color_stop(theme.muted.opacity(0.45), 0.0),
                    linear_color_stop(theme.muted.opacity(0.22), 1.0),
                ))
                .child(
                    div()
                        .flex_1()
                        .min_w(px(140.0))
                        .text_size(px(11.0))
                        .font_medium()
                        .text_color(theme.foreground)
                        .child(t(lang, row.component.label())),
                )
                .child(col_hdr(t(lang, "Steady temp"), 116.0))
                .child(col_hdr(t(lang, "Steady power"), 114.0))
                .child(col_hdr(clk_col_title, 128.0))
                .child(col_hdr(t(lang, "TTI (%)"), 86.0))
                .child(col_hdr(t(lang, "CCD Delta"), 64.0)),
        );

        for (c_idx, cell) in row.cells.iter().enumerate() {
            if !cell.has_steady_state() {
                continue;
            }
            let temp_val = cell
                .steady_temp_c
                .map_or_else(|| "—".to_string(), |v| format!("{v:.1} °C"));
            let temp_delta = if cell.is_baseline && cell.steady_temp_c.is_some() {
                Some((t(lang, "Base").to_string(), theme.info))
            } else {
                cell.delta_steady_temp_c
                    .map(|d| (format!("{d:+.1}"), tone_color(cell.steady_temp_tone(), cx)))
            };

            let power_val = cell
                .steady_power_w
                .map_or_else(|| "—".to_string(), |v| format!("{v:.1} W"));
            let power_delta = if cell.is_baseline && cell.steady_power_w.is_some() {
                Some((t(lang, "Base").to_string(), theme.info))
            } else {
                cell.delta_steady_power_w
                    .map(|d| (format!("{d:+.1}"), theme.muted_foreground))
            };

            let clk_val = cell
                .steady_clock_mhz
                .map_or_else(|| "—".to_string(), |v| format!("{v:.0} MHz"));
            let clk_delta = if cell.is_baseline && cell.steady_clock_mhz.is_some() {
                Some((t(lang, "Base").to_string(), theme.info))
            } else {
                cell.delta_steady_clock_mhz
                    .map(|d| (format!("{d:+.0}"), tone_color(cell.steady_clock_tone(), cx)))
            };

            let tti_val = cell
                .tti_pct
                .map_or_else(|| "—".to_string(), |v| format!("{v:.2}%"));
            let tti_delta = if cell.is_baseline && cell.tti_pct.is_some() {
                Some((t(lang, "Base").to_string(), theme.info))
            } else {
                cell.delta_tti_pct
                    .map(|d| (format!("{d:+.2}"), tone_color(cell.tti_tone(), cx)))
            };

            let ccd_val = cell
                .ccd_delta_c
                .map_or_else(|| "—".to_string(), |v| format!("{v:.1} °C"));

            let metric_cell = |val: String, delta: Option<(String, Hsla)>, w: f32| {
                let mut el = div()
                    .h_flex()
                    .flex_none()
                    .w(px(w))
                    .items_baseline()
                    .justify_end()
                    .gap_1()
                    .child(
                        div()
                            .text_xs()
                            .font_medium()
                            .text_color(theme.foreground)
                            .child(val),
                    );
                if let Some((d_txt, d_col)) = delta {
                    el = el.child(
                        div()
                            .text_size(px(11.0))
                            .font_medium()
                            .text_color(d_col)
                            .child(d_txt),
                    );
                }
                el
            };

            let hover_bg = theme.muted.opacity(0.28);
            tbl = tbl.child(
                div()
                    .id(("steady-row", r_idx * 16 + c_idx))
                    .h_flex()
                    .items_center()
                    .gap_2()
                    .px_1p5()
                    .h(px(24.0))
                    .rounded(px(4.0))
                    .hover(move |s| s.bg(hover_bg))
                    .child(
                        div()
                            .h_flex()
                            .flex_1()
                            .min_w(px(140.0))
                            .items_center()
                            .gap_2()
                            .child(swatch(cell.color_hex, 7.0))
                            .child(
                                div()
                                    .min_w_0()
                                    .truncate()
                                    .text_xs()
                                    .text_color(theme.muted_foreground)
                                    .child(ellipsize(&cell.batch_label, 24)),
                            ),
                    )
                    .child(metric_cell(temp_val, temp_delta, 116.0))
                    .child(metric_cell(power_val, power_delta, 114.0))
                    .child(metric_cell(clk_val, clk_delta, 128.0))
                    .child(metric_cell(tti_val, tti_delta, 86.0))
                    .child(
                        div()
                            .flex_none()
                            .w(px(64.0))
                            .text_right()
                            .text_xs()
                            .text_color(theme.muted_foreground)
                            .child(ccd_val),
                    ),
            );
        }
        out = out.child(tbl);
    }
    out
}

fn render_thermal_cell(
    lang: Lang,
    row: &ThermalComponentRow,
    cell: &ThermalCell,
    id: usize,
    cx: &App,
) -> impl IntoElement {
    let theme = cx.theme();
    let color = hex_hsla(cell.color_hex);
    let hover_bg = theme.muted.opacity(0.35);

    // Dual-marker thermal bar: solid fill up to Avg °C + translucent extension up to Peak °C
    // with a crisp 2px peak marker so steady-state thermal load and peak headroom show together.
    let bar_track = match (cell.avg_c, cell.peak_c) {
        (Some(avg), Some(peak)) => {
            let peak_ratio = row.bar_fraction(peak);
            let avg_ratio = row.bar_fraction(avg).min(peak_ratio);
            div()
                .relative()
                .flex_1()
                .min_w(px(64.0))
                .h(px(8.0))
                .rounded_full()
                .bg(theme.muted.opacity(0.55))
                .border_1()
                .border_color(theme.border.opacity(0.35))
                .child(
                    div()
                        .absolute()
                        .top_0()
                        .left_0()
                        .h_full()
                        .w(relative(peak_ratio))
                        .rounded_full()
                        .bg(color.opacity(0.28)),
                )
                .child(
                    div()
                        .absolute()
                        .top_0()
                        .left_0()
                        .h_full()
                        .w(relative(avg_ratio))
                        .rounded_full()
                        .bg(linear_gradient(
                            90.0,
                            linear_color_stop(color.opacity(0.72), 0.0),
                            linear_color_stop(color, 1.0),
                        )),
                )
                .child(
                    div()
                        .absolute()
                        .top(px(-1.0))
                        .left(relative(peak_ratio))
                        .ml(px(-2.0))
                        .w(px(2.0))
                        .h(px(10.0))
                        .rounded_full()
                        .bg(color),
                )
        }
        (None, Some(peak)) => {
            let ratio = row.bar_fraction(peak);
            div()
                .flex_1()
                .min_w(px(64.0))
                .h(px(8.0))
                .rounded_full()
                .bg(theme.muted.opacity(0.55))
                .border_1()
                .border_color(theme.border.opacity(0.35))
                .child(
                    div()
                        .h_full()
                        .w(relative(ratio))
                        .rounded_full()
                        .bg(linear_gradient(
                            90.0,
                            linear_color_stop(color.opacity(0.72), 0.0),
                            linear_color_stop(color, 1.0),
                        )),
                )
        }
        _ => div()
            .flex_1()
            .min_w(px(64.0))
            .h(px(8.0))
            .rounded_full()
            .bg(theme.muted.opacity(0.35)),
    };

    let peak_text = match cell.peak_c {
        Some(v) => format!("{v:.1} °C"),
        None => t(lang, "No sensor").to_string(),
    };
    let avg_text = match cell.avg_c {
        Some(v) => tf(lang, "Avg {0}", &[&format!("{v:.1} °C")]),
        None => String::new(),
    };
    let delta_text = if cell.is_baseline {
        t(lang, "Base").to_string()
    } else if let Some(d) = cell.delta_peak_c {
        format!("{d:+.1} °C")
    } else {
        "—".to_string()
    };
    let delta_color = tone_color(cell.delta_tone(), cx);

    div()
        .id(("thermal-cell", id))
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
                .child(swatch(cell.color_hex, 8.0))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_xs()
                        .text_color(theme.muted_foreground)
                        .child(ellipsize(&cell.batch_label, 28)),
                ),
        )
        .child(bar_track)
        .child(
            div()
                .flex_none()
                .w(px(PEAK_COL))
                .text_right()
                .text_xs()
                .font_medium()
                .text_color(if cell.peak_c.is_some() {
                    theme.foreground
                } else {
                    theme.muted_foreground
                })
                .child(peak_text),
        )
        .child(
            div()
                .flex_none()
                .w(px(AVG_COL))
                .text_right()
                .text_xs()
                .text_color(theme.muted_foreground)
                .child(avg_text),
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
}

fn render_sensor_timeline_card(
    app: &CaliperApp,
    data: &ThermalViewData,
    plot_view: Entity<PlotSlotView>,
    cx: &mut Context<CaliperApp>,
) -> impl IntoElement {
    let lang = app.lang;
    let dim = app.thermal_dimension;

    let dim_items = TelemetryDimension::ALL
        .iter()
        .map(|d| SegmentItem::new(t(lang, d.label()), *d == dim))
        .collect();
    let dim_ctl = segmented(
        "thermal-dim-seg",
        dim_items,
        |this: &mut CaliperApp, idx, _, cx| {
            this.set_thermal_dimension(TelemetryDimension::ALL[idx], cx);
        },
        cx,
    );

    let metrics = dim.metrics();
    let active_metric = dim.metric_for(app.thermal_component).unwrap_or(metrics[0]);

    let mut comp_chips = div().h_flex().items_center().gap_1p5().flex_wrap();
    for (idx, &m) in metrics.iter().enumerate() {
        let comp = m.component();
        let active = m == active_metric;
        let has_data = data.component_available.get(idx).copied().unwrap_or(false);
        let label = if has_data {
            t(lang, comp.label()).to_string()
        } else {
            format!("{} ({})", t(lang, comp.label()), t(lang, "No sensor"))
        };
        comp_chips = comp_chips.child(chip(("thermal-comp", idx), label, active, cx).on_click(
            cx.listener(move |this, _, _, cx| {
                this.set_thermal_component(comp, cx);
            }),
        ));
    }

    let theme = cx.theme();

    let controls = div()
        .h_flex()
        .flex_wrap()
        .items_center()
        .justify_between()
        .gap_3()
        .child(
            div()
                .h_flex()
                .flex_wrap()
                .items_center()
                .gap_3()
                .child(
                    div()
                        .text_sm()
                        .font_semibold()
                        .text_color(theme.foreground)
                        .child(t(lang, "Sensor timeline")),
                )
                .child(dim_ctl),
        )
        .child(comp_chips);

    let chart_body = match data.timeline_model.as_deref() {
        Some(model) => {
            let unit = unit_label(lang, &model.unit_symbol);
            let mut legend = div().h_flex().gap_4().flex_wrap().items_center();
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
                            .child(ellipsize(&s.batch_label, 28)),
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

            let sub_header = div()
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
                                .text_xs()
                                .font_medium()
                                .text_color(theme.foreground)
                                .child(
                                    workload_name(lang, &model.workload_id, &model.title)
                                        .to_string(),
                                ),
                        )
                        .child(caption(unit, cx)),
                )
                .child(caption(t(lang, direction_hint(model.direction)), cx));

            div()
                .v_flex()
                .gap_2()
                .child(sub_header)
                .child(legend)
                .child(plot_view.cached(cached_box_style(None, data.plot_height)))
                .into_any_element()
        }
        None => {
            let msg = if dim == TelemetryDimension::Temperature {
                t(lang, missing_sensor_hint(active_metric.component()))
            } else {
                t(lang, "No data for this sensor in the selected batches.")
            };
            div().py_6().child(caption(msg, cx)).into_any_element()
        }
    };

    card(cx).gap_3().child(controls).child(chart_body)
}
