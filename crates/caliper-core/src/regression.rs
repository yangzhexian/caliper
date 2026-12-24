use crate::compare::{diff_hardware, relative_delta_percent};
use crate::model::{
    BenchmarkBatch, HardwareFingerprint, MetricUnit, SCHEMA_VERSION, ScoreDirection,
    VerificationStatus, WorkloadResult,
};
use crate::stats::compute_sample_stats;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use thiserror::Error;
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;

/// Overall gate verdict for a regression run or individual workload entry.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RegressionVerdict {
    #[default]
    Pass,
    Warn,
    Fail,
}

impl RegressionVerdict {
    /// Uppercase badge label suitable for CLI summaries and Markdown tables.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Pass => "PASS",
            Self::Warn => "WARN",
            Self::Fail => "FAIL",
        }
    }

    pub fn is_fail(self) -> bool {
        matches!(self, Self::Fail)
    }

    fn escalate(self, other: Self) -> Self {
        match (self, other) {
            (Self::Fail, _) | (_, Self::Fail) => Self::Fail,
            (Self::Warn, _) | (_, Self::Warn) => Self::Warn,
            (Self::Pass, Self::Pass) => Self::Pass,
        }
    }
}

/// Configurable regression gate thresholds (Schema v1).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct RegressionThresholds {
    pub min_batches: usize,
    pub max_within_cv_pct: f64,
    pub max_cross_batch_cv_pct: f64,
    pub max_baseline_regression_pct: f64,
    pub max_desktop_working_set_mib: f64,
    pub max_desktop_idle_cpu_pct: f64,
    pub max_desktop_child_processes: usize,
}

impl Default for RegressionThresholds {
    fn default() -> Self {
        Self {
            min_batches: 2,
            max_within_cv_pct: 2.0,
            max_cross_batch_cv_pct: 2.0,
            max_baseline_regression_pct: 5.0,
            max_desktop_working_set_mib: 80.0,
            max_desktop_idle_cpu_pct: 0.5,
            max_desktop_child_processes: 0,
        }
    }
}

/// Per-workload repeatability, verification, and baseline-delta summary (Schema v1).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct WorkloadRegressionEntry {
    pub workload_id: String,
    pub display_name: String,
    pub unit: MetricUnit,
    pub direction: ScoreDirection,
    pub batch_count: usize,
    pub all_verified: bool,
    pub worst_within_cv_pct: f64,
    pub cross_batch_median: f64,
    pub cross_batch_mean: f64,
    pub cross_batch_cv_pct: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub baseline_median: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub baseline_delta_pct: Option<f64>,
    pub verdict: RegressionVerdict,
    #[serde(default)]
    pub reasons: Vec<String>,
}

impl Default for WorkloadRegressionEntry {
    fn default() -> Self {
        Self {
            workload_id: String::new(),
            display_name: String::new(),
            unit: MetricUnit::Points,
            direction: ScoreDirection::HigherIsBetter,
            batch_count: 0,
            all_verified: false,
            worst_within_cv_pct: 0.0,
            cross_batch_median: 0.0,
            cross_batch_mean: 0.0,
            cross_batch_cv_pct: 0.0,
            baseline_median: None,
            baseline_delta_pct: None,
            verdict: RegressionVerdict::Pass,
            reasons: Vec::new(),
        }
    }
}

/// Desktop application stability and resource-budget probe measurements (Schema v1).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct DesktopProbeSummary {
    pub smoke_compare_exit_code: i32,
    pub idle_working_set_mib: f64,
    pub idle_cpu_pct: f64,
    pub child_process_count: usize,
    pub graceful_exit_code: i32,
    pub window_title: String,
}

/// Complete persisted Schema v1 regression gate report.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct RegressionReport {
    pub schema_version: u32,
    pub generated_at_utc: String,
    pub batch_count: usize,
    pub hardware_summary: String,
    pub thresholds: RegressionThresholds,
    pub workloads: Vec<WorkloadRegressionEntry>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub desktop_probe: Option<DesktopProbeSummary>,
    pub verdict: RegressionVerdict,
    pub failures: Vec<String>,
    pub warnings: Vec<String>,
}

impl Default for RegressionReport {
    fn default() -> Self {
        Self {
            schema_version: SCHEMA_VERSION,
            generated_at_utc: String::new(),
            batch_count: 0,
            hardware_summary: String::new(),
            thresholds: RegressionThresholds::default(),
            workloads: Vec::new(),
            desktop_probe: None,
            verdict: RegressionVerdict::Pass,
            failures: Vec::new(),
            warnings: Vec::new(),
        }
    }
}

/// I/O and schema errors when loading or saving regression JSON/Markdown artifacts.
#[derive(Debug, Error)]
pub enum RegressionIoError {
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
    #[error("JSON serialization error: {0}")]
    Json(#[from] serde_json::Error),
    #[error(
        "unsupported regression report schema version {found} (max supported: {SCHEMA_VERSION})"
    )]
    UnsupportedSchema { found: u32 },
}

/// Evaluates repeatability (within-batch & cross-batch CV), verification integrity,
/// optional historical baseline delta, and optional desktop stability probe metrics.
pub fn evaluate_regression(
    batches: &[BenchmarkBatch],
    baseline: Option<&RegressionReport>,
    desktop_probe: Option<DesktopProbeSummary>,
    thresholds: &RegressionThresholds,
) -> RegressionReport {
    let generated_at_utc = utc_now_rfc3339();
    let required_batches = thresholds.min_batches.max(1);
    let mut failures = Vec::new();
    let mut warnings = Vec::new();

    if batches.is_empty() {
        failures.push(format!(
            "No benchmark batches provided (minimum required: {required_batches})."
        ));
    } else if batches.len() < required_batches {
        failures.push(format!(
            "Insufficient benchmark batches: found {}, minimum required is {required_batches}.",
            batches.len()
        ));
    }

    let hardware_summary = batches
        .first()
        .map(|b| format_hardware_summary(&b.hardware))
        .unwrap_or_else(|| "unknown".to_string());

    // Warn if hardware/BIOS/power-plan drifted between batches in the same regression run.
    if let Some(first) = batches.first() {
        for other in batches.iter().skip(1) {
            let diffs = diff_hardware(&first.hardware, &other.hardware, &other.id, &other.label);
            for d in diffs {
                warnings.push(format!(
                    "Hardware fingerprint drift across batches on {} ({} -> {} in batch '{}').",
                    d.field, d.baseline_value, d.target_value, other.label
                ));
            }
        }
    }

    // Group workload results in deterministic first-seen order.
    let mut workload_order: Vec<String> = Vec::new();
    let mut grouped: BTreeMap<String, Vec<&WorkloadResult>> = BTreeMap::new();
    for batch in batches {
        for res in &batch.results {
            if !grouped.contains_key(&res.workload_id) {
                workload_order.push(res.workload_id.clone());
            }
            grouped
                .entry(res.workload_id.clone())
                .or_default()
                .push(res);
        }
    }

    if !batches.is_empty() && workload_order.is_empty() {
        failures.push("No workload results found across provided batches.".to_string());
    }

    let baseline_map: BTreeMap<&str, &WorkloadRegressionEntry> = baseline
        .map(|rep| {
            rep.workloads
                .iter()
                .map(|w| (w.workload_id.as_str(), w))
                .collect()
        })
        .unwrap_or_default();

    let mut workloads = Vec::with_capacity(workload_order.len());
    let mut seen_workloads: HashSet<&str> = HashSet::with_capacity(workload_order.len());

    for wid in &workload_order {
        seen_workloads.insert(wid.as_str());
        let results = &grouped[wid];
        let first = results[0];
        let batch_count = results.len();

        let mut entry_verdict = RegressionVerdict::Pass;
        let mut entry_failures: Vec<String> = Vec::new();
        let mut entry_warnings: Vec<String> = Vec::new();

        if batch_count < required_batches {
            entry_verdict = entry_verdict.escalate(RegressionVerdict::Fail);
            entry_failures.push(format!(
                "observed in {batch_count} batch(es), minimum required is {required_batches}"
            ));
        }

        // Verification integrity across all batches.
        let mut has_failed_verification = false;
        let mut has_not_applicable_verification = false;
        for res in results {
            match &res.verification {
                VerificationStatus::Passed { .. } => {}
                VerificationStatus::Failed { expected, actual } => {
                    has_failed_verification = true;
                    entry_verdict = entry_verdict.escalate(RegressionVerdict::Fail);
                    entry_failures.push(format!(
                        "verification failed (expected {expected}, actual {actual})"
                    ));
                }
                VerificationStatus::NotApplicable => {
                    has_not_applicable_verification = true;
                }
            }
        }
        let all_verified =
            !results.is_empty() && !has_failed_verification && !has_not_applicable_verification;
        if has_not_applicable_verification {
            entry_verdict = entry_verdict.escalate(RegressionVerdict::Warn);
            entry_warnings
                .push("verification status is not_applicable in one or more batches".into());
        }

        // Within-batch CV gate.
        let mut worst_within_cv_pct = 0.0_f64;
        let mut has_invalid_cv = false;
        for res in results {
            let cv = res.summary.cv_percent;
            if !cv.is_finite() || cv < 0.0 {
                has_invalid_cv = true;
            } else if cv > worst_within_cv_pct {
                worst_within_cv_pct = cv;
            }
        }
        if has_invalid_cv {
            entry_verdict = entry_verdict.escalate(RegressionVerdict::Fail);
            entry_failures.push("non-finite or negative within-batch CV detected".into());
        } else if worst_within_cv_pct > thresholds.max_within_cv_pct {
            entry_verdict = entry_verdict.escalate(RegressionVerdict::Fail);
            entry_failures.push(format!(
                "worst within-batch CV {worst_within_cv_pct:.2}% exceeds limit {:.2}%",
                thresholds.max_within_cv_pct
            ));
        }

        // Cross-batch stats and CV gate over `summary.primary()`.
        let mut primaries = Vec::with_capacity(results.len());
        let mut has_invalid_primary = false;
        for res in results {
            let p = res.summary.primary();
            if !p.is_finite() || p <= 0.0 {
                has_invalid_primary = true;
            } else {
                primaries.push(p);
            }
        }
        let cross_stats = compute_sample_stats(&primaries);
        let cross_batch_median = cross_stats.median;
        let cross_batch_mean = cross_stats.mean;
        let cross_batch_cv_pct = cross_stats.cv_percent;

        if has_invalid_primary || primaries.is_empty() {
            entry_verdict = entry_verdict.escalate(RegressionVerdict::Fail);
            entry_failures.push("non-finite or non-positive primary measurement detected".into());
        } else if primaries.len() >= 2 && cross_batch_cv_pct > thresholds.max_cross_batch_cv_pct {
            entry_verdict = entry_verdict.escalate(RegressionVerdict::Fail);
            entry_failures.push(format!(
                "cross-batch CV {cross_batch_cv_pct:.2}% exceeds limit {:.2}%",
                thresholds.max_cross_batch_cv_pct
            ));
        }

        // Optional historical baseline comparison (direction-aware).
        let mut baseline_median = None;
        let mut baseline_delta_pct = None;
        if let Some(base_entry) = baseline_map.get(wid.as_str()).copied() {
            if base_entry.cross_batch_median.is_finite()
                && base_entry.cross_batch_median > 0.0
                && cross_batch_median.is_finite()
                && cross_batch_median > 0.0
            {
                let delta = relative_delta_percent(
                    base_entry.cross_batch_median,
                    cross_batch_median,
                    first.direction,
                );
                baseline_median = Some(base_entry.cross_batch_median);
                baseline_delta_pct = Some(delta);
                if delta < -thresholds.max_baseline_regression_pct {
                    entry_verdict = entry_verdict.escalate(RegressionVerdict::Fail);
                    entry_failures.push(format!(
                        "regressed {delta:+.2}% vs baseline {:.2} {} (limit -{:.2}%)",
                        base_entry.cross_batch_median,
                        first.unit.symbol(),
                        thresholds.max_baseline_regression_pct
                    ));
                }
            }
        } else if baseline.is_some() {
            entry_verdict = entry_verdict.escalate(RegressionVerdict::Warn);
            entry_warnings.push(
                "workload not present in baseline report; skipped baseline delta check".into(),
            );
        }

        for msg in &entry_failures {
            failures.push(format!("[{wid}] {msg}"));
        }
        for msg in &entry_warnings {
            warnings.push(format!("[{wid}] {msg}"));
        }

        let mut reasons = entry_failures;
        reasons.extend(entry_warnings);

        workloads.push(WorkloadRegressionEntry {
            workload_id: wid.clone(),
            display_name: first.display_name.clone(),
            unit: first.unit,
            direction: first.direction,
            batch_count,
            all_verified,
            worst_within_cv_pct,
            cross_batch_median,
            cross_batch_mean,
            cross_batch_cv_pct,
            baseline_median,
            baseline_delta_pct,
            verdict: entry_verdict,
            reasons,
        });
    }

    if let Some(base_rep) = baseline {
        for bw in &base_rep.workloads {
            if !seen_workloads.contains(bw.workload_id.as_str()) {
                warnings.push(format!(
                    "[{}] present in baseline report but absent from current batches.",
                    bw.workload_id
                ));
            }
        }
    }

    // Optional desktop stability probe checks.
    if let Some(ref probe) = desktop_probe {
        evaluate_desktop_probe(probe, thresholds, &mut failures, &mut warnings);
    }

    let verdict = if !failures.is_empty() {
        RegressionVerdict::Fail
    } else if !warnings.is_empty() {
        RegressionVerdict::Warn
    } else {
        RegressionVerdict::Pass
    };

    RegressionReport {
        schema_version: SCHEMA_VERSION,
        generated_at_utc,
        batch_count: batches.len(),
        hardware_summary,
        thresholds: thresholds.clone(),
        workloads,
        desktop_probe,
        verdict,
        failures,
        warnings,
    }
}

fn evaluate_desktop_probe(
    probe: &DesktopProbeSummary,
    thresholds: &RegressionThresholds,
    failures: &mut Vec<String>,
    warnings: &mut Vec<String>,
) {
    if probe.smoke_compare_exit_code != 0 {
        failures.push(format!(
            "[desktop] --smoke-compare exited with code {} (expected 0).",
            probe.smoke_compare_exit_code
        ));
    }
    if !probe.idle_working_set_mib.is_finite()
        || probe.idle_working_set_mib < 0.0
        || probe.idle_working_set_mib > thresholds.max_desktop_working_set_mib
    {
        failures.push(format!(
            "[desktop] idle working set {:.2} MiB exceeds limit {:.2} MiB.",
            probe.idle_working_set_mib, thresholds.max_desktop_working_set_mib
        ));
    }
    if !probe.idle_cpu_pct.is_finite()
        || probe.idle_cpu_pct < 0.0
        || probe.idle_cpu_pct > thresholds.max_desktop_idle_cpu_pct
    {
        failures.push(format!(
            "[desktop] idle CPU {:.2}% exceeds limit {:.2}%.",
            probe.idle_cpu_pct, thresholds.max_desktop_idle_cpu_pct
        ));
    }
    if probe.child_process_count > thresholds.max_desktop_child_processes {
        failures.push(format!(
            "[desktop] spawned {} child process(es) (limit {}).",
            probe.child_process_count, thresholds.max_desktop_child_processes
        ));
    }
    if probe.graceful_exit_code != 0 {
        failures.push(format!(
            "[desktop] graceful close exited with code {} (expected 0).",
            probe.graceful_exit_code
        ));
    }
    if probe.window_title.trim().is_empty() {
        warnings.push("[desktop] probe recorded an empty main window title.".to_string());
    }
}

/// Renders a clean, scannable Markdown summary table for a [`RegressionReport`].
/// Strictly avoids `·` concatenation between heterogeneous fields.
pub fn format_regression_markdown(report: &RegressionReport) -> String {
    let mut out = String::new();
    out.push_str("# Caliper Regression Gate Report\n\n");
    out.push_str(&format!("- **Verdict**: `{}`\n", report.verdict.as_str()));
    out.push_str(&format!(
        "- **Generated (UTC)**: `{}`\n",
        if report.generated_at_utc.is_empty() {
            "n/a"
        } else {
            &report.generated_at_utc
        }
    ));
    out.push_str(&format!(
        "- **Batches Evaluated**: {} (minimum required: {})\n",
        report.batch_count, report.thresholds.min_batches
    ));
    out.push_str(&format!("- **Hardware**: {}\n", report.hardware_summary));
    out.push_str(&format!(
        "- **Thresholds**: Within CV <= {:.2}%, Cross-Batch CV <= {:.2}%, Baseline Regression <= {:.2}%, Desktop Mem <= {:.1} MiB, Desktop Idle CPU <= {:.2}%, Child Processes <= {}\n\n",
        report.thresholds.max_within_cv_pct,
        report.thresholds.max_cross_batch_cv_pct,
        report.thresholds.max_baseline_regression_pct,
        report.thresholds.max_desktop_working_set_mib,
        report.thresholds.max_desktop_idle_cpu_pct,
        report.thresholds.max_desktop_child_processes
    ));

    out.push_str("## Workload Repeatability & Verification\n\n");
    if report.workloads.is_empty() {
        out.push_str("_No workload results evaluated._\n\n");
    } else {
        out.push_str(
            "| Workload | Batches | Verified | Cross-Batch Median | Within CV | Cross-Batch CV | Baseline Delta | Verdict |\n",
        );
        out.push_str("| :--- | :---: | :---: | ---: | ---: | ---: | ---: | :---: |\n");
        for w in &report.workloads {
            let verified = if w.all_verified { "PASS" } else { "CHECK" };
            let median_str = format_metric_value(w.cross_batch_median, w.unit);
            let delta_str = match w.baseline_delta_pct {
                Some(d) => format!("{d:+.2}%"),
                None => "n/a".to_string(),
            };
            out.push_str(&format!(
                "| `{}` | {} | {} | {} {} | {:.2}% | {:.2}% | {} | {} |\n",
                w.workload_id,
                w.batch_count,
                verified,
                median_str,
                w.unit.symbol(),
                w.worst_within_cv_pct,
                w.cross_batch_cv_pct,
                delta_str,
                w.verdict.as_str()
            ));
        }
        out.push('\n');
    }

    if let Some(ref probe) = report.desktop_probe {
        let th = &report.thresholds;
        out.push_str("## Desktop Stability Probe\n\n");
        out.push_str("| Check | Observed | Limit | Status |\n");
        out.push_str("| :--- | ---: | ---: | :---: |\n");
        out.push_str(&format!(
            "| `--smoke-compare` Exit Code | {} | 0 | {} |\n",
            probe.smoke_compare_exit_code,
            pass_fail_label(probe.smoke_compare_exit_code == 0)
        ));
        out.push_str(&format!(
            "| Idle Working Set | {:.2} MiB | <= {:.2} MiB | {} |\n",
            probe.idle_working_set_mib,
            th.max_desktop_working_set_mib,
            pass_fail_label(
                probe.idle_working_set_mib.is_finite()
                    && probe.idle_working_set_mib >= 0.0
                    && probe.idle_working_set_mib <= th.max_desktop_working_set_mib
            )
        ));
        out.push_str(&format!(
            "| Idle CPU Usage | {:.2}% | <= {:.2}% | {} |\n",
            probe.idle_cpu_pct,
            th.max_desktop_idle_cpu_pct,
            pass_fail_label(
                probe.idle_cpu_pct.is_finite()
                    && probe.idle_cpu_pct >= 0.0
                    && probe.idle_cpu_pct <= th.max_desktop_idle_cpu_pct
            )
        ));
        out.push_str(&format!(
            "| Spawned Child Processes | {} | <= {} | {} |\n",
            probe.child_process_count,
            th.max_desktop_child_processes,
            pass_fail_label(probe.child_process_count <= th.max_desktop_child_processes)
        ));
        out.push_str(&format!(
            "| Graceful Exit Code | {} | 0 | {} |\n",
            probe.graceful_exit_code,
            pass_fail_label(probe.graceful_exit_code == 0)
        ));
        let title_display = if probe.window_title.trim().is_empty() {
            "(empty)"
        } else {
            probe.window_title.trim()
        };
        out.push_str(&format!(
            "| Main Window Title | `{}` | non-empty | {} |\n\n",
            title_display,
            if probe.window_title.trim().is_empty() {
                "WARN"
            } else {
                "PASS"
            }
        ));
    }

    if !report.failures.is_empty() {
        out.push_str("## Failures\n\n");
        for f in &report.failures {
            out.push_str(&format!("- {f}\n"));
        }
        out.push('\n');
    }

    if !report.warnings.is_empty() {
        out.push_str("## Warnings\n\n");
        for w in &report.warnings {
            out.push_str(&format!("- {w}\n"));
        }
        out.push('\n');
    }

    out
}

/// Atomically writes a [`RegressionReport`] as pretty JSON using `<path>.tmp` + rename.
pub fn save_regression_report_atomic(
    path: impl AsRef<Path>,
    report: &RegressionReport,
) -> Result<(), RegressionIoError> {
    let bytes = serde_json::to_vec_pretty(report)?;
    write_bytes_atomic(path.as_ref(), &bytes)
}

/// Atomically writes UTF-8 text (such as a Markdown report) using `<path>.tmp` + rename.
pub fn save_text_atomic(path: impl AsRef<Path>, content: &str) -> Result<(), RegressionIoError> {
    write_bytes_atomic(path.as_ref(), content.as_bytes())
}

/// Loads a Schema v1 [`RegressionReport`] from JSON (tolerant of optional UTF-8 BOM).
pub fn load_regression_report(
    path: impl AsRef<Path>,
) -> Result<RegressionReport, RegressionIoError> {
    let raw = fs::read_to_string(path.as_ref())?;
    let trimmed = raw.strip_prefix('\u{feff}').unwrap_or(&raw);
    let report: RegressionReport = serde_json::from_str(trimmed)?;
    if report.schema_version > SCHEMA_VERSION {
        return Err(RegressionIoError::UnsupportedSchema {
            found: report.schema_version,
        });
    }
    Ok(report)
}

/// Loads a [`DesktopProbeSummary`] from JSON (tolerant of optional UTF-8 BOM).
pub fn load_desktop_probe(
    path: impl AsRef<Path>,
) -> Result<DesktopProbeSummary, RegressionIoError> {
    let raw = fs::read_to_string(path.as_ref())?;
    let trimmed = raw.strip_prefix('\u{feff}').unwrap_or(&raw);
    let probe: DesktopProbeSummary = serde_json::from_str(trimmed)?;
    Ok(probe)
}

fn write_bytes_atomic(path: &Path, bytes: &[u8]) -> Result<(), RegressionIoError> {
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent)?;
    }
    let tmp_path = atomic_tmp_path(path);
    fs::write(&tmp_path, bytes)?;
    fs::rename(&tmp_path, path)?;
    Ok(())
}

fn atomic_tmp_path(path: &Path) -> PathBuf {
    let mut os = path.as_os_str().to_os_string();
    os.push(".tmp");
    PathBuf::from(os)
}

fn pass_fail_label(ok: bool) -> &'static str {
    if ok { "PASS" } else { "FAIL" }
}

fn format_metric_value(value: f64, unit: MetricUnit) -> String {
    if !value.is_finite() {
        return "n/a".to_string();
    }
    match unit {
        MetricUnit::Iops | MetricUnit::Points => format!("{value:.1}"),
        _ => format!("{value:.2}"),
    }
}

fn format_hardware_summary(fp: &HardwareFingerprint) -> String {
    let mut parts = Vec::new();
    let cpu = fp.cpu_model.trim();
    if !cpu.is_empty() {
        if fp.physical_cores > 0 && fp.logical_processors > 0 {
            parts.push(format!(
                "{cpu} ({}C/{}T)",
                fp.physical_cores, fp.logical_processors
            ));
        } else {
            parts.push(cpu.to_string());
        }
    }
    let bios = fp.bios_version.trim();
    if !bios.is_empty() {
        parts.push(format!("BIOS {bios}"));
    }
    if fp.memory_total_gib.is_finite() && fp.memory_total_gib > 0.0 {
        match fp.memory_configured_mt_s {
            Some(mt) => parts.push(format!("{:.1} GiB @ {mt} MT/s", fp.memory_total_gib)),
            None => parts.push(format!("{:.1} GiB", fp.memory_total_gib)),
        }
    }
    let plan = fp.power_plan.trim();
    if !plan.is_empty() {
        parts.push(plan.to_string());
    }
    if parts.is_empty() {
        "unknown".to_string()
    } else {
        parts.join(" | ")
    }
}

fn utc_now_rfc3339() -> String {
    OffsetDateTime::now_utc()
        .format(&Rfc3339)
        .unwrap_or_else(|_| "1970-01-01T00:00:00Z".into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{ScenarioId, Subsystem};
    use std::time::{SystemTime, UNIX_EPOCH};

    fn make_result(
        id: &str,
        name: &str,
        unit: MetricUnit,
        direction: ScoreDirection,
        samples: &[f64],
        verification: VerificationStatus,
    ) -> WorkloadResult {
        WorkloadResult {
            workload_id: id.into(),
            display_name: name.into(),
            subsystem: Subsystem::Cpu,
            unit,
            direction,
            samples: samples.to_vec(),
            summary: compute_sample_stats(samples),
            normalized_score: 1000.0,
            duration_ms: 500,
            verification,
            started_at_utc: None,
            ended_at_utc: None,
            telemetry: None,
            series_points: vec![],
            attributes: BTreeMap::new(),
            extra_metrics: BTreeMap::new(),
        }
    }

    fn make_batch(id: &str, label: &str, results: Vec<WorkloadResult>) -> BenchmarkBatch {
        BenchmarkBatch {
            schema_version: SCHEMA_VERSION,
            id: id.into(),
            label: label.into(),
            tags: vec![],
            notes: String::new(),
            scenario_id: ScenarioId::Custom,
            created_at_utc: "2026-12-24T08:00:00Z".into(),
            app_version: "0.1.0".into(),
            hardware: HardwareFingerprint {
                cpu_model: "AMD Ryzen 9 9950X".into(),
                physical_cores: 16,
                logical_processors: 32,
                bios_version: "1402".into(),
                memory_total_gib: 64.0,
                memory_configured_mt_s: Some(6000),
                power_plan: "Balanced".into(),
                ..Default::default()
            },
            results,
            composite_score: Some(1500.0),
            warnings: vec![],
            baseline_version: Some("caliper-ref-2026-v1".into()),
            preset_id: None,
            preset_name: None,
            run_profile: None,
        }
    }

    fn healthy_probe() -> DesktopProbeSummary {
        DesktopProbeSummary {
            smoke_compare_exit_code: 0,
            idle_working_set_mib: 52.4,
            idle_cpu_pct: 0.12,
            child_process_count: 0,
            graceful_exit_code: 0,
            window_title: "Caliper".into(),
        }
    }

    fn stable_batches() -> Vec<BenchmarkBatch> {
        vec![
            make_batch(
                "b1",
                "run-1",
                vec![
                    make_result(
                        "cpu.fp64_gemm_mt.v2",
                        "CPU FP64 GEMM",
                        MetricUnit::Gflops,
                        ScoreDirection::HigherIsBetter,
                        &[1000.0, 1004.0, 996.0],
                        VerificationStatus::Passed {
                            checksum: "ok1".into(),
                        },
                    ),
                    make_result(
                        "mem.cache_latency_ladder.v1",
                        "Cache Latency Ladder",
                        MetricUnit::Nanoseconds,
                        ScoreDirection::LowerIsBetter,
                        &[65.0, 65.3, 64.7],
                        VerificationStatus::Passed {
                            checksum: "ok2".into(),
                        },
                    ),
                ],
            ),
            make_batch(
                "b2",
                "run-2",
                vec![
                    make_result(
                        "cpu.fp64_gemm_mt.v2",
                        "CPU FP64 GEMM",
                        MetricUnit::Gflops,
                        ScoreDirection::HigherIsBetter,
                        &[1005.0, 1002.0, 1008.0],
                        VerificationStatus::Passed {
                            checksum: "ok1".into(),
                        },
                    ),
                    make_result(
                        "mem.cache_latency_ladder.v1",
                        "Cache Latency Ladder",
                        MetricUnit::Nanoseconds,
                        ScoreDirection::LowerIsBetter,
                        &[64.8, 65.1, 64.9],
                        VerificationStatus::Passed {
                            checksum: "ok2".into(),
                        },
                    ),
                ],
            ),
            make_batch(
                "b3",
                "run-3",
                vec![
                    make_result(
                        "cpu.fp64_gemm_mt.v2",
                        "CPU FP64 GEMM",
                        MetricUnit::Gflops,
                        ScoreDirection::HigherIsBetter,
                        &[998.0, 1001.0, 1003.0],
                        VerificationStatus::Passed {
                            checksum: "ok1".into(),
                        },
                    ),
                    make_result(
                        "mem.cache_latency_ladder.v1",
                        "Cache Latency Ladder",
                        MetricUnit::Nanoseconds,
                        ScoreDirection::LowerIsBetter,
                        &[65.2, 64.9, 65.0],
                        VerificationStatus::Passed {
                            checksum: "ok2".into(),
                        },
                    ),
                ],
            ),
        ]
    }

    #[test]
    fn rejects_empty_and_insufficient_batches() {
        let th = RegressionThresholds::default();
        let empty = evaluate_regression(&[], None, None, &th);
        assert_eq!(empty.verdict, RegressionVerdict::Fail);
        assert_eq!(empty.batch_count, 0);
        assert!(!empty.failures.is_empty());

        let one = evaluate_regression(&stable_batches()[..1], None, None, &th);
        assert_eq!(one.verdict, RegressionVerdict::Fail);
        assert_eq!(one.batch_count, 1);
        assert!(one.failures.iter().any(|f| f.contains("Insufficient")));

        // Batches with zero workload results also fail.
        let empty_results = vec![
            make_batch("e1", "e1", vec![]),
            make_batch("e2", "e2", vec![]),
        ];
        let rep = evaluate_regression(&empty_results, None, None, &th);
        assert_eq!(rep.verdict, RegressionVerdict::Fail);
        assert!(
            rep.failures
                .iter()
                .any(|f| f.contains("No workload results"))
        );
    }

    #[test]
    fn passes_stable_verified_batches_with_healthy_desktop_probe() {
        let th = RegressionThresholds::default();
        let report = evaluate_regression(&stable_batches(), None, Some(healthy_probe()), &th);
        assert_eq!(report.schema_version, SCHEMA_VERSION);
        assert_eq!(report.verdict, RegressionVerdict::Pass);
        assert!(report.failures.is_empty());
        assert!(report.warnings.is_empty());
        assert_eq!(report.batch_count, 3);
        assert_eq!(report.workloads.len(), 2);
        assert!(report.workloads.iter().all(|w| w.all_verified));
        assert!(
            report
                .workloads
                .iter()
                .all(|w| w.worst_within_cv_pct < 2.0 && w.cross_batch_cv_pct < 2.0)
        );
    }

    #[test]
    fn fails_on_verification_failed_and_warns_on_not_applicable() {
        let th = RegressionThresholds::default();
        let mut batches = stable_batches();
        batches[1].results[0].verification = VerificationStatus::Failed {
            expected: "rel_err<1e-12".into(),
            actual: "rel_err=1.5e-5".into(),
        };
        let failed = evaluate_regression(&batches, None, None, &th);
        assert_eq!(failed.verdict, RegressionVerdict::Fail);
        assert!(!failed.workloads[0].all_verified);
        assert_eq!(failed.workloads[0].verdict, RegressionVerdict::Fail);
        assert!(
            failed
                .failures
                .iter()
                .any(|f| f.contains("verification failed"))
        );

        let mut na_batches = stable_batches();
        na_batches[0].results[1].verification = VerificationStatus::NotApplicable;
        let warned = evaluate_regression(&na_batches, None, None, &th);
        assert_eq!(warned.verdict, RegressionVerdict::Warn);
        assert!(!warned.workloads[1].all_verified);
        assert_eq!(warned.workloads[1].verdict, RegressionVerdict::Warn);
        assert!(warned.warnings.iter().any(|w| w.contains("not_applicable")));
    }

    #[test]
    fn fails_when_within_batch_or_cross_batch_cv_exceeds_limit() {
        let th = RegressionThresholds::default();

        // High within-batch CV (> 2%)
        let mut noisy_within = stable_batches();
        noisy_within[0].results[0] = make_result(
            "cpu.fp64_gemm_mt.v2",
            "CPU FP64 GEMM",
            MetricUnit::Gflops,
            ScoreDirection::HigherIsBetter,
            &[900.0, 1000.0, 1100.0],
            VerificationStatus::Passed {
                checksum: "ok".into(),
            },
        );
        let rep_within = evaluate_regression(&noisy_within, None, None, &th);
        assert_eq!(rep_within.verdict, RegressionVerdict::Fail);
        assert!(
            rep_within
                .failures
                .iter()
                .any(|f| f.contains("within-batch CV"))
        );

        // Low within-batch CV, high cross-batch drift (> 2%)
        let mut drift_cross = stable_batches();
        drift_cross[1].results[0] = make_result(
            "cpu.fp64_gemm_mt.v2",
            "CPU FP64 GEMM",
            MetricUnit::Gflops,
            ScoreDirection::HigherIsBetter,
            &[1150.0, 1151.0, 1149.0],
            VerificationStatus::Passed {
                checksum: "ok".into(),
            },
        );
        let rep_cross = evaluate_regression(&drift_cross, None, None, &th);
        assert_eq!(rep_cross.verdict, RegressionVerdict::Fail);
        assert!(
            rep_cross
                .failures
                .iter()
                .any(|f| f.contains("cross-batch CV"))
        );
    }

    #[test]
    fn evaluates_baseline_regression_for_higher_and_lower_is_better_directions() {
        let th = RegressionThresholds::default();
        let baseline = evaluate_regression(&stable_batches(), None, None, &th);
        assert_eq!(baseline.verdict, RegressionVerdict::Pass);

        // Identical batches vs baseline -> Pass with ~0% delta
        let same = evaluate_regression(&stable_batches(), Some(&baseline), None, &th);
        assert_eq!(same.verdict, RegressionVerdict::Pass);
        for w in &same.workloads {
            assert!(w.baseline_delta_pct.unwrap().abs() < 1e-6);
        }

        // HigherIsBetter drops 10% (1000 -> 900) => regression (-10% < -5%) => Fail
        let mut regressed_high = stable_batches();
        for b in &mut regressed_high {
            b.results[0] = make_result(
                "cpu.fp64_gemm_mt.v2",
                "CPU FP64 GEMM",
                MetricUnit::Gflops,
                ScoreDirection::HigherIsBetter,
                &[900.0, 901.0, 899.0],
                VerificationStatus::Passed {
                    checksum: "ok".into(),
                },
            );
        }
        let rep_high = evaluate_regression(&regressed_high, Some(&baseline), None, &th);
        assert_eq!(rep_high.verdict, RegressionVerdict::Fail);
        assert!(rep_high.workloads[0].baseline_delta_pct.unwrap() < -9.0);
        assert_eq!(rep_high.workloads[0].verdict, RegressionVerdict::Fail);

        // LowerIsBetter increases 10% (65 ns -> 71.5 ns) => regression (-10% < -5%) => Fail
        let mut regressed_low = stable_batches();
        for b in &mut regressed_low {
            b.results[1] = make_result(
                "mem.cache_latency_ladder.v1",
                "Cache Latency Ladder",
                MetricUnit::Nanoseconds,
                ScoreDirection::LowerIsBetter,
                &[71.5, 71.6, 71.4],
                VerificationStatus::Passed {
                    checksum: "ok".into(),
                },
            );
        }
        let rep_low = evaluate_regression(&regressed_low, Some(&baseline), None, &th);
        assert_eq!(rep_low.verdict, RegressionVerdict::Fail);
        assert!(rep_low.workloads[1].baseline_delta_pct.unwrap() < -9.0);
        assert_eq!(rep_low.workloads[1].verdict, RegressionVerdict::Fail);

        // LowerIsBetter decreases 10% (65 ns -> 58.5 ns) => improvement (+10%) => Pass
        let mut improved_low = stable_batches();
        for b in &mut improved_low {
            b.results[1] = make_result(
                "mem.cache_latency_ladder.v1",
                "Cache Latency Ladder",
                MetricUnit::Nanoseconds,
                ScoreDirection::LowerIsBetter,
                &[58.5, 58.6, 58.4],
                VerificationStatus::Passed {
                    checksum: "ok".into(),
                },
            );
        }
        let rep_imp = evaluate_regression(&improved_low, Some(&baseline), None, &th);
        assert_eq!(rep_imp.verdict, RegressionVerdict::Pass);
        assert!(rep_imp.workloads[1].baseline_delta_pct.unwrap() > 9.0);
    }

    #[test]
    fn fails_on_every_desktop_probe_threshold_violation() {
        let th = RegressionThresholds::default();
        let batches = stable_batches();

        let bad_cases = [
            DesktopProbeSummary {
                smoke_compare_exit_code: 1,
                ..healthy_probe()
            },
            DesktopProbeSummary {
                idle_working_set_mib: 85.0,
                ..healthy_probe()
            },
            DesktopProbeSummary {
                idle_cpu_pct: 0.85,
                ..healthy_probe()
            },
            DesktopProbeSummary {
                child_process_count: 1,
                ..healthy_probe()
            },
            DesktopProbeSummary {
                graceful_exit_code: -1,
                ..healthy_probe()
            },
        ];

        for (idx, probe) in bad_cases.into_iter().enumerate() {
            let rep = evaluate_regression(&batches, None, Some(probe), &th);
            assert_eq!(
                rep.verdict,
                RegressionVerdict::Fail,
                "desktop probe bad case #{idx} should fail"
            );
            assert!(
                rep.failures.iter().any(|f| f.starts_with("[desktop]")),
                "case #{idx} missing [desktop] failure message"
            );
        }
    }

    #[test]
    fn round_trips_json_and_renders_clean_markdown_without_middle_dot() {
        let th = RegressionThresholds::default();
        let baseline = evaluate_regression(&stable_batches(), None, None, &th);
        let report = evaluate_regression(
            &stable_batches(),
            Some(&baseline),
            Some(healthy_probe()),
            &th,
        );

        let json = serde_json::to_string_pretty(&report).expect("serialize");
        let parsed: RegressionReport = serde_json::from_str(&json).expect("deserialize");
        assert_eq!(parsed, report);

        // Minimal v1 JSON omitting optional fields deserializes via #[serde(default)].
        let minimal: RegressionReport = serde_json::from_str(r#"{"schema_version":1}"#).unwrap();
        assert_eq!(minimal.schema_version, 1);
        assert_eq!(minimal.thresholds, RegressionThresholds::default());

        // Atomic file round-trip + BOM tolerance.
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let dir =
            std::env::temp_dir().join(format!("caliper-reg-io-{}-{nanos}", std::process::id()));
        let report_path = dir.join("regression.json");
        save_regression_report_atomic(&report_path, &report).expect("save atomic");
        let loaded = load_regression_report(&report_path).expect("load atomic");
        assert_eq!(loaded, report);

        let probe_path = dir.join("probe-bom.json");
        let probe_json = format!(
            "\u{feff}{}",
            serde_json::to_string(&healthy_probe()).unwrap()
        );
        fs::write(&probe_path, probe_json).unwrap();
        let loaded_probe = load_desktop_probe(&probe_path).expect("load bom probe");
        assert_eq!(loaded_probe, healthy_probe());
        let _ = fs::remove_dir_all(&dir);

        // Markdown rendering checks (strictly no middle-dot concatenation).
        let md = format_regression_markdown(&report);
        assert!(!md.contains('·'), "Markdown must not contain middle dot");
        assert!(md.contains("# Caliper Regression Gate Report"));
        assert!(md.contains("`PASS`"));
        assert!(md.contains("`cpu.fp64_gemm_mt.v2`"));
        assert!(md.contains("`mem.cache_latency_ladder.v1`"));
        assert!(md.contains("## Desktop Stability Probe"));
        assert!(md.contains("52.40 MiB"));
    }
}
