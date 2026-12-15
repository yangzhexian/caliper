use crate::i18n::{Lang, tr, trf, workload_name};
use caliper_core::TelemetrySummary;
use serde::{Deserialize, Serialize};

/// Pure view model for the benchmark execution progress bar and status banner.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RunProgressView {
    /// Progress bar completion percentage in `0.0..=100.0`.
    pub percent: f32,
    pub step: usize,
    pub total: usize,
    pub step_label: String,
    pub status_text: String,
}

/// Parses a comma-separated tag list (supporting ASCII `,` and full-width `，`),
/// trimming whitespace, removing empty tokens, and deduplicating while preserving order.
pub fn parse_tags(raw: &str) -> Vec<String> {
    let mut out = Vec::new();
    for token in raw.split([',', '，']) {
        let trimmed = token.trim();
        if trimmed.is_empty() {
            continue;
        }
        if !out.iter().any(|existing: &String| existing == trimmed) {
            out.push(trimmed.to_string());
        }
    }
    out
}

/// Formats a normalized tag slice back into a comma-separated editable string.
pub fn format_tags(tags: &[String]) -> String {
    tags.join(", ")
}

/// Resolves a batch label from user input, falling back to a readable scenario label when blank.
pub fn resolve_batch_label(raw: &str, scenario_name: &str, quick: bool) -> String {
    let trimmed = raw.trim();
    if !trimmed.is_empty() {
        return trimmed.to_string();
    }
    if quick {
        format!("{scenario_name} (Quick)")
    } else {
        scenario_name.to_string()
    }
}

/// Computes deterministic progress percentage, step ratio label, and localized status text for the
/// Run page.
pub fn compute_run_progress(
    lang: Lang,
    workload_id: Option<&str>,
    step: usize,
    total: usize,
    is_running: bool,
    completed: bool,
) -> RunProgressView {
    if completed {
        return RunProgressView {
            percent: 100.0,
            step: total,
            total,
            step_label: format!("{total} / {total}"),
            status_text: tr(lang, "Completed").to_string(),
        };
    }

    if !is_running {
        return RunProgressView {
            percent: 0.0,
            step: 0,
            total,
            step_label: String::new(),
            status_text: tr(lang, "Ready").to_string(),
        };
    }

    if total == 0 {
        return RunProgressView {
            percent: 0.0,
            step: 0,
            total: 0,
            step_label: String::new(),
            status_text: tr(lang, "Preparing…").to_string(),
        };
    }

    let clamped_step = step.min(total);
    let completed_before = clamped_step.saturating_sub(1);
    let percent = ((completed_before as f32 / total as f32) * 100.0).clamp(0.0, 99.0);
    let step_label = format!("{clamped_step} / {total}");
    let status_text = match workload_id.map(str::trim).filter(|s| !s.is_empty()) {
        Some(wid) => trf(lang, "Running {0}", &[&workload_name(lang, wid, wid)]),
        None => tr(lang, "Preparing…").to_string(),
    };

    RunProgressView {
        percent,
        step: clamped_step,
        total,
        step_label,
        status_text,
    }
}

/// Formats a compact single-line telemetry status readout (e.g.
/// `CPU 4.85 GHz · 82% | GPU 58°C · 148W | RAM 24.8 GiB`).
///
/// Returns `None` when no finite sensor fields are present.
pub fn format_compact_telemetry(lang: Lang, summary: &TelemetrySummary) -> Option<String> {
    let mut sections = Vec::with_capacity(3);

    if let Some(cpu) = format_cpu_segment(summary) {
        sections.push(cpu);
    }
    if let Some(gpu) = format_gpu_segment(summary) {
        sections.push(gpu);
    }
    if let Some(ram) = summary
        .avg_mem_used_gib
        .filter(|v| v.is_finite() && *v > 0.0)
    {
        sections.push(format!("{} {ram:.1} GiB", tr(lang, "RAM")));
    }

    if sections.is_empty() {
        None
    } else {
        Some(sections.join(" | "))
    }
}

/// Formats the Run page telemetry status bar with appropriate idle/disabled fallbacks.
pub fn format_compact_telemetry_bar(
    lang: Lang,
    summary: Option<&TelemetrySummary>,
    telemetry_enabled: bool,
    is_running: bool,
) -> String {
    if !telemetry_enabled {
        return tr(lang, "Telemetry off").to_string();
    }
    if let Some(formatted) = summary.and_then(|s| format_compact_telemetry(lang, s)) {
        return formatted;
    }
    if is_running {
        tr(lang, "Sampling sensors…").to_string()
    } else {
        tr(lang, "Telemetry captured during runs").to_string()
    }
}

/// Normalizes an optional text setting input, converting blank/whitespace-only text to `None`.
pub fn normalize_optional_setting(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_string())
    }
}

/// Parses a cooldown interval in milliseconds from user text input, clamping to `0..=60_000`.
pub fn parse_cooldown_ms(raw: &str, fallback: u64) -> u64 {
    raw.trim()
        .parse::<u64>()
        .map(|v| v.min(60_000))
        .unwrap_or(fallback)
}

fn format_cpu_segment(summary: &TelemetrySummary) -> Option<String> {
    let mut parts = Vec::with_capacity(4);
    if let Some(mhz) = summary
        .avg_effective_clock_mhz
        .or(summary.avg_cpu_clock_mhz)
        .filter(|v| v.is_finite() && *v > 0.0)
    {
        if mhz >= 1000.0 {
            parts.push(format!("{:.2} GHz", mhz / 1000.0));
        } else {
            parts.push(format!("{mhz:.0} MHz"));
        }
    }
    if let Some(util) = summary
        .avg_cpu_util_pct
        .filter(|v| v.is_finite() && *v >= 0.0)
    {
        parts.push(format!("{util:.0}%"));
    }
    if let Some(watts) = summary
        .avg_cpu_power_w
        .filter(|v| v.is_finite() && *v > 0.0)
    {
        parts.push(format!("{watts:.0}W"));
    }
    if let Some(temp) = summary
        .peak_cpu_temp_c
        .or(summary.avg_cpu_temp_c)
        .filter(|v| v.is_finite())
    {
        parts.push(format!("{temp:.0}°C"));
    }

    if parts.is_empty() {
        None
    } else {
        Some(format!("CPU {}", parts.join(" · ")))
    }
}

fn format_gpu_segment(summary: &TelemetrySummary) -> Option<String> {
    let mut parts = Vec::with_capacity(4);
    if let Some(temp) = summary
        .peak_gpu_temp_c
        .or(summary.avg_gpu_temp_c)
        .filter(|v| v.is_finite())
    {
        parts.push(format!("{temp:.0}°C"));
    }
    if let Some(watts) = summary
        .avg_gpu_power_w
        .filter(|v| v.is_finite() && *v > 0.0)
    {
        parts.push(format!("{watts:.0}W"));
    }
    if let Some(mhz) = summary
        .avg_gpu_clock_mhz
        .filter(|v| v.is_finite() && *v > 0.0)
    {
        parts.push(format!("{mhz:.0} MHz"));
    }
    if let Some(vram) = summary
        .peak_gpu_mem_used_mib
        .filter(|v| v.is_finite() && *v > 0.0)
    {
        parts.push(format!("{vram:.0} MiB"));
    }

    if parts.is_empty() {
        None
    } else {
        Some(format!("GPU {}", parts.join(" · ")))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_and_deduplicates_tags_preserving_order() {
        let tags = parse_tags(" bios:1402, ram:expo6000 , , pbo:co-15，bios:1402,  ram:expo6000 ");
        assert_eq!(tags, vec!["bios:1402", "ram:expo6000", "pbo:co-15"]);
        assert_eq!(format_tags(&tags), "bios:1402, ram:expo6000, pbo:co-15");
        assert!(parse_tags("  , ， ").is_empty());
    }

    #[test]
    fn resolves_batch_label_with_scenario_fallback() {
        assert_eq!(
            resolve_batch_label("  BIOS 1402 | CO -15 ", "Overclock & Tuning", true),
            "BIOS 1402 | CO -15"
        );
        assert_eq!(
            resolve_batch_label("   ", "Overclock & Tuning", true),
            "Overclock & Tuning (Quick)"
        );
        assert_eq!(resolve_batch_label("", "Gaming", false), "Gaming");
    }

    #[test]
    fn computes_run_progress_across_idle_running_and_completed_states() {
        let idle = compute_run_progress(Lang::En, None, 0, 5, false, false);
        assert_eq!(idle.percent, 0.0);
        assert_eq!(idle.step_label, "");
        assert_eq!(idle.status_text, "Ready");

        let step1 = compute_run_progress(Lang::En, Some("cpu.scalar_boost.v1"), 1, 5, true, false);
        assert_eq!(step1.percent, 0.0);
        assert_eq!(step1.step_label, "1 / 5");
        assert_eq!(step1.status_text, "Running CPU Single-Core Boost");

        let step1_zh =
            compute_run_progress(Lang::Zh, Some("cpu.scalar_boost.v1"), 1, 5, true, false);
        assert_eq!(step1_zh.status_text, "正在运行 CPU 单核睿频");

        let step3 = compute_run_progress(Lang::En, Some("cpu.fft_fp64_mt.v1"), 3, 5, true, false);
        assert!((step3.percent - 40.0).abs() < 1e-4);
        assert_eq!(step3.step_label, "3 / 5");

        let done = compute_run_progress(Lang::Zh, None, 5, 5, false, true);
        assert_eq!(done.percent, 100.0);
        assert_eq!(done.step_label, "5 / 5");
        assert_eq!(done.status_text, "已完成");

        let empty_running = compute_run_progress(Lang::En, None, 1, 0, true, false);
        assert_eq!(empty_running.percent, 0.0);
        assert_eq!(empty_running.status_text, "Preparing…");

        let unknown = compute_run_progress(Lang::Zh, Some("custom.kernel.v1"), 2, 3, true, false);
        assert_eq!(unknown.status_text, "正在运行 custom.kernel.v1");
    }

    #[test]
    fn formats_compact_telemetry_bar_for_full_partial_and_empty_summaries() {
        let full = TelemetrySummary {
            avg_cpu_clock_mhz: Some(4850.0),
            avg_cpu_util_pct: Some(82.4),
            peak_gpu_temp_c: Some(58.2),
            avg_gpu_power_w: Some(148.1),
            avg_mem_used_gib: Some(24.8),
            ..Default::default()
        };
        assert_eq!(
            format_compact_telemetry(Lang::En, &full).as_deref(),
            Some("CPU 4.85 GHz · 82% | GPU 58°C · 148W | RAM 24.8 GiB")
        );
        assert_eq!(
            format_compact_telemetry(Lang::Zh, &full).as_deref(),
            Some("CPU 4.85 GHz · 82% | GPU 58°C · 148W | 内存 24.8 GiB")
        );

        let partial = TelemetrySummary {
            avg_cpu_clock_mhz: Some(950.0),
            avg_cpu_power_w: Some(65.0),
            peak_cpu_temp_c: Some(71.0),
            ..Default::default()
        };
        assert_eq!(
            format_compact_telemetry(Lang::En, &partial).as_deref(),
            Some("CPU 950 MHz · 65W · 71°C")
        );

        let empty = TelemetrySummary::default();
        assert_eq!(format_compact_telemetry(Lang::En, &empty), None);
        assert_eq!(
            format_compact_telemetry_bar(Lang::En, Some(&empty), true, true),
            "Sampling sensors…"
        );
        assert_eq!(
            format_compact_telemetry_bar(Lang::Zh, Some(&full), false, true),
            "遥测已关闭"
        );
        assert_eq!(
            format_compact_telemetry_bar(Lang::Zh, None, true, false),
            "运行期间自动采集遥测"
        );
    }

    #[test]
    fn normalizes_settings_inputs_safely() {
        assert_eq!(normalize_optional_setting("   "), None);
        assert_eq!(
            normalize_optional_setting(" D:\\bench "),
            Some("D:\\bench".to_string())
        );
        assert_eq!(parse_cooldown_ms("750", 500), 750);
        assert_eq!(parse_cooldown_ms("999999", 500), 60_000);
        assert_eq!(parse_cooldown_ms("abc", 500), 500);
    }
}
