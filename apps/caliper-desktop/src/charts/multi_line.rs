use crate::charts::tone_color;
use crate::charts::views::{PlotSlotView, cached_box_style};
use crate::ui::{Lang, caption, card, ellipsize, hex_hsla, swatch, t};
use caliper_view_logic::{
    MultiBatchLineChartModel, align_line_hover_slice_dense, direction_hint, format_axis_tick,
    monotone_cubic_segments, padded_linear_domain, tr, unit_label, workload_name,
};
use gpui_kit::component::plot::label::{TEXT_SIZE, measure_text_width};
use gpui_kit::component::plot::scale::{Scale, ScaleLinear};
use gpui_kit::component::plot::tooltip::{CrossLine, Dot, Tooltip, TooltipState};
use gpui_kit::component::plot::{
    AxisLabelSide, AxisText, Grid, IntoPlot, PathCaches, Plot, PlotAxis, ShapeKey,
};
use gpui_kit::component::*;
use gpui_kit::*;
use std::sync::Arc;

const PLOT_TOP_PAD: f32 = 14.0;
const PLOT_RIGHT_PAD: f32 = 18.0;
const X_AXIS_HEIGHT: f32 = 24.0;
const Y_TICK_COUNT: usize = 5;
const MIN_Y_GUTTER: f32 = 46.0;

#[derive(IntoPlot)]
pub struct MultiSeriesLinePlot {
    id: ElementId,
    model: Arc<MultiBatchLineChartModel>,
    dense_ys: Arc<[Vec<Option<f64>>]>,
    baseline_batch_id: Option<String>,
    model_rev: u64,
    y_domain: (f64, f64),
    y_ticks: Vec<(f64, SharedString)>,
    y_axis_gutter: f32,
    lang: Lang,
    smooth: bool,
    fill_area: bool,
    exact_y_domain: bool,
    live_tail_dot: bool,
}

impl MultiSeriesLinePlot {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        id: impl Into<ElementId>,
        model: Arc<MultiBatchLineChartModel>,
        dense_ys: Arc<[Vec<Option<f64>>]>,
        baseline_batch_id: Option<String>,
        model_rev: u64,
        lang: Lang,
        smooth: bool,
        fill_area: bool,
        exact_y_domain: bool,
        live_tail_dot: bool,
    ) -> Self {
        let clamp_zero = !(model.workload_id.starts_with("trend.") && model.unit_symbol == "%");
        let y_domain = if exact_y_domain
            && model.y_min.is_finite()
            && model.y_max.is_finite()
            && model.y_max > model.y_min
        {
            (model.y_min, model.y_max)
        } else {
            padded_linear_domain(model.y_min, model.y_max, 0.14, clamp_zero)
        };
        let (lo, hi) = y_domain;
        let steps = (Y_TICK_COUNT - 1) as f64;
        let y_ticks: Vec<(f64, SharedString)> = (0..Y_TICK_COUNT)
            .map(|i| {
                let val = hi - (hi - lo) * (i as f64 / steps);
                (val, SharedString::from(format_axis_tick(val)))
            })
            .collect();
        Self {
            id: id.into(),
            model,
            dense_ys,
            baseline_batch_id,
            model_rev,
            y_domain,
            y_ticks,
            y_axis_gutter: MIN_Y_GUTTER,
            lang,
            smooth,
            fill_area,
            exact_y_domain,
            live_tail_dot,
        }
    }

    fn plot_rect(&self, bounds: Bounds<Pixels>) -> (f32, f32, f32, f32) {
        let left = self.y_axis_gutter;
        let right = (bounds.size.width.as_f32() - PLOT_RIGHT_PAD).max(left + 10.0);
        let top = PLOT_TOP_PAD;
        let bottom = (bounds.size.height.as_f32() - X_AXIS_HEIGHT).max(top + 10.0);
        (left, right, top, bottom)
    }

    fn y_scale(&self, top: f32, bottom: f32) -> ScaleLinear<f64> {
        let (y_lo, y_hi) = self.y_domain;
        ScaleLinear::new([y_lo, y_hi], [bottom, top])
    }

    #[inline]
    fn x_at(&self, idx: usize, left: f32, plot_w: f32) -> f32 {
        let x_len = self.model.x_labels.len();
        if x_len <= 1 {
            left + plot_w * 0.5
        } else {
            left + (idx as f32 / (x_len - 1) as f32) * plot_w
        }
    }

    #[inline]
    fn nearest_x_index(&self, px_x: f32, left: f32, plot_w: f32) -> usize {
        let x_len = self.model.x_labels.len();
        if x_len <= 1 || plot_w <= 0.0 {
            0
        } else {
            let norm = ((px_x - left) / plot_w).clamp(0.0, 1.0);
            (norm * (x_len - 1) as f32).round() as usize
        }
    }
}

struct SeriesPathGeometry {
    x_len: usize,
    left: f32,
    plot_w: f32,
    bottom_abs: f32,
    origin_x: f32,
    origin_y: f32,
    smooth: bool,
}

/// Builds a stroke path (and optional vertical fill area path) over contiguous finite runs.
fn build_series_paths(
    row: &[Option<f64>],
    geom: &SeriesPathGeometry,
    y_scale: &ScaleLinear<f64>,
    want_fill: bool,
    stroke_width: f32,
) -> (Option<Path>, Option<Path>) {
    let mut runs: Vec<Vec<(f32, f32)>> = Vec::new();
    let mut current: Vec<(f32, f32)> = Vec::new();
    let denom = (geom.x_len.saturating_sub(1)).max(1) as f32;

    for (idx, val) in row.iter().enumerate() {
        if let Some(y_val) = val
            && let Some(y_local) = y_scale.tick(y_val)
        {
            let x_local = if geom.x_len <= 1 {
                geom.left + geom.plot_w * 0.5
            } else {
                geom.left + (idx as f32 / denom) * geom.plot_w
            };
            current.push((geom.origin_x + x_local, geom.origin_y + y_local));
        } else if !current.is_empty() {
            runs.push(std::mem::take(&mut current));
        }
    }
    if !current.is_empty() {
        runs.push(current);
    }

    let mut stroke_builder = PathBuilder::stroke(px(stroke_width));
    let mut has_stroke = false;
    let mut fill_builder = want_fill.then(PathBuilder::fill);
    let mut has_fill = false;

    for run in &runs {
        if run.len() < 2 {
            continue;
        }
        has_stroke = true;
        let first = run[0];
        stroke_builder.move_to(point(px(first.0), px(first.1)));
        if let Some(fb) = fill_builder.as_mut() {
            has_fill = true;
            fb.move_to(point(px(first.0), px(geom.bottom_abs)));
            fb.line_to(point(px(first.0), px(first.1)));
        }

        if geom.smooth && run.len() >= 3 {
            for seg in monotone_cubic_segments(run) {
                let to = point(px(seg.p1.0), px(seg.p1.1));
                let c1 = point(px(seg.c1.0), px(seg.c1.1));
                let c2 = point(px(seg.c2.0), px(seg.c2.1));
                stroke_builder.cubic_bezier_to(to, c1, c2);
                if let Some(fb) = fill_builder.as_mut() {
                    fb.cubic_bezier_to(to, c1, c2);
                }
            }
        } else {
            for &(x, y) in &run[1..] {
                let pt = point(px(x), px(y));
                stroke_builder.line_to(pt);
                if let Some(fb) = fill_builder.as_mut() {
                    fb.line_to(pt);
                }
            }
        }

        if let Some(fb) = fill_builder.as_mut()
            && let Some(&(last_x, _)) = run.last()
        {
            fb.line_to(point(px(last_x), px(geom.bottom_abs)));
            fb.close();
        }
    }

    let stroke_path = has_stroke.then(|| stroke_builder.build().ok()).flatten();
    let fill_path = fill_builder
        .filter(|_| has_fill)
        .and_then(|fb| fb.build().ok());
    (stroke_path, fill_path)
}

impl Plot for MultiSeriesLinePlot {
    fn prepaint(
        &mut self,
        _bounds: Bounds<Pixels>,
        window: &mut Window,
        _cx: &mut App,
    ) -> Vec<AnyElement> {
        let font_size = px(TEXT_SIZE);
        let max_w = self
            .y_ticks
            .iter()
            .map(|(_, label)| measure_text_width(label, font_size, window))
            .fold(0.0_f32, f32::max);
        self.y_axis_gutter = (max_w + 16.0).max(MIN_Y_GUTTER);
        vec![]
    }

    fn paint(&mut self, bounds: Bounds<Pixels>, window: &mut Window, cx: &mut App) {
        if self.model.x_labels.is_empty() || self.model.series.is_empty() {
            return;
        }
        let (left, right, top, bottom) = self.plot_rect(bounds);
        let plot_w = (right - left).max(1.0);
        let y_scale = self.y_scale(top, bottom);
        let chart_grid = cx.theme().chart_grid;
        let border = cx.theme().border;
        let muted_fg = cx.theme().muted_foreground;
        let bg = cx.theme().background;
        let panel_fill = cx.theme().muted.opacity(0.20);

        // Soft inset panel under the plot area gives curves a calm surface to read against.
        let panel_pad_y = 6.0_f32;
        window.paint_quad(quad(
            Bounds::new(
                bounds.origin + point(px(left), px((top - panel_pad_y).max(0.0))),
                size(px(plot_w), px((bottom - top + panel_pad_y * 2.0).max(1.0))),
            ),
            px(8.0),
            panel_fill,
            px(1.0),
            border.opacity(0.35),
            BorderStyle::default(),
        ));

        // Solid low-opacity horizontal hairlines (5 quads vs ~750 dashed quads per frame).
        let grid_ys: Vec<Pixels> = self
            .y_ticks
            .iter()
            .filter_map(|(v, _)| y_scale.tick(v).map(px))
            .collect();
        let grid_bounds = Bounds {
            origin: bounds.origin + point(px(left), px(0.0)),
            size: size(px(plot_w), px(bottom)),
        };
        Grid::new()
            .y(grid_ys)
            .stroke(chart_grid.opacity(0.45))
            .paint(&grid_bounds, window);

        // Highlight the 0% baseline reference line on signed delta trend charts.
        if self.y_domain.0 < 0.0
            && self.y_domain.1 > 0.0
            && let Some(y0) = y_scale.tick(&0.0)
        {
            window.paint_quad(fill(
                Bounds::new(
                    bounds.origin + point(px(left), px(y0 - 0.5)),
                    size(px(plot_w), px(1.0)),
                ),
                muted_fg.opacity(0.45),
            ));
        }

        // X and Y axes with O(1) index mapping (zero ScalePoint / Vec<String> clones).
        let x_len = self.model.x_labels.len();
        let stride = (x_len / 9).max(1);
        let x_axis_labels: Vec<AxisText> = self
            .model
            .x_labels
            .iter()
            .enumerate()
            .filter(|(i, _)| i % stride == 0 || *i + 1 == x_len)
            .map(|(i, lbl)| {
                let tick = self.x_at(i, 0.0, plot_w);
                let align = if i == 0 {
                    TextAlign::Left
                } else if i + 1 == x_len {
                    TextAlign::Right
                } else {
                    TextAlign::Center
                };
                AxisText::new(lbl.clone(), px(tick), muted_fg).align(align)
            })
            .collect();
        let x_axis_bounds = Bounds {
            origin: bounds.origin + point(px(left), px(0.0)),
            size: size(px(plot_w), bounds.size.height),
        };
        PlotAxis::new()
            .stroke(border)
            .x(px(bottom))
            .x_label(x_axis_labels)
            .paint(&x_axis_bounds, window, cx);

        let y_axis_labels: Vec<AxisText> = self
            .y_ticks
            .iter()
            .filter_map(|(v, lbl)| {
                let tick = y_scale.tick(v)?;
                Some(AxisText::new(lbl.clone(), px(tick), muted_fg).align(TextAlign::Right))
            })
            .collect();
        PlotAxis::new()
            .stroke(border)
            .y(px(left))
            .y_axis(false)
            .y_label_side(AxisLabelSide::Start)
            .y_label(y_axis_labels)
            .paint(&bounds, window, cx);

        // Cached tessellated stroke + optional gradient fill paths (zero tessellation on hover).
        let origin_x = bounds.origin.x.as_f32();
        let origin_y = bounds.origin.y.as_f32();
        let bottom_abs = origin_y + bottom;
        let show_dots = !self.live_tail_dot && x_len <= 16;

        let geom = SeriesPathGeometry {
            x_len,
            left,
            plot_w,
            bottom_abs,
            origin_x,
            origin_y,
            smooth: self.smooth,
        };
        let caches = PathCaches::for_paint("caliper-line-paths", window, cx);
        caches.update(cx, |caches, _| {
            for (s_idx, series) in self.model.series.iter().enumerate() {
                let Some(row) = self.dense_ys.get(s_idx) else {
                    continue;
                };
                let stroke = hex_hsla(series.color_hex);
                let key = ShapeKey::new((
                    self.model_rev,
                    s_idx,
                    self.smooth,
                    self.fill_area,
                    self.exact_y_domain,
                    plot_w.to_bits(),
                    bottom.to_bits(),
                    self.y_axis_gutter.to_bits(),
                ))
                .finish();

                let fill_path = self.fill_area.then(|| {
                    let fill_key = ShapeKey::new(("fill", &key)).finish();
                    caches.slot(s_idx * 3).get(fill_key, bounds.origin, || {
                        build_series_paths(row, &geom, &y_scale, true, 2.0).1
                    })
                });
                let stroke_path = caches.slot(s_idx * 3 + 1).get(key, bounds.origin, || {
                    build_series_paths(row, &geom, &y_scale, false, 2.0).0
                });
                let glow_key = ShapeKey::new(("glow", &key)).finish();
                let glow_path = caches.slot(s_idx * 3 + 2).get(glow_key, bounds.origin, || {
                    build_series_paths(row, &geom, &y_scale, false, 6.0).0
                });

                if let Some(Some(fp)) = fill_path {
                    let gradient = linear_gradient(
                        180.0,
                        linear_color_stop(stroke.opacity(0.24), 0.0),
                        linear_color_stop(stroke.opacity(0.0), 1.0),
                    );
                    window.paint_path(fp, gradient);
                }

                if let Some(gp) = glow_path {
                    window.paint_path(gp, stroke.opacity(0.16));
                }

                if let Some(sp) = stroke_path {
                    window.paint_path(sp, stroke);
                }

                if self.live_tail_dot
                    && let Some((last_idx, last_val)) = row
                        .iter()
                        .enumerate()
                        .rev()
                        .find_map(|(i, v)| v.map(|yv| (i, yv)))
                    && let Some(py_local) = y_scale.tick(&last_val)
                {
                    let px_local = self.x_at(last_idx, left, plot_w);
                    let halo_r = 7.0_f32;
                    window.paint_quad(quad(
                        Bounds::new(
                            bounds.origin + point(px(px_local - halo_r), px(py_local - halo_r)),
                            size(px(halo_r * 2.0), px(halo_r * 2.0)),
                        ),
                        px(halo_r),
                        stroke.opacity(0.22),
                        px(0.0),
                        stroke.opacity(0.0),
                        BorderStyle::default(),
                    ));
                    let r = 3.5_f32;
                    window.paint_quad(quad(
                        Bounds::new(
                            bounds.origin + point(px(px_local - r), px(py_local - r)),
                            size(px(r * 2.0), px(r * 2.0)),
                        ),
                        px(r),
                        stroke,
                        px(1.5),
                        bg,
                        BorderStyle::default(),
                    ));
                }

                if show_dots {
                    let r = 3.0_f32;
                    for (idx, val) in row.iter().enumerate() {
                        if let Some(yv) = val
                            && let Some(py_local) = y_scale.tick(yv)
                        {
                            let px_local = self.x_at(idx, left, plot_w);
                            let halo_r = r + 2.5;
                            window.paint_quad(quad(
                                Bounds::new(
                                    bounds.origin
                                        + point(px(px_local - halo_r), px(py_local - halo_r)),
                                    size(px(halo_r * 2.0), px(halo_r * 2.0)),
                                ),
                                px(halo_r),
                                stroke.opacity(0.14),
                                px(0.0),
                                stroke.opacity(0.0),
                                BorderStyle::default(),
                            ));
                            window.paint_quad(quad(
                                Bounds::new(
                                    bounds.origin + point(px(px_local - r), px(py_local - r)),
                                    size(px(r * 2.0), px(r * 2.0)),
                                ),
                                px(r),
                                stroke,
                                px(1.4),
                                bg,
                                BorderStyle::default(),
                            ));
                        }
                    }
                }
            }
        });
    }

    fn id(&self) -> Option<ElementId> {
        Some(self.id.clone())
    }

    fn tooltip_state(
        &self,
        position: Point<Pixels>,
        bounds: Bounds<Pixels>,
        _cx: &App,
    ) -> Option<TooltipState> {
        if self.model.x_labels.is_empty() || self.model.series.is_empty() {
            return None;
        }
        let (left, right, top, bottom) = self.plot_rect(bounds);
        let px_x = position.x.as_f32();
        let px_y = position.y.as_f32();
        if px_x < left - 6.0 || px_x > right + 6.0 || px_y < top - 6.0 || px_y > bottom + 6.0 {
            return None;
        }

        let plot_w = (right - left).max(1.0);
        let index = self.nearest_x_index(px_x, left, plot_w);
        let x_tick = self.x_at(index, left, plot_w);
        let y_scale = self.y_scale(top, bottom);

        let mut dots = Vec::with_capacity(self.model.series.len());
        for s_idx in 0..self.model.series.len() {
            if let Some(y_val) = self
                .dense_ys
                .get(s_idx)
                .and_then(|row| row.get(index).copied().flatten())
                && let Some(y_tick) = y_scale.tick(&y_val)
            {
                dots.push(point(px(x_tick), px(y_tick)));
            }
        }
        if dots.is_empty() {
            return None;
        }

        Some(TooltipState::new(
            index,
            point(px(x_tick), position.y),
            dots,
        ))
    }

    fn tooltip(
        &self,
        state: &TooltipState,
        cursor: Point<Pixels>,
        bounds: Bounds<Pixels>,
        _window: &mut Window,
        cx: &mut App,
    ) -> Option<AnyElement> {
        let slice = align_line_hover_slice_dense(
            &self.model,
            &self.dense_ys,
            state.index,
            self.baseline_batch_id.as_deref(),
            self.lang,
        )?;
        let (_, _, top, bottom) = self.plot_rect(bounds);
        let dot_stroke = cx.theme().background;

        let hover_dots = state
            .dots
            .iter()
            .zip(slice.entries.iter())
            .map(|(pt, entry)| {
                Dot::new(*pt)
                    .size(px(8.0))
                    .halo(px(18.0))
                    .stroke(dot_stroke)
                    .fill(hex_hsla(entry.color_hex))
            });

        let mut tooltip = Tooltip::new(cursor, bounds.size)
            .gap(px(10.0))
            .cross_line(CrossLine::new(state.cross_line).span(top, (bottom - top).max(1.0)))
            .dots(hover_dots)
            .title(format!(
                "{} ({})",
                slice.x_label,
                unit_label(self.lang, &self.model.unit_symbol)
            ));

        for entry in &slice.entries {
            let value_label = match &entry.delta_text {
                Some(delta) => format!("{}  ({delta})", entry.value_text),
                None => entry.value_text.clone(),
            };
            tooltip = tooltip
                .row(
                    hex_hsla(entry.color_hex),
                    short_batch_label_owned(&entry.batch_label),
                    value_label,
                )
                .value_color(tone_color(entry.delta_tone, cx));
        }

        Some(tooltip.into_any_element())
    }
}

fn short_batch_label_owned(label: &str) -> String {
    ellipsize(label, 24)
}

/// One concise key metric per series (localized), shown inline in the legend.
fn series_key_metric(
    lang: Lang,
    series: &caliper_view_logic::LineChartSeries,
    unit: &str,
) -> Option<String> {
    if let Some(mp) = series.extra_metrics.get("mp_ratio") {
        return Some(format!("{} {mp:.1}x", t(lang, "Scaling")));
    }
    if let Some(dram) = series.extra_metrics.get("dram_256mib_ns") {
        return Some(format!("DRAM {dram:.1} ns"));
    }
    if let Some(tti) = series.extra_metrics.get("thermal_throttle_index_pct") {
        return Some(format!("{} {tti:+.1}%", t(lang, "Decay")));
    }
    if let Some(peak) = series.extra_metrics.get("peak") {
        return Some(format!("{} {peak:.1} {unit}", t(lang, "Peak")));
    }
    None
}

/// Renders the overlaid multi-batch line chart card with a `.cached(...)` isolated plot slot.
pub fn render_multi_line_card(
    lang: Lang,
    model: &MultiBatchLineChartModel,
    plot_view: Entity<PlotSlotView>,
    plot_height: f32,
    pickers: Div,
    cx: &App,
) -> impl IntoElement {
    let theme = cx.theme();
    let unit = unit_label(lang, &model.unit_symbol);
    let mut legend = div().h_flex().gap_4().flex_wrap().items_center();
    for series in &model.series {
        let mut item = div()
            .h_flex()
            .items_center()
            .gap_1p5()
            .text_xs()
            .child(swatch(series.color_hex, 8.0))
            .child(
                div()
                    .text_color(theme.muted_foreground)
                    .child(ellipsize(&series.batch_label, 28)),
            );
        if let Some(metric) = series_key_metric(lang, series, &unit) {
            item = item.child(div().text_color(theme.foreground).child(metric));
        }
        legend = legend.child(item);
    }

    let header = div()
        .h_flex()
        .items_center()
        .justify_between()
        .gap_3()
        .child(
            div()
                .h_flex()
                .items_baseline()
                .gap_2()
                .child(
                    div()
                        .text_sm()
                        .font_medium()
                        .text_color(theme.foreground)
                        .child(if model.workload_id.starts_with("trend.") {
                            tr(lang, &model.title).to_string()
                        } else {
                            workload_name(lang, &model.workload_id, &model.title).to_string()
                        }),
                )
                .child(caption(unit.clone(), cx)),
        )
        .child(caption(t(lang, direction_hint(model.direction)), cx));

    card(cx)
        .child(pickers)
        .child(header)
        .child(legend)
        .child(plot_view.cached(cached_box_style(None, plot_height)))
}
