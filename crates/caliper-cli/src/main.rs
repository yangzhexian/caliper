use caliper_core::{BatchStore, ScenarioId, builtin_scenarios, compare_batches, default_data_dir};
use caliper_telemetry::collect_hardware_fingerprint;
use caliper_view_logic::render_comparison_text;
use caliper_workloads::{RunConfig, run_scenario};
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
         \x20 caliper-cli run --scenario <id> --label <name> [--tags a,b] [--notes <text>] [--iterations N] [--quick] [--data-dir <dir>]\n\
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

fn cmd_run(args: &[String]) -> Result<(), String> {
    let mut scenario = ScenarioId::OverclockTuning;
    let mut label = "Unnamed Batch".to_string();
    let mut tags: Vec<String> = Vec::new();
    let mut notes = String::new();
    let mut iterations: usize = 3;
    let mut quick = false;
    let mut data_dir: Option<PathBuf> = None;

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--scenario" | "-s" => {
                i += 1;
                let raw = args.get(i).ok_or("missing value for --scenario")?;
                scenario =
                    ScenarioId::parse(raw).ok_or_else(|| format!("unknown scenario '{raw}'"))?;
            }
            "--label" | "-l" => {
                i += 1;
                label = args.get(i).ok_or("missing value for --label")?.clone();
            }
            "--tags" => {
                i += 1;
                let raw = args.get(i).ok_or("missing value for --tags")?;
                tags = raw
                    .split(',')
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty())
                    .collect();
            }
            "--notes" => {
                i += 1;
                notes = args.get(i).ok_or("missing value for --notes")?.clone();
            }
            "--iterations" | "-n" => {
                i += 1;
                let raw = args.get(i).ok_or("missing value for --iterations")?;
                iterations = raw
                    .parse::<usize>()
                    .map_err(|_| format!("invalid --iterations '{raw}'"))?;
            }
            "--quick" => quick = true,
            "--data-dir" => {
                i += 1;
                data_dir = Some(PathBuf::from(
                    args.get(i).ok_or("missing value for --data-dir")?,
                ));
            }
            other => return Err(format!("unknown option '{other}'")),
        }
        i += 1;
    }

    println!("Collecting hardware fingerprint...");
    let hardware = collect_hardware_fingerprint();
    let cfg = RunConfig {
        iterations: if quick {
            iterations.clamp(1, 2)
        } else {
            iterations
        },
        quick,
        cooldown_ms: if quick { 0 } else { 500 },
        threads_override: None,
    };

    println!(
        "Running scenario '{}' (label='{}', iterations={}, quick={})...",
        scenario.as_str(),
        label,
        cfg.iterations,
        cfg.quick
    );
    let batch = run_scenario(
        scenario,
        label,
        tags,
        notes,
        hardware,
        &cfg,
        |wid, step, total| {
            println!("  [{step}/{total}] Executing {wid}...");
        },
    );

    let store =
        BatchStore::open(data_dir.unwrap_or_else(default_data_dir)).map_err(|e| e.to_string())?;
    let path = store.save(&batch).map_err(|e| e.to_string())?;

    println!("\nBatch Saved: {} -> {}", batch.id, path.display());
    if let Some(comp) = batch.composite_score {
        println!("Composite Score: {comp:.1} pts");
    }
    for res in &batch.results {
        println!(
            "  - {:<36} {:>10.2} {:<8} (score {:>6.1}, CV {:.2}%, {}ms)",
            res.display_name,
            res.summary.primary(),
            res.unit.symbol(),
            res.normalized_score,
            res.summary.cv_percent,
            res.duration_ms
        );
    }
    for w in &batch.warnings {
        println!("  [WARN] {w}");
    }
    Ok(())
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
