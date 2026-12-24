use caliper_core::{
    BASELINE_REFERENCE_PROFILE, BASELINE_VERSION, BatchStore, CustomPreset, DEFAULT_STRESS_MINUTES,
    MAX_STRESS_MINUTES, MIN_STRESS_MINUTES, MetricUnit, PresetStore, RegressionReport,
    RegressionThresholds, RegressionVerdict, ScenarioId, ScenarioWorkloadWeight, ScoreDirection,
    StressIntensity, StressTarget, Subsystem, TelemetryProvider, TelemetrySummary,
    VerificationStatus, WorkloadResult, all_baselines, builtin_scenarios, compare_batches,
    default_data_dir, evaluate_regression, find_scenario, format_regression_markdown,
    load_desktop_probe, load_regression_report, save_regression_report_atomic, save_text_atomic,
};
use caliper_telemetry::{
    ARGUS_HIST_SOURCE, CorrelateOptions, DEFAULT_WINDOW_TOLERANCE_MS, HWINFO_CSV_SOURCE,
    LiveTelemetryProvider, PawnIoStatus, batch_time_window_utc, collect_hardware_fingerprint,
    correlate_batch_telemetry, default_argus_history_dir, find_argus_hist_files_for_window,
    is_process_elevated, merge_telemetry_streams, parse_argus_hist_file, parse_hwinfo_csv_file,
    probe_live_telemetry, probe_pawnio_status,
};
use caliper_view_logic::{
    Lang, ReportFormat, ReportInput, ReportOptions, ReportTheme, export_format,
    format_points_number, png_dimensions, render_comparison_text,
};
use caliper_workloads::{
    RunConfig, StressRunConfig, active_workloads_for_subsystems, find_workload,
    run_custom_preset_with_telemetry, run_scenario_with_telemetry, run_sustained_stress,
    run_workloads_with_telemetry,
};
use std::collections::BTreeMap;
use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use time::OffsetDateTime;

fn main() -> ExitCode {
    let args: Vec<String> = env::args().skip(1).collect();
    if args.is_empty() || matches!(args[0].as_str(), "-h" | "--help" | "help") {
        print_usage();
        return ExitCode::SUCCESS;
    }

    if args[0].as_str() == "verify-regression" {
        return match cmd_verify_regression(&args[1..]) {
            Ok(code) => code,
            Err(msg) => {
                eprintln!("error: {msg}");
                ExitCode::FAILURE
            }
        };
    }

    let result = match args[0].as_str() {
        "scenarios" => cmd_scenarios(),
        "baselines" => cmd_baselines(&args[1..]),
        "presets" => cmd_presets(&args[1..]),
        "inspect" => cmd_inspect(),
        "telemetry" => cmd_telemetry(&args[1..]),
        "run" => cmd_run(&args[1..]),
        "stress" => cmd_stress(&args[1..]),
        "list" => cmd_list(&args[1..]),
        "compare" => cmd_compare(&args[1..]),
        "export" => cmd_export(&args[1..]),
        "import-telemetry" => cmd_import_telemetry(&args[1..]),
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
         \x20 caliper-cli baselines [--all]\n\
         \x20 caliper-cli presets list [--data-dir <dir>]\n\
         \x20 caliper-cli presets show <id_or_name> [--data-dir <dir>]\n\
         \x20 caliper-cli presets create --name <name> (--workloads <id[:weight],...> | --from-scenario <id>) [--desc <text>] [--iterations N] [--cooldown-ms N] [--soak-secs N] [--data-dir <dir>]\n\
         \x20 caliper-cli presets delete <id_or_name> [--data-dir <dir>]\n\
         \x20 caliper-cli inspect\n\
         \x20 caliper-cli telemetry [--gpu <name>]\n\
         \x20 caliper-cli run [--scenario <id> | --preset <id_or_name> | --workload <id1,id2>] [--subsystem <list>] [--storage-dir <dir>] [--gpu <name>] --label <name> [--tags a,b] [--notes <text>] [--iterations N] [--threads N] [--soak-secs N] [--quick] [--no-telemetry] [--data-dir <dir>]\n\
         \x20 caliper-cli stress [--target cpu|gpu|both] [--intensity standard|max|thermal|hotspot] [--minutes N | --seconds N] [--label <name>] [--tags a,b] [--notes <text>] [--gpu <name>] [--threads N] [--no-telemetry] [--data-dir <dir>]\n\
         \x20 caliper-cli list [--data-dir <dir>]\n\
         \x20 caliper-cli compare [--baseline <id>] [--all | <id1> <id2> ...] [--data-dir <dir>]\n\
         \x20 caliper-cli export (--all | <id1> <id2> ...) [--baseline <id>] [--format md|csv|html|svg|png|bundle] [--theme dark|light] [--lang zh|en] [--out <path>] [--data-dir <dir>]\n\
         \x20 caliper-cli import-telemetry --batch <id|latest> (--argus <auto|path> | --hwinfo <csv_path>) [--tz-offset-mins N] [--prefer-import] [--tolerance-ms N] [--data-dir <dir>]\n\
         \x20 caliper-cli verify-regression [--data-dir <dir>] [--baseline <report.json>] [--min-batches N] [--max-cv pct] [--max-cross-cv pct] [--max-regression pct] [--desktop-probe <probe.json>] [--max-desktop-mem-mib MiB] [--max-desktop-cpu-pct pct] [--json-out <path>] [--md-out <path>]\n\
         \n\
         SCENARIOS:\n\
         \x20 gaming | video_rendering | scientific_computing | deep_learning | overclock_tuning\n\
         \n\
         SUBSYSTEMS:\n\
         \x20 cpu | memory (mem, ram) | gpu | storage (disk, ssd) | system\n\
         \n\
         DATA DIRECTORY (when --data-dir is omitted):\n\
         \x20 1. %CALIPER_DATA_DIR%\n\
         \x20 2. <workspace>/data when running from a Cargo target directory (development)\n\
         \x20 3. <exe_dir>/data (portable, next to the executable)\n\
         \x20 4. %LOCALAPPDATA%\\dev.caliper.bench when the executable directory is read-only\n\
         \x20 Current default: {}",
        env!("CARGO_PKG_VERSION"),
        default_data_dir().display()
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

fn format_baselines_report(include_legacy: bool) -> String {
    let mut out = String::new();
    let p = BASELINE_REFERENCE_PROFILE;
    out.push_str(&format!(
        "Caliper Scoring Reference Baselines ({BASELINE_VERSION})\n"
    ));
    out.push_str(&"=".repeat(96));
    out.push('\n');
    out.push_str(&format!(
        "Reference Platform (= {} pts per workload):\n",
        p.anchor_points
    ));
    out.push_str(&format!("  CPU     : {}\n", p.cpu));
    out.push_str(&format!("  Memory  : {}\n", p.memory));
    out.push_str(&format!("  GPU     : {}\n", p.gpu));
    out.push_str(&format!("  Storage : {}\n\n", p.storage));

    out.push_str(&format!(
        "{:<30} {:<8} {:>12} {:<8} {:<6} {}\n",
        "Workload ID", "Subsys", "Ref (1000p)", "Unit", "Dir", "Rationale"
    ));
    out.push_str(&"-".repeat(120));
    out.push('\n');

    let mut legacy_count = 0usize;
    for entry in all_baselines() {
        if entry.is_legacy {
            legacy_count += 1;
            if !include_legacy {
                continue;
            }
        }
        let subsystem = find_workload(entry.workload_id)
            .map(|w| w.subsystem().display_name())
            .unwrap_or("Other");
        let dir = match entry.direction {
            ScoreDirection::HigherIsBetter => "High",
            ScoreDirection::LowerIsBetter => "Low",
        };
        let ref_str = format_baseline_reference(entry.reference_value, entry.unit);
        let id_col = if entry.is_legacy {
            format!("{} [legacy]", entry.workload_id)
        } else {
            entry.workload_id.to_string()
        };
        out.push_str(&format!(
            "{:<30} {:<8} {:>12} {:<8} {:<6} {}\n",
            id_col,
            subsystem,
            ref_str,
            entry.unit.symbol(),
            dir,
            entry.rationale
        ));
    }

    if !include_legacy && legacy_count > 0 {
        out.push_str(&format!(
            "\nNote: {legacy_count} legacy compatibility baselines hidden (pass --all to include).\n"
        ));
    }
    out
}

fn format_baseline_reference(value: f64, unit: MetricUnit) -> String {
    match unit {
        MetricUnit::Points | MetricUnit::Iops | MetricUnit::MbPerSec => format!("{value:.0}"),
        MetricUnit::Gflops if value >= 1000.0 => format!("{value:.0}"),
        _ => format!("{value:.1}"),
    }
}

fn cmd_baselines(args: &[String]) -> Result<(), String> {
    let mut include_legacy = false;
    for arg in args {
        match arg.as_str() {
            "--all" => include_legacy = true,
            other => return Err(format!("unknown option '{other}' for baselines")),
        }
    }
    print!("{}", format_baselines_report(include_legacy));
    Ok(())
}

#[derive(Debug, Clone, PartialEq)]
enum PresetCreateSource {
    Workloads(Vec<ScenarioWorkloadWeight>),
    FromScenario(ScenarioId),
}

#[derive(Debug, Clone, PartialEq)]
struct PresetCreateOptions {
    name: String,
    source: PresetCreateSource,
    description: Option<String>,
    iterations: Option<usize>,
    cooldown_ms: Option<u64>,
    soak_secs: Option<u64>,
    data_dir: Option<PathBuf>,
}

fn parse_weighted_workload_list(raw: &str) -> Result<Vec<ScenarioWorkloadWeight>, String> {
    let mut out = Vec::new();
    for token in raw.split(',').map(str::trim).filter(|s| !s.is_empty()) {
        let (id_raw, weight) = match token.split_once(':') {
            Some((id_part, weight_part)) => {
                let w = weight_part.trim().parse::<f64>().map_err(|_| {
                    format!("invalid weight '{weight_part}' for workload '{id_part}'")
                })?;
                if !w.is_finite() || w <= 0.0 {
                    return Err(format!(
                        "weight for workload '{id_part}' must be finite and > 0 (got '{weight_part}')"
                    ));
                }
                (id_part.trim(), w)
            }
            None => (token, 1.0),
        };
        if id_raw.is_empty() {
            return Err("empty workload id in --workloads".into());
        }
        if find_workload(id_raw).is_none() {
            return Err(format!("unknown workload '{id_raw}'"));
        }
        out.push(ScenarioWorkloadWeight {
            workload_id: id_raw.to_string(),
            weight,
        });
    }
    if out.is_empty() {
        return Err("--workloads must specify at least one workload".into());
    }
    Ok(out)
}

fn parse_preset_create_options(args: &[String]) -> Result<PresetCreateOptions, String> {
    let mut name: Option<String> = None;
    let mut workloads: Option<Vec<ScenarioWorkloadWeight>> = None;
    let mut from_scenario: Option<ScenarioId> = None;
    let mut description: Option<String> = None;
    let mut iterations: Option<usize> = None;
    let mut cooldown_ms: Option<u64> = None;
    let mut soak_secs: Option<u64> = None;
    let mut data_dir: Option<PathBuf> = None;

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--name" => {
                i += 1;
                let raw = args.get(i).ok_or("missing value for --name")?.trim();
                if raw.is_empty() {
                    return Err("empty value for --name".into());
                }
                name = Some(raw.to_string());
            }
            "--workloads" => {
                i += 1;
                let raw = args.get(i).ok_or("missing value for --workloads")?;
                let parsed = parse_weighted_workload_list(raw)?;
                workloads.get_or_insert_with(Vec::new).extend(parsed);
            }
            "--from-scenario" => {
                i += 1;
                let raw = args.get(i).ok_or("missing value for --from-scenario")?;
                let scenario =
                    ScenarioId::parse(raw).ok_or_else(|| format!("unknown scenario '{raw}'"))?;
                if scenario == ScenarioId::Custom {
                    return Err("--from-scenario requires a built-in scenario, not 'custom'".into());
                }
                from_scenario = Some(scenario);
            }
            "--desc" | "--description" => {
                i += 1;
                description = Some(args.get(i).ok_or("missing value for --desc")?.clone());
            }
            "--iterations" | "-n" => {
                i += 1;
                let raw = args.get(i).ok_or("missing value for --iterations")?;
                let parsed = raw
                    .parse::<usize>()
                    .map_err(|_| format!("invalid --iterations '{raw}'"))?;
                if !(1..=20).contains(&parsed) {
                    return Err("--iterations must be within 1..=20".into());
                }
                iterations = Some(parsed);
            }
            "--cooldown-ms" => {
                i += 1;
                let raw = args.get(i).ok_or("missing value for --cooldown-ms")?;
                let parsed = raw
                    .parse::<u64>()
                    .map_err(|_| format!("invalid --cooldown-ms '{raw}'"))?;
                if parsed > 60_000 {
                    return Err("--cooldown-ms must be <= 60000".into());
                }
                cooldown_ms = Some(parsed);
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
                soak_secs = Some(parsed);
            }
            "--data-dir" => {
                i += 1;
                let raw = args.get(i).ok_or("missing value for --data-dir")?.trim();
                if raw.is_empty() {
                    return Err("empty value for --data-dir".into());
                }
                data_dir = Some(PathBuf::from(raw));
            }
            other => return Err(format!("unknown option '{other}' for presets create")),
        }
        i += 1;
    }

    let name = name.ok_or("missing required --name <name>")?;
    let source = match (workloads, from_scenario) {
        (Some(_), Some(_)) => {
            return Err("specify only one of --workloads or --from-scenario".into());
        }
        (None, None) => {
            return Err(
                "must specify either --workloads <id[:weight],...> or --from-scenario <id>".into(),
            );
        }
        (Some(wl), None) => PresetCreateSource::Workloads(wl),
        (None, Some(sc)) => PresetCreateSource::FromScenario(sc),
    };

    Ok(PresetCreateOptions {
        name,
        source,
        description,
        iterations,
        cooldown_ms,
        soak_secs,
        data_dir,
    })
}

fn parse_preset_target_and_data_dir(
    args: &[String],
    action: &str,
) -> Result<(String, PathBuf), String> {
    let mut target: Option<String> = None;
    let mut data_dir: Option<PathBuf> = None;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--data-dir" => {
                i += 1;
                let raw = args.get(i).ok_or("missing value for --data-dir")?.trim();
                if raw.is_empty() {
                    return Err("empty value for --data-dir".into());
                }
                data_dir = Some(PathBuf::from(raw));
            }
            other if other.starts_with('-') => {
                return Err(format!("unknown option '{other}' for presets {action}"));
            }
            val => {
                if target.is_some() {
                    return Err(format!(
                        "unexpected extra argument '{val}' for presets {action}"
                    ));
                }
                target = Some(val.to_string());
            }
        }
        i += 1;
    }
    let query = target.ok_or_else(|| format!("missing <id_or_name> for presets {action}"))?;
    Ok((query, data_dir.unwrap_or_else(default_data_dir)))
}

fn cmd_presets(args: &[String]) -> Result<(), String> {
    let Some(sub) = args.first().map(String::as_str) else {
        return Err("missing presets subcommand (expected: list | show | create | delete)".into());
    };
    match sub {
        "list" => cmd_presets_list(&args[1..]),
        "show" => cmd_presets_show(&args[1..]),
        "create" => cmd_presets_create(&args[1..]),
        "delete" => cmd_presets_delete(&args[1..]),
        other => Err(format!(
            "unknown presets subcommand '{other}' (expected: list | show | create | delete)"
        )),
    }
}

fn cmd_presets_list(args: &[String]) -> Result<(), String> {
    let mut data_dir: Option<PathBuf> = None;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--data-dir" => {
                i += 1;
                let raw = args.get(i).ok_or("missing value for --data-dir")?.trim();
                if raw.is_empty() {
                    return Err("empty value for --data-dir".into());
                }
                data_dir = Some(PathBuf::from(raw));
            }
            other => return Err(format!("unknown option '{other}' for presets list")),
        }
        i += 1;
    }

    let store = PresetStore::open(data_dir.unwrap_or_else(default_data_dir));
    let presets = store.list().map_err(|e| e.to_string())?;
    if presets.is_empty() {
        println!(
            "No custom presets found in {}",
            store.catalog_path().display()
        );
        return Ok(());
    }
    println!(
        "{:<24} {:<26} {:>9} {:>5} {:>8}  Description",
        "Preset ID", "Name", "Workloads", "Iters", "Cooldown"
    );
    println!("{}", "-".repeat(100));
    for p in presets {
        println!(
            "{:<24} {:<26} {:>9} {:>5} {:>6}ms  {}",
            p.id,
            p.name,
            p.workloads.len(),
            p.default_iterations,
            p.cooldown_ms,
            p.description
        );
    }
    Ok(())
}

fn cmd_presets_show(args: &[String]) -> Result<(), String> {
    let (query, data_dir) = parse_preset_target_and_data_dir(args, "show")?;
    let store = PresetStore::open(data_dir);
    let preset = store
        .get(&query)
        .map_err(|e| e.to_string())?
        .ok_or_else(|| format!("preset '{query}' not found"))?;
    print_preset_details(&preset);
    Ok(())
}

fn cmd_presets_create(args: &[String]) -> Result<(), String> {
    let opts = parse_preset_create_options(args)?;
    let store = PresetStore::open(opts.data_dir.unwrap_or_else(default_data_dir));

    let mut draft = match opts.source {
        PresetCreateSource::Workloads(workloads) => {
            CustomPreset::new(opts.name, opts.description.unwrap_or_default(), workloads)
        }
        PresetCreateSource::FromScenario(scenario_id) => {
            let profile = find_scenario(scenario_id)
                .ok_or_else(|| format!("unknown scenario '{}'", scenario_id.as_str()))?;
            CustomPreset {
                id: String::new(),
                name: opts.name,
                description: opts.description.unwrap_or(profile.description),
                workloads: profile.workloads,
                default_iterations: profile.default_iterations,
                cooldown_ms: profile.cooldown_ms,
                soak_duration_secs: None,
                created_at_utc: String::new(),
                updated_at_utc: String::new(),
            }
        }
    };
    if let Some(iters) = opts.iterations {
        draft.default_iterations = iters;
    }
    if let Some(cd) = opts.cooldown_ms {
        draft.cooldown_ms = cd;
    }
    if let Some(soak) = opts.soak_secs {
        draft.soak_duration_secs = Some(soak);
    }

    let saved = store.upsert(draft).map_err(|e| e.to_string())?;
    println!(
        "Preset Created: {} ('{}') -> {}",
        saved.id,
        saved.name,
        store.catalog_path().display()
    );
    print_preset_details(&saved);
    Ok(())
}

fn cmd_presets_delete(args: &[String]) -> Result<(), String> {
    let (query, data_dir) = parse_preset_target_and_data_dir(args, "delete")?;
    let store = PresetStore::open(data_dir);
    let deleted = store.delete(&query).map_err(|e| e.to_string())?;
    if !deleted {
        return Err(format!("preset '{query}' not found"));
    }
    println!("Preset Deleted: {query}");
    Ok(())
}

fn print_preset_details(preset: &CustomPreset) {
    println!("Custom Preset: {} ({})", preset.name, preset.id);
    if !preset.description.is_empty() {
        println!("  Description : {}", preset.description);
    }
    println!(
        "  Execution   : iterations={}, cooldown={}ms, soak={}",
        preset.default_iterations,
        preset.cooldown_ms,
        preset
            .soak_duration_secs
            .map_or_else(|| "default".into(), |s| format!("{s}s"))
    );
    if !preset.created_at_utc.is_empty() {
        println!(
            "  Timestamps  : created={}, updated={}",
            preset.created_at_utc, preset.updated_at_utc
        );
    }
    println!("  Workloads   :");
    for w in &preset.workloads {
        let meta = find_workload(&w.workload_id)
            .map(|wl| format!("[{}] {}", wl.subsystem().display_name(), wl.display_name()));
        println!(
            "    - {:<30} {:>6.2}%  {}",
            w.workload_id,
            w.weight * 100.0,
            meta.as_deref().unwrap_or("(unrecognized workload)")
        );
    }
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

fn parse_telemetry_options(args: &[String]) -> Result<Option<String>, String> {
    let mut gpu: Option<String> = None;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--gpu" => {
                i += 1;
                let raw = args.get(i).ok_or("missing value for --gpu")?;
                let trimmed = raw.trim();
                if trimmed.is_empty() {
                    return Err("empty value for --gpu".into());
                }
                gpu = Some(trimmed.to_string());
            }
            other => return Err(format!("unknown option '{other}' for telemetry")),
        }
        i += 1;
    }
    Ok(gpu)
}

fn cmd_telemetry(args: &[String]) -> Result<(), String> {
    let gpu_filter = parse_telemetry_options(args)?;
    match &gpu_filter {
        Some(filter) => println!("Sampling live CPU + GPU telemetry (~1.0s, gpu='{filter}')..."),
        None => println!("Sampling live CPU + GPU telemetry (~1.0s)..."),
    }

    let probe = probe_live_telemetry(1000, 500, gpu_filter.as_deref());
    let Some(ref summary) = probe.summary else {
        println!("Live telemetry unavailable on this platform/environment.");
        return Ok(());
    };

    let source = summary.source.as_deref().unwrap_or("unknown");
    let count = summary.sample_count.unwrap_or(probe.samples.len() as u32);
    let priv_level = if is_process_elevated() {
        "administrator"
    } else {
        "standard"
    };
    let pawnio_label = match probe_pawnio_status() {
        PawnIoStatus::Ready {
            major,
            minor,
            patch,
        } => format!("ready (v{major}.{minor}.{patch})"),
        PawnIoStatus::NeedsAdmin => "installed (requires administrator)".to_string(),
        PawnIoStatus::ServiceStopped => "stopped".to_string(),
        PawnIoStatus::NotInstalled => "not installed".to_string(),
        PawnIoStatus::Unsupported => "unsupported".to_string(),
    };
    println!(
        "Live Telemetry Probe (source={source}, samples={count}, privilege={priv_level}, pawnio={pawnio_label}):"
    );
    print_cpu_probe_lines(summary, probe.samples.last());
    print_gpu_probe_lines(summary, &probe);
    Ok(())
}

fn print_cpu_probe_lines(
    summary: &TelemetrySummary,
    last_sample: Option<&caliper_core::TelemetrySample>,
) {
    println!(
        "  CPU Util   : {}",
        summary
            .avg_cpu_util_pct
            .map_or_else(|| "n/a".into(), |v| format!("{v:.1}%"))
    );
    println!(
        "  CPU Clock  : {}",
        summary
            .avg_cpu_clock_mhz
            .map_or_else(|| "n/a".into(), |v| format!("{v:.0} MHz"))
    );
    println!(
        "  Eff. Clock : {}",
        summary.avg_effective_clock_mhz.map_or_else(
            || "n/a (not exposed by PDH)".into(),
            |v| format!("{v:.0} MHz")
        )
    );
    println!(
        "  Memory Used: {}",
        summary
            .avg_mem_used_gib
            .map_or_else(|| "n/a".into(), |v| format!("{v:.2} GiB"))
    );
    println!(
        "  CPU Power  : {}",
        summary.avg_cpu_power_w.map_or_else(
            || "n/a (sensor unavailable)".into(),
            |v| format!("{v:.1} W")
        )
    );
    println!(
        "  CPU Temp   : {}",
        summary
            .peak_cpu_temp_c
            .or(summary.avg_cpu_temp_c)
            .map_or_else(
                || "n/a (sensor unavailable)".into(),
                |v| format!("{v:.1} C")
            )
    );

    if let Some(last) = last_sample {
        if !last.per_core_util_pct.is_empty() {
            let min_u = last
                .per_core_util_pct
                .iter()
                .copied()
                .fold(f64::INFINITY, f64::min);
            let max_u = last
                .per_core_util_pct
                .iter()
                .copied()
                .fold(f64::NEG_INFINITY, f64::max);
            println!(
                "  Per-Core U : {} logical cores (min {:.1}% .. max {:.1}%)",
                last.per_core_util_pct.len(),
                min_u,
                max_u
            );
        }
        if !last.per_core_clock_mhz.is_empty() {
            let min_c = last
                .per_core_clock_mhz
                .iter()
                .copied()
                .fold(f64::INFINITY, f64::min);
            let max_c = last
                .per_core_clock_mhz
                .iter()
                .copied()
                .fold(f64::NEG_INFINITY, f64::max);
            println!(
                "  Per-Core F : {} logical cores (min {:.0} .. max {:.0} MHz)",
                last.per_core_clock_mhz.len(),
                min_c,
                max_c
            );
        }
    }
}

fn print_gpu_probe_lines(
    summary: &TelemetrySummary,
    probe: &caliper_telemetry::LiveTelemetryProbe,
) {
    println!(
        "  GPU Adapter: {}",
        probe.gpu_adapter.as_deref().unwrap_or("unavailable")
    );
    println!(
        "  GPU Backend: {}",
        probe.gpu_backend.as_deref().unwrap_or("none")
    );
    println!(
        "  GPU Temp   : {}",
        summary.avg_gpu_temp_c.map_or_else(
            || "n/a (sensor unavailable)".into(),
            |v| format!("{v:.1} C")
        )
    );
    println!(
        "  GPU Power  : {}",
        summary.avg_gpu_power_w.map_or_else(
            || "n/a (sensor unavailable)".into(),
            |v| format!("{v:.1} W")
        )
    );
    println!(
        "  GPU Clock  : {}",
        summary.avg_gpu_clock_mhz.map_or_else(
            || "n/a (sensor unavailable)".into(),
            |v| format!("{v:.0} MHz")
        )
    );
    println!(
        "  GPU VRAM   : {}",
        summary
            .peak_gpu_mem_used_mib
            .map_or_else(|| "n/a".into(), |v| format!("{v:.1} MiB"))
    );
    println!(
        "  GPU Fan    : {}",
        summary
            .avg_gpu_fan_pct
            .map_or_else(|| "n/a (sensor unavailable)".into(), |v| format!("{v:.0}%"))
    );
    println!(
        "  GPU Util   : {}",
        probe
            .avg_gpu_util_pct
            .map_or_else(|| "n/a".into(), |v| format!("{v:.1}%"))
    );
}

struct RunOptions {
    scenario: Option<ScenarioId>,
    preset: Option<String>,
    workloads: Vec<String>,
    subsystems: Vec<Subsystem>,
    storage_dir: Option<PathBuf>,
    gpu: Option<String>,
    label: String,
    tags: Vec<String>,
    notes: String,
    iterations: Option<usize>,
    threads: Option<usize>,
    soak_secs: Option<u64>,
    quick: bool,
    no_telemetry: bool,
    data_dir: Option<PathBuf>,
}

#[derive(Debug, PartialEq, Eq)]
enum RunTarget {
    Scenario(ScenarioId),
    Preset(String),
    Workloads(Vec<String>),
}

fn parse_subsystem_list(raw: &str, out: &mut Vec<Subsystem>) -> Result<(), String> {
    let mut parsed_any = false;
    for tok in raw.split(',').map(str::trim).filter(|s| !s.is_empty()) {
        let sub = Subsystem::parse(tok).ok_or_else(|| {
            format!("unknown subsystem '{tok}' (expected cpu, memory, gpu, storage, system)")
        })?;
        if !out.contains(&sub) {
            out.push(sub);
        }
        parsed_any = true;
    }
    if !parsed_any {
        return Err("empty value for --subsystem".into());
    }
    Ok(())
}

fn parse_run_options(args: &[String]) -> Result<RunOptions, String> {
    let mut opts = RunOptions {
        scenario: None,
        preset: None,
        workloads: Vec::new(),
        subsystems: Vec::new(),
        storage_dir: None,
        gpu: None,
        label: "Unnamed Batch".to_string(),
        tags: Vec::new(),
        notes: String::new(),
        iterations: None,
        threads: None,
        soak_secs: None,
        quick: false,
        no_telemetry: false,
        data_dir: None,
    };

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--scenario" | "-s" => {
                i += 1;
                let raw = args.get(i).ok_or("missing value for --scenario")?;
                opts.scenario = Some(
                    ScenarioId::parse(raw).ok_or_else(|| format!("unknown scenario '{raw}'"))?,
                );
            }
            "--preset" | "-p" => {
                i += 1;
                let raw = args.get(i).ok_or("missing value for --preset")?.trim();
                if raw.is_empty() {
                    return Err("empty value for --preset".into());
                }
                opts.preset = Some(raw.to_string());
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
            "--subsystem" => {
                i += 1;
                let raw = args.get(i).ok_or("missing value for --subsystem")?;
                parse_subsystem_list(raw, &mut opts.subsystems)?;
            }
            "--storage-dir" => {
                i += 1;
                let raw = args.get(i).ok_or("missing value for --storage-dir")?;
                if raw.trim().is_empty() {
                    return Err("empty value for --storage-dir".into());
                }
                opts.storage_dir = Some(PathBuf::from(raw));
            }
            "--gpu" => {
                i += 1;
                let raw = args.get(i).ok_or("missing value for --gpu")?;
                if raw.trim().is_empty() {
                    return Err("empty value for --gpu".into());
                }
                opts.gpu = Some(raw.trim().to_string());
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
                let parsed = raw
                    .parse::<usize>()
                    .map_err(|_| format!("invalid --iterations '{raw}'"))?;
                if parsed == 0 {
                    return Err("--iterations must be >= 1".into());
                }
                opts.iterations = Some(parsed);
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
            "--no-telemetry" => opts.no_telemetry = true,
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

fn resolve_run_target(opts: &RunOptions) -> Result<RunTarget, String> {
    if let Some(ref preset_query) = opts.preset {
        if opts.scenario.is_some() || !opts.workloads.is_empty() || !opts.subsystems.is_empty() {
            return Err(
                "--preset cannot be combined with --scenario, --workload, or --subsystem".into(),
            );
        }
        return Ok(RunTarget::Preset(preset_query.clone()));
    }

    if !opts.workloads.is_empty() {
        if opts.subsystems.is_empty() {
            return Ok(RunTarget::Workloads(opts.workloads.clone()));
        }
        let filtered: Vec<String> = opts
            .workloads
            .iter()
            .filter(|id| {
                find_workload(id)
                    .map(|w| opts.subsystems.contains(&w.subsystem()))
                    .unwrap_or(false)
            })
            .cloned()
            .collect();
        if filtered.is_empty() {
            return Err(format!(
                "no requested workloads match subsystems [{}]",
                format_subsystems(&opts.subsystems)
            ));
        }
        return Ok(RunTarget::Workloads(filtered));
    }

    if let Some(scenario_id) = opts.scenario {
        if opts.subsystems.is_empty() {
            return Ok(RunTarget::Scenario(scenario_id));
        }
        let profile = find_scenario(scenario_id)
            .ok_or_else(|| format!("unknown scenario '{}'", scenario_id.as_str()))?;
        let filtered: Vec<String> = profile
            .workloads
            .iter()
            .filter(|w| {
                find_workload(&w.workload_id)
                    .map(|wl| opts.subsystems.contains(&wl.subsystem()))
                    .unwrap_or(false)
            })
            .map(|w| w.workload_id.clone())
            .collect();
        if filtered.is_empty() {
            return Err(format!(
                "scenario '{}' has no workloads matching subsystems [{}]",
                scenario_id.as_str(),
                format_subsystems(&opts.subsystems)
            ));
        }
        return Ok(RunTarget::Workloads(filtered));
    }

    if !opts.subsystems.is_empty() {
        let ids = active_workloads_for_subsystems(&opts.subsystems);
        if ids.is_empty() {
            return Err(format!(
                "no active builtin workloads available for subsystems [{}]",
                format_subsystems(&opts.subsystems)
            ));
        }
        return Ok(RunTarget::Workloads(ids));
    }

    Ok(RunTarget::Scenario(ScenarioId::OverclockTuning))
}

fn format_subsystems(subsystems: &[Subsystem]) -> String {
    subsystems
        .iter()
        .map(|s| s.as_str())
        .collect::<Vec<_>>()
        .join(", ")
}

fn prepare_storage_dir(dir: &PathBuf) -> Result<(), String> {
    if dir.exists() && !dir.is_dir() {
        return Err(format!(
            "--storage-dir '{}' exists and is not a directory",
            dir.display()
        ));
    }
    std::fs::create_dir_all(dir)
        .map_err(|e| format!("failed to prepare --storage-dir '{}': {e}", dir.display()))
}

fn cmd_run(args: &[String]) -> Result<(), String> {
    let opts = parse_run_options(args)?;
    let target = resolve_run_target(&opts)?;
    if let Some(ref storage_dir) = opts.storage_dir {
        prepare_storage_dir(storage_dir)?;
    }
    let resolved_data_dir = opts.data_dir.unwrap_or_else(default_data_dir);
    let resolved_preset = match &target {
        RunTarget::Preset(query) => {
            let preset_store = PresetStore::open(&resolved_data_dir);
            let preset = preset_store
                .get(query)
                .map_err(|e| e.to_string())?
                .ok_or_else(|| {
                    format!(
                        "custom preset '{query}' not found in {}",
                        preset_store.catalog_path().display()
                    )
                })?;
            Some(preset)
        }
        _ => None,
    };

    println!("Collecting hardware fingerprint...");
    let hardware = collect_hardware_fingerprint();
    let telemetry_provider = (!opts.no_telemetry)
        .then(|| LiveTelemetryProvider::new().with_gpu_filter(opts.gpu.clone()));
    let telemetry_ref = telemetry_provider
        .as_ref()
        .map(|p| p as &dyn TelemetryProvider);

    let default_iters = resolved_preset
        .as_ref()
        .map(|p| p.default_iterations)
        .unwrap_or(3);
    let base_iters = opts.iterations.unwrap_or(default_iters);
    let base_cooldown = resolved_preset
        .as_ref()
        .map(|p| p.cooldown_ms)
        .unwrap_or(500);

    let cfg = RunConfig {
        iterations: if opts.quick {
            base_iters.clamp(1, 2)
        } else {
            base_iters
        },
        quick: opts.quick,
        cooldown_ms: if opts.quick { 0 } else { base_cooldown },
        threads_override: opts.threads,
        soak_duration_secs: opts.soak_secs,
        storage_dir: opts.storage_dir,
        gpu_adapter_filter: opts.gpu,
    };

    let output = match target {
        RunTarget::Scenario(scenario_id) => {
            println!(
                "Running scenario '{}' (label='{}', iterations={}, quick={}, telemetry={}, baseline={})...",
                scenario_id.as_str(),
                opts.label,
                cfg.iterations,
                cfg.quick,
                !opts.no_telemetry,
                BASELINE_VERSION
            );
            run_scenario_with_telemetry(
                scenario_id,
                opts.label,
                opts.tags,
                opts.notes,
                hardware,
                &cfg,
                |wid, step, total| {
                    println!("  [{step}/{total}] Executing {wid}...");
                },
                telemetry_ref,
            )
        }
        RunTarget::Preset(_) => {
            let preset = resolved_preset.expect("preset loaded above");
            println!(
                "Running custom preset '{}' [{}] (label='{}', iterations={}, quick={}, telemetry={}, baseline={})...",
                preset.name,
                preset.id,
                opts.label,
                cfg.iterations,
                cfg.quick,
                !opts.no_telemetry,
                BASELINE_VERSION
            );
            run_custom_preset_with_telemetry(
                &preset,
                opts.label,
                opts.tags,
                opts.notes,
                hardware,
                &cfg,
                |wid, step, total| {
                    println!("  [{step}/{total}] Executing {wid}...");
                },
                telemetry_ref,
            )
        }
        RunTarget::Workloads(workloads) => {
            println!(
                "Running workloads [{}] (label='{}', iterations={}, quick={}, telemetry={}, baseline={})...",
                workloads.join(", "),
                opts.label,
                cfg.iterations,
                cfg.quick,
                !opts.no_telemetry,
                BASELINE_VERSION
            );
            run_workloads_with_telemetry(
                &workloads,
                opts.label,
                opts.tags,
                opts.notes,
                hardware,
                &cfg,
                |wid, step, total| {
                    println!("  [{step}/{total}] Executing {wid}...");
                },
                telemetry_ref,
            )
        }
    };

    let batch = output.batch;
    let store = BatchStore::open(resolved_data_dir).map_err(|e| e.to_string())?;
    let path = store.save(&batch).map_err(|e| e.to_string())?;

    println!("\nBatch Saved: {} -> {}", batch.id, path.display());
    if let Some(ref preset_name) = batch.preset_name {
        println!(
            "Custom Preset: {} ({})",
            preset_name,
            batch.preset_id.as_deref().unwrap_or("n/a")
        );
    }
    if let Some(ref baseline_ver) = batch.baseline_version {
        println!("Baseline Version: {baseline_ver}");
    }
    if !output.telemetry_samples.is_empty() {
        let tel_path = store
            .save_telemetry_stream(&batch.id, &output.telemetry_samples)
            .map_err(|e| e.to_string())?;
        println!(
            "Telemetry Saved: {} samples -> {}",
            output.telemetry_samples.len(),
            tel_path.display()
        );
    }
    if let Some(comp) = batch.composite_score {
        println!("Composite Score: {} pts", format_points_number(comp));
    }
    for res in &batch.results {
        print_workload_result_line(res);
    }
    for w in &batch.warnings {
        println!("  [WARN] {w}");
    }
    Ok(())
}

#[derive(Debug, Clone, PartialEq)]
struct StressOptions {
    target: StressTarget,
    intensity: StressIntensity,
    duration_secs: u64,
    label: Option<String>,
    tags: Vec<String>,
    notes: String,
    gpu: Option<String>,
    threads: Option<usize>,
    no_telemetry: bool,
    data_dir: Option<PathBuf>,
}

fn parse_stress_options(args: &[String]) -> Result<StressOptions, String> {
    let mut opts = StressOptions {
        target: StressTarget::Cpu,
        intensity: StressIntensity::Standard,
        duration_secs: DEFAULT_STRESS_MINUTES * 60,
        label: None,
        tags: Vec::new(),
        notes: String::new(),
        gpu: None,
        threads: None,
        no_telemetry: false,
        data_dir: None,
    };
    let mut duration_set = false;
    let mut i = 0;
    while i < args.len() {
        let flag = args[i].as_str();
        let mut value = |name: &str| -> Result<String, String> {
            i += 1;
            let raw = args
                .get(i)
                .ok_or_else(|| format!("missing value for {name}"))?
                .trim();
            if raw.is_empty() {
                return Err(format!("empty value for {name}"));
            }
            Ok(raw.to_string())
        };
        match flag {
            "--target" => {
                let raw = value("--target")?;
                opts.target = StressTarget::parse(&raw)
                    .ok_or_else(|| format!("invalid --target '{raw}' (expected cpu|gpu|both)"))?;
            }
            "--intensity" => {
                let raw = value("--intensity")?;
                opts.intensity = StressIntensity::parse(&raw).ok_or_else(|| {
                    format!("invalid --intensity '{raw}' (expected standard|max|thermal|hotspot)")
                })?;
            }
            "--minutes" | "--seconds" => {
                if duration_set {
                    return Err("specify only one of --minutes or --seconds".into());
                }
                duration_set = true;
                let raw = value(flag)?;
                let parsed = raw
                    .parse::<u64>()
                    .map_err(|_| format!("invalid {flag} '{raw}'"))?;
                opts.duration_secs = if flag == "--minutes" {
                    if !(MIN_STRESS_MINUTES..=MAX_STRESS_MINUTES).contains(&parsed) {
                        return Err(format!(
                            "--minutes must be within {MIN_STRESS_MINUTES}..={MAX_STRESS_MINUTES}"
                        ));
                    }
                    parsed * 60
                } else {
                    if !(1..=MAX_STRESS_MINUTES * 60).contains(&parsed) {
                        return Err("--seconds must be within 1..=28800".into());
                    }
                    parsed
                };
            }
            "--label" => opts.label = Some(value("--label")?),
            "--tags" => {
                opts.tags = value("--tags")?
                    .split(',')
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string)
                    .collect();
            }
            "--notes" => opts.notes = value("--notes")?,
            "--gpu" => opts.gpu = Some(value("--gpu")?),
            "--threads" => {
                let raw = value("--threads")?;
                let parsed = raw
                    .parse::<usize>()
                    .map_err(|_| format!("invalid --threads '{raw}'"))?;
                if parsed == 0 {
                    return Err("--threads must be >= 1".into());
                }
                opts.threads = Some(parsed);
            }
            "--no-telemetry" => opts.no_telemetry = true,
            "--data-dir" => opts.data_dir = Some(PathBuf::from(value("--data-dir")?)),
            other => return Err(format!("unknown option '{other}' for stress")),
        }
        i += 1;
    }
    Ok(opts)
}

fn cmd_stress(args: &[String]) -> Result<(), String> {
    let opts = parse_stress_options(args)?;
    let data_dir = opts.data_dir.clone().unwrap_or_else(default_data_dir);
    let minutes_label = opts.duration_secs.div_ceil(60);
    let label = opts.label.clone().unwrap_or_else(|| {
        if opts.target.includes_cpu() {
            format!(
                "{} Stress Test ({}, {minutes_label} min)",
                opts.target.label(),
                opts.intensity.as_str()
            )
        } else {
            format!("{} Stress Test ({minutes_label} min)", opts.target.label())
        }
    });

    println!("Collecting hardware fingerprint...");
    let hardware = collect_hardware_fingerprint();
    let telemetry_provider = (!opts.no_telemetry)
        .then(|| LiveTelemetryProvider::new().with_gpu_filter(opts.gpu.clone()));
    let telemetry_ref = telemetry_provider
        .as_ref()
        .map(|p| p as &dyn TelemetryProvider);

    let config = StressRunConfig {
        threads_override: opts.threads,
        gpu_adapter_filter: opts.gpu.clone(),
        ..StressRunConfig::new(
            opts.target,
            std::time::Duration::from_secs(opts.duration_secs),
        )
        .with_intensity(opts.intensity)
    };
    let intensity_note = if opts.target.includes_cpu() {
        format!(", intensity={}", opts.intensity.as_str())
    } else {
        String::new()
    };
    println!(
        "Running {} sustained stress test for {}s (label='{}'{intensity_note}, telemetry={})... Press Ctrl+C to abort.",
        opts.target.label(),
        opts.duration_secs,
        label,
        !opts.no_telemetry
    );
    let mut last_print_secs = 0_u64;
    let out = run_sustained_stress(
        &config,
        label,
        opts.tags,
        opts.notes,
        hardware,
        None,
        |p| {
            let secs = p.elapsed_ms / 1000;
            if secs >= last_print_secs + 5 {
                last_print_secs = secs;
                let mut parts = vec![format!("[{secs:>5}s]")];
                if let Some(g) = p.cpu_gflops {
                    parts.push(format!("CPU {g:.1} GFLOP/s"));
                }
                if let Some(g) = p.gpu_gflops {
                    parts.push(format!("GPU {:.2} TFLOP/s", g / 1000.0));
                }
                parts.push(format!(
                    "checks {} errors {}",
                    p.cpu_checks + p.gpu_checks,
                    p.total_errors()
                ));
                println!("  {}", parts.join("  "));
            }
        },
        telemetry_ref,
    );

    let batch = out.output.batch;
    if batch.results.is_empty() {
        for w in &batch.warnings {
            println!("  [WARN] {w}");
        }
        return Err("stress test produced no results (nothing saved)".into());
    }
    let store = BatchStore::open(data_dir).map_err(|e| e.to_string())?;
    let path = store.save(&batch).map_err(|e| e.to_string())?;
    println!("\nBatch Saved: {} -> {}", batch.id, path.display());
    if !out.output.telemetry_samples.is_empty() {
        let tel_path = store
            .save_telemetry_stream(&batch.id, &out.output.telemetry_samples)
            .map_err(|e| e.to_string())?;
        println!(
            "Telemetry Saved: {} samples -> {}",
            out.output.telemetry_samples.len(),
            tel_path.display()
        );
    }
    if let Some(comp) = batch.composite_score {
        println!("Composite Score: {} pts", format_points_number(comp));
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
    let mut attr_parts = String::new();
    if let Some(isa) = res.attributes.get("simd_isa") {
        attr_parts.push_str(&format!(", isa={isa}"));
    }
    if let Some(intensity) = res.attributes.get("stress_intensity") {
        attr_parts.push_str(&format!(", intensity={intensity}"));
    }
    if let Some(core_group) = res.attributes.get("core_group") {
        attr_parts.push_str(&format!(", group={core_group}"));
    }
    if let Some(batch_reps) = res.attributes.get("gemm_batch_reps") {
        attr_parts.push_str(&format!(", batch={batch_reps}"));
    } else if let Some(batch_reps) = res.attributes.get("rotation_batch_reps") {
        attr_parts.push_str(&format!(", batch={batch_reps}"));
    }
    if let Some(io_mode) = res.attributes.get("io_mode") {
        attr_parts.push_str(&format!(", io={io_mode}"));
    }
    if let Some(gpu_adapter) = res.attributes.get("gpu_adapter") {
        attr_parts.push_str(&format!(", gpu={gpu_adapter}"));
    }
    if let Some(gpu_backend) = res.attributes.get("gpu_backend") {
        attr_parts.push_str(&format!(", backend={gpu_backend}"));
    }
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
    let primary_val = match res.unit {
        MetricUnit::Points => format_points_number(res.summary.primary()),
        _ => format!("{:.2}", res.summary.primary()),
    };
    let score_val = format_points_number(res.normalized_score);
    println!(
        "  - {:<40} {:>10} {:<8} (score {:>6}, CV {:.2}%, {}ms{}, verify={verify}){metrics_part}",
        res.display_name,
        primary_val,
        res.unit.symbol(),
        score_val,
        res.summary.cv_percent,
        res.duration_ms,
        attr_parts,
    );
    if let Some(tel_line) = format_result_telemetry_summary(res) {
        println!("      Telemetry: {tel_line}");
    }
    if let Some(series_line) = format_series_summary(res) {
        println!("      {series_line}");
    }
}

fn format_result_telemetry_summary(res: &WorkloadResult) -> Option<String> {
    let tel = res.telemetry.as_ref()?;
    format_telemetry_summary(tel, res.subsystem, res.perf_per_watt())
}

fn format_telemetry_summary(
    tel: &TelemetrySummary,
    subsystem: Subsystem,
    perf_per_watt: Option<f64>,
) -> Option<String> {
    let mut parts = Vec::new();
    if subsystem == Subsystem::Gpu {
        append_gpu_telemetry_parts(tel, &mut parts);
        append_cpu_telemetry_parts(tel, &mut parts);
    } else {
        append_cpu_telemetry_parts(tel, &mut parts);
        append_gpu_telemetry_parts(tel, &mut parts);
    }
    if let Some(ppw) = perf_per_watt {
        parts.push(format!("perf/W={ppw:.2}pts/W"));
    }
    if parts.is_empty() {
        return None;
    }
    if let Some(n) = tel.sample_count {
        parts.push(format!("n={n}"));
    }
    Some(parts.join(", "))
}

fn append_cpu_telemetry_parts(tel: &TelemetrySummary, parts: &mut Vec<String>) {
    if let Some(clk) = tel.avg_cpu_clock_mhz {
        parts.push(format!("cpu_clk={clk:.0}MHz"));
    }
    if let Some(eff) = tel.avg_effective_clock_mhz {
        parts.push(format!("eff_clk={eff:.0}MHz"));
    }
    if let Some(util) = tel.avg_cpu_util_pct {
        parts.push(format!("cpu_util={util:.1}%"));
    }
    if let Some(mem) = tel.avg_mem_used_gib {
        parts.push(format!("mem_gib={mem:.1}"));
    }
    if let Some(pwr) = tel.avg_cpu_power_w {
        parts.push(format!("cpu_pwr={pwr:.1}W"));
    }
    if let Some(temp) = tel.peak_cpu_temp_c.or(tel.avg_cpu_temp_c) {
        parts.push(format!("cpu_temp={temp:.1}C"));
    }
    if let Some(st) = tel.steady_cpu_temp_c {
        parts.push(format!("steady_temp={st:.1}C"));
    }
    if let Some(sp) = tel.steady_cpu_power_w {
        parts.push(format!("steady_pwr={sp:.1}W"));
    }
    if let Some(sc) = tel.steady_effective_clock_mhz {
        parts.push(format!("steady_eff_clk={sc:.0}MHz"));
    }
    if let Some(ccd_delta) = tel.ccd_temp_delta_c {
        parts.push(format!("ccd_delta={ccd_delta:.1}C"));
    }
    if tel.clock_stretching_detected == Some(true) {
        parts.push("CLOCK_STRETCHING".into());
    }
}

fn append_gpu_telemetry_parts(tel: &TelemetrySummary, parts: &mut Vec<String>) {
    if let Some(temp) = tel.peak_gpu_temp_c.or(tel.avg_gpu_temp_c) {
        parts.push(format!("gpu_temp={temp:.1}C"));
    }
    if let Some(st) = tel.steady_gpu_temp_c {
        parts.push(format!("steady_gpu_temp={st:.1}C"));
    }
    if let Some(pwr) = tel.avg_gpu_power_w {
        parts.push(format!("gpu_pwr={pwr:.1}W"));
    }
    if let Some(sp) = tel.steady_gpu_power_w {
        parts.push(format!("steady_gpu_pwr={sp:.1}W"));
    }
    if let Some(clk) = tel.avg_gpu_clock_mhz {
        parts.push(format!("gpu_clk={clk:.0}MHz"));
    }
    if let Some(sc) = tel.steady_gpu_clock_mhz {
        parts.push(format!("steady_gpu_clk={sc:.0}MHz"));
    }
    if let Some(vram) = tel.peak_gpu_mem_used_mib {
        parts.push(format!("gpu_vram={vram:.0}MiB"));
    }
    if let Some(fan) = tel.avg_gpu_fan_pct {
        parts.push(format!("gpu_fan={fan:.0}%"));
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
    let unit = res
        .attributes
        .get("series_unit")
        .map(String::as_str)
        .unwrap_or_else(|| res.unit.symbol());
    Some(format!("Series ({unit}): {}", items.join(" | ")))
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
            .map_or_else(|| "n/a".into(), format_points_number);
        let ram = b
            .hardware
            .memory_configured_mt_s
            .map_or_else(|| "?".into(), |v| v.to_string());
        println!(
            "{:<24} {:<26} {:<18} {:>9} {:>9}",
            b.id,
            b.label,
            b.display_scenario(),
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

#[derive(Debug, Clone, PartialEq, Eq)]
struct ExportOptions {
    all: bool,
    ids: Vec<String>,
    baseline: Option<String>,
    format: ReportFormat,
    theme: ReportTheme,
    lang: Lang,
    out: Option<PathBuf>,
    data_dir: Option<PathBuf>,
}

fn parse_lang_arg(raw: &str) -> Result<Lang, String> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "zh" | "zh-cn" | "zh_cn" | "cn" => Ok(Lang::Zh),
        "en" | "en-us" | "en_us" => Ok(Lang::En),
        other => Err(format!("unknown --lang '{other}' (expected zh | en)")),
    }
}

fn parse_export_options(args: &[String]) -> Result<ExportOptions, String> {
    let mut all = false;
    let mut ids: Vec<String> = Vec::new();
    let mut baseline: Option<String> = None;
    let mut format = ReportFormat::Bundle;
    let mut theme = ReportTheme::Dark;
    let mut lang = Lang::En;
    let mut out: Option<PathBuf> = None;
    let mut data_dir: Option<PathBuf> = None;

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--all" => all = true,
            "--baseline" | "-b" => {
                i += 1;
                let raw = args.get(i).ok_or("missing value for --baseline")?.trim();
                if raw.is_empty() {
                    return Err("empty value for --baseline".into());
                }
                baseline = Some(raw.to_string());
            }
            "--format" | "-f" => {
                i += 1;
                let raw = args.get(i).ok_or("missing value for --format")?;
                format = ReportFormat::parse(raw).ok_or_else(|| {
                    format!(
                        "unknown --format '{raw}' (expected md | csv | html | svg | png | bundle)"
                    )
                })?;
            }
            "--theme" => {
                i += 1;
                let raw = args.get(i).ok_or("missing value for --theme")?;
                theme = ReportTheme::parse(raw)
                    .ok_or_else(|| format!("unknown --theme '{raw}' (expected dark | light)"))?;
            }
            "--lang" => {
                i += 1;
                let raw = args.get(i).ok_or("missing value for --lang")?;
                lang = parse_lang_arg(raw)?;
            }
            "--out" | "-o" => {
                i += 1;
                let raw = args.get(i).ok_or("missing value for --out")?.trim();
                if raw.is_empty() {
                    return Err("empty value for --out".into());
                }
                out = Some(PathBuf::from(raw));
            }
            "--data-dir" => {
                i += 1;
                let raw = args.get(i).ok_or("missing value for --data-dir")?.trim();
                if raw.is_empty() {
                    return Err("empty value for --data-dir".into());
                }
                data_dir = Some(PathBuf::from(raw));
            }
            other if other.starts_with('-') => {
                return Err(format!("unknown option '{other}' for export"));
            }
            id => {
                let trimmed = id.trim();
                if !trimmed.is_empty() {
                    ids.push(trimmed.to_string());
                }
            }
        }
        i += 1;
    }

    if all && !ids.is_empty() {
        return Err("cannot combine --all with explicit batch IDs".into());
    }
    if !all && ids.is_empty() {
        return Err("must specify either --all or one or more batch IDs to export".into());
    }

    Ok(ExportOptions {
        all,
        ids,
        baseline,
        format,
        theme,
        lang,
        out,
        data_dir,
    })
}

fn format_export_timestamp() -> String {
    let now = OffsetDateTime::now_utc();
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

fn format_byte_size(bytes: usize) -> String {
    if bytes >= 1024 * 1024 {
        format!("{:.2} MiB", bytes as f64 / (1024.0 * 1024.0))
    } else if bytes >= 1024 {
        format!("{:.1} KiB", bytes as f64 / 1024.0)
    } else {
        format!("{bytes} B")
    }
}

fn write_file_atomic(target: &Path, bytes: &[u8]) -> Result<(), String> {
    if let Some(parent) = target.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent).map_err(|e| {
            format!(
                "failed to create output directory '{}': {e}",
                parent.display()
            )
        })?;
    }
    let file_name = target
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("export");
    let tmp_name = format!("{file_name}.tmp.{}", std::process::id());
    let tmp_path = target.with_file_name(tmp_name);
    fs::write(&tmp_path, bytes).map_err(|e| {
        format!(
            "failed to write temporary file '{}': {e}",
            tmp_path.display()
        )
    })?;
    if let Err(err) = fs::rename(&tmp_path, target) {
        let _ = fs::remove_file(&tmp_path);
        return Err(format!(
            "failed to atomically move '{}' -> '{}': {err}",
            tmp_path.display(),
            target.display()
        ));
    }
    Ok(())
}

fn select_batches_for_export(
    stored: Vec<caliper_core::BenchmarkBatch>,
    opts: &ExportOptions,
) -> Result<Vec<caliper_core::BenchmarkBatch>, String> {
    if opts.all {
        if stored.is_empty() {
            return Err("no batches found in store to export".into());
        }
        return Ok(stored);
    }

    let mut selected = Vec::new();
    for query in &opts.ids {
        let matched = stored
            .iter()
            .find(|b| b.id == *query)
            .or_else(|| stored.iter().find(|b| b.id.ends_with(query.as_str())))
            .ok_or_else(|| format!("batch '{query}' not found in store"))?;
        if !selected
            .iter()
            .any(|b: &caliper_core::BenchmarkBatch| b.id == matched.id)
        {
            selected.push(matched.clone());
        }
    }
    if selected.is_empty() {
        return Err("no matching batches found to export".into());
    }
    Ok(selected)
}

fn cmd_export(args: &[String]) -> Result<(), String> {
    let opts = parse_export_options(args)?;
    let data_dir = opts.data_dir.clone().unwrap_or_else(default_data_dir);
    let store = BatchStore::open(&data_dir).map_err(|e| e.to_string())?;
    let stored = store.load_all().map_err(|e| e.to_string())?;
    let selected = select_batches_for_export(stored, &opts)?;

    let base_id = match opts.baseline.as_deref() {
        Some(q) => selected
            .iter()
            .find(|b| b.id == q || b.id.ends_with(q))
            .map(|b| b.id.clone())
            .ok_or_else(|| format!("baseline batch '{q}' not found among selected batches"))?,
        None => selected[0].id.clone(),
    };

    let report = compare_batches(&selected, &base_id)
        .ok_or_else(|| "failed to build comparison report".to_string())?;

    let mut telemetry_streams: BTreeMap<String, Vec<caliper_core::TelemetrySample>> =
        BTreeMap::new();
    for batch in &selected {
        let samples = store
            .load_telemetry_stream(&batch.id)
            .map_err(|e| e.to_string())?;
        if !samples.is_empty() {
            telemetry_streams.insert(batch.id.clone(), samples);
        }
    }

    let input = ReportInput {
        batches: &selected,
        report: &report,
        telemetry_streams: (!telemetry_streams.is_empty()).then_some(&telemetry_streams),
    };
    let report_opts = ReportOptions {
        lang: opts.lang,
        theme: opts.theme,
        include_telemetry_timeline: true,
        png_scale: 2.0,
        include_csv_bom: true,
        ..Default::default()
    };

    let bundle = export_format(&input, &report_opts, opts.format).map_err(|e| e.to_string())?;
    if bundle.files.is_empty() {
        return Err(format!(
            "no artifacts produced for format '{}' (selected batches may lack required chart data)",
            opts.format.as_str()
        ));
    }

    struct WrittenArtifact {
        path: PathBuf,
        bytes: usize,
        dimensions: Option<(u32, u32)>,
    }

    let stamp = format_export_timestamp();
    let mut written: Vec<WrittenArtifact> = Vec::with_capacity(bundle.files.len());

    if opts.format.is_directory_output() {
        let out_dir = opts.out.clone().unwrap_or_else(|| {
            data_dir
                .join("exports")
                .join(format!("caliper-report-{stamp}"))
        });
        if out_dir.exists() && !out_dir.is_dir() {
            return Err(format!(
                "--out '{}' exists and is not a directory (required for --format {})",
                out_dir.display(),
                opts.format.as_str()
            ));
        }
        fs::create_dir_all(&out_dir).map_err(|e| {
            format!(
                "failed to create export directory '{}': {e}",
                out_dir.display()
            )
        })?;
        for file in &bundle.files {
            let dest = out_dir.join(&file.relative_path);
            write_file_atomic(&dest, &file.bytes)?;
            let dims = file
                .relative_path
                .ends_with(".png")
                .then(|| png_dimensions(&file.bytes))
                .flatten();
            written.push(WrittenArtifact {
                path: dest,
                bytes: file.bytes.len(),
                dimensions: dims,
            });
        }
    } else {
        let file = &bundle.files[0];
        let dest = match opts.out.clone() {
            Some(p) => {
                let raw = p.to_string_lossy();
                if p.is_dir() || raw.ends_with('/') || raw.ends_with('\\') {
                    p.join(&file.relative_path)
                } else {
                    p
                }
            }
            None => data_dir
                .join("exports")
                .join(format!("caliper-report-{stamp}.{}", opts.format.as_str())),
        };
        write_file_atomic(&dest, &file.bytes)?;
        written.push(WrittenArtifact {
            path: dest,
            bytes: file.bytes.len(),
            dimensions: None,
        });
    }

    let total_bytes: usize = written.iter().map(|a| a.bytes).sum();
    let lang_str = match opts.lang {
        Lang::Zh => "zh",
        Lang::En => "en",
    };
    println!(
        "Exported {} artifact(s) [format={}, theme={}, lang={}, batches={}, baseline='{}', telemetry_streams={}, total={}]:",
        written.len(),
        opts.format.as_str(),
        opts.theme.as_str(),
        lang_str,
        selected.len(),
        report.baseline_label,
        telemetry_streams.len(),
        format_byte_size(total_bytes)
    );
    for item in &written {
        if let Some((w, h)) = item.dimensions {
            println!(
                "  - {} ({}, {}x{} px)",
                item.path.display(),
                format_byte_size(item.bytes),
                w,
                h
            );
        } else {
            println!(
                "  - {} ({})",
                item.path.display(),
                format_byte_size(item.bytes)
            );
        }
    }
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

#[derive(Debug, Clone, PartialEq, Eq)]
enum ImportSourceArg {
    ArgusAuto,
    ArgusPath(PathBuf),
    HwInfoCsv(PathBuf),
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct ImportTelemetryOptions {
    batch: String,
    source: ImportSourceArg,
    tz_offset_mins: Option<i32>,
    prefer_import: bool,
    tolerance_ms: u64,
    data_dir: Option<PathBuf>,
}

fn parse_import_telemetry_options(args: &[String]) -> Result<ImportTelemetryOptions, String> {
    let mut batch: Option<String> = None;
    let mut source: Option<ImportSourceArg> = None;
    let mut tz_offset_mins: Option<i32> = None;
    let mut prefer_import = false;
    let mut tolerance_ms = DEFAULT_WINDOW_TOLERANCE_MS;
    let mut data_dir: Option<PathBuf> = None;

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--batch" | "-b" => {
                i += 1;
                let raw = args.get(i).ok_or("missing value for --batch")?.trim();
                if raw.is_empty() {
                    return Err("empty value for --batch".into());
                }
                batch = Some(raw.to_string());
            }
            "--argus" => {
                i += 1;
                if source.is_some() {
                    return Err("specify only one of --argus or --hwinfo".into());
                }
                let raw = args.get(i).ok_or("missing value for --argus")?.trim();
                if raw.is_empty() {
                    return Err("empty value for --argus".into());
                }
                source = Some(if raw.eq_ignore_ascii_case("auto") {
                    ImportSourceArg::ArgusAuto
                } else {
                    ImportSourceArg::ArgusPath(PathBuf::from(raw))
                });
            }
            "--hwinfo" => {
                i += 1;
                if source.is_some() {
                    return Err("specify only one of --argus or --hwinfo".into());
                }
                let raw = args.get(i).ok_or("missing value for --hwinfo")?.trim();
                if raw.is_empty() {
                    return Err("empty value for --hwinfo".into());
                }
                source = Some(ImportSourceArg::HwInfoCsv(PathBuf::from(raw)));
            }
            "--tz-offset-mins" => {
                i += 1;
                let raw = args.get(i).ok_or("missing value for --tz-offset-mins")?;
                let parsed = raw
                    .parse::<i32>()
                    .map_err(|_| format!("invalid --tz-offset-mins '{raw}'"))?;
                if !(-840..=840).contains(&parsed) {
                    return Err("--tz-offset-mins must be within -840..=840".into());
                }
                tz_offset_mins = Some(parsed);
            }
            "--prefer-import" => prefer_import = true,
            "--tolerance-ms" => {
                i += 1;
                let raw = args.get(i).ok_or("missing value for --tolerance-ms")?;
                tolerance_ms = raw
                    .parse::<u64>()
                    .map_err(|_| format!("invalid --tolerance-ms '{raw}'"))?;
            }
            "--data-dir" => {
                i += 1;
                let raw = args.get(i).ok_or("missing value for --data-dir")?.trim();
                if raw.is_empty() {
                    return Err("empty value for --data-dir".into());
                }
                data_dir = Some(PathBuf::from(raw));
            }
            other => return Err(format!("unknown option '{other}' for import-telemetry")),
        }
        i += 1;
    }

    let batch = batch.ok_or("missing required --batch <id|latest>")?;
    let source = source.ok_or("must specify either --argus <auto|path> or --hwinfo <csv_path>")?;

    Ok(ImportTelemetryOptions {
        batch,
        source,
        tz_offset_mins,
        prefer_import,
        tolerance_ms,
        data_dir,
    })
}

fn load_imported_samples(
    batch: &caliper_core::BenchmarkBatch,
    opts: &ImportTelemetryOptions,
) -> Result<
    (
        Vec<caliper_core::TelemetrySample>,
        &'static str,
        Vec<PathBuf>,
    ),
    String,
> {
    match &opts.source {
        ImportSourceArg::ArgusAuto => {
            let dir = default_argus_history_dir();
            let (start_utc, end_utc) = batch_time_window_utc(batch)
                .ok_or_else(|| format!("batch '{}' has no valid UTC timestamp", batch.id))?;
            let files = find_argus_hist_files_for_window(&dir, start_utc, end_utc);
            if files.is_empty() {
                return Err(format!(
                    "no Argus .hist files found in '{}' for UTC window {}..{}",
                    dir.display(),
                    start_utc.date(),
                    end_utc.date()
                ));
            }
            let samples = parse_argus_files(&files)?;
            Ok((samples, ARGUS_HIST_SOURCE, files))
        }
        ImportSourceArg::ArgusPath(path) => {
            let files = if path.is_dir() {
                let (start_utc, end_utc) = batch_time_window_utc(batch)
                    .ok_or_else(|| format!("batch '{}' has no valid UTC timestamp", batch.id))?;
                let discovered = find_argus_hist_files_for_window(path, start_utc, end_utc);
                if discovered.is_empty() {
                    return Err(format!(
                        "no Argus .hist files found in '{}' for UTC window {}..{}",
                        path.display(),
                        start_utc.date(),
                        end_utc.date()
                    ));
                }
                discovered
            } else {
                vec![path.clone()]
            };
            let samples = parse_argus_files(&files)?;
            Ok((samples, ARGUS_HIST_SOURCE, files))
        }
        ImportSourceArg::HwInfoCsv(path) => {
            let samples =
                parse_hwinfo_csv_file(path, opts.tz_offset_mins).map_err(|e| e.to_string())?;
            Ok((samples, HWINFO_CSV_SOURCE, vec![path.clone()]))
        }
    }
}

fn parse_argus_files(files: &[PathBuf]) -> Result<Vec<caliper_core::TelemetrySample>, String> {
    let mut all = Vec::new();
    for path in files {
        let mut parsed = parse_argus_hist_file(path).map_err(|e| e.to_string())?;
        all.append(&mut parsed);
    }
    Ok(all)
}

fn cmd_import_telemetry(args: &[String]) -> Result<(), String> {
    let opts = parse_import_telemetry_options(args)?;
    let store = BatchStore::open(opts.data_dir.clone().unwrap_or_else(default_data_dir))
        .map_err(|e| e.to_string())?;

    let mut batch = if opts.batch.eq_ignore_ascii_case("latest") {
        store
            .load_all()
            .map_err(|e| e.to_string())?
            .pop()
            .ok_or_else(|| format!("no batches found in {}", store.batches_dir().display()))?
    } else {
        store
            .load_by_id(&opts.batch)
            .map_err(|e| e.to_string())?
            .ok_or_else(|| format!("batch '{}' not found", opts.batch))?
    };

    let (imported_samples, source_label, source_files) = load_imported_samples(&batch, &opts)?;
    let (report, matched_samples) = correlate_batch_telemetry(
        &mut batch,
        &imported_samples,
        source_label,
        CorrelateOptions {
            tolerance_ms: opts.tolerance_ms,
            prefer_import: opts.prefer_import,
        },
    );

    println!(
        "Telemetry Import [{}] -> batch {} ('{}'):",
        report.source_name, batch.id, batch.label
    );
    for f in &source_files {
        println!("  Source File : {}", f.display());
    }
    println!(
        "  Parsed      : {} external samples | Matched: {} samples across {}/{} workloads (tolerance=±{}ms, prefer_import={})",
        report.imported_total_samples,
        report.matched_samples,
        report.matched_workloads,
        report.total_workloads,
        opts.tolerance_ms,
        opts.prefer_import
    );

    if report.matched_workloads == 0 {
        println!("  No samples overlapped this batch's time windows; batch left unchanged.");
        return Ok(());
    }

    let existing_stream = store
        .load_telemetry_stream(&batch.id)
        .map_err(|e| e.to_string())?;
    let merged_stream =
        merge_telemetry_streams(&existing_stream, &matched_samples, opts.prefer_import);
    let tel_path = store
        .save_telemetry_stream(&batch.id, &merged_stream)
        .map_err(|e| e.to_string())?;
    let batch_path = store.save(&batch).map_err(|e| e.to_string())?;

    println!(
        "  Updated     : {} (stream: {} samples -> {})",
        batch_path.display(),
        merged_stream.len(),
        tel_path.display()
    );
    for res in &batch.results {
        if let Some(tel_line) = format_result_telemetry_summary(res) {
            let src = res
                .telemetry
                .as_ref()
                .and_then(|t| t.source.as_deref())
                .unwrap_or("unknown");
            println!("  - {:<34} [{}] {tel_line}", res.workload_id, src);
        }
    }
    for warn in &report.new_warnings {
        println!("  [WARN] {warn}");
    }
    Ok(())
}

#[derive(Debug, Clone, PartialEq)]
struct VerifyRegressionOptions {
    data_dir: Option<PathBuf>,
    baseline: Option<PathBuf>,
    desktop_probe: Option<PathBuf>,
    json_out: Option<PathBuf>,
    md_out: Option<PathBuf>,
    thresholds: RegressionThresholds,
}

fn parse_non_negative_f64(raw: &str, flag: &str) -> Result<f64, String> {
    let val = raw
        .parse::<f64>()
        .map_err(|_| format!("invalid {flag} '{raw}'"))?;
    if !val.is_finite() || val < 0.0 {
        return Err(format!("{flag} must be finite and >= 0 (got '{raw}')"));
    }
    Ok(val)
}

fn parse_positive_f64(raw: &str, flag: &str) -> Result<f64, String> {
    let val = raw
        .parse::<f64>()
        .map_err(|_| format!("invalid {flag} '{raw}'"))?;
    if !val.is_finite() || val <= 0.0 {
        return Err(format!("{flag} must be finite and > 0 (got '{raw}')"));
    }
    Ok(val)
}

fn parse_non_empty_path(raw: Option<&String>, flag: &str) -> Result<PathBuf, String> {
    let val = raw
        .ok_or_else(|| format!("missing value for {flag}"))?
        .trim();
    if val.is_empty() {
        return Err(format!("empty value for {flag}"));
    }
    Ok(PathBuf::from(val))
}

fn parse_verify_regression_options(args: &[String]) -> Result<VerifyRegressionOptions, String> {
    let mut data_dir: Option<PathBuf> = None;
    let mut baseline: Option<PathBuf> = None;
    let mut desktop_probe: Option<PathBuf> = None;
    let mut json_out: Option<PathBuf> = None;
    let mut md_out: Option<PathBuf> = None;
    let mut thresholds = RegressionThresholds::default();

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--data-dir" => {
                i += 1;
                data_dir = Some(parse_non_empty_path(args.get(i), "--data-dir")?);
            }
            "--baseline" => {
                i += 1;
                baseline = Some(parse_non_empty_path(args.get(i), "--baseline")?);
            }
            "--desktop-probe" => {
                i += 1;
                desktop_probe = Some(parse_non_empty_path(args.get(i), "--desktop-probe")?);
            }
            "--json-out" => {
                i += 1;
                json_out = Some(parse_non_empty_path(args.get(i), "--json-out")?);
            }
            "--md-out" => {
                i += 1;
                md_out = Some(parse_non_empty_path(args.get(i), "--md-out")?);
            }
            "--min-batches" => {
                i += 1;
                let raw = args.get(i).ok_or("missing value for --min-batches")?;
                let parsed = raw
                    .parse::<usize>()
                    .map_err(|_| format!("invalid --min-batches '{raw}'"))?;
                if parsed == 0 {
                    return Err("--min-batches must be >= 1".into());
                }
                thresholds.min_batches = parsed;
            }
            "--max-cv" => {
                i += 1;
                let raw = args.get(i).ok_or("missing value for --max-cv")?;
                thresholds.max_within_cv_pct = parse_non_negative_f64(raw, "--max-cv")?;
            }
            "--max-cross-cv" => {
                i += 1;
                let raw = args.get(i).ok_or("missing value for --max-cross-cv")?;
                thresholds.max_cross_batch_cv_pct = parse_non_negative_f64(raw, "--max-cross-cv")?;
            }
            "--max-regression" => {
                i += 1;
                let raw = args.get(i).ok_or("missing value for --max-regression")?;
                thresholds.max_baseline_regression_pct =
                    parse_non_negative_f64(raw, "--max-regression")?;
            }
            "--max-desktop-mem-mib" => {
                i += 1;
                let raw = args
                    .get(i)
                    .ok_or("missing value for --max-desktop-mem-mib")?;
                thresholds.max_desktop_working_set_mib =
                    parse_positive_f64(raw, "--max-desktop-mem-mib")?;
            }
            "--max-desktop-cpu-pct" => {
                i += 1;
                let raw = args
                    .get(i)
                    .ok_or("missing value for --max-desktop-cpu-pct")?;
                thresholds.max_desktop_idle_cpu_pct =
                    parse_non_negative_f64(raw, "--max-desktop-cpu-pct")?;
            }
            other => return Err(format!("unknown option '{other}' for verify-regression")),
        }
        i += 1;
    }

    Ok(VerifyRegressionOptions {
        data_dir,
        baseline,
        desktop_probe,
        json_out,
        md_out,
        thresholds,
    })
}

fn execute_verify_regression(
    opts: &VerifyRegressionOptions,
) -> Result<(RegressionReport, String), String> {
    let data_dir = opts.data_dir.clone().unwrap_or_else(default_data_dir);
    let batches = if data_dir.join("batches").exists() {
        let store = BatchStore::open(&data_dir).map_err(|e| e.to_string())?;
        store.load_all().map_err(|e| e.to_string())?
    } else {
        Vec::new()
    };

    let baseline = match &opts.baseline {
        Some(path) => Some(
            load_regression_report(path)
                .map_err(|e| format!("failed to load baseline '{}': {e}", path.display()))?,
        ),
        None => None,
    };

    let desktop_probe = match &opts.desktop_probe {
        Some(path) => Some(
            load_desktop_probe(path)
                .map_err(|e| format!("failed to load desktop probe '{}': {e}", path.display()))?,
        ),
        None => None,
    };

    let report = evaluate_regression(&batches, baseline.as_ref(), desktop_probe, &opts.thresholds);
    let markdown = format_regression_markdown(&report);

    if let Some(ref json_path) = opts.json_out {
        save_regression_report_atomic(json_path, &report).map_err(|e| {
            format!(
                "failed to write regression JSON '{}': {e}",
                json_path.display()
            )
        })?;
    }
    if let Some(ref md_path) = opts.md_out {
        save_text_atomic(md_path, &markdown).map_err(|e| {
            format!(
                "failed to write regression Markdown '{}': {e}",
                md_path.display()
            )
        })?;
    }

    Ok((report, markdown))
}

fn cmd_verify_regression(args: &[String]) -> Result<ExitCode, String> {
    let opts = parse_verify_regression_options(args)?;
    let (report, markdown) = execute_verify_regression(&opts)?;
    print!("{markdown}");
    if let Some(ref json_path) = opts.json_out {
        println!("Saved JSON report    : {}", json_path.display());
    }
    if let Some(ref md_path) = opts.md_out {
        println!("Saved Markdown report: {}", md_path.display());
    }
    if report.verdict == RegressionVerdict::Fail {
        eprintln!(
            "regression gate FAILED ({} failure(s), {} warning(s))",
            report.failures.len(),
            report.warnings.len()
        );
        Ok(ExitCode::FAILURE)
    } else {
        Ok(ExitCode::SUCCESS)
    }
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

    #[test]
    fn parses_subsystem_and_storage_dir_and_resolves_targets() {
        let args: Vec<String> = vec![
            "--subsystem".into(),
            "storage,cpu,ssd".into(),
            "--storage-dir".into(),
            "C:\\temp\\caliper-test".into(),
            "--label".into(),
            "sub-test".into(),
        ];
        let opts = parse_run_options(&args).expect("valid subsystem options");
        assert_eq!(opts.subsystems, vec![Subsystem::Storage, Subsystem::Cpu]);
        assert_eq!(
            opts.storage_dir,
            Some(PathBuf::from("C:\\temp\\caliper-test"))
        );

        // Storage-only resolves all 5 active storage workloads.
        let storage_opts = parse_run_options(&["--subsystem".into(), "storage".into()])
            .expect("storage subsystem");
        let target = resolve_run_target(&storage_opts).expect("resolve storage");
        assert_eq!(
            target,
            RunTarget::Workloads(vec![
                "storage.seq1m_q8t1.v1".into(),
                "storage.seq1m_q1t1.v1".into(),
                "storage.rnd4k_q32t16.v1".into(),
                "storage.rnd4k_q1t1.v1".into(),
                "storage.mixed_70r30w_4k.v1".into(),
            ])
        );

        // Scenario + subsystem filters workloads inside that scenario.
        let filtered_opts = parse_run_options(&[
            "--scenario".into(),
            "gaming".into(),
            "--subsystem".into(),
            "storage".into(),
        ])
        .expect("scenario + subsystem");
        assert_eq!(
            resolve_run_target(&filtered_opts).expect("filtered gaming"),
            RunTarget::Workloads(vec!["storage.rnd4k_q1t1.v1".into()])
        );

        // Scenario with no matching subsystem returns clear error.
        let empty_filtered = parse_run_options(&[
            "--scenario".into(),
            "scientific_computing".into(),
            "--subsystem".into(),
            "storage".into(),
        ])
        .expect("parse scientific + storage");
        assert!(resolve_run_target(&empty_filtered).is_err());

        // Invalid subsystem / missing or empty values rejected.
        assert!(parse_run_options(&["--subsystem".into(), "invalid".into()]).is_err());
        assert!(parse_run_options(&["--subsystem".into(), "".into()]).is_err());
        assert!(parse_run_options(&["--subsystem".into()]).is_err());
        assert!(parse_run_options(&["--storage-dir".into(), "   ".into()]).is_err());
        assert!(parse_run_options(&["--storage-dir".into()]).is_err());
    }

    #[test]
    fn parses_gpu_filter_option_and_resolves_gpu_subsystem() {
        let args: Vec<String> = vec![
            "--subsystem".into(),
            "gpu".into(),
            "--gpu".into(),
            " RTX 5070 ".into(),
            "--label".into(),
            "gpu-test".into(),
        ];
        let opts = parse_run_options(&args).expect("valid gpu options");
        assert_eq!(opts.subsystems, vec![Subsystem::Gpu]);
        assert_eq!(opts.gpu.as_deref(), Some("RTX 5070"));

        let target = resolve_run_target(&opts).expect("resolve gpu subsystem");
        assert_eq!(
            target,
            RunTarget::Workloads(vec![
                "gpu.fp32_compute.v1".into(),
                "gpu.fp16_gemm.v1".into(),
                "gpu.vram_bandwidth.v1".into(),
                "gpu.pcie_transfer.v1".into(),
                "gpu.frame_pacing_sim.v1".into(),
                "llm.decode_q4_gpu.v1".into(),
            ])
        );

        assert!(parse_run_options(&["--gpu".into(), "".into()]).is_err());
        assert!(parse_run_options(&["--gpu".into(), "   ".into()]).is_err());
        assert!(parse_run_options(&["--gpu".into()]).is_err());
    }

    #[test]
    fn parses_no_telemetry_option_and_formats_telemetry_summary() {
        let default_opts = parse_run_options(&[]).expect("default opts");
        assert!(!default_opts.no_telemetry);

        let disabled_opts = parse_run_options(&["--no-telemetry".into()]).expect("no-telemetry");
        assert!(disabled_opts.no_telemetry);

        let summary = TelemetrySummary {
            avg_cpu_clock_mhz: Some(5025.0),
            avg_cpu_util_pct: Some(98.4),
            avg_mem_used_gib: Some(16.2),
            avg_cpu_power_w: Some(175.0),
            peak_cpu_temp_c: Some(81.5),
            avg_gpu_temp_c: Some(65.0),
            peak_gpu_temp_c: Some(69.0),
            avg_gpu_power_w: Some(215.5),
            avg_gpu_clock_mhz: Some(2820.0),
            peak_gpu_mem_used_mib: Some(4096.0),
            avg_gpu_fan_pct: Some(48.0),
            sample_count: Some(6),
            ..Default::default()
        };
        let formatted =
            format_telemetry_summary(&summary, Subsystem::Gpu, Some(9.28)).expect("formatted");
        assert!(formatted.starts_with("gpu_temp=69.0C"));
        assert!(formatted.contains("gpu_pwr=215.5W"));
        assert!(formatted.contains("gpu_clk=2820MHz"));
        assert!(formatted.contains("gpu_vram=4096MiB"));
        assert!(formatted.contains("gpu_fan=48%"));
        assert!(formatted.contains("cpu_clk=5025MHz"));
        assert!(formatted.contains("cpu_util=98.4%"));
        assert!(formatted.contains("mem_gib=16.2"));
        assert!(formatted.contains("cpu_pwr=175.0W"));
        assert!(formatted.contains("cpu_temp=81.5C"));
        assert!(formatted.contains("perf/W=9.28pts/W"));
        assert!(formatted.contains("n=6"));
    }

    #[test]
    fn parses_telemetry_gpu_option_and_rejects_invalid_args() {
        assert_eq!(parse_telemetry_options(&[]).expect("default"), None);
        assert_eq!(
            parse_telemetry_options(&["--gpu".into(), " radeon ".into()]).expect("gpu filter"),
            Some("radeon".to_string())
        );
        assert!(parse_telemetry_options(&["--gpu".into()]).is_err());
        assert!(parse_telemetry_options(&["--gpu".into(), "   ".into()]).is_err());
        assert!(parse_telemetry_options(&["--unknown".into()]).is_err());
    }

    #[test]
    fn parses_import_telemetry_options_for_argus_and_hwinfo() {
        let argus_auto = parse_import_telemetry_options(&[
            "--batch".into(),
            "latest".into(),
            "--argus".into(),
            "auto".into(),
            "--prefer-import".into(),
            "--data-dir".into(),
            "C:\\temp\\caliper".into(),
        ])
        .expect("valid argus auto");
        assert_eq!(argus_auto.batch, "latest");
        assert_eq!(argus_auto.source, ImportSourceArg::ArgusAuto);
        assert!(argus_auto.prefer_import);
        assert_eq!(argus_auto.tolerance_ms, DEFAULT_WINDOW_TOLERANCE_MS);
        assert_eq!(
            argus_auto.data_dir,
            Some(PathBuf::from("C:\\temp\\caliper"))
        );

        let hwinfo = parse_import_telemetry_options(&[
            "--batch".into(),
            "20261214-160000-ab12".into(),
            "--hwinfo".into(),
            "sensors.csv".into(),
            "--tz-offset-mins".into(),
            "480".into(),
            "--tolerance-ms".into(),
            "2500".into(),
        ])
        .expect("valid hwinfo");
        assert_eq!(hwinfo.batch, "20261214-160000-ab12");
        assert_eq!(
            hwinfo.source,
            ImportSourceArg::HwInfoCsv(PathBuf::from("sensors.csv"))
        );
        assert_eq!(hwinfo.tz_offset_mins, Some(480));
        assert_eq!(hwinfo.tolerance_ms, 2500);
        assert!(!hwinfo.prefer_import);

        // Missing required --batch or source, conflicting sources, and out-of-range tz rejected.
        assert!(parse_import_telemetry_options(&["--argus".into(), "auto".into()]).is_err());
        assert!(parse_import_telemetry_options(&["--batch".into(), "latest".into()]).is_err());
        assert!(
            parse_import_telemetry_options(&[
                "--batch".into(),
                "latest".into(),
                "--argus".into(),
                "auto".into(),
                "--hwinfo".into(),
                "a.csv".into(),
            ])
            .is_err()
        );
        assert!(
            parse_import_telemetry_options(&[
                "--batch".into(),
                "latest".into(),
                "--hwinfo".into(),
                "a.csv".into(),
                "--tz-offset-mins".into(),
                "999".into(),
            ])
            .is_err()
        );
    }

    #[test]
    fn baselines_report_includes_version_and_all_active_workloads() {
        let active_report = format_baselines_report(false);
        assert!(active_report.contains(BASELINE_VERSION));
        for b in all_baselines().iter().filter(|b| !b.is_legacy) {
            assert!(
                active_report.contains(b.workload_id),
                "missing active baseline {} in CLI report",
                b.workload_id
            );
        }
        assert!(!active_report.contains("cpu.fp64_gemm_mt.v1 [legacy]"));

        let full_report = format_baselines_report(true);
        assert!(full_report.contains("cpu.fp64_gemm_mt.v1 [legacy]"));
        assert!(full_report.contains("mem.pointer_chase_latency.v1 [legacy]"));
    }

    #[test]
    fn parses_presets_create_options_and_enforces_mutual_exclusion() {
        let wl_opts = parse_preset_create_options(&[
            "--name".into(),
            "CPU+Mem Daily".into(),
            "--workloads".into(),
            "cpu.scalar_boost.v1:2,mem.stream_triad.v1".into(),
            "--desc".into(),
            "Quick daily check".into(),
            "--iterations".into(),
            "4".into(),
            "--cooldown-ms".into(),
            "250".into(),
            "--soak-secs".into(),
            "30".into(),
        ])
        .expect("valid workloads preset");
        assert_eq!(wl_opts.name, "CPU+Mem Daily");
        assert_eq!(wl_opts.description.as_deref(), Some("Quick daily check"));
        assert_eq!(wl_opts.iterations, Some(4));
        assert_eq!(wl_opts.cooldown_ms, Some(250));
        assert_eq!(wl_opts.soak_secs, Some(30));
        match wl_opts.source {
            PresetCreateSource::Workloads(list) => {
                assert_eq!(list.len(), 2);
                assert_eq!(list[0].workload_id, "cpu.scalar_boost.v1");
                assert!((list[0].weight - 2.0).abs() < 1e-12);
                assert_eq!(list[1].workload_id, "mem.stream_triad.v1");
                assert!((list[1].weight - 1.0).abs() < 1e-12);
            }
            _ => panic!("expected Workloads source"),
        }

        let sc_opts = parse_preset_create_options(&[
            "--name".into(),
            "My Gaming".into(),
            "--from-scenario".into(),
            "gaming".into(),
        ])
        .expect("valid from-scenario preset");
        assert_eq!(
            sc_opts.source,
            PresetCreateSource::FromScenario(ScenarioId::Gaming)
        );

        // Mutual exclusion & validation failures.
        assert!(
            parse_preset_create_options(&[
                "--name".into(),
                "Both".into(),
                "--workloads".into(),
                "cpu.scalar_boost.v1".into(),
                "--from-scenario".into(),
                "gaming".into(),
            ])
            .is_err()
        );
        assert!(parse_preset_create_options(&["--name".into(), "Neither".into()]).is_err());
        assert!(
            parse_preset_create_options(&[
                "--name".into(),
                "Unknown".into(),
                "--workloads".into(),
                "cpu.nonexistent.v1:1".into(),
            ])
            .is_err()
        );
        assert!(
            parse_preset_create_options(&[
                "--name".into(),
                "BadWeight".into(),
                "--workloads".into(),
                "cpu.scalar_boost.v1:0".into(),
            ])
            .is_err()
        );
        assert!(
            parse_preset_create_options(&[
                "--name".into(),
                "CustomClone".into(),
                "--from-scenario".into(),
                "custom".into(),
            ])
            .is_err()
        );
    }

    #[test]
    fn parses_run_preset_and_rejects_conflicting_target_flags() {
        let ok_opts = parse_run_options(&[
            "--preset".into(),
            "CPU+Mem Daily".into(),
            "--label".into(),
            "test-run".into(),
        ])
        .expect("valid --preset");
        assert_eq!(
            resolve_run_target(&ok_opts).expect("resolve preset"),
            RunTarget::Preset("CPU+Mem Daily".into())
        );

        // Mutually exclusive with --scenario, --workload, --subsystem.
        let with_scenario = parse_run_options(&[
            "--preset".into(),
            "my-preset".into(),
            "--scenario".into(),
            "gaming".into(),
        ])
        .expect("parse conflict scenario");
        assert!(resolve_run_target(&with_scenario).is_err());

        let with_workload = parse_run_options(&[
            "--preset".into(),
            "my-preset".into(),
            "--workload".into(),
            "cpu.scalar_boost.v1".into(),
        ])
        .expect("parse conflict workload");
        assert!(resolve_run_target(&with_workload).is_err());

        let with_subsystem = parse_run_options(&[
            "--preset".into(),
            "my-preset".into(),
            "--subsystem".into(),
            "cpu".into(),
        ])
        .expect("parse conflict subsystem");
        assert!(resolve_run_target(&with_subsystem).is_err());

        assert!(parse_run_options(&["--preset".into(), "   ".into()]).is_err());
        assert!(parse_run_options(&["--preset".into()]).is_err());
    }

    #[test]
    fn parses_export_options_for_all_formats_themes_languages_and_rejects_invalid_combos() {
        // Default --all options
        let all_opts = parse_export_options(&["--all".into()]).expect("valid --all");
        assert!(all_opts.all);
        assert!(all_opts.ids.is_empty());
        assert_eq!(all_opts.format, ReportFormat::Bundle);
        assert_eq!(all_opts.theme, ReportTheme::Dark);
        assert_eq!(all_opts.lang, Lang::En);
        assert!(all_opts.baseline.is_none());
        assert!(all_opts.out.is_none());
        assert!(all_opts.data_dir.is_none());

        // Full explicit options
        let full_opts = parse_export_options(&[
            "b1".into(),
            "b2".into(),
            "--baseline".into(),
            "b1".into(),
            "--format".into(),
            "html".into(),
            "--theme".into(),
            "light".into(),
            "--lang".into(),
            "zh".into(),
            "--out".into(),
            "C:\\temp\\report.html".into(),
            "--data-dir".into(),
            "C:\\temp\\data".into(),
        ])
        .expect("valid full export options");
        assert!(!full_opts.all);
        assert_eq!(full_opts.ids, vec!["b1", "b2"]);
        assert_eq!(full_opts.baseline.as_deref(), Some("b1"));
        assert_eq!(full_opts.format, ReportFormat::Html);
        assert_eq!(full_opts.theme, ReportTheme::Light);
        assert_eq!(full_opts.lang, Lang::Zh);
        assert_eq!(full_opts.out, Some(PathBuf::from("C:\\temp\\report.html")));
        assert_eq!(full_opts.data_dir, Some(PathBuf::from("C:\\temp\\data")));

        // All format aliases
        for (raw, expected) in [
            ("md", ReportFormat::Markdown),
            ("markdown", ReportFormat::Markdown),
            ("csv", ReportFormat::Csv),
            ("html", ReportFormat::Html),
            ("svg", ReportFormat::Svg),
            ("png", ReportFormat::Png),
            ("bundle", ReportFormat::Bundle),
        ] {
            let parsed = parse_export_options(&["--all".into(), "--format".into(), raw.into()])
                .expect("valid format");
            assert_eq!(parsed.format, expected, "format={raw}");
        }

        // Language aliases
        assert_eq!(
            parse_export_options(&["--all".into(), "--lang".into(), "zh-CN".into()])
                .unwrap()
                .lang,
            Lang::Zh
        );
        assert_eq!(
            parse_export_options(&["--all".into(), "--lang".into(), "en-US".into()])
                .unwrap()
                .lang,
            Lang::En
        );

        // Invalid combinations & malformed values rejected
        assert!(parse_export_options(&[]).is_err(), "neither --all nor ids");
        assert!(
            parse_export_options(&["--all".into(), "b1".into()]).is_err(),
            "both --all and explicit ids"
        );
        assert!(
            parse_export_options(&["--all".into(), "--format".into(), "pdf".into()]).is_err(),
            "unsupported format"
        );
        assert!(
            parse_export_options(&["--all".into(), "--theme".into(), "sepia".into()]).is_err(),
            "invalid theme"
        );
        assert!(
            parse_export_options(&["--all".into(), "--lang".into(), "fr".into()]).is_err(),
            "invalid lang"
        );
        assert!(parse_export_options(&["--all".into(), "--out".into(), "   ".into()]).is_err());
        assert!(parse_export_options(&["--all".into(), "--baseline".into()]).is_err());
        assert!(parse_export_options(&["--all".into(), "--unknown".into()]).is_err());
    }

    #[test]
    fn parses_stress_options_with_defaults_targets_and_duration_bounds() {
        let to_args = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let defaults = parse_stress_options(&[]).unwrap();
        assert_eq!(defaults.target, StressTarget::Cpu);
        assert_eq!(defaults.intensity, StressIntensity::Standard);
        assert_eq!(defaults.duration_secs, 600);
        assert!(defaults.label.is_none());

        let opts = parse_stress_options(&to_args(&[
            "--target",
            "both",
            "--intensity",
            "max",
            "--minutes",
            "20",
            "--label",
            "Dual burn",
            "--tags",
            "cooler:aio, paste:ptm",
            "--threads",
            "8",
            "--no-telemetry",
        ]))
        .unwrap();
        assert_eq!(opts.target, StressTarget::CpuGpu);
        assert_eq!(opts.intensity, StressIntensity::Maximum);
        assert_eq!(opts.duration_secs, 1200);
        assert_eq!(opts.label.as_deref(), Some("Dual burn"));
        assert_eq!(opts.tags, vec!["cooler:aio", "paste:ptm"]);
        assert_eq!(opts.threads, Some(8));
        assert!(opts.no_telemetry);

        let secs = parse_stress_options(&to_args(&["--target", "gpu", "--seconds", "5"])).unwrap();
        assert_eq!((secs.target, secs.duration_secs), (StressTarget::Gpu, 5));

        let thermal =
            parse_stress_options(&to_args(&["--intensity", "thermal", "--seconds", "20"])).unwrap();
        assert_eq!(thermal.intensity, StressIntensity::Thermal);
        let hotspot = parse_stress_options(&to_args(&[
            "--intensity",
            "hotspot",
            "--threads",
            "6",
            "--seconds",
            "20",
        ]))
        .unwrap();
        assert_eq!(hotspot.intensity, StressIntensity::Hotspot);
        assert_eq!(hotspot.threads, Some(6));

        assert!(parse_stress_options(&to_args(&["--target", "ram"])).is_err());
        assert!(parse_stress_options(&to_args(&["--intensity", "extreme-plus"])).is_err());
        assert!(parse_stress_options(&to_args(&["--intensity"])).is_err());
        assert!(parse_stress_options(&to_args(&["--minutes", "0"])).is_err());
        assert!(parse_stress_options(&to_args(&["--minutes", "481"])).is_err());
        assert!(parse_stress_options(&to_args(&["--minutes", "5", "--seconds", "5"])).is_err());
        assert!(parse_stress_options(&to_args(&["--threads", "0"])).is_err());
        assert!(parse_stress_options(&to_args(&["--label"])).is_err());
        assert!(parse_stress_options(&to_args(&["--bogus"])).is_err());
    }

    #[test]
    fn parses_verify_regression_options_and_rejects_invalid_values() {
        let to_args = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();

        let defaults = parse_verify_regression_options(&[]).expect("defaults");
        assert_eq!(defaults.thresholds, RegressionThresholds::default());
        assert!(defaults.data_dir.is_none());
        assert!(defaults.baseline.is_none());
        assert!(defaults.desktop_probe.is_none());
        assert!(defaults.json_out.is_none());
        assert!(defaults.md_out.is_none());

        let full = parse_verify_regression_options(&to_args(&[
            "--data-dir",
            "C:\\temp\\reg-data",
            "--baseline",
            "C:\\temp\\base.json",
            "--min-batches",
            "3",
            "--max-cv",
            "1.5",
            "--max-cross-cv",
            "1.8",
            "--max-regression",
            "4.0",
            "--desktop-probe",
            "C:\\temp\\probe.json",
            "--max-desktop-mem-mib",
            "75.0",
            "--max-desktop-cpu-pct",
            "0.4",
            "--json-out",
            "C:\\temp\\out.json",
            "--md-out",
            "C:\\temp\\out.md",
        ]))
        .expect("full options");
        assert_eq!(full.data_dir, Some(PathBuf::from("C:\\temp\\reg-data")));
        assert_eq!(full.baseline, Some(PathBuf::from("C:\\temp\\base.json")));
        assert_eq!(
            full.desktop_probe,
            Some(PathBuf::from("C:\\temp\\probe.json"))
        );
        assert_eq!(full.json_out, Some(PathBuf::from("C:\\temp\\out.json")));
        assert_eq!(full.md_out, Some(PathBuf::from("C:\\temp\\out.md")));
        assert_eq!(full.thresholds.min_batches, 3);
        assert!((full.thresholds.max_within_cv_pct - 1.5).abs() < 1e-12);
        assert!((full.thresholds.max_cross_batch_cv_pct - 1.8).abs() < 1e-12);
        assert!((full.thresholds.max_baseline_regression_pct - 4.0).abs() < 1e-12);
        assert!((full.thresholds.max_desktop_working_set_mib - 75.0).abs() < 1e-12);
        assert!((full.thresholds.max_desktop_idle_cpu_pct - 0.4).abs() < 1e-12);

        // Reject invalid values.
        assert!(parse_verify_regression_options(&to_args(&["--min-batches", "0"])).is_err());
        assert!(parse_verify_regression_options(&to_args(&["--max-cv", "-0.1"])).is_err());
        assert!(parse_verify_regression_options(&to_args(&["--max-cross-cv", "NaN"])).is_err());
        assert!(parse_verify_regression_options(&to_args(&["--max-regression", "-1"])).is_err());
        assert!(
            parse_verify_regression_options(&to_args(&["--max-desktop-mem-mib", "0"])).is_err()
        );
        assert!(
            parse_verify_regression_options(&to_args(&["--max-desktop-cpu-pct", "-0.2"])).is_err()
        );
        assert!(parse_verify_regression_options(&to_args(&["--json-out", "   "])).is_err());
        assert!(parse_verify_regression_options(&to_args(&["--unknown"])).is_err());
    }

    #[test]
    fn verify_regression_command_persists_reports_and_enforces_baseline_and_empty_dir() {
        use caliper_core::{
            BenchmarkBatch, DesktopProbeSummary, HardwareFingerprint, SCHEMA_VERSION,
            compute_sample_stats,
        };
        use std::time::{SystemTime, UNIX_EPOCH};

        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let root =
            std::env::temp_dir().join(format!("caliper-cli-reg-{}-{nanos}", std::process::id()));
        let empty_dir = root.join("empty");
        let data_dir = root.join("data");
        let json_out = root.join("reports").join("reg.json");
        let md_out = root.join("reports").join("reg.md");

        // 1. Missing/empty data-dir returns Fail (non-zero ExitCode) without creating data_dir/batches.
        let empty_code = cmd_verify_regression(&[
            "--data-dir".into(),
            empty_dir.to_string_lossy().into_owned(),
        ])
        .expect("runs cleanly");
        assert_eq!(empty_code, ExitCode::FAILURE);
        assert!(!empty_dir.join("batches").exists());

        // 2. Populate 2 consistent verified batches.
        let store = BatchStore::open(&data_dir).expect("open store");
        for (idx, val) in [(1, 1000.0), (2, 1004.0)] {
            let batch = BenchmarkBatch {
                schema_version: SCHEMA_VERSION,
                id: format!("20261224-12000{idx}-reg{idx}"),
                label: format!("run-{idx}"),
                tags: vec![],
                notes: String::new(),
                scenario_id: ScenarioId::Custom,
                created_at_utc: "2026-12-24T12:00:00Z".into(),
                app_version: "0.1.0".into(),
                hardware: HardwareFingerprint {
                    cpu_model: "Test CPU".into(),
                    physical_cores: 8,
                    logical_processors: 16,
                    ..Default::default()
                },
                results: vec![WorkloadResult {
                    workload_id: "cpu.fp64_gemm_mt.v2".into(),
                    display_name: "CPU FP64 GEMM".into(),
                    subsystem: Subsystem::Cpu,
                    unit: MetricUnit::Gflops,
                    direction: ScoreDirection::HigherIsBetter,
                    samples: vec![val, val + 1.0, val - 1.0],
                    summary: compute_sample_stats(&[val, val + 1.0, val - 1.0]),
                    normalized_score: 2200.0,
                    duration_ms: 400,
                    verification: VerificationStatus::Passed {
                        checksum: "ok".into(),
                    },
                    started_at_utc: None,
                    ended_at_utc: None,
                    telemetry: None,
                    series_points: vec![],
                    attributes: BTreeMap::new(),
                    extra_metrics: BTreeMap::new(),
                }],
                composite_score: Some(2200.0),
                warnings: vec![],
                baseline_version: Some(BASELINE_VERSION.into()),
                preset_id: None,
                preset_name: None,
                run_profile: None,
            };
            store.save(&batch).expect("save batch");
        }

        let probe_path = root.join("probe.json");
        let probe = DesktopProbeSummary {
            smoke_compare_exit_code: 0,
            idle_working_set_mib: 48.5,
            idle_cpu_pct: 0.1,
            child_process_count: 0,
            graceful_exit_code: 0,
            window_title: "Caliper".into(),
        };
        fs::create_dir_all(&root).unwrap();
        let probe_json = format!(
            "{{\"smoke_compare_exit_code\":{},\"idle_working_set_mib\":{},\"idle_cpu_pct\":{},\"child_process_count\":{},\"graceful_exit_code\":{},\"window_title\":\"{}\"}}",
            probe.smoke_compare_exit_code,
            probe.idle_working_set_mib,
            probe.idle_cpu_pct,
            probe.child_process_count,
            probe.graceful_exit_code,
            probe.window_title
        );
        fs::write(&probe_path, probe_json).unwrap();

        // 3. Passing run writes both JSON & Markdown atomically and exits 0.
        let pass_code = cmd_verify_regression(&[
            "--data-dir".into(),
            data_dir.to_string_lossy().into_owned(),
            "--desktop-probe".into(),
            probe_path.to_string_lossy().into_owned(),
            "--json-out".into(),
            json_out.to_string_lossy().into_owned(),
            "--md-out".into(),
            md_out.to_string_lossy().into_owned(),
        ])
        .expect("passing run");
        assert_eq!(pass_code, ExitCode::SUCCESS);
        assert!(json_out.exists());
        assert!(md_out.exists());
        assert!(!PathBuf::from(format!("{}.tmp", json_out.display())).exists());

        // 4. Re-running with its own report as --baseline passes.
        let base_pass = cmd_verify_regression(&[
            "--data-dir".into(),
            data_dir.to_string_lossy().into_owned(),
            "--baseline".into(),
            json_out.to_string_lossy().into_owned(),
        ])
        .expect("baseline self-check");
        assert_eq!(base_pass, ExitCode::SUCCESS);

        // 5. Inflated baseline triggers regression failure (ExitCode::FAILURE).
        let mut inflated = load_regression_report(&json_out).expect("load saved");
        inflated.workloads[0].cross_batch_median *= 1.20;
        let inflated_path = root.join("inflated-baseline.json");
        save_regression_report_atomic(&inflated_path, &inflated).expect("save inflated");

        let reg_fail = cmd_verify_regression(&[
            "--data-dir".into(),
            data_dir.to_string_lossy().into_owned(),
            "--baseline".into(),
            inflated_path.to_string_lossy().into_owned(),
        ])
        .expect("regression failure");
        assert_eq!(reg_fail, ExitCode::FAILURE);

        let _ = fs::remove_dir_all(&root);
    }
}
