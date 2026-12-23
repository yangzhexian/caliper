use super::{
    ReportInput, ReportOptions, alert_severity_label, batch_baseline_label,
    batch_display_scenario_localized, build_report_thermal_model, collect_hardware_diffs,
    collect_report_alerts, diff_severity_label, find_baseline_batch, find_batch,
    format_verification, has_any_efficiency_telemetry, lookup_verification,
    reference_platform_summary, resolve_baseline_summary, resolve_generated_at,
    resolve_scenario_summary, resolve_title, thermal_source_label,
};
use crate::batches::DiffSeverity;
use crate::i18n::{
    Lang, format_points, format_points_number, hardware_field_name, hardware_value,
    localize_display_value, subsystem_name, tr, workload_name,
};
use crate::thermal::{THERMAL_NOISE_C, missing_sensor_hint};
use crate::{BarSeriesItem, GroupedBarChartModel, build_stable_grouped_bar_chart};
use caliper_core::{Significance, hardware_fingerprint_entries};
use std::fmt::Write;

pub(crate) fn render_markdown(
    input: &ReportInput<'_>,
    options: &ReportOptions,
    chart_refs: &[(String, String)],
) -> String {
    let lang = options.lang;
    let title = resolve_title(options);
    let generated_at = resolve_generated_at(options);
    let scenario_summary = resolve_scenario_summary(input.batches, lang);
    let (baseline_ver_summary, _) = resolve_baseline_summary(input.batches, lang);
    let ref_profile = reference_platform_summary(lang);
    let grouped = build_stable_grouped_bar_chart(input.report, input.batches);

    let mut out = String::with_capacity(4096);
    let _ = writeln!(out, "# {title}\n");
    let _ = writeln!(out, "- **{}**: `{generated_at}`", tr(lang, "Generated At"));
    let _ = writeln!(
        out,
        "- **{}**: {scenario_summary}",
        tr(lang, "Scenario / Preset")
    );
    let _ = writeln!(
        out,
        "- **{}**: `{baseline_ver_summary}`",
        tr(lang, "Baseline Version")
    );
    let _ = writeln!(
        out,
        "- **{}**: {ref_profile}",
        tr(lang, "Reference Platform")
    );
    let _ = writeln!(
        out,
        "- **{}**: {} (`{}`)",
        tr(lang, "Baseline Anchor"),
        input.report.baseline_label,
        input.report.baseline_batch_id
    );
    out.push('\n');

    write_alerts_section(&mut out, input, lang);
    write_overview_section(&mut out, input, lang);
    write_hardware_diff_section(&mut out, input, lang);
    write_workload_results_section(&mut out, input, &grouped, lang);
    write_thermal_monitoring_section(&mut out, input, lang);
    write_efficiency_section(&mut out, &grouped, lang);
    write_charts_section(&mut out, chart_refs, lang);

    out
}

fn write_alerts_section(out: &mut String, input: &ReportInput<'_>, lang: Lang) {
    let alerts = collect_report_alerts(input, lang);
    if alerts.is_empty() {
        return;
    }
    let _ = writeln!(out, "## {}\n", tr(lang, "Alerts & Advisories"));
    for alert in alerts {
        let prefix = alert_severity_label(alert.severity, lang);
        let _ = writeln!(out, "> **[{prefix}]** {}", alert.message);
    }
    out.push('\n');
}

fn write_overview_section(out: &mut String, input: &ReportInput<'_>, lang: Lang) {
    let _ = writeln!(
        out,
        "## {}\n",
        tr(lang, "Batch Overview & Composite Scores")
    );
    let _ = writeln!(
        out,
        "| {} | {} | {} | {} | {} | {} | {} |",
        tr(lang, "Batch"),
        tr(lang, "Scenario / Preset"),
        tr(lang, "Composite Score"),
        tr(lang, "Delta"),
        tr(lang, "Baseline Version"),
        tr(lang, "Tags"),
        tr(lang, "Notes")
    );
    let _ = writeln!(out, "| :--- | :--- | ---: | ---: | :--- | :--- | :--- |");

    for (batch_id, batch_label, score, delta) in &input.report.composite_deltas {
        let is_base = batch_id == &input.report.baseline_batch_id;
        let batch_cell = if is_base {
            format!("**{}** [{}]", escape_md_cell(batch_label), tr(lang, "Base"))
        } else {
            escape_md_cell(batch_label)
        };
        let batch_opt = find_batch(input.batches, batch_id);
        let scenario_cell = batch_opt
            .map(|b| escape_md_cell(&batch_display_scenario_localized(b, lang)))
            .unwrap_or_else(|| "—".to_string());
        let score_cell = score
            .map(|v| format_points(lang, v))
            .unwrap_or_else(|| "—".to_string());
        let delta_cell = if is_base {
            tr(lang, "Base").to_string()
        } else {
            delta
                .map(|d| format!("{d:+.2}%"))
                .unwrap_or_else(|| "—".to_string())
        };
        let baseline_cell = batch_opt
            .map(|b| escape_md_cell(&batch_baseline_label(b, lang)))
            .unwrap_or_else(|| "—".to_string());
        let tags_cell = batch_opt
            .filter(|b| !b.tags.is_empty())
            .map(|b| escape_md_cell(&b.tags.join(", ")))
            .unwrap_or_else(|| "—".to_string());
        let notes_cell = batch_opt
            .map(|b| b.notes.trim())
            .filter(|n| !n.is_empty())
            .map(escape_md_cell)
            .unwrap_or_else(|| "—".to_string());

        let _ = writeln!(
            out,
            "| {batch_cell} | {scenario_cell} | {score_cell} | {delta_cell} | {baseline_cell} | {tags_cell} | {notes_cell} |"
        );
    }
    out.push('\n');
}

fn write_hardware_diff_section(out: &mut String, input: &ReportInput<'_>, lang: Lang) {
    let _ = writeln!(out, "## {}\n", tr(lang, "Hardware Environment Diff"));
    let diffs = collect_hardware_diffs(input);
    let any_changed = diffs
        .iter()
        .any(|(_, summary)| !summary.is_controlled_match());

    if !any_changed {
        let _ = writeln!(
            out,
            "> **{}** — {}\n",
            tr(lang, "Controlled A/B Valid"),
            tr(
                lang,
                "All 10 hardware and system environment fingerprint fields match identically across compared batches — controlled A/B comparison valid."
            )
        );
        let base = find_baseline_batch(input);
        let entries = hardware_fingerprint_entries(&base.hardware);
        let _ = writeln!(
            out,
            "| {} | {} |",
            tr(lang, "Field"),
            tr(lang, "Shared Hardware Profile")
        );
        let _ = writeln!(out, "| :--- | :--- |");
        for (field, value) in entries {
            let _ = writeln!(
                out,
                "| {} | {} |",
                escape_md_cell(hardware_field_name(lang, field)),
                escape_md_cell(&hardware_value(lang, &value))
            );
        }
        out.push('\n');
        return;
    }

    let _ = writeln!(
        out,
        "| {} | {} | {} | {} | {} |",
        tr(lang, "Target Batch"),
        tr(lang, "Severity"),
        tr(lang, "Field"),
        tr(lang, "Baseline Value"),
        tr(lang, "Target Value")
    );
    let _ = writeln!(out, "| :--- | :---: | :--- | :--- | :--- |");

    for (target, summary) in diffs {
        for row in summary.visible_rows(true) {
            let sev_text = diff_severity_label(row.severity, lang);
            let severity_label = match row.severity {
                DiffSeverity::Critical => format!("**{sev_text}**"),
                DiffSeverity::Warning | DiffSeverity::Info => sev_text.to_string(),
            };
            let _ = writeln!(
                out,
                "| {} | {} | {} | {} | {} |",
                escape_md_cell(&target.label),
                severity_label,
                escape_md_cell(hardware_field_name(lang, &row.field)),
                escape_md_cell(&hardware_value(lang, &row.baseline_value)),
                escape_md_cell(&hardware_value(lang, &row.target_value)),
            );
        }
    }
    out.push('\n');
}

fn write_workload_results_section(
    out: &mut String,
    input: &ReportInput<'_>,
    grouped: &GroupedBarChartModel,
    lang: Lang,
) {
    let _ = writeln!(out, "## {}\n", tr(lang, "Per-Workload Benchmark Results"));
    let _ = writeln!(
        out,
        "| {} | {} | {} | {} | {} | {} | {} | {} |",
        tr(lang, "Subsystem"),
        tr(lang, "Workload"),
        tr(lang, "Batch"),
        tr(lang, "Raw Value"),
        tr(lang, "Score"),
        tr(lang, "Delta"),
        tr(lang, "CV"),
        tr(lang, "Verification")
    );
    let _ = writeln!(
        out,
        "| :--- | :--- | :--- | ---: | ---: | ---: | ---: | :---: |"
    );

    for row in &grouped.rows {
        let sub_name = escape_md_cell(subsystem_name(lang, row.subsystem));
        let wl_name = escape_md_cell(workload_name(lang, &row.workload_id, &row.title));
        for bar in &row.bars {
            let batch_label = if bar.significance == Significance::Baseline {
                format!("**{}**", escape_md_cell(&bar.batch_label))
            } else {
                escape_md_cell(&bar.batch_label)
            };
            let raw_val = escape_md_cell(&localize_display_value(lang, &bar.display_value));
            let score_val = format_points(lang, bar.normalized_score);
            let delta_val = format_bar_delta_md(bar, row.baseline_present, lang);
            let cv_val = format!("{:.2}%", bar.cv_percent);
            let verify_status = lookup_verification(input.batches, &bar.batch_id, &row.workload_id);
            let verify_val = format_verification(verify_status, lang);

            let _ = writeln!(
                out,
                "| {sub_name} | {wl_name} | {batch_label} | {raw_val} | {score_val} | {delta_val} | {cv_val} | {verify_val} |"
            );
        }
    }
    out.push('\n');
}

fn format_bar_delta_md(bar: &BarSeriesItem, baseline_present: bool, lang: Lang) -> String {
    if !baseline_present {
        return "—".to_string();
    }
    match bar.significance {
        Significance::Baseline => tr(lang, "Base").to_string(),
        Significance::Improved => format!("**{:+.2}%**", bar.delta_percent),
        Significance::Regressed => format!("{:+.2}%", bar.delta_percent),
        Significance::WithinNoise => format!("{:+.2}%", bar.delta_percent),
    }
}

fn write_thermal_monitoring_section(out: &mut String, input: &ReportInput<'_>, lang: Lang) {
    let thermal = build_report_thermal_model(input);
    if thermal.is_empty() {
        return;
    }

    let _ = writeln!(out, "## {}\n", tr(lang, "Hardware Temperature Monitoring"));
    let _ = writeln!(
        out,
        "| {} | {} | {} | {} | {} | {} | {} |",
        tr(lang, "Component"),
        tr(lang, "Batch"),
        tr(lang, "Peak Temp (°C)"),
        tr(lang, "Avg Temp (°C)"),
        tr(lang, "Peak Delta"),
        tr(lang, "Avg Delta"),
        tr(lang, "Data Source")
    );
    let _ = writeln!(out, "| :--- | :--- | ---: | ---: | ---: | ---: | :--- |");

    let mut missing_notes = Vec::new();
    for row in &thermal.rows {
        let comp = tr(lang, row.component.label());
        if !row.available {
            missing_notes.push((comp, tr(lang, missing_sensor_hint(row.component))));
            continue;
        }
        for cell in &row.cells {
            let batch_label = if cell.is_baseline {
                format!("**{}**", escape_md_cell(&cell.batch_label))
            } else {
                escape_md_cell(&cell.batch_label)
            };
            let peak = cell
                .peak_c
                .map(|v| format!("{v:.1} °C"))
                .unwrap_or_else(|| "—".to_string());
            let avg = cell
                .avg_c
                .map(|v| format!("{v:.1} °C"))
                .unwrap_or_else(|| "—".to_string());
            let peak_delta = if cell.is_baseline && cell.peak_c.is_some() {
                tr(lang, "Base").to_string()
            } else {
                match cell.delta_peak_c {
                    Some(d) if d < -THERMAL_NOISE_C => format!("**{d:+.1} °C**"),
                    Some(d) => format!("{d:+.1} °C"),
                    None => "—".to_string(),
                }
            };
            let avg_delta = if cell.is_baseline && cell.avg_c.is_some() {
                tr(lang, "Base").to_string()
            } else {
                cell.delta_avg_c
                    .map(|d| format!("{d:+.1} °C"))
                    .unwrap_or_else(|| "—".to_string())
            };
            let source = thermal_source_label(cell.source, lang);
            let _ = writeln!(
                out,
                "| {} | {batch_label} | {peak} | {avg} | {peak_delta} | {avg_delta} | {} |",
                escape_md_cell(comp),
                escape_md_cell(source)
            );
        }
    }
    out.push('\n');
    if thermal.has_steady_state() {
        let _ = writeln!(
            out,
            "### {}\n",
            tr(lang, "Steady-State Thermal Balance (Final 1/3)")
        );
        let _ = writeln!(
            out,
            "| {} | {} | {} | {} | {} | {} | {} | {} | {} | {} |",
            tr(lang, "Component"),
            tr(lang, "Batch"),
            tr(lang, "Steady Temp (°C)"),
            tr(lang, "Steady Temp Delta"),
            tr(lang, "Steady Power (W)"),
            tr(lang, "Steady Power Delta"),
            tr(lang, "Steady Eff. Clock (MHz)"),
            tr(lang, "Clock Delta"),
            tr(lang, "TTI (%)"),
            tr(lang, "CCD Temp Delta")
        );
        let _ = writeln!(
            out,
            "| :--- | :--- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |"
        );
        for row in &thermal.rows {
            if !row.has_steady_state() {
                continue;
            }
            let comp = escape_md_cell(tr(lang, row.component.label()));
            for cell in &row.cells {
                if !cell.has_steady_state() {
                    continue;
                }
                let batch_label = if cell.is_baseline {
                    format!("**{}**", escape_md_cell(&cell.batch_label))
                } else {
                    escape_md_cell(&cell.batch_label)
                };
                let st = cell
                    .steady_temp_c
                    .map(|v| format!("{v:.1} °C"))
                    .unwrap_or_else(|| "—".to_string());
                let st_d = if cell.is_baseline && cell.steady_temp_c.is_some() {
                    tr(lang, "Base").to_string()
                } else {
                    match cell.delta_steady_temp_c {
                        Some(d) if d < -THERMAL_NOISE_C => format!("**{d:+.1} °C**"),
                        Some(d) => format!("{d:+.1} °C"),
                        None => "—".to_string(),
                    }
                };
                let sp = cell
                    .steady_power_w
                    .map(|v| format!("{v:.1} W"))
                    .unwrap_or_else(|| "—".to_string());
                let sp_d = if cell.is_baseline && cell.steady_power_w.is_some() {
                    tr(lang, "Base").to_string()
                } else {
                    cell.delta_steady_power_w
                        .map(|d| format!("{d:+.1} W"))
                        .unwrap_or_else(|| "—".to_string())
                };
                let sc = cell
                    .steady_clock_mhz
                    .map(|v| format!("{v:.0} MHz"))
                    .unwrap_or_else(|| "—".to_string());
                let sc_d = if cell.is_baseline && cell.steady_clock_mhz.is_some() {
                    tr(lang, "Base").to_string()
                } else {
                    match cell.delta_steady_clock_mhz {
                        Some(d) if d > crate::thermal::STEADY_CLOCK_NOISE_MHZ => {
                            format!("**{d:+.0} MHz**")
                        }
                        Some(d) => format!("{d:+.0} MHz"),
                        None => "—".to_string(),
                    }
                };
                let tti = cell
                    .tti_pct
                    .map(|v| format!("{v:.2}%"))
                    .unwrap_or_else(|| "—".to_string());
                let ccd = cell
                    .ccd_delta_c
                    .map(|v| format!("{v:.1} °C"))
                    .unwrap_or_else(|| "—".to_string());
                let _ = writeln!(
                    out,
                    "| {comp} | {batch_label} | {st} | {st_d} | {sp} | {sp_d} | {sc} | {sc_d} | {tti} | {ccd} |"
                );
            }
        }
        out.push('\n');
    }

    for (comp, hint) in missing_notes {
        let _ = writeln!(out, "> **{comp}**: {hint}");
    }
    if thermal.rows.iter().any(|r| !r.available) {
        out.push('\n');
    }
}

fn write_efficiency_section(out: &mut String, grouped: &GroupedBarChartModel, lang: Lang) {
    if !has_any_efficiency_telemetry(grouped) {
        return;
    }

    let _ = writeln!(out, "## {}\n", tr(lang, "Efficiency & Thermal Comparison"));
    let _ = writeln!(
        out,
        "| {} | {} | {} | {} | {} | {} | {} | {} |",
        tr(lang, "Workload"),
        tr(lang, "Batch"),
        tr(lang, "Avg Power (W)"),
        tr(lang, "Perf / Watt"),
        tr(lang, "Perf / Watt Delta"),
        tr(lang, "Peak Temp (°C)"),
        tr(lang, "Temp Delta"),
        tr(lang, "CCD Temp Delta")
    );
    let _ = writeln!(
        out,
        "| :--- | :--- | ---: | ---: | ---: | ---: | ---: | ---: |"
    );

    let pts_unit = tr(lang, "pts");
    for row in &grouped.rows {
        let wl_name = escape_md_cell(workload_name(lang, &row.workload_id, &row.title));
        for bar in &row.bars {
            if bar.avg_power_w.is_none()
                && bar.perf_per_watt.is_none()
                && bar.peak_temp_c.is_none()
                && bar.ccd_temp_delta_c.is_none()
            {
                continue;
            }
            let is_base = bar.significance == Significance::Baseline;
            let power = bar
                .avg_power_w
                .map(|w| format!("{w:.1} W"))
                .unwrap_or_else(|| "—".to_string());
            let ppw = bar
                .perf_per_watt
                .map(|v| format!("{v:.2} {pts_unit}/W"))
                .unwrap_or_else(|| "—".to_string());
            let ppw_delta = if is_base && bar.perf_per_watt.is_some() {
                tr(lang, "Base").to_string()
            } else {
                bar.perf_per_watt_delta_percent
                    .map(|d| format!("{d:+.1}%"))
                    .unwrap_or_else(|| "—".to_string())
            };
            let temp = bar
                .peak_temp_c
                .map(|t| format!("{t:.1} °C"))
                .unwrap_or_else(|| "—".to_string());
            let temp_delta = if is_base && bar.peak_temp_c.is_some() {
                tr(lang, "Base").to_string()
            } else {
                bar.peak_temp_delta_c
                    .map(|d| format!("{d:+.1} °C"))
                    .unwrap_or_else(|| "—".to_string())
            };
            let ccd = bar
                .ccd_temp_delta_c
                .map(|c| format!("{c:.1} °C"))
                .unwrap_or_else(|| "—".to_string());

            let _ = writeln!(
                out,
                "| {wl_name} | {} | {power} | {ppw} | {ppw_delta} | {temp} | {temp_delta} | {ccd} |",
                escape_md_cell(&bar.batch_label)
            );
        }
    }
    out.push('\n');
    let _ = format_points_number(0.0); // ensures consistent integer helper linkage
}

fn write_charts_section(out: &mut String, chart_refs: &[(String, String)], lang: Lang) {
    if chart_refs.is_empty() {
        return;
    }
    let _ = writeln!(out, "## {}\n", tr(lang, "Visual Charts"));
    for (title, rel_path) in chart_refs {
        let _ = writeln!(out, "### {title}\n");
        let _ = writeln!(out, "![{title}]({rel_path})\n");
    }
}

fn escape_md_cell(raw: &str) -> String {
    raw.replace('|', "\\|")
        .replace('\r', "")
        .replace('\n', " ")
        .trim()
        .to_string()
}
