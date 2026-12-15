use crate::charts::{hex_hsla, render_batch_legend, short_batch_label, tone_color};
use crate::pages::surface_card;
use caliper_view_logic::{
    EfficiencyScatterModel, ScatterXAxis, format_axis_tick, format_scatter_tooltip_rows,
    padded_linear_domain,
};
use gpui_kit::component::label::Label;
use gpui_kit::component::plot::label::{PlotLabel, TEXT_SIZE, Text, measure_text_width};
use gpui_kit::component::plot::scale::{Scale, ScaleLinear};
use gpui_kit::component::plot::tooltip::{CrossLine, Dot, Tooltip, TooltipState};
use gpui_kit::component::plot::{AxisLabelSide, AxisText, Grid, IntoPlot, Plot, PlotAxis};
use gpui_kit::component::tag::Tag;
use gpui_kit::component::*;
use gpui_kit::*;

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
    model: EfficiencyScatterModel,
    x_axis: ScatterXAxis,
    y_axis_gutter: f32,
}

impl EfficiencyScatterPlot {
    pub fn new(
        id: impl Into<ElementId>,
        model: EfficiencyScatterModel,
        x_axis: ScatterXAxis,
    ) -> Self {
        Self {
            id: id.into(),
            model,
            x_axis,
            y_axis_gutter: MIN_Y_GUTTER,
        }
    }

    fn plottable_points(&self) -> Vec<(usize, f64, f64)> {
        self.model
            .points
            .iter()
            .enumerate()
            .filter_map(|(idx, pt)| {
                let x = self.x_axis.extract(pt)?;
                (x.is_finite() && pt.normalized_score.is_finite()).then_some((
                    idx,
                    x,
                    pt.normalized_score,
                ))
            })
            .collect()
    }

    fn domains(&self, pts: &[(usize, f64, f64)]) -> Option<((f64, f64), (f64, f64))> {
        if pts.is_empty() {
            return None;
        }
        let mut x_lo = f64::INFINITY;
        let mut x_hi = f64::NEG_INFINITY;
        let mut y_lo = f64::INFINITY;
        let mut y_hi = f64::NEG_INFINITY;
        for &(_, x, y) in pts {
            x_lo = x_lo.min(x);
            x_hi = x_hi.max(x);
            y_lo = y_lo.min(y);
            y_hi = y_hi.max(y);
        }
        Some((
            padded_linear_domain(x_lo, x_hi, 0.18, false),
            padded_linear_domain(y_lo, y_hi, 0.18, false),
        ))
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
        let pts = self.plottable_points();
        let Some((_, (y_lo, y_hi))) = self.domains(&pts) else {
            return vec![];
        };
        let font_size = px(TEXT_SIZE);
        let max_w = Self::build_ticks(y_lo, y_hi, "")
            .iter()
            .map(|(_, lbl)| measure_text_width(lbl, font_size, window))
            .fold(0.0_f32, f32::max);
        self.y_axis_gutter = (max_w + 18.0).max(MIN_Y_GUTTER);
        vec![]
    }

    fn paint(&mut self, bounds: Bounds<Pixels>, window: &mut Window, cx: &mut App) {
        let pts = self.plottable_points();
        let Some(((x_lo, x_hi), (y_lo, y_hi))) = self.domains(&pts) else {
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

        // Top-left sweet spot quadrant shading (lower power/temp + higher score)
        let sweet_bounds = Bounds::new(
            bounds.origin + point(px(left), px(top)),
            size(px(plot_w * 0.5), px(plot_h * 0.5)),
        );
        window.paint_quad(fill(sweet_bounds, success.opacity(0.06)));

        let x_ticks = Self::build_ticks(x_lo, x_hi, self.x_axis.unit_symbol());
        let y_ticks = Self::build_ticks(y_lo, y_hi, "");

        // Background dashed grid
        let grid_xs: Vec<Pixels> = x_ticks
            .iter()
            .filter_map(|(v, _)| x_scale.tick(v).map(|x| px(x - left)))
            .collect();
        let grid_ys: Vec<Pixels> = y_ticks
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
            .stroke(chart_grid)
            .dash_array(&[px(3.0), px(3.0)])
            .paint(&grid_bounds, window);

        // X and Y axes
        let x_axis_labels: Vec<AxisText> = x_ticks
            .iter()
            .enumerate()
            .filter_map(|(i, (v, lbl))| {
                let tick = x_scale.tick(v)? - left;
                let align = if i == 0 {
                    TextAlign::Left
                } else if i + 1 == x_ticks.len() {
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

        let y_axis_labels: Vec<AxisText> = y_ticks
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

        // Sweet spot hint + scatter point dots and labels
        let mut labels = vec![
            Text::new(
                "Sweet Spot (Lower Power/Temp · Higher Score)",
                point(px(left + 8.0), px(top + 6.0)),
                success,
            )
            .font_size(px(10.0)),
        ];

        let radius = DOT_DIAMETER * 0.5;
        for &(orig_idx, x_val, y_val) in &pts {
            let (Some(px_x), Some(px_y)) = (x_scale.tick(&x_val), y_scale.tick(&y_val)) else {
                continue;
            };
            let pt = &self.model.points[orig_idx];
            let color = hex_hsla(pt.color_hex);

            // Soft halo + crisp circle marker
            let halo_size = DOT_DIAMETER + 8.0;
            window.paint_quad(quad(
                Bounds::new(
                    bounds.origin + point(px(px_x - halo_size * 0.5), px(px_y - halo_size * 0.5)),
                    size(px(halo_size), px(halo_size)),
                ),
                px(halo_size * 0.5),
                color.opacity(0.18),
                px(0.0),
                transparent_black(),
                BorderStyle::default(),
            ));
            window.paint_quad(quad(
                Bounds::new(
                    bounds.origin + point(px(px_x - radius), px(px_y - radius)),
                    size(px(DOT_DIAMETER), px(DOT_DIAMETER)),
                ),
                px(radius),
                color,
                px(1.5),
                bg,
                BorderStyle::default(),
            ));

            let near_right = px_x > right - 120.0;
            let label_x = if near_right { px_x - 10.0 } else { px_x + 10.0 };
            let align = if near_right {
                TextAlign::Right
            } else {
                TextAlign::Left
            };
            labels.push(
                Text::new(
                    short_batch_label(&pt.batch_label, 20),
                    point(px(label_x), px(px_y - 5.0)),
                    fg,
                )
                .font_size(px(10.0))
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
        let pts = self.plottable_points();
        let ((x_lo, x_hi), (y_lo, y_hi)) = self.domains(&pts)?;
        let (left, right, top, bottom) = self.plot_rect(bounds);
        let cx_px = position.x.as_f32();
        let cy_px = position.y.as_f32();
        if cx_px < left - 8.0 || cx_px > right + 8.0 || cy_px < top - 8.0 || cy_px > bottom + 8.0 {
            return None;
        }

        let x_scale = ScaleLinear::new([x_lo, x_hi], [left, right]);
        let y_scale = ScaleLinear::new([y_lo, y_hi], [bottom, top]);

        let mut nearest: Option<(usize, f32, f32, f32)> = None;
        for &(orig_idx, x_val, y_val) in &pts {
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

        for row in format_scatter_tooltip_rows(pt) {
            tooltip = tooltip
                .plain_row(row.label, row.value)
                .value_color(tone_color(row.tone, cx));
        }

        Some(tooltip.into_any_element())
    }
}

/// Renders the Performance vs Power/Temperature Efficiency Scatter card.
pub fn render_efficiency_scatter_card(
    model: EfficiencyScatterModel,
    x_axis: ScatterXAxis,
    cx: &App,
) -> impl IntoElement {
    let theme = cx.theme();
    let legend_items: Vec<(String, u32)> = model
        .points
        .iter()
        .map(|p| (p.batch_label.clone(), p.color_hex))
        .collect();
    let has_x_data = model.points.iter().any(|p| x_axis.extract(p).is_some());
    let plot_id = SharedString::from(format!(
        "efficiency-scatter-{}-{}",
        model.workload_id,
        x_axis.unit_symbol()
    ));

    let header = div()
        .h_flex()
        .items_center()
        .justify_between()
        .gap_3()
        .child(
            div()
                .h_flex()
                .items_center()
                .gap_2()
                .child(
                    Tag::secondary()
                        .small()
                        .outline()
                        .child(model.subsystem.display_name()),
                )
                .child(
                    Label::new(format!("{} — Score vs {}", model.title, x_axis.label()))
                        .text_sm()
                        .font_semibold()
                        .text_color(theme.foreground),
                ),
        )
        .child(
            Label::new("Y: Normalized Score (pts) · Top-left is optimal efficiency")
                .text_xs()
                .text_color(theme.muted_foreground),
        );

    if !has_x_data {
        return surface_card(cx)
            .child(header)
            .child(render_batch_legend(&legend_items, cx))
            .child(
                div()
                    .p_4()
                    .rounded_md()
                    .bg(theme.background)
                    .border_1()
                    .border_color(theme.border)
                    .child(
                        Label::new(format!(
                            "Selected batches do not contain {} telemetry for this workload. Try switching the X-axis metric or selecting another workload.",
                            x_axis.label()
                        ))
                        .text_xs()
                        .text_color(theme.muted_foreground),
                    ),
            );
    }

    let plot = EfficiencyScatterPlot::new(plot_id, model, x_axis);

    surface_card(cx)
        .child(header)
        .child(render_batch_legend(&legend_items, cx))
        .child(div().w_full().h(px(350.0)).child(plot))
}
