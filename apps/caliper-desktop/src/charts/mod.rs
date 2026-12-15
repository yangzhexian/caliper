pub mod capability_radar;
pub mod efficiency_scatter;
pub mod grouped_bar;
pub mod multi_line;

use caliper_core::Significance;
use caliper_view_logic::{TooltipMetricRow, TooltipTone};
use gpui_kit::component::label::Label;
use gpui_kit::component::*;
use gpui_kit::*;

/// Converts a 24-bit RGB hex color into GPUI `Hsla`.
pub fn hex_hsla(hex: u32) -> Hsla {
    rgb(hex).into()
}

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

/// Truncates long batch labels gracefully with an ellipsis for tight chart axes.
pub fn short_batch_label(label: &str, max_chars: usize) -> String {
    let mut chars = label.chars();
    let collected: String = chars.by_ref().take(max_chars).collect();
    if chars.next().is_some() && max_chars > 2 {
        let prefix: String = collected.chars().take(max_chars - 1).collect();
        format!("{prefix}…")
    } else {
        collected
    }
}

/// Renders a horizontal color-swatch legend strip shared by multi-batch charts.
pub fn render_batch_legend(items: &[(String, u32)], cx: &App) -> Div {
    let theme = cx.theme();
    let mut strip = div().h_flex().gap_3().flex_wrap().items_center();
    for (label, color_hex) in items {
        strip = strip.child(
            div()
                .h_flex()
                .items_center()
                .gap_1p5()
                .child(div().size(px(10.0)).rounded_full().bg(hex_hsla(*color_hex)))
                .child(
                    Label::new(label.clone())
                        .text_xs()
                        .text_color(theme.foreground),
                ),
        );
    }
    strip
}

/// Renders a structured key/value detail list inside custom `BarChart::tooltip_content`.
pub fn render_tooltip_detail_rows(
    title: String,
    accent_hex: u32,
    rows: &[TooltipMetricRow],
    cx: &App,
) -> Div {
    let theme = cx.theme();
    let mut container = div().v_flex().gap_1().min_w(px(210.0)).child(
        div()
            .h_flex()
            .items_center()
            .gap_1p5()
            .pb_1()
            .border_b_1()
            .border_color(theme.border)
            .child(div().size(px(8.0)).rounded_full().bg(hex_hsla(accent_hex)))
            .child(
                Label::new(title)
                    .text_xs()
                    .font_semibold()
                    .text_color(theme.foreground),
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
                .child(
                    Label::new(row.label.clone())
                        .text_xs()
                        .text_color(theme.muted_foreground),
                )
                .child(
                    Label::new(row.value.clone())
                        .text_xs()
                        .font_semibold()
                        .text_color(val_color),
                ),
        );
    }
    container
}
