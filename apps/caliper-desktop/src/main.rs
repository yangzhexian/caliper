#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

extern crate gpui_kit as gpui;

use caliper_core::{
    BatchStore, BenchmarkBatch, ComparisonReport, HardwareFingerprint, ScenarioId, Significance,
    builtin_scenarios, compare_batches, default_data_dir,
};
use caliper_telemetry::collect_hardware_fingerprint;
use caliper_view_logic::{GroupedBarChartModel, build_grouped_bar_chart, sample_tuning_batches};
use gpui_kit::component::button::*;
use gpui_kit::component::label::Label;
use gpui_kit::component::*;
use gpui_kit::*;

#[derive(Clone, Copy, PartialEq, Eq)]
enum ActiveTab {
    Compare,
    Scenarios,
    Hardware,
}

struct CaliperApp {
    active_tab: ActiveTab,
    selected_scenario: ScenarioId,
    hardware: HardwareFingerprint,
    batches: Vec<BenchmarkBatch>,
    using_sample_data: bool,
    baseline_idx: usize,
}

impl CaliperApp {
    fn new() -> Self {
        let hardware = collect_hardware_fingerprint();
        let loaded = BatchStore::open(default_data_dir())
            .and_then(|s| s.load_all())
            .unwrap_or_default();
        let (batches, using_sample_data) = if loaded.len() >= 2 {
            (loaded, false)
        } else {
            (sample_tuning_batches(), true)
        };

        Self {
            active_tab: ActiveTab::Compare,
            selected_scenario: ScenarioId::OverclockTuning,
            hardware,
            batches,
            using_sample_data,
            baseline_idx: 0,
        }
    }

    fn current_report(&self) -> Option<ComparisonReport> {
        let base = self.batches.get(self.baseline_idx)?;
        compare_batches(&self.batches, &base.id)
    }

    fn render_sidebar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let nav_btn = |id: &'static str, title: &'static str, tab: ActiveTab| {
            let active = self.active_tab == tab;
            let mut btn = Button::new(id).label(title);
            if active {
                btn = btn.primary();
            } else {
                btn = btn.ghost();
            }
            btn.on_click(cx.listener(move |this, _, _, cx| {
                this.active_tab = tab;
                cx.notify();
            }))
        };

        div()
            .v_flex()
            .w(px(220.0))
            .h_full()
            .p_4()
            .gap_2()
            .bg(rgb(0x111318))
            .border_r_1()
            .border_color(rgb(0x232733))
            .child(
                div()
                    .v_flex()
                    .pb_4()
                    .gap_1()
                    .child(Label::new("CALIPER").text_lg().text_color(rgb(0xF8FAFC)))
                    .child(
                        Label::new("Hardware Benchmark & Tuning Suite")
                            .text_xs()
                            .text_color(rgb(0x94A3B8)),
                    ),
            )
            .child(nav_btn(
                "nav-compare",
                "Multi-Batch Compare",
                ActiveTab::Compare,
            ))
            .child(nav_btn("nav-scenarios", "Scenarios", ActiveTab::Scenarios))
            .child(nav_btn(
                "nav-hardware",
                "Hardware Snapshot",
                ActiveTab::Hardware,
            ))
    }

    fn render_compare_view(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(report) = self.current_report() else {
            return div()
                .p_6()
                .child(Label::new("No benchmark batches available."));
        };
        let chart: GroupedBarChartModel = build_grouped_bar_chart(&report);

        let mut header_badges = div().h_flex().gap_2().flex_wrap();
        for (idx, b) in self.batches.iter().enumerate() {
            let is_base = idx == self.baseline_idx;
            let label = if is_base {
                format!("BASE: {}", b.label)
            } else {
                b.label.clone()
            };
            let mut btn = Button::new(("base-btn", idx)).label(label);
            if is_base {
                btn = btn.primary();
            } else {
                btn = btn.ghost();
            }
            header_badges =
                header_badges.child(btn.on_click(cx.listener(move |this, _, _, cx| {
                    this.baseline_idx = idx;
                    cx.notify();
                })));
        }

        let mut rows_el = div().v_flex().gap_4();
        for row in chart.rows {
            let mut bars_el = div().v_flex().gap_2();
            for bar in row.bars {
                let delta_color = match bar.significance {
                    Significance::Improved => rgb(0x34D399),
                    Significance::Regressed => rgb(0xF87171),
                    Significance::Baseline => rgb(0x60A5FA),
                    Significance::WithinNoise => rgb(0x94A3B8),
                };
                let bar_width = (bar.fill_ratio * 340.0).max(8.0) as f32;
                bars_el = bars_el.child(
                    div()
                        .h_flex()
                        .items_center()
                        .gap_3()
                        .child(
                            div().w(px(210.0)).child(
                                Label::new(bar.batch_label)
                                    .text_xs()
                                    .text_color(rgb(0xCBD5E1)),
                            ),
                        )
                        .child(
                            div()
                                .w(px(340.0))
                                .h(px(14.0))
                                .rounded_sm()
                                .bg(rgb(0x1E222D))
                                .child(
                                    div()
                                        .w(px(bar_width))
                                        .h_full()
                                        .rounded_sm()
                                        .bg(rgb(bar.color_hex)),
                                ),
                        )
                        .child(
                            div().w(px(105.0)).child(
                                Label::new(bar.display_value)
                                    .text_xs()
                                    .text_color(rgb(0xF8FAFC)),
                            ),
                        )
                        .child(
                            Label::new(bar.delta_label)
                                .text_xs()
                                .text_color(delta_color),
                        ),
                );
            }

            rows_el = rows_el.child(
                div()
                    .v_flex()
                    .p_4()
                    .gap_2()
                    .rounded_md()
                    .bg(rgb(0x161922))
                    .border_1()
                    .border_color(rgb(0x232733))
                    .child(
                        Label::new(format!(
                            "[{}] {} ({})",
                            row.subsystem.display_name(),
                            row.title,
                            row.unit_symbol
                        ))
                        .text_sm()
                        .text_color(rgb(0xF1F5F9)),
                    )
                    .child(bars_el),
            );
        }

        let subtitle = if self.using_sample_data {
            "Previewing sample tuning batches — run `caliper-cli run` to compare your live batches."
        } else {
            "Comparing locally persisted Caliper batches (click a batch above to switch Baseline)."
        };

        div()
            .v_flex()
            .size_full()
            .p_6()
            .gap_4()
            .child(
                div()
                    .v_flex()
                    .gap_1()
                    .child(
                        Label::new("Multi-Batch Comparison")
                            .text_xl()
                            .text_color(rgb(0xF8FAFC)),
                    )
                    .child(Label::new(subtitle).text_xs().text_color(rgb(0x94A3B8))),
            )
            .child(header_badges)
            .child(rows_el)
    }

    fn render_scenarios_view(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let mut list = div().v_flex().gap_3();
        for (idx, s) in builtin_scenarios().into_iter().enumerate() {
            let active = self.selected_scenario == s.id;
            let border = if active { rgb(0x3B82F6) } else { rgb(0x232733) };
            let sid = s.id;
            list = list.child(
                div()
                    .v_flex()
                    .p_4()
                    .gap_2()
                    .rounded_md()
                    .bg(rgb(0x161922))
                    .border_1()
                    .border_color(border)
                    .child(
                        div()
                            .h_flex()
                            .items_center()
                            .justify_between()
                            .child(
                                Label::new(format!("{} — {}", s.title_zh, s.name))
                                    .text_sm()
                                    .text_color(rgb(0xF8FAFC)),
                            )
                            .child(
                                Button::new(("sc-btn", idx))
                                    .label(if active { "Selected" } else { "Select" })
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.selected_scenario = sid;
                                        cx.notify();
                                    })),
                            ),
                    )
                    .child(
                        Label::new(s.description)
                            .text_xs()
                            .text_color(rgb(0x94A3B8)),
                    ),
            );
        }

        div()
            .v_flex()
            .size_full()
            .p_6()
            .gap_4()
            .child(
                Label::new("Scenario Profiles")
                    .text_xl()
                    .text_color(rgb(0xF8FAFC)),
            )
            .child(list)
    }

    fn render_hardware_view(&self) -> impl IntoElement {
        let fp = &self.hardware;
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
            ("GPUs", fp.gpu_adapters.join(" | ")),
            ("Storage", fp.storage_devices.join(" | ")),
            ("Power Plan", fp.power_plan.clone()),
        ];

        let mut card = div()
            .v_flex()
            .p_4()
            .gap_3()
            .rounded_md()
            .bg(rgb(0x161922))
            .border_1()
            .border_color(rgb(0x232733));
        for (k, v) in items {
            card = card.child(
                div()
                    .h_flex()
                    .gap_4()
                    .child(
                        div()
                            .w(px(140.0))
                            .child(Label::new(k).text_xs().text_color(rgb(0x94A3B8))),
                    )
                    .child(Label::new(v).text_xs().text_color(rgb(0xF8FAFC))),
            );
        }

        div()
            .v_flex()
            .size_full()
            .p_6()
            .gap_4()
            .child(
                Label::new("Hardware Environment Fingerprint")
                    .text_xl()
                    .text_color(rgb(0xF8FAFC)),
            )
            .child(card)
    }
}

impl Render for CaliperApp {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let content = match self.active_tab {
            ActiveTab::Compare => self.render_compare_view(cx).into_any_element(),
            ActiveTab::Scenarios => self.render_scenarios_view(cx).into_any_element(),
            ActiveTab::Hardware => self.render_hardware_view().into_any_element(),
        };

        div()
            .h_flex()
            .size_full()
            .bg(rgb(0x0B0D12))
            .child(self.render_sidebar(cx))
            .child(div().flex_1().h_full().child(content))
    }
}

fn main() {
    gpui_kit::application()
        .with_assets(gpui_kit::assets::Assets)
        .run(move |cx| {
            gpui_kit::init(cx);
            gpui_kit::open_window(WindowOptions::default(), cx, |_, cx| {
                cx.new(|_| CaliperApp::new())
            })
            .expect("failed to open Caliper window");
        });
}
