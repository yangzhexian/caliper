pub mod batches;
pub mod compare;
pub mod run;
pub mod settings;

use gpui_kit::component::label::Label;
use gpui_kit::component::*;
use gpui_kit::*;

pub fn page_header(
    title: impl Into<SharedString>,
    subtitle: impl Into<SharedString>,
    cx: &App,
) -> Div {
    let theme = cx.theme();
    div()
        .v_flex()
        .gap_1()
        .child(
            Label::new(title.into())
                .text_xl()
                .font_semibold()
                .text_color(theme.foreground),
        )
        .child(
            Label::new(subtitle.into())
                .text_xs()
                .text_color(theme.muted_foreground),
        )
}

pub fn surface_card(cx: &App) -> Div {
    let theme = cx.theme();
    div()
        .v_flex()
        .p_4()
        .gap_3()
        .rounded_lg()
        .bg(theme.group_box)
        .border_1()
        .border_color(theme.border)
}

pub fn section_title(title: impl Into<SharedString>, cx: &App) -> impl IntoElement {
    Label::new(title.into())
        .text_sm()
        .font_semibold()
        .text_color(cx.theme().foreground)
}
