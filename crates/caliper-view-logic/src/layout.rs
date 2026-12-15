//! Pure layout arithmetic for the desktop shell and responsive charts (WP-404).
//!
//! Keeping these numbers UI-agnostic lets the radar/scatter sizing logic be unit tested without
//! a GPU window while guaranteeing the desktop never overflows its viewport.

/// Fixed width of the left navigation sidebar (never shrinks or grows).
pub const SIDEBAR_WIDTH: f32 = 216.0;
/// Fixed width of the right-hand Hardware Diff drawer.
pub const DRAWER_WIDTH: f32 = 380.0;
/// Height of the custom window title bar.
pub const TITLE_BAR_HEIGHT: f32 = 36.0;
/// Horizontal padding applied on each side of the scrolling page content.
pub const PAGE_PADDING_X: f32 = 24.0;
/// Inner horizontal padding of a content card on each side.
pub const CARD_PADDING_X: f32 = 18.0;
/// Upper bound for the readable page width (content is centered beyond this).
pub const MAX_PAGE_WIDTH: f32 = 1120.0;

/// Width available to page content for a given window width and drawer state.
pub fn page_content_width(viewport_width: f32, drawer_open: bool) -> f32 {
    let drawer = if drawer_open { DRAWER_WIDTH } else { 0.0 };
    let raw = viewport_width - SIDEBAR_WIDTH - drawer - PAGE_PADDING_X * 2.0;
    raw.clamp(0.0, MAX_PAGE_WIDTH)
}

/// Responsive geometry for the capability radar card.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RadarLayout {
    /// Explicit radar outer radius in px (passed to `RadarChart::outer_radius`).
    pub outer_radius: f32,
    /// Width of the chart canvas in px.
    pub chart_width: f32,
    /// Height of the chart canvas in px.
    pub chart_height: f32,
    /// Whether the dimension-leader list sits beside the chart (`true`) or below it.
    pub leaders_beside: bool,
    /// Width of the leaders column when it is placed beside the chart.
    pub leaders_width: f32,
    /// Horizontal gap between the chart canvas and leaders column when beside.
    pub leaders_gap: f32,
}

/// Horizontal room reserved on each side of the radar ring for axis labels
/// (longest label `"Memory Bandwidth"` ≈ 104 px + 10 px gap).
pub const RADAR_LABEL_RESERVE_X: f32 = 116.0;
/// Vertical room reserved above/below the radar ring for 12 & 6 o'clock labels.
pub const RADAR_LABEL_RESERVE_Y: f32 = 34.0;
const RADAR_MIN_RADIUS: f32 = 54.0;
const RADAR_MAX_RADIUS: f32 = 136.0;
const LEADERS_WIDTH: f32 = 228.0;
const LEADERS_GAP: f32 = 20.0;
/// Vertical space consumed by the shell and Compare page chrome above/around the radar canvas.
const COMPARE_CHROME_HEIGHT: f32 = 436.0;

/// Computes radar geometry that always fits inside `card_inner_width` AND fits cleanly inside
/// the visible viewport height at `1280×800` (with or without the Hardware Diff drawer).
pub fn compute_radar_layout(card_inner_width: f32, viewport_height: f32) -> RadarLayout {
    let width = card_inner_width.max(0.0);
    let min_beside_width = 2.0 * (64.0 + RADAR_LABEL_RESERVE_X) + LEADERS_WIDTH + LEADERS_GAP;
    let leaders_beside = width >= min_beside_width;
    let chart_width = if leaders_beside {
        width - LEADERS_WIDTH - LEADERS_GAP
    } else {
        width
    };

    let height_budget = (viewport_height - COMPARE_CHROME_HEIGHT).max(0.0);
    let radius_by_width = (chart_width / 2.0 - RADAR_LABEL_RESERVE_X).max(0.0);
    let radius_by_height = (height_budget / 2.0 - RADAR_LABEL_RESERVE_Y).max(0.0);
    let max_fit_radius = radius_by_width.min(RADAR_MAX_RADIUS);
    let height_capped = if height_budget > 0.0 {
        radius_by_height.max(RADAR_MIN_RADIUS)
    } else {
        RADAR_MIN_RADIUS
    };
    let outer_radius = max_fit_radius.min(height_capped).max(0.0);
    let chart_height = (outer_radius + RADAR_LABEL_RESERVE_Y) * 2.0;

    RadarLayout {
        outer_radius,
        chart_width: chart_width.max(0.0),
        chart_height,
        leaders_beside,
        leaders_width: if leaders_beside {
            LEADERS_WIDTH
        } else {
            chart_width.max(0.0)
        },
        leaders_gap: LEADERS_GAP,
    }
}

/// Height for a full-width line/scatter plot canvas that keeps it inside the viewport.
pub fn compute_plot_height(viewport_height: f32) -> f32 {
    (viewport_height - COMPARE_CHROME_HEIGHT - 44.0).clamp(220.0, 350.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn inner_width(viewport_w: f32, drawer_open: bool) -> f32 {
        page_content_width(viewport_w, drawer_open) - CARD_PADDING_X * 2.0
    }

    fn assert_fits_horizontally(layout: &RadarLayout, width: f32) {
        let ring_with_labels = 2.0 * (layout.outer_radius + RADAR_LABEL_RESERVE_X);
        if width >= 2.0 * RADAR_LABEL_RESERVE_X {
            assert!(
                ring_with_labels <= layout.chart_width + 0.01,
                "ring+labels {ring_with_labels} exceeds chart width {}",
                layout.chart_width
            );
        }
        let used = if layout.leaders_beside {
            layout.chart_width + layout.leaders_gap + layout.leaders_width
        } else {
            layout.chart_width
        };
        assert!(used <= width + 0.01, "used {used} > available {width}");
    }

    #[test]
    fn page_width_accounts_for_sidebar_drawer_and_cap() {
        assert_eq!(page_content_width(1280.0, false), 1280.0 - 216.0 - 48.0);
        assert_eq!(
            page_content_width(1280.0, true),
            1280.0 - 216.0 - 380.0 - 48.0
        );
        assert_eq!(page_content_width(3840.0, false), MAX_PAGE_WIDTH);
        assert_eq!(page_content_width(200.0, true), 0.0);
    }

    #[test]
    fn radar_fits_default_1280x800_window_horizontally_and_vertically_with_or_without_drawer() {
        for drawer in [false, true] {
            let w = inner_width(1280.0, drawer);
            let layout = compute_radar_layout(w, 800.0);
            assert_fits_horizontally(&layout, w);
            assert!(layout.outer_radius >= RADAR_MIN_RADIUS);
            assert!(
                COMPARE_CHROME_HEIGHT + layout.chart_height <= 800.0 + 0.01,
                "radar height {} overflows 800px viewport (drawer={drawer})",
                COMPARE_CHROME_HEIGHT + layout.chart_height
            );
        }
        // Without drawer at 1280x800, leaders sit beside the radar with generous room.
        assert!(compute_radar_layout(inner_width(1280.0, false), 800.0).leaders_beside);
        // With the 380px drawer open at 1280x800, inner width is 600px -> stacks cleanly without squeezing.
        assert!(!compute_radar_layout(inner_width(1280.0, true), 800.0).leaders_beside);
    }

    #[test]
    fn radar_scales_across_window_sizes_and_never_overflows() {
        for &(vw, vh) in &[
            (960.0, 640.0),
            (1024.0, 700.0),
            (1280.0, 800.0),
            (1600.0, 900.0),
            (1920.0, 1080.0),
            (2560.0, 1440.0),
        ] {
            for drawer in [false, true] {
                let w = inner_width(vw, drawer);
                let layout = compute_radar_layout(w, vh);
                assert_fits_horizontally(&layout, w);
                assert!(layout.outer_radius <= RADAR_MAX_RADIUS);
            }
        }
        let tall = compute_radar_layout(960.0, 1400.0);
        assert!((tall.outer_radius - RADAR_MAX_RADIUS).abs() < 1e-3);
    }

    #[test]
    fn radar_handles_degenerate_sizes() {
        let tiny = compute_radar_layout(120.0, 300.0);
        assert!(!tiny.leaders_beside);
        assert_eq!(tiny.outer_radius, 0.0);
        let zero = compute_radar_layout(0.0, 0.0);
        assert_eq!(zero.chart_width, 0.0);
        assert!(zero.outer_radius.is_finite());
    }

    #[test]
    fn plot_height_is_bounded() {
        assert_eq!(compute_plot_height(400.0), 220.0);
        assert_eq!(compute_plot_height(2000.0), 350.0);
        let mid = compute_plot_height(800.0);
        assert!((220.0..=350.0).contains(&mid));
    }
}
