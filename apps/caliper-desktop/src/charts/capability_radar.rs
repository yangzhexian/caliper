use crate::charts::render_batch_legend;
use crate::ui::{Lang, caption, card, hex_hsla, swatch, t};
use caliper_view_logic::layout::CARD_PADDING_X;
use caliper_view_logic::{
    RadarAxis, RadarChartModel, compute_radar_layout, page_content_width, summarize_radar_leaders,
};
use gpui_kit::component::chart::RadarChart;
use gpui_kit::component::*;
use gpui_kit::*;

/// Renders the six-dimension capability radar sized by the pure `compute_radar_layout`, which
/// guarantees the ring and its axis labels fit inside the visible card for the current window
/// width (with or without the Hardware Diff drawer) and, where possible, the viewport height.
pub fn render_capability_radar_card(
    lang: Lang,
    radar: RadarChartModel,
    viewport_w: f32,
    viewport_h: f32,
    drawer_open: bool,
    cx: &App,
) -> impl IntoElement {
    let theme = cx.theme();
    let leaders = summarize_radar_leaders(&radar);

    let legend_items: Vec<(String, u32)> = radar
        .batch_labels
        .iter()
        .cloned()
        .zip(radar.batch_colors.iter().copied())
        .collect();
    let legend = render_batch_legend(&legend_items, cx);

    let header = div()
        .h_flex()
        .items_center()
        .justify_between()
        .gap_3()
        .child(
            div()
                .text_sm()
                .font_medium()
                .text_color(theme.foreground)
                .child(t(lang, "Capability radar")),
        )
        .child(caption(t(lang, "100 = best selected batch per axis"), cx));

    if radar.axes.len() < 3 {
        return card(cx).child(header).child(legend).child(caption(
            t(
                lang,
                "At least 3 capability dimensions are needed. Run a broader scenario.",
            ),
            cx,
        ));
    }

    let inner_w = page_content_width(viewport_w, drawer_open) - CARD_PADDING_X * 2.0;
    let layout = compute_radar_layout(inner_w, viewport_h);

    let axes: Vec<RadarAxis> = radar
        .axes
        .iter()
        .map(|a| RadarAxis {
            axis_label: caliper_view_logic::tr(lang, &a.axis_label).to_string(),
            batch_values: a.batch_values.clone(),
        })
        .collect();

    let mut chart = RadarChart::new(axes)
        .id("capability-radar-chart")
        .appear(false)
        .max_value(100.0_f64)
        .outer_radius(layout.outer_radius)
        .grid(true)
        .grid_levels(4)
        .dot()
        .label(|axis: &RadarAxis| axis.axis_label.clone())
        .tooltip_value(|_, _, val| format!("{val:.0} / 100").into());

    for (idx, label) in radar.batch_labels.iter().enumerate() {
        let color = hex_hsla(radar.batch_colors[idx]);
        chart = chart
            .value(move |axis: &RadarAxis| axis.batch_values.get(idx).copied().unwrap_or(0.0))
            .stroke(color)
            .fill(color.opacity(0.14))
            .name(label.clone());
    }

    let chart_box = div()
        .flex_none()
        .w(px(layout.chart_width))
        .h(px(layout.chart_height))
        .overflow_hidden()
        .child(chart);
    let leaders_panel = render_leaders(lang, &leaders, layout.leaders_width, cx);

    let content = if layout.leaders_beside {
        div()
            .h_flex()
            .items_center()
            .gap(px(layout.leaders_gap))
            .child(chart_box)
            .child(leaders_panel)
    } else {
        div()
            .v_flex()
            .items_center()
            .gap_3()
            .child(chart_box)
            .child(leaders_panel)
    };

    card(cx).child(header).child(legend).child(content)
}

fn render_leaders(
    lang: Lang,
    leaders: &[caliper_view_logic::RadarAxisLeader],
    width: f32,
    cx: &App,
) -> impl IntoElement {
    let theme = cx.theme();
    let mut list = div()
        .v_flex()
        .flex_none()
        .w(px(width))
        .gap_2()
        .child(caption(t(lang, "Leader per axis"), cx));

    for item in leaders {
        let margin_text = item
            .runner_up_delta_pct
            .map(|d| format!("+{d:.1}%"))
            .unwrap_or_else(|| "—".into());
        list = list.child(
            div()
                .h_flex()
                .items_center()
                .gap_2()
                .text_xs()
                .child(
                    div()
                        .w(px(96.0))
                        .flex_none()
                        .truncate()
                        .text_color(theme.foreground)
                        .child(caliper_view_logic::tr(lang, &item.axis_label).to_string()),
                )
                .child(swatch(item.leader_color_hex, 7.0))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_color(theme.muted_foreground)
                        .child(item.leader_label.clone()),
                )
                .child(
                    div()
                        .flex_none()
                        .text_color(theme.success)
                        .child(margin_text),
                ),
        );
    }
    list
}
