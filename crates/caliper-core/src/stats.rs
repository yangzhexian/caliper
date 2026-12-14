use crate::model::{SampleStats, ScoreDirection};

/// Computes robust summary statistics over raw iteration samples.
pub fn compute_sample_stats(samples: &[f64]) -> SampleStats {
    let mut clean: Vec<f64> = samples.iter().copied().filter(|v| v.is_finite()).collect();
    if clean.is_empty() {
        return SampleStats::default();
    }
    clean.sort_by(|a, b| a.total_cmp(b));
    let n = clean.len();
    let mean = clean.iter().sum::<f64>() / n as f64;
    let median = if n.is_multiple_of(2) {
        0.5 * (clean[n / 2 - 1] + clean[n / 2])
    } else {
        clean[n / 2]
    };
    let trimmed_mean = if n >= 3 {
        let slice = &clean[1..n - 1];
        slice.iter().sum::<f64>() / slice.len() as f64
    } else {
        mean
    };
    let variance = if n > 1 {
        clean.iter().map(|v| (v - mean).powi(2)).sum::<f64>() / (n - 1) as f64
    } else {
        0.0
    };
    let std_dev = variance.sqrt();
    let cv_percent = if mean.abs() > f64::EPSILON {
        (std_dev / mean.abs()) * 100.0
    } else {
        0.0
    };
    let p95_idx = (((n - 1) as f64) * 0.95).round() as usize;

    SampleStats {
        count: n,
        mean,
        median,
        trimmed_mean,
        min: clean[0],
        max: clean[n - 1],
        std_dev,
        cv_percent,
        p95: clean[p95_idx.min(n - 1)],
    }
}

/// Converts a raw benchmark measurement into a dimensionless score where `reference_value` = 1000.0.
pub fn normalized_score(value: f64, reference_value: f64, direction: ScoreDirection) -> f64 {
    if !value.is_finite() || value <= 0.0 || !reference_value.is_finite() || reference_value <= 0.0
    {
        return 0.0;
    }
    match direction {
        ScoreDirection::HigherIsBetter => (value / reference_value) * 1000.0,
        ScoreDirection::LowerIsBetter => (reference_value / value) * 1000.0,
    }
}

/// Weighted geometric mean across positive `(score, weight)` pairs.
pub fn weighted_geometric_mean(items: &[(f64, f64)]) -> Option<f64> {
    let mut weight_sum = 0.0;
    let mut log_sum = 0.0;
    for &(score, weight) in items {
        if score > 0.0 && score.is_finite() && weight > 0.0 && weight.is_finite() {
            weight_sum += weight;
            log_sum += weight * score.ln();
        }
    }
    if weight_sum <= 0.0 {
        return None;
    }
    Some((log_sum / weight_sum).exp())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn computes_trimmed_mean_and_cv() {
        let stats = compute_sample_stats(&[100.0, 102.0, 101.0, 150.0, 99.0]);
        assert_eq!(stats.count, 5);
        assert!((stats.median - 101.0).abs() < 1e-9);
        assert!((stats.trimmed_mean - 101.0).abs() < 1e-9);
        assert!((stats.primary() - 101.0).abs() < 1e-9);
        assert!(stats.cv_percent > 15.0);
    }

    #[test]
    fn normalizes_both_directions() {
        assert!(
            (normalized_score(200.0, 100.0, ScoreDirection::HigherIsBetter) - 2000.0).abs() < 1e-9
        );
        assert!(
            (normalized_score(50.0, 100.0, ScoreDirection::LowerIsBetter) - 2000.0).abs() < 1e-9
        );
    }

    #[test]
    fn computes_weighted_geometric_mean() {
        let gm = weighted_geometric_mean(&[(1000.0, 1.0), (4000.0, 1.0)]).unwrap();
        assert!((gm - 2000.0).abs() < 1e-9);
    }
}
