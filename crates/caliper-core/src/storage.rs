use crate::model::{BenchmarkBatch, SCHEMA_VERSION, TelemetrySample};
use std::fs;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use thiserror::Error;

#[derive(Debug, Error)]
pub enum StorageError {
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
    #[error("JSON serialization error: {0}")]
    Json(#[from] serde_json::Error),
    #[error("unsupported batch schema version {found} (max supported: {SCHEMA_VERSION})")]
    UnsupportedSchema { found: u32 },
}

/// Returns the default Caliper data directory (`%LOCALAPPDATA%\dev.caliper.bench` on Windows).
pub fn default_data_dir() -> PathBuf {
    if let Ok(local_app_data) = std::env::var("LOCALAPPDATA") {
        return PathBuf::from(local_app_data).join("dev.caliper.bench");
    }
    std::env::temp_dir().join("dev.caliper.bench")
}

#[derive(Debug, Clone)]
pub struct BatchStore {
    batches_dir: PathBuf,
}

impl BatchStore {
    pub fn open(root_dir: impl AsRef<Path>) -> Result<Self, StorageError> {
        let batches_dir = root_dir.as_ref().join("batches");
        fs::create_dir_all(&batches_dir)?;
        Ok(Self { batches_dir })
    }

    pub fn batches_dir(&self) -> &Path {
        &self.batches_dir
    }

    /// Atomically persists a batch JSON file via a temporary file + rename.
    pub fn save(&self, batch: &BenchmarkBatch) -> Result<PathBuf, StorageError> {
        let file_name = format!("{}.json", sanitize_id(&batch.id));
        let final_path = self.batches_dir.join(file_name);
        let tmp_path = self
            .batches_dir
            .join(format!("{}.tmp", sanitize_id(&batch.id)));
        let bytes = serde_json::to_vec_pretty(batch)?;
        fs::write(&tmp_path, bytes)?;
        fs::rename(&tmp_path, &final_path)?;
        Ok(final_path)
    }

    /// Loads all persisted batches ordered by batch ID ascending (chronological).
    pub fn load_all(&self) -> Result<Vec<BenchmarkBatch>, StorageError> {
        let mut out = Vec::new();
        for entry in fs::read_dir(&self.batches_dir)? {
            let entry = entry?;
            let path = entry.path();
            if path.extension().and_then(|s| s.to_str()) != Some("json") {
                continue;
            }
            let bytes = fs::read(&path)?;
            let batch: BenchmarkBatch = serde_json::from_slice(&bytes)?;
            if batch.schema_version > SCHEMA_VERSION {
                return Err(StorageError::UnsupportedSchema {
                    found: batch.schema_version,
                });
            }
            out.push(batch);
        }
        out.sort_by(|a, b| a.id.cmp(&b.id));
        Ok(out)
    }

    pub fn load_by_id(&self, id: &str) -> Result<Option<BenchmarkBatch>, StorageError> {
        let all = self.load_all()?;
        Ok(all.into_iter().find(|b| b.id == id || b.id.ends_with(id)))
    }

    /// Returns the `<batch_id>.tel.jsonl` path for a given batch ID.
    pub fn telemetry_path(&self, batch_id: &str) -> PathBuf {
        self.batches_dir
            .join(format!("{}.tel.jsonl", sanitize_id(batch_id)))
    }

    /// Atomically persists time-series telemetry samples as `<batch_id>.tel.jsonl`.
    pub fn save_telemetry_stream(
        &self,
        batch_id: &str,
        samples: &[TelemetrySample],
    ) -> Result<PathBuf, StorageError> {
        let safe_id = sanitize_id(batch_id);
        let final_path = self.batches_dir.join(format!("{safe_id}.tel.jsonl"));
        let tmp_path = self.batches_dir.join(format!("{safe_id}.tel.jsonl.tmp"));
        let mut buf = String::with_capacity(samples.len().saturating_mul(160));
        for sample in samples {
            let line = serde_json::to_string(sample)?;
            buf.push_str(&line);
            buf.push('\n');
        }
        fs::write(&tmp_path, buf.as_bytes())?;
        fs::rename(&tmp_path, &final_path)?;
        Ok(final_path)
    }

    /// Loads time-series telemetry samples from `<batch_id>.tel.jsonl`.
    /// Returns an empty vector if no telemetry sidecar exists for `batch_id`.
    pub fn load_telemetry_stream(
        &self,
        batch_id: &str,
    ) -> Result<Vec<TelemetrySample>, StorageError> {
        let path = self.telemetry_path(batch_id);
        if !path.exists() {
            return Ok(Vec::new());
        }
        let file = fs::File::open(&path)?;
        let reader = BufReader::new(file);
        let mut out = Vec::new();
        for line in reader.lines() {
            let line = line?;
            let trimmed = line.trim();
            if trimmed.is_empty() {
                continue;
            }
            let sample: TelemetrySample = serde_json::from_str(trimmed)?;
            out.push(sample);
        }
        Ok(out)
    }
}

fn sanitize_id(id: &str) -> String {
    id.chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '-' | '_') {
                c
            } else {
                '_'
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{HardwareFingerprint, ScenarioId};

    #[test]
    fn round_trips_batch_atomically() {
        let dir = std::env::temp_dir().join(format!("caliper-store-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let store = BatchStore::open(&dir).unwrap();
        let batch = BenchmarkBatch {
            schema_version: SCHEMA_VERSION,
            id: "20261214-160000-test01".into(),
            label: "BIOS 1402 Baseline".into(),
            tags: vec!["bios:1402".into()],
            notes: "Stock settings".into(),
            scenario_id: ScenarioId::OverclockTuning,
            created_at_utc: "2026-12-14T08:00:00Z".into(),
            app_version: "0.1.0".into(),
            hardware: HardwareFingerprint::default(),
            results: vec![],
            composite_score: Some(1000.0),
            warnings: vec![],
        };
        store.save(&batch).unwrap();
        let loaded = store.load_all().unwrap();
        assert_eq!(loaded.len(), 1);
        assert_eq!(loaded[0], batch);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn round_trips_telemetry_stream_jsonl_atomically() {
        let dir =
            std::env::temp_dir().join(format!("caliper-tel-store-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let store = BatchStore::open(&dir).unwrap();
        let batch_id = "20261214-160500-tel01";

        // Missing sidecar returns empty Vec without error.
        assert!(store.load_telemetry_stream(batch_id).unwrap().is_empty());

        let samples = vec![
            TelemetrySample {
                timestamp_utc: "2026-12-14T08:05:00.500Z".into(),
                elapsed_ms: 500,
                workload_id: Some("cpu.fp64_gemm_mt.v2".into()),
                cpu_util_pct: Some(98.5),
                cpu_clock_mhz: Some(5050.0),
                cpu_effective_clock_mhz: None,
                cpu_temp_c: None,
                cpu_power_w: Some(165.2),
                mem_used_gib: Some(14.8),
                per_core_util_pct: vec![99.0, 98.0],
                per_core_clock_mhz: vec![5060.0, 5040.0],
                ..Default::default()
            },
            TelemetrySample {
                timestamp_utc: "2026-12-14T08:05:01.000Z".into(),
                elapsed_ms: 1000,
                workload_id: Some("cpu.fp64_gemm_mt.v2".into()),
                cpu_util_pct: Some(99.2),
                cpu_clock_mhz: Some(5075.0),
                mem_used_gib: Some(14.9),
                ..Default::default()
            },
        ];

        let saved_path = store.save_telemetry_stream(batch_id, &samples).unwrap();
        assert!(saved_path.ends_with("20261214-160500-tel01.tel.jsonl"));
        assert!(saved_path.exists());

        let raw = fs::read_to_string(&saved_path).unwrap();
        assert_eq!(raw.lines().count(), 2);

        let loaded = store.load_telemetry_stream(batch_id).unwrap();
        assert_eq!(loaded, samples);

        let _ = fs::remove_dir_all(&dir);
    }
}
