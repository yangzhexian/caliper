use crate::charts::{hex_hsla, render_tooltip_detail_rows, short_batch_label, significance_color};
use crate::pages::surface_card;
use caliper_core::Significance;
use caliper_view_logic::{BarSeriesItem, GroupedBarRow, direction_hint, format_bar_tooltip_rows};
use gpui_kit::component::chart::BarChart;
use gpui_kit::component::label::Label;
use gpui_kit::component::plot::shape::BarAlignment;
use gpui_kit::component::tag::Tag;
use gpui_kit::component::*;
use gpui_kit::*;

use std::collections::HashMap;

struct BarDatum {
    band_label: String,
    item: BarSeriesItem,
}

fn build_unique_bar_data(bars: Vec<BarSeriesItem>) -> Vec<BarDatum> {
    let mut counts: HashMap<String, usize> = HashMap::new();
    let short_labels: Vec<String> = bars
        .iter()
        .map(|b| short_batch_label(&b.batch_label, 28))
        .collect();
    for lbl in &short_labels {
        *counts.entry(lbl.clone()).or_insert(0) += 1;
    }

    let mut seen: HashMap<String, usize> = HashMap::new();
    bars.into_iter()
        .zip(short_labels)
        .map(|(item, short)| {
            let band_label = if counts.get(&short).copied().unwrap_or(0) > 1 {
                let occ = seen.entry(short.clone()).or_insert(0);
                *occ += 1;
                format!("{short} (#{occ})")
            } else {
                short
            };
            BarDatum { band_label, item }
        })
        .collect()
}

/// Renders a single workload's multi-batch comparison card backed by `gpui-kit`'s native
/// horizontal `BarChart` plus rich hover tooltips and scannable tabular deltas.
pub fn render_grouped_bar_card(row: GroupedBarRow, row_idx: usize, cx: &App) -> impl IntoElement {
    let theme = cx.theme();
    let has_stretch = row.bars.iter().any(|b| b.clock_stretching_suspect);
    let bar_count = row.bars.len();
    let chart_height = (bar_count as f32 * 34.0 + 16.0).max(84.0);

    let success_color = theme.success;
    let danger_color = theme.danger;
    let info_color = theme.info;
    let muted_color = theme.muted_foreground;

    let bars_for_table = row.bars.clone();
    let data = build_unique_bar_data(row.bars);
    let chart = BarChart::new(data)
        .id(("grouped-bar-chart", row_idx))
        .alignment(BarAlignment::Left)
        .appear(false)
        .grid(true)
        .grid_dashed(true)
        .max_band_width(px(20.0))
        .padding_inner(0.32)
        .padding_outer(0.18)
        .min_length(8.0)
        .corner_radii(Corners {
            top_left: px(0.0),
            top_right: px(4.0),
            bottom_right: px(4.0),
            bottom_left: px(0.0),
        })
        .band(|d: &BarDatum| d.band_label.clone())
        .value(|d: &BarDatum| d.item.fill_ratio * 100.0)
        .fill(|d: &BarDatum, _, _, _| hex_hsla(d.item.color_hex))
        .label(|d: &BarDatum| format!("{}  ({})", d.item.display_value, d.item.delta_label))
        .label_color(move |d: &BarDatum| match d.item.significance {
            Significance::Improved => success_color,
            Significance::Regressed => danger_color,
            Significance::Baseline => info_color,
            Significance::WithinNoise => muted_color,
        })
        .tooltip_content(|d: &BarDatum, _window, cx| {
            let rows = format_bar_tooltip_rows(&d.item);
            render_tooltip_detail_rows(d.item.batch_label.clone(), d.item.color_hex, &rows, cx)
        });

    let mut header = div()
        .h_flex()
        .items_center()
        .justify_between()
        .gap_3()
        .child(
            div()
                .h_flex()
                .items_center()
                .gap_2()
                .child(
                    Tag::secondary()
                        .small()
                        .outline()
                        .child(row.subsystem.display_name()),
                )
                .child(
                    Label::new(format!("{} ({})", row.title, row.unit_symbol))
                        .text_sm()
                        .font_semibold()
                        .text_color(theme.foreground),
                ),
        )
        .child(
            div().h_flex().items_center().gap_2().child(
                Label::new(direction_hint(row.direction))
                    .text_xs()
                    .text_color(theme.muted_foreground),
            ),
        );

    if has_stretch {
        header = header.child(Tag::warning().small().child("STRETCH!"));
    }

    surface_card(cx)
        .child(header)
        .child(div().w_full().h(px(chart_height)).child(chart))
        .child(render_tabular_footer(&bars_for_table, cx))
}

fn render_tabular_footer(bars: &[BarSeriesItem], cx: &App) -> impl IntoElement {
    let theme = cx.theme();
    let mut rows = div()
        .v_flex()
        .gap_1()
        .pt_2()
        .border_t_1()
        .border_color(theme.border);

    for bar in bars {
        let delta_color = significance_color(bar.significance, cx);
        let mut telemetry_parts = Vec::new();
        if let Some(ppw) = bar.perf_per_watt {
            telemetry_parts.push(format!("{ppw:.2} pts/W"));
        }
        if let Some(w) = bar.avg_power_w {
            telemetry_parts.push(format!("{w:.0}W"));
        }
        if let Some(t) = bar.peak_temp_c {
            telemetry_parts.push(format!("{t:.1}°C"));
        }
        let tel_text = telemetry_parts.join(" · ");

        let mut line = div()
            .h_flex()
            .items_center()
            .justify_between()
            .gap_3()
            .child(
                div()
                    .h_flex()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .size(px(8.0))
                            .rounded_full()
                            .bg(hex_hsla(bar.color_hex)),
                    )
                    .child(
                        Label::new(short_batch_label(&bar.batch_label, 34))
                            .text_xs()
                            .text_color(theme.foreground),
                    ),
            )
            .child(
                div()
                    .h_flex()
                    .items_center()
                    .gap_3()
                    .child(
                        Label::new(bar.display_value.clone())
                            .text_xs()
                            .font_semibold()
                            .text_color(theme.foreground),
                    )
                    .child(
                        div().w(px(64.0)).child(
                            Label::new(bar.delta_label.clone())
                                .text_xs()
                                .font_semibold()
                                .text_color(delta_color),
                        ),
                    )
                    .child(
                        Label::new(tel_text)
                            .text_xs()
                            .text_color(theme.muted_foreground),
                    ),
            );

        if bar.clock_stretching_suspect {
            line = line.child(Tag::danger().small().child("STRETCH!"));
        }

        rows = rows.child(line);
    }

    rows
}

#[cfg(test)]
mod tests {
    use super::{BarSeriesItem, Significance, build_unique_bar_data};

    fn mk_item(id: &str, label: &str) -> BarSeriesItem {
        BarSeriesItem {
            batch_id: id.into(),
            batch_label: label.into(),
            color_hex: 0x3B82F6,
            raw_value: 100.0,
            display_value: "100.0 pts".into(),
            normalized_score: 1000.0,
            cv_percent: 0.5,
            delta_percent: 0.0,
            fill_ratio: 1.0,
            delta_label: "BASE".into(),
            significance: Significance::Baseline,
            perf_per_watt: None,
            perf_per_watt_delta_percent: None,
            avg_power_w: None,
            peak_temp_c: None,
            peak_temp_delta_c: None,
            ccd_temp_delta_c: None,
            clock_stretching_suspect: false,
        }
    }

    #[test]
    fn disambiguates_duplicate_band_labels_for_bar_chart() {
        let data = build_unique_bar_data(vec![
            mk_item("b1", "Same Label"),
            mk_item("b2", "Same Label"),
            mk_item("b3", "Unique Label"),
        ]);
        assert_eq!(data[0].band_label, "Same Label (#1)");
        assert_eq!(data[1].band_label, "Same Label (#2)");
        assert_eq!(data[2].band_label, "Unique Label");
    }
}
