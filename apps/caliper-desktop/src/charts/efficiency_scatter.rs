use crate::charts::views::{PlotSlotView, cached_box_style};
use crate::charts::{render_batch_legend, tone_color};
use crate::ui::{Lang, caption, card, ellipsize, hex_hsla, t};
use caliper_view_logic::{
    EfficiencyScatterModel, ScatterLabelAlign, ScatterXAxis, format_axis_tick,
    format_scatter_tooltip_rows, padded_linear_domain, place_scatter_labels, workload_name,
};
use gpui_kit::component::plot::label::{PlotLabel, TEXT_SIZE, Text, measure_text_width};
use gpui_kit::component::plot::scale::{Scale, ScaleLinear};
use gpui_kit::component::plot::tooltip::{CrossLine, Dot, Tooltip, TooltipState};
use gpui_kit::component::plot::{AxisLabelSide, AxisText, Grid, IntoPlot, Plot, PlotAxis};
use gpui_kit::component::*;
use gpui_kit::*;
use std::sync::Arc;

const PLOT_TOP_PAD: f32 = 16.0;
const PLOT_RIGHT_PAD: f32 = 24.0;
const X_AXIS_HEIGHT: f32 = 26.0;
const TICK_COUNT: usize = 5;
const MIN_Y_GUTTER: f32 = 52.0;
const DOT_DIAMETER: f32 = 12.0;
const SNAP_RADIUS_PX: f32 = 64.0;

#[derive(IntoPlot)]
pub struct EfficiencyScatterPlot {
    id: ElementId,
    model: Arc<EfficiencyScatterModel>,
    plottable: Vec<(usize, f64, f64)>,
    domains: Option<((f64, f64), (f64, f64))>,
    x_ticks: Vec<(f64, SharedString)>,
    y_ticks: Vec<(f64, SharedString)>,
    y_axis_gutter: f32,
    lang: Lang,
}

impl EfficiencyScatterPlot {
    pub fn new(
        id: impl Into<ElementId>,
        model: Arc<EfficiencyScatterModel>,
        x_axis: ScatterXAxis,
        lang: Lang,
    ) -> Self {
        let plottable: Vec<(usize, f64, f64)> = model
            .points
            .iter()
            .enumerate()
            .filter_map(|(idx, pt)| {
                let x = x_axis.extract(pt)?;
                (x.is_finite() && pt.normalized_score.is_finite()).then_some((
                    idx,
                    x,
                    pt.normalized_score,
                ))
            })
            .collect();

        let domains = if plottable.is_empty() {
            None
        } else {
            let mut x_lo = f64::INFINITY;
            let mut x_hi = f64::NEG_INFINITY;
            let mut y_lo = f64::INFINITY;
            let mut y_hi = f64::NEG_INFINITY;
            for &(_, x, y) in &plottable {
                x_lo = x_lo.min(x);
                x_hi = x_hi.max(x);
                y_lo = y_lo.min(y);
                y_hi = y_hi.max(y);
            }
            Some((
                padded_linear_domain(x_lo, x_hi, 0.18, false),
                padded_linear_domain(y_lo, y_hi, 0.18, false),
            ))
        };

        let (x_ticks, y_ticks) = match domains {
            Some(((x_lo, x_hi), (y_lo, y_hi))) => (
                Self::build_ticks(x_lo, x_hi, x_axis.unit_symbol()),
                Self::build_ticks(y_lo, y_hi, ""),
            ),
            None => (Vec::new(), Vec::new()),
        };

        Self {
            id: id.into(),
            model,
            plottable,
            domains,
            x_ticks,
            y_ticks,
            y_axis_gutter: MIN_Y_GUTTER,
            lang,
        }
    }

    fn plot_rect(&self, bounds: Bounds<Pixels>) -> (f32, f32, f32, f32) {
        let left = self.y_axis_gutter;
        let right = (bounds.size.width.as_f32() - PLOT_RIGHT_PAD).max(left + 10.0);
        let top = PLOT_TOP_PAD;
        let bottom = (bounds.size.height.as_f32() - X_AXIS_HEIGHT).max(top + 10.0);
        (left, right, top, bottom)
    }

    fn build_ticks(lo: f64, hi: f64, suffix: &str) -> Vec<(f64, SharedString)> {
        let steps = (TICK_COUNT - 1) as f64;
        (0..TICK_COUNT)
            .map(|i| {
                let v = lo + (hi - lo) * (i as f64 / steps);
                let label = if suffix.is_empty() {
                    format_axis_tick(v)
                } else {
                    format!("{}{suffix}", format_axis_tick(v))
                };
                (v, SharedString::from(label))
            })
            .collect()
    }
}

impl Plot for EfficiencyScatterPlot {
    fn prepaint(
        &mut self,
        _bounds: Bounds<Pixels>,
        window: &mut Window,
        _cx: &mut App,
    ) -> Vec<AnyElement> {
        if self.y_ticks.is_empty() {
            return vec![];
        }
        let font_size = px(TEXT_SIZE);
        let max_w = self
            .y_ticks
            .iter()
            .map(|(_, lbl)| measure_text_width(lbl, font_size, window))
            .fold(0.0_f32, f32::max);
        self.y_axis_gutter = (max_w + 18.0).max(MIN_Y_GUTTER);
        vec![]
    }

    fn paint(&mut self, bounds: Bounds<Pixels>, window: &mut Window, cx: &mut App) {
        let Some(((x_lo, x_hi), (y_lo, y_hi))) = self.domains else {
            return;
        };
        let (left, right, top, bottom) = self.plot_rect(bounds);
        let plot_w = (right - left).max(1.0);
        let plot_h = (bottom - top).max(1.0);
        let x_scale = ScaleLinear::new([x_lo, x_hi], [left, right]);
        let y_scale = ScaleLinear::new([y_lo, y_hi], [bottom, top]);
        let chart_grid = cx.theme().chart_grid;
        let border = cx.theme().border;
        let muted_fg = cx.theme().muted_foreground;
        let fg = cx.theme().foreground;
        let bg = cx.theme().background;
        let success = cx.theme().success;
        let panel_fill = cx.theme().muted.opacity(0.20);

        // Soft inset panel under the plot area.
        let panel_pad_y = 6.0_f32;
        window.paint_quad(quad(
            Bounds::new(
                bounds.origin + point(px(left), px((top - panel_pad_y).max(0.0))),
                size(px(plot_w), px((plot_h + panel_pad_y * 2.0).max(1.0))),
            ),
            px(8.0),
            panel_fill,
            px(1.0),
            border.opacity(0.35),
            BorderStyle::default(),
        ));

        // Top-left sweet spot quadrant shading (lower power/temp + higher score).
        let sweet_bounds = Bounds::new(
            bounds.origin + point(px(left), px(top)),
            size(px(plot_w * 0.5), px(plot_h * 0.5)),
        );
        window.paint_quad(quad(
            sweet_bounds,
            px(6.0),
            success.opacity(0.07),
            px(1.0),
            success.opacity(0.16),
            BorderStyle::default(),
        ));

        // Faint quadrant guides split the field into efficiency zones.
        let mid_x = left + plot_w * 0.5;
        let mid_y = top + plot_h * 0.5;
        window.paint_quad(fill(
            Bounds::new(
                bounds.origin + point(px(mid_x), px(top)),
                size(px(1.0), px(plot_h)),
            ),
            border.opacity(0.45),
        ));
        window.paint_quad(fill(
            Bounds::new(
                bounds.origin + point(px(left), px(mid_y)),
                size(px(plot_w), px(1.0)),
            ),
            border.opacity(0.45),
        ));

        // Solid low-opacity grid lines (~10 quads instead of ~1,200 dashed quads).
        let grid_xs: Vec<Pixels> = self
            .x_ticks
            .iter()
            .filter_map(|(v, _)| x_scale.tick(v).map(|x| px(x - left)))
            .collect();
        let grid_ys: Vec<Pixels> = self
            .y_ticks
            .iter()
            .filter_map(|(v, _)| y_scale.tick(v).map(|y| px(y - top)))
            .collect();
        let grid_bounds = Bounds::new(
            bounds.origin + point(px(left), px(top)),
            size(px(plot_w), px(plot_h)),
        );
        Grid::new()
            .x(grid_xs)
            .y(grid_ys)
            .stroke(chart_grid.opacity(0.45))
            .paint(&grid_bounds, window);

        // X and Y axes.
        let x_axis_labels: Vec<AxisText> = self
            .x_ticks
            .iter()
            .enumerate()
            .filter_map(|(i, (v, lbl))| {
                let tick = x_scale.tick(v)? - left;
                let align = if i == 0 {
                    TextAlign::Left
                } else if i + 1 == self.x_ticks.len() {
                    TextAlign::Right
                } else {
                    TextAlign::Center
                };
                Some(AxisText::new(lbl.clone(), px(tick), muted_fg).align(align))
            })
            .collect();
        let x_axis_bounds = Bounds::new(
            bounds.origin + point(px(left), px(0.0)),
            size(px(plot_w), bounds.size.height),
        );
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
            .y_axis(true)
            .y_label_side(AxisLabelSide::Start)
            .y_label(y_axis_labels)
            .paint(&bounds, window, cx);

        // Paint dots and collect screen-space coords for collision-free label placement.
        let radius = DOT_DIAMETER * 0.5;
        let label_font = px(10.0);
        let mut label_inputs: Vec<(f32, f32, f32)> = Vec::with_capacity(self.plottable.len());
        let mut label_texts: Vec<SharedString> = Vec::with_capacity(self.plottable.len());

        for &(orig_idx, x_val, y_val) in &self.plottable {
            let (Some(px_x), Some(px_y)) = (x_scale.tick(&x_val), y_scale.tick(&y_val)) else {
                continue;
            };
            let pt = &self.model.points[orig_idx];
            let color = hex_hsla(pt.color_hex);

            // Layered marker: outer halo, colored ring, crisp core.
            let halo_size = DOT_DIAMETER + 10.0;
            window.paint_quad(quad(
                Bounds::new(
                    bounds.origin + point(px(px_x - halo_size * 0.5), px(px_y - halo_size * 0.5)),
                    size(px(halo_size), px(halo_size)),
                ),
                px(halo_size * 0.5),
                color.opacity(0.16),
                px(0.0),
                transparent_black(),
                BorderStyle::default(),
            ));
            let ring_d = DOT_DIAMETER + 4.0;
            window.paint_quad(quad(
                Bounds::new(
                    bounds.origin + point(px(px_x - ring_d * 0.5), px(px_y - ring_d * 0.5)),
                    size(px(ring_d), px(ring_d)),
                ),
                px(ring_d * 0.5),
                transparent_black(),
                px(1.5),
                color.opacity(0.38),
                BorderStyle::default(),
            ));
            window.paint_quad(quad(
                Bounds::new(
                    bounds.origin + point(px(px_x - radius), px(px_y - radius)),
                    size(px(DOT_DIAMETER), px(DOT_DIAMETER)),
                ),
                px(radius),
                color,
                px(2.0),
                bg,
                BorderStyle::default(),
            ));

            let short = SharedString::from(ellipsize(&pt.batch_label, 20));
            let w = measure_text_width(&short, label_font, window);
            label_inputs.push((px_x, px_y, w));
            label_texts.push(short);
        }

        let placements = place_scatter_labels(&label_inputs, (left, right, top, bottom));
        let mut labels = Vec::with_capacity(1 + placements.len());
        let sweet_text: SharedString = t(self.lang, "Sweet spot").into();
        let sweet_w = measure_text_width(&sweet_text, label_font, window);
        window.paint_quad(quad(
            Bounds::new(
                bounds.origin + point(px(left + 4.0), px(top + 4.0)),
                size(px(sweet_w + 14.0), px(18.0)),
            ),
            px(9.0),
            success.opacity(0.12),
            px(1.0),
            success.opacity(0.32),
            BorderStyle::default(),
        ));
        labels.push(
            Text::new(sweet_text, point(px(left + 11.0), px(top + 7.0)), success)
                .font_size(label_font),
        );
        for (text, placed) in label_texts.into_iter().zip(placements) {
            let align = match placed.align {
                ScatterLabelAlign::Left => TextAlign::Left,
                ScatterLabelAlign::Center => TextAlign::Center,
                ScatterLabelAlign::Right => TextAlign::Right,
            };
            labels.push(
                Text::new(text, point(px(placed.x), px(placed.y)), fg)
                    .font_size(label_font)
                    .align(align),
            );
        }

        PlotLabel::new(labels).paint(&bounds, window, cx);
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
        let ((x_lo, x_hi), (y_lo, y_hi)) = self.domains?;
        let (left, right, top, bottom) = self.plot_rect(bounds);
        let cx_px = position.x.as_f32();
        let cy_px = position.y.as_f32();
        if cx_px < left - 8.0 || cx_px > right + 8.0 || cy_px < top - 8.0 || cy_px > bottom + 8.0 {
            return None;
        }

        let x_scale = ScaleLinear::new([x_lo, x_hi], [left, right]);
        let y_scale = ScaleLinear::new([y_lo, y_hi], [bottom, top]);

        let mut nearest: Option<(usize, f32, f32, f32)> = None;
        for &(orig_idx, x_val, y_val) in &self.plottable {
            let (Some(px_x), Some(px_y)) = (x_scale.tick(&x_val), y_scale.tick(&y_val)) else {
                continue;
            };
            let dist = (px_x - cx_px).hypot(px_y - cy_px);
            if nearest.is_none_or(|(_, _, _, best_d)| dist < best_d) {
                nearest = Some((orig_idx, px_x, px_y, dist));
            }
        }

        let (orig_idx, px_x, px_y, dist) = nearest?;
        if dist > SNAP_RADIUS_PX {
            return None;
        }
        let snapped = point(px(px_x), px(px_y));
        Some(TooltipState::new(orig_idx, snapped, vec![snapped]))
    }

    fn tooltip(
        &self,
        state: &TooltipState,
        cursor: Point<Pixels>,
        bounds: Bounds<Pixels>,
        _window: &mut Window,
        cx: &mut App,
    ) -> Option<AnyElement> {
        let pt = self.model.points.get(state.index)?;
        let (left, right, top, bottom) = self.plot_rect(bounds);
        let dot_pos = *state.dots.first()?;
        let color = hex_hsla(pt.color_hex);

        let mut tooltip = Tooltip::new(cursor, bounds.size)
            .gap(px(12.0))
            .cross_line(
                CrossLine::new(state.cross_line)
                    .both()
                    .span(top, (bottom - top).max(1.0))
                    .h_span(left, (right - left).max(1.0)),
            )
            .dots(Some(
                Dot::new(dot_pos)
                    .size(px(12.0))
                    .halo(px(26.0))
                    .stroke(cx.theme().background)
                    .fill(color),
            ))
            .title(pt.batch_label.clone());

        for row in format_scatter_tooltip_rows(pt, self.lang) {
            tooltip = tooltip
                .plain_row(row.label, row.value)
                .value_color(tone_color(row.tone, cx));
        }

        Some(tooltip.into_any_element())
    }
}

/// Renders the performance vs power/temperature efficiency scatter card with a `.cached(...)` plot.
pub fn render_efficiency_scatter_card(
    lang: Lang,
    model: &EfficiencyScatterModel,
    x_axis: ScatterXAxis,
    axis_toggle: Div,
    pickers: Div,
    plot_view: Entity<PlotSlotView>,
    plot_height: f32,
    cx: &App,
) -> impl IntoElement {
    let theme = cx.theme();
    let has_x_data = model.points.iter().any(|p| x_axis.extract(p).is_some());

    let legend_items: Vec<(String, u32)> = model
        .points
        .iter()
        .map(|p| (p.batch_label.clone(), p.color_hex))
        .collect();
    let legend = render_batch_legend(&legend_items, cx);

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
                .min_w_0()
                .child(
                    div()
                        .text_sm()
                        .font_medium()
                        .text_color(theme.foreground)
                        .truncate()
                        .child(workload_name(lang, &model.workload_id, &model.title).to_string()),
                )
                .child(caption(t(lang, "Score vs power / temperature"), cx)),
        )
        .child(axis_toggle);

    let body = card(cx).child(pickers).child(header).child(legend);
    if !has_x_data {
        return body.child(caption(
            t(
                lang,
                "No data for this axis. Try the other axis or another test.",
            ),
            cx,
        ));
    }

    body.child(plot_view.cached(cached_box_style(None, plot_height)))
}
