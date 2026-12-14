use caliper_core::{
    BatchStore, ScenarioId, VerificationStatus, WorkloadResult, builtin_scenarios, compare_batches,
    default_data_dir,
};
use caliper_telemetry::collect_hardware_fingerprint;
use caliper_view_logic::render_comparison_text;
use caliper_workloads::{RunConfig, find_workload, run_scenario, run_workloads};
use std::env;
use std::path::PathBuf;
use std::process::ExitCode;

fn main() -> ExitCode {
    let args: Vec<String> = env::args().skip(1).collect();
    if args.is_empty() || matches!(args[0].as_str(), "-h" | "--help" | "help") {
        print_usage();
        return ExitCode::SUCCESS;
    }

    let result = match args[0].as_str() {
        "scenarios" => cmd_scenarios(),
        "inspect" => cmd_inspect(),
        "run" => cmd_run(&args[1..]),
        "list" => cmd_list(&args[1..]),
        "compare" => cmd_compare(&args[1..]),
        other => Err(format!("unknown subcommand '{other}'. Run with --help.")),
    };

    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(msg) => {
            eprintln!("error: {msg}");
            ExitCode::FAILURE
        }
    }
}

fn print_usage() {
    println!(
        "Caliper CLI v{} — Hardware Benchmarking & Multi-Batch Comparison\n\
         \n\
         USAGE:\n\
         \x20 caliper-cli scenarios\n\
         \x20 caliper-cli inspect\n\
         \x20 caliper-cli run [--scenario <id> | --workload <id1,id2>] --label <name> [--tags a,b] [--notes <text>] [--iterations N] [--threads N] [--soak-secs N] [--quick] [--data-dir <dir>]\n\
         \x20 caliper-cli list [--data-dir <dir>]\n\
         \x20 caliper-cli compare [--baseline <id>] [--all | <id1> <id2> ...] [--data-dir <dir>]\n\
         \n\
         SCENARIOS:\n\
         \x20 gaming | video_rendering | scientific_computing | deep_learning | overclock_tuning",
        env!("CARGO_PKG_VERSION")
    );
}

fn cmd_scenarios() -> Result<(), String> {
    println!("Available Benchmark Scenarios:\n");
    for s in builtin_scenarios() {
        let subsystems: Vec<&str> = s
            .focus_subsystems
            .iter()
            .map(|sub| sub.display_name())
            .collect();
        println!(
            "  {:<22} {} ({}) [{}]",
            s.id.as_str(),
            s.title_zh,
            s.name,
            subsystems.join(", ")
        );
        println!("    {}", s.description);
        let wids: Vec<String> = s
            .workloads
            .iter()
            .map(|w| format!("{} ({:.0}%)", w.workload_id, w.weight * 100.0))
            .collect();
        println!("    Workloads: {}\n", wids.join(" | "));
    }
    Ok(())
}

fn cmd_inspect() -> Result<(), String> {
    let fp = collect_hardware_fingerprint();
    println!("Detected Hardware Fingerprint:");
    println!(
        "  CPU        : {} ({}C / {}T)",
        fp.cpu_model, fp.physical_cores, fp.logical_processors
    );
    println!(
        "  Board/BIOS : {} {} (BIOS {})",
        fp.motherboard_vendor, fp.motherboard_product, fp.bios_version
    );
    println!(
        "  Memory     : {:.2} GiB @ {} MT/s ({} DIMMs)",
        fp.memory_total_gib,
        fp.memory_configured_mt_s
            .map_or_else(|| "unknown".into(), |v| v.to_string()),
        fp.memory_dimm_count
            .map_or_else(|| "?".into(), |v| v.to_string())
    );
    println!("  GPUs       : {}", fp.gpu_adapters.join(" | "));
    println!("  Storage    : {}", fp.storage_devices.join(" | "));
    println!("  OS         : {}", fp.os_version);
    println!("  Power Plan : {}", fp.power_plan);
    Ok(())
}

struct RunOptions {
    scenario: ScenarioId,
    workloads: Vec<String>,
    label: String,
    tags: Vec<String>,
    notes: String,
    iterations: usize,
    threads: Option<usize>,
    soak_secs: Option<u64>,
    quick: bool,
    data_dir: Option<PathBuf>,
}

fn parse_run_options(args: &[String]) -> Result<RunOptions, String> {
    let mut opts = RunOptions {
        scenario: ScenarioId::OverclockTuning,
        workloads: Vec::new(),
        label: "Unnamed Batch".to_string(),
        tags: Vec::new(),
        notes: String::new(),
        iterations: 3,
        threads: None,
        soak_secs: None,
        quick: false,
        data_dir: None,
    };

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--scenario" | "-s" => {
                i += 1;
                let raw = args.get(i).ok_or("missing value for --scenario")?;
                opts.scenario =
                    ScenarioId::parse(raw).ok_or_else(|| format!("unknown scenario '{raw}'"))?;
            }
            "--workload" | "-w" => {
                i += 1;
                let raw = args.get(i).ok_or("missing value for --workload")?;
                for id in raw.split(',').map(str::trim).filter(|s| !s.is_empty()) {
                    if find_workload(id).is_none() {
                        return Err(format!("unknown workload '{id}'"));
                    }
                    opts.workloads.push(id.to_string());
                }
            }
            "--label" | "-l" => {
                i += 1;
                opts.label = args.get(i).ok_or("missing value for --label")?.clone();
            }
            "--tags" => {
                i += 1;
                let raw = args.get(i).ok_or("missing value for --tags")?;
                opts.tags = raw
                    .split(',')
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty())
                    .collect();
            }
            "--notes" => {
                i += 1;
                opts.notes = args.get(i).ok_or("missing value for --notes")?.clone();
            }
            "--iterations" | "-n" => {
                i += 1;
                let raw = args.get(i).ok_or("missing value for --iterations")?;
                opts.iterations = raw
                    .parse::<usize>()
                    .map_err(|_| format!("invalid --iterations '{raw}'"))?;
            }
            "--threads" => {
                i += 1;
                let raw = args.get(i).ok_or("missing value for --threads")?;
                let parsed = raw
                    .parse::<usize>()
                    .map_err(|_| format!("invalid --threads '{raw}'"))?;
                if parsed == 0 {
                    return Err("--threads must be >= 1".into());
                }
                opts.threads = Some(parsed);
            }
            "--soak-secs" => {
                i += 1;
                let raw = args.get(i).ok_or("missing value for --soak-secs")?;
                let parsed = raw
                    .parse::<u64>()
                    .map_err(|_| format!("invalid --soak-secs '{raw}'"))?;
                if parsed == 0 {
                    return Err("--soak-secs must be >= 1".into());
                }
                opts.soak_secs = Some(parsed);
            }
            "--quick" => opts.quick = true,
            "--data-dir" => {
                i += 1;
                opts.data_dir = Some(PathBuf::from(
                    args.get(i).ok_or("missing value for --data-dir")?,
                ));
            }
            other => return Err(format!("unknown option '{other}'")),
        }
        i += 1;
    }

    Ok(opts)
}

fn cmd_run(args: &[String]) -> Result<(), String> {
    let opts = parse_run_options(args)?;

    println!("Collecting hardware fingerprint...");
    let hardware = collect_hardware_fingerprint();
    let cfg = RunConfig {
        iterations: if opts.quick {
            opts.iterations.clamp(1, 2)
        } else {
            opts.iterations
        },
        quick: opts.quick,
        cooldown_ms: if opts.quick { 0 } else { 500 },
        threads_override: opts.threads,
        soak_duration_secs: opts.soak_secs,
    };

    let batch = if opts.workloads.is_empty() {
        println!(
            "Running scenario '{}' (label='{}', iterations={}, quick={})...",
            opts.scenario.as_str(),
            opts.label,
            cfg.iterations,
            cfg.quick
        );
        run_scenario(
            opts.scenario,
            opts.label,
            opts.tags,
            opts.notes,
            hardware,
            &cfg,
            |wid, step, total| {
                println!("  [{step}/{total}] Executing {wid}...");
            },
        )
    } else {
        println!(
            "Running workloads [{}] (label='{}', iterations={}, quick={})...",
            opts.workloads.join(", "),
            opts.label,
            cfg.iterations,
            cfg.quick
        );
        run_workloads(
            &opts.workloads,
            opts.label,
            opts.tags,
            opts.notes,
            hardware,
            &cfg,
            |wid, step, total| {
                println!("  [{step}/{total}] Executing {wid}...");
            },
        )
    };

    let store = BatchStore::open(opts.data_dir.unwrap_or_else(default_data_dir))
        .map_err(|e| e.to_string())?;
    let path = store.save(&batch).map_err(|e| e.to_string())?;

    println!("\nBatch Saved: {} -> {}", batch.id, path.display());
    if let Some(comp) = batch.composite_score {
        println!("Composite Score: {comp:.1} pts");
    }
    for res in &batch.results {
        print_workload_result_line(res);
    }
    for w in &batch.warnings {
        println!("  [WARN] {w}");
    }
    Ok(())
}

fn print_workload_result_line(res: &WorkloadResult) {
    let verify = match &res.verification {
        VerificationStatus::Passed { .. } => "PASS",
        VerificationStatus::Failed { .. } => "FAIL",
        VerificationStatus::NotApplicable => "N/A",
    };
    let isa_part = res
        .attributes
        .get("simd_isa")
        .map(|isa| format!(", isa={isa}"))
        .unwrap_or_default();
    let metrics_part = if res.extra_metrics.is_empty() {
        String::new()
    } else {
        let items: Vec<String> = res
            .extra_metrics
            .iter()
            .map(|(k, &v)| format_extra_metric(k, v))
            .collect();
        format!(" [{}]", items.join(", "))
    };
    println!(
        "  - {:<40} {:>10.2} {:<8} (score {:>6.1}, CV {:.2}%, {}ms{}, verify={verify}){metrics_part}",
        res.display_name,
        res.summary.primary(),
        res.unit.symbol(),
        res.normalized_score,
        res.summary.cv_percent,
        res.duration_ms,
        isa_part,
    );
    if let Some(series_line) = format_series_summary(res) {
        println!("      {series_line}");
    }
}

fn format_extra_metric(key: &str, value: f64) -> String {
    if key.ends_with("_err") {
        format!("{key}={value:.2e}")
    } else {
        format!("{key}={value:.2}")
    }
}

fn format_series_summary(res: &WorkloadResult) -> Option<String> {
    if res.series_points.is_empty() {
        return None;
    }
    let items: Vec<String> = res
        .series_points
        .iter()
        .map(|p| format!("{}: {:.2}", p.x_label, p.y_value))
        .collect();
    Some(format!(
        "Series ({}): {}",
        res.unit.symbol(),
        items.join(" | ")
    ))
}

fn cmd_list(args: &[String]) -> Result<(), String> {
    let data_dir = extract_data_dir(args)?;
    let store = BatchStore::open(data_dir).map_err(|e| e.to_string())?;
    let batches = store.load_all().map_err(|e| e.to_string())?;
    if batches.is_empty() {
        println!("No batches found in {}", store.batches_dir().display());
        return Ok(());
    }
    println!(
        "{:<24} {:<26} {:<18} {:>9} {:>9}",
        "Batch ID", "Label", "Scenario", "Score", "RAM MT/s"
    );
    println!("{}", "-".repeat(92));
    for b in batches {
        let score = b
            .composite_score
            .map_or_else(|| "n/a".into(), |v| format!("{v:.1}"));
        let ram = b
            .hardware
            .memory_configured_mt_s
            .map_or_else(|| "?".into(), |v| v.to_string());
        println!(
            "{:<24} {:<26} {:<18} {:>9} {:>9}",
            b.id,
            b.label,
            b.scenario_id.as_str(),
            score,
            ram
        );
    }
    Ok(())
}

fn cmd_compare(args: &[String]) -> Result<(), String> {
    let mut data_dir: Option<PathBuf> = None;
    let mut baseline: Option<String> = None;
    let mut all = false;
    let mut ids: Vec<String> = Vec::new();

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--data-dir" => {
                i += 1;
                data_dir = Some(PathBuf::from(
                    args.get(i).ok_or("missing value for --data-dir")?,
                ));
            }
            "--baseline" | "-b" => {
                i += 1;
                baseline = Some(args.get(i).ok_or("missing value for --baseline")?.clone());
            }
            "--all" => all = true,
            other if other.starts_with('-') => return Err(format!("unknown option '{other}'")),
            id => ids.push(id.to_string()),
        }
        i += 1;
    }

    let store =
        BatchStore::open(data_dir.unwrap_or_else(default_data_dir)).map_err(|e| e.to_string())?;
    let stored = store.load_all().map_err(|e| e.to_string())?;
    let selected = if all || ids.is_empty() {
        stored
    } else {
        stored
            .into_iter()
            .filter(|b| ids.iter().any(|q| b.id == *q || b.id.ends_with(q)))
            .collect()
    };
    if selected.is_empty() {
        return Err("no matching batches found to compare".into());
    }

    let base_id = baseline
        .and_then(|q| {
            selected
                .iter()
                .find(|b| b.id == q || b.id.ends_with(&q))
                .map(|b| b.id.clone())
        })
        .unwrap_or_else(|| selected[0].id.clone());

    let report = compare_batches(&selected, &base_id)
        .ok_or_else(|| "failed to build comparison report".to_string())?;
    println!("{}", render_comparison_text(&report));
    Ok(())
}

fn extract_data_dir(args: &[String]) -> Result<PathBuf, String> {
    let mut i = 0;
    while i < args.len() {
        if args[i] == "--data-dir" {
            let val = args.get(i + 1).ok_or("missing value for --data-dir")?;
            return Ok(PathBuf::from(val));
        }
        i += 1;
    }
    Ok(default_data_dir())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_threads_option_and_rejects_zero() {
        let args: Vec<String> = vec![
            "--workload".into(),
            "cpu.thread_scaling.v1".into(),
            "--threads".into(),
            "8".into(),
            "--label".into(),
            "t8".into(),
        ];
        let opts = parse_run_options(&args).expect("valid options");
        assert_eq!(opts.threads, Some(8));
        assert_eq!(opts.workloads, vec!["cpu.thread_scaling.v1"]);

        let bad_zero: Vec<String> = vec!["--threads".into(), "0".into()];
        assert!(parse_run_options(&bad_zero).is_err());

        let bad_nan: Vec<String> = vec!["--threads".into(), "abc".into()];
        assert!(parse_run_options(&bad_nan).is_err());
    }

    #[test]
    fn parses_soak_secs_option_and_rejects_invalid_values() {
        let args: Vec<String> = vec![
            "--workload".into(),
            "cpu.thermal_soak.v1".into(),
            "--soak-secs".into(),
            "180".into(),
            "--label".into(),
            "soak-3m".into(),
        ];
        let opts = parse_run_options(&args).expect("valid soak options");
        assert_eq!(opts.soak_secs, Some(180));
        assert_eq!(opts.workloads, vec!["cpu.thermal_soak.v1"]);

        assert!(parse_run_options(&["--soak-secs".into(), "0".into()]).is_err());
        assert!(parse_run_options(&["--soak-secs".into(), "-5".into()]).is_err());
        assert!(parse_run_options(&["--soak-secs".into(), "abc".into()]).is_err());
        assert!(parse_run_options(&["--soak-secs".into()]).is_err());
    }

    #[test]
    fn formats_error_and_regular_extra_metrics_distinctly() {
        assert_eq!(
            format_extra_metric("residual_rel_err", 1.25e-13),
            "residual_rel_err=1.25e-13"
        );
        assert_eq!(format_extra_metric("mp_ratio", 14.376), "mp_ratio=14.38");
    }
}
