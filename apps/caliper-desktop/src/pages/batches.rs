use crate::app::{ActiveTab, CaliperApp};
use crate::pages::{page_header, section_title, surface_card};
use caliper_core::BenchmarkBatch;
use gpui_kit::component::button::*;
use gpui_kit::component::label::Label;
use gpui_kit::component::tag::Tag;
use gpui_kit::component::*;
use gpui_kit::*;

pub fn render(app: &CaliperApp, cx: &mut Context<CaliperApp>) -> impl IntoElement {
    div()
        .v_flex()
        .w_full()
        .p_6()
        .gap_5()
        .child(render_header(app, cx))
        .child(render_batches_list(app, cx))
        .child(render_hardware_card(app, cx))
}

fn render_header(app: &CaliperApp, cx: &mut Context<CaliperApp>) -> impl IntoElement {
    let subtitle = format!(
        "{} locally persisted batch(es) in {}",
        app.persisted_batches.len(),
        app.data_dir.join("batches").display()
    );
    div()
        .h_flex()
        .items_center()
        .justify_between()
        .gap_4()
        .child(page_header("Batches & Hardware Snapshot", subtitle, cx))
        .child(
            Button::new("batches-reload-btn")
                .outline()
                .small()
                .label("Reload Store")
                .on_click(cx.listener(|this, _, _, cx| {
                    this.reload_batches(cx);
                })),
        )
}

fn render_batches_list(app: &CaliperApp, cx: &mut Context<CaliperApp>) -> impl IntoElement {
    if app.persisted_batches.is_empty() {
        return surface_card(cx)
            .child(section_title("Persisted Batches", cx))
            .child(
                Label::new("No local batches found yet. Run a benchmark on the Run tab to capture your first baseline.")
                    .text_xs()
                    .text_color(cx.theme().muted_foreground),
            )
            .child(
                div().child(
                    Button::new("batches-go-run")
                        .primary()
                        .small()
                        .label("Open Run Console")
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.active_tab = ActiveTab::Run;
                            cx.notify();
                        })),
                ),
            );
    }

    let mut list = div().v_flex().gap_2();
    for (idx, batch) in app.persisted_batches.iter().enumerate().rev() {
        list = list.child(render_batch_row(batch, idx, cx));
    }

    surface_card(cx)
        .child(section_title("Persisted Batches", cx))
        .child(list)
}

fn render_batch_row(
    batch: &BenchmarkBatch,
    idx: usize,
    cx: &mut Context<CaliperApp>,
) -> impl IntoElement {
    let theme = cx.theme();
    let score_txt = batch
        .composite_score
        .map_or_else(|| "n/a".into(), |s| format!("{s:.1} pts"));

    let mut tag_row = div().h_flex().gap_1().flex_wrap().child(
        Tag::info()
            .small()
            .outline()
            .child(batch.scenario_id.as_str()),
    );
    for tag in &batch.tags {
        tag_row = tag_row.child(Tag::secondary().small().outline().child(tag.clone()));
    }

    div()
        .h_flex()
        .items_center()
        .justify_between()
        .gap_4()
        .p_3()
        .rounded_md()
        .bg(theme.background)
        .border_1()
        .border_color(theme.border)
        .child(
            div()
                .v_flex()
                .gap_1()
                .child(
                    div()
                        .h_flex()
                        .items_center()
                        .gap_2()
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
                        ),
                )
                .child(tag_row)
                .child(
                    Label::new(format!(
                        "{} · {} workloads · {}",
                        batch.created_at_utc,
                        batch.results.len(),
                        batch.hardware.cpu_model
                    ))
                    .text_xs()
                    .text_color(theme.muted_foreground),
                ),
        )
        .child(
            div()
                .h_flex()
                .items_center()
                .gap_3()
                .child(
                    Label::new(score_txt)
                        .text_sm()
                        .font_semibold()
                        .text_color(theme.foreground),
                )
                .child(
                    Button::new(("batch-compare-btn", idx))
                        .outline()
                        .small()
                        .label("Compare")
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if this.persisted_batches.len() >= 2 {
                                this.baseline_idx = idx;
                            }
                            this.active_tab = ActiveTab::Compare;
                            cx.notify();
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
