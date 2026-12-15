use crate::charts::{hex_hsla, render_batch_legend, short_batch_label};
use crate::pages::surface_card;
use caliper_view_logic::{RadarAxis, RadarChartModel, summarize_radar_leaders};
use gpui_kit::component::chart::RadarChart;
use gpui_kit::component::label::Label;
use gpui_kit::component::tag::Tag;
use gpui_kit::component::*;
use gpui_kit::*;

/// Renders the Six-Dimension Hardware Capability Normalized Radar Chart card using `gpui-kit`'s
/// native multi-series `RadarChart` along with a companion dimension-leader breakdown.
pub fn render_capability_radar_card(radar: RadarChartModel, cx: &App) -> impl IntoElement {
    let theme = cx.theme();
    let legend_items: Vec<(String, u32)> = radar
        .batch_labels
        .iter()
        .cloned()
        .zip(radar.batch_colors.iter().copied())
        .collect();
    let leaders = summarize_radar_leaders(&radar);

    let header = div()
        .h_flex()
        .items_center()
        .justify_between()
        .gap_3()
        .child(
            div()
                .h_flex()
                .items_center()
                .gap_2()
                .child(
                    Label::new("Hardware Capability Radar (Normalized 0–100)")
                        .text_sm()
                        .font_semibold()
                        .text_color(theme.foreground),
                )
                .child(
                    Tag::info()
                        .small()
                        .outline()
                        .child(format!("{} / 6 dimensions", radar.axes.len())),
                ),
        )
        .child(
            Label::new("100 = highest scoring selected batch on each capability axis")
                .text_xs()
                .text_color(theme.muted_foreground),
        );

    if radar.axes.len() < 3 {
        return surface_card(cx)
            .child(header)
            .child(render_batch_legend(&legend_items, cx))
            .child(
                div()
                    .p_4()
                    .rounded_md()
                    .bg(theme.background)
                    .border_1()
                    .border_color(theme.border)
                    .child(
                        Label::new(
                            "At least 3 hardware capability dimensions with shared workloads are required to draw a radar polygon. Run a broader scenario (or switch to Sample Preview) to view all 6 dimensions.",
                        )
                        .text_xs()
                        .text_color(theme.muted_foreground),
                    ),
            )
            .child(render_leaders_panel(&leaders, cx));
    }

    let mut chart = RadarChart::new(radar.axes)
        .id("capability-radar-chart")
        .appear(false)
        .max_value(100.0_f64)
        .grid(true)
        .grid_levels(4)
        .dot()
        .label(|axis: &RadarAxis| axis.axis_label.clone())
        .tooltip_value(|_, _, val| format!("{val:.1} / 100").into());

    for (idx, label) in radar.batch_labels.iter().enumerate() {
        let color = hex_hsla(radar.batch_colors[idx]);
        chart = chart
            .value(move |axis: &RadarAxis| axis.batch_values.get(idx).copied().unwrap_or(0.0))
            .stroke(color)
            .fill(color.opacity(0.18))
            .name(label.clone());
    }

    surface_card(cx)
        .child(header)
        .child(render_batch_legend(&legend_items, cx))
        .child(
            div()
                .h_flex()
                .gap_5()
                .flex_wrap()
                .items_start()
                .child(div().flex_1().min_w(px(420.0)).h(px(360.0)).child(chart))
                .child(div().w(px(300.0)).child(render_leaders_panel(&leaders, cx))),
        )
}

fn render_leaders_panel(
    leaders: &[caliper_view_logic::RadarAxisLeader],
    cx: &App,
) -> impl IntoElement {
    let theme = cx.theme();
    let mut list = div()
        .v_flex()
        .gap_2()
        .p_3()
        .rounded_md()
        .bg(theme.background)
        .border_1()
        .border_color(theme.border)
        .child(
            Label::new("Dimension Leaders")
                .text_xs()
                .font_semibold()
                .text_color(theme.foreground),
        );

    for item in leaders {
        let margin_text = item
            .runner_up_delta_pct
            .map(|d| format!("+{d:.1}% vs #2"))
            .unwrap_or_else(|| "100.0".into());
        list = list.child(
            div()
                .v_flex()
                .gap_0p5()
                .pb_2()
                .border_b_1()
                .border_color(theme.border)
                .child(
                    div()
                        .h_flex()
                        .items_center()
                        .justify_between()
                        .gap_2()
                        .child(
                            Label::new(item.axis_label.clone())
                                .text_xs()
                                .font_semibold()
                                .text_color(theme.foreground),
                        )
                        .child(Label::new(margin_text).text_xs().text_color(theme.success)),
                )
                .child(
                    div()
                        .h_flex()
                        .items_center()
                        .gap_1p5()
                        .child(
                            div()
                                .size(px(8.0))
                                .rounded_full()
                                .bg(hex_hsla(item.leader_color_hex)),
                        )
                        .child(
                            Label::new(short_batch_label(&item.leader_label, 28))
                                .text_xs()
                                .text_color(theme.muted_foreground),
                        ),
                ),
        );
    }

    list
}
