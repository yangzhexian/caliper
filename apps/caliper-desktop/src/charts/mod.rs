pub mod capability_radar;
pub mod efficiency_scatter;
pub mod grouped_bar;
pub mod multi_line;
pub mod thermal_view;
pub mod views;

use crate::ui::{ellipsize, hex_hsla, swatch};
use caliper_core::Significance;
use caliper_view_logic::{TooltipMetricRow, TooltipTone};
use gpui_kit::component::*;
use gpui_kit::*;

/// Maps a semantic tooltip tone to the active theme's foreground/status color.
pub fn tone_color(tone: TooltipTone, cx: &App) -> Hsla {
    let theme = cx.theme();
    match tone {
        TooltipTone::Neutral => theme.foreground,
        TooltipTone::Positive => theme.success,
        TooltipTone::Negative => theme.danger,
        TooltipTone::Info => theme.info,
        TooltipTone::Warning => theme.warning,
    }
}

/// Maps comparison significance to the active theme's semantic color.
pub fn significance_color(sig: Significance, cx: &App) -> Hsla {
    let theme = cx.theme();
    match sig {
        Significance::Improved => theme.success,
        Significance::Regressed => theme.danger,
        Significance::Baseline => theme.info,
        Significance::WithinNoise => theme.muted_foreground,
    }
}

/// Renders a horizontal color-swatch legend strip shared by multi-batch charts.
pub fn render_batch_legend(items: &[(String, u32)], cx: &App) -> Div {
    let theme = cx.theme();
    let mut strip = div().h_flex().gap_4().flex_wrap().items_center();
    for (label, color_hex) in items {
        strip = strip.child(
            div()
                .h_flex()
                .items_center()
                .gap_1p5()
                .child(swatch(*color_hex, 8.0))
                .child(
                    div()
                        .text_xs()
                        .text_color(theme.muted_foreground)
                        .child(ellipsize(label, 32)),
                ),
        );
    }
    strip
}

/// Renders a structured key/value detail list used inside chart hover tooltips.
pub fn render_tooltip_detail_rows(
    title: String,
    accent_hex: u32,
    rows: &[TooltipMetricRow],
    cx: &App,
) -> Div {
    let theme = cx.theme();
    let mut container = div().v_flex().gap_1().min_w(px(200.0)).child(
        div()
            .h_flex()
            .items_center()
            .gap_1p5()
            .pb_1()
            .mb_0p5()
            .border_b_1()
            .border_color(theme.border)
            .child(div().size(px(8.0)).rounded_full().bg(hex_hsla(accent_hex)))
            .child(
                div()
                    .text_xs()
                    .font_semibold()
                    .text_color(theme.foreground)
                    .child(title),
            ),
    );

    for row in rows {
        let val_color = tone_color(row.tone, cx);
        container = container.child(
            div()
                .h_flex()
                .items_center()
                .justify_between()
                .gap_4()
                .text_xs()
                .child(
                    div()
                        .text_color(theme.muted_foreground)
                        .child(row.label.clone()),
                )
                .child(
                    div()
                        .font_medium()
                        .text_color(val_color)
                        .child(row.value.clone()),
                ),
        );
    }
    container
}
