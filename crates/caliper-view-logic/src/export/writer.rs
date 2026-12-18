//! Pure export destination naming, atomic disk persistence, and baseline transparency helpers
//! shared by the desktop export drawer and unit tests (WP-503).

use crate::export::{
    ReportBundle, ReportFormat, ReportTheme, batch_baseline_label,
    batch_display_scenario_localized, reference_platform_summary, resolve_baseline_summary,
};
use crate::i18n::{Lang, tr, trf};
use caliper_core::{BASELINE_VERSION, BenchmarkBatch, ComparisonReport};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use time::OffsetDateTime;

/// Export theme option exposed in the desktop export drawer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ExportThemePreference {
    #[default]
    FollowApp,
    Dark,
    Light,
}

impl ExportThemePreference {
    /// Resolves to a concrete [`ReportTheme`] given whether the application is currently dark.
    pub fn resolve(self, app_is_dark: bool) -> ReportTheme {
        match self {
            Self::FollowApp => {
                if app_is_dark {
                    ReportTheme::Dark
                } else {
                    ReportTheme::Light
                }
            }
            Self::Dark => ReportTheme::Dark,
            Self::Light => ReportTheme::Light,
        }
    }
}

/// Formats a UTC timestamp suitable for export filenames and bundle directory names (`YYYYMMDD-HHMMSS`).
pub fn format_export_timestamp_utc(now: OffsetDateTime) -> String {
    format!(
        "{:04}{:02}{:02}-{:02}{:02}{:02}",
        now.year(),
        u8::from(now.month()),
        now.day(),
        now.hour(),
        now.minute(),
        now.second()
    )
}

/// Returns the current UTC timestamp formatted via [`format_export_timestamp_utc`].
pub fn current_export_timestamp_utc() -> String {
    format_export_timestamp_utc(OffsetDateTime::now_utc())
}

/// Computes the default output path under `<data_dir>/exports/` for a given export format and timestamp.
///
/// - Multi-artifact formats (`Bundle`, `Svg`, `Png`): `<data_dir>/exports/caliper-report-<timestamp>/`
/// - Single-file formats (`Markdown`, `Html`, `Csv`): `<data_dir>/exports/caliper-report-<timestamp>.<ext>`
pub fn default_export_target(data_dir: &Path, format: ReportFormat, timestamp: &str) -> PathBuf {
    let exports_dir = data_dir.join("exports");
    let stem = format!("caliper-report-{timestamp}");
    if format.is_directory_output() {
        exports_dir.join(stem)
    } else {
        exports_dir.join(format!("{stem}.{}", format.as_str()))
    }
}

/// Summary returned after atomically persisting a [`ReportBundle`] to disk.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExportWriteSummary {
    /// The file path (for single-file formats) or directory path (for multi-file formats).
    pub output_path: PathBuf,
    /// Directory to open in File Explorer when the user clicks "Open export folder".
    pub open_dir: PathBuf,
    pub file_count: usize,
    pub total_bytes: usize,
    pub relative_files: Vec<String>,
}

/// Atomically writes a [`ReportBundle`] to `target` using `.tmp` + `rename` per file so
/// partial files are never left behind on interruption.
pub fn write_report_bundle_atomic(
    target: &Path,
    format: ReportFormat,
    bundle: &ReportBundle,
) -> io::Result<ExportWriteSummary> {
    if bundle.files.is_empty() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "report bundle contains no files",
        ));
    }

    let mut total_bytes = 0usize;
    let mut relative_files = Vec::with_capacity(bundle.files.len());

    if format.is_directory_output() {
        if target.exists() && !target.is_dir() {
            return Err(io::Error::new(
                io::ErrorKind::AlreadyExists,
                format!(
                    "export target '{}' exists and is not a directory",
                    target.display()
                ),
            ));
        }
        fs::create_dir_all(target)?;
        for (idx, file) in bundle.files.iter().enumerate() {
            let dest = target.join(&file.relative_path);
            write_bytes_atomic(&dest, &file.bytes, idx)?;
            total_bytes += file.bytes.len();
            relative_files.push(file.relative_path.clone());
        }
        Ok(ExportWriteSummary {
            output_path: target.to_path_buf(),
            open_dir: target.to_path_buf(),
            file_count: bundle.files.len(),
            total_bytes,
            relative_files,
        })
    } else {
        let file = &bundle.files[0];
        let dest = if target.is_dir() {
            target.join(&file.relative_path)
        } else {
            target.to_path_buf()
        };
        write_bytes_atomic(&dest, &file.bytes, 0)?;
        total_bytes = file.bytes.len();
        relative_files.push(
            dest.file_name()
                .and_then(|n| n.to_str())
                .unwrap_or(file.relative_path.as_str())
                .to_string(),
        );
        let open_dir = dest
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("."))
            .to_path_buf();
        Ok(ExportWriteSummary {
            output_path: dest,
            open_dir,
            file_count: 1,
            total_bytes,
            relative_files,
        })
    }
}

fn write_bytes_atomic(dest: &Path, bytes: &[u8], idx: usize) -> io::Result<()> {
    if let Some(parent) = dest.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent)?;
    }
    let file_name = dest
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("export");
    let tmp_path = dest.with_file_name(format!("{file_name}.tmp.{}.{idx}", std::process::id()));
    fs::write(&tmp_path, bytes)?;
    if let Err(err) = fs::rename(&tmp_path, dest) {
        let _ = fs::remove_file(&tmp_path);
        return Err(err);
    }
    Ok(())
}

/// Formats an artifact byte length concisely (e.g. `"820 B"`, `"42.6 KiB"`, `"1.24 MiB"`).
pub fn format_export_byte_size(bytes: usize) -> String {
    if bytes >= 1024 * 1024 {
        format!("{:.2} MiB", bytes as f64 / (1024.0 * 1024.0))
    } else if bytes >= 1024 {
        format!("{:.1} KiB", bytes as f64 / 1024.0)
    } else {
        format!("{bytes} B")
    }
}

/// Localized scenario or custom preset display name for a batch.
///
/// Prefers `batch.preset_name` when present and non-empty so custom presets display their real
/// name instead of a generic `"Custom"` / `"自定义"` label.
pub fn batch_display_scenario(batch: &BenchmarkBatch, lang: Lang) -> String {
    batch_display_scenario_localized(batch, lang)
}

/// Compact baseline transparency metadata for the `Compare` page and export drawer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BaselineTransparencyInfo {
    /// Active Caliper baseline registry identifier (e.g. `"caliper-ref-2026-v1"`).
    pub active_version: &'static str,
    /// Concise badge text displayed in the UI.
    pub badge_label: String,
    /// `true` when compared batches mix different `baseline_version` values.
    pub has_mismatch: bool,
    /// Localized multi-line hover tooltip explaining the 1000-point reference platform.
    pub tooltip_text: String,
}

/// Summarizes the scoring baseline version and 1000-point reference machine specification for
/// transparent display in `Compare` and the export drawer.
pub fn summarize_comparison_baseline(
    batches: &[BenchmarkBatch],
    lang: Lang,
) -> BaselineTransparencyInfo {
    let (summary, has_mismatch) = resolve_baseline_summary(batches, lang);
    let ref_spec = reference_platform_summary(lang);
    let badge_label = if has_mismatch || batches.is_empty() {
        BASELINE_VERSION.to_string()
    } else {
        summary.clone()
    };

    let tooltip_text = if has_mismatch {
        let versions = distinct_batch_baseline_labels(batches, lang).join(" / ");
        format!(
            "{}\n{}\n{}",
            trf(lang, "Scoring baseline: {0}", &[&BASELINE_VERSION]),
            ref_spec,
            trf(
                lang,
                "Mixed baselines ({0}) — unified under {1} from raw measurements.",
                &[&versions, &BASELINE_VERSION]
            )
        )
    } else {
        format!(
            "{}\n{}",
            trf(lang, "Scoring baseline: {0}", &[&badge_label]),
            ref_spec
        )
    };

    BaselineTransparencyInfo {
        active_version: BASELINE_VERSION,
        badge_label,
        has_mismatch,
        tooltip_text,
    }
}

fn distinct_batch_baseline_labels(batches: &[BenchmarkBatch], lang: Lang) -> Vec<String> {
    let mut versions = Vec::new();
    for batch in batches {
        let lbl = batch_baseline_label(batch, lang);
        if !versions.contains(&lbl) {
            versions.push(lbl);
        }
    }
    versions
}

/// Categorized comparison warnings for the single-line `Compare` insight bar so cross-baseline
/// recomputation notices are never mislabeled as clock stretching.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ComparisonWarningSummary {
    pub has_baseline_mismatch: bool,
    pub baseline_mismatch_short: Option<String>,
    pub baseline_mismatch_detail: Option<String>,
    pub clock_stretch_count: usize,
    pub clock_stretch_details: Vec<String>,
    pub other_warnings: Vec<String>,
}

/// Classifies `report.warnings` into localized baseline-recomputation notices vs clock-stretching
/// and generic warnings.
pub fn classify_comparison_warnings(
    report: &ComparisonReport,
    batches: &[BenchmarkBatch],
    lang: Lang,
) -> ComparisonWarningSummary {
    let mut out = ComparisonWarningSummary::default();

    for warning in &report.warnings {
        let lower = warning.to_ascii_lowercase();
        if lower.contains("baseline version mismatch") {
            out.has_baseline_mismatch = true;
        } else if lower.contains("clock stretching") {
            out.clock_stretch_count += 1;
            out.clock_stretch_details.push(warning.clone());
        } else {
            out.other_warnings.push(warning.clone());
        }
    }

    if out.has_baseline_mismatch {
        let versions = distinct_batch_baseline_labels(batches, lang).join(" / ");
        out.baseline_mismatch_short = Some(trf(lang, "Unified under {0}", &[&BASELINE_VERSION]));
        out.baseline_mismatch_detail = Some(trf(
            lang,
            "Cross-baseline recomputation: compared batches use different baseline versions ({0}). All scores, composite scores, and Perf/Watt were recomputed from raw physical measurements under '{1}'.",
            &[&versions, &BASELINE_VERSION],
        ));
    }

    out
}

/// Formats a compact hover tooltip for a batch's composite tile on `Compare` (showing custom
/// preset / scenario name and baseline version).
pub fn format_batch_meta_tooltip(batch: &BenchmarkBatch, lang: Lang) -> String {
    let scenario = batch_display_scenario(batch, lang);
    let baseline = batch_baseline_label(batch, lang);
    format!(
        "{}: {}\n{}: {}",
        tr(lang, "Scenario / Preset"),
        scenario,
        tr(lang, "Baseline Version"),
        baseline
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::export::{ReportInput, ReportOptions, export_format};
    use crate::{sample_telemetry_streams, sample_tuning_batches};
    use caliper_core::compare_batches;
    use std::time::{SystemTime, UNIX_EPOCH};
    use time::{Date, Month, PrimitiveDateTime, Time};

    fn unique_temp_dir(prefix: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        std::env::temp_dir().join(format!("{prefix}-{}-{nanos}", std::process::id()))
    }

    #[test]
    fn builds_default_export_paths_for_single_and_directory_formats() {
        let base = Path::new("E:/data");
        let dt = PrimitiveDateTime::new(
            Date::from_calendar_date(2026, Month::December, 18).unwrap(),
            Time::from_hms(10, 30, 5).unwrap(),
        )
        .assume_utc();
        let ts = format_export_timestamp_utc(dt);
        assert_eq!(ts, "20261218-103005");

        assert_eq!(
            default_export_target(base, ReportFormat::Bundle, &ts),
            base.join("exports").join("caliper-report-20261218-103005")
        );
        assert_eq!(
            default_export_target(base, ReportFormat::Png, &ts),
            base.join("exports").join("caliper-report-20261218-103005")
        );
        assert_eq!(
            default_export_target(base, ReportFormat::Markdown, &ts),
            base.join("exports")
                .join("caliper-report-20261218-103005.md")
        );
        assert_eq!(
            default_export_target(base, ReportFormat::Html, &ts),
            base.join("exports")
                .join("caliper-report-20261218-103005.html")
        );
        assert_eq!(
            default_export_target(base, ReportFormat::Csv, &ts),
            base.join("exports")
                .join("caliper-report-20261218-103005.csv")
        );
    }

    #[test]
    fn resolves_export_theme_preference_and_formats_sizes() {
        assert_eq!(
            ExportThemePreference::FollowApp.resolve(true),
            ReportTheme::Dark
        );
        assert_eq!(
            ExportThemePreference::FollowApp.resolve(false),
            ReportTheme::Light
        );
        assert_eq!(
            ExportThemePreference::Dark.resolve(false),
            ReportTheme::Dark
        );
        assert_eq!(
            ExportThemePreference::Light.resolve(true),
            ReportTheme::Light
        );

        assert_eq!(format_export_byte_size(512), "512 B");
        assert_eq!(format_export_byte_size(2048), "2.0 KiB");
        assert_eq!(format_export_byte_size(2 * 1024 * 1024), "2.00 MiB");
    }

    #[test]
    fn writes_bundle_and_single_file_atomically_without_tmp_residue() {
        let dir = unique_temp_dir("caliper-export-atomic");
        let _ = fs::remove_dir_all(&dir);

        let batches = sample_tuning_batches();
        let report = compare_batches(&batches, &batches[0].id).expect("report");
        let streams = sample_telemetry_streams();
        let input = ReportInput {
            batches: &batches,
            report: &report,
            telemetry_streams: Some(&streams),
        };
        let opts = ReportOptions {
            lang: Lang::Zh,
            theme: ReportTheme::Dark,
            ..Default::default()
        };

        // Bundle write
        let bundle = export_format(&input, &opts, ReportFormat::Bundle).expect("bundle");
        let target = default_export_target(&dir, ReportFormat::Bundle, "20261218-103005");
        let summary =
            write_report_bundle_atomic(&target, ReportFormat::Bundle, &bundle).expect("write");
        assert_eq!(summary.file_count, bundle.files.len());
        assert_eq!(summary.open_dir, target);
        assert!(target.join("report.md").exists());
        assert!(target.join("report.html").exists());
        assert!(target.join("summary.csv").exists());
        assert!(target.join("charts").join("grouped_bar.svg").exists());
        #[cfg(feature = "png-export")]
        assert!(target.join("charts").join("grouped_bar.png").exists());

        // Verify zero .tmp residue anywhere under target
        fn assert_no_tmp(root: &Path) {
            for entry in fs::read_dir(root).unwrap().flatten() {
                let p = entry.path();
                if p.is_dir() {
                    assert_no_tmp(&p);
                } else {
                    let name = p.file_name().and_then(|s| s.to_str()).unwrap_or_default();
                    assert!(!name.contains(".tmp"), "unexpected tmp file: {name}");
                }
            }
        }
        assert_no_tmp(&target);

        // Single-file Markdown write
        let md_bundle = export_format(&input, &opts, ReportFormat::Markdown).expect("md");
        let md_target = default_export_target(&dir, ReportFormat::Markdown, "20261218-103005");
        let md_summary = write_report_bundle_atomic(&md_target, ReportFormat::Markdown, &md_bundle)
            .expect("write md");
        assert_eq!(md_summary.file_count, 1);
        assert_eq!(md_summary.output_path, md_target);
        assert_eq!(md_summary.open_dir, dir.join("exports"));
        assert!(md_target.exists());
        assert_no_tmp(&dir.join("exports"));

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn classifies_baseline_mismatch_separately_from_clock_stretching() {
        let mut batches = sample_tuning_batches();
        batches[0].baseline_version = None;
        batches[1].preset_name = Some("Daily OC Suite".into());
        let report = compare_batches(&batches, &batches[0].id).expect("report");

        let info_zh = summarize_comparison_baseline(&batches, Lang::Zh);
        assert!(info_zh.has_mismatch);
        assert_eq!(info_zh.badge_label, BASELINE_VERSION);
        assert!(info_zh.tooltip_text.contains(BASELINE_VERSION));
        assert!(info_zh.tooltip_text.contains("1000"));

        let warnings_zh = classify_comparison_warnings(&report, &batches, Lang::Zh);
        assert!(warnings_zh.has_baseline_mismatch);
        assert_eq!(warnings_zh.clock_stretch_count, 0);
        assert!(
            warnings_zh
                .baseline_mismatch_short
                .as_deref()
                .unwrap()
                .contains(BASELINE_VERSION)
        );
        assert!(
            warnings_zh
                .baseline_mismatch_detail
                .as_deref()
                .unwrap()
                .contains("跨基线重算提醒")
        );

        assert_eq!(
            batch_display_scenario(&batches[1], Lang::Zh),
            "Daily OC Suite"
        );
        assert!(format_batch_meta_tooltip(&batches[1], Lang::Zh).contains("Daily OC Suite"));
    }
}
