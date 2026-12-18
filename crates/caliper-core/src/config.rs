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

/// Preferred UI language persisted in `config.json`.
///
/// Deserialization is lenient: unknown or malformed values fall back to [`LanguagePreference::System`]
/// so that a hand-edited config never discards the rest of the user's preferences.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum LanguagePreference {
    /// Follow the operating system UI locale (`zh*` -> Simplified Chinese, otherwise English).
    #[default]
    System,
    ZhCn,
    En,
}

impl LanguagePreference {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::System => "system",
            Self::ZhCn => "zh_cn",
            Self::En => "en",
        }
    }

    /// Parses a persisted/CLI language token leniently (case-insensitive, `-`/`_` agnostic).
    pub fn parse_lenient(raw: &str) -> Self {
        let norm = raw.trim().to_ascii_lowercase().replace('-', "_");
        match norm.as_str() {
            "zh" | "zh_cn" | "zh_hans" | "zh_hans_cn" | "chinese" => Self::ZhCn,
            "en" | "en_us" | "en_gb" | "english" => Self::En,
            _ => Self::System,
        }
    }
}

impl<'de> Deserialize<'de> for LanguagePreference {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let raw = Option::<serde_json::Value>::deserialize(deserializer)?;
        Ok(match raw {
            Some(serde_json::Value::String(s)) => Self::parse_lenient(&s),
            _ => Self::System,
        })
    }
}

/// Application preferences persisted at `<data_dir>/config.json` (Schema v1).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct AppConfig {
    pub schema_version: u32,
    pub theme: ThemePreference,
    /// UI language preference (added in WP-404; absent in older configs -> `system`).
    #[serde(default)]
    pub language: LanguagePreference,
    pub default_iterations: usize,
    pub cooldown_ms: u64,
    pub quick_mode: bool,
    pub enable_telemetry: bool,
    /// Opt-in Windows UAC auto-elevation on startup (default `false`, standard user).
    #[serde(default)]
    pub run_as_admin: bool,
    pub storage_dir: Option<String>,
    pub gpu_adapter_filter: Option<String>,
    pub argus_history_dir: Option<String>,
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            schema_version: SCHEMA_VERSION,
            theme: ThemePreference::System,
            language: LanguagePreference::System,
            default_iterations: 3,
            cooldown_ms: 500,
            quick_mode: false,
            enable_telemetry: true,
            run_as_admin: false,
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
            language: self.language,
            default_iterations: self.default_iterations.clamp(1, 20),
            cooldown_ms: self.cooldown_ms.min(60_000),
            quick_mode: self.quick_mode,
            enable_telemetry: self.enable_telemetry,
            run_as_admin: self.run_as_admin,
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
        assert!(!cfg.run_as_admin);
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
            language: LanguagePreference::ZhCn,
            default_iterations: 5,
            cooldown_ms: 1000,
            quick_mode: true,
            enable_telemetry: false,
            run_as_admin: true,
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
        assert_eq!(loaded.language, LanguagePreference::ZhCn);
        assert_eq!(loaded.default_iterations, 5);
        assert_eq!(loaded.cooldown_ms, 1000);
        assert!(loaded.quick_mode);
        assert!(!loaded.enable_telemetry);
        assert!(loaded.run_as_admin);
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
        assert_eq!(loaded.language, LanguagePreference::System);
        assert!(loaded.quick_mode);
        assert_eq!(loaded.default_iterations, 3);
        assert_eq!(loaded.cooldown_ms, 500);
        assert!(loaded.enable_telemetry);
        assert!(!loaded.run_as_admin);
        assert_eq!(loaded.storage_dir, None);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn language_preference_serializes_snake_case_and_parses_leniently() {
        let json = serde_json::to_string(&LanguagePreference::ZhCn).unwrap();
        assert_eq!(json, "\"zh_cn\"");
        assert_eq!(
            serde_json::to_string(&LanguagePreference::En).unwrap(),
            "\"en\""
        );

        let parse = |raw: &str| serde_json::from_str::<LanguagePreference>(raw).unwrap();
        assert_eq!(parse("\"zh_cn\""), LanguagePreference::ZhCn);
        assert_eq!(parse("\"zh-CN\""), LanguagePreference::ZhCn);
        assert_eq!(parse("\"EN\""), LanguagePreference::En);
        assert_eq!(parse("\"system\""), LanguagePreference::System);
        assert_eq!(parse("\"klingon\""), LanguagePreference::System);
        assert_eq!(parse("42"), LanguagePreference::System);
        assert_eq!(parse("null"), LanguagePreference::System);
    }

    #[test]
    fn malformed_language_value_preserves_other_preferences() {
        let dir = unique_temp_dir("caliper-cfg-lang-bad");
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        fs::write(
            dir.join("config.json"),
            r#"{"theme":"dark","language":{"nested":true},"cooldown_ms":750}"#,
        )
        .unwrap();

        let loaded = load_app_config(&dir).unwrap();
        assert_eq!(loaded.theme, ThemePreference::Dark);
        assert_eq!(loaded.language, LanguagePreference::System);
        assert_eq!(loaded.cooldown_ms, 750);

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
