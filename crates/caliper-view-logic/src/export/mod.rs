//! Pure-Rust, UI-independent multi-format comparison report export engine (WP-502).
//!
//! Supports Markdown, Excel-friendly UTF-8 BOM CSV, offline single-file HTML, 4 pure-vector
//! SVG chart types, optional 2x high-DPI PNG rasterization (`png-export` feature), and
//! one-click report bundles in Simplified Chinese and English across Dark and Light themes.

pub mod csv;
pub mod html;
pub mod markdown;
#[cfg(feature = "png-export")]
pub mod png;
pub mod svg;
pub mod writer;

#[cfg(feature = "png-export")]
pub use png::{png_dimensions, render_svg_to_png};
pub use writer::{
    BaselineTransparencyInfo, ComparisonWarningSummary, ExportThemePreference, ExportWriteSummary,
    batch_display_scenario, classify_comparison_warnings, current_export_timestamp_utc,
    default_export_target, format_batch_meta_tooltip, format_export_byte_size,
    format_export_timestamp_utc, summarize_comparison_baseline, write_report_bundle_atomic,
};

use crate::batches::{HardwareDiffSummary, build_hardware_diff_rows};
use crate::i18n::{Lang, scenario_title, tr, trf, workload_name};
use crate::thermal::{ThermalComparisonModel, ThermalSource, build_thermal_comparison};
use crate::{GroupedBarChartModel, build_stable_grouped_bar_chart};
use caliper_core::{
    BASELINE_REFERENCE_PROFILE, BASELINE_VERSION, BenchmarkBatch, ComparisonReport, ScenarioId,
    TelemetrySample, VerificationStatus,
};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use thiserror::Error;
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;

/// Visual theme for SVG charts and offline HTML reports.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReportTheme {
    #[default]
    Dark,
    Light,
}

impl ReportTheme {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Dark => "dark",
            Self::Light => "light",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "dark" => Some(Self::Dark),
            "light" => Some(Self::Light),
            _ => None,
        }
    }
}

/// Output format for single-artifact or full-bundle report export.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReportFormat {
    Markdown,
    Csv,
    Html,
    Svg,
    Png,
    #[default]
    Bundle,
}

impl ReportFormat {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Markdown => "md",
            Self::Csv => "csv",
            Self::Html => "html",
            Self::Svg => "svg",
            Self::Png => "png",
            Self::Bundle => "bundle",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "md" | "markdown" => Some(Self::Markdown),
            "csv" => Some(Self::Csv),
            "html" | "htm" => Some(Self::Html),
            "svg" => Some(Self::Svg),
            "png" => Some(Self::Png),
            "bundle" | "all" => Some(Self::Bundle),
            _ => None,
        }
    }

    /// Returns `true` when this format writes a directory of multiple artifacts.
    pub fn is_directory_output(self) -> bool {
        matches!(self, Self::Svg | Self::Png | Self::Bundle)
    }
}

/// Configuration for generating a comparison report.
#[derive(Debug, Clone, PartialEq)]
pub struct ReportOptions {
    pub lang: Lang,
    pub theme: ReportTheme,
    pub title: Option<String>,
    pub include_telemetry_timeline: bool,
    pub png_scale: f32,
    pub include_csv_bom: bool,
    /// Optional explicit RFC 3339 generation timestamp (defaults to current UTC time).
    pub generated_at_utc: Option<String>,
}

impl Default for ReportOptions {
    fn default() -> Self {
        Self {
            lang: Lang::En,
            theme: ReportTheme::Dark,
            title: None,
            include_telemetry_timeline: true,
            png_scale: 2.0,
            include_csv_bom: true,
            generated_at_utc: None,
        }
    }
}

/// Borrowed input payload for report exporters.
#[derive(Debug, Clone, Copy)]
pub struct ReportInput<'a> {
    pub batches: &'a [BenchmarkBatch],
    pub report: &'a ComparisonReport,
    pub telemetry_streams: Option<&'a BTreeMap<String, Vec<TelemetrySample>>>,
}

/// Errors returned by the report export engine (never panics on bad inputs or missing fonts).
#[derive(Debug, Error)]
pub enum ExportError {
    #[error("no benchmark batches available to export")]
    EmptyComparison,
    #[error("invalid PNG scale factor {0} (must be finite and within 0.25..=8.0)")]
    InvalidScale(f32),
    #[error("PNG export is disabled (enable the `png-export` feature on `caliper-view-logic`)")]
    PngExportDisabled,
    #[error("failed to parse SVG for rasterization: {0}")]
    SvgParse(String),
    #[error("failed to rasterize SVG to PNG: {0}")]
    Rasterization(String),
}

/// A rendered standalone vector SVG chart artifact.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChartArtifact {
    pub id: String,
    pub file_stem: String,
    pub title: String,
    pub svg: String,
    pub width: u32,
    pub height: u32,
}

/// A single file produced by the export engine, ready for atomic disk write or clipboard copy.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExportedFile {
    /// Relative path using forward slashes (e.g. `"report.md"`, `"charts/grouped_bar.png"`).
    pub relative_path: String,
    pub bytes: Vec<u8>,
}

/// Collection of files produced by [`export_bundle`] or [`export_format`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReportBundle {
    pub files: Vec<ExportedFile>,
    pub primary_file: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum AlertSeverity {
    Error,
    Warning,
    Info,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ReportAlert {
    pub severity: AlertSeverity,
    pub message: String,
}

/// Generates a Markdown comparison report, optionally appending image references for charts.
pub fn export_markdown(
    input: &ReportInput<'_>,
    options: &ReportOptions,
    chart_refs: &[(String, String)],
) -> Result<String, ExportError> {
    validate_input(input)?;
    Ok(markdown::render_markdown(input, options, chart_refs))
}

/// Generates an RFC-4180 CSV export (with optional UTF-8 BOM for Windows Excel).
pub fn export_csv(
    input: &ReportInput<'_>,
    options: &ReportOptions,
) -> Result<Vec<u8>, ExportError> {
    validate_input(input)?;
    Ok(csv::render_csv(input, options))
}

/// Generates all applicable pure-vector SVG charts for the comparison dataset.
pub fn export_svg_charts(
    input: &ReportInput<'_>,
    options: &ReportOptions,
) -> Result<Vec<ChartArtifact>, ExportError> {
    validate_input(input)?;
    Ok(svg::generate_all_charts(input, options))
}

/// Generates an offline, self-contained single-file HTML comparison report with inline SVGs.
pub fn export_html(
    input: &ReportInput<'_>,
    options: &ReportOptions,
) -> Result<String, ExportError> {
    validate_input(input)?;
    let charts = svg::generate_all_charts(input, options);
    Ok(html::render_html(input, options, &charts))
}

/// Rasterizes all applicable SVG charts to high-DPI PNG files (`charts/<stem>.png`).
#[cfg(feature = "png-export")]
pub fn export_png_charts(
    input: &ReportInput<'_>,
    options: &ReportOptions,
) -> Result<Vec<ExportedFile>, ExportError> {
    validate_input(input)?;
    let charts = svg::generate_all_charts(input, options);
    let mut out = Vec::with_capacity(charts.len());
    for chart in &charts {
        let bytes = png::render_svg_to_png(&chart.svg, options.png_scale)?;
        out.push(ExportedFile {
            relative_path: format!("{}.png", chart.file_stem),
            bytes,
        });
    }
    Ok(out)
}

/// Generates a complete report bundle (`report.md`, `report.html`, `summary.csv`, `charts/*.svg`,
/// and `charts/*.png` when `png-export` is enabled).
pub fn export_bundle(
    input: &ReportInput<'_>,
    options: &ReportOptions,
) -> Result<ReportBundle, ExportError> {
    validate_input(input)?;
    let charts = svg::generate_all_charts(input, options);
    let mut files = Vec::new();
    let mut md_chart_refs = Vec::with_capacity(charts.len());

    #[cfg(feature = "png-export")]
    let mut png_files = Vec::with_capacity(charts.len());

    for chart in &charts {
        let svg_rel = format!("charts/{}.svg", chart.file_stem);
        files.push(ExportedFile {
            relative_path: svg_rel.clone(),
            bytes: chart.svg.as_bytes().to_vec(),
        });

        #[cfg(feature = "png-export")]
        {
            let png_bytes = png::render_svg_to_png(&chart.svg, options.png_scale)?;
            let png_rel = format!("charts/{}.png", chart.file_stem);
            md_chart_refs.push((chart.title.clone(), format!("./{png_rel}")));
            png_files.push(ExportedFile {
                relative_path: png_rel,
                bytes: png_bytes,
            });
        }

        #[cfg(not(feature = "png-export"))]
        {
            md_chart_refs.push((chart.title.clone(), format!("./{svg_rel}")));
        }
    }

    #[cfg(feature = "png-export")]
    files.extend(png_files);

    let md = markdown::render_markdown(input, options, &md_chart_refs);
    let html_doc = html::render_html(input, options, &charts);
    let csv_bytes = csv::render_csv(input, options);

    let mut ordered = Vec::with_capacity(files.len() + 3);
    ordered.push(ExportedFile {
        relative_path: "report.md".to_string(),
        bytes: md.into_bytes(),
    });
    ordered.push(ExportedFile {
        relative_path: "report.html".to_string(),
        bytes: html_doc.into_bytes(),
    });
    ordered.push(ExportedFile {
        relative_path: "summary.csv".to_string(),
        bytes: csv_bytes,
    });
    ordered.extend(files);

    Ok(ReportBundle {
        files: ordered,
        primary_file: Some("report.md".to_string()),
    })
}

/// Unified entry point for exporting any [`ReportFormat`] into a [`ReportBundle`].
pub fn export_format(
    input: &ReportInput<'_>,
    options: &ReportOptions,
    format: ReportFormat,
) -> Result<ReportBundle, ExportError> {
    match format {
        ReportFormat::Markdown => {
            let md = export_markdown(input, options, &[])?;
            Ok(ReportBundle {
                files: vec![ExportedFile {
                    relative_path: "report.md".to_string(),
                    bytes: md.into_bytes(),
                }],
                primary_file: Some("report.md".to_string()),
            })
        }
        ReportFormat::Csv => {
            let bytes = export_csv(input, options)?;
            Ok(ReportBundle {
                files: vec![ExportedFile {
                    relative_path: "summary.csv".to_string(),
                    bytes,
                }],
                primary_file: Some("summary.csv".to_string()),
            })
        }
        ReportFormat::Html => {
            let doc = export_html(input, options)?;
            Ok(ReportBundle {
                files: vec![ExportedFile {
                    relative_path: "report.html".to_string(),
                    bytes: doc.into_bytes(),
                }],
                primary_file: Some("report.html".to_string()),
            })
        }
        ReportFormat::Svg => {
            let charts = export_svg_charts(input, options)?;
            let primary = charts.first().map(|c| format!("{}.svg", c.file_stem));
            let files = charts
                .into_iter()
                .map(|c| ExportedFile {
                    relative_path: format!("{}.svg", c.file_stem),
                    bytes: c.svg.into_bytes(),
                })
                .collect();
            Ok(ReportBundle {
                files,
                primary_file: primary,
            })
        }
        ReportFormat::Png => {
            #[cfg(feature = "png-export")]
            {
                let files = export_png_charts(input, options)?;
                let primary = files.first().map(|f| f.relative_path.clone());
                Ok(ReportBundle {
                    files,
                    primary_file: primary,
                })
            }
            #[cfg(not(feature = "png-export"))]
            {
                let _ = (input, options);
                Err(ExportError::PngExportDisabled)
            }
        }
        ReportFormat::Bundle => export_bundle(input, options),
    }
}

fn validate_input(input: &ReportInput<'_>) -> Result<(), ExportError> {
    if input.batches.is_empty() || input.report.batch_ids.is_empty() {
        return Err(ExportError::EmptyComparison);
    }
    Ok(())
}

pub(crate) fn resolve_title(options: &ReportOptions) -> String {
    options
        .title
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| tr(options.lang, "Caliper Benchmark Comparison Report").to_string())
}

pub(crate) fn resolve_generated_at(options: &ReportOptions) -> String {
    if let Some(ts) = options
        .generated_at_utc
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        return ts.to_string();
    }
    OffsetDateTime::now_utc()
        .format(&Rfc3339)
        .unwrap_or_else(|_| "unknown".to_string())
}

pub(crate) fn batch_display_scenario_localized(batch: &BenchmarkBatch, lang: Lang) -> String {
    if let Some(profile) = batch.run_profile.as_ref()
        && let Some(target) = profile.stress_target
    {
        return crate::dashboard::stress_test_title_with_intensity(
            lang,
            target,
            profile.stress_intensity,
        );
    }
    if let Some(name) = batch
        .preset_name
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        return name.to_string();
    }
    if batch.scenario_id == ScenarioId::Custom {
        let raw = batch.display_scenario();
        if raw != ScenarioId::Custom.as_str() {
            return raw.to_string();
        }
    }
    scenario_title(lang, batch.scenario_id).to_string()
}

pub(crate) fn resolve_scenario_summary(batches: &[BenchmarkBatch], lang: Lang) -> String {
    let mut distinct = Vec::new();
    for batch in batches {
        let name = batch_display_scenario_localized(batch, lang);
        if !distinct.contains(&name) {
            distinct.push(name);
        }
    }
    if distinct.is_empty() {
        tr(lang, "Custom").to_string()
    } else {
        distinct.join(" / ")
    }
}

pub(crate) fn batch_baseline_label(batch: &BenchmarkBatch, lang: Lang) -> String {
    batch
        .baseline_version
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| tr(lang, "Legacy / Unversioned").to_string())
}

pub(crate) fn resolve_baseline_summary(batches: &[BenchmarkBatch], lang: Lang) -> (String, bool) {
    let mut distinct_raw: Vec<Option<&str>> = Vec::new();
    let mut distinct_labels: Vec<String> = Vec::new();
    for batch in batches {
        let raw = batch.baseline_version.as_deref();
        if !distinct_raw.contains(&raw) {
            distinct_raw.push(raw);
            distinct_labels.push(batch_baseline_label(batch, lang));
        }
    }
    let mismatch = distinct_raw.len() > 1;
    let text = if mismatch {
        format!("{} ({BASELINE_VERSION})", distinct_labels.join(" / "))
    } else if let Some(single) = distinct_labels.into_iter().next() {
        single
    } else {
        BASELINE_VERSION.to_string()
    };
    (text, mismatch)
}

pub(crate) fn reference_platform_summary(lang: Lang) -> String {
    match lang {
        Lang::En => {
            let p = BASELINE_REFERENCE_PROFILE;
            format!(
                "{} pts = {}; {}; {}; {}",
                p.anchor_points, p.cpu, p.memory, p.gpu, p.storage
            )
        }
        Lang::Zh => tr(
            lang,
            "1000 pts = Mainstream 8C/16T AVX2 CPU (~5.0 GHz), DDR5-5600 CL36, 200W dGPU (~22 TFLOP/s), PCIe 4.0 x4 NVMe SSD",
        )
        .to_string(),
    }
}

pub(crate) fn find_batch<'a>(
    batches: &'a [BenchmarkBatch],
    batch_id: &str,
) -> Option<&'a BenchmarkBatch> {
    batches.iter().find(|b| b.id == batch_id)
}

pub(crate) fn find_baseline_batch<'a>(input: &ReportInput<'a>) -> &'a BenchmarkBatch {
    find_batch(input.batches, &input.report.baseline_batch_id).unwrap_or(&input.batches[0])
}

pub(crate) fn lookup_verification<'a>(
    batches: &'a [BenchmarkBatch],
    batch_id: &str,
    workload_id: &str,
) -> &'a VerificationStatus {
    find_batch(batches, batch_id)
        .and_then(|b| b.results.iter().find(|r| r.workload_id == workload_id))
        .map(|r| &r.verification)
        .unwrap_or(&VerificationStatus::NotApplicable)
}

pub(crate) fn format_verification(status: &VerificationStatus, lang: Lang) -> &'static str {
    match status {
        VerificationStatus::Passed { .. } => tr(lang, "Pass"),
        VerificationStatus::Failed { .. } => tr(lang, "Fail"),
        VerificationStatus::NotApplicable => tr(lang, "N/A"),
    }
}

pub(crate) fn collect_hardware_diffs<'a>(
    input: &ReportInput<'a>,
) -> Vec<(&'a BenchmarkBatch, HardwareDiffSummary)> {
    let base = find_baseline_batch(input);
    input
        .batches
        .iter()
        .filter(|b| b.id != base.id)
        .map(|target| {
            let summary = build_hardware_diff_rows(&base.hardware, &target.hardware);
            (target, summary)
        })
        .collect()
}

pub(crate) fn build_report_thermal_model(input: &ReportInput<'_>) -> ThermalComparisonModel {
    let streams: Vec<(&BenchmarkBatch, &[TelemetrySample])> = input
        .batches
        .iter()
        .map(|batch| {
            let samples = input
                .telemetry_streams
                .and_then(|map| map.get(&batch.id))
                .map(Vec::as_slice)
                .unwrap_or(&[]);
            (batch, samples)
        })
        .collect();
    build_thermal_comparison(&streams, &input.report.baseline_batch_id)
}

pub(crate) fn thermal_source_label(source: ThermalSource, lang: Lang) -> &'static str {
    match source {
        ThermalSource::Stream => tr(lang, "Telemetry Stream"),
        ThermalSource::Summary => tr(lang, "Workload Summary"),
        ThermalSource::Missing => tr(lang, "No sensor"),
    }
}

pub(crate) fn has_any_efficiency_telemetry(grouped: &GroupedBarChartModel) -> bool {
    grouped.rows.iter().any(|row| {
        row.bars.iter().any(|bar| {
            bar.avg_power_w.is_some()
                || bar.perf_per_watt.is_some()
                || bar.peak_temp_c.is_some()
                || bar.ccd_temp_delta_c.is_some()
        })
    })
}

pub(crate) fn alert_severity_label(severity: AlertSeverity, lang: Lang) -> &'static str {
    match severity {
        AlertSeverity::Error => tr(lang, "Error"),
        AlertSeverity::Warning => tr(lang, "Warning"),
        AlertSeverity::Info => tr(lang, "Notice"),
    }
}

pub(crate) fn diff_severity_label(
    severity: crate::batches::DiffSeverity,
    lang: Lang,
) -> &'static str {
    match severity {
        crate::batches::DiffSeverity::Critical => tr(lang, "Critical"),
        crate::batches::DiffSeverity::Warning => match lang {
            Lang::En => "Warning",
            Lang::Zh => tr(lang, "Minor Diff"),
        },
        crate::batches::DiffSeverity::Info => "—",
    }
}

pub(crate) fn collect_report_alerts(input: &ReportInput<'_>, lang: Lang) -> Vec<ReportAlert> {
    let mut alerts = Vec::new();
    let (_, has_mismatch) = resolve_baseline_summary(input.batches, lang);
    if has_mismatch {
        let mut versions = Vec::new();
        for batch in input.batches {
            let lbl = batch_baseline_label(batch, lang);
            if !versions.contains(&lbl) {
                versions.push(lbl);
            }
        }
        alerts.push(ReportAlert {
            severity: AlertSeverity::Info,
            message: trf(
                lang,
                "Cross-baseline recomputation: compared batches use different baseline versions ({0}). All scores, composite scores, and Perf/Watt were recomputed from raw physical measurements under '{1}'.",
                &[&versions.join(" / "), &BASELINE_VERSION],
            ),
        });
    }

    let grouped = build_stable_grouped_bar_chart(input.report, input.batches);
    for row in &grouped.rows {
        let wl_name = workload_name(lang, &row.workload_id, &row.title);
        for bar in &row.bars {
            if bar.clock_stretching_suspect {
                alerts.push(ReportAlert {
                    severity: AlertSeverity::Warning,
                    message: trf(
                        lang,
                        "Clock stretching suspected in [{0}] on {1}.",
                        &[&bar.batch_label, &wl_name],
                    ),
                });
            }
            if bar.cv_percent.is_finite() && bar.cv_percent > 2.5 {
                let cv_text = format!("{:.2}", bar.cv_percent);
                alerts.push(ReportAlert {
                    severity: AlertSeverity::Warning,
                    message: trf(
                        lang,
                        "High run-to-run variance in [{0}] on {1} (CV {2}% > 2.5%).",
                        &[&bar.batch_label, &wl_name, &cv_text],
                    ),
                });
            }
            if let VerificationStatus::Failed { expected, actual } =
                lookup_verification(input.batches, &bar.batch_id, &row.workload_id)
            {
                alerts.push(ReportAlert {
                    severity: AlertSeverity::Error,
                    message: trf(
                        lang,
                        "Deterministic verification failed in [{0}] on {1} (expected {2}, actual {3}).",
                        &[&bar.batch_label, &wl_name, expected, actual],
                    ),
                });
            }
        }
    }

    // Pass through any uncategorized comparison warnings without duplicating known structured alerts.
    for warn in &input.report.warnings {
        let lower = warn.to_ascii_lowercase();
        if lower.contains("baseline version mismatch") || lower.contains("clock stretching") {
            continue;
        }
        alerts.push(ReportAlert {
            severity: AlertSeverity::Warning,
            message: warn.clone(),
        });
    }

    alerts
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{sample_telemetry_streams, sample_tuning_batches};
    use caliper_core::{
        HardwareFingerprint, MetricUnit, SCHEMA_VERSION, ScoreDirection, Subsystem, WorkloadResult,
        compare_batches, compute_sample_stats,
    };

    #[test]
    fn exports_bilingual_markdown_with_integer_scores_diffs_alerts_and_chart_refs() {
        let mut batches = sample_tuning_batches();
        // Trigger cross-baseline recomputation + high CV + verification failure alerts.
        batches[0].baseline_version = None;
        batches[0].preset_name = Some("Daily OC Suite".into());
        batches[1].preset_name = Some("Daily OC Suite".into());
        batches[2].preset_name = Some("Daily OC Suite".into());
        batches[1].results[0].summary.cv_percent = 3.45;
        batches[2].results[1].verification = VerificationStatus::Failed {
            expected: "0xAA".into(),
            actual: "0xBB".into(),
        };

        let report = compare_batches(&batches, &batches[0].id).expect("report");
        let input = ReportInput {
            batches: &batches,
            report: &report,
            telemetry_streams: None,
        };
        let chart_refs = vec![(
            "分项基准得分对比".to_string(),
            "./charts/grouped_bar.png".to_string(),
        )];

        // Chinese report
        let zh_opts = ReportOptions {
            lang: Lang::Zh,
            theme: ReportTheme::Dark,
            generated_at_utc: Some("2026-12-18T02:00:00Z".into()),
            ..Default::default()
        };
        let md_zh = export_markdown(&input, &zh_opts, &chart_refs).expect("zh markdown");
        assert!(md_zh.contains("# Caliper 硬件基准对比报告"));
        assert!(md_zh.contains("## 告警与一致性提示"));
        assert!(md_zh.contains("跨基线重算提醒"));
        assert!(md_zh.contains("测试波动偏高"));
        assert!(md_zh.contains("确定性校验失败"));
        assert!(md_zh.contains("## 批次总览与综合分对比"));
        assert!(md_zh.contains("## 硬件环境差异对比"));
        assert!(md_zh.contains("**关键差异**"));
        assert!(md_zh.contains("一般差异"));
        assert!(md_zh.contains("## 分项基准成绩对比"));
        assert!(md_zh.contains("## 硬件温度监控对比"));
        assert!(md_zh.contains("## 能效与热表现对比"));
        assert!(md_zh.contains("![分项基准得分对比](./charts/grouped_bar.png)"));
        assert!(md_zh.contains("Daily OC Suite"));
        assert!(md_zh.contains(" 分 |"));
        assert!(!md_zh.contains(" pts |"));
        // Verify no English section headings leaked into ZH markdown.
        assert!(!md_zh.contains("## Hardware Environment Diff"));
        assert!(!md_zh.contains("## Per-Workload Benchmark Results"));
        assert!(!md_zh.contains("## Hardware Temperature Monitoring"));

        // English report
        let en_opts = ReportOptions {
            lang: Lang::En,
            theme: ReportTheme::Light,
            generated_at_utc: Some("2026-12-18T02:00:00Z".into()),
            ..Default::default()
        };
        let md_en = export_markdown(&input, &en_opts, &[]).expect("en markdown");
        assert!(md_en.contains("# Caliper Benchmark Comparison Report"));
        assert!(md_en.contains("## Alerts & Advisories"));
        assert!(md_en.contains("Cross-baseline recomputation"));
        assert!(md_en.contains("## Hardware Environment Diff"));
        assert!(md_en.contains("## Per-Workload Benchmark Results"));
        assert!(md_en.contains("## Hardware Temperature Monitoring"));
        assert!(md_en.contains("## Efficiency & Thermal Comparison"));
        assert!(md_en.contains(" pts |"));
        assert!(!md_en.contains("## 硬件环境差异对比"));
        assert!(!md_en.contains("## 硬件温度监控对比"));
        assert!(!md_en.contains("## Visual Charts"));
    }

    #[test]
    fn markdown_and_html_include_cpu_and_gpu_thermal_monitoring_without_board_temp() {
        let batches = sample_tuning_batches();
        let report = compare_batches(&batches, &batches[0].id).expect("report");
        let streams = sample_telemetry_streams();
        let input = ReportInput {
            batches: &batches,
            report: &report,
            telemetry_streams: Some(&streams),
        };

        let md_zh = export_markdown(
            &input,
            &ReportOptions {
                lang: Lang::Zh,
                ..Default::default()
            },
            &[],
        )
        .expect("md zh");
        assert!(md_zh.contains("## 硬件温度监控对比"));
        assert!(md_zh.contains("| CPU |"));
        assert!(md_zh.contains("| GPU |"));
        assert!(!md_zh.contains("| 主板 |"));
        assert!(md_zh.contains("遥测时序流"));

        let html_en = export_html(
            &input,
            &ReportOptions {
                lang: Lang::En,
                theme: ReportTheme::Light,
                ..Default::default()
            },
        )
        .expect("html en");
        assert!(html_en.contains("<h2>Hardware Temperature Monitoring</h2>"));
        assert!(html_en.contains("<strong>CPU</strong>"));
        assert!(html_en.contains("<strong>GPU</strong>"));
        assert!(!html_en.contains("<strong>Motherboard</strong>"));
        assert!(html_en.contains("Telemetry Stream"));
        assert!(html_en.contains("Hardware Temperature Comparison"));
    }

    #[test]
    fn markdown_marks_controlled_ab_valid_when_hardware_matches_and_omits_empty_sections() {
        let mut batches = sample_tuning_batches();
        // Make batch 1 and batch 2 share identical hardware and clear telemetry.
        batches.truncate(2);
        batches[1].hardware = batches[0].hardware.clone();
        for b in &mut batches {
            for r in &mut b.results {
                r.telemetry = None;
            }
        }
        let report = compare_batches(&batches, &batches[0].id).expect("report");
        let input = ReportInput {
            batches: &batches,
            report: &report,
            telemetry_streams: None,
        };
        let md_zh = export_markdown(
            &input,
            &ReportOptions {
                lang: Lang::Zh,
                ..Default::default()
            },
            &[],
        )
        .expect("md");
        assert!(md_zh.contains("受控 A/B 有效"));
        assert!(!md_zh.contains("## 告警与一致性提示"));
        assert!(!md_zh.contains("## 硬件温度监控对比"));
        assert!(!md_zh.contains("## 能效与热表现对比"));
    }

    #[test]
    fn exports_rfc4180_csv_with_utf8_bom_and_bilingual_headers() {
        let mut batches = sample_tuning_batches();
        batches[1].label = "BIOS \"1402\", EXPO 6000\nPTM7950".into();
        let report = compare_batches(&batches, &batches[0].id).expect("report");
        let streams = sample_telemetry_streams();
        let input = ReportInput {
            batches: &batches,
            report: &report,
            telemetry_streams: Some(&streams),
        };

        let bytes_zh = export_csv(
            &input,
            &ReportOptions {
                lang: Lang::Zh,
                include_csv_bom: true,
                ..Default::default()
            },
        )
        .expect("zh csv");
        assert_eq!(&bytes_zh[0..3], b"\xEF\xBB\xBF", "UTF-8 BOM required");
        let text_zh = std::str::from_utf8(&bytes_zh[3..]).expect("valid utf-8");
        let first_line = text_zh.lines().next().expect("header line");
        assert_eq!(first_line.split(',').count(), 33);
        assert!(first_line.starts_with("批次 ID,批次名称,是否基准"));
        assert!(first_line.ends_with("吞吐衰减率（%）"));
        assert!(!first_line.contains("主板"));
        assert!(text_zh.contains("\"BIOS \"\"1402\"\", EXPO 6000\nPTM7950\""));
        assert!(text_zh.contains("\r\n"));

        let bytes_en = export_csv(
            &input,
            &ReportOptions {
                lang: Lang::En,
                include_csv_bom: false,
                ..Default::default()
            },
        )
        .expect("en csv");
        assert_ne!(&bytes_en[0..3], b"\xEF\xBB\xBF");
        let text_en = std::str::from_utf8(&bytes_en).expect("valid utf-8");
        let en_header = text_en.lines().next().expect("en header");
        assert_eq!(en_header.split(',').count(), 33);
        assert!(en_header.starts_with("batch_id,batch_label,is_baseline,scenario"));
        assert!(en_header.ends_with("thermal_throttle_index_pct"));
        assert!(!en_header.contains("board_"));
        // Verify hardware temperature and steady-state columns are populated from stream/summary data.
        let sample_row = text_en.lines().nth(1).expect("first data row");
        let cols: Vec<&str> = sample_row.split(',').collect();
        assert_eq!(cols.len(), 33);
        assert!(
            cols[25].parse::<f64>().is_ok(),
            "expected numeric gpu_avg_temp_c in CSV row, got '{}'",
            cols[25]
        );
        assert!(
            cols[26].parse::<f64>().is_ok(),
            "expected numeric steady_temp_c in CSV row, got '{}'",
            cols[26]
        );
    }

    #[test]
    fn exports_all_four_svg_chart_families_with_xml_escaping_and_dual_themes() {
        let mut batches = sample_tuning_batches();
        batches[0].label = "Stock <4800> & \"Default\" 'A'".into();
        let report = compare_batches(&batches, &batches[0].id).expect("report");
        let streams = sample_telemetry_streams();
        let input = ReportInput {
            batches: &batches,
            report: &report,
            telemetry_streams: Some(&streams),
        };

        let dark_charts = export_svg_charts(
            &input,
            &ReportOptions {
                lang: Lang::Zh,
                theme: ReportTheme::Dark,
                include_telemetry_timeline: true,
                ..Default::default()
            },
        )
        .expect("dark svgs");

        let stems: Vec<&str> = dark_charts.iter().map(|c| c.file_stem.as_str()).collect();
        assert!(stems.contains(&"grouped_bar"));
        assert!(stems.contains(&"capability_radar"));
        assert!(stems.contains(&"thermal_comparison"));
        assert!(stems.contains(&"efficiency_scatter"));
        assert!(
            stems
                .iter()
                .any(|s| s.starts_with("line_cpu_thread_scaling"))
        );
        assert!(
            stems
                .iter()
                .any(|s| s.starts_with("line_mem_cache_latency"))
        );
        assert!(
            stems
                .iter()
                .any(|s| s.starts_with("line_telemetry_cpu_temp"))
        );
        assert!(
            stems
                .iter()
                .any(|s| s.starts_with("line_telemetry_gpu_temp"))
        );
        assert!(
            !stems
                .iter()
                .any(|s| s.starts_with("line_telemetry_board_temp"))
        );
        // Smooth cubic Bezier path segments should be used for telemetry timelines.
        let cpu_temp_svg = dark_charts
            .iter()
            .find(|c| c.file_stem == "line_telemetry_cpu_temp_c")
            .expect("cpu temp timeline svg");
        assert!(cpu_temp_svg.svg.contains(" C "));
        assert!(
            stems
                .iter()
                .any(|s| s.starts_with("line_telemetry_cpu_util"))
        );
        assert!(
            stems
                .iter()
                .any(|s| s.starts_with("line_telemetry_gpu_util"))
        );

        for chart in &dark_charts {
            assert!(
                chart
                    .svg
                    .starts_with("<svg xmlns=\"http://www.w3.org/2000/svg\"")
            );
            assert!(chart.svg.trim_end().ends_with("</svg>"));
            assert!(chart.svg.contains("#0F172A"), "dark theme bg expected");
            // Ensure unescaped raw `<4800>` never appears in SVG XML.
            assert!(!chart.svg.contains("<4800>"));
        }
        assert!(
            dark_charts[0]
                .svg
                .contains("Stock &lt;4800&gt; &amp; &quot;Default&quot; &apos;A&apos;")
        );

        let light_charts = export_svg_charts(
            &input,
            &ReportOptions {
                lang: Lang::En,
                theme: ReportTheme::Light,
                include_telemetry_timeline: false,
                ..Default::default()
            },
        )
        .expect("light svgs");
        assert!(
            !light_charts
                .iter()
                .any(|c| c.file_stem.starts_with("line_telemetry_"))
        );
        for chart in &light_charts {
            assert!(chart.svg.contains("#FFFFFF"), "light theme bg expected");
        }
    }

    #[test]
    fn skips_radar_curves_and_scatter_gracefully_when_data_is_sparse() {
        let mk = |id: &str, label: &str, val: f64| BenchmarkBatch {
            schema_version: SCHEMA_VERSION,
            id: id.into(),
            label: label.into(),
            tags: vec![],
            notes: String::new(),
            scenario_id: ScenarioId::Custom,
            created_at_utc: "2026-12-18T00:00:00Z".into(),
            app_version: "0.1.0".into(),
            hardware: HardwareFingerprint::default(),
            results: vec![WorkloadResult {
                workload_id: "cpu.scalar_boost.v1".into(),
                display_name: "CPU Single-Core Boost".into(),
                subsystem: Subsystem::Cpu,
                unit: MetricUnit::Points,
                direction: ScoreDirection::HigherIsBetter,
                samples: vec![val],
                summary: compute_sample_stats(&[val]),
                normalized_score: val,
                duration_ms: 200,
                verification: VerificationStatus::NotApplicable,
                started_at_utc: None,
                ended_at_utc: None,
                telemetry: None,
                series_points: vec![],
                attributes: BTreeMap::new(),
                extra_metrics: BTreeMap::new(),
            }],
            composite_score: Some(val),
            warnings: vec![],
            baseline_version: Some(BASELINE_VERSION.into()),
            preset_id: None,
            preset_name: None,
            run_profile: None,
        };
        let batches = vec![mk("b1", "Base", 1000.0), mk("b2", "Tuned", 1080.0)];
        let report = compare_batches(&batches, "b1").expect("report");
        let input = ReportInput {
            batches: &batches,
            report: &report,
            telemetry_streams: None,
        };

        let charts = export_svg_charts(&input, &ReportOptions::default()).expect("sparse charts");
        assert_eq!(charts.len(), 1);
        assert_eq!(charts[0].file_stem, "grouped_bar");
    }

    #[test]
    fn exports_offline_self_contained_html_with_embedded_svgs_and_diff_highlights() {
        let batches = sample_tuning_batches();
        let report = compare_batches(&batches, &batches[0].id).expect("report");
        let streams = sample_telemetry_streams();
        let input = ReportInput {
            batches: &batches,
            report: &report,
            telemetry_streams: Some(&streams),
        };
        let html = export_html(
            &input,
            &ReportOptions {
                lang: Lang::Zh,
                theme: ReportTheme::Dark,
                generated_at_utc: Some("2026-12-18T02:00:00Z".into()),
                ..Default::default()
            },
        )
        .expect("html");

        assert!(html.contains("<html lang=\"zh-CN\">"));
        assert!(html.contains("@media print"));
        assert!(html.contains("row-critical"));
        assert!(html.contains("row-warning"));
        assert!(html.contains("<svg xmlns=\"http://www.w3.org/2000/svg\""));
        // Offline self-contained check: no external stylesheets, scripts, or CDN links.
        assert!(!html.contains("<link"));
        assert!(!html.contains("<script"));
        assert!(!html.contains("https://"));
    }

    #[cfg(feature = "png-export")]
    #[test]
    fn rasterizes_zh_and_en_svgs_to_valid_2x_pngs_with_non_blank_pixels() {
        let batches = sample_tuning_batches();
        let report = compare_batches(&batches, &batches[0].id).expect("report");
        let streams = sample_telemetry_streams();
        let input = ReportInput {
            batches: &batches,
            report: &report,
            telemetry_streams: Some(&streams),
        };

        for (lang, theme) in [
            (Lang::Zh, ReportTheme::Dark),
            (Lang::En, ReportTheme::Light),
        ] {
            let opts = ReportOptions {
                lang,
                theme,
                png_scale: 2.0,
                include_telemetry_timeline: true,
                ..Default::default()
            };
            let svgs = export_svg_charts(&input, &opts).expect("svgs");
            assert!(svgs.len() >= 4);
            let grouped = &svgs[0];
            let png = render_svg_to_png(&grouped.svg, opts.png_scale).expect("render png");
            assert_eq!(&png[0..8], b"\x89PNG\r\n\x1a\n", "valid PNG magic header");
            let (w, h) = png_dimensions(&png).expect("IHDR dimensions");
            assert_eq!(w, grouped.width * 2);
            assert_eq!(h, grouped.height * 2);
            assert!(
                png.len() > 8_000,
                "rendered 2x PNG should contain substantial image data (got {} bytes)",
                png.len()
            );

            // Verify actual non-blank pixel distribution across the rendered RGBA pixmap.
            let pixmap = png::render_svg_to_pixmap(&grouped.svg, opts.png_scale).expect("pixmap");
            let bg_px = pixmap.pixels()[0];
            let mut non_bg_pixels = 0usize;
            let mut distinct_colors = std::collections::HashSet::new();
            for &px in pixmap.pixels().iter().step_by(7) {
                if px != bg_px {
                    non_bg_pixels += 1;
                }
                distinct_colors.insert((px.red(), px.green(), px.blue(), px.alpha()));
            }
            assert!(
                non_bg_pixels > 5_000,
                "expected substantial non-background pixels (got {non_bg_pixels})"
            );
            assert!(
                distinct_colors.len() > 20,
                "expected anti-aliased chart & text color diversity (got {})",
                distinct_colors.len()
            );

            let radar = svgs
                .iter()
                .find(|c| c.file_stem == "capability_radar")
                .expect("radar svg");
            let radar_png = render_svg_to_png(&radar.svg, 2.0).expect("radar png");
            assert_eq!(
                png_dimensions(&radar_png),
                Some((radar.width * 2, radar.height * 2))
            );
            assert!(radar_png.len() > 8_000);
        }

        // Invalid scale and malformed SVG return structured errors without panicking.
        assert!(matches!(
            render_svg_to_png("<svg/>", 0.0),
            Err(ExportError::InvalidScale(_))
        ));
        assert!(matches!(
            render_svg_to_png("not valid xml <><", 2.0),
            Err(ExportError::SvgParse(_))
        ));
    }

    #[test]
    fn exports_complete_report_bundle() {
        let batches = sample_tuning_batches();
        let report = compare_batches(&batches, &batches[0].id).expect("report");
        let streams = sample_telemetry_streams();
        let input = ReportInput {
            batches: &batches,
            report: &report,
            telemetry_streams: Some(&streams),
        };
        let bundle = export_bundle(
            &input,
            &ReportOptions {
                lang: Lang::Zh,
                theme: ReportTheme::Dark,
                ..Default::default()
            },
        )
        .expect("bundle");

        let paths: Vec<&str> = bundle
            .files
            .iter()
            .map(|f| f.relative_path.as_str())
            .collect();
        assert!(paths.contains(&"report.md"));
        assert!(paths.contains(&"report.html"));
        assert!(paths.contains(&"summary.csv"));
        assert!(paths.contains(&"charts/grouped_bar.svg"));
        assert!(paths.contains(&"charts/thermal_comparison.svg"));
        assert!(paths.contains(&"charts/line_telemetry_cpu_temp_c.svg"));
        assert!(!paths.contains(&"charts/line_telemetry_board_temp_c.svg"));

        let md_file = bundle
            .files
            .iter()
            .find(|f| f.relative_path == "report.md")
            .unwrap();
        let md_text = std::str::from_utf8(&md_file.bytes).unwrap();
        assert!(md_text.contains("## 硬件温度监控对比"));
        #[cfg(feature = "png-export")]
        {
            assert!(paths.contains(&"charts/grouped_bar.png"));
            assert!(paths.contains(&"charts/thermal_comparison.png"));
            assert!(md_text.contains("./charts/grouped_bar.png"));
            assert!(md_text.contains("./charts/thermal_comparison.png"));
        }
        #[cfg(not(feature = "png-export"))]
        {
            assert!(!paths.contains(&"charts/grouped_bar.png"));
            assert!(md_text.contains("./charts/grouped_bar.svg"));
            assert!(md_text.contains("./charts/thermal_comparison.svg"));
        }
    }
}
