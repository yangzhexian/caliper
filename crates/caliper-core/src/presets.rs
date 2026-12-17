use crate::model::{SCHEMA_VERSION, ScenarioId};
use crate::scenarios::{ScenarioWorkloadWeight, find_scenario};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};
use thiserror::Error;
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;

const DEFAULT_PRESET_ITERATIONS: usize = 3;
const DEFAULT_PRESET_COOLDOWN_MS: u64 = 500;
const MAX_PRESET_ITERATIONS: usize = 20;
const MAX_PRESET_COOLDOWN_MS: u64 = 60_000;

#[derive(Debug, Error)]
pub enum PresetError {
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
    #[error("JSON serialization error: {0}")]
    Json(#[from] serde_json::Error),
    #[error("unsupported preset catalog schema version {found} (max supported: {SCHEMA_VERSION})")]
    UnsupportedSchema { found: u32 },
    #[error("invalid preset: {0}")]
    InvalidPreset(String),
    #[error("preset name '{0}' already exists")]
    DuplicateName(String),
    #[error("builtin scenario '{0}' not found")]
    ScenarioNotFound(String),
}

fn default_preset_iterations() -> usize {
    DEFAULT_PRESET_ITERATIONS
}

fn default_preset_cooldown_ms() -> u64 {
    DEFAULT_PRESET_COOLDOWN_MS
}

/// User-defined custom benchmark scenario preset persisted in `<data_dir>/presets/custom-scenarios.json`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CustomPreset {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub description: String,
    pub workloads: Vec<ScenarioWorkloadWeight>,
    #[serde(default = "default_preset_iterations")]
    pub default_iterations: usize,
    #[serde(default = "default_preset_cooldown_ms")]
    pub cooldown_ms: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub soak_duration_secs: Option<u64>,
    #[serde(default)]
    pub created_at_utc: String,
    #[serde(default)]
    pub updated_at_utc: String,
}

impl CustomPreset {
    /// Creates a new custom preset draft (call [`PresetStore::upsert`] or [`Self::normalized`]
    /// to generate an ID, deduplicate workloads, and normalize weights to sum to `1.0`).
    pub fn new(
        name: impl Into<String>,
        description: impl Into<String>,
        workloads: Vec<ScenarioWorkloadWeight>,
    ) -> Self {
        Self {
            id: String::new(),
            name: name.into(),
            description: description.into(),
            workloads,
            default_iterations: DEFAULT_PRESET_ITERATIONS,
            cooldown_ms: DEFAULT_PRESET_COOLDOWN_MS,
            soak_duration_secs: None,
            created_at_utc: String::new(),
            updated_at_utc: String::new(),
        }
    }

    /// Validates and returns a cleaned copy of this preset:
    /// - rejects empty name, empty workload list, empty `workload_id`, non-positive/non-finite weights,
    ///   and `soak_duration_secs == Some(0)`;
    /// - deduplicates `workload_id` entries (preserving first appearance order);
    /// - normalizes all positive weights so their sum equals `1.0`;
    /// - clamps `default_iterations` to `1..=20` and `cooldown_ms` to `0..=60_000`.
    pub fn normalized(&self) -> Result<Self, PresetError> {
        let name = self.name.trim().to_string();
        if name.is_empty() {
            return Err(PresetError::InvalidPreset(
                "preset name must not be empty".into(),
            ));
        }
        if let Some(0) = self.soak_duration_secs {
            return Err(PresetError::InvalidPreset(
                "soak_duration_secs must be >= 1 when specified".into(),
            ));
        }

        let mut seen = HashSet::new();
        let mut deduped: Vec<ScenarioWorkloadWeight> = Vec::with_capacity(self.workloads.len());
        for item in &self.workloads {
            let wid = item.workload_id.trim();
            if wid.is_empty() {
                return Err(PresetError::InvalidPreset(
                    "workload_id must not be empty".into(),
                ));
            }
            if !item.weight.is_finite() || item.weight <= 0.0 {
                return Err(PresetError::InvalidPreset(format!(
                    "weight for workload '{wid}' must be finite and > 0 (got {})",
                    item.weight
                )));
            }
            if seen.insert(wid.to_string()) {
                deduped.push(ScenarioWorkloadWeight {
                    workload_id: wid.to_string(),
                    weight: item.weight,
                });
            }
        }

        if deduped.is_empty() {
            return Err(PresetError::InvalidPreset(
                "preset must contain at least one workload".into(),
            ));
        }

        let total_weight: f64 = deduped.iter().map(|w| w.weight).sum();
        if !total_weight.is_finite() || total_weight <= 0.0 {
            return Err(PresetError::InvalidPreset(
                "total workload weight must be positive".into(),
            ));
        }
        for item in &mut deduped {
            item.weight /= total_weight;
        }

        Ok(Self {
            id: self.id.trim().to_string(),
            name,
            description: self.description.trim().to_string(),
            workloads: deduped,
            default_iterations: self.default_iterations.clamp(1, MAX_PRESET_ITERATIONS),
            cooldown_ms: self.cooldown_ms.min(MAX_PRESET_COOLDOWN_MS),
            soak_duration_secs: self.soak_duration_secs,
            created_at_utc: self.created_at_utc.trim().to_string(),
            updated_at_utc: self.updated_at_utc.trim().to_string(),
        })
    }
}

/// Versioned catalog persisted at `<data_dir>/presets/custom-scenarios.json`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct PresetCatalog {
    pub schema_version: u32,
    pub presets: Vec<CustomPreset>,
}

impl Default for PresetCatalog {
    fn default() -> Self {
        Self {
            schema_version: SCHEMA_VERSION,
            presets: Vec::new(),
        }
    }
}

/// Atomic file store for `<data_dir>/presets/custom-scenarios.json`.
#[derive(Debug, Clone)]
pub struct PresetStore {
    catalog_path: PathBuf,
}

impl PresetStore {
    /// Opens a store handle rooted at `root_dir` (`<root_dir>/presets/custom-scenarios.json`).
    /// Does not create directories until a write occurs.
    pub fn open(root_dir: impl AsRef<Path>) -> Self {
        let catalog_path = root_dir
            .as_ref()
            .join("presets")
            .join("custom-scenarios.json");
        Self { catalog_path }
    }

    pub fn catalog_path(&self) -> &Path {
        &self.catalog_path
    }

    /// Loads the full `PresetCatalog`, returning an empty Schema v1 catalog if the file does not exist.
    pub fn load_catalog(&self) -> Result<PresetCatalog, PresetError> {
        if !self.catalog_path.exists() {
            return Ok(PresetCatalog::default());
        }
        let bytes = fs::read(&self.catalog_path)?;
        let catalog: PresetCatalog = serde_json::from_slice(&bytes)?;
        if catalog.schema_version > SCHEMA_VERSION {
            return Err(PresetError::UnsupportedSchema {
                found: catalog.schema_version,
            });
        }
        Ok(catalog)
    }

    fn save_catalog(&self, catalog: &PresetCatalog) -> Result<PathBuf, PresetError> {
        if let Some(parent) = self.catalog_path.parent() {
            fs::create_dir_all(parent)?;
        }
        let tmp_path = self.catalog_path.with_extension("json.tmp");
        let to_write = PresetCatalog {
            schema_version: SCHEMA_VERSION,
            presets: catalog.presets.clone(),
        };
        let bytes = serde_json::to_vec_pretty(&to_write)?;
        fs::write(&tmp_path, bytes)?;
        fs::rename(&tmp_path, &self.catalog_path)?;
        Ok(self.catalog_path.clone())
    }

    /// Lists all saved custom presets. Returns an empty list if the catalog file is absent.
    pub fn list(&self) -> Result<Vec<CustomPreset>, PresetError> {
        Ok(self.load_catalog()?.presets)
    }

    /// Looks up a custom preset by exact ID or name (case-insensitive fallback).
    pub fn get(&self, id_or_name: &str) -> Result<Option<CustomPreset>, PresetError> {
        let query = id_or_name.trim();
        if query.is_empty() {
            return Ok(None);
        }
        let presets = self.list()?;
        let pos = find_preset_index(&presets, query);
        Ok(pos.map(|idx| presets.into_iter().nth(idx).expect("valid index")))
    }

    /// Validates, normalizes, and atomically inserts or updates a custom preset.
    ///
    /// If `preset.id` is empty, a unique URL-safe slug ID is generated from `preset.name`.
    /// Rejects duplicate names across distinct preset IDs.
    pub fn upsert(&self, preset: CustomPreset) -> Result<CustomPreset, PresetError> {
        let mut clean = preset.normalized()?;
        let mut catalog = self.load_catalog()?;
        let now = utc_now_rfc3339();

        let existing_idx = if clean.id.is_empty() {
            None
        } else {
            catalog
                .presets
                .iter()
                .position(|p| p.id.eq_ignore_ascii_case(&clean.id))
        };

        if let Some(idx) = existing_idx {
            // Preserve canonical ID casing and original creation timestamp.
            clean.id = catalog.presets[idx].id.clone();
            if catalog
                .presets
                .iter()
                .enumerate()
                .any(|(i, p)| i != idx && p.name.eq_ignore_ascii_case(&clean.name))
            {
                return Err(PresetError::DuplicateName(clean.name));
            }
            if !catalog.presets[idx].created_at_utc.is_empty() {
                clean.created_at_utc = catalog.presets[idx].created_at_utc.clone();
            } else if clean.created_at_utc.is_empty() {
                clean.created_at_utc = now.clone();
            }
            clean.updated_at_utc = now;
            catalog.presets[idx] = clean.clone();
        } else {
            if catalog
                .presets
                .iter()
                .any(|p| p.name.eq_ignore_ascii_case(&clean.name))
            {
                return Err(PresetError::DuplicateName(clean.name));
            }
            if clean.id.is_empty() {
                clean.id = generate_unique_slug(&clean.name, &catalog.presets);
            } else {
                clean.id = sanitize_preset_id(&clean.id);
                if clean.id.is_empty() {
                    clean.id = generate_unique_slug(&clean.name, &catalog.presets);
                }
            }
            if clean.created_at_utc.is_empty() {
                clean.created_at_utc = now.clone();
            }
            clean.updated_at_utc = now;
            catalog.presets.push(clean.clone());
        }

        self.save_catalog(&catalog)?;
        Ok(clean)
    }

    /// Deletes a custom preset matching `id_or_name`. Returns `true` if a preset was removed.
    pub fn delete(&self, id_or_name: &str) -> Result<bool, PresetError> {
        let query = id_or_name.trim();
        if query.is_empty() {
            return Ok(false);
        }
        let mut catalog = self.load_catalog()?;
        let Some(idx) = find_preset_index(&catalog.presets, query) else {
            return Ok(false);
        };
        catalog.presets.remove(idx);
        self.save_catalog(&catalog)?;
        Ok(true)
    }

    /// Clones a built-in scenario profile into a new persisted `CustomPreset` under `new_name`.
    pub fn clone_from_scenario(
        &self,
        scenario_id: ScenarioId,
        new_name: impl Into<String>,
    ) -> Result<CustomPreset, PresetError> {
        let profile = find_scenario(scenario_id)
            .ok_or_else(|| PresetError::ScenarioNotFound(scenario_id.as_str().to_string()))?;
        let preset = CustomPreset {
            id: String::new(),
            name: new_name.into(),
            description: profile.description,
            workloads: profile.workloads,
            default_iterations: profile.default_iterations,
            cooldown_ms: profile.cooldown_ms,
            soak_duration_secs: None,
            created_at_utc: String::new(),
            updated_at_utc: String::new(),
        };
        self.upsert(preset)
    }
}

fn find_preset_index(presets: &[CustomPreset], query: &str) -> Option<usize> {
    presets
        .iter()
        .position(|p| p.id == query)
        .or_else(|| {
            presets
                .iter()
                .position(|p| p.id.eq_ignore_ascii_case(query))
        })
        .or_else(|| presets.iter().position(|p| p.name == query))
        .or_else(|| {
            presets
                .iter()
                .position(|p| p.name.eq_ignore_ascii_case(query))
        })
}

fn sanitize_preset_id(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut prev_dash = false;
    for ch in raw.trim().chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch.to_ascii_lowercase());
            prev_dash = false;
        } else if !out.is_empty() && !prev_dash {
            out.push('-');
            prev_dash = true;
        }
    }
    while out.ends_with('-') {
        out.pop();
    }
    out
}

fn generate_unique_slug(name: &str, existing: &[CustomPreset]) -> String {
    let base = {
        let slug = sanitize_preset_id(name);
        if slug.is_empty() {
            format!("preset-{:08x}", fnv1a_32(name.as_bytes()))
        } else {
            slug
        }
    };
    if !existing.iter().any(|p| p.id.eq_ignore_ascii_case(&base)) {
        return base;
    }
    for suffix in 2..=10_000 {
        let candidate = format!("{base}-{suffix}");
        if !existing
            .iter()
            .any(|p| p.id.eq_ignore_ascii_case(&candidate))
        {
            return candidate;
        }
    }
    format!("{base}-{:08x}", fnv1a_32(utc_now_rfc3339().as_bytes()))
}

fn fnv1a_32(bytes: &[u8]) -> u32 {
    let mut hash: u32 = 0x811c_9dc5;
    for &b in bytes {
        hash ^= u32::from(b);
        hash = hash.wrapping_mul(0x0100_0193);
    }
    hash
}

fn utc_now_rfc3339() -> String {
    OffsetDateTime::now_utc()
        .format(&Rfc3339)
        .unwrap_or_else(|_| "1970-01-01T00:00:00Z".into())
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
    fn missing_catalog_returns_empty_list_without_creating_files() {
        let dir = unique_temp_dir("caliper-preset-empty");
        let _ = fs::remove_dir_all(&dir);
        let store = PresetStore::open(&dir);
        assert!(store.list().unwrap().is_empty());
        assert!(store.get("anything").unwrap().is_none());
        assert!(!store.catalog_path().exists());
    }

    #[test]
    fn upsert_normalizes_weights_deduplicates_workloads_and_persists_atomically() {
        let dir = unique_temp_dir("caliper-preset-crud");
        let _ = fs::remove_dir_all(&dir);
        let store = PresetStore::open(&dir);

        let draft = CustomPreset {
            id: String::new(),
            name: "  CPU + Memory Tuning  ".into(),
            description: "  Fast daily PBO/EXPO check  ".into(),
            workloads: vec![
                ScenarioWorkloadWeight {
                    workload_id: " cpu.fp64_gemm_mt.v2 ".into(),
                    weight: 3.0,
                },
                ScenarioWorkloadWeight {
                    workload_id: "cpu.fp64_gemm_mt.v2".into(),
                    weight: 99.0, // duplicate should be dropped
                },
                ScenarioWorkloadWeight {
                    workload_id: "mem.stream_triad.v1".into(),
                    weight: 2.0,
                },
            ],
            default_iterations: 4,
            cooldown_ms: 250,
            soak_duration_secs: Some(60),
            created_at_utc: String::new(),
            updated_at_utc: String::new(),
        };

        let saved = store.upsert(draft).expect("upsert");
        assert_eq!(
            sanitize_preset_id("CPU+Mem Quick Check"),
            "cpu-mem-quick-check"
        );
        assert_eq!(saved.id, "cpu-memory-tuning");
        assert_eq!(saved.name, "CPU + Memory Tuning");
        assert_eq!(saved.description, "Fast daily PBO/EXPO check");
        assert_eq!(saved.workloads.len(), 2);
        assert_eq!(saved.workloads[0].workload_id, "cpu.fp64_gemm_mt.v2");
        assert!((saved.workloads[0].weight - 0.6).abs() < 1e-12);
        assert_eq!(saved.workloads[1].workload_id, "mem.stream_triad.v1");
        assert!((saved.workloads[1].weight - 0.4).abs() < 1e-12);
        let sum: f64 = saved.workloads.iter().map(|w| w.weight).sum();
        assert!((sum - 1.0).abs() < 1e-12);
        assert!(!saved.created_at_utc.is_empty());
        assert!(!saved.updated_at_utc.is_empty());
        assert!(store.catalog_path().exists());
        assert!(!store.catalog_path().with_extension("json.tmp").exists());

        // Lookup by ID and by case-insensitive name.
        assert_eq!(store.get("cpu-memory-tuning").unwrap(), Some(saved.clone()));
        assert_eq!(
            store.get("cpu + memory tuning").unwrap(),
            Some(saved.clone())
        );

        // Update existing preset by ID preserves created_at_utc.
        let mut updated_draft = saved.clone();
        updated_draft.description = "Updated note".into();
        updated_draft.workloads = vec![ScenarioWorkloadWeight {
            workload_id: "cpu.scalar_boost.v1".into(),
            weight: 5.0,
        }];
        let updated = store.upsert(updated_draft).expect("update");
        assert_eq!(updated.id, saved.id);
        assert_eq!(updated.created_at_utc, saved.created_at_utc);
        assert_eq!(updated.description, "Updated note");
        assert_eq!(updated.workloads.len(), 1);
        assert!((updated.workloads[0].weight - 1.0).abs() < 1e-12);

        // Delete by name.
        assert!(store.delete("CPU + Memory Tuning").unwrap());
        assert!(!store.delete("CPU + Memory Tuning").unwrap());
        assert!(store.list().unwrap().is_empty());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn rejects_invalid_presets_and_duplicate_names() {
        let dir = unique_temp_dir("caliper-preset-invalid");
        let _ = fs::remove_dir_all(&dir);
        let store = PresetStore::open(&dir);

        // Empty name
        let empty_name = CustomPreset::new(
            "   ",
            "",
            vec![ScenarioWorkloadWeight {
                workload_id: "cpu.scalar_boost.v1".into(),
                weight: 1.0,
            }],
        );
        assert!(matches!(
            store.upsert(empty_name),
            Err(PresetError::InvalidPreset(_))
        ));

        // Empty workloads
        let empty_wl = CustomPreset::new("Valid", "", vec![]);
        assert!(matches!(
            store.upsert(empty_wl),
            Err(PresetError::InvalidPreset(_))
        ));

        // Non-positive weight
        let bad_weight = CustomPreset::new(
            "Bad Weight",
            "",
            vec![ScenarioWorkloadWeight {
                workload_id: "cpu.scalar_boost.v1".into(),
                weight: 0.0,
            }],
        );
        assert!(matches!(
            store.upsert(bad_weight),
            Err(PresetError::InvalidPreset(_))
        ));

        // NaN weight
        let nan_weight = CustomPreset::new(
            "NaN Weight",
            "",
            vec![ScenarioWorkloadWeight {
                workload_id: "cpu.scalar_boost.v1".into(),
                weight: f64::NAN,
            }],
        );
        assert!(matches!(
            store.upsert(nan_weight),
            Err(PresetError::InvalidPreset(_))
        ));

        // Zero soak duration
        let mut zero_soak = CustomPreset::new(
            "Zero Soak",
            "",
            vec![ScenarioWorkloadWeight {
                workload_id: "cpu.thermal_soak.v1".into(),
                weight: 1.0,
            }],
        );
        zero_soak.soak_duration_secs = Some(0);
        assert!(matches!(
            store.upsert(zero_soak),
            Err(PresetError::InvalidPreset(_))
        ));

        // Duplicate name across different IDs
        let first = CustomPreset::new(
            "Daily OC",
            "",
            vec![ScenarioWorkloadWeight {
                workload_id: "cpu.scalar_boost.v1".into(),
                weight: 1.0,
            }],
        );
        store.upsert(first).expect("first insert");

        let dup = CustomPreset::new(
            "daily oc",
            "",
            vec![ScenarioWorkloadWeight {
                workload_id: "mem.stream_triad.v1".into(),
                weight: 1.0,
            }],
        );
        assert!(matches!(
            store.upsert(dup),
            Err(PresetError::DuplicateName(_))
        ));

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn clones_from_builtin_scenario_and_rejects_custom_scenario_id() {
        let dir = unique_temp_dir("caliper-preset-clone");
        let _ = fs::remove_dir_all(&dir);
        let store = PresetStore::open(&dir);

        let cloned = store
            .clone_from_scenario(ScenarioId::OverclockTuning, "我的日常超频")
            .expect("clone overclock_tuning");
        assert!(cloned.id.starts_with("preset-"));
        assert_eq!(cloned.name, "我的日常超频");
        let expected = find_scenario(ScenarioId::OverclockTuning).unwrap();
        assert_eq!(cloned.workloads.len(), expected.workloads.len());
        assert_eq!(cloned.default_iterations, expected.default_iterations);
        assert_eq!(cloned.cooldown_ms, expected.cooldown_ms);
        let weight_sum: f64 = cloned.workloads.iter().map(|w| w.weight).sum();
        assert!((weight_sum - 1.0).abs() < 1e-12);

        assert!(matches!(
            store.clone_from_scenario(ScenarioId::Custom, "Invalid Clone"),
            Err(PresetError::ScenarioNotFound(_))
        ));

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn rejects_unsupported_future_catalog_schema_version() {
        let dir = unique_temp_dir("caliper-preset-schema");
        let _ = fs::remove_dir_all(&dir);
        let store = PresetStore::open(&dir);
        fs::create_dir_all(store.catalog_path().parent().unwrap()).unwrap();
        fs::write(
            store.catalog_path(),
            r#"{"schema_version":99,"presets":[]}"#,
        )
        .unwrap();

        assert!(matches!(
            store.list(),
            Err(PresetError::UnsupportedSchema { found: 99 })
        ));

        let _ = fs::remove_dir_all(&dir);
    }
}
