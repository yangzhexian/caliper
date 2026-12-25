use crate::app::{CaliperApp, NoticeTone};
use crate::ui::{Lang, SegmentItem, caption, divider, field, segmented, t, tf};
use caliper_view_logic::{
    DRAWER_WIDTH, ExportThemePreference, ReportFormat, format_export_byte_size,
    summarize_comparison_baseline,
};
use gpui_kit::component::button::*;
use gpui_kit::component::input::Input;
use gpui_kit::component::scroll::ScrollableElement;
use gpui_kit::component::switch::Switch;
use gpui_kit::component::tag::Tag;
use gpui_kit::component::{Icon, IconName, *};
use gpui_kit::*;

const EXPORT_FORMATS: [ReportFormat; 6] = [
    ReportFormat::Bundle,
    ReportFormat::Markdown,
    ReportFormat::Html,
    ReportFormat::Csv,
    ReportFormat::Png,
    ReportFormat::Svg,
];

const EXPORT_THEMES: [ExportThemePreference; 3] = [
    ExportThemePreference::FollowApp,
    ExportThemePreference::Dark,
    ExportThemePreference::Light,
];

const EXPORT_LANGS: [Lang; 2] = [Lang::Zh, Lang::En];

/// Renders the fixed-width right-hand Comparison Report Export drawer (Compare page).
pub fn render(app: &CaliperApp, cx: &mut Context<CaliperApp>) -> Option<AnyElement> {
    let (selected, report, using_sample) = app.cached_compare_report()?;
    let has_telemetry = app.has_exportable_telemetry(&selected, using_sample);

    let lang = app.lang;
    let baseline_info = summarize_comparison_baseline(&selected, lang);
    let batch_count_text = tf(lang, "{0} batches", &[&selected.len()]);
    let baseline_text = tf(lang, "Baseline anchor: {0}", &[&report.baseline_label]);

    let header = render_header(
        lang,
        batch_count_text,
        baseline_text,
        using_sample,
        &baseline_info,
        cx,
    )
    .into_any_element();
    let body = render_body(app, has_telemetry, cx).into_any_element();
    let footer = render_footer(app, cx).into_any_element();
    let theme = cx.theme();

    Some(
        div()
            .v_flex()
            .flex_none()
            .w(px(DRAWER_WIDTH))
            .h_full()
            .bg(theme.sidebar)
            .border_l_1()
            .border_color(theme.sidebar_border)
            .shadow(vec![
                BoxShadow::new(px(-8.0), px(0.0), hsla(0.0, 0.0, 0.0, 0.12)).blur_radius(px(18.0)),
            ])
            .child(header)
            .child(body)
            .child(footer)
            .into_any_element(),
    )
}

fn render_header(
    lang: Lang,
    batch_count_text: String,
    baseline_text: String,
    using_sample: bool,
    baseline_info: &caliper_view_logic::BaselineTransparencyInfo,
    cx: &mut Context<CaliperApp>,
) -> impl IntoElement {
    let theme = cx.theme();
    let tooltip_text = baseline_info.tooltip_text.clone();
    let badge_label = baseline_info.badge_label.clone();

    let mut meta_row = div()
        .h_flex()
        .items_center()
        .gap_3()
        .min_w_0()
        .child(
            div()
                .flex_none()
                .text_xs()
                .text_color(theme.muted_foreground)
                .child(batch_count_text),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .text_xs()
                .text_color(theme.muted_foreground)
                .child(baseline_text),
        );
    if using_sample {
        meta_row = meta_row.child(
            Tag::warning()
                .outline()
                .small()
                .child(t(lang, "Sample data")),
        );
    }

    div()
        .v_flex()
        .gap_2()
        .px_4()
        .pt_4()
        .pb_3()
        .border_b_1()
        .border_color(theme.sidebar_border)
        .child(
            div()
                .h_flex()
                .items_center()
                .justify_between()
                .child(
                    div()
                        .text_sm()
                        .font_semibold()
                        .text_color(theme.foreground)
                        .child(t(lang, "Export report")),
                )
                .child(
                    Button::new("export-drawer-close-btn")
                        .ghost()
                        .small()
                        .icon(IconName::Close)
                        .tooltip(t(lang, "Close"))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.close_right_drawer(cx);
                        })),
                ),
        )
        .child(meta_row)
        .child(
            div()
                .id("export-baseline-info")
                .h_flex()
                .items_center()
                .gap_1p5()
                .text_xs()
                .text_color(theme.muted_foreground)
                .child(Icon::new(IconName::Info).xsmall())
                .child(format!("{}: {badge_label}", t(lang, "Reference baseline")))
                .tooltip(move |window, cx| {
                    gpui_kit::component::tooltip::Tooltip::new(tooltip_text.clone())
                        .build(window, cx)
                }),
        )
}

fn format_label(lang: Lang, format: ReportFormat) -> &'static str {
    match format {
        ReportFormat::Bundle => t(lang, "Full bundle"),
        ReportFormat::Markdown => t(lang, "Markdown (.md)"),
        ReportFormat::Html => t(lang, "HTML (.html)"),
        ReportFormat::Csv => t(lang, "CSV (.csv)"),
        ReportFormat::Png => t(lang, "PNG charts (.png)"),
        ReportFormat::Svg => t(lang, "SVG charts (.svg)"),
    }
}

fn format_hint(lang: Lang, format: ReportFormat) -> &'static str {
    match format {
        ReportFormat::Bundle => t(
            lang,
            "Markdown, offline HTML, CSV, plus SVG and 2× PNG charts.",
        ),
        ReportFormat::Markdown => t(lang, "Forum and Obsidian friendly Markdown tables."),
        ReportFormat::Html => t(
            lang,
            "Self-contained offline HTML report with inline charts.",
        ),
        ReportFormat::Csv => t(lang, "Excel-friendly UTF-8 BOM CSV spreadsheet."),
        ReportFormat::Png => t(lang, "High-DPI 2× raster PNG charts for sharing."),
        ReportFormat::Svg => t(lang, "Scalable pure-vector SVG chart files."),
    }
}

fn export_theme_label(lang: Lang, pref: ExportThemePreference) -> &'static str {
    match pref {
        ExportThemePreference::FollowApp => t(lang, "Follow app"),
        ExportThemePreference::Dark => t(lang, "Dark"),
        ExportThemePreference::Light => t(lang, "Light"),
    }
}

fn render_body(
    app: &CaliperApp,
    has_telemetry: bool,
    cx: &mut Context<CaliperApp>,
) -> impl IntoElement {
    let lang = app.lang;
    let theme = cx.theme();
    let (primary, border, fg, muted, hover_bg) = (
        theme.primary,
        theme.border,
        theme.foreground,
        theme.muted_foreground,
        theme.muted.opacity(0.55),
    );
    let disabled = app.export_in_progress;

    let mut format_grid = div().v_flex().gap_1p5();
    for pair in EXPORT_FORMATS.chunks(2) {
        let mut row = div().h_flex().gap_1p5();
        for &fmt in pair {
            let active = app.export_format == fmt;
            let mut item = div()
                .id(("export-fmt", fmt as usize))
                .h_flex()
                .flex_1()
                .min_w_0()
                .items_center()
                .justify_center()
                .h(px(30.0))
                .px_2()
                .rounded_md()
                .border_1()
                .text_xs()
                .truncate()
                .child(format_label(lang, fmt));
            item = if active {
                item.bg(primary.opacity(0.14))
                    .border_color(primary.opacity(0.6))
                    .text_color(fg)
                    .font_medium()
            } else {
                item.border_color(border.opacity(0.75))
                    .text_color(muted)
                    .hover(move |s| s.bg(hover_bg).text_color(fg))
            };
            if !disabled {
                item = item
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.export_format = fmt;
                        cx.notify();
                    }));
            }
            row = row.child(item);
        }
        format_grid = format_grid.child(row);
    }

    let theme_items = EXPORT_THEMES
        .iter()
        .map(|p| SegmentItem::new(export_theme_label(lang, *p), app.export_theme == *p))
        .collect();
    let theme_ctl = segmented(
        "export-theme-seg",
        theme_items,
        |this: &mut CaliperApp, idx, _, _| {
            if !this.export_in_progress {
                this.export_theme = EXPORT_THEMES[idx];
            }
        },
        cx,
    );

    let lang_items = vec![
        SegmentItem::new("简体中文", app.export_lang == Lang::Zh),
        SegmentItem::new("English", app.export_lang == Lang::En),
    ];
    let lang_ctl = segmented(
        "export-lang-seg",
        lang_items,
        |this: &mut CaliperApp, idx, _, _| {
            if !this.export_in_progress {
                this.export_lang = EXPORT_LANGS[idx];
            }
        },
        cx,
    );

    let mut scroll = div()
        .id("export-drawer-scroll")
        .flex_1()
        .min_h_0()
        .overflow_y_scrollbar()
        .px_4()
        .py_3()
        .v_flex()
        .gap_3p5()
        .child(
            div()
                .v_flex()
                .gap_1p5()
                .child(caption(t(lang, "Format"), cx))
                .child(format_grid)
                .child(caption(format_hint(lang, app.export_format), cx)),
        )
        .child(divider(cx))
        .child(
            div()
                .v_flex()
                .gap_1p5()
                .child(caption(t(lang, "Theme"), cx))
                .child(div().h_flex().child(theme_ctl)),
        )
        .child(
            div()
                .v_flex()
                .gap_1p5()
                .child(caption(t(lang, "Language"), cx))
                .child(div().h_flex().child(lang_ctl)),
        )
        .child(field(
            t(lang, "Report title (optional)"),
            Input::new(&app.export_title_input)
                .small()
                .disabled(disabled),
            cx,
        ))
        .child(
            div()
                .v_flex()
                .gap_1()
                .child(
                    Switch::new("export-telemetry-switch")
                        .small()
                        .checked(has_telemetry && app.export_include_telemetry)
                        .disabled(disabled || !has_telemetry)
                        .label(t(lang, "Include telemetry timeline charts"))
                        .on_click(cx.listener(|this, checked: &bool, _, cx| {
                            this.export_include_telemetry = *checked;
                            cx.notify();
                        })),
                )
                .children((!has_telemetry).then(|| {
                    caption(t(lang, "No telemetry stream data in selected batches."), cx)
                })),
        );

    if let Some(ref notice) = app.export_notice {
        let color = match notice.tone {
            NoticeTone::Error => cx.theme().danger,
            NoticeTone::Warning => cx.theme().warning,
            NoticeTone::Success => cx.theme().success,
            NoticeTone::Info => cx.theme().muted_foreground,
        };
        scroll = scroll.child(div().text_xs().text_color(color).child(notice.render(lang)));
    }

    if let Some(ref summary) = app.last_export_summary {
        let size_str = format_export_byte_size(summary.total_bytes);
        let headline = if summary.file_count == 1 {
            tf(lang, "1 file exported ({0})", &[&size_str])
        } else {
            tf(
                lang,
                "{0} files exported ({1})",
                &[&summary.file_count, &size_str],
            )
        };
        let path_text = summary.output_path.display().to_string();
        let theme = cx.theme();

        scroll = scroll.child(
            div()
                .v_flex()
                .gap_2()
                .p_3()
                .rounded_md()
                .bg(theme.success.opacity(0.08))
                .border_1()
                .border_color(theme.success.opacity(0.35))
                .child(
                    div()
                        .text_xs()
                        .font_medium()
                        .text_color(theme.success)
                        .child(headline),
                )
                .child(
                    div()
                        .text_size(px(11.0))
                        .text_color(theme.muted_foreground)
                        .child(path_text),
                )
                .child(
                    div().h_flex().child(
                        Button::new("export-open-dir-btn")
                            .outline()
                            .small()
                            .icon(IconName::FolderOpen)
                            .label(t(lang, "Open export folder"))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.open_export_dir(cx);
                            })),
                    ),
                ),
        );
    }

    scroll
}

fn render_footer(app: &CaliperApp, cx: &mut Context<CaliperApp>) -> impl IntoElement {
    let lang = app.lang;
    let theme = cx.theme();
    let busy = app.export_in_progress;

    div()
        .h_flex()
        .items_center()
        .justify_between()
        .gap_2()
        .px_4()
        .py_3()
        .border_t_1()
        .border_color(theme.sidebar_border)
        .child(
            Button::new("export-copy-md-btn")
                .outline()
                .small()
                .icon(IconName::Copy)
                .disabled(busy)
                .label(t(lang, "Copy Markdown"))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.copy_comparison_markdown(cx);
                })),
        )
        .child(
            Button::new("export-write-disk-btn")
                .primary()
                .small()
                .icon(IconName::ArrowDown)
                .loading(busy)
                .disabled(busy)
                .label(if busy {
                    t(lang, "Exporting…")
                } else {
                    t(lang, "Export to disk")
                })
                .on_click(cx.listener(|this, _, _, cx| {
                    this.start_report_export(cx);
                })),
        )
}
