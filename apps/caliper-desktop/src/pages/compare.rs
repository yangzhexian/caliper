use crate::app::{ActiveTab, CaliperApp};
use crate::pages::{page_header, section_title, surface_card};
use caliper_core::Significance;
use caliper_view_logic::{GroupedBarChartModel, GroupedBarRow, build_grouped_bar_chart};
use gpui_kit::component::button::*;
use gpui_kit::component::label::Label;
use gpui_kit::component::tag::Tag;
use gpui_kit::component::*;
use gpui_kit::*;

pub fn render(app: &CaliperApp, cx: &mut Context<CaliperApp>) -> impl IntoElement {
    let (batches, using_sample) = app.compare_batches_slice();
    let Some(report) = app.current_report() else {
        return render_empty_state(cx).into_any_element();
    };
    let chart: GroupedBarChartModel = build_grouped_bar_chart(&report);

    let subtitle = if using_sample {
        "Previewing sample tuning batches — run a scenario on the Run tab to compare your own persisted batches."
    } else {
        "Comparing locally persisted Caliper batches (click a batch pill below to anchor Baseline)."
    };

    let mut page = div()
        .v_flex()
        .w_full()
        .p_6()
        .gap_5()
        .child(render_compare_header(subtitle, using_sample, cx))
        .child(render_baseline_selector(batches, app.baseline_idx, cx));

    if !report.composite_deltas.is_empty() {
        page = page.child(render_composite_strip(&report, cx));
    }

    if !report.hardware_diffs.is_empty() {
        page = page.child(render_hardware_diff_banner(&report, cx));
    }

    let mut rows_el = div().v_flex().gap_3();
    for row in chart.rows {
        rows_el = rows_el.child(render_bar_row(row, cx));
    }

    page.child(rows_el).into_any_element()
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
    subtitle: &'static str,
    using_sample: bool,
    cx: &mut Context<CaliperApp>,
) -> impl IntoElement {
    let mut row = div()
        .h_flex()
        .items_center()
        .justify_between()
        .gap_4()
        .child(page_header("Multi-Batch Comparison", subtitle, cx));

    if using_sample {
        row = row.child(Tag::warning().outline().small().child("Sample Preview"));
    } else {
        row = row.child(Tag::success().outline().small().child("Live Batches"));
    }
    row
}

fn render_baseline_selector(
    batches: &[caliper_core::BenchmarkBatch],
    baseline_idx: usize,
    cx: &mut Context<CaliperApp>,
) -> impl IntoElement {
    let mut badges = div().h_flex().gap_2().flex_wrap();
    for (idx, b) in batches.iter().enumerate() {
        let is_base = idx == baseline_idx;
        let label = if is_base {
            format!("BASE · {}", b.label)
        } else {
            b.label.clone()
        };
        let mut btn = Button::new(("compare-base-btn", idx)).small().label(label);
        if is_base {
            btn = btn.primary();
        } else {
            btn = btn.outline();
        }
        badges = badges.child(btn.on_click(cx.listener(move |this, _, _, cx| {
            this.baseline_idx = idx;
            cx.notify();
        })));
    }

    surface_card(cx)
        .child(section_title("Baseline Anchor", cx))
        .child(badges)
}

fn render_composite_strip(report: &caliper_core::ComparisonReport, cx: &App) -> impl IntoElement {
    let theme = cx.theme();
    let mut strip = div().h_flex().gap_3().flex_wrap();
    for (_, label, score, delta) in &report.composite_deltas {
        let score_txt = score.map_or_else(|| "n/a".into(), |v| format!("{v:.1} pts"));
        let delta_txt = match delta {
            Some(d) if d.abs() < 1e-6 => "BASE".to_string(),
            Some(d) => format!("{d:+.2}%"),
            None => String::new(),
        };
        let delta_color = match *delta {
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
                    Label::new(label.clone())
                        .text_xs()
                        .text_color(theme.muted_foreground),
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

fn render_hardware_diff_banner(
    report: &caliper_core::ComparisonReport,
    cx: &App,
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

    surface_card(cx)
        .border_color(theme.warning)
        .child(
            Label::new(format!(
                "Environment Differences Detected ({})",
                report.hardware_diffs.len()
            ))
            .text_xs()
            .font_semibold()
            .text_color(theme.warning),
        )
        .child(list)
}

fn render_bar_row(row: GroupedBarRow, cx: &App) -> impl IntoElement {
    let theme = cx.theme();
    let mut bars_el = div().v_flex().gap_2();

    for bar in row.bars {
        let delta_color = match bar.significance {
            Significance::Improved => theme.success,
            Significance::Regressed => theme.danger,
            Significance::Baseline => theme.info,
            Significance::WithinNoise => theme.muted_foreground,
        };
        let bar_width = (bar.fill_ratio * 340.0).max(8.0) as f32;
        let efficiency_hint = bar
            .perf_per_watt
            .map(|ppw| format!("{ppw:.1} pts/W"))
            .unwrap_or_default();

        bars_el = bars_el.child(
            div()
                .h_flex()
                .items_center()
                .gap_3()
                .child(
                    div().w(px(210.0)).child(
                        Label::new(bar.batch_label)
                            .text_xs()
                            .text_color(theme.foreground),
                    ),
                )
                .child(
                    div()
                        .w(px(340.0))
                        .h(px(12.0))
                        .rounded_sm()
                        .bg(theme.muted)
                        .child(
                            div()
                                .w(px(bar_width))
                                .h_full()
                                .rounded_sm()
                                .bg(rgb(bar.color_hex)),
                        ),
                )
                .child(
                    div().w(px(110.0)).child(
                        Label::new(bar.display_value)
                            .text_xs()
                            .font_semibold()
                            .text_color(theme.foreground),
                    ),
                )
                .child(
                    div().w(px(74.0)).child(
                        Label::new(bar.delta_label)
                            .text_xs()
                            .text_color(delta_color),
                    ),
                )
                .child(
                    Label::new(efficiency_hint)
                        .text_xs()
                        .text_color(theme.muted_foreground),
                ),
        );
    }

    surface_card(cx)
        .child(
            div()
                .h_flex()
                .items_center()
                .gap_2()
                .child(
                    Tag::secondary()
                        .small()
                        .outline()
                        .child(row.subsystem.display_name()),
                )
                .child(
                    Label::new(format!("{} ({})", row.title, row.unit_symbol))
                        .text_sm()
                        .font_semibold()
                        .text_color(theme.foreground),
                ),
        )
        .child(bars_el)
}
