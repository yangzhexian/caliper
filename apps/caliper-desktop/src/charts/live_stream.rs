//! Argus-style smooth live telemetry chart (WP-506).
//!
//! A dedicated, `.cached(...)`-isolated view that paints a rolling 60-second window with a lagged
//! display clock (see `caliper_view_logic::live_stream`). While a run is active and the clock is
//! moving, the canvas requests the next animation frame, so the curve glides continuously at the
//! display refresh rate instead of jumping every 500 ms. Only this leaf view repaints per frame;
//! the dashboard shell, tiles, and progress card stay untouched. When idle (run finished, stalled
//! sensors, or dashboard closed) zero frames and zero timers are scheduled.

use crate::ui::{Lang, hex_hsla};
use caliper_view_logic::{
    LIVE_STREAM_GAP_MS, LIVE_STREAM_LAG_MS, LIVE_STREAM_SPAN_MS, StreamDomainAnimator,
    eval_monotone_cubic, format_clock_secs, monotone_cubic_segments, split_stream_runs,
    stream_display_end, stream_is_moving, stream_time_ticks, stream_value_at, stream_value_ticks,
    stream_window_slice,
};
use gpui_kit::component::plot::label::{TEXT_SIZE, measure_text_width};
use gpui_kit::component::plot::{AxisLabelSide, AxisText, Grid, PlotAxis};
use gpui_kit::component::*;
use gpui_kit::*;
use std::cell::Cell;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Instant;

const TOP_PAD: f32 = 10.0;
const RIGHT_PAD: f32 = 14.0;
const X_AXIS_HEIGHT: f32 = 22.0;
const MIN_Y_GUTTER: f32 = 40.0;
const GRID_ROWS: usize = 4;
const TIME_INTERVALS: usize = 6;
const STROKE_WIDTH: f32 = 1.6;

/// One sensor channel of the live chart.
#[derive(Clone)]
pub struct LiveStreamSeries {
    pub label: String,
    pub color_hex: u32,
    /// Time-sorted `(run-relative ms, value)` points at full 500 ms resolution (1-pass smoothed).
    pub points: Arc<[(f64, f64)]>,
}

/// Snapshot pushed by the app whenever a sample lands or the dimension changes.
#[derive(Clone)]
pub struct LiveStreamFrame {
    /// Bumped on every data change; identical revisions are ignored.
    pub rev: u64,
    /// Identifies the displayed dimension (domain animation resets when it changes).
    pub dimension_key: u8,
    /// Active UI language; localized channel labels refresh immediately when it changes.
    pub lang: Lang,
    pub unit_symbol: String,
    pub series: Vec<LiveStreamSeries>,
    pub latest_ms: f64,
    /// Stabilized target Y domain (eased towards in 420 ms).
    pub target_domain: (f64, f64),
    /// Run start used as the wall clock; `None` renders statically at the newest sample.
    pub run_started_at: Option<Instant>,
    /// `true` while the run is active (enables per-frame scrolling).
    pub live: bool,
    pub is_dark: bool,
}

/// Geometry shared between paint and mouse hover so the crosshair matches pixel-for-pixel.
#[derive(Clone, Copy, Default)]
struct PlotBox {
    origin_x: f32,
    left: f32,
    right: f32,
}

/// Isolated view hosting the smooth live chart.
pub struct LiveStreamView {
    frame: Option<LiveStreamFrame>,
    domain: StreamDomainAnimator,
    epoch: Instant,
    hover_local_x: Option<f32>,
    last_box: Rc<Cell<Option<PlotBox>>>,
    /// Static relative time-axis ticks (`-1:00` … `0:00`) pre-formatted once, shared with every
    /// paint so the 60 Hz repaint path allocates no label strings for the X axis.
    time_ticks: Arc<[(f32, SharedString)]>,
}

impl LiveStreamView {
    pub fn new() -> Self {
        let time_ticks: Arc<[(f32, SharedString)]> =
            stream_time_ticks(LIVE_STREAM_SPAN_MS, TIME_INTERVALS)
                .into_iter()
                .map(|(frac, label)| (frac, SharedString::from(label)))
                .collect();
        Self {
            frame: None,
            domain: StreamDomainAnimator::new((0.0, 100.0)),
            epoch: Instant::now(),
            hover_local_x: None,
            last_box: Rc::new(Cell::new(None)),
            time_ticks,
        }
    }

    fn clock_ms(&self) -> f64 {
        self.epoch.elapsed().as_secs_f64() * 1000.0
    }

    /// Replaces the displayed data (no-op for an unchanged revision).
    pub fn set_frame(&mut self, frame: LiveStreamFrame, cx: &mut Context<Self>) {
        let unchanged = self.frame.as_ref().is_some_and(|f| {
            f.rev == frame.rev
                && f.dimension_key == frame.dimension_key
                && f.lang == frame.lang
                && f.live == frame.live
                && f.is_dark == frame.is_dark
        });
        if unchanged {
            return;
        }
        let same_dimension = self
            .frame
            .as_ref()
            .is_some_and(|f| f.dimension_key == frame.dimension_key);
        if same_dimension {
            let now = self.clock_ms();
            self.domain.retarget(frame.target_domain, now);
        } else {
            self.domain = StreamDomainAnimator::new(frame.target_domain);
        }
        self.frame = Some(frame);
        cx.notify();
    }

    /// Drops all data (e.g. when a new run starts).
    pub fn clear(&mut self, cx: &mut Context<Self>) {
        if self.frame.take().is_some() || self.hover_local_x.take().is_some() {
            cx.notify();
        }
    }
}

/// Everything the paint closure needs, captured by value.
struct PaintState {
    series: Vec<LiveStreamSeries>,
    time_ticks: Arc<[(f32, SharedString)]>,
    end_ms: f64,
    domain: (f64, f64),
    animate: bool,
    show_head: bool,
    hover_local_x: Option<f32>,
    pulse_secs: f32,
}

impl Render for LiveStreamView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(frame) = self.frame.as_ref() else {
            return div().size_full().into_any_element();
        };
        let wall_ms = frame
            .run_started_at
            .filter(|_| frame.live)
            .map(|s| s.elapsed().as_secs_f64() * 1000.0);
        let (end_ms, moving) = match wall_ms {
            Some(now) => (
                stream_display_end(now, frame.latest_ms, LIVE_STREAM_LAG_MS),
                stream_is_moving(now, frame.latest_ms, LIVE_STREAM_LAG_MS),
            ),
            None => (frame.latest_ms, false),
        };
        let clock = self.clock_ms();
        let domain = self.domain.value(clock);
        let hover_local_x = self.hover_local_x;

        let hover_badge = hover_local_x.and_then(|hx| {
            let b = self.last_box.get()?;
            let plot_w = (b.right - b.left).max(1.0);
            if hx < b.left || hx > b.right {
                return None;
            }
            let frac = ((hx - b.left) / plot_w).clamp(0.0, 1.0) as f64;
            let t_ms = (end_ms - LIVE_STREAM_SPAN_MS) + frac * LIVE_STREAM_SPAN_MS;
            let ago_secs = ((1.0 - frac) * (LIVE_STREAM_SPAN_MS / 1000.0)).round() as u64;
            let time_txt = if ago_secs == 0 {
                format_clock_secs(0)
            } else {
                format!("-{}", format_clock_secs(ago_secs))
            };
            let mut entries = Vec::with_capacity(frame.series.len());
            for s in &frame.series {
                if let Some(first) = s.points.first()
                    && let Some(last) = s.points.last()
                    && t_ms >= first.0
                    && t_ms <= last.0
                    && let Some(v) = stream_value_at(&s.points, t_ms)
                {
                    entries.push((s.label.clone(), s.color_hex, v));
                }
            }
            if entries.is_empty() {
                return None;
            }
            let theme = cx.theme();
            let unit = &frame.unit_symbol;
            let mut pill = div()
                .absolute()
                .top(px(TOP_PAD + 4.0))
                .left(px(b.left + 8.0))
                .h_flex()
                .items_center()
                .gap_3()
                .px_2p5()
                .py_1()
                .rounded_md()
                .bg(theme.popover.opacity(0.94))
                .border_1()
                .border_color(theme.border.opacity(0.8))
                .shadow_sm()
                .text_xs()
                .child(div().text_color(theme.muted_foreground).child(time_txt));
            for (label, color_hex, v) in entries {
                pill = pill.child(
                    div()
                        .h_flex()
                        .items_center()
                        .gap_1()
                        .child(div().size(px(6.0)).rounded_full().bg(hex_hsla(color_hex)))
                        .child(div().text_color(theme.muted_foreground).child(label))
                        .child(
                            div()
                                .font_medium()
                                .text_color(theme.foreground)
                                .child(format!("{v:.1} {unit}")),
                        ),
                );
            }
            Some(pill)
        });

        let state = PaintState {
            series: frame.series.clone(),
            time_ticks: Arc::clone(&self.time_ticks),
            end_ms,
            domain,
            animate: frame.live && (moving || self.domain.is_animating(clock)),
            show_head: frame.live,
            hover_local_x,
            pulse_secs: (clock / 1000.0) as f32,
        };
        let box_cell = Rc::clone(&self.last_box);
        let box_for_move = Rc::clone(&self.last_box);

        let mut root = div()
            .id("live-stream-surface")
            .relative()
            .size_full()
            .on_mouse_move(cx.listener(move |this, ev: &MouseMoveEvent, _, cx| {
                let Some(b) = box_for_move.get() else {
                    return;
                };
                let local_x = ev.position.x.as_f32() - b.origin_x;
                let next = (local_x >= b.left - 4.0 && local_x <= b.right + 4.0)
                    .then(|| local_x.clamp(b.left, b.right));
                if this.hover_local_x != next {
                    this.hover_local_x = next;
                    cx.notify();
                }
            }))
            .on_hover(cx.listener(|this, hovered: &bool, _, cx| {
                if !hovered && this.hover_local_x.take().is_some() {
                    cx.notify();
                }
            }))
            .child(
                canvas(
                    |_, _, _| (),
                    move |bounds, (), window, cx| {
                        paint_stream(bounds, &state, &box_cell, window, cx)
                    },
                )
                .size_full(),
            );
        if let Some(badge) = hover_badge {
            root = root.child(badge);
        }
        root.into_any_element()
    }
}

fn paint_stream(
    bounds: Bounds<Pixels>,
    st: &PaintState,
    box_cell: &Cell<Option<PlotBox>>,
    window: &mut Window,
    cx: &mut App,
) {
    let w = bounds.size.width.as_f32();
    let h = bounds.size.height.as_f32();
    if w <= 40.0 || h <= 40.0 {
        return;
    }
    let theme = cx.theme();
    let (grid_color, border, muted_fg, bg) = (
        theme.chart_grid.opacity(0.32),
        theme.border,
        theme.muted_foreground,
        theme.background,
    );

    let (lo, hi) = st.domain;
    let y_ticks: Vec<(f64, SharedString)> = stream_value_ticks((lo, hi), GRID_ROWS)
        .into_iter()
        .map(|(v, l)| (v, SharedString::from(l)))
        .collect();
    let font_size = px(TEXT_SIZE);
    let gutter = y_ticks
        .iter()
        .map(|(_, l)| measure_text_width(l, font_size, window))
        .fold(0.0_f32, f32::max)
        + 14.0;
    let left = gutter.max(MIN_Y_GUTTER);
    let right = (w - RIGHT_PAD).max(left + 10.0);
    let top = TOP_PAD;
    let bottom = (h - X_AXIS_HEIGHT).max(top + 10.0);
    let plot_w = right - left;
    let plot_h = bottom - top;
    let span = (hi - lo).max(1e-6);
    let y_local = |v: f64| top + (1.0 - ((v - lo) / span) as f32) * plot_h;
    box_cell.set(Some(PlotBox {
        origin_x: bounds.origin.x.as_f32(),
        left,
        right,
    }));

    // Fixed 4x6 grid (rows on value ticks, columns every 10 s): never scrolls. Time-axis labels
    // are pre-formatted SharedStrings cached on the view, so each frame only builds cheap handles.
    let time_ticks = st.time_ticks.as_ref();
    let grid_bounds = Bounds {
        origin: bounds.origin + point(px(left), px(0.0)),
        size: size(px(plot_w), px(bottom)),
    };
    Grid::new()
        .y(y_ticks.iter().map(|(v, _)| px(y_local(*v))))
        .x(time_ticks
            .iter()
            .skip(1)
            .take(TIME_INTERVALS.saturating_sub(1))
            .map(|(f, _)| px(f * plot_w)))
        .stroke(grid_color)
        .paint(&grid_bounds, window);

    let x_labels: Vec<AxisText> = time_ticks
        .iter()
        .enumerate()
        .map(|(i, (f, label))| {
            let align = if i == 0 {
                TextAlign::Left
            } else if i + 1 == time_ticks.len() {
                TextAlign::Right
            } else {
                TextAlign::Center
            };
            AxisText::new(label.clone(), px(f * plot_w), muted_fg).align(align)
        })
        .collect();
    PlotAxis::new()
        .stroke(border)
        .x(px(bottom))
        .x_label(x_labels)
        .paint(
            &Bounds {
                origin: bounds.origin + point(px(left), px(0.0)),
                size: size(px(plot_w), bounds.size.height),
            },
            window,
            cx,
        );
    let y_labels: Vec<AxisText> = y_ticks
        .iter()
        .map(|(v, label)| {
            AxisText::new(label.clone(), px(y_local(*v)), muted_fg).align(TextAlign::Right)
        })
        .collect();
    PlotAxis::new()
        .stroke(border)
        .y(px(left))
        .y_axis(false)
        .y_label_side(AxisLabelSide::Start)
        .y_label(y_labels)
        .paint(&bounds, window, cx);

    // Curves: geometry spans the 60 s window plus two stable neighbours per edge and is clipped
    // to the plot rectangle, so each frame is a pure horizontal glide of a fixed shape.
    let ox = bounds.origin.x.as_f32();
    let oy = bounds.origin.y.as_f32();
    let start_ms = st.end_ms - LIVE_STREAM_SPAN_MS;
    let x_abs = |t: f64| ox + left + (((t - start_ms) / LIVE_STREAM_SPAN_MS) as f32) * plot_w;
    let left_abs = ox + left;
    let right_abs = ox + right;
    let bottom_abs = oy + bottom;
    let plot_rect = Bounds {
        origin: point(px(left_abs), px(oy + top - 2.0)),
        size: size(px(plot_w), px(plot_h + 2.0)),
    };
    let hover_abs_x = st.hover_local_x.map(|lx| ox + lx);
    let mut heads: Vec<(f32, f32, Hsla)> = Vec::new();
    let mut hover_dots: Vec<(f32, f32, Hsla)> = Vec::new();

    window.with_content_mask(Some(ContentMask { bounds: plot_rect }), |window| {
        for (idx, s) in st.series.iter().enumerate() {
            let slice = stream_window_slice(&s.points, st.end_ms, LIVE_STREAM_SPAN_MS);
            if slice.len() < 2 {
                continue;
            }
            let color = hex_hsla(s.color_hex);
            let fill_alpha = if idx == 0 { 0.30 } else { 0.16 };
            let mut latest_head: Option<(f32, f32)> = None;

            for run in split_stream_runs(slice, LIVE_STREAM_GAP_MS) {
                if run.len() < 2 {
                    continue;
                }
                let pts: Vec<(f32, f32)> = run
                    .iter()
                    .map(|&(t, v)| (x_abs(t), oy + y_local(v).clamp(top - 40.0, bottom + 40.0)))
                    .collect();
                let segs = (pts.len() >= 3).then(|| monotone_cubic_segments(&pts));

                let mut stroke = PathBuilder::stroke(px(STROKE_WIDTH));
                let mut fill = PathBuilder::fill();
                stroke.move_to(point(px(pts[0].0), px(pts[0].1)));
                fill.move_to(point(px(pts[0].0), px(bottom_abs)));
                fill.line_to(point(px(pts[0].0), px(pts[0].1)));
                match segs.as_ref() {
                    Some(segs) => {
                        for seg in segs {
                            let to = point(px(seg.p1.0), px(seg.p1.1));
                            let c1 = point(px(seg.c1.0), px(seg.c1.1));
                            let c2 = point(px(seg.c2.0), px(seg.c2.1));
                            stroke.cubic_bezier_to(to, c1, c2);
                            fill.cubic_bezier_to(to, c1, c2);
                        }
                    }
                    None => {
                        for &(x, y) in &pts[1..] {
                            stroke.line_to(point(px(x), px(y)));
                            fill.line_to(point(px(x), px(y)));
                        }
                    }
                }
                let last_x = pts.last().map_or(right_abs, |p| p.0);
                fill.line_to(point(px(last_x), px(bottom_abs)));
                fill.close();

                if let Ok(path) = fill.build() {
                    window.paint_path(
                        path,
                        linear_gradient(
                            180.0,
                            linear_color_stop(color.opacity(fill_alpha), 0.0),
                            linear_color_stop(color.opacity(0.0), 1.0),
                        ),
                    );
                }
                if let Ok(path) = stroke.build() {
                    window.paint_path(path, color);
                }

                // Track leading edge on the rightmost visible run.
                let head_x = right_abs.min(last_x);
                if head_x >= left_abs - 1.0 && head_x <= right_abs + 1.0 {
                    let head_y = segs
                        .as_ref()
                        .and_then(|segs| eval_monotone_cubic(segs, head_x))
                        .or_else(|| pts.last().map(|p| p.1));
                    if let Some(hy) = head_y {
                        latest_head = Some((head_x, hy));
                    }
                }

                // Hover dot riding on the exact cubic curve at the cursor X.
                if let Some(hx) = hover_abs_x
                    && hx >= pts[0].0
                    && hx <= last_x
                {
                    let hy = segs
                        .as_ref()
                        .and_then(|segs| eval_monotone_cubic(segs, hx))
                        .or_else(|| {
                            let span_x = (pts[1].0 - pts[0].0).max(1e-4);
                            let t = ((hx - pts[0].0) / span_x).clamp(0.0, 1.0);
                            Some(pts[0].1 + (pts[1].1 - pts[0].1) * t)
                        });
                    if let Some(hy) = hy {
                        hover_dots.push((hx, hy, color));
                    }
                }
            }

            if st.show_head
                && let Some((hx, hy)) = latest_head
            {
                heads.push((hx, hy, color));
            }
        }
    });

    // Optional hover crosshair + highlight band + riding dots.
    if let Some(hx) = hover_abs_x
        && hx >= left_abs
        && hx <= right_abs
    {
        let band_w = 18.0_f32;
        window.paint_quad(fill(
            Bounds::new(
                point(px(hx - band_w), px(oy + top)),
                size(px(band_w * 2.0), px(plot_h)),
            ),
            muted_fg.opacity(0.06),
        ));
        window.paint_quad(fill(
            Bounds::new(point(px(hx - 0.5), px(oy + top)), size(px(1.0), px(plot_h))),
            muted_fg.opacity(0.45),
        ));
        for (dx, dy, color) in hover_dots {
            let halo = 7.0_f32;
            window.paint_quad(quad(
                Bounds::new(
                    point(px(dx - halo), px(dy - halo)),
                    size(px(halo * 2.0), px(halo * 2.0)),
                ),
                px(halo),
                color.opacity(0.24),
                px(0.0),
                color.opacity(0.0),
                BorderStyle::default(),
            ));
            let r = 3.5_f32;
            window.paint_quad(quad(
                Bounds::new(
                    point(px(dx - r), px(dy - r)),
                    size(px(r * 2.0), px(r * 2.0)),
                ),
                px(r),
                color,
                px(1.5),
                bg,
                BorderStyle::default(),
            ));
        }
    }

    // Breathing halo phase so the live leading edge feels alive without distracting motion.
    let pulse = if st.show_head {
        ((st.pulse_secs * 2.6).sin() * 0.5 + 0.5).clamp(0.0, 1.0)
    } else {
        0.0
    };
    for (hx, hy, color) in heads {
        let halo = 6.0_f32 + 2.6 * pulse;
        window.paint_quad(quad(
            Bounds::new(
                point(px(hx - halo), px(hy - halo)),
                size(px(halo * 2.0), px(halo * 2.0)),
            ),
            px(halo),
            color.opacity(0.14 + 0.14 * pulse),
            px(0.0),
            color.opacity(0.0),
            BorderStyle::default(),
        ));
        let r = 3.0_f32 + 0.4 * pulse;
        window.paint_quad(quad(
            Bounds::new(
                point(px(hx - r), px(hy - r)),
                size(px(r * 2.0), px(r * 2.0)),
            ),
            px(r),
            color,
            px(1.5),
            bg,
            BorderStyle::default(),
        ));
    }

    if st.animate {
        window.request_animation_frame();
    }
}
