use crate::charts::{hex_hsla, render_batch_legend, short_batch_label, tone_color};
use crate::pages::surface_card;
use caliper_view_logic::{
    MultiBatchLineChartModel, align_line_hover_slice, direction_hint, format_axis_tick,
    padded_linear_domain,
};
use gpui_kit::component::label::Label;
use gpui_kit::component::plot::label::{TEXT_SIZE, measure_text_width};
use gpui_kit::component::plot::scale::{Scale, ScaleLinear, ScalePoint};
use gpui_kit::component::plot::shape::Line;
use gpui_kit::component::plot::tooltip::{CrossLine, Dot, Tooltip, TooltipState};
use gpui_kit::component::plot::{AxisLabelSide, AxisText, Curve, Grid, IntoPlot, Plot, PlotAxis};
use gpui_kit::component::tag::Tag;
use gpui_kit::component::*;
use gpui_kit::*;
use std::collections::HashMap;

const PLOT_TOP_PAD: f32 = 14.0;
const PLOT_RIGHT_PAD: f32 = 18.0;
const X_AXIS_HEIGHT: f32 = 24.0;
const Y_TICK_COUNT: usize = 5;
const MIN_Y_GUTTER: f32 = 46.0;

#[derive(IntoPlot)]
pub struct MultiSeriesLinePlot {
    id: ElementId,
    model: MultiBatchLineChartModel,
    baseline_batch_id: Option<String>,
    y_axis_gutter: f32,
}

impl MultiSeriesLinePlot {
    pub fn new(
        id: impl Into<ElementId>,
        model: MultiBatchLineChartModel,
        baseline_batch_id: Option<String>,
    ) -> Self {
        Self {
            id: id.into(),
            model,
            baseline_batch_id,
            y_axis_gutter: MIN_Y_GUTTER,
        }
    }

    fn y_domain(&self) -> (f64, f64) {
        padded_linear_domain(self.model.y_min, self.model.y_max, 0.12, true)
    }

    fn y_ticks(&self) -> Vec<(f64, SharedString)> {
        let (lo, hi) = self.y_domain();
        let steps = (Y_TICK_COUNT - 1) as f64;
        (0..Y_TICK_COUNT)
            .map(|i| {
                let val = hi - (hi - lo) * (i as f64 / steps);
                (val, SharedString::from(format_axis_tick(val)))
            })
            .collect()
    }

    fn plot_rect(&self, bounds: Bounds<Pixels>) -> (f32, f32, f32, f32) {
        let left = self.y_axis_gutter;
        let right = (bounds.size.width.as_f32() - PLOT_RIGHT_PAD).max(left + 10.0);
        let top = PLOT_TOP_PAD;
        let bottom = (bounds.size.height.as_f32() - X_AXIS_HEIGHT).max(top + 10.0);
        (left, right, top, bottom)
    }

    fn scales(&self, bounds: Bounds<Pixels>) -> (ScalePoint<String>, ScaleLinear<f64>) {
        let (left, right, top, bottom) = self.plot_rect(bounds);
        let x_scale = ScalePoint::new(self.model.x_labels.clone(), [left, right]);
        let (y_lo, y_hi) = self.y_domain();
        let y_scale = ScaleLinear::new([y_lo, y_hi], [bottom, top]);
        (x_scale, y_scale)
    }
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
            .y_ticks()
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
        let (left, right, _top, bottom) = self.plot_rect(bounds);
        let plot_w = (right - left).max(1.0);
        let (x_scale, y_scale) = self.scales(bounds);
        let y_ticks = self.y_ticks();
        let chart_grid = cx.theme().chart_grid;
        let border = cx.theme().border;
        let muted_fg = cx.theme().muted_foreground;
        let bg = cx.theme().background;

        // Horizontal dashed grid lines inside plot area
        let grid_ys: Vec<Pixels> = y_ticks
            .iter()
            .filter_map(|(v, _)| y_scale.tick(v).map(px))
            .collect();
        let grid_bounds = Bounds {
            origin: bounds.origin + point(px(left), px(0.0)),
            size: size(px(plot_w), px(bottom)),
        };
        Grid::new()
            .y(grid_ys)
            .stroke(chart_grid)
            .dash_array(&[px(3.0), px(3.0)])
            .paint(&grid_bounds, window);

        // X and Y axes with smart label stride so dense timelines never overlap
        let x_len = self.model.x_labels.len();
        let stride = (x_len / 9).max(1);
        let x_axis_labels: Vec<AxisText> = self
            .model
            .x_labels
            .iter()
            .enumerate()
            .filter(|(i, _)| i % stride == 0 || *i + 1 == x_len)
            .filter_map(|(i, lbl)| {
                let tick = x_scale.tick_at(i)? - left;
                let align = if i == 0 {
                    TextAlign::Left
                } else if i + 1 == x_len {
                    TextAlign::Right
                } else {
                    TextAlign::Center
                };
                Some(AxisText::new(lbl.clone(), px(tick), muted_fg).align(align))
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
            .y_axis(false)
            .y_label_side(AxisLabelSide::Start)
            .y_label(y_axis_labels)
            .paint(&bounds, window, cx);

        // Build O(1) x-label -> index map for fast series painting
        let label_index: HashMap<String, usize> = self
            .model
            .x_labels
            .iter()
            .enumerate()
            .map(|(i, l)| (l.clone(), i))
            .collect();
        let show_dots = x_len <= 16;

        for series in &self.model.series {
            let stroke = hex_hsla(series.color_hex);
            let mapped: Vec<(usize, f64)> = series
                .points
                .iter()
                .filter_map(|pt| label_index.get(&pt.x_label).map(|&ix| (ix, pt.y_value)))
                .collect();
            let xs = x_scale.clone();
            let ys = y_scale.clone();
            let mut line = Line::new()
                .data(mapped)
                .x(move |(ix, _)| xs.tick_at(*ix))
                .y(move |(_, yv)| ys.tick(yv))
                .stroke(stroke)
                .stroke_width(px(2.0))
                .curve(Curve::Linear);
            if show_dots {
                line = line.dot().dot_size(px(6.0)).dot_fill(stroke).dot_stroke(bg);
            }
            line.paint(&bounds, window);
        }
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

        let (x_scale, y_scale) = self.scales(bounds);
        let index = x_scale.nearest_index(px_x);
        let x_tick = x_scale.tick_at(index)?;
        let x_label = self.model.x_labels.get(index)?;

        let mut dots = Vec::new();
        for series in &self.model.series {
            if let Some(pt) = series.points.iter().find(|p| &p.x_label == x_label)
                && let Some(y_tick) = y_scale.tick(&pt.y_value)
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
        let slice =
            align_line_hover_slice(&self.model, state.index, self.baseline_batch_id.as_deref())?;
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
            .title(format!("{} ({})", slice.x_label, self.model.unit_symbol));

        for entry in &slice.entries {
            let value_label = match &entry.delta_text {
                Some(delta) => format!("{}  ({delta})", entry.value_text),
                None => entry.value_text.clone(),
            };
            tooltip = tooltip
                .row(
                    hex_hsla(entry.color_hex),
                    short_batch_label(&entry.batch_label, 24),
                    value_label,
                )
                .value_color(tone_color(entry.delta_tone, cx));
        }

        Some(tooltip.into_any_element())
    }
}

/// Renders the Multi-Batch Overlaid Line Chart card with legend and series summary chips.
pub fn render_multi_line_card(
    model: MultiBatchLineChartModel,
    baseline_batch_id: Option<String>,
    cx: &App,
) -> impl IntoElement {
    let theme = cx.theme();
    let legend_items: Vec<(String, u32)> = model
        .series
        .iter()
        .map(|s| (s.batch_label.clone(), s.color_hex))
        .collect();
    let summary_chips = render_series_summary_strip(&model, cx);
    let plot_id = SharedString::from(format!("multi-line-{}", model.workload_id));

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
                    Label::new(format!("{} ({})", model.title, model.unit_symbol))
                        .text_sm()
                        .font_semibold()
                        .text_color(theme.foreground),
                ),
        )
        .child(
            Label::new(format!(
                "{} · Hover to inspect synchronized deltas",
                direction_hint(model.direction)
            ))
            .text_xs()
            .text_color(theme.muted_foreground),
        );

    let plot = MultiSeriesLinePlot::new(plot_id, model, baseline_batch_id);

    surface_card(cx)
        .child(header)
        .child(render_batch_legend(&legend_items, cx))
        .child(div().w_full().h(px(330.0)).child(plot))
        .child(summary_chips)
}

fn render_series_summary_strip(model: &MultiBatchLineChartModel, cx: &App) -> Div {
    let theme = cx.theme();
    let mut strip = div()
        .h_flex()
        .gap_3()
        .flex_wrap()
        .pt_2()
        .border_t_1()
        .border_color(theme.border);

    for series in &model.series {
        let mut metrics = Vec::new();
        if let Some(mp) = series.extra_metrics.get("mp_ratio") {
            metrics.push(format!("MP Ratio {mp:.2}x"));
        }
        if let Some(dram) = series.extra_metrics.get("dram_256mib_ns") {
            metrics.push(format!("DRAM {dram:.1} ns"));
        }
        if let Some(tti) = series.extra_metrics.get("thermal_throttle_index_pct") {
            metrics.push(format!("TTI {tti:+.1}%"));
        }
        if let (Some(avg), Some(peak)) = (
            series.extra_metrics.get("avg"),
            series.extra_metrics.get("peak"),
        ) {
            metrics.push(format!(
                "Avg {avg:.1} / Peak {peak:.1} {}",
                model.unit_symbol
            ));
        }
        if metrics.is_empty()
            && let Some(last) = series.points.last()
        {
            metrics.push(format!(
                "{}: {:.1} {}",
                last.x_label, last.y_value, model.unit_symbol
            ));
        }

        strip = strip.child(
            div()
                .h_flex()
                .items_center()
                .gap_2()
                .px_2p5()
                .py_1()
                .rounded_md()
                .bg(theme.background)
                .border_1()
                .border_color(theme.border)
                .child(
                    div()
                        .size(px(8.0))
                        .rounded_full()
                        .bg(hex_hsla(series.color_hex)),
                )
                .child(
                    Label::new(short_batch_label(&series.batch_label, 22))
                        .text_xs()
                        .font_semibold()
                        .text_color(theme.foreground),
                )
                .child(
                    Label::new(metrics.join(" · "))
                        .text_xs()
                        .text_color(theme.muted_foreground),
                ),
        );
    }

    strip
}
