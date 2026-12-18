use crate::charts::render_batch_legend;
use crate::charts::views::{PlotSlotView, cached_box_style};
use crate::ui::{Lang, caption, card, swatch, t};
use caliper_view_logic::{RadarAxisLeader, RadarChartModel, RadarLayout};
use gpui_kit::component::*;
use gpui_kit::*;

/// Renders the six-dimension capability radar inside a `.cached(...)` isolated plot slot, sized by
/// `compute_radar_layout` so the ring and axis labels fit cleanly with or without right drawers.
pub fn render_capability_radar_card(
    lang: Lang,
    radar: &RadarChartModel,
    leaders: &[RadarAxisLeader],
    plot_view: Entity<PlotSlotView>,
    layout: RadarLayout,
    cx: &App,
) -> impl IntoElement {
    let theme = cx.theme();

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

    let chart_box = div()
        .flex_none()
        .w(px(layout.chart_width))
        .h(px(layout.chart_height))
        .overflow_hidden()
        .child(plot_view.cached(cached_box_style(
            Some(layout.chart_width),
            layout.chart_height,
        )));
    let leaders_panel = render_leaders(lang, leaders, layout.leaders_width, cx);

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
    leaders: &[RadarAxisLeader],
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
