//! Run strategy model (WP-504): quick pass, preset default, custom rounds, or time-bounded
//! stress loops. Pure data + policy so CLI, desktop, and workloads share one definition.
//!
//! None of the strategies change any workload kernel or its scoring formula: they only decide
//! how many formal measured iterations each kernel runs, whether cooldown windows are inserted,
//! and (for stress) how many times the whole suite is looped before the deadline.

use serde::{Deserialize, Serialize};

/// Minimum number of custom measured rounds (iterations per test).
pub const MIN_RUN_ROUNDS: u32 = 1;
/// Maximum number of custom measured rounds (iterations per test).
pub const MAX_RUN_ROUNDS: u32 = 50;
/// Minimum stress test duration in minutes.
pub const MIN_STRESS_MINUTES: u64 = 1;
/// Maximum stress test duration in minutes (8 hours).
pub const MAX_STRESS_MINUTES: u64 = 480;

/// How a benchmark run schedules the selected workloads.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(tag = "mode", rename_all = "snake_case")]
pub enum RunStrategy {
    /// One measured iteration per test, no cooldown (fast sanity pass).
    Quick,
    /// The preset's own default iterations and cooldown.
    #[default]
    Standard,
    /// A user-chosen number of measured iterations per test.
    Rounds { rounds: u32 },
    /// Loops the whole suite back-to-back (no cooldown) until `duration_secs` elapses, so heat
    /// soak, sustained power limits, and steady-state clock decay are fully exposed.
    Stress { duration_secs: u64 },
}

impl RunStrategy {
    /// Custom rounds clamped to `MIN_RUN_ROUNDS..=MAX_RUN_ROUNDS`.
    pub fn rounds(rounds: u32) -> Self {
        Self::Rounds {
            rounds: rounds.clamp(MIN_RUN_ROUNDS, MAX_RUN_ROUNDS),
        }
    }

    /// Stress loop clamped to `MIN_STRESS_MINUTES..=MAX_STRESS_MINUTES` minutes.
    pub fn stress_minutes(minutes: u64) -> Self {
        Self::Stress {
            duration_secs: minutes.clamp(MIN_STRESS_MINUTES, MAX_STRESS_MINUTES) * 60,
        }
    }

    /// Stable machine identifier persisted in `RunProfile.mode`.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Quick => "quick",
            Self::Standard => "standard",
            Self::Rounds { .. } => "rounds",
            Self::Stress { .. } => "stress",
        }
    }

    /// Measured iterations per test for this strategy given the preset's default.
    pub fn iterations(self, preset_default: usize) -> usize {
        match self {
            Self::Quick | Self::Stress { .. } => 1,
            Self::Standard => preset_default.max(1),
            Self::Rounds { rounds } => rounds.clamp(MIN_RUN_ROUNDS, MAX_RUN_ROUNDS) as usize,
        }
    }

    /// Cooldown between tests. Quick and stress runs keep the load continuous.
    pub fn cooldown_ms(self, preset_default: u64) -> u64 {
        match self {
            Self::Quick | Self::Stress { .. } => 0,
            Self::Standard | Self::Rounds { .. } => preset_default,
        }
    }

    pub fn is_quick(self) -> bool {
        matches!(self, Self::Quick)
    }

    /// Target duration in seconds for time-bounded stress runs.
    pub fn stress_duration_secs(self) -> Option<u64> {
        match self {
            Self::Stress { duration_secs } => Some(duration_secs.max(1)),
            _ => None,
        }
    }

    pub fn is_stress(self) -> bool {
        matches!(self, Self::Stress { .. })
    }
}

/// Persisted execution metadata describing how a batch was scheduled (additive v1 field).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct RunProfile {
    /// `quick` / `standard` / `rounds` / `stress`.
    pub mode: String,
    /// Measured iterations per test within one suite pass.
    pub iterations: u32,
    /// Number of suite passes that ran (always `1` except for stress loops).
    pub passes: u32,
    /// Requested stress duration in seconds.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub target_duration_secs: Option<u64>,
    /// Wall-clock seconds the run actually took.
    pub elapsed_secs: u64,
    /// `true` when the user stopped the run before it finished.
    #[serde(skip_serializing_if = "is_false")]
    pub stopped_early: bool,
    /// Hardware kept under load by a dedicated sustained stress test (WP-506). `None` for
    /// benchmark runs and for legacy WP-504 preset stress loops.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stress_target: Option<crate::stress::StressTarget>,
    /// CPU stress intensity tier (WP-507). `None` for benchmark runs, GPU-only stress, and legacy v1 stress runs.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stress_intensity: Option<crate::stress::StressIntensity>,
}

fn is_false(v: &bool) -> bool {
    !*v
}

impl RunProfile {
    pub fn is_stress(&self) -> bool {
        self.mode == "stress"
    }

    /// `true` for a dedicated CPU / GPU sustained stress test (WP-506).
    pub fn is_dedicated_stress(&self) -> bool {
        self.is_stress() && self.stress_target.is_some()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strategies_resolve_iterations_and_cooldown() {
        assert_eq!(RunStrategy::Quick.iterations(5), 1);
        assert_eq!(RunStrategy::Quick.cooldown_ms(500), 0);
        assert_eq!(RunStrategy::Standard.iterations(5), 5);
        assert_eq!(RunStrategy::Standard.iterations(0), 1);
        assert_eq!(RunStrategy::Standard.cooldown_ms(500), 500);
        assert_eq!(RunStrategy::rounds(12).iterations(3), 12);
        assert_eq!(RunStrategy::rounds(12).cooldown_ms(400), 400);
        let stress = RunStrategy::stress_minutes(30);
        assert_eq!(stress.iterations(5), 1);
        assert_eq!(stress.cooldown_ms(500), 0);
        assert_eq!(stress.stress_duration_secs(), Some(1800));
        assert!(stress.is_stress());
        assert!(!RunStrategy::Standard.is_stress());
        assert_eq!(RunStrategy::Standard.stress_duration_secs(), None);
    }

    #[test]
    fn clamps_rounds_and_stress_duration_at_boundaries() {
        assert_eq!(RunStrategy::rounds(0), RunStrategy::Rounds { rounds: 1 });
        assert_eq!(RunStrategy::rounds(999), RunStrategy::Rounds { rounds: 50 });
        assert_eq!(
            RunStrategy::stress_minutes(0),
            RunStrategy::Stress { duration_secs: 60 }
        );
        assert_eq!(
            RunStrategy::stress_minutes(100_000),
            RunStrategy::Stress {
                duration_secs: 480 * 60
            }
        );
        // Out-of-range values constructed directly are still clamped when resolved.
        assert_eq!(RunStrategy::Rounds { rounds: 0 }.iterations(3), 1);
        assert_eq!(RunStrategy::Rounds { rounds: 500 }.iterations(3), 50);
        assert_eq!(
            RunStrategy::Stress { duration_secs: 0 }.stress_duration_secs(),
            Some(1)
        );
    }

    #[test]
    fn strategy_and_profile_round_trip_through_json() {
        for s in [
            RunStrategy::Quick,
            RunStrategy::Standard,
            RunStrategy::rounds(7),
            RunStrategy::stress_minutes(15),
        ] {
            let json = serde_json::to_string(&s).unwrap();
            assert!(json.contains(s.as_str()));
            assert_eq!(serde_json::from_str::<RunStrategy>(&json).unwrap(), s);
        }

        let profile = RunProfile {
            mode: "stress".into(),
            iterations: 1,
            passes: 4,
            target_duration_secs: Some(600),
            elapsed_secs: 612,
            stopped_early: false,
            stress_target: None,
            stress_intensity: None,
        };
        let json = serde_json::to_string(&profile).unwrap();
        assert!(!json.contains("stopped_early"));
        assert!(!json.contains("stress_target"));
        assert!(!json.contains("stress_intensity"));
        let back: RunProfile = serde_json::from_str(&json).unwrap();
        assert_eq!(back, profile);
        assert!(back.is_stress());
        assert!(!back.is_dedicated_stress());

        for tier in crate::stress::StressIntensity::ALL {
            let dedicated = RunProfile {
                stress_target: Some(crate::stress::StressTarget::CpuGpu),
                stress_intensity: Some(tier),
                ..profile.clone()
            };
            let json = serde_json::to_string(&dedicated).unwrap();
            assert!(json.contains("\"stress_target\":\"cpu_gpu\""));
            assert!(json.contains(&format!("\"stress_intensity\":\"{}\"", tier.as_str())));
            let back: RunProfile = serde_json::from_str(&json).unwrap();
            assert!(back.is_dedicated_stress());
            assert_eq!(back, dedicated);
        }

        // Legacy WP-506 stress profile without stress_intensity deserializes cleanly.
        let legacy_v1: RunProfile =
            serde_json::from_str(r#"{"mode":"stress","stress_target":"cpu","elapsed_secs":600}"#)
                .unwrap();
        assert!(legacy_v1.is_dedicated_stress());
        assert_eq!(
            legacy_v1.stress_target,
            Some(crate::stress::StressTarget::Cpu)
        );
        assert!(legacy_v1.stress_intensity.is_none());

        let sparse: RunProfile = serde_json::from_str(r#"{"mode":"standard"}"#).unwrap();
        assert_eq!(sparse.passes, 0);
        assert!(!sparse.stopped_early);
        assert!(sparse.target_duration_secs.is_none());
        assert!(sparse.stress_target.is_none());
        assert!(sparse.stress_intensity.is_none());
    }
}
