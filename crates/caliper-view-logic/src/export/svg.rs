use super::{
    ChartArtifact, ReportInput, ReportOptions, ReportTheme, build_report_thermal_model,
    resolve_baseline_summary,
};
use crate::chart_helpers::{
    ScatterXAxis, build_capability_radar, direction_hint, format_axis_tick, list_curve_workloads,
    list_scatter_workloads, monotone_cubic_segments, padded_linear_domain, summarize_radar_leaders,
};
use crate::i18n::{
    Lang, format_points, format_points_number, localize_display_value, subsystem_name, tr, trf,
    unit_label, workload_name,
};
use crate::telemetry_timeline::{
    TelemetryTimelineMetric, build_telemetry_timeline_chart, list_available_telemetry_metrics,
};
use crate::thermal::{THERMAL_NOISE_C, missing_sensor_hint};
use crate::{
    BATCH_PALETTE_HEX, BarSeriesItem, EfficiencyScatterModel, MultiBatchLineChartModel,
    build_efficiency_scatter, build_series_line_chart, build_stable_grouped_bar_chart,
};
use caliper_core::{BASELINE_VERSION, BenchmarkBatch, Significance, Subsystem, TelemetrySample};
use std::f64::consts::PI;
use std::fmt::Write;

const FONT_STACK: &str = "'Microsoft YaHei UI', 'Microsoft YaHei', 'Segoe UI', sans-serif";
const CHART_WIDTH: u32 = 960;

#[derive(Debug, Clone, Copy)]
struct SvgPalette {
    bg: &'static str,
    card_bg: &'static str,
    border: &'static str,
    grid: &'static str,
    track_bg: &'static str,
    text_primary: &'static str,
    text_secondary: &'static str,
    text_muted: &'static str,
    positive: &'static str,
    negative: &'static str,
    base_badge_fg: &'static str,
    sweet_fill: &'static str,
    sweet_stroke: &'static str,
}

impl SvgPalette {
    fn for_theme(theme: ReportTheme) -> Self {
        match theme {
            ReportTheme::Dark => Self {
                bg: "#0F172A",
                card_bg: "#1E293B",
                border: "#334155",
                grid: "#334155",
                track_bg: "#263347",
                text_primary: "#F8FAFC",
                text_secondary: "#CBD5E1",
                text_muted: "#94A3B8",
                positive: "#34D399",
                negative: "#F87171",
                base_badge_fg: "#93C5FD",
                sweet_fill: "#064E3B",
                sweet_stroke: "#10B981",
            },
            ReportTheme::Light => Self {
                bg: "#FFFFFF",
                card_bg: "#F8FAFC",
                border: "#CBD5E1",
                grid: "#E2E8F0",
                track_bg: "#E2E8F0",
                text_primary: "#0F172A",
                text_secondary: "#334155",
                text_muted: "#64748B",
                positive: "#059669",
                negative: "#DC2626",
                base_badge_fg: "#1D4ED8",
                sweet_fill: "#ECFDF5",
                sweet_stroke: "#059669",
            },
        }
    }
}

/// Generates all applicable SVG charts for the given comparison input.
/// Missing radar dimensions (< 3), missing curve series, or absent telemetry are gracefully skipped.
pub(crate) fn generate_all_charts(
    input: &ReportInput<'_>,
    options: &ReportOptions,
) -> Vec<ChartArtifact> {
    let mut charts = Vec::new();

    if let Some(bar_chart) = render_grouped_bar_svg(input, options) {
        charts.push(bar_chart);
    }
    if let Some(radar_chart) = render_capability_radar_svg(input, options) {
        charts.push(radar_chart);
    }
    if let Some(thermal_chart) = render_thermal_comparison_svg(input, options) {
        charts.push(thermal_chart);
    }

    charts.extend(render_curve_line_svgs(input, options));
    if options.include_telemetry_timeline {
        charts.extend(render_telemetry_timeline_svgs(input, options));
    }

    if let Some(scatter_chart) = render_efficiency_scatter_svg(input, options) {
        charts.push(scatter_chart);
    }

    charts
}

fn render_grouped_bar_svg(
    input: &ReportInput<'_>,
    options: &ReportOptions,
) -> Option<ChartArtifact> {
    let grouped = build_stable_grouped_bar_chart(input.report, input.batches);
    if grouped.rows.is_empty() {
        return None;
    }

    let lang = options.lang;
    let pal = SvgPalette::for_theme(options.theme);
    let legend_items = collect_batch_legend(input);
    let legend_rows = layout_legend_rows(&legend_items, 900.0);
    let legend_height = (legend_rows.len() as u32) * 24 + 8;

    let header_bottom = 78 + legend_height;
    let mut content_height: u32 = 0;
    for row in &grouped.rows {
        let bars_h = (row.bars.len().max(1) as u32) * 26;
        content_height += 32 + bars_h + 16;
    }
    let height = (header_bottom + content_height + 44).max(260);
    let title = tr(lang, "Normalized Benchmark Scores").to_string();
    let (baseline_ver, _) = resolve_baseline_summary(input.batches, lang);
    let subtitle = format!(
        "{} | {} ({baseline_ver})",
        trf(
            lang,
            "Baseline anchor: {0}",
            &[&input.report.baseline_label]
        ),
        tr(lang, "Baseline Version")
    );

    let mut svg = begin_svg(CHART_WIDTH, height, &pal);
    write_chart_header(&mut svg, &title, &subtitle, &pal);
    write_legend_rows(&mut svg, &legend_rows, 30.0, 78.0, &pal, lang);

    let mut y = header_bottom as f64 + 6.0;
    for row in &grouped.rows {
        let group_h = 30.0 + (row.bars.len().max(1) as f64) * 26.0 + 6.0;
        let _ = writeln!(
            svg,
            r#"  <rect x="24" y="{y:.1}" width="912" height="{group_h:.1}" rx="8" fill="{}" stroke="{}" stroke-width="1"/>"#,
            pal.card_bg, pal.border
        );

        let sub_text = subsystem_name(lang, row.subsystem);
        let wl_text = workload_name(lang, &row.workload_id, &row.title);
        let dir_text = tr(lang, direction_hint(row.direction));
        let header_y = y + 20.0;
        let _ = writeln!(
            svg,
            r#"  <text x="38" y="{header_y:.1}" fill="{}" font-family="{FONT_STACK}" font-size="13" font-weight="700">[{}] {}</text>"#,
            pal.text_primary,
            escape_xml(sub_text),
            escape_xml(wl_text)
        );
        let right_note = if row.baseline_present {
            dir_text.to_string()
        } else {
            format!("{} | {dir_text}", tr(lang, "Not in baseline"))
        };
        let _ = writeln!(
            svg,
            r#"  <text x="922" y="{header_y:.1}" text-anchor="end" fill="{}" font-family="{FONT_STACK}" font-size="11">{}</text>"#,
            pal.text_muted,
            escape_xml(&right_note)
        );

        let mut bar_y = y + 34.0;
        for bar in &row.bars {
            write_grouped_bar_item(&mut svg, bar, row.baseline_present, bar_y, &pal, lang);
            bar_y += 26.0;
        }
        y += group_h + 12.0;
    }

    write_chart_footer(&mut svg, height, &pal, lang);
    svg.push_str("</svg>\n");

    Some(ChartArtifact {
        id: "grouped_bar".to_string(),
        file_stem: "grouped_bar".to_string(),
        title,
        svg,
        width: CHART_WIDTH,
        height,
    })
}

fn write_grouped_bar_item(
    svg: &mut String,
    bar: &BarSeriesItem,
    baseline_present: bool,
    y: f64,
    pal: &SvgPalette,
    lang: Lang,
) {
    let label = truncate_display_width(&bar.batch_label, 28);
    let text_y = y + 12.0;
    let _ = writeln!(
        svg,
        r#"  <text x="38" y="{text_y:.1}" fill="{}" font-family="{FONT_STACK}" font-size="11.5">{}</text>"#,
        pal.text_secondary,
        escape_xml(&label)
    );

    let track_x = 248.0;
    let track_w = 404.0;
    let bar_h = 15.0;
    let fill_w = (bar.fill_ratio.clamp(0.02, 1.0) * track_w).max(6.0);
    let color = hex_color(bar.color_hex);

    let _ = writeln!(
        svg,
        r#"  <rect x="{track_x:.1}" y="{y:.1}" width="{track_w:.1}" height="{bar_h:.1}" rx="4" fill="{}"/>"#,
        pal.track_bg
    );
    let _ = writeln!(
        svg,
        r#"  <rect x="{track_x:.1}" y="{y:.1}" width="{fill_w:.1}" height="{bar_h:.1}" rx="4" fill="{color}"/>"#,
    );

    let score_text = format_points(lang, bar.normalized_score);
    let raw_text = localize_display_value(lang, &bar.display_value);
    let metric_summary = format!("{score_text} ({raw_text})");
    let _ = writeln!(
        svg,
        r#"  <text x="664" y="{text_y:.1}" fill="{}" font-family="{FONT_STACK}" font-size="11.5">{}</text>"#,
        pal.text_primary,
        escape_xml(&metric_summary)
    );

    let (delta_text, delta_color) = if !baseline_present {
        ("—".to_string(), pal.text_muted)
    } else {
        match bar.significance {
            Significance::Baseline => (tr(lang, "Base").to_string(), pal.base_badge_fg),
            Significance::Improved => (format!("{:+.2}%", bar.delta_percent), pal.positive),
            Significance::Regressed => (format!("{:+.2}%", bar.delta_percent), pal.negative),
            Significance::WithinNoise => (format!("{:+.2}%", bar.delta_percent), pal.text_muted),
        }
    };
    let _ = writeln!(
        svg,
        r#"  <text x="922" y="{text_y:.1}" text-anchor="end" fill="{delta_color}" font-family="{FONT_STACK}" font-size="11.5" font-weight="700">{}</text>"#,
        escape_xml(&delta_text)
    );
}

fn render_capability_radar_svg(
    input: &ReportInput<'_>,
    options: &ReportOptions,
) -> Option<ChartArtifact> {
    let radar = build_capability_radar(input.report);
    if radar.axes.len() < 3 || radar.batch_labels.is_empty() {
        return None;
    }

    let lang = options.lang;
    let pal = SvgPalette::for_theme(options.theme);
    let height: u32 = 540;
    let title = tr(lang, "Capability radar").to_string();
    let subtitle = tr(lang, "100 = best selected batch per axis").to_string();
    let leaders = summarize_radar_leaders(&radar);

    let mut svg = begin_svg(CHART_WIDTH, height, &pal);
    write_chart_header(&mut svg, &title, &subtitle, &pal);

    // Left radar card
    let _ = writeln!(
        svg,
        r#"  <rect x="24" y="76" width="528" height="422" rx="10" fill="{}" stroke="{}" stroke-width="1"/>"#,
        pal.card_bg, pal.border
    );

    let cx = 288.0;
    let cy = 294.0;
    let radius = 148.0;
    let n = radar.axes.len();

    // Concentric rings (25%, 50%, 75%, 100%)
    for ring in [0.25_f64, 0.50, 0.75, 1.00] {
        let pts = polygon_points(cx, cy, radius * ring, n, |i| i);
        let _ = writeln!(
            svg,
            r#"  <polygon points="{pts}" fill="none" stroke="{}" stroke-width="1" stroke-dasharray="{}"/>"#,
            pal.grid,
            if (ring - 1.0).abs() < 1e-6 { "" } else { "3,3" }
        );
        let pct_label = format!("{:.0}", ring * 100.0);
        let _ = writeln!(
            svg,
            r#"  <text x="{:.1}" y="{:.1}" fill="{}" font-family="{FONT_STACK}" font-size="10">{pct_label}</text>"#,
            cx + 4.0,
            cy - radius * ring + 11.0,
            pal.text_muted
        );
    }

    // Spokes & localized axis labels
    for (idx, axis) in radar.axes.iter().enumerate() {
        let angle = -PI / 2.0 + (2.0 * PI * idx as f64) / n as f64;
        let x2 = cx + radius * angle.cos();
        let y2 = cy + radius * angle.sin();
        let _ = writeln!(
            svg,
            r#"  <line x1="{cx:.1}" y1="{cy:.1}" x2="{x2:.1}" y2="{y2:.1}" stroke="{}" stroke-width="1"/>"#,
            pal.grid
        );

        let lx = cx + (radius + 22.0) * angle.cos();
        let ly = cy + (radius + 22.0) * angle.sin();
        let anchor = if angle.cos() > 0.25 {
            "start"
        } else if angle.cos() < -0.25 {
            "end"
        } else {
            "middle"
        };
        let dy = if angle.sin() < -0.5 {
            -4.0
        } else if angle.sin() > 0.5 {
            13.0
        } else {
            4.0
        };
        let localized = tr(lang, &axis.axis_label);
        let _ = writeln!(
            svg,
            r#"  <text x="{lx:.1}" y="{:.1}" text-anchor="{anchor}" fill="{}" font-family="{FONT_STACK}" font-size="12" font-weight="600">{}</text>"#,
            ly + dy,
            pal.text_primary,
            escape_xml(localized)
        );
    }

    // Batch polygons & vertex dots
    for (b_idx, _) in radar.batch_labels.iter().enumerate() {
        let color = hex_color(
            radar
                .batch_colors
                .get(b_idx)
                .copied()
                .unwrap_or(BATCH_PALETTE_HEX[b_idx % BATCH_PALETTE_HEX.len()]),
        );
        let mut pts = String::new();
        let mut coords = Vec::with_capacity(n);
        for (a_idx, axis) in radar.axes.iter().enumerate() {
            let val = axis.batch_values.get(b_idx).copied().unwrap_or(0.0);
            let frac = (val / 100.0).clamp(0.0, 1.0);
            let angle = -PI / 2.0 + (2.0 * PI * a_idx as f64) / n as f64;
            let px = cx + radius * frac * angle.cos();
            let py = cy + radius * frac * angle.sin();
            if !pts.is_empty() {
                pts.push(' ');
            }
            let _ = write!(pts, "{px:.1},{py:.1}");
            coords.push((px, py));
        }
        let _ = writeln!(
            svg,
            r#"  <polygon points="{pts}" fill="{color}" fill-opacity="0.18" stroke="{color}" stroke-width="2.2"/>"#
        );
        for (px, py) in coords {
            let _ = writeln!(
                svg,
                r#"  <circle cx="{px:.1}" cy="{py:.1}" r="3.8" fill="{color}" stroke="{}" stroke-width="1.2"/>"#,
                pal.card_bg
            );
        }
    }

    // Right panel: Batch legend + Leader summary
    let panel_x = 568.0;
    let panel_w = 368.0;
    let legend_card_h = (radar.batch_labels.len() as f64 * 24.0 + 44.0).min(176.0);
    let _ = writeln!(
        svg,
        r#"  <rect x="{panel_x:.1}" y="76" width="{panel_w:.1}" height="{legend_card_h:.1}" rx="10" fill="{}" stroke="{}" stroke-width="1"/>"#,
        pal.card_bg, pal.border
    );
    let _ = writeln!(
        svg,
        r#"  <text x="{:.1}" y="100" fill="{}" font-family="{FONT_STACK}" font-size="13" font-weight="700">{}</text>"#,
        panel_x + 16.0,
        pal.text_primary,
        escape_xml(tr(lang, "Compared Batches"))
    );
    for (idx, label) in radar.batch_labels.iter().take(6).enumerate() {
        let row_y = 122.0 + idx as f64 * 23.0;
        let color = hex_color(
            radar
                .batch_colors
                .get(idx)
                .copied()
                .unwrap_or(BATCH_PALETTE_HEX[idx % BATCH_PALETTE_HEX.len()]),
        );
        let is_base = input
            .report
            .batch_ids
            .get(idx)
            .is_some_and(|id| id == &input.report.baseline_batch_id);
        let _ = writeln!(
            svg,
            r#"  <rect x="{:.1}" y="{:.1}" width="11" height="11" rx="2.5" fill="{color}"/>"#,
            panel_x + 16.0,
            row_y - 9.5
        );
        let display_lbl = if is_base {
            format!(
                "{} [{}]",
                truncate_display_width(label, 30),
                tr(lang, "Base")
            )
        } else {
            truncate_display_width(label, 36)
        };
        let _ = writeln!(
            svg,
            r#"  <text x="{:.1}" y="{row_y:.1}" fill="{}" font-family="{FONT_STACK}" font-size="11.5">{}</text>"#,
            panel_x + 34.0,
            pal.text_secondary,
            escape_xml(&display_lbl)
        );
    }

    let leader_y = 76.0 + legend_card_h + 14.0;
    let leader_h = (498.0 - leader_y).max(160.0);
    let _ = writeln!(
        svg,
        r#"  <rect x="{panel_x:.1}" y="{leader_y:.1}" width="{panel_w:.1}" height="{leader_h:.1}" rx="10" fill="{}" stroke="{}" stroke-width="1"/>"#,
        pal.card_bg, pal.border
    );
    let _ = writeln!(
        svg,
        r#"  <text x="{:.1}" y="{:.1}" fill="{}" font-family="{FONT_STACK}" font-size="13" font-weight="700">{}</text>"#,
        panel_x + 16.0,
        leader_y + 24.0,
        pal.text_primary,
        escape_xml(tr(lang, "Leader per axis"))
    );

    for (idx, leader) in leaders.iter().enumerate() {
        let item_y = leader_y + 50.0 + idx as f64 * 36.0;
        if item_y > leader_y + leader_h - 10.0 {
            break;
        }
        let color = hex_color(leader.leader_color_hex);
        let axis_loc = tr(lang, &leader.axis_label);
        let _ = writeln!(
            svg,
            r#"  <text x="{:.1}" y="{:.1}" fill="{}" font-family="{FONT_STACK}" font-size="11.5" font-weight="600">{}</text>"#,
            panel_x + 16.0,
            item_y,
            pal.text_primary,
            escape_xml(axis_loc)
        );
        if let Some(margin) = leader.runner_up_delta_pct {
            let margin_str = format!("+{margin:.1}%");
            let _ = writeln!(
                svg,
                r#"  <text x="{:.1}" y="{:.1}" text-anchor="end" fill="{}" font-family="{FONT_STACK}" font-size="11" font-weight="600">{margin_str}</text>"#,
                panel_x + panel_w - 16.0,
                item_y,
                pal.positive
            );
        }
        let _ = writeln!(
            svg,
            r#"  <circle cx="{:.1}" cy="{:.1}" r="4" fill="{color}"/>"#,
            panel_x + 21.0,
            item_y + 13.0
        );
        let _ = writeln!(
            svg,
            r#"  <text x="{:.1}" y="{:.1}" fill="{}" font-family="{FONT_STACK}" font-size="11">{}</text>"#,
            panel_x + 31.0,
            item_y + 16.5,
            pal.text_muted,
            escape_xml(&truncate_display_width(&leader.leader_label, 38))
        );
    }

    write_chart_footer(&mut svg, height, &pal, lang);
    svg.push_str("</svg>\n");

    Some(ChartArtifact {
        id: "capability_radar".to_string(),
        file_stem: "capability_radar".to_string(),
        title,
        svg,
        width: CHART_WIDTH,
        height,
    })
}

fn render_thermal_comparison_svg(
    input: &ReportInput<'_>,
    options: &ReportOptions,
) -> Option<ChartArtifact> {
    let thermal = build_report_thermal_model(input);
    if thermal.is_empty() {
        return None;
    }

    let lang = options.lang;
    let pal = SvgPalette::for_theme(options.theme);
    let legend_items = collect_batch_legend(input);
    let legend_rows = layout_legend_rows(&legend_items, 900.0);
    let legend_height = (legend_rows.len() as u32) * 24 + 8;

    let header_bottom = 78 + legend_height;
    let mut content_height: u32 = 0;
    for row in &thermal.rows {
        if row.available {
            let bars_h = (row.cells.len().max(1) as u32) * 26;
            content_height += 32 + bars_h + 16;
        } else {
            content_height += 62;
        }
    }
    let height = (header_bottom + content_height + 44).max(260);
    let title = tr(lang, "Hardware Temperature Comparison").to_string();
    let subtitle = format!(
        "{} | {}",
        trf(
            lang,
            "Baseline anchor: {0}",
            &[&input.report.baseline_label]
        ),
        tr(lang, "Peak and average per batch. Lower is better.")
    );

    let mut svg = begin_svg(CHART_WIDTH, height, &pal);
    write_chart_header(&mut svg, &title, &subtitle, &pal);
    write_legend_rows(&mut svg, &legend_rows, 30.0, 78.0, &pal, lang);

    let mut y = header_bottom as f64 + 6.0;
    for row in &thermal.rows {
        let comp_name = tr(lang, row.component.label());
        if !row.available {
            let group_h = 50.0;
            let _ = writeln!(
                svg,
                r#"  <rect x="24" y="{y:.1}" width="912" height="{group_h:.1}" rx="8" fill="{}" stroke="{}" stroke-width="1"/>"#,
                pal.card_bg, pal.border
            );
            let _ = writeln!(
                svg,
                r#"  <text x="38" y="{:.1}" fill="{}" font-family="{FONT_STACK}" font-size="13" font-weight="700">{}</text>"#,
                y + 20.0,
                pal.text_primary,
                escape_xml(comp_name)
            );
            let _ = writeln!(
                svg,
                r#"  <text x="922" y="{:.1}" text-anchor="end" fill="{}" font-family="{FONT_STACK}" font-size="11">{}</text>"#,
                y + 20.0,
                pal.text_muted,
                escape_xml(tr(lang, "No sensor"))
            );
            let hint = truncate_display_width(tr(lang, missing_sensor_hint(row.component)), 118);
            let _ = writeln!(
                svg,
                r#"  <text x="38" y="{:.1}" fill="{}" font-family="{FONT_STACK}" font-size="11">{}</text>"#,
                y + 39.0,
                pal.text_muted,
                escape_xml(&hint)
            );
            y += group_h + 12.0;
            continue;
        }

        let group_h = 30.0 + (row.cells.len().max(1) as f64) * 26.0 + 6.0;
        let _ = writeln!(
            svg,
            r#"  <rect x="24" y="{y:.1}" width="912" height="{group_h:.1}" rx="8" fill="{}" stroke="{}" stroke-width="1"/>"#,
            pal.card_bg, pal.border
        );
        let header_y = y + 20.0;
        let _ = writeln!(
            svg,
            r#"  <text x="38" y="{header_y:.1}" fill="{}" font-family="{FONT_STACK}" font-size="13" font-weight="700">{}</text>"#,
            pal.text_primary,
            escape_xml(comp_name)
        );
        let scale_note = format!("{:.0}-{:.0} °C", row.scale_min_c, row.scale_max_c);
        let _ = writeln!(
            svg,
            r#"  <text x="922" y="{header_y:.1}" text-anchor="end" fill="{}" font-family="{FONT_STACK}" font-size="11">{}</text>"#,
            pal.text_muted,
            escape_xml(&scale_note)
        );

        let mut bar_y = y + 34.0;
        for cell in &row.cells {
            let label = truncate_display_width(&cell.batch_label, 28);
            let text_y = bar_y + 12.0;
            let _ = writeln!(
                svg,
                r#"  <text x="38" y="{text_y:.1}" fill="{}" font-family="{FONT_STACK}" font-size="11.5">{}</text>"#,
                pal.text_secondary,
                escape_xml(&label)
            );

            let track_x = 248.0;
            let track_w = 376.0;
            let bar_h = 15.0;
            let color = hex_color(cell.color_hex);

            let _ = writeln!(
                svg,
                r#"  <rect x="{track_x:.1}" y="{bar_y:.1}" width="{track_w:.1}" height="{bar_h:.1}" rx="4" fill="{}"/>"#,
                pal.track_bg
            );
            if let Some(peak) = cell.peak_c {
                let frac = f64::from(row.bar_fraction(peak)).clamp(0.03, 1.0);
                let fill_w = (frac * track_w).max(6.0);
                let _ = writeln!(
                    svg,
                    r#"  <rect x="{track_x:.1}" y="{bar_y:.1}" width="{fill_w:.1}" height="{bar_h:.1}" rx="4" fill="{color}"/>"#,
                );
            }
            if let Some(avg) = cell.avg_c {
                let avg_x = track_x + f64::from(row.bar_fraction(avg)).clamp(0.02, 0.99) * track_w;
                let _ = writeln!(
                    svg,
                    r#"  <line x1="{avg_x:.1}" y1="{:.1}" x2="{avg_x:.1}" y2="{:.1}" stroke="{}" stroke-width="2"/>"#,
                    bar_y + 1.5,
                    bar_y + bar_h - 1.5,
                    pal.bg
                );
            }

            let peak_text = cell
                .peak_c
                .map(|v| format!("{v:.1} °C"))
                .unwrap_or_else(|| tr(lang, "No sensor").to_string());
            let _ = writeln!(
                svg,
                r#"  <text x="638" y="{text_y:.1}" fill="{}" font-family="{FONT_STACK}" font-size="11.5" font-weight="600">{}</text>"#,
                if cell.peak_c.is_some() {
                    pal.text_primary
                } else {
                    pal.text_muted
                },
                escape_xml(&peak_text)
            );

            let avg_text = cell
                .avg_c
                .map(|v| trf(lang, "Avg {0}", &[&format!("{v:.1} °C")]))
                .unwrap_or_default();
            let _ = writeln!(
                svg,
                r#"  <text x="726" y="{text_y:.1}" fill="{}" font-family="{FONT_STACK}" font-size="11">{}</text>"#,
                pal.text_muted,
                escape_xml(&avg_text)
            );

            let (delta_text, delta_color) = if cell.is_baseline && cell.peak_c.is_some() {
                (tr(lang, "Base").to_string(), pal.base_badge_fg)
            } else {
                match cell.delta_peak_c {
                    Some(d) if d < -THERMAL_NOISE_C => (format!("{d:+.1} °C"), pal.positive),
                    Some(d) if d > THERMAL_NOISE_C => (format!("{d:+.1} °C"), pal.negative),
                    Some(d) => (format!("{d:+.1} °C"), pal.text_muted),
                    None => ("—".to_string(), pal.text_muted),
                }
            };
            let _ = writeln!(
                svg,
                r#"  <text x="922" y="{text_y:.1}" text-anchor="end" fill="{delta_color}" font-family="{FONT_STACK}" font-size="11.5" font-weight="700">{}</text>"#,
                escape_xml(&delta_text)
            );

            bar_y += 26.0;
        }
        y += group_h + 12.0;
    }

    write_chart_footer(&mut svg, height, &pal, lang);
    svg.push_str("</svg>\n");

    Some(ChartArtifact {
        id: "thermal_comparison".to_string(),
        file_stem: "thermal_comparison".to_string(),
        title,
        svg,
        width: CHART_WIDTH,
        height,
    })
}

fn render_curve_line_svgs(input: &ReportInput<'_>, options: &ReportOptions) -> Vec<ChartArtifact> {
    let mut out = Vec::new();
    for wl in list_curve_workloads(input.batches) {
        let Some(model) = build_series_line_chart(input.batches, &wl.workload_id) else {
            continue;
        };
        let title = workload_name(options.lang, &model.workload_id, &model.title).to_string();
        let slug = sanitize_slug(&wl.workload_id);
        let file_stem = format!("line_{slug}");
        if let Some(artifact) =
            render_line_chart_svg(&model, &file_stem, &title, None, input, options)
        {
            out.push(artifact);
        }
    }
    out
}

fn render_telemetry_timeline_svgs(
    input: &ReportInput<'_>,
    options: &ReportOptions,
) -> Vec<ChartArtifact> {
    let Some(streams_map) = input.telemetry_streams else {
        return Vec::new();
    };
    let streams: Vec<(&BenchmarkBatch, &[TelemetrySample])> = input
        .batches
        .iter()
        .filter_map(|b| {
            streams_map
                .get(&b.id)
                .filter(|s| !s.is_empty())
                .map(|s| (b, s.as_slice()))
        })
        .collect();
    if streams.is_empty() {
        return Vec::new();
    }

    let mut out = Vec::new();
    let x_title = tr(options.lang, "Elapsed Time");
    for metric in list_available_telemetry_metrics(&streams, None) {
        let Some(model) = build_telemetry_timeline_chart(&streams, None, metric) else {
            continue;
        };
        let title = localized_telemetry_title(options.lang, metric).to_string();
        let slug = sanitize_slug(metric.id());
        let file_stem = format!("line_{slug}");
        if let Some(artifact) =
            render_line_chart_svg(&model, &file_stem, &title, Some(x_title), input, options)
        {
            out.push(artifact);
        }
    }
    out
}

fn localized_telemetry_title(lang: Lang, metric: TelemetryTimelineMetric) -> &'static str {
    tr(lang, metric.title())
}

fn render_line_chart_svg(
    model: &MultiBatchLineChartModel,
    file_stem: &str,
    title: &str,
    x_axis_title: Option<&str>,
    input: &ReportInput<'_>,
    options: &ReportOptions,
) -> Option<ChartArtifact> {
    if model.series.is_empty() || model.x_labels.is_empty() {
        return None;
    }

    let lang = options.lang;
    let pal = SvgPalette::for_theme(options.theme);
    let legend_items: Vec<(String, u32, bool)> = model
        .series
        .iter()
        .map(|s| {
            (
                s.batch_label.clone(),
                s.color_hex,
                s.batch_id == input.report.baseline_batch_id,
            )
        })
        .collect();
    let legend_rows = layout_legend_rows(&legend_items, 900.0);
    let legend_h = (legend_rows.len() as f64) * 24.0;

    let plot_left = 96.0;
    let plot_right = 924.0;
    let plot_top = 98.0 + legend_h;
    let plot_bottom = plot_top + 258.0;
    let height = (plot_bottom + 78.0).ceil() as u32;

    let unit = unit_label(lang, &model.unit_symbol);
    let subtitle = format!(
        "{} | {} ({})",
        subsystem_name(lang, model.subsystem),
        tr(lang, direction_hint(model.direction)),
        unit
    );

    let mut svg = begin_svg(CHART_WIDTH, height, &pal);
    write_chart_header(&mut svg, title, &subtitle, &pal);
    write_legend_rows(&mut svg, &legend_rows, 30.0, 76.0, &pal, lang);

    // Plot backdrop
    let _ = writeln!(
        svg,
        r#"  <rect x="{plot_left:.1}" y="{plot_top:.1}" width="{:.1}" height="{:.1}" rx="6" fill="{}" stroke="{}" stroke-width="1"/>"#,
        plot_right - plot_left,
        plot_bottom - plot_top,
        pal.card_bg,
        pal.border
    );

    // Y axis ticks & gridlines (clamp utilization % cleanly to 0..100).
    let (y_lo, y_hi) = if model.unit_symbol == "%" {
        (0.0, 100.0)
    } else {
        padded_linear_domain(model.y_min, model.y_max, 0.08, true)
    };
    let y_span = (y_hi - y_lo).max(1e-6);
    for step in 0..=4 {
        let frac = step as f64 / 4.0;
        let val = y_lo + y_span * frac;
        let py = plot_bottom - frac * (plot_bottom - plot_top);
        let _ = writeln!(
            svg,
            r#"  <line x1="{plot_left:.1}" y1="{py:.1}" x2="{plot_right:.1}" y2="{py:.1}" stroke="{}" stroke-width="1" stroke-dasharray="3,3"/>"#,
            pal.grid
        );
        let tick = format_axis_tick(val);
        let _ = writeln!(
            svg,
            r#"  <text x="{:.1}" y="{:.1}" text-anchor="end" fill="{}" font-family="{FONT_STACK}" font-size="11">{tick}</text>"#,
            plot_left - 10.0,
            py + 4.0,
            pal.text_muted
        );
    }

    // Y unit label above top-left corner
    let _ = writeln!(
        svg,
        r#"  <text x="{plot_left:.1}" y="{:.1}" fill="{}" font-family="{FONT_STACK}" font-size="11" font-weight="600">{}</text>"#,
        plot_top - 8.0,
        pal.text_secondary,
        escape_xml(&unit)
    );

    // X ticks (even spacing across x_labels with smart decimation)
    let x_count = model.x_labels.len();
    let plot_w = plot_right - plot_left;
    let x_for_idx = |idx: usize| -> f64 {
        if x_count <= 1 {
            plot_left + plot_w * 0.5
        } else {
            plot_left + (idx as f64 / (x_count - 1) as f64) * plot_w
        }
    };

    let stride = if x_count > 10 {
        (x_count as f64 / 8.0).ceil() as usize
    } else {
        1
    };
    for (idx, lbl) in model.x_labels.iter().enumerate() {
        let show = idx == 0 || idx + 1 == x_count || idx % stride == 0;
        if !show {
            continue;
        }
        // Avoid colliding the second-to-last label with the last label when decimated
        if stride > 1 && idx + 1 < x_count && (x_count - 1 - idx) < stride / 2 + 1 {
            continue;
        }
        let px = x_for_idx(idx);
        let _ = writeln!(
            svg,
            r#"  <line x1="{px:.1}" y1="{plot_bottom:.1}" x2="{px:.1}" y2="{:.1}" stroke="{}" stroke-width="1"/>"#,
            plot_bottom + 5.0,
            pal.border
        );
        let _ = writeln!(
            svg,
            r#"  <text x="{px:.1}" y="{:.1}" text-anchor="middle" fill="{}" font-family="{FONT_STACK}" font-size="11">{}</text>"#,
            plot_bottom + 20.0,
            pal.text_muted,
            escape_xml(lbl)
        );
    }

    if let Some(x_title) = x_axis_title {
        let _ = writeln!(
            svg,
            r#"  <text x="{:.1}" y="{:.1}" text-anchor="middle" fill="{}" font-family="{FONT_STACK}" font-size="11.5" font-weight="600">{}</text>"#,
            (plot_left + plot_right) * 0.5,
            plot_bottom + 38.0,
            pal.text_secondary,
            escape_xml(x_title)
        );
    }

    // Series smooth curves (monotone cubic for telemetry/soak) & markers
    let smooth_curve = model.workload_id.starts_with("telemetry.")
        || model.workload_id.starts_with("cpu.thermal_soak.");
    for series in &model.series {
        let color = hex_color(series.color_hex);
        let mut coords: Vec<(f64, f64)> = Vec::with_capacity(series.points.len());
        for pt in &series.points {
            let x_idx = model
                .x_labels
                .iter()
                .position(|l| l == &pt.x_label)
                .unwrap_or(0);
            let px = x_for_idx(x_idx);
            let py = plot_bottom - ((pt.y_value - y_lo) / y_span) * (plot_bottom - plot_top);
            coords.push((px, py));
        }

        if coords.len() >= 2 {
            let mut d = String::new();
            if smooth_curve && coords.len() >= 3 {
                let pts_f32: Vec<(f32, f32)> =
                    coords.iter().map(|&(x, y)| (x as f32, y as f32)).collect();
                let segs = monotone_cubic_segments(&pts_f32);
                let _ = write!(d, "M {:.1} {:.1}", pts_f32[0].0, pts_f32[0].1);
                for seg in segs {
                    let _ = write!(
                        d,
                        " C {:.1} {:.1}, {:.1} {:.1}, {:.1} {:.1}",
                        seg.c1.0, seg.c1.1, seg.c2.0, seg.c2.1, seg.p1.0, seg.p1.1
                    );
                }
            } else {
                for (i, (px, py)) in coords.iter().enumerate() {
                    if i == 0 {
                        let _ = write!(d, "M {px:.1} {py:.1}");
                    } else {
                        let _ = write!(d, " L {px:.1} {py:.1}");
                    }
                }
            }
            let _ = writeln!(
                svg,
                r#"  <path d="{d}" fill="none" stroke="{color}" stroke-width="2.5" stroke-linecap="round" stroke-linejoin="round"/>"#
            );
        }

        let show_all_dots = coords.len() <= 24;
        for (i, &(px, py)) in coords.iter().enumerate() {
            if show_all_dots || i == 0 || i + 1 == coords.len() {
                let _ = writeln!(
                    svg,
                    r#"  <circle cx="{px:.1}" cy="{py:.1}" r="3.6" fill="{color}" stroke="{}" stroke-width="1.2"/>"#,
                    pal.card_bg
                );
            }
        }
    }

    write_chart_footer(&mut svg, height, &pal, lang);
    svg.push_str("</svg>\n");

    Some(ChartArtifact {
        id: file_stem.to_string(),
        file_stem: file_stem.to_string(),
        title: title.to_string(),
        svg,
        width: CHART_WIDTH,
        height,
    })
}

fn render_efficiency_scatter_svg(
    input: &ReportInput<'_>,
    options: &ReportOptions,
) -> Option<ChartArtifact> {
    let (mut model, x_axis) = select_best_scatter_model(input)?;
    align_scatter_with_report(&mut model, input);

    let plotted: Vec<(f64, f64, &crate::EfficiencyScatterPoint)> = model
        .points
        .iter()
        .filter_map(|pt| {
            let x = x_axis.extract(pt)?;
            (x.is_finite() && pt.normalized_score.is_finite()).then_some((
                x,
                pt.normalized_score,
                pt,
            ))
        })
        .collect();
    if plotted.is_empty() {
        return None;
    }

    let lang = options.lang;
    let pal = SvgPalette::for_theme(options.theme);
    let height: u32 = 480;
    let wl_title = workload_name(lang, &model.workload_id, &model.title);
    let title = format!("{} — {wl_title}", tr(lang, "Efficiency & Thermal Scatter"));
    let x_axis_label = tr(lang, x_axis.label());
    let subtitle = format!("{} vs {x_axis_label}", tr(lang, "Normalized Score"));

    let plot_left = 96.0;
    let plot_right = 924.0;
    let plot_top = 104.0;
    let plot_bottom = 392.0;

    let mut x_min = f64::INFINITY;
    let mut x_max = f64::NEG_INFINITY;
    let mut y_min = f64::INFINITY;
    let mut y_max = f64::NEG_INFINITY;
    for &(x, y, _) in &plotted {
        x_min = x_min.min(x);
        x_max = x_max.max(x);
        y_min = y_min.min(y);
        y_max = y_max.max(y);
    }
    let (x_lo, x_hi) = padded_linear_domain(x_min, x_max, 0.16, true);
    let (y_lo, y_hi) = padded_linear_domain(y_min, y_max, 0.16, true);
    let x_span = (x_hi - x_lo).max(1e-6);
    let y_span = (y_hi - y_lo).max(1e-6);

    let mut svg = begin_svg(CHART_WIDTH, height, &pal);
    write_chart_header(&mut svg, &title, &subtitle, &pal);

    // Plot area card
    let _ = writeln!(
        svg,
        r#"  <rect x="{plot_left:.1}" y="{plot_top:.1}" width="{:.1}" height="{:.1}" rx="8" fill="{}" stroke="{}" stroke-width="1"/>"#,
        plot_right - plot_left,
        plot_bottom - plot_top,
        pal.card_bg,
        pal.border
    );

    // Sweet spot badge placed cleanly in top-right header (never obstructs top-left data points)
    let sweet_text = match x_axis {
        ScatterXAxis::AvgPowerW => tr(lang, "Sweet Spot: Higher Score, Lower Power"),
        ScatterXAxis::PeakTempC => tr(lang, "Sweet Spot: Higher Score, Lower Temp"),
    };
    let sweet_w = (display_width_units(sweet_text) as f64 * 6.8 + 42.0).clamp(210.0, 340.0);
    let sweet_h = 30.0;
    let sweet_x = plot_right - sweet_w;
    let sweet_y = 28.0;
    let _ = writeln!(
        svg,
        r#"  <rect x="{sweet_x:.1}" y="{sweet_y:.1}" width="{sweet_w:.1}" height="{sweet_h:.1}" rx="6" fill="{}" fill-opacity="0.80" stroke="{}" stroke-width="1"/>"#,
        pal.sweet_fill, pal.sweet_stroke
    );
    let _ = writeln!(
        svg,
        r#"  <text x="{:.1}" y="{:.1}" text-anchor="middle" fill="{}" font-family="{FONT_STACK}" font-size="11.5" font-weight="600">↖ {}</text>"#,
        sweet_x + sweet_w * 0.5,
        sweet_y + 19.5,
        pal.positive,
        escape_xml(sweet_text)
    );

    // Subtle directional watermark in top-left quadrant of the plot area
    let _ = writeln!(
        svg,
        r#"  <polygon points="{:.1},{:.1} {:.1},{:.1} {:.1},{:.1}" fill="{}" fill-opacity="0.10"/>"#,
        plot_left + 1.0,
        plot_top + 1.0,
        plot_left + 96.0,
        plot_top + 1.0,
        plot_left + 1.0,
        plot_top + 76.0,
        pal.sweet_stroke
    );

    // Gridlines & ticks
    for step in 0..=4 {
        let frac = step as f64 / 4.0;
        let y_val = y_lo + y_span * frac;
        let py = plot_bottom - frac * (plot_bottom - plot_top);
        let _ = writeln!(
            svg,
            r#"  <line x1="{plot_left:.1}" y1="{py:.1}" x2="{plot_right:.1}" y2="{py:.1}" stroke="{}" stroke-width="1" stroke-dasharray="3,3"/>"#,
            pal.grid
        );
        let _ = writeln!(
            svg,
            r#"  <text x="{:.1}" y="{:.1}" text-anchor="end" fill="{}" font-family="{FONT_STACK}" font-size="11">{}</text>"#,
            plot_left - 10.0,
            py + 4.0,
            pal.text_muted,
            format_points_number(y_val)
        );

        let x_val = x_lo + x_span * frac;
        let px = plot_left + frac * (plot_right - plot_left);
        let _ = writeln!(
            svg,
            r#"  <line x1="{px:.1}" y1="{plot_top:.1}" x2="{px:.1}" y2="{plot_bottom:.1}" stroke="{}" stroke-width="1" stroke-dasharray="3,3"/>"#,
            pal.grid
        );
        let _ = writeln!(
            svg,
            r#"  <text x="{px:.1}" y="{:.1}" text-anchor="middle" fill="{}" font-family="{FONT_STACK}" font-size="11">{}</text>"#,
            plot_bottom + 18.0,
            pal.text_muted,
            format_axis_tick(x_val)
        );
    }

    // Axis titles
    let _ = writeln!(
        svg,
        r#"  <text x="{plot_left:.1}" y="{:.1}" fill="{}" font-family="{FONT_STACK}" font-size="11" font-weight="600">{} ({})</text>"#,
        plot_top - 8.0,
        pal.text_secondary,
        escape_xml(tr(lang, "Normalized Score")),
        escape_xml(tr(lang, "pts"))
    );
    let _ = writeln!(
        svg,
        r#"  <text x="{:.1}" y="{:.1}" text-anchor="middle" fill="{}" font-family="{FONT_STACK}" font-size="11.5" font-weight="600">{}</text>"#,
        (plot_left + plot_right) * 0.5,
        plot_bottom + 38.0,
        pal.text_secondary,
        escape_xml(x_axis_label)
    );

    // Scatter points + annotations
    let pts_unit = tr(lang, "pts");
    for (idx, &(x_val, y_val, pt)) in plotted.iter().enumerate() {
        let px = plot_left + ((x_val - x_lo) / x_span) * (plot_right - plot_left);
        let py = plot_bottom - ((y_val - y_lo) / y_span) * (plot_bottom - plot_top);
        let color = hex_color(pt.color_hex);

        let _ = writeln!(
            svg,
            r#"  <circle cx="{px:.1}" cy="{py:.1}" r="11" fill="{color}" fill-opacity="0.20"/>"#
        );
        let _ = writeln!(
            svg,
            r#"  <circle cx="{px:.1}" cy="{py:.1}" r="6.5" fill="{color}" stroke="{}" stroke-width="2"/>"#,
            pal.bg
        );

        let place_left = px > plot_right - 220.0;
        let label_x = if place_left { px - 13.0 } else { px + 13.0 };
        let anchor = if place_left { "end" } else { "start" };
        let y_shift = if py < plot_top + 60.0 {
            16.0
        } else if idx % 2 == 1 {
            12.0
        } else {
            -6.0
        };
        let batch_lbl = truncate_display_width(&pt.batch_label, 28);
        let detail = if let Some(ppw) = pt.perf_per_watt {
            format!(
                "{} | {x_val:.1} {} | {ppw:.2} {pts_unit}/W",
                format_points(lang, pt.normalized_score),
                x_axis.unit_symbol()
            )
        } else {
            format!(
                "{} | {x_val:.1} {}",
                format_points(lang, pt.normalized_score),
                x_axis.unit_symbol()
            )
        };
        let _ = writeln!(
            svg,
            r#"  <text x="{label_x:.1}" y="{:.1}" text-anchor="{anchor}" fill="{}" font-family="{FONT_STACK}" font-size="11.5" font-weight="600">{}</text>"#,
            py + y_shift,
            pal.text_primary,
            escape_xml(&batch_lbl)
        );
        let _ = writeln!(
            svg,
            r#"  <text x="{label_x:.1}" y="{:.1}" text-anchor="{anchor}" fill="{}" font-family="{FONT_STACK}" font-size="10.5">{}</text>"#,
            py + y_shift + 14.0,
            pal.text_muted,
            escape_xml(&detail)
        );
    }

    write_chart_footer(&mut svg, height, &pal, lang);
    svg.push_str("</svg>\n");

    Some(ChartArtifact {
        id: "efficiency_scatter".to_string(),
        file_stem: "efficiency_scatter".to_string(),
        title,
        svg,
        width: CHART_WIDTH,
        height,
    })
}

fn select_best_scatter_model(
    input: &ReportInput<'_>,
) -> Option<(EfficiencyScatterModel, ScatterXAxis)> {
    let candidates = list_scatter_workloads(input.batches);
    let mut best_power: Option<(usize, u8, EfficiencyScatterModel)> = None;
    let mut best_temp: Option<(usize, u8, EfficiencyScatterModel)> = None;

    for cand in candidates {
        let Some(model) = build_efficiency_scatter(input.batches, &cand.workload_id) else {
            continue;
        };
        let sub_prio = match model.subsystem {
            Subsystem::Cpu => 3,
            Subsystem::Gpu => 2,
            Subsystem::Memory => 1,
            _ => 0,
        };
        let power_cnt = model
            .points
            .iter()
            .filter(|p| p.avg_power_w.is_some())
            .count();
        if power_cnt > 0 {
            let better = best_power
                .as_ref()
                .is_none_or(|(c, p, _)| (power_cnt, sub_prio) > (*c, *p));
            if better {
                best_power = Some((power_cnt, sub_prio, model.clone()));
            }
        }
        let temp_cnt = model
            .points
            .iter()
            .filter(|p| p.peak_temp_c.is_some())
            .count();
        if temp_cnt > 0 {
            let better = best_temp
                .as_ref()
                .is_none_or(|(c, p, _)| (temp_cnt, sub_prio) > (*c, *p));
            if better {
                best_temp = Some((temp_cnt, sub_prio, model));
            }
        }
    }

    if let Some((_, _, model)) = best_power {
        Some((model, ScatterXAxis::AvgPowerW))
    } else {
        best_temp.map(|(_, _, model)| (model, ScatterXAxis::PeakTempC))
    }
}

fn align_scatter_with_report(model: &mut EfficiencyScatterModel, input: &ReportInput<'_>) {
    let Some(row) = input
        .report
        .rows
        .iter()
        .find(|r| r.workload_id == model.workload_id)
    else {
        return;
    };
    let mut score_min = f64::INFINITY;
    let mut score_max = f64::NEG_INFINITY;
    for pt in &mut model.points {
        if let Some(entry) = row.entries.iter().find(|e| e.batch_id == pt.batch_id) {
            pt.normalized_score = entry.normalized_score;
            pt.perf_per_watt = entry.perf_per_watt;
        }
        score_min = score_min.min(pt.normalized_score);
        score_max = score_max.max(pt.normalized_score);
    }
    if score_min.is_finite() && score_max.is_finite() {
        model.score_min = score_min;
        model.score_max = score_max;
    }
}

fn begin_svg(width: u32, height: u32, pal: &SvgPalette) -> String {
    let mut svg = String::with_capacity(4096);
    let _ = writeln!(
        svg,
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="{width}" height="{height}" viewBox="0 0 {width} {height}">"#
    );
    let _ = writeln!(
        svg,
        r#"  <rect width="{width}" height="{height}" fill="{}"/>"#,
        pal.bg
    );
    svg
}

fn write_chart_header(svg: &mut String, title: &str, subtitle: &str, pal: &SvgPalette) {
    let _ = writeln!(
        svg,
        r#"  <text x="28" y="38" fill="{}" font-family="{FONT_STACK}" font-size="20" font-weight="700">{}</text>"#,
        pal.text_primary,
        escape_xml(title)
    );
    let _ = writeln!(
        svg,
        r#"  <text x="28" y="59" fill="{}" font-family="{FONT_STACK}" font-size="12">{}</text>"#,
        pal.text_muted,
        escape_xml(subtitle)
    );
}

fn write_chart_footer(svg: &mut String, height: u32, pal: &SvgPalette, lang: Lang) {
    let footer_y = height.saturating_sub(14);
    let _ = writeln!(
        svg,
        r#"  <text x="932" y="{footer_y}" text-anchor="end" fill="{}" font-family="{FONT_STACK}" font-size="10.5">{} | {BASELINE_VERSION}</text>"#,
        pal.text_muted,
        escape_xml(tr(lang, "Generated by Caliper"))
    );
}

fn collect_batch_legend(input: &ReportInput<'_>) -> Vec<(String, u32, bool)> {
    input
        .batches
        .iter()
        .enumerate()
        .map(|(idx, b)| {
            (
                b.label.clone(),
                BATCH_PALETTE_HEX[idx % BATCH_PALETTE_HEX.len()],
                b.id == input.report.baseline_batch_id,
            )
        })
        .collect()
}

struct LegendChip {
    label: String,
    color_hex: u32,
    is_base: bool,
    width: f64,
}

fn layout_legend_rows(items: &[(String, u32, bool)], max_row_width: f64) -> Vec<Vec<LegendChip>> {
    let mut rows: Vec<Vec<LegendChip>> = Vec::new();
    let mut cur_row: Vec<LegendChip> = Vec::new();
    let mut cur_w = 0.0;

    for (label, color_hex, is_base) in items {
        let short = truncate_display_width(label, 34);
        let units = display_width_units(&short) + if *is_base { 8 } else { 0 };
        let chip_w = 24.0 + units as f64 * 6.8 + 18.0;
        if !cur_row.is_empty() && cur_w + chip_w > max_row_width {
            rows.push(cur_row);
            cur_row = Vec::new();
            cur_w = 0.0;
        }
        cur_w += chip_w;
        cur_row.push(LegendChip {
            label: short,
            color_hex: *color_hex,
            is_base: *is_base,
            width: chip_w,
        });
    }
    if !cur_row.is_empty() {
        rows.push(cur_row);
    }
    rows
}

fn write_legend_rows(
    svg: &mut String,
    rows: &[Vec<LegendChip>],
    start_x: f64,
    start_y: f64,
    pal: &SvgPalette,
    lang: Lang,
) {
    let mut y = start_y;
    for row in rows {
        let mut x = start_x;
        for chip in row {
            let color = hex_color(chip.color_hex);
            let _ = writeln!(
                svg,
                r#"  <rect x="{x:.1}" y="{:.1}" width="11" height="11" rx="2.5" fill="{color}"/>"#,
                y - 9.5
            );
            let text = if chip.is_base {
                format!("{} [{}]", chip.label, tr(lang, "Base"))
            } else {
                chip.label.clone()
            };
            let _ = writeln!(
                svg,
                r#"  <text x="{:.1}" y="{y:.1}" fill="{}" font-family="{FONT_STACK}" font-size="11.5">{}</text>"#,
                x + 16.0,
                if chip.is_base {
                    pal.text_primary
                } else {
                    pal.text_secondary
                },
                escape_xml(&text)
            );
            x += chip.width;
        }
        y += 24.0;
    }
}

fn polygon_points(
    cx: f64,
    cy: f64,
    radius: f64,
    n: usize,
    index_map: impl Fn(usize) -> usize,
) -> String {
    let mut out = String::new();
    for i in 0..n {
        let idx = index_map(i);
        let angle = -PI / 2.0 + (2.0 * PI * idx as f64) / n as f64;
        let x = cx + radius * angle.cos();
        let y = cy + radius * angle.sin();
        if !out.is_empty() {
            out.push(' ');
        }
        let _ = write!(out, "{x:.1},{y:.1}");
    }
    out
}

fn hex_color(rgb: u32) -> String {
    format!("#{:06X}", rgb & 0x00FF_FFFF)
}

fn display_width_units(text: &str) -> usize {
    text.chars().map(|c| if c.is_ascii() { 1 } else { 2 }).sum()
}

fn truncate_display_width(text: &str, max_units: usize) -> String {
    if display_width_units(text) <= max_units {
        return text.to_string();
    }
    let mut out = String::new();
    let mut used = 0;
    for ch in text.chars() {
        let w = if ch.is_ascii() { 1 } else { 2 };
        if used + w + 2 > max_units {
            break;
        }
        out.push(ch);
        used += w;
    }
    out.push('…');
    out
}

fn sanitize_slug(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut prev_sep = false;
    for ch in raw.chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch.to_ascii_lowercase());
            prev_sep = false;
        } else if !prev_sep && !out.is_empty() {
            out.push('_');
            prev_sep = true;
        }
    }
    while out.ends_with('_') {
        out.pop();
    }
    if out.is_empty() {
        "chart".to_string()
    } else {
        out
    }
}

/// Strictly escapes special characters for XML text nodes and attribute values.
pub(crate) fn escape_xml(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for ch in raw.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            _ => out.push(ch),
        }
    }
    out
}
