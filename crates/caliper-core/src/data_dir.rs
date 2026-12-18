//! Default local data directory resolution (portable-first, WP-404).
//!
//! Resolution order (first match wins, explicit `--data-dir` flags are handled by callers):
//!
//! 1. `CALIPER_DATA_DIR` environment variable (explicit override, never probed).
//! 2. Development build: executable lives under `<workspace>/target/**` next to a `Cargo.toml`
//!    -> `<workspace>/data` (git-ignored; shared by debug/release/quick, CLI and desktop).
//! 3. Portable install: `<exe_dir>/data` when that directory is writable.
//! 4. Legacy per-user location `%LOCALAPPDATA%\dev.caliper.bench` (read-only install dirs such
//!    as `C:\Program Files`).
//! 5. `<temp>/dev.caliper.bench` as the last resort.

use crate::model::{BenchmarkBatch, SCHEMA_VERSION};
use crate::storage::StorageError;
use std::fs;
use std::path::{Path, PathBuf};

/// Environment variable that explicitly overrides the default data directory.
pub const DATA_DIR_ENV_VAR: &str = "CALIPER_DATA_DIR";
/// Sub-directory name used for portable / workspace data roots.
pub const PORTABLE_DATA_DIR_NAME: &str = "data";
/// Legacy per-user directory name below `%LOCALAPPDATA%` (pre WP-404 default).
pub const LEGACY_DATA_DIR_NAME: &str = "dev.caliper.bench";

/// Where the resolved data directory came from (shown in Settings / CLI diagnostics).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DataDirSource {
    /// Explicit `--data-dir` command line flag.
    CommandLine,
    /// `CALIPER_DATA_DIR` environment variable.
    Environment,
    /// `<workspace>/data` because the executable runs from a Cargo `target` directory.
    Workspace,
    /// `<exe_dir>/data` portable directory next to the application.
    Portable,
    /// `%LOCALAPPDATA%\dev.caliper.bench` fallback (install directory not writable).
    LocalAppData,
    /// System temp directory fallback.
    Temp,
}

impl DataDirSource {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::CommandLine => "command_line",
            Self::Environment => "environment",
            Self::Workspace => "workspace",
            Self::Portable => "portable",
            Self::LocalAppData => "local_app_data",
            Self::Temp => "temp",
        }
    }
}

/// Resolved data directory plus its provenance.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DataDirResolution {
    pub path: PathBuf,
    pub source: DataDirSource,
}

/// Snapshot of the process environment relevant to data directory resolution.
#[derive(Debug, Clone, Default)]
pub struct DataDirEnv {
    pub env_override: Option<PathBuf>,
    pub exe_dir: Option<PathBuf>,
    pub local_app_data: Option<PathBuf>,
    pub temp_dir: PathBuf,
}

impl DataDirEnv {
    /// Captures the real process environment.
    pub fn from_process() -> Self {
        let env_override = std::env::var_os(DATA_DIR_ENV_VAR)
            .map(PathBuf::from)
            .filter(|p| !p.as_os_str().is_empty() && !p.to_string_lossy().trim().is_empty());
        let exe_dir = std::env::current_exe()
            .ok()
            .and_then(|exe| exe.parent().map(Path::to_path_buf));
        let local_app_data = std::env::var_os("LOCALAPPDATA")
            .map(PathBuf::from)
            .filter(|p| !p.as_os_str().is_empty());
        Self {
            env_override,
            exe_dir,
            local_app_data,
            temp_dir: std::env::temp_dir(),
        }
    }
}

/// Returns the Cargo workspace root when `exe_dir` lies inside `<root>/target/...` and
/// `<root>/Cargo.toml` exists (development builds via `cargo run` / `cargo test`).
pub fn find_cargo_workspace_root(exe_dir: &Path) -> Option<PathBuf> {
    exe_dir
        .ancestors()
        .find(|dir| {
            dir.file_name()
                .is_some_and(|name| name.eq_ignore_ascii_case("target"))
        })
        .and_then(Path::parent)
        .filter(|root| root.join("Cargo.toml").is_file())
        .map(Path::to_path_buf)
}

/// Pure resolution logic; `is_writable` is injected for deterministic unit tests.
pub fn resolve_data_dir_with(
    env: &DataDirEnv,
    is_writable: &dyn Fn(&Path) -> bool,
) -> DataDirResolution {
    if let Some(path) = env.env_override.clone() {
        return DataDirResolution {
            path,
            source: DataDirSource::Environment,
        };
    }

    if let Some(exe_dir) = env.exe_dir.as_deref() {
        if let Some(root) = find_cargo_workspace_root(exe_dir) {
            let candidate = root.join(PORTABLE_DATA_DIR_NAME);
            if is_writable(&candidate) {
                return DataDirResolution {
                    path: candidate,
                    source: DataDirSource::Workspace,
                };
            }
        }
        let portable = exe_dir.join(PORTABLE_DATA_DIR_NAME);
        if is_writable(&portable) {
            return DataDirResolution {
                path: portable,
                source: DataDirSource::Portable,
            };
        }
    }

    if let Some(local) = env.local_app_data.as_deref() {
        let candidate = local.join(LEGACY_DATA_DIR_NAME);
        if is_writable(&candidate) {
            return DataDirResolution {
                path: candidate,
                source: DataDirSource::LocalAppData,
            };
        }
    }

    DataDirResolution {
        path: env.temp_dir.join(LEGACY_DATA_DIR_NAME),
        source: DataDirSource::Temp,
    }
}

/// Resolves the default data directory for the current process.
pub fn resolve_default_data_dir() -> DataDirResolution {
    resolve_data_dir_with(&DataDirEnv::from_process(), &dir_is_writable)
}

/// Resolves the data directory honoring an explicit `--data-dir` override first.
pub fn resolve_data_dir(explicit: Option<PathBuf>) -> DataDirResolution {
    match explicit.filter(|p| !p.as_os_str().is_empty()) {
        Some(path) => DataDirResolution {
            path,
            source: DataDirSource::CommandLine,
        },
        None => resolve_default_data_dir(),
    }
}

/// Returns the default Caliper data directory (see module docs for the resolution order).
pub fn default_data_dir() -> PathBuf {
    resolve_default_data_dir().path
}

/// Returns the pre-WP-404 per-user data directory (`%LOCALAPPDATA%\dev.caliper.bench`).
pub fn legacy_data_dir() -> Option<PathBuf> {
    std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .filter(|p| !p.as_os_str().is_empty())
        .map(|p| p.join(LEGACY_DATA_DIR_NAME))
}

/// Probes whether `dir` can be created and written by creating and removing a marker file.
/// Never panics; returns `false` on any I/O failure.
pub fn dir_is_writable(dir: &Path) -> bool {
    if dir.exists() && !dir.is_dir() {
        return false;
    }
    if fs::create_dir_all(dir).is_err() {
        return false;
    }
    let probe = dir.join(format!(".caliper-write-probe-{}", std::process::id()));
    match fs::write(&probe, b"ok") {
        Ok(()) => {
            let _ = fs::remove_file(&probe);
            true
        }
        Err(_) => false,
    }
}

/// Counts `*.json` batch files under `<root>/batches` without parsing them.
pub fn count_batch_files(root: &Path) -> usize {
    let Ok(entries) = fs::read_dir(root.join("batches")) else {
        return 0;
    };
    entries
        .filter_map(Result::ok)
        .filter(|e| e.path().extension().and_then(|s| s.to_str()) == Some("json"))
        .count()
}

/// Outcome of importing batches from a legacy data directory.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct LegacyImportReport {
    /// Batch JSON files copied into the target store.
    pub copied: usize,
    /// Batch JSON files skipped because the same file name already exists in the target.
    pub skipped_existing: usize,
    /// Batch JSON files skipped because they are unreadable or use an unsupported schema.
    pub skipped_invalid: usize,
}

/// Copies batch JSON files (and companion `.tel.jsonl` streams) from `from_root/batches` into
/// `to_root/batches`. Existing target files are never overwritten and the source is untouched.
pub fn import_legacy_batches(
    from_root: &Path,
    to_root: &Path,
) -> Result<LegacyImportReport, StorageError> {
    let mut report = LegacyImportReport::default();
    let src_dir = from_root.join("batches");
    let dst_dir = to_root.join("batches");
    if !src_dir.is_dir() || same_dir(&src_dir, &dst_dir) {
        return Ok(report);
    }
    fs::create_dir_all(&dst_dir)?;

    let mut entries: Vec<PathBuf> = fs::read_dir(&src_dir)?
        .filter_map(Result::ok)
        .map(|e| e.path())
        .filter(|p| p.extension().and_then(|s| s.to_str()) == Some("json"))
        .collect();
    entries.sort();

    for src_json in entries {
        let Some(file_name) = src_json.file_name() else {
            continue;
        };
        let dst_json = dst_dir.join(file_name);
        if dst_json.exists() {
            report.skipped_existing += 1;
            continue;
        }
        let valid = fs::read(&src_json)
            .ok()
            .and_then(|bytes| serde_json::from_slice::<BenchmarkBatch>(&bytes).ok())
            .is_some_and(|b| b.schema_version <= SCHEMA_VERSION);
        if !valid {
            report.skipped_invalid += 1;
            continue;
        }
        fs::copy(&src_json, &dst_json)?;
        report.copied += 1;

        let stem = src_json
            .file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_default();
        let src_tel = src_dir.join(format!("{stem}.tel.jsonl"));
        let dst_tel = dst_dir.join(format!("{stem}.tel.jsonl"));
        if src_tel.is_file() && !dst_tel.exists() {
            fs::copy(&src_tel, &dst_tel)?;
        }
    }
    Ok(report)
}

fn same_dir(a: &Path, b: &Path) -> bool {
    match (fs::canonicalize(a), fs::canonicalize(b)) {
        (Ok(ca), Ok(cb)) => ca == cb,
        _ => a == b,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{HardwareFingerprint, ScenarioId};
    use std::time::{SystemTime, UNIX_EPOCH};

    fn unique_temp_dir(prefix: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        std::env::temp_dir().join(format!("{prefix}-{}-{nanos}", std::process::id()))
    }

    fn env(exe_dir: Option<&str>, local: Option<&str>) -> DataDirEnv {
        DataDirEnv {
            env_override: None,
            exe_dir: exe_dir.map(PathBuf::from),
            local_app_data: local.map(PathBuf::from),
            temp_dir: PathBuf::from(r"T:\tmp"),
        }
    }

    #[test]
    fn portable_dir_next_to_executable_is_preferred_when_writable() {
        let e = env(
            Some(r"D:\Tools\Caliper"),
            Some(r"C:\Users\me\AppData\Local"),
        );
        let res = resolve_data_dir_with(&e, &|_| true);
        assert_eq!(res.source, DataDirSource::Portable);
        assert_eq!(res.path, PathBuf::from(r"D:\Tools\Caliper").join("data"));
    }

    #[test]
    fn read_only_install_dir_falls_back_to_local_app_data_then_temp() {
        let e = env(
            Some(r"C:\Program Files\Caliper"),
            Some(r"C:\Users\me\AppData\Local"),
        );
        let res = resolve_data_dir_with(&e, &|p: &Path| {
            !p.to_string_lossy().contains("Program Files")
        });
        assert_eq!(res.source, DataDirSource::LocalAppData);
        assert_eq!(
            res.path,
            PathBuf::from(r"C:\Users\me\AppData\Local").join(LEGACY_DATA_DIR_NAME)
        );

        let nothing_writable = resolve_data_dir_with(&e, &|_| false);
        assert_eq!(nothing_writable.source, DataDirSource::Temp);
        assert_eq!(
            nothing_writable.path,
            PathBuf::from(r"T:\tmp").join(LEGACY_DATA_DIR_NAME)
        );

        let no_exe_no_local = resolve_data_dir_with(&env(None, None), &|_| true);
        assert_eq!(no_exe_no_local.source, DataDirSource::Temp);
    }

    #[test]
    fn env_override_wins_without_probing() {
        let mut e = env(Some(r"D:\Tools\Caliper"), None);
        e.env_override = Some(PathBuf::from(r"E:\bench-data"));
        let res = resolve_data_dir_with(&e, &|_| panic!("override must not probe"));
        assert_eq!(res.source, DataDirSource::Environment);
        assert_eq!(res.path, PathBuf::from(r"E:\bench-data"));
    }

    #[test]
    fn cargo_target_executable_uses_shared_workspace_data_dir() {
        let root = unique_temp_dir("caliper-ws-root");
        let exe_dir = root.join("target").join("release");
        fs::create_dir_all(&exe_dir).unwrap();
        fs::write(root.join("Cargo.toml"), "[workspace]\n").unwrap();

        assert_eq!(find_cargo_workspace_root(&exe_dir), Some(root.clone()));
        assert_eq!(
            find_cargo_workspace_root(&root.join("target").join("debug").join("deps")),
            Some(root.clone())
        );

        let e = DataDirEnv {
            exe_dir: Some(exe_dir.clone()),
            ..env(None, None)
        };
        let res = resolve_data_dir_with(&e, &|_| true);
        assert_eq!(res.source, DataDirSource::Workspace);
        assert_eq!(res.path, root.join("data"));

        // A `target` folder without a sibling Cargo.toml is treated as a normal portable dir.
        let _ = fs::remove_file(root.join("Cargo.toml"));
        assert_eq!(find_cargo_workspace_root(&exe_dir), None);
        let res = resolve_data_dir_with(&e, &|_| true);
        assert_eq!(res.source, DataDirSource::Portable);
        assert_eq!(res.path, exe_dir.join("data"));

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn explicit_command_line_dir_overrides_default_resolution() {
        let res = resolve_data_dir(Some(PathBuf::from(r"F:\custom")));
        assert_eq!(res.source, DataDirSource::CommandLine);
        assert_eq!(res.path, PathBuf::from(r"F:\custom"));
        assert_ne!(
            resolve_data_dir(Some(PathBuf::new())).source,
            DataDirSource::CommandLine
        );
    }

    #[test]
    fn writable_probe_handles_creatable_dirs_and_file_collisions() {
        let dir = unique_temp_dir("caliper-probe");
        assert!(dir_is_writable(&dir.join("nested")));
        assert!(
            fs::read_dir(dir.join("nested")).unwrap().next().is_none(),
            "probe file must be cleaned up"
        );
        let file = dir.join("occupied");
        fs::write(&file, b"x").unwrap();
        assert!(!dir_is_writable(&file));
        let _ = fs::remove_dir_all(&dir);
    }

    fn sample_batch(id: &str) -> BenchmarkBatch {
        BenchmarkBatch {
            schema_version: SCHEMA_VERSION,
            id: id.into(),
            label: format!("Label {id}"),
            tags: vec![],
            notes: String::new(),
            scenario_id: ScenarioId::OverclockTuning,
            created_at_utc: "2026-12-15T02:00:00Z".into(),
            app_version: "0.1.0".into(),
            hardware: HardwareFingerprint::default(),
            results: vec![],
            composite_score: Some(1000.0),
            warnings: vec![],
            baseline_version: None,
            preset_id: None,
            preset_name: None,
            run_profile: None,
        }
    }

    #[test]
    fn imports_legacy_batches_without_overwriting_or_touching_source() {
        let legacy = unique_temp_dir("caliper-legacy-src");
        let target = unique_temp_dir("caliper-legacy-dst");
        let src_store = crate::storage::BatchStore::open(&legacy).unwrap();
        let dst_store = crate::storage::BatchStore::open(&target).unwrap();

        src_store.save(&sample_batch("b-001")).unwrap();
        src_store.save(&sample_batch("b-002")).unwrap();
        src_store
            .save_telemetry_stream(
                "b-001",
                &[crate::model::TelemetrySample {
                    elapsed_ms: 0,
                    cpu_temp_c: Some(70.0),
                    ..Default::default()
                }],
            )
            .unwrap();
        fs::write(src_store.batches_dir().join("broken.json"), b"{not json").unwrap();

        let mut existing = sample_batch("b-002");
        existing.label = "Target copy wins".into();
        dst_store.save(&existing).unwrap();

        assert_eq!(count_batch_files(&legacy), 3);
        let report = import_legacy_batches(&legacy, &target).unwrap();
        assert_eq!(
            report,
            LegacyImportReport {
                copied: 1,
                skipped_existing: 1,
                skipped_invalid: 1,
            }
        );

        let loaded = dst_store.load_all().unwrap();
        assert_eq!(loaded.len(), 2);
        assert_eq!(loaded[1].label, "Target copy wins");
        assert_eq!(dst_store.load_telemetry_stream("b-001").unwrap().len(), 1);
        assert_eq!(count_batch_files(&legacy), 3, "source must stay intact");

        // Second import is a no-op; importing a dir into itself is a no-op.
        let again = import_legacy_batches(&legacy, &target).unwrap();
        assert_eq!(again.copied, 0);
        assert_eq!(
            import_legacy_batches(&target, &target).unwrap(),
            LegacyImportReport::default()
        );
        // Missing legacy dir is handled gracefully.
        assert_eq!(
            import_legacy_batches(&legacy.join("missing"), &target).unwrap(),
            LegacyImportReport::default()
        );

        let _ = fs::remove_dir_all(&legacy);
        let _ = fs::remove_dir_all(&target);
    }
}
