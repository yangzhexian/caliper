//! Pure, UI-independent custom preset form helpers and validation (WP-503).
//!
//! Keeps all 20-workload catalog metadata, weight normalization, validation, and summary
//! formatting strictly inside `caliper-view-logic` with zero GPUI dependencies.

use crate::i18n::{Lang, scenario_title, tr, trf};
use caliper_core::{
    CustomPreset, MetricUnit, ScenarioId, ScenarioWorkloadWeight, ScoreDirection, Subsystem,
    WorkloadBaseline, all_baselines, find_scenario,
};

/// Workload ID for the sustained thermal soak benchmark (enables optional soak duration input).
pub const THERMAL_SOAK_WORKLOAD_ID: &str = "cpu.thermal_soak.v1";

/// Minimum / maximum allowed iterations per workload in a custom preset.
pub const PRESET_MIN_ITERATIONS: usize = 1;
pub const PRESET_MAX_ITERATIONS: usize = 20;
/// Maximum allowed inter-workload cooldown in milliseconds.
pub const PRESET_MAX_COOLDOWN_MS: u64 = 60_000;
/// Maximum allowed thermal soak duration in seconds (24 hours safety cap).
pub const PRESET_MAX_SOAK_SECS: u64 = 86_400;

/// Metadata for an active built-in workload selectable in the custom preset editor.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ActiveWorkloadEntry {
    pub workload_id: &'static str,
    pub subsystem: Subsystem,
    pub unit: MetricUnit,
    pub direction: ScoreDirection,
    pub reference_value: f64,
    pub is_sustained: bool,
}

/// Maps a built-in workload ID to its canonical subsystem.
pub fn infer_workload_subsystem(workload_id: &str) -> Subsystem {
    if workload_id.starts_with("cpu.") {
        Subsystem::Cpu
    } else if workload_id.starts_with("mem.") || workload_id.starts_with("llm.decode_q4_cpu") {
        Subsystem::Memory
    } else if workload_id.starts_with("gpu.") || workload_id.starts_with("llm.decode_q4_gpu") {
        Subsystem::Gpu
    } else if workload_id.starts_with("storage.") {
        Subsystem::Storage
    } else {
        Subsystem::System
    }
}

/// Returns all 20 active built-in workloads (excluding legacy compatibility entries) in canonical
/// registry order for the desktop custom preset editor.
pub fn active_workload_catalog() -> Vec<ActiveWorkloadEntry> {
    all_baselines()
        .iter()
        .filter(|b| !b.is_legacy)
        .map(baseline_to_entry)
        .collect()
}

fn baseline_to_entry(b: &WorkloadBaseline) -> ActiveWorkloadEntry {
    ActiveWorkloadEntry {
        workload_id: b.workload_id,
        subsystem: infer_workload_subsystem(b.workload_id),
        unit: b.unit,
        direction: b.direction,
        reference_value: b.reference_value,
        is_sustained: b.workload_id == THERMAL_SOAK_WORKLOAD_ID,
    }
}

/// Returns the 4 hardware subsystems displayed as grouped sections in the preset editor.
pub fn preset_editor_subsystems() -> [Subsystem; 4] {
    [
        Subsystem::Cpu,
        Subsystem::Memory,
        Subsystem::Gpu,
        Subsystem::Storage,
    ]
}

/// Returns `true` when the selected workload list includes `cpu.thermal_soak.v1`.
pub fn preset_contains_thermal_soak(workloads: &[ScenarioWorkloadWeight]) -> bool {
    workloads
        .iter()
        .any(|w| w.workload_id.trim() == THERMAL_SOAK_WORKLOAD_ID)
}

/// Converts raw positive weights into normalized percentage shares (`0.0..=100.0`).
///
/// Invalid/non-positive entries are treated as `0.0`. If the sum of valid weights is `0.0`
/// and `workloads` is non-empty, equal shares are returned so UI previews never show `NaN`.
pub fn compute_normalized_weight_shares(
    workloads: &[ScenarioWorkloadWeight],
) -> Vec<(String, f64)> {
    if workloads.is_empty() {
        return Vec::new();
    }
    let valid_sum: f64 = workloads
        .iter()
        .filter(|w| w.weight.is_finite() && w.weight > 0.0)
        .map(|w| w.weight)
        .sum();
    if valid_sum <= 0.0 || !valid_sum.is_finite() {
        let equal = 100.0 / workloads.len() as f64;
        return workloads
            .iter()
            .map(|w| (w.workload_id.clone(), equal))
            .collect();
    }
    workloads
        .iter()
        .map(|w| {
            let pct = if w.weight.is_finite() && w.weight > 0.0 {
                (w.weight / valid_sum) * 100.0
            } else {
                0.0
            };
            (w.workload_id.clone(), pct)
        })
        .collect()
}

/// Looks up the normalized percentage share (`0.0..=100.0`) for a single workload ID.
pub fn normalized_weight_percent_for(
    workloads: &[ScenarioWorkloadWeight],
    workload_id: &str,
) -> Option<f64> {
    compute_normalized_weight_shares(workloads)
        .into_iter()
        .find(|(id, _)| id == workload_id)
        .map(|(_, pct)| pct)
}

/// Converts normalized `0..=1` weights from a saved preset or built-in scenario into clean,
/// human-editable positive share points (e.g. `0.25 -> 25`, `0.20 -> 20`).
pub fn weights_to_editable_points(
    workloads: &[ScenarioWorkloadWeight],
) -> Vec<ScenarioWorkloadWeight> {
    if workloads.is_empty() {
        return Vec::new();
    }
    let sum: f64 = workloads
        .iter()
        .filter(|w| w.weight.is_finite() && w.weight > 0.0)
        .map(|w| w.weight)
        .sum();
    if sum <= 0.0 || !sum.is_finite() {
        return workloads
            .iter()
            .map(|w| ScenarioWorkloadWeight {
                workload_id: w.workload_id.clone(),
                weight: 10.0,
            })
            .collect();
    }
    workloads
        .iter()
        .map(|w| {
            let pct = ((w.weight / sum) * 100.0).round().clamp(1.0, 100.0);
            ScenarioWorkloadWeight {
                workload_id: w.workload_id.clone(),
                weight: pct,
            }
        })
        .collect()
}

/// Resets all selected workload weights to equal share points (`10.0` each).
pub fn equalize_preset_weights(workloads: &mut [ScenarioWorkloadWeight]) {
    for item in workloads {
        item.weight = 10.0;
    }
}

/// Steps an editable workload weight up or down cleanly (`1..=100`, step 5 above 5 and step 1 below).
pub fn step_editable_weight(current: f64, increase: bool) -> f64 {
    let cur = if current.is_finite() {
        current.round().clamp(1.0, 100.0) as i32
    } else {
        10
    };
    let next = if increase {
        if cur < 5 {
            cur + 1
        } else {
            ((cur / 5) + 1) * 5
        }
    } else if cur <= 5 {
        cur - 1
    } else if cur % 5 == 0 {
        cur - 5
    } else {
        (cur / 5) * 5
    };
    next.clamp(1, 100) as f64
}

/// Generates a unique localized clone name from a built-in scenario (e.g. `"Gaming (Copy)"` /
/// `"游戏性能（副本）"`), appending a counter if a case-insensitive collision exists.
pub fn unique_clone_preset_name(
    scenario_id: ScenarioId,
    existing: &[CustomPreset],
    lang: Lang,
) -> String {
    let base = scenario_title(lang, scenario_id);
    let first = trf(lang, "{0} (Copy)", &[&base]);
    if !existing.iter().any(|p| p.name.eq_ignore_ascii_case(&first)) {
        return first;
    }
    for n in 2..=1000 {
        let candidate = trf(lang, "{0} (Copy {1})", &[&base, &n]);
        if !existing
            .iter()
            .any(|p| p.name.eq_ignore_ascii_case(&candidate))
        {
            return candidate;
        }
    }
    format!("{base} (Copy)")
}

/// Built-in scenario templates offered when creating a new preset, in display order.
pub const PRESET_TEMPLATE_SCENARIOS: [ScenarioId; 5] = [
    ScenarioId::OverclockTuning,
    ScenarioId::Gaming,
    ScenarioId::VideoRendering,
    ScenarioId::ScientificComputing,
    ScenarioId::DeepLearning,
];

/// Returns the built-in template whose workload set exactly matches `preset` (order and weights
/// ignored), so lists can say which template a preset came from without extra persisted fields.
pub fn infer_template_scenario(preset: &CustomPreset) -> Option<ScenarioId> {
    let mut ids: Vec<&str> = preset
        .workloads
        .iter()
        .map(|w| w.workload_id.as_str())
        .collect();
    ids.sort_unstable();
    ids.dedup();
    PRESET_TEMPLATE_SCENARIOS.into_iter().find(|sid| {
        find_scenario(*sid).is_some_and(|profile| {
            let mut tpl: Vec<&str> = profile
                .workloads
                .iter()
                .map(|w| w.workload_id.as_str())
                .collect();
            tpl.sort_unstable();
            tpl.dedup();
            tpl == ids
        })
    })
}

/// Formats a concise one-line subtitle for a preset row on the `Run` page: its description,
/// else the template it matches, else its test count. Never joins fragments with separators.
pub fn format_preset_subtitle(lang: Lang, preset: &CustomPreset) -> String {
    let trimmed = preset.description.trim();
    if !trimmed.is_empty() {
        return trimmed.to_string();
    }
    match infer_template_scenario(preset) {
        Some(sid) => trf(lang, "Based on {0}", &[&scenario_title(lang, sid)]),
        None => trf(lang, "{0} tests", &[&preset.workloads.len()]),
    }
}

/// Raw string inputs from the desktop custom preset editor form.
#[derive(Debug, Clone, PartialEq)]
pub struct PresetFormInput {
    pub editing_id: Option<String>,
    pub name: String,
    pub description: String,
    pub workloads: Vec<ScenarioWorkloadWeight>,
    pub iterations_raw: String,
    pub cooldown_ms_raw: String,
    pub soak_secs_raw: String,
}

/// Structured validation errors for the custom preset editor form.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PresetValidationError {
    EmptyName,
    DuplicateName(String),
    NoWorkloadsSelected,
    InvalidWeight(String),
    InvalidIterations,
    InvalidCooldownMs,
    InvalidSoakSecs,
}

impl PresetValidationError {
    /// Returns a localized user-facing error message.
    pub fn localized_message(&self, lang: Lang) -> String {
        match self {
            Self::EmptyName => tr(lang, "Preset name cannot be empty.").to_string(),
            Self::DuplicateName(name) => trf(lang, "A preset named “{0}” already exists.", &[name]),
            Self::NoWorkloadsSelected => tr(lang, "Select at least one test workload.").to_string(),
            Self::InvalidWeight(wid) => trf(lang, "Weight for {0} must be greater than 0.", &[wid]),
            Self::InvalidIterations => tr(lang, "Iterations must be between 1 and 20.").to_string(),
            Self::InvalidCooldownMs => {
                tr(lang, "Cooldown must be between 0 and 60000 ms.").to_string()
            }
            Self::InvalidSoakSecs => {
                tr(lang, "Soak duration must be between 1 and 86400 seconds.").to_string()
            }
        }
    }
}

/// Validates desktop form inputs against `existing` presets and constructs a normalized
/// [`CustomPreset`] ready for [`caliper_core::PresetStore::upsert`].
pub fn validate_and_build_preset(
    input: &PresetFormInput,
    existing: &[CustomPreset],
) -> Result<CustomPreset, PresetValidationError> {
    let name = input.name.trim().to_string();
    if name.is_empty() {
        return Err(PresetValidationError::EmptyName);
    }

    let dup = existing.iter().any(|p| {
        let same_record = input
            .editing_id
            .as_deref()
            .is_some_and(|eid| p.id.eq_ignore_ascii_case(eid));
        !same_record && p.name.eq_ignore_ascii_case(&name)
    });
    if dup {
        return Err(PresetValidationError::DuplicateName(name));
    }

    if input.workloads.is_empty() {
        return Err(PresetValidationError::NoWorkloadsSelected);
    }
    for item in &input.workloads {
        if !item.weight.is_finite() || item.weight <= 0.0 {
            return Err(PresetValidationError::InvalidWeight(
                item.workload_id.clone(),
            ));
        }
    }

    let iterations = input
        .iterations_raw
        .trim()
        .parse::<usize>()
        .ok()
        .filter(|v| (PRESET_MIN_ITERATIONS..=PRESET_MAX_ITERATIONS).contains(v))
        .ok_or(PresetValidationError::InvalidIterations)?;

    let cooldown_ms = input
        .cooldown_ms_raw
        .trim()
        .parse::<u64>()
        .ok()
        .filter(|v| *v <= PRESET_MAX_COOLDOWN_MS)
        .ok_or(PresetValidationError::InvalidCooldownMs)?;

    let soak_duration_secs = if preset_contains_thermal_soak(&input.workloads) {
        let trimmed = input.soak_secs_raw.trim();
        if trimmed.is_empty() {
            None
        } else {
            let secs = trimmed
                .parse::<u64>()
                .ok()
                .filter(|v| (1..=PRESET_MAX_SOAK_SECS).contains(v))
                .ok_or(PresetValidationError::InvalidSoakSecs)?;
            Some(secs)
        }
    } else {
        None
    };

    let draft = CustomPreset {
        id: input.editing_id.clone().unwrap_or_default(),
        name,
        description: input.description.trim().to_string(),
        workloads: input.workloads.clone(),
        default_iterations: iterations,
        cooldown_ms,
        soak_duration_secs,
        created_at_utc: String::new(),
        updated_at_utc: String::new(),
    };

    draft
        .normalized()
        .map_err(|_| PresetValidationError::NoWorkloadsSelected)
}

/// Builds a preset form template pre-populated from a built-in scenario's workloads and weights.
pub fn template_from_builtin_scenario(
    scenario_id: ScenarioId,
) -> Option<(Vec<ScenarioWorkloadWeight>, usize, u64)> {
    let profile = find_scenario(scenario_id)?;
    Some((
        weights_to_editable_points(&profile.workloads),
        profile.default_iterations,
        profile.cooldown_ms,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn active_catalog_lists_all_20_active_workloads_grouped_by_subsystem() {
        let catalog = active_workload_catalog();
        assert_eq!(catalog.len(), 20);
        let cpu = catalog
            .iter()
            .filter(|e| e.subsystem == Subsystem::Cpu)
            .count();
        let mem = catalog
            .iter()
            .filter(|e| e.subsystem == Subsystem::Memory)
            .count();
        let gpu = catalog
            .iter()
            .filter(|e| e.subsystem == Subsystem::Gpu)
            .count();
        let sto = catalog
            .iter()
            .filter(|e| e.subsystem == Subsystem::Storage)
            .count();
        assert_eq!((cpu, mem, gpu, sto), (6, 3, 6, 5));
        assert!(catalog.iter().all(|e| !e.workload_id.ends_with(".v1")
            || (e.workload_id != "cpu.fp64_gemm_mt.v1"
                && e.workload_id != "mem.pointer_chase_latency.v1")));
        assert_eq!(catalog.iter().filter(|e| e.is_sustained).count(), 1);
    }

    #[test]
    fn normalizes_and_steps_weights_cleanly() {
        let mut items = vec![
            ScenarioWorkloadWeight {
                workload_id: "cpu.scalar_boost.v1".into(),
                weight: 30.0,
            },
            ScenarioWorkloadWeight {
                workload_id: "mem.stream_triad.v1".into(),
                weight: 10.0,
            },
        ];
        let shares = compute_normalized_weight_shares(&items);
        assert!((shares[0].1 - 75.0).abs() < 1e-9);
        assert!((shares[1].1 - 25.0).abs() < 1e-9);

        equalize_preset_weights(&mut items);
        let equal_shares = compute_normalized_weight_shares(&items);
        assert!((equal_shares[0].1 - 50.0).abs() < 1e-9);
        assert!((equal_shares[1].1 - 50.0).abs() < 1e-9);

        assert_eq!(step_editable_weight(10.0, true), 15.0);
        assert_eq!(step_editable_weight(10.0, false), 5.0);
        assert_eq!(step_editable_weight(5.0, false), 4.0);
        assert_eq!(step_editable_weight(1.0, false), 1.0);
        assert_eq!(step_editable_weight(100.0, true), 100.0);
        assert_eq!(step_editable_weight(4.0, true), 5.0);
    }

    #[test]
    fn validates_preset_form_and_builds_normalized_preset() {
        let existing = vec![CustomPreset {
            id: "daily-oc".into(),
            name: "Daily OC".into(),
            description: String::new(),
            workloads: vec![ScenarioWorkloadWeight {
                workload_id: "cpu.scalar_boost.v1".into(),
                weight: 1.0,
            }],
            default_iterations: 3,
            cooldown_ms: 500,
            soak_duration_secs: None,
            created_at_utc: String::new(),
            updated_at_utc: String::new(),
        }];

        let valid = PresetFormInput {
            editing_id: None,
            name: "  My Tuning  ".into(),
            description: "  CPU + Soak ".into(),
            workloads: vec![
                ScenarioWorkloadWeight {
                    workload_id: "cpu.fp64_gemm_mt.v2".into(),
                    weight: 3.0,
                },
                ScenarioWorkloadWeight {
                    workload_id: THERMAL_SOAK_WORKLOAD_ID.into(),
                    weight: 1.0,
                },
            ],
            iterations_raw: "4".into(),
            cooldown_ms_raw: "250".into(),
            soak_secs_raw: "180".into(),
        };
        let built = validate_and_build_preset(&valid, &existing).expect("valid preset");
        assert_eq!(built.name, "My Tuning");
        assert_eq!(built.default_iterations, 4);
        assert_eq!(built.cooldown_ms, 250);
        assert_eq!(built.soak_duration_secs, Some(180));
        assert!((built.workloads[0].weight - 0.75).abs() < 1e-9);
        assert!((built.workloads[1].weight - 0.25).abs() < 1e-9);

        // Rejects empty name
        let mut bad = valid.clone();
        bad.name = "   ".into();
        assert_eq!(
            validate_and_build_preset(&bad, &existing),
            Err(PresetValidationError::EmptyName)
        );

        // Rejects duplicate name on create, allows same name when editing same ID
        let mut dup = valid.clone();
        dup.name = "daily oc".into();
        assert_eq!(
            validate_and_build_preset(&dup, &existing),
            Err(PresetValidationError::DuplicateName("daily oc".into()))
        );
        dup.editing_id = Some("daily-oc".into());
        assert!(validate_and_build_preset(&dup, &existing).is_ok());

        // Rejects empty workloads
        let mut no_wl = valid.clone();
        no_wl.workloads.clear();
        assert_eq!(
            validate_and_build_preset(&no_wl, &existing),
            Err(PresetValidationError::NoWorkloadsSelected)
        );

        // Rejects out-of-range iterations, cooldown, soak
        let mut bad_iter = valid.clone();
        bad_iter.iterations_raw = "0".into();
        assert_eq!(
            validate_and_build_preset(&bad_iter, &existing),
            Err(PresetValidationError::InvalidIterations)
        );

        let mut bad_cd = valid.clone();
        bad_cd.cooldown_ms_raw = "99999".into();
        assert_eq!(
            validate_and_build_preset(&bad_cd, &existing),
            Err(PresetValidationError::InvalidCooldownMs)
        );

        let mut bad_soak = valid.clone();
        bad_soak.soak_secs_raw = "0".into();
        assert_eq!(
            validate_and_build_preset(&bad_soak, &existing),
            Err(PresetValidationError::InvalidSoakSecs)
        );

        // Non-soak preset ignores invalid/stale soak text cleanly
        let mut non_soak = valid.clone();
        non_soak
            .workloads
            .retain(|w| w.workload_id != THERMAL_SOAK_WORKLOAD_ID);
        non_soak.soak_secs_raw = "abc".into();
        let built_non_soak = validate_and_build_preset(&non_soak, &existing).expect("ok");
        assert_eq!(built_non_soak.soak_duration_secs, None);
    }

    #[test]
    fn generates_unique_localized_clone_names() {
        let first = unique_clone_preset_name(ScenarioId::Gaming, &[], Lang::En);
        assert_eq!(first, "Gaming (Copy)");
        let first_zh = unique_clone_preset_name(ScenarioId::Gaming, &[], Lang::Zh);
        assert_eq!(first_zh, "游戏性能（副本）");

        let existing = vec![CustomPreset::new("Gaming (Copy)", "", vec![])];
        let second = unique_clone_preset_name(ScenarioId::Gaming, &existing, Lang::En);
        assert_eq!(second, "Gaming (Copy 2)");
    }

    #[test]
    fn builds_template_from_all_five_builtin_scenarios() {
        for sid in [
            ScenarioId::Gaming,
            ScenarioId::VideoRendering,
            ScenarioId::ScientificComputing,
            ScenarioId::DeepLearning,
            ScenarioId::OverclockTuning,
        ] {
            let (weights, iters, cd) = template_from_builtin_scenario(sid).expect("template");
            assert!(!weights.is_empty());
            assert!((1..=20).contains(&iters));
            assert!(cd <= 60_000);
            let sum: f64 = weights.iter().map(|w| w.weight).sum();
            assert!((sum - 100.0).abs() <= 2.0);
        }
        assert!(template_from_builtin_scenario(ScenarioId::Custom).is_none());
    }

    #[test]
    fn infers_templates_and_formats_subtitles_without_separators() {
        for sid in PRESET_TEMPLATE_SCENARIOS {
            let (weights, _, _) = template_from_builtin_scenario(sid).unwrap();
            let mut preset = CustomPreset::new("t", "", weights);
            assert_eq!(infer_template_scenario(&preset), Some(sid));
            let subtitle = format_preset_subtitle(Lang::Zh, &preset);
            assert!(subtitle.contains(scenario_title(Lang::Zh, sid)));
            assert!(!subtitle.contains('\u{00B7}'));
            // Reordering or reweighting keeps the template match.
            preset.workloads.reverse();
            preset.workloads[0].weight = 99.0;
            assert_eq!(infer_template_scenario(&preset), Some(sid));
            // Dropping a workload makes it a free-form custom preset.
            preset.workloads.pop();
            assert_eq!(infer_template_scenario(&preset), None);
            assert!(format_preset_subtitle(Lang::En, &preset).ends_with("tests"));
        }
        let described = CustomPreset::new("d", "  Air cooler vs AIO  ", vec![]);
        assert_eq!(
            format_preset_subtitle(Lang::En, &described),
            "Air cooler vs AIO"
        );
        let blank = CustomPreset::new("b", "", vec![]);
        assert_eq!(infer_template_scenario(&blank), None);
        assert_eq!(format_preset_subtitle(Lang::En, &blank), "0 tests");
    }
}
