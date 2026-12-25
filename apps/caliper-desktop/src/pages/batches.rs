use crate::app::{ActiveTab, CaliperApp, NoticeTone};
use crate::ui::{
    Lang, caption, card, chip, divider, field, format_short_timestamp, page, page_header, t, tf,
};
use caliper_core::BenchmarkBatch;
use caliper_view_logic::{
    BatchFilterQuery, batch_scenario_caption, collect_scenario_filter_options, collect_unique_tags,
    describe_run_profile, filter_batches, format_points_number, summarize_batch_telemetry_badge,
};
use gpui_kit::component::button::*;
use gpui_kit::component::input::Input;
use gpui_kit::component::{IconName, *};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

pub fn render(app: &CaliperApp, cx: &mut Context<CaliperApp>) -> impl IntoElement {
    let lang = app.lang;
    let search_text = app.batch_search_input.read(cx).value().to_string();
    let query = BatchFilterQuery {
        search_text,
        tag: app.batch_filter_tag.clone(),
        scenario: None,
        scenario_key: app.batch_filter_scenario_key.clone(),
    };
    let filtered = filter_batches(&app.persisted_batches, &query);
    let scenario_options = collect_scenario_filter_options(&app.persisted_batches, lang);
    let unique_tags = collect_unique_tags(&app.persisted_batches);

    let mut col = page().child(page_header(
        t(lang, "Batches"),
        Some(render_header_actions(app, cx).into_any_element()),
        cx,
    ));
    if let Some(ref notice) = app.batches_notice {
        col = col.child(render_notice(lang, notice.tone, notice.render(lang), cx));
    }
    col.child(render_filters(
        app,
        &query,
        &scenario_options,
        &unique_tags,
        filtered.len(),
        cx,
    ))
    .child(render_list(app, &filtered, cx))
    .child(render_host(app, cx))
}

fn render_header_actions(app: &CaliperApp, cx: &mut Context<CaliperApp>) -> impl IntoElement {
    let lang = app.lang;
    let mut actions = div().h_flex().items_center().gap_1();
    if app.diff_baseline_id.is_some() && app.diff_target_id.is_some() {
        actions = actions
            .child(
                Button::new("batches-toggle-diff-drawer")
                    .outline()
                    .small()
                    .icon(IconName::PanelRight)
                    .label(t(lang, "Hardware diff"))
                    .on_click(cx.listener(|this, _, _, cx| {
                        if this.is_diff_drawer_open() {
                            this.close_hardware_diff_drawer(cx);
                        } else if let (Some(a), Some(b)) =
                            (this.diff_baseline_id.clone(), this.diff_target_id.clone())
                        {
                            this.open_hardware_diff_drawer(a, b, cx);
                        }
                    })),
            )
            .child(
                Button::new("batches-clear-diff")
                    .ghost()
                    .small()
                    .label(t(lang, "Clear A/B"))
                    .on_click(cx.listener(|this, _, _, cx| this.clear_diff_selection(cx))),
            );
    }
    actions
        .child(
            Button::new("batches-open-dir-btn")
                .ghost()
                .small()
                .icon(IconName::FolderOpen)
                .tooltip(t(lang, "Open data folder"))
                .on_click(cx.listener(|this, _, _, cx| this.open_data_dir(cx))),
        )
        .child(
            Button::new("batches-reload-btn")
                .ghost()
                .small()
                .icon(IconName::RefreshCw)
                .tooltip(t(lang, "Reload"))
                .on_click(cx.listener(|this, _, _, cx| this.reload_batches(cx))),
        )
}

fn render_notice(
    lang: Lang,
    tone: NoticeTone,
    text: String,
    cx: &mut Context<CaliperApp>,
) -> impl IntoElement {
    let theme = cx.theme();
    let accent = match tone {
        NoticeTone::Info => theme.info,
        NoticeTone::Success => theme.success,
        NoticeTone::Warning => theme.warning,
        NoticeTone::Error => theme.danger,
    };
    div()
        .h_flex()
        .items_center()
        .gap_3()
        .pl_3()
        .pr_1()
        .py_1()
        .rounded_md()
        .bg(accent.opacity(0.10))
        .child(
            div()
                .flex_none()
                .w(px(3.0))
                .h(px(16.0))
                .rounded_full()
                .bg(accent),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .text_xs()
                .text_color(theme.foreground)
                .child(text),
        )
        .child(
            Button::new("batches-dismiss-notice")
                .ghost()
                .xsmall()
                .icon(IconName::Close)
                .tooltip(t(lang, "Dismiss"))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.batches_notice = None;
                    cx.notify();
                })),
        )
}

fn render_filters(
    app: &CaliperApp,
    query: &BatchFilterQuery,
    scenario_options: &[(String, String)],
    unique_tags: &[String],
    matched: usize,
    cx: &mut Context<CaliperApp>,
) -> impl IntoElement {
    let lang = app.lang;
    let has_filter =
        !query.search_text.trim().is_empty() || query.scenario_key.is_some() || query.tag.is_some();

    let mut top = div()
        .h_flex()
        .items_center()
        .gap_3()
        .child(
            div()
                .flex_1()
                .min_w_0()
                .child(Input::new(&app.batch_search_input).small()),
        )
        .child(caption(
            tf(
                lang,
                "{0} of {1}",
                &[&matched, &app.persisted_batches.len()],
            ),
            cx,
        ));
    if has_filter {
        top = top.child(
            Button::new("batches-clear-filters")
                .ghost()
                .small()
                .label(t(lang, "Clear"))
                .on_click(cx.listener(|this, _, window, cx| this.clear_batch_filters(window, cx))),
        );
    }

    let mut body = card(cx).gap_3().child(top);

    if !scenario_options.is_empty() {
        // Individual wrapping chips ensure the filter bar always fits inside the container even
        // when the right-hand drawer is open or the window is narrowed to its minimum width.
        let all_active = app.batch_filter_scenario_key.is_none();
        let mut scenario_chips = div()
            .h_flex()
            .w_full()
            .min_w_0()
            .items_center()
            .gap_1p5()
            .flex_wrap()
            .child(
                chip("batch-scenario-all", t(lang, "All"), all_active, cx).on_click(cx.listener(
                    |this, _, _, cx| {
                        this.batch_filter_scenario_key = None;
                        cx.notify();
                    },
                )),
            );
        for (idx, (key, label)) in scenario_options.iter().enumerate() {
            let active = app.batch_filter_scenario_key.as_deref() == Some(key.as_str());
            let key_clone = key.clone();
            scenario_chips = scenario_chips.child(
                chip(("batch-scenario-chip", idx), label.clone(), active, cx).on_click(
                    cx.listener(move |this, _, _, cx| {
                        if this.batch_filter_scenario_key.as_deref() == Some(key_clone.as_str()) {
                            this.batch_filter_scenario_key = None;
                        } else {
                            this.batch_filter_scenario_key = Some(key_clone.clone());
                        }
                        cx.notify();
                    }),
                ),
            );
        }
        body = body.child(scenario_chips);
    }

    if !unique_tags.is_empty() {
        let mut tags = div()
            .h_flex()
            .w_full()
            .min_w_0()
            .items_center()
            .gap_1p5()
            .flex_wrap();
        for (idx, tag) in unique_tags.iter().enumerate() {
            let active = app
                .batch_filter_tag
                .as_deref()
                .is_some_and(|cur| cur.eq_ignore_ascii_case(tag));
            let tag_clone = tag.clone();
            tags = tags.child(chip(("tag-filter", idx), tag.clone(), active, cx).on_click(
                cx.listener(move |this, _, _, cx| {
                    if this
                        .batch_filter_tag
                        .as_deref()
                        .is_some_and(|cur| cur.eq_ignore_ascii_case(&tag_clone))
                    {
                        this.batch_filter_tag = None;
                    } else {
                        this.batch_filter_tag = Some(tag_clone.clone());
                    }
                    cx.notify();
                }),
            ));
        }
        body = body.child(tags);
    }
    body
}

fn render_list(
    app: &CaliperApp,
    filtered: &[&BenchmarkBatch],
    cx: &mut Context<CaliperApp>,
) -> impl IntoElement {
    let lang = app.lang;
    if app.persisted_batches.is_empty() {
        return card(cx)
            .items_start()
            .child(caption(
                t(
                    lang,
                    "No batches yet. Run a benchmark to capture your first baseline.",
                ),
                cx,
            ))
            .child(
                div()
                    .h_flex()
                    .gap_2()
                    .child(
                        Button::new("batches-go-run")
                            .primary()
                            .small()
                            .label(t(lang, "Go to Run"))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.set_active_tab(ActiveTab::Run, cx);
                            })),
                    )
                    .child(
                        Button::new("batches-preview-sample-diff")
                            .ghost()
                            .small()
                            .label(t(lang, "Preview hardware diff"))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.open_hardware_diff_drawer(
                                    "sample-01".into(),
                                    "sample-03".into(),
                                    cx,
                                );
                            })),
                    ),
            );
    }

    if filtered.is_empty() {
        return card(cx).items_start().child(caption(
            t(lang, "No batches match the current filters."),
            cx,
        ));
    }

    let mut body = card(cx).gap_0().py(px(6.0));
    for (pos, (idx, batch)) in filtered.iter().enumerate().rev().enumerate() {
        if pos > 0 {
            body = body.child(divider(cx));
        }
        body = body.child(render_batch_row(app, batch, idx, cx));
    }
    body
}

fn render_batch_row(
    app: &CaliperApp,
    batch: &BenchmarkBatch,
    idx: usize,
    cx: &mut Context<CaliperApp>,
) -> impl IntoElement {
    let lang = app.lang;
    let theme = cx.theme();
    let (fg, muted, info, warning, primary) = (
        theme.foreground,
        theme.muted_foreground,
        theme.info,
        theme.warning,
        theme.primary,
    );
    let is_a = app.diff_baseline_id.as_deref() == Some(batch.id.as_str());
    let is_b = app.diff_target_id.as_deref() == Some(batch.id.as_str());
    let is_editing = app.editing_batch_id.as_deref() == Some(batch.id.as_str());
    let is_pending_delete = app.pending_delete_batch_id.as_deref() == Some(batch.id.as_str());
    let is_importing = app.argus_importing_batch_id.as_deref() == Some(batch.id.as_str());
    let any_importing = app.argus_importing_batch_id.is_some();

    let mut meta_row = div()
        .h_flex()
        .flex_wrap()
        .items_center()
        .gap_x_3()
        .gap_y_0p5()
        .text_xs()
        .text_color(muted)
        .child(format_short_timestamp(&batch.created_at_utc));
    if let Some(scen) = batch_scenario_caption(batch, lang) {
        meta_row = meta_row.child(scen);
    }
    if let Some(profile_text) = describe_run_profile(lang, batch.run_profile.as_ref()) {
        meta_row = meta_row.child(profile_text);
    }

    let mut info_col = div()
        .v_flex()
        .flex_1()
        .min_w(px(220.0))
        .gap_1()
        .child(
            div()
                .h_flex()
                .items_center()
                .gap_2()
                .min_w_0()
                .child(
                    div()
                        .min_w_0()
                        .truncate()
                        .text_sm()
                        .font_medium()
                        .text_color(fg)
                        .child(batch.label.clone()),
                )
                .when(is_a, |d| d.child(ab_badge("A", info)))
                .when(is_b, |d| d.child(ab_badge("B", warning))),
        )
        .child(meta_row);

    let mut tag_row = div().h_flex().items_center().gap_1().flex_wrap();
    let mut has_tags = false;
    if let Some(badge) = summarize_batch_telemetry_badge(batch) {
        let text = if badge == "Telemetry" {
            t(lang, "Telemetry").to_string()
        } else {
            badge
        };
        tag_row = tag_row.child(mini_tag(text, primary.opacity(0.12), fg));
        has_tags = true;
    }
    for tag in &batch.tags {
        tag_row = tag_row.child(mini_tag(tag.clone(), theme.muted, muted));
        has_tags = true;
    }
    if has_tags {
        info_col = info_col.child(tag_row);
    }
    if !batch.notes.trim().is_empty() {
        info_col = info_col.child(
            div()
                .text_xs()
                .text_color(muted)
                .truncate()
                .child(batch.notes.trim().to_string()),
        );
    }

    let id_a = batch.id.clone();
    let id_b = batch.id.clone();
    let id_cmp = batch.id.clone();
    let id_edit = batch.id.clone();
    let id_argus = batch.id.clone();
    let id_del = batch.id.clone();

    let mut actions = div()
        .h_flex()
        .flex_none()
        .items_center()
        .gap_0p5()
        .child(
            ab_toggle(("batch-diff-a", idx), "A", is_a)
                .tooltip(t(lang, "Use as diff A"))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.select_diff_baseline(id_a.clone(), cx);
                })),
        )
        .child(
            ab_toggle(("batch-diff-b", idx), "B", is_b)
                .tooltip(t(lang, "Use as diff B"))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.select_diff_target(id_b.clone(), cx);
                })),
        )
        .child(
            Button::new(("batch-compare-btn", idx))
                .ghost()
                .xsmall()
                .label(t(lang, "Compare"))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.focus_batch_in_compare(id_cmp.clone(), cx);
                })),
        )
        .child(
            Button::new(("batch-edit-btn", idx))
                .ghost()
                .xsmall()
                .label(t(lang, "Edit"))
                .on_click(cx.listener(move |this, _, window, cx| {
                    if this.editing_batch_id.as_deref() == Some(id_edit.as_str()) {
                        this.cancel_edit_batch(cx);
                    } else {
                        this.begin_edit_batch(id_edit.clone(), window, cx);
                    }
                })),
        )
        .child(
            Button::new(("batch-argus-btn", idx))
                .ghost()
                .xsmall()
                .disabled(any_importing)
                .loading(is_importing)
                .label(t(lang, "Link Argus"))
                .tooltip(t(lang, "Import matching Argus .hist telemetry"))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.import_argus_for_batch(id_argus.clone(), cx);
                })),
        );

    if is_pending_delete {
        let id_confirm = batch.id.clone();
        actions = actions
            .child(
                Button::new(("batch-confirm-del", idx))
                    .danger()
                    .xsmall()
                    .label(t(lang, "Delete"))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.confirm_delete_batch(id_confirm.clone(), cx);
                    })),
            )
            .child(
                Button::new(("batch-cancel-del", idx))
                    .ghost()
                    .xsmall()
                    .label(t(lang, "Cancel"))
                    .on_click(cx.listener(|this, _, _, cx| this.cancel_delete_batch(cx))),
            );
    } else {
        actions = actions.child(
            Button::new(("batch-del-btn", idx))
                .ghost()
                .xsmall()
                .icon(IconName::Delete)
                .tooltip(t(lang, "Delete"))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.request_delete_batch(id_del.clone(), cx);
                })),
        );
    }

    let score = batch
        .composite_score
        .map_or_else(|| "—".to_string(), format_points_number);
    let hover_bg = theme.muted.opacity(0.26);

    let mut row = div()
        .id(("batch-row", idx))
        .v_flex()
        .px_2()
        .py_2p5()
        .rounded_md()
        .hover(move |s| s.bg(hover_bg))
        .child(
            div()
                .h_flex()
                .flex_wrap()
                .items_center()
                .gap_x_4()
                .gap_y_2()
                .child(info_col)
                .child(
                    div()
                        .flex_none()
                        .w(px(72.0))
                        .text_right()
                        .text_lg()
                        .font_semibold()
                        .text_color(fg)
                        .child(score),
                )
                .child(actions),
        );
    if is_editing {
        row = row.child(render_editor(app, cx));
    }
    row
}

fn ab_badge(label: &'static str, color: Hsla) -> Div {
    div()
        .flex_none()
        .px_1p5()
        .rounded(px(4.0))
        .text_size(px(10.0))
        .font_semibold()
        .bg(color.opacity(0.18))
        .text_color(color)
        .child(label)
}

fn mini_tag(text: String, bg: Hsla, fg: Hsla) -> Div {
    div()
        .flex_none()
        .px_1p5()
        .py(px(1.0))
        .rounded(px(4.0))
        .text_size(px(11.0))
        .bg(bg)
        .text_color(fg)
        .child(text)
}

fn ab_toggle(id: impl Into<ElementId>, label: &'static str, active: bool) -> Button {
    let btn = Button::new(id).xsmall().label(label);
    if active { btn.primary() } else { btn.ghost() }
}

fn render_editor(app: &CaliperApp, cx: &mut Context<CaliperApp>) -> impl IntoElement {
    let lang = app.lang;
    let theme = cx.theme();
    div()
        .v_flex()
        .mt_3()
        .p_4()
        .gap_3()
        .rounded_md()
        .bg(theme.muted.opacity(0.35))
        .child(
            div()
                .h_flex()
                .gap_3()
                .child(field(
                    t(lang, "Batch name"),
                    Input::new(&app.edit_label_input).small(),
                    cx,
                ))
                .child(field(
                    t(lang, "Tags"),
                    Input::new(&app.edit_tags_input).small(),
                    cx,
                )),
        )
        .child(field(
            t(lang, "Notes"),
            Input::new(&app.edit_notes_input).small(),
            cx,
        ))
        .child(
            div()
                .h_flex()
                .items_center()
                .justify_end()
                .gap_2()
                .child(
                    Button::new("batch-edit-cancel-btn")
                        .ghost()
                        .small()
                        .label(t(lang, "Cancel"))
                        .on_click(cx.listener(|this, _, _, cx| this.cancel_edit_batch(cx))),
                )
                .child(
                    Button::new("batch-edit-save-btn")
                        .primary()
                        .small()
                        .label(t(lang, "Save"))
                        .on_click(cx.listener(|this, _, _, cx| this.save_edit_batch(cx))),
                ),
        )
}

fn render_host(app: &CaliperApp, cx: &App) -> impl IntoElement {
    let lang = app.lang;
    let theme = cx.theme();
    let fp = &app.hardware;
    let unknown = t(lang, "unknown");
    let non_empty = |s: &str| {
        let trimmed = s.trim();
        (!trimmed.is_empty()).then(|| trimmed.to_string())
    };
    let board_name = non_empty(&format!(
        "{} {}",
        fp.motherboard_vendor.trim(),
        fp.motherboard_product.trim()
    ))
    .unwrap_or_else(|| unknown.to_string());

    let items: [(&'static str, String, Option<String>); 5] = [
        (
            t(lang, "CPU"),
            non_empty(&fp.cpu_model).unwrap_or_else(|| unknown.to_string()),
            Some(tf(
                lang,
                "{0} cores / {1} threads",
                &[&fp.physical_cores, &fp.logical_processors],
            )),
        ),
        (
            t(lang, "Motherboard"),
            board_name,
            non_empty(&fp.bios_version).map(|v| format!("BIOS {v}")),
        ),
        (
            t(lang, "Memory"),
            format!("{:.1} GiB", fp.memory_total_gib),
            fp.memory_configured_mt_s.map(|v| format!("{v} MT/s")),
        ),
        (
            t(lang, "GPU"),
            if fp.gpu_adapters.is_empty() {
                unknown.to_string()
            } else {
                fp.gpu_adapters.join(", ")
            },
            None,
        ),
        (
            t(lang, "Storage"),
            if fp.storage_devices.is_empty() {
                unknown.to_string()
            } else {
                fp.storage_devices.join(", ")
            },
            None,
        ),
    ];

    let mut rows = div().v_flex().gap_2();
    for (k, primary, secondary) in items {
        let mut value_cell = div()
            .h_flex()
            .flex_1()
            .min_w_0()
            .flex_wrap()
            .items_baseline()
            .gap_x_3()
            .gap_y_0p5()
            .child(div().text_color(theme.foreground).child(primary));
        if let Some(sec) = secondary {
            value_cell = value_cell.child(div().text_color(theme.muted_foreground).child(sec));
        }
        rows = rows.child(
            div()
                .h_flex()
                .items_start()
                .gap_4()
                .text_xs()
                .child(
                    div()
                        .flex_none()
                        .w(px(88.0))
                        .text_color(theme.muted_foreground)
                        .child(k),
                )
                .child(value_cell),
        );
    }

    card(cx)
        .child(caption(t(lang, "This computer"), cx))
        .child(rows)
}
