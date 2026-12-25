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
        .rounded_lg()
        .bg(theme.muted.opacity(0.20))
        .border_1()
        .border_color(theme.border.opacity(0.35))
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

    let row_hover = theme.muted.opacity(0.42);
    for (idx, item) in leaders.iter().enumerate() {
        let margin_text = item
            .runner_up_delta_pct
            .map(|d| format!("+{d:.1}%"))
            .unwrap_or_else(|| "—".into());
        let has_margin = item.runner_up_delta_pct.is_some();
        let margin_pill = div()
            .flex_none()
            .px_1p5()
            .py(px(1.5))
            .rounded(px(5.0))
            .bg(if has_margin {
                theme.success.opacity(0.13)
            } else {
                theme.muted.opacity(0.5)
            })
            .text_color(if has_margin {
                theme.success
            } else {
                theme.muted_foreground
            })
            .child(margin_text);
        list = list.child(
            div()
                .id(("radar-leader-row", idx))
                .h_flex()
                .items_center()
                .gap_2()
                .px_2()
                .py_1p5()
                .rounded_md()
                .bg(theme.muted.opacity(0.22))
                .border_1()
                .border_color(theme.border.opacity(0.3))
                .text_xs()
                .hover(move |s| s.bg(row_hover))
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
                .child(margin_pill),
        );
    }
    list
}
