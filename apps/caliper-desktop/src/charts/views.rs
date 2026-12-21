//! Isolated GPUI views for plots, live run progress, and KPI sparklines.
//!
//! Hosting plots inside dedicated [`PlotSlotView`] entities embedded via `.cached(...)` ensures
//! that 60-240 Hz `PlotElement` hover/spring notifications only re-render the leaf plot view
//! instead of repainting the sidebar, title bar, batch chips, or composite tiles.

use crate::app::{Notice, NoticeTone};
use crate::charts::efficiency_scatter::EfficiencyScatterPlot;
use crate::charts::multi_line::MultiSeriesLinePlot;
use crate::ui::{Lang, card, hex_hsla};
use caliper_view_logic::{
    DashboardProgress, EfficiencyScatterModel, MultiBatchLineChartModel, RadarAxis, ScatterXAxis,
    monotone_cubic_segments,
};
use gpui_kit::component::chart::RadarChart;
use gpui_kit::component::progress::Progress;
use gpui_kit::component::*;
use gpui_kit::*;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::sync::Arc;

/// Returns a definite-size [`StyleRefinement`] required by GPUI's `Entity::cached(...)`.
///
/// Caching skips content measurement, so callers always supply an explicit height and either a
/// fixed width (`Some(px)`) or `100%` container width (`None`).
pub fn cached_box_style(width: Option<f32>, height: f32) -> StyleRefinement {
    let mut style = StyleRefinement::default();
    style.size.width = Some(match width {
        Some(w) => px(w).into(),
        None => relative(1.0).into(),
    });
    style.size.height = Some(px(height).into());
    style
}

fn hash_str(s: &str) -> u64 {
    let mut h = DefaultHasher::new();
    s.hash(&mut h);
    h.finish()
}

/// Content rendered inside a [`PlotSlotView`].
#[derive(Clone, Default)]
pub enum PlotSlot {
    #[default]
    Empty,
    MultiLine {
        id: SharedString,
        model: Arc<MultiBatchLineChartModel>,
        dense_ys: Arc<[Vec<Option<f64>>]>,
        baseline_batch_id: Option<String>,
        lang: Lang,
        model_rev: u64,
        height: f32,
        smooth: bool,
        fill_area: bool,
        exact_y_domain: bool,
        live_tail_dot: bool,
    },
    Scatter {
        id: SharedString,
        model: Arc<EfficiencyScatterModel>,
        x_axis: ScatterXAxis,
        lang: Lang,
        height: f32,
    },
    Radar {
        axes: Arc<[RadarAxis]>,
        batch_labels: Arc<[String]>,
        batch_colors: Arc<[u32]>,
        outer_radius: f32,
        width: f32,
        height: f32,
    },
}

/// Compact invalidation key for [`PlotSlotView`] (includes theme polarity so Dark/Light flips
/// immediately invalidate the cached GPUI display list).
#[derive(Clone, Copy, PartialEq, Eq, Default)]
pub struct PlotSlotKey {
    pub kind: u8,
    pub rev: u64,
    pub id_hash: u64,
    pub width_bits: u32,
    pub height_bits: u32,
    pub radius_bits: u32,
    pub lang: Lang,
    pub is_dark: bool,
    pub flags: u8,
}

impl PlotSlotKey {
    pub fn empty(is_dark: bool) -> Self {
        Self {
            kind: 0,
            is_dark,
            ..Default::default()
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn multi_line(
        id: &str,
        rev: u64,
        height: f32,
        lang: Lang,
        is_dark: bool,
        smooth: bool,
        fill_area: bool,
        exact_y_domain: bool,
        live_tail_dot: bool,
    ) -> Self {
        Self {
            kind: 1,
            rev,
            id_hash: hash_str(id),
            width_bits: 0,
            height_bits: height.to_bits(),
            radius_bits: 0,
            lang,
            is_dark,
            flags: (smooth as u8)
                | ((fill_area as u8) << 1)
                | ((exact_y_domain as u8) << 2)
                | ((live_tail_dot as u8) << 3),
        }
    }

    pub fn scatter(
        id: &str,
        rev: u64,
        x_axis: ScatterXAxis,
        height: f32,
        lang: Lang,
        is_dark: bool,
    ) -> Self {
        Self {
            kind: 2,
            rev,
            id_hash: hash_str(id),
            width_bits: 0,
            height_bits: height.to_bits(),
            radius_bits: 0,
            lang,
            is_dark,
            flags: match x_axis {
                ScatterXAxis::AvgPowerW => 0,
                ScatterXAxis::PeakTempC => 1,
            },
        }
    }

    pub fn radar(
        rev: u64,
        width: f32,
        height: f32,
        outer_radius: f32,
        lang: Lang,
        is_dark: bool,
    ) -> Self {
        Self {
            kind: 3,
            rev,
            id_hash: 0,
            width_bits: width.to_bits(),
            height_bits: height.to_bits(),
            radius_bits: outer_radius.to_bits(),
            lang,
            is_dark,
            flags: 0,
        }
    }
}

/// Isolated GPUI view that hosts a single interactive plot inside a `.cached(...)` boundary.
pub struct PlotSlotView {
    key: PlotSlotKey,
    slot: PlotSlot,
}

impl PlotSlotView {
    pub fn new() -> Self {
        Self {
            key: PlotSlotKey::default(),
            slot: PlotSlot::Empty,
        }
    }

    /// Updates the slot only when `key` has changed, avoiding redundant cached-view invalidations.
    pub fn set_slot(&mut self, key: PlotSlotKey, slot: PlotSlot, cx: &mut Context<Self>) {
        if self.key == key {
            return;
        }
        self.key = key;
        self.slot = slot;
        cx.notify();
    }
}

impl Render for PlotSlotView {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        match &self.slot {
            PlotSlot::Empty => div().size_full().into_any_element(),
            PlotSlot::MultiLine {
                id,
                model,
                dense_ys,
                baseline_batch_id,
                lang,
                model_rev,
                height,
                smooth,
                fill_area,
                exact_y_domain,
                live_tail_dot,
            } => {
                let plot = MultiSeriesLinePlot::new(
                    id.clone(),
                    Arc::clone(model),
                    Arc::clone(dense_ys),
                    baseline_batch_id.clone(),
                    *model_rev,
                    *lang,
                    *smooth,
                    *fill_area,
                    *exact_y_domain,
                    *live_tail_dot,
                );
                div().w_full().h(px(*height)).child(plot).into_any_element()
            }
            PlotSlot::Scatter {
                id,
                model,
                x_axis,
                lang,
                height,
            } => {
                let plot =
                    EfficiencyScatterPlot::new(id.clone(), Arc::clone(model), *x_axis, *lang);
                div().w_full().h(px(*height)).child(plot).into_any_element()
            }
            PlotSlot::Radar {
                axes,
                batch_labels,
                batch_colors,
                outer_radius,
                width,
                height,
            } => {
                let mut chart = RadarChart::new(axes.to_vec())
                    .id("capability-radar-chart")
                    .appear(false)
                    .max_value(100.0_f64)
                    .outer_radius(*outer_radius)
                    .grid(true)
                    .grid_levels(4)
                    .dot()
                    .label(|axis: &RadarAxis| axis.axis_label.clone())
                    .tooltip_value(|_, _, val| format!("{val:.0} / 100").into());

                for (idx, label) in batch_labels.iter().enumerate() {
                    let color = hex_hsla(batch_colors[idx]);
                    chart = chart
                        .value(move |axis: &RadarAxis| {
                            axis.batch_values.get(idx).copied().unwrap_or(0.0)
                        })
                        .stroke(color)
                        .fill(color.opacity(0.14))
                        .name(label.clone());
                }

                div()
                    .w(px(*width))
                    .h(px(*height))
                    .overflow_hidden()
                    .child(chart)
                    .into_any_element()
            }
        }
    }
}

/// Snapshot rendered by [`LiveProgressView`], updated by the 1 Hz elapsed ticker and run events.
#[derive(Clone, PartialEq)]
pub struct LiveProgressState {
    pub lang: Lang,
    pub is_dark: bool,
    pub progress: DashboardProgress,
    pub strategy_text: String,
    pub run_notices: Vec<Notice>,
}

/// Isolated GPUI view for the Run Dashboard progress card so 1 Hz elapsed ticks only update this
/// card without invalidating the live telemetry plot or outer page shell.
pub struct LiveProgressView {
    state: Option<LiveProgressState>,
}

impl LiveProgressView {
    pub fn new() -> Self {
        Self { state: None }
    }

    pub fn set_state(&mut self, next: LiveProgressState, cx: &mut Context<Self>) {
        if self.state.as_ref() == Some(&next) {
            return;
        }
        self.state = Some(next);
        cx.notify();
    }
}

impl Render for LiveProgressView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(ref st) = self.state else {
            return div().into_any_element();
        };
        let lang = st.lang;
        let theme = cx.theme();
        let progress = &st.progress;

        let mut meta = div().h_flex().flex_wrap().items_center().gap_3().text_xs();
        meta = meta.child(
            div()
                .text_color(theme.muted_foreground)
                .child(st.strategy_text.clone()),
        );
        if let Some(ref pass_lbl) = progress.pass_label {
            meta = meta.child(
                div()
                    .font_medium()
                    .text_color(theme.foreground)
                    .child(pass_lbl.clone()),
            );
        }
        if !progress.step_label.is_empty() {
            meta = meta.child(
                div()
                    .text_color(theme.muted_foreground)
                    .child(progress.step_label.clone()),
            );
        }
        meta = meta.child(
            div()
                .font_medium()
                .text_color(theme.foreground)
                .child(progress.time_label.clone()),
        );
        if let Some(ref rem) = progress.remaining_label {
            meta = meta.child(div().text_color(theme.muted_foreground).child(rem.clone()));
        }

        let mut body = card(cx)
            .gap_3()
            .child(
                div()
                    .h_flex()
                    .flex_wrap()
                    .items_center()
                    .justify_between()
                    .gap_3()
                    .child(
                        div()
                            .text_sm()
                            .font_semibold()
                            .text_color(theme.foreground)
                            .child(progress.status_text.clone()),
                    )
                    .child(meta),
            )
            .child(Progress::new("dash-progress-bar").value(progress.percent));

        for notice in &st.run_notices {
            let color = match notice.tone {
                NoticeTone::Error => theme.danger,
                NoticeTone::Warning => theme.warning,
                NoticeTone::Success => theme.success,
                NoticeTone::Info => theme.muted_foreground,
            };
            body = body.child(div().text_xs().text_color(color).child(notice.render(lang)));
        }
        body.into_any_element()
    }
}

/// Compact, zero-listener multi-channel trend sparkline painted directly with Fritsch-Carlson
/// monotone cubic paths, subtle vertical gradient fill, and a stabilized Y-axis domain so 0.5 s
/// KPI cards stay calm and proportional across all 4 sensor dimensions.
pub fn render_multi_sparkline(
    series: Vec<(Vec<f64>, u32)>,
    y_domain: (f64, f64),
    height: f32,
) -> impl IntoElement {
    canvas(
        |_, _, _| (),
        move |bounds, (), window, _cx| {
            let w = bounds.size.width.as_f32();
            let h = bounds.size.height.as_f32();
            if w <= 2.0 || h <= 2.0 || series.is_empty() {
                return;
            }
            let (lo, hi) =
                if y_domain.0.is_finite() && y_domain.1.is_finite() && y_domain.1 > y_domain.0 {
                    y_domain
                } else {
                    let mut min_v = f64::INFINITY;
                    let mut max_v = f64::NEG_INFINITY;
                    for (vals, _) in &series {
                        for &v in vals {
                            if v.is_finite() {
                                min_v = min_v.min(v);
                                max_v = max_v.max(v);
                            }
                        }
                    }
                    if !min_v.is_finite() || !max_v.is_finite() {
                        return;
                    }
                    let span = (max_v - min_v).abs();
                    let pad = if span > 1e-4 {
                        span * 0.12
                    } else {
                        (max_v.abs() * 0.1).max(1.0)
                    };
                    (min_v - pad, max_v + pad)
                };
            let inv_span = 1.0 / (hi - lo).max(1e-6);

            let ox = bounds.origin.x.as_f32();
            let oy = bounds.origin.y.as_f32();
            let pad_y = 3.0_f32;
            let usable_h = (h - pad_y * 2.0).max(1.0);
            let bottom_y = oy + h;

            for (idx, (values, color_hex)) in series.iter().enumerate() {
                if values.len() < 2 {
                    continue;
                }
                let stroke = hex_hsla(*color_hex);
                let denom = (values.len() - 1) as f32;
                let pts: Vec<(f32, f32)> = values
                    .iter()
                    .enumerate()
                    .map(|(i, &v)| {
                        let x = ox + (i as f32 / denom) * w;
                        let norm = ((v - lo) * inv_span).clamp(0.0, 1.0) as f32;
                        let y = oy + pad_y + (1.0 - norm) * usable_h;
                        (x, y)
                    })
                    .collect();

                let mut fill_builder = PathBuilder::fill();
                fill_builder.move_to(point(px(pts[0].0), px(bottom_y)));
                fill_builder.line_to(point(px(pts[0].0), px(pts[0].1)));

                let mut stroke_builder = PathBuilder::stroke(px(1.5));
                stroke_builder.move_to(point(px(pts[0].0), px(pts[0].1)));

                if pts.len() >= 3 {
                    for seg in monotone_cubic_segments(&pts) {
                        let to = point(px(seg.p1.0), px(seg.p1.1));
                        let c1 = point(px(seg.c1.0), px(seg.c1.1));
                        let c2 = point(px(seg.c2.0), px(seg.c2.1));
                        stroke_builder.cubic_bezier_to(to, c1, c2);
                        fill_builder.cubic_bezier_to(to, c1, c2);
                    }
                } else {
                    for &(x, y) in &pts[1..] {
                        let pt = point(px(x), px(y));
                        stroke_builder.line_to(pt);
                        fill_builder.line_to(pt);
                    }
                }

                if let Some(&(last_x, last_y)) = pts.last() {
                    fill_builder.line_to(point(px(last_x), px(bottom_y)));
                    fill_builder.close();

                    let fill_opacity = if idx == 0 { 0.20 } else { 0.11 };
                    if let Ok(path) = fill_builder.build() {
                        let gradient = linear_gradient(
                            180.0,
                            linear_color_stop(stroke.opacity(fill_opacity), 0.0),
                            linear_color_stop(stroke.opacity(0.0), 1.0),
                        );
                        window.paint_path(path, gradient);
                    }
                    if let Ok(path) = stroke_builder.build() {
                        window.paint_path(path, stroke);
                    }
                    // Crisp live leading-edge dot.
                    let r = 2.0_f32;
                    window.paint_quad(quad(
                        Bounds::new(
                            point(px(last_x - r), px(last_y - r)),
                            size(px(r * 2.0), px(r * 2.0)),
                        ),
                        px(r),
                        stroke,
                        px(0.0),
                        stroke,
                        BorderStyle::default(),
                    ));
                }
            }
        },
    )
    .w_full()
    .h(px(height))
}
