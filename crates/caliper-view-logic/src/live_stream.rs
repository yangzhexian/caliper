//! Argus-style smooth live chart scroll model (WP-506).
//!
//! Mirrors the design of `Ray-lea/Argus` (`frontend/motion.rs` + `charts.rs`) on stock GPUI:
//!
//! * a **lagged display clock** (`end = min(now, latest + lag) - lag`, `lag = 2 intervals + slack`)
//!   so there is always real data to the right of the visible edge: the curve glides continuously
//!   between 500 ms samples without extrapolation and simply stops when samples stop;
//! * a fixed rolling time window whose geometry only changes when a sample lands (off-screen,
//!   thanks to the lag), so per-frame repaints are pure translations;
//! * a 420 ms cubic ease-out (geometric for positive bounds) when the Y domain changes.
//!
//! Everything here is pure and unit-tested; the GPUI layer only maps it to pixels.

use crate::chart_helpers::format_axis_tick;
use crate::dashboard::DEFAULT_LIVE_INTERVAL_MS;
use crate::telemetry_timeline::format_clock_secs;

/// Visible rolling window of the live chart (60 s, matching Argus's 60-sample horizon).
pub const LIVE_STREAM_SPAN_MS: f64 = 60_000.0;
/// Display lag behind the newest sample: two sampling intervals plus 250 ms slack.
pub const LIVE_STREAM_LAG_MS: f64 = 2.0 * DEFAULT_LIVE_INTERVAL_MS as f64 + 250.0;
/// Maximum timestamp gap bridged continuously before breaking into separate curve runs.
pub const LIVE_STREAM_GAP_MS: f64 = 5.0 * DEFAULT_LIVE_INTERVAL_MS as f64;
/// Duration of the Y-domain transition.
pub const LIVE_DOMAIN_EASE_MS: f64 = 420.0;

/// Right edge (run-relative ms) of the visible window at wall time `now_ms`.
///
/// Advances 1:1 with wall time (trailing it by `lag_ms`) while samples keep arriving, and when
/// they stop it catches up to the newest sample and freezes there (never extrapolates).
pub fn stream_display_end(now_ms: f64, latest_ms: f64, lag_ms: f64) -> f64 {
    now_ms.min(latest_ms + lag_ms) - lag_ms
}

/// `true` while the display clock is still moving towards the newest sample.
pub fn stream_is_moving(now_ms: f64, latest_ms: f64, lag_ms: f64) -> bool {
    now_ms < latest_ms + lag_ms
}

/// Time-sorted points covering `[end - span, end]` plus two neighbours beyond each edge, so
/// monotone tangents at the clipped edges are stable and the visible curve never wobbles.
pub fn stream_window_slice(points: &[(f64, f64)], end_ms: f64, span_ms: f64) -> &[(f64, f64)] {
    if points.is_empty() {
        return points;
    }
    let start = end_ms - span_ms;
    let lo = points.partition_point(|p| p.0 < start).saturating_sub(2);
    let hi = (points.partition_point(|p| p.0 <= end_ms) + 2).min(points.len());
    if lo >= hi { &[] } else { &points[lo..hi] }
}

/// Splits a time-sorted slice into contiguous runs whenever consecutive timestamps are further
/// apart than `max_gap_ms` (so real sensor disconnects break the curve while 1-tick drops bridge).
pub fn split_stream_runs(points: &[(f64, f64)], max_gap_ms: f64) -> Vec<&[(f64, f64)]> {
    if points.is_empty() {
        return Vec::new();
    }
    let mut runs = Vec::new();
    let mut start = 0_usize;
    for i in 1..points.len() {
        if points[i].0 - points[i - 1].0 > max_gap_ms {
            runs.push(&points[start..i]);
            start = i;
        }
    }
    runs.push(&points[start..]);
    runs
}

/// Applies a zero-overshoot 1-pass binomial filter (`[0.25, 0.5, 0.25]`) inside each contiguous
/// run to remove single-sample sensor chatter without disturbing finalized lagged history.
pub fn smooth_stream_points(points: &[(f64, f64)], max_gap_ms: f64) -> Vec<(f64, f64)> {
    let mut out = Vec::with_capacity(points.len());
    // Walk contiguous runs in place (no intermediate run Vec allocation) — this runs on every
    // 500 ms live sample.
    let mut start = 0_usize;
    while start < points.len() {
        let mut end = start + 1;
        while end < points.len() && points[end].0 - points[end - 1].0 <= max_gap_ms {
            end += 1;
        }
        let run = &points[start..end];
        if run.len() <= 2 {
            out.extend_from_slice(run);
        } else {
            out.push(run[0]);
            for i in 1..(run.len() - 1) {
                let y = 0.25 * run[i - 1].1 + 0.5 * run[i].1 + 0.25 * run[i + 1].1;
                out.push((run[i].0, y));
            }
            out.push(*run.last().unwrap());
        }
        start = end;
    }
    out
}

/// Linearly interpolated value at `t_ms` (clamped to the first/last point).
pub fn stream_value_at(points: &[(f64, f64)], t_ms: f64) -> Option<f64> {
    let first = points.first()?;
    let last = points.last()?;
    if t_ms <= first.0 {
        return Some(first.1);
    }
    if t_ms >= last.0 {
        return Some(last.1);
    }
    let idx = points.partition_point(|p| p.0 <= t_ms);
    let (a, b) = (points[idx - 1], points[idx]);
    let span = (b.0 - a.0).max(1e-9);
    Some(a.1 + (b.1 - a.1) * ((t_ms - a.0) / span))
}

/// Cubic ease-out on `0..=1`.
pub fn ease_out_cubic(progress: f64) -> f64 {
    let p = progress.clamp(0.0, 1.0);
    1.0 - (1.0 - p).powi(3)
}

/// Interpolates a Y domain: linear for the lower bound, geometric for strictly positive upper
/// bounds (Argus `from * (to / from)^eased`), linear otherwise.
pub fn eased_domain(from: (f64, f64), to: (f64, f64), progress: f64) -> (f64, f64) {
    let e = ease_out_cubic(progress);
    let lo = from.0 + (to.0 - from.0) * e;
    let hi = if from.1 > 0.0 && to.1 > 0.0 {
        from.1 * (to.1 / from.1).powf(e)
    } else {
        from.1 + (to.1 - from.1) * e
    };
    (lo, hi.max(lo + 1e-6))
}

/// Retargetable Y-domain animator driven by a millisecond clock.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct StreamDomainAnimator {
    from: (f64, f64),
    to: (f64, f64),
    start_ms: f64,
}

impl StreamDomainAnimator {
    pub fn new(domain: (f64, f64)) -> Self {
        Self {
            from: domain,
            to: domain,
            start_ms: f64::NEG_INFINITY,
        }
    }

    /// Target domain currently animated towards.
    pub fn target(&self) -> (f64, f64) {
        self.to
    }

    /// Starts a transition from the currently displayed domain to `target` (no-op if unchanged).
    pub fn retarget(&mut self, target: (f64, f64), now_ms: f64) {
        if target == self.to {
            return;
        }
        self.from = self.value(now_ms);
        self.to = target;
        self.start_ms = now_ms;
    }

    /// Domain to display at `now_ms`.
    pub fn value(&self, now_ms: f64) -> (f64, f64) {
        let progress = (now_ms - self.start_ms) / LIVE_DOMAIN_EASE_MS;
        if !progress.is_finite() || progress >= 1.0 {
            return self.to;
        }
        eased_domain(self.from, self.to, progress)
    }

    pub fn is_animating(&self, now_ms: f64) -> bool {
        let progress = (now_ms - self.start_ms) / LIVE_DOMAIN_EASE_MS;
        progress.is_finite() && (0.0..1.0).contains(&progress)
    }
}

/// Fixed relative time labels for the rolling window (`-2:00` ... `-0:30`, `0:00`), as
/// `(fraction of plot width from the left, label)`.
pub fn stream_time_ticks(span_ms: f64, intervals: usize) -> Vec<(f32, String)> {
    let intervals = intervals.max(1);
    let span_secs = (span_ms / 1000.0).max(1.0);
    (0..=intervals)
        .map(|i| {
            let frac = i as f64 / intervals as f64;
            let ago = ((1.0 - frac) * span_secs).round() as u64;
            let label = if ago == 0 {
                format_clock_secs(0)
            } else {
                format!("-{}", format_clock_secs(ago))
            };
            (frac as f32, label)
        })
        .collect()
}

/// Evenly spaced Y tick values and labels from top (`hi`) to bottom (`lo`).
pub fn stream_value_ticks(domain: (f64, f64), rows: usize) -> Vec<(f64, String)> {
    let rows = rows.max(1);
    let (lo, hi) = domain;
    (0..=rows)
        .map(|i| {
            let v = hi - (hi - lo) * (i as f64 / rows as f64);
            (v, format_axis_tick(v))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lagged_clock_advances_with_wall_time_and_freezes_when_samples_stop() {
        let lag = LIVE_STREAM_LAG_MS;
        assert_eq!(lag, 1250.0);
        // Samples flowing: latest is ~now, so end trails wall time by exactly `lag`.
        assert_eq!(stream_display_end(10_000.0, 9_900.0, lag), 8_750.0);
        assert_eq!(stream_display_end(10_016.0, 9_900.0, lag), 8_766.0);
        assert!(stream_is_moving(10_016.0, 9_900.0, lag));
        // Sensor stall: the clock catches up to the newest sample and stops there.
        assert_eq!(stream_display_end(20_000.0, 9_900.0, lag), 9_900.0);
        assert!(!stream_is_moving(20_000.0, 9_900.0, lag));
    }

    #[test]
    fn window_slice_keeps_two_stable_neighbours_beyond_each_edge() {
        let pts: Vec<(f64, f64)> = (0..100).map(|i| (i as f64 * 500.0, i as f64)).collect();
        let s = stream_window_slice(&pts, 20_000.0, 5_000.0);
        // Visible 15_000..=20_000 -> indices 30..=40, plus two on each side.
        assert_eq!(s.first().unwrap().0, 14_000.0);
        assert_eq!(s.last().unwrap().0, 21_000.0);
        assert_eq!(s.len(), 15);
        // Clamped at both ends of the data.
        assert_eq!(stream_window_slice(&pts, 1_000.0, 120_000.0)[0].0, 0.0);
        assert_eq!(
            stream_window_slice(&pts, 49_500.0, 1_000.0)
                .last()
                .unwrap()
                .0,
            49_500.0
        );
        assert!(stream_window_slice(&[], 1.0, 1.0).is_empty());
        // Window entirely after the data only keeps the trailing neighbours.
        assert_eq!(stream_window_slice(&pts, 999_999.0, 1_000.0).len(), 2);
    }

    #[test]
    fn value_at_interpolates_and_clamps() {
        let pts = [(0.0, 10.0), (500.0, 20.0), (1000.0, 0.0)];
        assert_eq!(stream_value_at(&pts, -5.0), Some(10.0));
        assert_eq!(stream_value_at(&pts, 250.0), Some(15.0));
        assert_eq!(stream_value_at(&pts, 750.0), Some(10.0));
        assert_eq!(stream_value_at(&pts, 5_000.0), Some(0.0));
        assert_eq!(stream_value_at(&[], 1.0), None);
    }

    #[test]
    fn domain_animator_eases_geometrically_and_retargets_from_displayed_value() {
        assert_eq!(ease_out_cubic(0.0), 0.0);
        assert_eq!(ease_out_cubic(1.0), 1.0);
        assert!((ease_out_cubic(0.5) - 0.875).abs() < 1e-12);
        let (lo, hi) = eased_domain((0.0, 100.0), (0.0, 400.0), 0.5);
        assert_eq!(lo, 0.0);
        assert!((hi - 100.0 * 4.0_f64.powf(0.875)).abs() < 1e-9);
        // Non-positive bounds fall back to linear interpolation.
        let (_, hi_lin) = eased_domain((-10.0, -5.0), (-10.0, 5.0), 1.0);
        assert!((hi_lin - 5.0).abs() < 1e-9);

        let mut anim = StreamDomainAnimator::new((20.0, 60.0));
        assert_eq!(anim.value(0.0), (20.0, 60.0));
        assert!(!anim.is_animating(0.0));
        anim.retarget((20.0, 100.0), 1_000.0);
        assert!(anim.is_animating(1_100.0));
        let mid = anim.value(1_000.0 + LIVE_DOMAIN_EASE_MS / 2.0);
        assert!(mid.1 > 60.0 && mid.1 < 100.0);
        assert_eq!(anim.value(1_000.0 + LIVE_DOMAIN_EASE_MS), (20.0, 100.0));
        assert!(!anim.is_animating(2_000.0));
        // Retargeting mid-flight starts from the displayed value (no jump).
        anim.retarget((20.0, 200.0), 3_000.0);
        let before = anim.value(3_100.0);
        anim.retarget((20.0, 120.0), 3_100.0);
        assert_eq!(anim.value(3_100.0), before);
        anim.retarget((20.0, 120.0), 3_200.0);
        assert_eq!(anim.target(), (20.0, 120.0));
    }

    #[test]
    fn relative_time_and_value_ticks_are_fixed_and_readable() {
        let ticks = stream_time_ticks(LIVE_STREAM_SPAN_MS, 6);
        let labels: Vec<&str> = ticks.iter().map(|(_, l)| l.as_str()).collect();
        assert_eq!(
            labels,
            vec!["-1:00", "-0:50", "-0:40", "-0:30", "-0:20", "-0:10", "0:00"]
        );
        assert_eq!(ticks[0].0, 0.0);
        assert_eq!(ticks[6].0, 1.0);
        let values = stream_value_ticks((20.0, 100.0), 4);
        assert_eq!(values.len(), 5);
        assert_eq!(values[0], (100.0, "100".to_string()));
        assert_eq!(values[4], (20.0, "20".to_string()));
    }

    #[test]
    fn split_and_smooth_respect_disconnect_gaps_without_overshoot() {
        let pts = vec![
            (0.0, 50.0),
            (500.0, 70.0),
            (1000.0, 50.0),
            (6000.0, 80.0),
            (6500.0, 84.0),
        ];
        let runs = split_stream_runs(&pts, LIVE_STREAM_GAP_MS);
        assert_eq!(runs.len(), 2);
        assert_eq!(runs[0].len(), 3);
        assert_eq!(runs[1].len(), 2);

        let sm = smooth_stream_points(&pts, LIVE_STREAM_GAP_MS);
        assert_eq!(sm.len(), pts.len());
        assert_eq!(sm[0], (0.0, 50.0));
        assert!((sm[1].1 - 60.0).abs() < 1e-9);
        assert_eq!(sm[2], (1000.0, 50.0));
        // Second run endpoints stay untouched across the disconnect gap.
        assert_eq!(sm[3], (6000.0, 80.0));
        assert_eq!(sm[4], (6500.0, 84.0));
    }
}
