use crate::app::CaliperApp;
use caliper_core::BenchmarkBatch;
use caliper_view_logic::{
    DiffSeverity, HardwareDiffRow, HardwareDiffSummary, build_hardware_diff_rows,
};
use gpui_kit::component::button::*;
use gpui_kit::component::label::Label;
use gpui_kit::component::scroll::ScrollableElement;
use gpui_kit::component::separator::Separator;
use gpui_kit::component::tag::Tag;
use gpui_kit::component::*;
use gpui_kit::*;

/// Renders the collapsible right-hand Hardware Fingerprint Diff drawer shared by Batches and Compare.
pub fn render(app: &CaliperApp, cx: &mut Context<CaliperApp>) -> Option<Div> {
    let base_id = app.diff_baseline_id.as_deref()?;
    let target_id = app.diff_target_id.as_deref()?;
    let baseline = app.find_batch_by_id(base_id)?;
    let target = app.find_batch_by_id(target_id)?;

    let summary = build_hardware_diff_rows(&baseline.hardware, &target.hardware);
    let theme = cx.theme();

    Some(
        div()
            .v_flex()
            .w(px(416.0))
            .h_full()
            .bg(theme.sidebar)
            .border_l_1()
            .border_color(theme.border)
            .child(render_drawer_header(
                baseline,
                target,
                &summary,
                app.diff_only_changed,
                cx,
            ))
            .child(Separator::horizontal())
            .child(render_diff_rows(&summary, app.diff_only_changed, cx)),
    )
}

fn render_drawer_header(
    baseline: &BenchmarkBatch,
    target: &BenchmarkBatch,
    summary: &HardwareDiffSummary,
    only_changed: bool,
    cx: &mut Context<CaliperApp>,
) -> impl IntoElement {
    let theme = cx.theme();

    div()
        .v_flex()
        .p_4()
        .gap_3()
        .child(
            div()
                .h_flex()
                .items_center()
                .justify_between()
                .gap_2()
                .child(
                    Label::new("Hardware Fingerprint Diff")
                        .text_sm()
                        .font_semibold()
                        .text_color(theme.foreground),
                )
                .child(
                    div()
                        .h_flex()
                        .items_center()
                        .gap_1()
                        .child(
                            Button::new("hw-diff-swap-btn")
                                .ghost()
                                .small()
                                .label("Swap A/B")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.swap_hardware_diff_pair(cx);
                                })),
                        )
                        .child(
                            Button::new("hw-diff-close-btn")
                                .outline()
                                .small()
                                .label("Close")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.close_hardware_diff_drawer(cx);
                                })),
                        ),
                ),
        )
        .child(render_pair_summary(baseline, target, cx))
        .child(render_status_banner(summary, cx))
        .child(render_filter_toggle(summary, only_changed, cx))
}

fn render_pair_summary(
    baseline: &BenchmarkBatch,
    target: &BenchmarkBatch,
    cx: &App,
) -> impl IntoElement {
    let theme = cx.theme();
    div()
        .v_flex()
        .gap_2()
        .child(
            div()
                .v_flex()
                .p_2()
                .gap_1()
                .rounded_md()
                .bg(theme.background)
                .border_1()
                .border_color(theme.border)
                .child(
                    div()
                        .h_flex()
                        .items_center()
                        .gap_1p5()
                        .child(Tag::info().small().child("A · BASE"))
                        .child(
                            Label::new(baseline.label.clone())
                                .text_xs()
                                .font_semibold()
                                .text_color(theme.foreground),
                        ),
                )
                .child(
                    Label::new(format!("{} · {}", baseline.created_at_utc, baseline.id))
                        .text_xs()
                        .text_color(theme.muted_foreground),
                ),
        )
        .child(
            div()
                .v_flex()
                .p_2()
                .gap_1()
                .rounded_md()
                .bg(theme.background)
                .border_1()
                .border_color(theme.border)
                .child(
                    div()
                        .h_flex()
                        .items_center()
                        .gap_1p5()
                        .child(Tag::secondary().small().child("B · TARGET"))
                        .child(
                            Label::new(target.label.clone())
                                .text_xs()
                                .font_semibold()
                                .text_color(theme.foreground),
                        ),
                )
                .child(
                    Label::new(format!("{} · {}", target.created_at_utc, target.id))
                        .text_xs()
                        .text_color(theme.muted_foreground),
                ),
        )
}

fn render_status_banner(summary: &HardwareDiffSummary, cx: &App) -> impl IntoElement {
    let theme = cx.theme();
    if summary.is_controlled_match() {
        return div()
            .v_flex()
            .p_3()
            .gap_1()
            .rounded_md()
            .bg(theme.success.opacity(0.12))
            .border_1()
            .border_color(theme.success)
            .child(
                div()
                    .h_flex()
                    .items_center()
                    .gap_2()
                    .child(Tag::success().small().child("CONTROLLED A/B VALID"))
                    .child(
                        Label::new("0 differences")
                            .text_xs()
                            .font_semibold()
                            .text_color(theme.success),
                    ),
            )
            .child(
                Label::new("All 10 hardware & environment fingerprint fields match identically.")
                    .text_xs()
                    .text_color(theme.foreground),
            );
    }

    let border = if summary.critical_count > 0 {
        theme.danger
    } else {
        theme.warning
    };
    let bg = border.opacity(0.10);

    let mut badges = div().h_flex().items_center().gap_1p5().flex_wrap();
    if summary.critical_count > 0 {
        badges = badges.child(
            Tag::danger()
                .small()
                .child(format!("{} Critical", summary.critical_count)),
        );
    }
    if summary.warning_count > 0 {
        badges = badges.child(
            Tag::warning()
                .small()
                .child(format!("{} Warning", summary.warning_count)),
        );
    }
    badges = badges.child(
        Label::new(format!(
            "{} / {} fields differ",
            summary.changed_count,
            summary.rows.len()
        ))
        .text_xs()
        .text_color(theme.muted_foreground),
    );

    div()
        .v_flex()
        .p_3()
        .gap_1p5()
        .rounded_md()
        .bg(bg)
        .border_1()
        .border_color(border)
        .child(badges)
        .child(
            Label::new(
                "Verify changed hardware/firmware variables before attributing score deltas.",
            )
            .text_xs()
            .text_color(theme.muted_foreground),
        )
}

fn render_filter_toggle(
    summary: &HardwareDiffSummary,
    only_changed: bool,
    cx: &mut Context<CaliperApp>,
) -> impl IntoElement {
    let mut diff_only_btn = Button::new("hw-diff-filter-changed")
        .small()
        .label(format!("Diff Only ({})", summary.changed_count));
    let mut all_btn = Button::new("hw-diff-filter-all")
        .small()
        .label(format!("All {} Fields", summary.rows.len()));

    if only_changed {
        diff_only_btn = diff_only_btn.primary();
        all_btn = all_btn.outline();
    } else {
        diff_only_btn = diff_only_btn.outline();
        all_btn = all_btn.primary();
    }

    div()
        .h_flex()
        .items_center()
        .gap_2()
        .child(diff_only_btn.on_click(cx.listener(|this, _, _, cx| {
            this.diff_only_changed = true;
            cx.notify();
        })))
        .child(all_btn.on_click(cx.listener(|this, _, _, cx| {
            this.diff_only_changed = false;
            cx.notify();
        })))
}

fn render_diff_rows(
    summary: &HardwareDiffSummary,
    only_changed: bool,
    cx: &App,
) -> impl IntoElement {
    let theme = cx.theme();
    let visible = summary.visible_rows(only_changed);

    let mut list = div()
        .id("hw-diff-drawer-scroll")
        .flex_1()
        .overflow_y_scrollbar()
        .p_4()
        .v_flex()
        .gap_2();

    if visible.is_empty() {
        list = list.child(
            div()
                .p_3()
                .rounded_md()
                .bg(theme.background)
                .border_1()
                .border_color(theme.border)
                .child(
                    Label::new("No hardware differences detected. Switch to All 10 Fields to inspect the full matched snapshot.")
                        .text_xs()
                        .text_color(theme.muted_foreground),
                ),
        );
        return list;
    }

    for row in visible {
        list = list.child(render_single_diff_row(row, cx));
    }
    list
}

fn render_single_diff_row(row: &HardwareDiffRow, cx: &App) -> impl IntoElement {
    let theme = cx.theme();
    let (border_color, bg_color, accent_color) = match row.severity {
        DiffSeverity::Critical => (theme.danger, theme.danger.opacity(0.10), theme.danger),
        DiffSeverity::Warning => (theme.warning, theme.warning.opacity(0.10), theme.warning),
        DiffSeverity::Info => (theme.border, theme.background, theme.muted_foreground),
    };

    let badge = match row.severity {
        DiffSeverity::Critical => Tag::danger().small().child("CRITICAL"),
        DiffSeverity::Warning => Tag::warning().small().child("WARNING"),
        DiffSeverity::Info => Tag::secondary().small().outline().child("MATCH"),
    };

    let mut card = div()
        .v_flex()
        .p_3()
        .gap_1p5()
        .rounded_md()
        .bg(bg_color)
        .border_1()
        .border_color(border_color)
        .child(
            div()
                .h_flex()
                .items_center()
                .justify_between()
                .gap_2()
                .child(
                    Label::new(row.field.clone())
                        .text_xs()
                        .font_semibold()
                        .text_color(theme.foreground),
                )
                .child(badge),
        );

    if row.changed {
        card = card
            .child(
                div()
                    .h_flex()
                    .gap_2()
                    .child(
                        Label::new("A:")
                            .text_xs()
                            .font_semibold()
                            .text_color(theme.muted_foreground),
                    )
                    .child(
                        Label::new(row.baseline_value.clone())
                            .text_xs()
                            .text_color(theme.muted_foreground),
                    ),
            )
            .child(
                div()
                    .h_flex()
                    .gap_2()
                    .child(
                        Label::new("B:")
                            .text_xs()
                            .font_semibold()
                            .text_color(accent_color),
                    )
                    .child(
                        Label::new(row.target_value.clone())
                            .text_xs()
                            .font_semibold()
                            .text_color(accent_color),
                    ),
            );
    } else {
        card = card.child(
            Label::new(row.baseline_value.clone())
                .text_xs()
                .text_color(theme.muted_foreground),
        );
    }

    card
}
