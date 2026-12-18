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

    /// Returns the `<batch_id>.json` path for a given batch ID.
    pub fn batch_path(&self, batch_id: &str) -> PathBuf {
        self.batches_dir
            .join(format!("{}.json", sanitize_id(batch_id)))
    }

    /// Atomically persists a batch JSON file via a temporary file + rename.
    pub fn save(&self, batch: &BenchmarkBatch) -> Result<PathBuf, StorageError> {
        let final_path = self.batch_path(&batch.id);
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
        if id.is_empty() {
            return Ok(None);
        }
        let all = self.load_all()?;
        if let Some(pos) = all.iter().position(|b| b.id == id) {
            return Ok(Some(all.into_iter().nth(pos).expect("valid index")));
        }
        Ok(all.into_iter().find(|b| b.id.ends_with(id)))
    }

    /// Updates only a batch's editable metadata (`label`, `tags`, `notes`) and writes it back
    /// atomically without touching results, hardware fingerprint, or telemetry fields.
    pub fn update_metadata(
        &self,
        id: &str,
        label: String,
        tags: Vec<String>,
        notes: String,
    ) -> Result<Option<BenchmarkBatch>, StorageError> {
        let Some(mut batch) = self.load_by_id(id)? else {
            return Ok(None);
        };
        batch.label = label;
        batch.tags = tags;
        batch.notes = notes;
        self.save(&batch)?;
        Ok(Some(batch))
    }

    /// Deletes `<batch_id>.json` and synchronously removes any companion `<batch_id>.tel.jsonl`.
    pub fn delete(&self, id: &str) -> Result<bool, StorageError> {
        if id.is_empty() {
            return Ok(false);
        }
        let resolved_id = if self.batch_path(id).exists() {
            id.to_string()
        } else if let Some(found) = self.load_by_id(id)? {
            found.id
        } else {
            return Ok(false);
        };

        let json_path = self.batch_path(&resolved_id);
        match fs::remove_file(&json_path) {
            Ok(()) => {}
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(false),
            Err(err) => return Err(StorageError::Io(err)),
        }

        let tel_path = self.telemetry_path(&resolved_id);
        match fs::remove_file(&tel_path) {
            Ok(()) => {}
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
            Err(err) => return Err(StorageError::Io(err)),
        }
        Ok(true)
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
            baseline_version: None,
            preset_id: None,
            preset_name: None,
            run_profile: None,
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

    #[test]
    fn updates_batch_metadata_atomically_preserving_results_and_telemetry() {
        use crate::model::{
            MetricUnit, ScoreDirection, Subsystem, TelemetrySummary, VerificationStatus,
            WorkloadResult,
        };
        use crate::stats::compute_sample_stats;
        use std::collections::BTreeMap;

        let dir =
            std::env::temp_dir().join(format!("caliper-meta-update-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let store = BatchStore::open(&dir).unwrap();

        let original = BenchmarkBatch {
            schema_version: SCHEMA_VERSION,
            id: "20261215-100000-meta01".into(),
            label: "Initial Baseline".into(),
            tags: vec!["bios:1402".into()],
            notes: "Original note".into(),
            scenario_id: ScenarioId::OverclockTuning,
            created_at_utc: "2026-12-15T02:00:00Z".into(),
            app_version: "0.1.0".into(),
            hardware: HardwareFingerprint {
                cpu_model: "AMD Ryzen 9 9950X".into(),
                bios_version: "1402".into(),
                memory_configured_mt_s: Some(6000),
                ..Default::default()
            },
            results: vec![WorkloadResult {
                workload_id: "cpu.fp64_gemm_mt.v2".into(),
                display_name: "CPU FP64 GEMM".into(),
                subsystem: Subsystem::Cpu,
                unit: MetricUnit::Gflops,
                direction: ScoreDirection::HigherIsBetter,
                samples: vec![210.0, 211.0, 209.0],
                summary: compute_sample_stats(&[210.0, 211.0, 209.0]),
                normalized_score: 1750.0,
                duration_ms: 1450,
                verification: VerificationStatus::Passed {
                    checksum: "deadbeef".into(),
                },
                started_at_utc: Some("2026-12-15T01:59:58Z".into()),
                ended_at_utc: Some("2026-12-15T02:00:00Z".into()),
                telemetry: Some(TelemetrySummary {
                    avg_cpu_temp_c: Some(78.5),
                    peak_cpu_temp_c: Some(82.0),
                    avg_cpu_power_w: Some(185.0),
                    source: Some("windows_pdh_nvml+argus_hist".into()),
                    ..Default::default()
                }),
                series_points: vec![],
                attributes: BTreeMap::from([("simd_isa".into(), "avx512f".into())]),
                extra_metrics: BTreeMap::from([("residual_rel_err".into(), 1e-12)]),
            }],
            composite_score: Some(1750.0),
            warnings: vec!["minor warning".into()],
            baseline_version: None,
            preset_id: None,
            preset_name: None,
            run_profile: None,
        };
        store.save(&original).unwrap();

        let updated = store
            .update_metadata(
                &original.id,
                "BIOS 1402 | EXPO 6000 + CO -15".into(),
                vec!["bios:1402".into(), "pbo:co-15".into()],
                "Switched to PTM7950".into(),
            )
            .unwrap()
            .expect("batch should exist");

        assert_eq!(updated.label, "BIOS 1402 | EXPO 6000 + CO -15");
        assert_eq!(updated.tags, vec!["bios:1402", "pbo:co-15"]);
        assert_eq!(updated.notes, "Switched to PTM7950");
        assert_eq!(updated.results, original.results);
        assert_eq!(updated.hardware, original.hardware);
        assert_eq!(updated.composite_score, original.composite_score);
        assert_eq!(updated.warnings, original.warnings);

        let reloaded = store.load_by_id(&original.id).unwrap().unwrap();
        assert_eq!(reloaded, updated);
        assert!(
            !store
                .batches_dir()
                .join(format!("{}.tmp", original.id))
                .exists()
        );
        assert!(
            store
                .update_metadata("missing-batch", "x".into(), vec![], String::new())
                .unwrap()
                .is_none()
        );

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn deletes_batch_and_companion_telemetry_stream() {
        let dir = std::env::temp_dir().join(format!("caliper-delete-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let store = BatchStore::open(&dir).unwrap();

        let b1 = BenchmarkBatch {
            schema_version: SCHEMA_VERSION,
            id: "20261215-101000-del01".into(),
            label: "With Telemetry".into(),
            tags: vec![],
            notes: String::new(),
            scenario_id: ScenarioId::Gaming,
            created_at_utc: "2026-12-15T02:10:00Z".into(),
            app_version: "0.1.0".into(),
            hardware: HardwareFingerprint::default(),
            results: vec![],
            composite_score: Some(1100.0),
            warnings: vec![],
            baseline_version: None,
            preset_id: None,
            preset_name: None,
            run_profile: None,
        };
        let b2 = BenchmarkBatch {
            id: "20261215-101100-del02".into(),
            label: "Without Telemetry".into(),
            ..b1.clone()
        };

        let json1 = store.save(&b1).unwrap();
        let tel1 = store
            .save_telemetry_stream(
                &b1.id,
                &[TelemetrySample {
                    timestamp_utc: "2026-12-15T02:10:00Z".into(),
                    elapsed_ms: 0,
                    cpu_temp_c: Some(74.0),
                    ..Default::default()
                }],
            )
            .unwrap();
        let json2 = store.save(&b2).unwrap();

        assert!(json1.exists() && tel1.exists() && json2.exists());
        assert!(store.delete(&b1.id).unwrap());
        assert!(!json1.exists());
        assert!(!tel1.exists());
        assert!(json2.exists());

        // Deleting a second time or empty ID returns false cleanly.
        assert!(!store.delete(&b1.id).unwrap());
        assert!(!store.delete("").unwrap());

        // Deleting a batch without telemetry sidecar succeeds cleanly.
        assert!(store.delete(&b2.id).unwrap());
        assert!(!json2.exists());
        assert!(store.load_all().unwrap().is_empty());

        let _ = fs::remove_dir_all(&dir);
    }
}
