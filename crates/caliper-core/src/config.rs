use crate::model::SCHEMA_VERSION;
use crate::storage::StorageError;
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};

/// Preferred UI color theme mode persisted in `config.json`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ThemePreference {
    #[default]
    System,
    Dark,
    Light,
}

impl ThemePreference {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::System => "system",
            Self::Dark => "dark",
            Self::Light => "light",
        }
    }

    pub fn display_name(self) -> &'static str {
        match self {
            Self::System => "System",
            Self::Dark => "Dark",
            Self::Light => "Light",
        }
    }
}

/// Application preferences persisted at `<data_dir>/config.json` (Schema v1).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct AppConfig {
    pub schema_version: u32,
    pub theme: ThemePreference,
    pub default_iterations: usize,
    pub cooldown_ms: u64,
    pub quick_mode: bool,
    pub enable_telemetry: bool,
    pub storage_dir: Option<String>,
    pub gpu_adapter_filter: Option<String>,
    pub argus_history_dir: Option<String>,
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            schema_version: SCHEMA_VERSION,
            theme: ThemePreference::System,
            default_iterations: 3,
            cooldown_ms: 500,
            quick_mode: false,
            enable_telemetry: true,
            storage_dir: None,
            gpu_adapter_filter: None,
            argus_history_dir: None,
        }
    }
}

impl AppConfig {
    /// Returns a normalized copy with bounded numeric fields and trimmed optional paths/filters.
    pub fn sanitized(&self) -> Self {
        Self {
            schema_version: SCHEMA_VERSION,
            theme: self.theme,
            default_iterations: self.default_iterations.clamp(1, 20),
            cooldown_ms: self.cooldown_ms.min(60_000),
            quick_mode: self.quick_mode,
            enable_telemetry: self.enable_telemetry,
            storage_dir: trim_non_empty(self.storage_dir.as_deref()),
            gpu_adapter_filter: trim_non_empty(self.gpu_adapter_filter.as_deref()),
            argus_history_dir: trim_non_empty(self.argus_history_dir.as_deref()),
        }
    }
}

fn trim_non_empty(raw: Option<&str>) -> Option<String> {
    raw.map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToString::to_string)
}

/// Returns the canonical path `<root_dir>/config.json`.
pub fn app_config_path(root_dir: impl AsRef<Path>) -> PathBuf {
    root_dir.as_ref().join("config.json")
}

/// Loads `AppConfig` from `<root_dir>/config.json`.
///
/// Returns `AppConfig::default()` when the file does not yet exist.
pub fn load_app_config(root_dir: impl AsRef<Path>) -> Result<AppConfig, StorageError> {
    let path = app_config_path(root_dir);
    if !path.exists() {
        return Ok(AppConfig::default());
    }
    let bytes = fs::read(&path)?;
    let cfg: AppConfig = serde_json::from_slice(&bytes)?;
    if cfg.schema_version > SCHEMA_VERSION {
        return Err(StorageError::UnsupportedSchema {
            found: cfg.schema_version,
        });
    }
    Ok(cfg.sanitized())
}

/// Atomically persists `AppConfig` to `<root_dir>/config.json` via `config.json.tmp` + rename.
pub fn save_app_config(
    root_dir: impl AsRef<Path>,
    cfg: &AppConfig,
) -> Result<PathBuf, StorageError> {
    let root = root_dir.as_ref();
    fs::create_dir_all(root)?;
    let final_path = app_config_path(root);
    let tmp_path = root.join("config.json.tmp");
    let sanitized = cfg.sanitized();
    let bytes = serde_json::to_vec_pretty(&sanitized)?;
    fs::write(&tmp_path, bytes)?;
    fs::rename(&tmp_path, &final_path)?;
    Ok(final_path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn unique_temp_dir(prefix: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        std::env::temp_dir().join(format!("{prefix}-{}-{nanos}", std::process::id()))
    }

    #[test]
    fn missing_config_file_returns_defaults() {
        let dir = unique_temp_dir("caliper-cfg-missing");
        let _ = fs::remove_dir_all(&dir);
        let cfg = load_app_config(&dir).unwrap();
        assert_eq!(cfg, AppConfig::default());
        assert_eq!(cfg.theme, ThemePreference::System);
        assert_eq!(cfg.default_iterations, 3);
        assert_eq!(cfg.cooldown_ms, 500);
        assert!(!cfg.quick_mode);
        assert!(cfg.enable_telemetry);
        assert_eq!(cfg.storage_dir, None);
        assert_eq!(cfg.gpu_adapter_filter, None);
        assert_eq!(cfg.argus_history_dir, None);
    }

    #[test]
    fn round_trips_app_config_atomically() {
        let dir = unique_temp_dir("caliper-cfg-roundtrip");
        let _ = fs::remove_dir_all(&dir);

        let cfg = AppConfig {
            schema_version: SCHEMA_VERSION,
            theme: ThemePreference::Dark,
            default_iterations: 5,
            cooldown_ms: 1000,
            quick_mode: true,
            enable_telemetry: false,
            storage_dir: Some("  D:\\bench-scratch  ".into()),
            gpu_adapter_filter: Some(" RTX 5070 ".into()),
            argus_history_dir: Some("   ".into()),
        };

        let saved_path = save_app_config(&dir, &cfg).unwrap();
        assert_eq!(saved_path, dir.join("config.json"));
        assert!(saved_path.exists());
        assert!(!dir.join("config.json.tmp").exists());

        let loaded = load_app_config(&dir).unwrap();
        assert_eq!(loaded.theme, ThemePreference::Dark);
        assert_eq!(loaded.default_iterations, 5);
        assert_eq!(loaded.cooldown_ms, 1000);
        assert!(loaded.quick_mode);
        assert!(!loaded.enable_telemetry);
        assert_eq!(loaded.storage_dir.as_deref(), Some("D:\\bench-scratch"));
        assert_eq!(loaded.gpu_adapter_filter.as_deref(), Some("RTX 5070"));
        assert_eq!(loaded.argus_history_dir, None);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn deserializes_legacy_partial_config_with_defaults() {
        let dir = unique_temp_dir("caliper-cfg-partial");
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();

        fs::write(
            dir.join("config.json"),
            r#"{"theme":"light","quick_mode":true}"#,
        )
        .unwrap();

        let loaded = load_app_config(&dir).unwrap();
        assert_eq!(loaded.schema_version, SCHEMA_VERSION);
        assert_eq!(loaded.theme, ThemePreference::Light);
        assert!(loaded.quick_mode);
        assert_eq!(loaded.default_iterations, 3);
        assert_eq!(loaded.cooldown_ms, 500);
        assert!(loaded.enable_telemetry);
        assert_eq!(loaded.storage_dir, None);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn rejects_unsupported_future_schema_version() {
        let dir = unique_temp_dir("caliper-cfg-schema");
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();

        fs::write(dir.join("config.json"), r#"{"schema_version":99}"#).unwrap();

        let err = load_app_config(&dir).unwrap_err();
        assert!(matches!(err, StorageError::UnsupportedSchema { found: 99 }));

        let _ = fs::remove_dir_all(&dir);
    }
}
