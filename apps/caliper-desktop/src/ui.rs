//! Shared visual primitives for the Caliper desktop shell (WP-404 design system).
//!
//! All user-facing copy must go through [`t`] / [`tf`] with an English source key so the
//! `i18n_coverage` test can verify every string has a Simplified Chinese translation.

use crate::app::CaliperApp;
use caliper_view_logic::layout::{CARD_PADDING_X, MAX_PAGE_WIDTH, PAGE_PADDING_X};
use gpui_kit::component::label::Label;
use gpui_kit::component::*;
use gpui_kit::*;
use std::fmt::Display;

pub use caliper_view_logic::Lang;

/// Translates an English UI source string (see module docs).
pub fn t(lang: Lang, key: &'static str) -> &'static str {
    caliper_view_logic::tr(lang, key)
}

/// Translates a template with positional `{0}`, `{1}` placeholders.
pub fn tf(lang: Lang, key: &'static str, args: &[&dyn Display]) -> String {
    caliper_view_logic::trf(lang, key, args)
}

/// Converts a 24-bit RGB hex color into GPUI `Hsla`.
pub fn hex_hsla(hex: u32) -> Hsla {
    rgb(hex).into()
}

/// Scrollable page column: centered, width-capped, consistent padding and rhythm.
pub fn page() -> Div {
    div()
        .v_flex()
        .w_full()
        .max_w(px(MAX_PAGE_WIDTH + PAGE_PADDING_X * 2.0))
        .mx_auto()
        .px(px(PAGE_PADDING_X))
        .pt(px(18.0))
        .pb(px(28.0))
        .gap(px(14.0))
}

/// Page heading row: large title on the left, optional trailing controls on the right.
pub fn page_header(title: impl Into<SharedString>, trailing: Option<AnyElement>, cx: &App) -> Div {
    let theme = cx.theme();
    let accent = div()
        .flex_none()
        .w(px(4.0))
        .h(px(18.0))
        .rounded_full()
        .bg(linear_gradient(
            180.0,
            linear_color_stop(theme.primary, 0.0),
            linear_color_stop(theme.info, 1.0),
        ));
    let mut row = div()
        .h_flex()
        .items_center()
        .justify_between()
        .gap_4()
        .min_h(px(32.0))
        .child(
            div().h_flex().items_center().gap_2p5().child(accent).child(
                Label::new(title.into())
                    .text_xl()
                    .font_semibold()
                    .text_color(theme.foreground),
            ),
        );
    if let Some(el) = trailing {
        row = row.child(el);
    }
    row
}

/// Elevated content surface with restrained border and generous padding.
pub fn card(cx: &App) -> Div {
    let theme = cx.theme();
    div()
        .v_flex()
        .w_full()
        .min_w_0()
        .px(px(CARD_PADDING_X))
        .py(px(14.0))
        .gap_3()
        .rounded_lg()
        .bg(theme.group_box)
        .border_1()
        .border_color(theme.border.opacity(0.7))
        .shadow_xs()
}

/// Muted caption / helper text.
pub fn caption(text: impl Into<SharedString>, cx: &App) -> Label {
    Label::new(text.into())
        .text_xs()
        .text_color(cx.theme().muted_foreground)
}

/// Form field label + control stacked vertically.
pub fn field(label: impl Into<SharedString>, control: impl IntoElement, cx: &App) -> Div {
    div()
        .v_flex()
        .flex_1()
        .min_w_0()
        .gap_1p5()
        .child(caption(label, cx))
        .child(control)
}

/// Small filled color swatch used for batch identity.
pub fn swatch(color_hex: u32, size_px: f32) -> Div {
    div()
        .flex_none()
        .size(px(size_px))
        .rounded_full()
        .bg(hex_hsla(color_hex))
}

/// Thin horizontal divider.
pub fn divider(cx: &App) -> Div {
    div().w_full().h(px(1.0)).bg(cx.theme().border.opacity(0.6))
}

/// One option of a segmented control.
pub struct SegmentItem {
    pub label: SharedString,
    pub active: bool,
}

impl SegmentItem {
    pub fn new(label: impl Into<SharedString>, active: bool) -> Self {
        Self {
            label: label.into(),
            active,
        }
    }
}

/// Compact segmented control. `on_select(index)` is invoked with the clicked option index.
pub fn segmented(
    id: &'static str,
    items: Vec<SegmentItem>,
    on_select: impl Fn(&mut CaliperApp, usize, &mut Window, &mut Context<CaliperApp>) + Clone + 'static,
    cx: &mut Context<CaliperApp>,
) -> Div {
    let (muted, background, foreground, muted_fg) = {
        let theme = cx.theme();
        (
            theme.muted,
            theme.background,
            theme.foreground,
            theme.muted_foreground,
        )
    };
    let hover_bg = background.opacity(0.55);
    let mut row = div()
        .h_flex()
        .flex_wrap()
        .max_w_full()
        .items_center()
        .p(px(3.0))
        .gap(px(2.0))
        .rounded_md()
        .bg(muted)
        .border_1()
        .border_color(foreground.opacity(0.06));
    for (idx, item) in items.into_iter().enumerate() {
        let handler = on_select.clone();
        let mut seg = div()
            .id((id, idx))
            .h_flex()
            .items_center()
            .justify_center()
            .h(px(26.0))
            .px_3()
            .rounded(px(5.0))
            .cursor_pointer()
            .text_xs()
            .child(item.label);
        seg = if item.active {
            seg.bg(background)
                .text_color(foreground)
                .font_medium()
                .shadow_xs()
        } else {
            seg.text_color(muted_fg)
                .hover(move |s| s.bg(hover_bg).text_color(foreground))
        };
        row = row.child(if item.active {
            seg
        } else {
            seg.on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                handler(this, idx, window, cx);
                cx.notify();
            }))
        });
    }
    row
}

/// Selectable chip (used for workload / channel / tag pickers).
pub fn chip(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    active: bool,
    cx: &App,
) -> Stateful<Div> {
    let theme = cx.theme();
    let base = div()
        .id(id)
        .h_flex()
        .flex_none()
        .items_center()
        .h(px(26.0))
        .px_2p5()
        .rounded_md()
        .text_xs()
        .cursor_pointer()
        .border_1()
        .child(label.into());
    if active {
        base.bg(theme.primary.opacity(0.15))
            .border_color(theme.primary.opacity(0.6))
            .text_color(theme.foreground)
            .font_medium()
            .shadow_xs()
    } else {
        let hover_bg = theme.muted;
        let hover_border = theme.primary.opacity(0.35);
        let hover_fg = theme.foreground;
        base.border_color(theme.border.opacity(0.8))
            .text_color(theme.muted_foreground)
            .hover(move |s| {
                s.bg(hover_bg)
                    .border_color(hover_border)
                    .text_color(hover_fg)
            })
    }
}

/// Truncates long labels with an ellipsis (character based, CJK safe).
pub fn ellipsize(label: &str, max_chars: usize) -> String {
    let mut chars = label.chars();
    let collected: String = chars.by_ref().take(max_chars).collect();
    if chars.next().is_some() && max_chars > 2 {
        let prefix: String = collected.chars().take(max_chars - 1).collect();
        format!("{prefix}…")
    } else {
        collected
    }
}

/// Formats an ISO-8601 UTC timestamp like `2026-12-15T02:00:00Z` cleanly as `2026-12-15 02:00`.
pub fn format_short_timestamp(utc: &str) -> String {
    if utc.len() >= 16 && utc.as_bytes().get(10) == Some(&b'T') {
        format!("{} {}", &utc[..10], &utc[11..16])
    } else {
        utc.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::{ellipsize, format_short_timestamp};

    #[test]
    fn ellipsizes_ascii_and_cjk_labels() {
        assert_eq!(ellipsize("short", 10), "short");
        assert_eq!(ellipsize("BIOS 1402 | EXPO 6000", 10), "BIOS 1402…");
        assert_eq!(ellipsize("超频与散热调优对比测试", 6), "超频与散热…");
        assert_eq!(ellipsize("abc", 3), "abc");
    }

    #[test]
    fn formats_short_utc_timestamps() {
        assert_eq!(
            format_short_timestamp("2026-12-15T02:30:45Z"),
            "2026-12-15 02:30"
        );
        assert_eq!(format_short_timestamp("custom"), "custom");
    }
}
