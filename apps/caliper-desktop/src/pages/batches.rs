use crate::app::{ActiveTab, CaliperApp, NoticeTone};
use crate::pages::{page_header, section_title, surface_card};
use caliper_core::{BenchmarkBatch, ScenarioId};
use caliper_view_logic::{
    BatchFilterQuery, collect_unique_tags, filter_batches, summarize_batch_telemetry_badge,
};
use gpui_kit::component::button::*;
use gpui_kit::component::input::Input;
use gpui_kit::component::label::Label;
use gpui_kit::component::tag::Tag;
use gpui_kit::component::*;
use gpui_kit::*;

pub fn render(app: &CaliperApp, cx: &mut Context<CaliperApp>) -> impl IntoElement {
    let search_text = app.batch_search_input.read(cx).value().to_string();
    let query = BatchFilterQuery {
        search_text,
        tag: app.batch_filter_tag.clone(),
        scenario: app.batch_filter_scenario,
    };
    let filtered = filter_batches(&app.persisted_batches, &query);
    let unique_tags = collect_unique_tags(&app.persisted_batches);

    let mut page = div()
        .v_flex()
        .w_full()
        .p_6()
        .gap_5()
        .child(render_header(app, cx));

    if let Some((ref msg, tone)) = app.batches_notice {
        page = page.child(render_notice_banner(msg, tone, cx));
    }

    page = page
        .child(render_filter_toolbar(
            app,
            &query,
            &unique_tags,
            filtered.len(),
            cx,
        ))
        .child(render_batches_list(app, &filtered, cx))
        .child(render_hardware_card(app, cx));

    page
}

fn render_header(app: &CaliperApp, cx: &mut Context<CaliperApp>) -> impl IntoElement {
    let subtitle = format!(
        "{} locally persisted batch(es) in {}",
        app.persisted_batches.len(),
        app.data_dir.join("batches").display()
    );

    let mut actions = div().h_flex().items_center().gap_2().flex_wrap();
    if app.diff_baseline_id.is_some() && app.diff_target_id.is_some() {
        let toggle_label = if app.diff_drawer_open {
            "Hide Hardware Diff"
        } else {
            "Open Hardware Diff"
        };
        actions = actions
            .child(
                Button::new("batches-toggle-diff-drawer")
                    .primary()
                    .small()
                    .label(toggle_label)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.diff_drawer_open = !this.diff_drawer_open;
                        cx.notify();
                    })),
            )
            .child(
                Button::new("batches-clear-diff")
                    .ghost()
                    .small()
                    .label("Clear Diff")
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.clear_diff_selection(cx);
                    })),
            );
    }

    actions = actions
        .child(
            Button::new("batches-open-dir-btn")
                .outline()
                .small()
                .label("Open Data Dir")
                .on_click(cx.listener(|this, _, _, cx| {
                    this.open_batches_data_dir(cx);
                })),
        )
        .child(
            Button::new("batches-reload-btn")
                .outline()
                .small()
                .label("Reload Store")
                .on_click(cx.listener(|this, _, _, cx| {
                    this.reload_batches(cx);
                })),
        );

    div()
        .h_flex()
        .items_center()
        .justify_between()
        .gap_4()
        .flex_wrap()
        .child(page_header("Batches & Hardware Snapshot", subtitle, cx))
        .child(actions)
}

fn render_notice_banner(
    msg: &str,
    tone: NoticeTone,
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
        .justify_between()
        .gap_3()
        .px_4()
        .py_2()
        .rounded_md()
        .bg(accent.opacity(0.10))
        .border_1()
        .border_color(accent)
        .child(Label::new(msg.to_string()).text_xs().text_color(accent))
        .child(
            Button::new("batches-dismiss-notice")
                .ghost()
                .small()
                .label("Dismiss")
                .on_click(cx.listener(|this, _, _, cx| {
                    this.batches_notice = None;
                    cx.notify();
                })),
        )
}

fn render_filter_toolbar(
    app: &CaliperApp,
    query: &BatchFilterQuery,
    unique_tags: &[String],
    matched_count: usize,
    cx: &mut Context<CaliperApp>,
) -> impl IntoElement {
    let theme = cx.theme();
    let has_active_filter =
        !query.search_text.trim().is_empty() || query.scenario.is_some() || query.tag.is_some();

    let mut top_row = div()
        .h_flex()
        .items_center()
        .gap_3()
        .flex_wrap()
        .child(
            div()
                .flex_1()
                .min_w(px(260.0))
                .child(Input::new(&app.batch_search_input).small()),
        )
        .child(
            Label::new(format!(
                "Showing {} of {} batch(es)",
                matched_count,
                app.persisted_batches.len()
            ))
            .text_xs()
            .text_color(theme.muted_foreground),
        );

    if has_active_filter {
        top_row = top_row.child(
            Button::new("batches-clear-filters")
                .ghost()
                .small()
                .label("Clear Filters")
                .on_click(cx.listener(|this, _, window, cx| {
                    this.clear_batch_filters(window, cx);
                })),
        );
    }

    let mut card = surface_card(cx)
        .child(section_title("Search & Filter", cx))
        .child(top_row)
        .child(render_scenario_filter_row(app.batch_filter_scenario, cx));

    if !unique_tags.is_empty() {
        card = card.child(render_tag_filter_row(
            unique_tags,
            app.batch_filter_tag.as_deref(),
            cx,
        ));
    }

    card
}

fn render_scenario_filter_row(
    active: Option<ScenarioId>,
    cx: &mut Context<CaliperApp>,
) -> impl IntoElement {
    let options = [
        ("sc-all", "All Scenarios", None),
        (
            "sc-oc",
            "Overclock Tuning",
            Some(ScenarioId::OverclockTuning),
        ),
        ("sc-gaming", "Gaming", Some(ScenarioId::Gaming)),
        (
            "sc-video",
            "Video Rendering",
            Some(ScenarioId::VideoRendering),
        ),
        (
            "sc-sci",
            "Scientific",
            Some(ScenarioId::ScientificComputing),
        ),
        ("sc-dl", "Deep Learning", Some(ScenarioId::DeepLearning)),
        ("sc-custom", "Custom", Some(ScenarioId::Custom)),
    ];

    let mut row = div().h_flex().items_center().gap_1p5().flex_wrap().child(
        Label::new("Scenario:")
            .text_xs()
            .text_color(cx.theme().muted_foreground),
    );
    for (id, label, value) in options {
        let mut btn = Button::new(id).small().label(label);
        btn = if active == value {
            btn.primary()
        } else {
            btn.outline()
        };
        row = row.child(btn.on_click(cx.listener(move |this, _, _, cx| {
            this.batch_filter_scenario = value;
            cx.notify();
        })));
    }
    row
}

fn render_tag_filter_row(
    unique_tags: &[String],
    active_tag: Option<&str>,
    cx: &mut Context<CaliperApp>,
) -> impl IntoElement {
    let mut row = div().h_flex().items_center().gap_1p5().flex_wrap().child(
        Label::new("Tags:")
            .text_xs()
            .text_color(cx.theme().muted_foreground),
    );

    let mut all_btn = Button::new("tag-filter-all").small().label("All");
    all_btn = if active_tag.is_none() {
        all_btn.primary()
    } else {
        all_btn.outline()
    };
    row = row.child(all_btn.on_click(cx.listener(|this, _, _, cx| {
        this.batch_filter_tag = None;
        cx.notify();
    })));

    for (idx, tag) in unique_tags.iter().enumerate() {
        let is_active = active_tag.is_some_and(|cur| cur.eq_ignore_ascii_case(tag));
        let tag_clone = tag.clone();
        let mut btn = Button::new(("tag-filter-pill", idx))
            .small()
            .label(tag.clone());
        btn = if is_active {
            btn.primary()
        } else {
            btn.outline()
        };
        row = row.child(btn.on_click(cx.listener(move |this, _, _, cx| {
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
        })));
    }
    row
}

fn render_batches_list(
    app: &CaliperApp,
    filtered: &[&BenchmarkBatch],
    cx: &mut Context<CaliperApp>,
) -> impl IntoElement {
    if app.persisted_batches.is_empty() {
        return surface_card(cx)
            .child(section_title("Persisted Batches", cx))
            .child(
                Label::new("No local batches found yet. Run a benchmark on the Run tab to capture your first baseline, or preview the Hardware Diff drawer on sample data.")
                    .text_xs()
                    .text_color(cx.theme().muted_foreground),
            )
            .child(
                div()
                    .h_flex()
                    .gap_2()
                    .flex_wrap()
                    .child(
                        Button::new("batches-go-run")
                            .primary()
                            .small()
                            .label("Open Run Console")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.active_tab = ActiveTab::Run;
                                cx.notify();
                            })),
                    )
                    .child(
                        Button::new("batches-preview-sample-diff")
                            .outline()
                            .small()
                            .label("Preview Sample Hardware Diff")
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
        return surface_card(cx)
            .child(section_title("Persisted Batches", cx))
            .child(
                Label::new("No batches match the active search or tag/scenario filters.")
                    .text_xs()
                    .text_color(cx.theme().muted_foreground),
            )
            .child(
                div().child(
                    Button::new("batches-empty-reset-filter")
                        .outline()
                        .small()
                        .label("Reset Filters")
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.clear_batch_filters(window, cx);
                        })),
                ),
            );
    }

    let mut list = div().v_flex().gap_3();
    for (idx, batch) in filtered.iter().enumerate().rev() {
        list = list.child(render_batch_card(app, batch, idx, cx));
    }

    surface_card(cx)
        .child(
            div()
                .h_flex()
                .items_center()
                .justify_between()
                .gap_2()
                .child(section_title("Persisted Batches", cx))
                .child(
                    Label::new("Pick Diff A + Diff B on any two batches to inspect hardware fingerprint differences.")
                        .text_xs()
                        .text_color(cx.theme().muted_foreground),
                ),
        )
        .child(list)
}

fn render_batch_card(
    app: &CaliperApp,
    batch: &BenchmarkBatch,
    idx: usize,
    cx: &mut Context<CaliperApp>,
) -> impl IntoElement {
    let theme = cx.theme();
    let is_diff_a = app.diff_baseline_id.as_deref() == Some(batch.id.as_str());
    let is_diff_b = app.diff_target_id.as_deref() == Some(batch.id.as_str());
    let is_editing = app.editing_batch_id.as_deref() == Some(batch.id.as_str());

    let border_color = if is_diff_a {
        theme.info
    } else if is_diff_b {
        theme.warning
    } else {
        theme.border
    };

    let mut card = div()
        .v_flex()
        .p_3()
        .gap_2()
        .rounded_md()
        .bg(theme.background)
        .border_1()
        .border_color(border_color)
        .child(render_batch_card_header(batch, is_diff_a, is_diff_b, cx))
        .child(render_batch_card_meta(batch, cx));

    if !batch.notes.trim().is_empty() {
        card = card.child(
            Label::new(format!("Notes: {}", batch.notes))
                .text_xs()
                .text_color(theme.muted_foreground),
        );
    }

    card = card.child(render_batch_card_actions(
        app, batch, idx, is_diff_a, is_diff_b, cx,
    ));

    if is_editing {
        card = card.child(render_inline_editor(app, cx));
    }

    card
}

fn render_batch_card_header(
    batch: &BenchmarkBatch,
    is_diff_a: bool,
    is_diff_b: bool,
    cx: &App,
) -> impl IntoElement {
    let theme = cx.theme();
    let score_txt = batch
        .composite_score
        .map_or_else(|| "n/a".into(), |s| format!("{s:.1} pts"));

    let mut title_row = div()
        .h_flex()
        .items_center()
        .gap_2()
        .flex_wrap()
        .child(
            Label::new(batch.label.clone())
                .text_sm()
                .font_semibold()
                .text_color(theme.foreground),
        )
        .child(
            Label::new(batch.id.clone())
                .text_xs()
                .text_color(theme.muted_foreground),
        );

    if is_diff_a {
        title_row = title_row.child(Tag::info().small().child("Diff A (Base)"));
    }
    if is_diff_b {
        title_row = title_row.child(Tag::warning().small().child("Diff B (Target)"));
    }

    div()
        .h_flex()
        .items_center()
        .justify_between()
        .gap_3()
        .flex_wrap()
        .child(title_row)
        .child(
            Label::new(score_txt)
                .text_sm()
                .font_semibold()
                .text_color(theme.foreground),
        )
}

fn render_batch_card_meta(batch: &BenchmarkBatch, cx: &App) -> impl IntoElement {
    let theme = cx.theme();
    let bios_txt = if batch.hardware.bios_version.trim().is_empty() {
        "n/a"
    } else {
        batch.hardware.bios_version.trim()
    };
    let ram_txt = batch
        .hardware
        .memory_configured_mt_s
        .map_or_else(|| "unknown MT/s".into(), |v| format!("{v} MT/s"));

    let mut badges = div().h_flex().gap_1().flex_wrap().child(
        Tag::info()
            .small()
            .outline()
            .child(batch.scenario_id.as_str()),
    );
    if let Some(tel_badge) = summarize_batch_telemetry_badge(batch) {
        badges = badges.child(Tag::success().small().outline().child(tel_badge));
    }
    for tag in &batch.tags {
        badges = badges.child(Tag::secondary().small().outline().child(tag.clone()));
    }

    div().v_flex().gap_1().child(badges).child(
        Label::new(format!(
            "{} · {} workloads · BIOS {} · RAM {} · {}",
            batch.created_at_utc,
            batch.results.len(),
            bios_txt,
            ram_txt,
            batch.hardware.cpu_model
        ))
        .text_xs()
        .text_color(theme.muted_foreground),
    )
}

fn render_batch_card_actions(
    app: &CaliperApp,
    batch: &BenchmarkBatch,
    idx: usize,
    is_diff_a: bool,
    is_diff_b: bool,
    cx: &mut Context<CaliperApp>,
) -> impl IntoElement {
    let is_pending_delete = app.pending_delete_batch_id.as_deref() == Some(batch.id.as_str());
    let is_importing_this = app.argus_importing_batch_id.as_deref() == Some(batch.id.as_str());
    let any_importing = app.argus_importing_batch_id.is_some();

    let id_a = batch.id.clone();
    let id_b = batch.id.clone();
    let id_cmp = batch.id.clone();
    let id_edit = batch.id.clone();
    let id_argus = batch.id.clone();
    let id_del = batch.id.clone();

    let mut diff_a_btn = Button::new(("batch-diff-a", idx)).small().label("Diff A");
    diff_a_btn = if is_diff_a {
        diff_a_btn.primary()
    } else {
        diff_a_btn.outline()
    };

    let mut diff_b_btn = Button::new(("batch-diff-b", idx)).small().label("Diff B");
    diff_b_btn = if is_diff_b {
        diff_b_btn.primary()
    } else {
        diff_b_btn.outline()
    };

    let mut row = div()
        .h_flex()
        .items_center()
        .gap_2()
        .flex_wrap()
        .pt_1()
        .child(diff_a_btn.on_click(cx.listener(move |this, _, _, cx| {
            this.select_diff_baseline(id_a.clone(), cx);
        })))
        .child(diff_b_btn.on_click(cx.listener(move |this, _, _, cx| {
            this.select_diff_target(id_b.clone(), cx);
        })))
        .child(
            Button::new(("batch-compare-btn", idx))
                .outline()
                .small()
                .label("Compare")
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.focus_batch_in_compare(id_cmp.clone(), cx);
                })),
        )
        .child(
            Button::new(("batch-edit-btn", idx))
                .outline()
                .small()
                .label("Edit")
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
                .outline()
                .small()
                .disabled(any_importing)
                .label(if is_importing_this {
                    "Linking Argus..."
                } else {
                    "Link Argus .hist"
                })
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.import_argus_for_batch(id_argus.clone(), cx);
                })),
        );

    if is_pending_delete {
        let id_confirm = batch.id.clone();
        row = row
            .child(
                Button::new(("batch-confirm-del", idx))
                    .danger()
                    .small()
                    .label("Confirm Delete")
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.confirm_delete_batch(id_confirm.clone(), cx);
                    })),
            )
            .child(
                Button::new(("batch-cancel-del", idx))
                    .ghost()
                    .small()
                    .label("Cancel")
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.cancel_delete_batch(cx);
                    })),
            );
    } else {
        row = row.child(
            Button::new(("batch-del-btn", idx))
                .ghost()
                .small()
                .label("Delete")
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.request_delete_batch(id_del.clone(), cx);
                })),
        );
    }

    row
}

fn render_inline_editor(app: &CaliperApp, cx: &mut Context<CaliperApp>) -> impl IntoElement {
    let theme = cx.theme();
    div()
        .v_flex()
        .mt_2()
        .p_3()
        .gap_2()
        .rounded_md()
        .bg(theme.group_box)
        .border_1()
        .border_color(theme.info)
        .child(
            Label::new("Edit Batch Metadata (results & telemetry are preserved atomically)")
                .text_xs()
                .font_semibold()
                .text_color(theme.foreground),
        )
        .child(
            div()
                .v_flex()
                .gap_1()
                .child(
                    Label::new("Label")
                        .text_xs()
                        .text_color(theme.muted_foreground),
                )
                .child(Input::new(&app.edit_label_input).small()),
        )
        .child(
            div()
                .v_flex()
                .gap_1()
                .child(
                    Label::new("Tags (comma-separated)")
                        .text_xs()
                        .text_color(theme.muted_foreground),
                )
                .child(Input::new(&app.edit_tags_input).small()),
        )
        .child(
            div()
                .v_flex()
                .gap_1()
                .child(
                    Label::new("Notes")
                        .text_xs()
                        .text_color(theme.muted_foreground),
                )
                .child(Input::new(&app.edit_notes_input).small()),
        )
        .child(
            div()
                .h_flex()
                .items_center()
                .gap_2()
                .pt_1()
                .child(
                    Button::new("batch-edit-save-btn")
                        .primary()
                        .small()
                        .label("Save Changes")
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.save_edit_batch(cx);
                        })),
                )
                .child(
                    Button::new("batch-edit-cancel-btn")
                        .outline()
                        .small()
                        .label("Cancel")
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.cancel_edit_batch(cx);
                        })),
                ),
        )
}

fn render_hardware_card(app: &CaliperApp, cx: &App) -> impl IntoElement {
    let theme = cx.theme();
    let fp = &app.hardware;
    let items = [
        (
            "CPU",
            format!(
                "{} ({}C / {}T)",
                fp.cpu_model, fp.physical_cores, fp.logical_processors
            ),
        ),
        (
            "Motherboard",
            format!(
                "{} {} (BIOS {})",
                fp.motherboard_vendor, fp.motherboard_product, fp.bios_version
            ),
        ),
        (
            "Memory",
            format!(
                "{:.2} GiB @ {} MT/s ({} DIMMs)",
                fp.memory_total_gib,
                fp.memory_configured_mt_s
                    .map_or_else(|| "unknown".into(), |v| v.to_string()),
                fp.memory_dimm_count
                    .map_or_else(|| "?".into(), |v| v.to_string())
            ),
        ),
        (
            "GPUs",
            if fp.gpu_adapters.is_empty() {
                "n/a".into()
            } else {
                fp.gpu_adapters.join(" | ")
            },
        ),
        (
            "Storage",
            if fp.storage_devices.is_empty() {
                "n/a".into()
            } else {
                fp.storage_devices.join(" | ")
            },
        ),
        ("OS", fp.os_version.clone()),
        ("Power Plan", fp.power_plan.clone()),
    ];

    let mut rows = div().v_flex().gap_2();
    for (k, v) in items {
        rows = rows.child(
            div()
                .h_flex()
                .gap_4()
                .child(
                    div()
                        .w(px(130.0))
                        .child(Label::new(k).text_xs().text_color(theme.muted_foreground)),
                )
                .child(Label::new(v).text_xs().text_color(theme.foreground)),
        );
    }

    surface_card(cx)
        .child(section_title("Current Host Hardware Fingerprint", cx))
        .child(rows)
}
