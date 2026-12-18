use super::{
    ReportInput, ReportOptions, batch_baseline_label, batch_display_scenario_localized, find_batch,
    format_verification, lookup_verification,
};
use crate::build_stable_grouped_bar_chart;
use crate::i18n::{Lang, format_points_number, subsystem_name, tr, unit_label, workload_name};
use caliper_core::Significance;

const UTF8_BOM: &[u8; 3] = b"\xEF\xBB\xBF";

const CSV_HEADERS_EN: [&str; 21] = [
    "batch_id",
    "batch_label",
    "is_baseline",
    "scenario",
    "baseline_version",
    "workload_id",
    "workload_name",
    "subsystem",
    "raw_value",
    "unit",
    "normalized_score_int",
    "delta_percent",
    "cv_percent",
    "verification",
    "avg_power_w",
    "perf_per_watt",
    "perf_per_watt_delta_percent",
    "peak_temp_c",
    "peak_temp_delta_c",
    "ccd_temp_delta_c",
    "clock_stretching_suspect",
];

const CSV_HEADERS_ZH: [&str; 21] = [
    "批次 ID",
    "批次名称",
    "是否基准",
    "测试场景",
    "基线版本",
    "工作负载 ID",
    "测试项名称",
    "子系统",
    "原始指标值",
    "单位",
    "归一化得分（整数）",
    "相对基准变化（%）",
    "变异系数（%）",
    "校验状态",
    "平均功耗（W）",
    "能效比（分/W）",
    "能效比变化（%）",
    "峰值温度（°C）",
    "峰值温差（°C）",
    "双 CCD 温差（°C）",
    "疑似时钟拉伸",
];

pub(crate) fn render_csv(input: &ReportInput<'_>, options: &ReportOptions) -> Vec<u8> {
    let lang = options.lang;
    let grouped = build_stable_grouped_bar_chart(input.report, input.batches);

    let mut text = String::with_capacity(2048);
    let headers = match lang {
        Lang::En => &CSV_HEADERS_EN,
        Lang::Zh => &CSV_HEADERS_ZH,
    };
    write_csv_row(&mut text, headers);

    for row in &grouped.rows {
        let wl_name = workload_name(lang, &row.workload_id, &row.title);
        let sub_name = subsystem_name(lang, row.subsystem);
        let unit_str = unit_label(lang, &row.unit_symbol);

        for bar in &row.bars {
            let is_base = bar.batch_id == input.report.baseline_batch_id
                || bar.significance == Significance::Baseline;
            let batch_opt = find_batch(input.batches, &bar.batch_id);
            let scenario = batch_opt
                .map(|b| batch_display_scenario_localized(b, lang))
                .unwrap_or_default();
            let baseline_ver = batch_opt
                .map(|b| batch_baseline_label(b, lang))
                .unwrap_or_default();
            let is_base_str = format_bool(is_base, lang);
            let raw_val = format_raw_csv_value(bar.raw_value, &row.unit_symbol);
            let score_int = format_points_number(bar.normalized_score);
            let delta_pct = if row.baseline_present {
                format!("{:.2}", bar.delta_percent)
            } else {
                String::new()
            };
            let cv_pct = format!("{:.2}", bar.cv_percent);
            let verify_status = lookup_verification(input.batches, &bar.batch_id, &row.workload_id);
            let verification = format_verification(verify_status, lang);
            let avg_power = bar
                .avg_power_w
                .map(|v| format!("{v:.1}"))
                .unwrap_or_default();
            let ppw = bar
                .perf_per_watt
                .map(|v| format!("{v:.2}"))
                .unwrap_or_default();
            let ppw_delta = bar
                .perf_per_watt_delta_percent
                .map(|v| format!("{v:.2}"))
                .unwrap_or_default();
            let peak_temp = bar
                .peak_temp_c
                .map(|v| format!("{v:.1}"))
                .unwrap_or_default();
            let peak_temp_delta = bar
                .peak_temp_delta_c
                .map(|v| format!("{v:.1}"))
                .unwrap_or_default();
            let ccd_delta = bar
                .ccd_temp_delta_c
                .map(|v| format!("{v:.1}"))
                .unwrap_or_default();
            let stretch = format_bool(bar.clock_stretching_suspect, lang);

            let fields: [&str; 21] = [
                &bar.batch_id,
                &bar.batch_label,
                is_base_str,
                &scenario,
                &baseline_ver,
                &row.workload_id,
                wl_name,
                sub_name,
                &raw_val,
                &unit_str,
                &score_int,
                &delta_pct,
                &cv_pct,
                verification,
                &avg_power,
                &ppw,
                &ppw_delta,
                &peak_temp,
                &peak_temp_delta,
                &ccd_delta,
                stretch,
            ];
            write_csv_row(&mut text, &fields);
        }
    }

    let mut bytes = Vec::with_capacity(text.len() + if options.include_csv_bom { 3 } else { 0 });
    if options.include_csv_bom {
        bytes.extend_from_slice(UTF8_BOM);
    }
    bytes.extend_from_slice(text.as_bytes());
    bytes
}

fn format_bool(value: bool, lang: Lang) -> &'static str {
    match lang {
        Lang::En => {
            if value {
                "true"
            } else {
                "false"
            }
        }
        Lang::Zh => {
            if value {
                tr(lang, "Yes")
            } else {
                tr(lang, "No")
            }
        }
    }
}

fn format_raw_csv_value(value: f64, unit_symbol: &str) -> String {
    if !value.is_finite() {
        return String::new();
    }
    match unit_symbol {
        "pts" => format_points_number(value),
        "IOPS" => format!("{value:.0}"),
        "ns" | "s" => format!("{value:.2}"),
        _ => format!("{value:.2}"),
    }
}

/// Strictly escapes a single RFC-4180 CSV field.
pub(crate) fn escape_csv_field(field: &str) -> String {
    if field.contains([',', '"', '\n', '\r']) {
        let mut out = String::with_capacity(field.len() + 2);
        out.push('"');
        for ch in field.chars() {
            if ch == '"' {
                out.push('"');
            }
            out.push(ch);
        }
        out.push('"');
        out
    } else {
        field.to_string()
    }
}

fn write_csv_row(out: &mut String, fields: &[&str]) {
    for (idx, field) in fields.iter().enumerate() {
        if idx > 0 {
            out.push(',');
        }
        out.push_str(&escape_csv_field(field));
    }
    out.push_str("\r\n");
}
