use std::f32::consts::{FRAC_PI_2, TAU};

use document::{
    Rgb,
    chart::{ChartAxis, ChartSeries, ChartSpec, ChartType, LegendPos, MAX_CELLS, MAX_POINTS, MAX_SERIES, clean_text},
    graphic::{GraphicItem, PathSeg, TextAlign},
    para::ShapeKind,
};

use super::{Point, Rect, WHITE, accent, centered, default_accent, line, path, shape, text, valid_dimensions};

mod number;
use number::Format;

const LABEL: Rgb = Rgb(89, 89, 89);
const GRID: Rgb = Rgb(217, 217, 217);
const AXIS: Rgb = Rgb(191, 191, 191);
const LABEL_SIZE: f32 = 9.0;
const LABEL_HEIGHT: f32 = 11.7;
const EDGE: f32 = 6.0;

type Padding = [f32; 4];

struct Data<'a> {
    spec: &'a ChartSpec,
    entries: &'a [ChartSeries],
    points: usize,
    scatter_values: Option<Vec<f64>>,
}

impl<'a> Data<'a> {
    fn new(spec: &'a ChartSpec) -> Self {
        let initial = &spec.series[..spec.series.len().min(MAX_SERIES)];
        let points = initial.iter().map(|series| series.values.len()).chain([spec.categories.len()]).max().unwrap_or(0).min(MAX_POINTS);
        let count = if spec.kind.is_round() { 1 } else { MAX_CELLS.checked_div(points).unwrap_or(MAX_SERIES) };
        let scatter_values = if spec.kind == ChartType::Scatter && spec.categories.len() >= points {
            spec.categories[..points]
                .iter()
                .map(|label| {
                    if label.len() > 64 {
                        return None;
                    }
                    finite(label.trim().parse::<f64>().ok())
                })
                .collect()
        } else {
            None
        };
        Self { spec, entries: &initial[..initial.len().min(count)], points, scatter_values }
    }

    fn category(&self, index: usize) -> String {
        let label = self.spec.categories.get(index).map(|s| clean_text(s)).unwrap_or_default();
        if label.is_empty() && self.spec.kind.is_round() { (index + 1).to_string() } else { label }
    }

    fn value(&self, series: usize, index: usize) -> Option<f64> {
        finite(*self.entries.get(series)?.values.get(index)?)
    }

    fn x_value(&self, index: usize) -> f64 {
        self.scatter_values.as_ref().map_or((index + 1) as f64, |values| values[index])
    }

    fn is_bar(&self) -> bool {
        matches!(self.spec.kind, ChartType::Bar | ChartType::BarStacked)
    }

    fn is_stacked(&self) -> bool {
        matches!(self.spec.kind, ChartType::BarStacked | ChartType::ColumnStacked)
    }

    fn value_range(&self) -> (f64, f64) {
        let mut bounds = (0.0f64, 0.0f64);
        if self.is_stacked() {
            for point in 0..self.points {
                let mut positive = 0.0;
                let mut negative = 0.0;
                for series in 0..self.entries.len() {
                    let value = bounded(self.value(series, point).unwrap_or_default());
                    if value >= 0.0 {
                        positive += value;
                    } else {
                        negative += value;
                    }
                }
                bounds.0 = bounds.0.min(negative);
                bounds.1 = bounds.1.max(positive);
            }
        } else {
            for series in self.entries {
                for &value in series.values.iter().take(self.points) {
                    if let Some(value) = finite(value) {
                        bounds.0 = bounds.0.min(value);
                        bounds.1 = bounds.1.max(value);
                    }
                }
            }
        }
        bounds
    }
}

// Restrict the magnitude only enough to keep range calculations, padding and
// stacked totals finite. Retain the original value for formatting.
fn finite(value: Option<f64>) -> Option<f64> {
    value.filter(|x| x.is_finite())
}

fn bounded(value: f64) -> f64 {
    value.clamp(-1.0e300, 1.0e300)
}

#[derive(Clone, Copy)]
struct Scale {
    low: f64,
    high: f64,
    step: f64,
}

impl Scale {
    fn new((low, high): (f64, f64), axis: &ChartAxis, scatter_x: bool, target_ticks: f64) -> Self {
        let (low, high) = (bounded(low), bounded(high));
        let (explicit_low, explicit_high) = (finite(axis.min).map(bounded), finite(axis.max).map(bounded));
        let pad = if low < high { (high - low) * 0.05 } else { low.abs().max(1.0) * 0.05 };
        let mut min = explicit_low.unwrap_or(if scatter_x || low == 0.0 { low } else { low - pad });
        let mut max = explicit_high.unwrap_or(if !scatter_x && high == 0.0 { high } else { high + pad });
        if min >= max {
            if explicit_high.is_some() && explicit_low.is_none() {
                min = max - pad;
            } else {
                max = min + pad.max(1.0e-12);
            }
        }
        if min == max {
            min -= min.abs().max(1.0) * 0.05;
        }
        let gap = ((max - min) / target_ticks).max(1.0e-307);
        let magnitude = 10f64.powf(gap.log10().floor());
        let step = [1.0, 2.0, 2.5, 5.0, 10.0].into_iter().find(|f| gap <= magnitude * f).unwrap_or(10.0) * magnitude;
        if explicit_low.is_none() {
            min = (min / step).floor() * step;
        }
        if explicit_high.is_none() {
            max = (max / step).ceil() * step;
        }
        if min >= max {
            max = min + step;
        }
        Self { low: min, high: max, step }
    }

    fn fraction(self, value: f64) -> f32 {
        ((bounded(value) - self.low) / (self.high - self.low)).clamp(0.0, 1.0) as f32
    }

    fn ticks(self) -> impl Iterator<Item = f64> {
        let first = (self.low / self.step - 1.0e-8).ceil();
        (0..10).map(move |i| (first + f64::from(i)) * self.step).take_while(move |&value| value <= self.high + self.step * 1.0e-8)
    }
}

struct Chart<'a> {
    data: Data<'a>,
    theme: &'a [Rgb],
    items: Vec<GraphicItem>,
    limits: Padding,
    plot: Rect,
}

pub fn chart_items(spec: &ChartSpec, theme: &[Rgb], w: f32, h: f32) -> Vec<GraphicItem> {
    plot_items(spec, theme, w, h, Plot::Standard)
}

pub(crate) enum Plot {
    Standard,
    Radar { markers: bool },
    Stock,
}

// Linked charts retain their original XML and workbook. Only read cached numbers
// for their visual representation, without loading or evaluating the workbook.
pub(crate) fn plot_items(spec: &ChartSpec, theme: &[Rgb], w: f32, h: f32, plot: Plot) -> Vec<GraphicItem> {
    let data = Data::new(spec);
    if !valid_dimensions(w, h) || data.points == 0 || data.entries.is_empty() {
        return Vec::new();
    }
    let mut chart = Chart {
        data,
        theme,
        items: vec![shape([0.0, 0.0, w, h], ShapeKind::Rectangle, Some(WHITE), None, 0.75)],
        limits: [EDGE, EDGE, w - EDGE, h - EDGE],
        plot: [0.0; 4],
    };
    if let Some(title) = &spec.title {
        let title = clean_text(title);
        if !title.is_empty() {
            let mut label = text([EDGE, EDGE, (w - 2.0 * EDGE).max(0.0), 18.2], title, 14.0, LABEL, TextAlign::Center);
            if let GraphicItem::Text { bold, .. } = &mut label {
                *bold = true;
            }
            chart.items.push(label);
            chart.limits[1] += 24.2;
        }
    }
    chart.legend();
    match plot {
        Plot::Radar { markers } => chart.radar(markers),
        Plot::Stock => chart.stock(),
        Plot::Standard if spec.kind.is_round() => chart.pie(),
        Plot::Standard => chart.axes(),
    }
    chart.items
}

fn width(label: &str) -> f32 {
    label.chars().count() as f32 * LABEL_SIZE * 0.55
}

fn label(rect: Rect, name: String, align: TextAlign) -> GraphicItem {
    text(rect, name, LABEL_SIZE, LABEL, align)
}

impl Chart<'_> {
    fn color(&self, i: usize) -> Rgb {
        accent(self.theme, i).unwrap_or(default_accent(i))
    }

    fn series_color(&self, i: usize) -> Rgb {
        let series = &self.data.entries[i];
        if series.no_fill { self.color(i) } else { series.fill.unwrap_or_else(|| self.color(i)) }
    }

    fn legend(&mut self) {
        let Some(placement) = self.data.spec.legend else { return };
        let [left, top, right, bottom] = self.limits;
        if right - left < 20.0 || bottom - top < LABEL_HEIGHT {
            return;
        }
        let round = self.data.spec.kind.is_round();
        let count = if round { self.data.points } else { self.data.entries.len() };
        let backwards = matches!(self.data.spec.kind, ChartType::Bar)
            || (self.data.spec.kind == ChartType::ColumnStacked && matches!(placement, LegendPos::Left | LegendPos::Right));
        let mut cells = (0..count).map(|index| {
            let index = if backwards { count - 1 - index } else { index };
            let series = self.data.entries.get(index);
            let (title, color) = if round {
                (self.data.category(index), self.color(index))
            } else {
                let title = series.map(|s| clean_text(&s.name)).filter(|s| !s.is_empty()).unwrap_or_else(|| format!("Series {}", index + 1));
                (title, self.series_color(index))
            };
            let w = width(&title) + 2.0;
            (title, color, w)
        });
        match placement {
            LegendPos::Top | LegendPos::Bottom => {
                // Wrap only as many rows as the plot can afford. Stop consuming
                // categories as soon as the three-row preview is full.
                let max_rows = (((bottom - top) / LABEL_HEIGHT) as usize).clamp(1, 3);
                let mut shown = Vec::new();
                let mut widths = [0.0f32; 3];
                let mut row = 0;
                let available = right - left;
                for mut cell in cells {
                    cell.2 = cell.2.min((available - 11.0).max(0.0));
                    let advance = cell.2 + 19.0;
                    if widths[row] != 0.0 && widths[row] + advance > available + 4.0 {
                        row += 1;
                        if row == max_rows {
                            break;
                        }
                    }
                    widths[row] += advance;
                    shown.push((row, cell));
                }
                let rows = (row + 1).min(max_rows) as f32;
                let legend_height = rows * LABEL_HEIGHT;
                let y = if placement == LegendPos::Bottom {
                    self.limits[3] -= legend_height + EDGE;
                    bottom - legend_height
                } else {
                    self.limits[1] += legend_height + EDGE;
                    top
                };
                let mut offsets = widths.map(|width| (left + (right - width + 4.0) * 0.5).max(left));
                for (row, (title, color, width)) in shown {
                    let x = offsets[row];
                    self.legend_cell(x, y + row as f32 * LABEL_HEIGHT, title, color, width);
                    offsets[row] += width + 19.0;
                }
            }
            LegendPos::Left | LegendPos::Right => {
                let count = ((bottom - top) / LABEL_HEIGHT) as usize;
                let shown: Vec<_> = cells.by_ref().take(count).collect();
                let width = shown.iter().map(|(_, _, w)| *w).fold(0.0, f32::max).min((right - left) * 0.5);
                let y = (top + bottom - shown.len() as f32 * LABEL_HEIGHT) * 0.5;
                let x = if placement == LegendPos::Right {
                    self.limits[2] -= width + 15.0;
                    self.limits[2] + 6.0
                } else {
                    self.limits[0] += width + 15.0;
                    left
                };
                for (index, (title, color, _)) in shown.into_iter().enumerate() {
                    self.legend_cell(x, y + LABEL_HEIGHT * index as f32, title, color, width);
                }
            }
        }
    }

    fn legend_cell(&mut self, x: f32, y: f32, title: String, color: Rgb, w: f32) {
        self.items.push(shape([x, y + (LABEL_HEIGHT - 7.0) * 0.5, 7.0, 7.0], ShapeKind::Rectangle, Some(color), None, 0.0));
        self.items.push(label([x + 11.0, y, w, LABEL_HEIGHT], title, TextAlign::Left));
    }

    fn pie(&mut self) {
        let [left, top, right, bottom] = self.limits;
        let center = [(right + left) * 0.5, (bottom + top) * 0.5];
        let radius = (right - left).min(bottom - top) * 0.5 - 2.0;
        if radius <= 0.0 {
            return;
        }
        let values = || (0..self.data.points).filter_map(|i| self.data.value(0, i).filter(|&v| v > 0.0).map(|v| (i, v)));
        let largest = values().map(|(_, v)| v).fold(0.0, f64::max);
        if largest == 0.0 {
            return;
        }
        let total: f64 = values().map(|(_, v)| v / largest).sum();
        let inner = if self.data.spec.kind == ChartType::Doughnut { radius * 0.5 } else { 0.0 };
        let mut angle = -FRAC_PI_2;
        let labels = self.data.entries[0].labels.unwrap_or(self.data.spec.data_labels);
        let format = Format::new(self.data.entries[0].fmt.as_deref());
        let mut annotations = Vec::new();
        for (i, value) in values() {
            let sweep = ((value / largest) / total) as f32 * TAU;
            if sweep <= f32::EPSILON {
                continue;
            }
            let next = angle + sweep;
            let [x, y] = on_circle(center, radius, angle);
            let mut segs = Vec::with_capacity(12);
            if inner == 0.0 {
                segs.extend([PathSeg::Move(center[0], center[1]), PathSeg::Line(x, y)]);
            } else {
                segs.push(PathSeg::Move(x, y));
            }
            curve_arc(&mut segs, center, radius, angle, next);
            if inner > 0.0 {
                let [x, y] = on_circle(center, inner, next);
                segs.push(PathSeg::Line(x, y));
                curve_arc(&mut segs, center, inner, next, angle);
            }
            segs.push(PathSeg::Close);
            self.items.push(path(segs, Some(self.color(i)), None, 0.0));
            if labels {
                let position = on_circle(center, radius * if inner > 0.0 { 0.75 } else { 0.65 }, angle + sweep * 0.5);
                let value = format.render(value, None);
                annotations.push(text(centered(position, width(&value) + 4.0, LABEL_HEIGHT), value, LABEL_SIZE, WHITE, TextAlign::Center));
            }
            angle = next;
        }
        self.items.extend(annotations);
    }

    fn radar(&mut self, markers: bool) {
        let [l, t, r, b] = self.limits;
        let center = [(l + r) * 0.5, (t + b) * 0.5];
        let radius = ((r - l).min(b - t) * 0.5 - 18.).max(0.);
        let n = self.data.points;
        if radius == 0. || n < 3 {
            return;
        }
        let scale = Scale::new(self.data.value_range(), &self.data.spec.val_axis, false, 5.);
        let directions: Vec<_> = (0..n).map(|i| (TAU * i as f32 / n as f32).sin_cos()).collect();
        let position = |i: usize, d: f32| [center[0] + directions[i].0 * d, center[1] - directions[i].1 * d];
        for ring in 1..=5 {
            let mut polygon = Vec::with_capacity(n + 1);
            for i in 0..n {
                let [x, y] = position(i, radius * ring as f32 / 5.);
                polygon.push(if i == 0 { PathSeg::Move(x, y) } else { PathSeg::Line(x, y) });
            }
            polygon.push(PathSeg::Close);
            self.items.push(path(polygon, None, Some(GRID), 0.6));
        }
        for i in 0..n {
            self.items.push(line(center, position(i, radius), Some(GRID), 0.5));
            if i.is_multiple_of(n.div_ceil(24)) {
                self.items.push(label(centered(position(i, radius + 10.), 58., 12.), self.data.category(i), TextAlign::Center));
            }
        }
        for row in 0..self.data.entries.len() {
            let color = self.series_color(row);
            let mut segments = Vec::with_capacity(n + 1);
            let mut gap = true;
            for i in 0..n {
                let Some(value) = self.data.value(row, i) else {
                    gap = true;
                    continue;
                };
                let [x, y] = position(i, radius * scale.fraction(value));
                segments.push(if gap { PathSeg::Move(x, y) } else { PathSeg::Line(x, y) });
                gap = false;
                if markers && n * self.data.entries.len() <= 4096 {
                    self.items.push(shape(centered([x, y], 4., 4.), ShapeKind::Ellipse, Some(color), None, 0.));
                }
            }
            if segments.len() == n {
                segments.push(PathSeg::Close);
            }
            self.items.push(path(segments, None, Some(color), 1.4));
        }
    }

    fn stock(&mut self) {
        let [l, t, r, b] = self.limits;
        let left = l + 34.;
        let bottom = b - 16.;
        if r <= left || bottom <= t {
            return;
        }
        let scale = Scale::new(self.data.value_range(), &self.data.spec.val_axis, false, 6.);
        let y = |v| bottom - (bottom - t) * scale.fraction(v);
        let format = Format::new(self.data.spec.val_axis.fmt.as_deref());
        for value in scale.ticks() {
            let at = y(value);
            self.items.push(line([left, at], [r, at], Some(GRID), 0.6));
            self.items.push(label([l, at - 6., 31., 12.], format.render(value, Some(scale.step)), TextAlign::Right));
        }
        let count = self.data.points;
        let dx = (r - left) / count as f32;
        let high = self.data.entries.len() - 3;
        let tick = (dx * 0.28).min(9.);
        let stride = (count as f32 * 52. / (r - left)).ceil().max(1.) as usize;
        for i in 0..count {
            let x = left + dx * (i as f32 + 0.5);
            if i.is_multiple_of(stride) {
                self.items.push(label(centered([x, bottom + 8.], 54., 12.), self.data.category(i), TextAlign::Center));
            }
            if let (Some(hi), Some(lo)) = (self.data.value(high, i), self.data.value(high + 1, i)) {
                self.items.push(line([x, y(lo)], [x, y(hi)], Some(LABEL), 1.));
            }
            if high == 1
                && let Some(open) = self.data.value(0, i)
            {
                self.items.push(line([x - tick, y(open)], [x, y(open)], Some(LABEL), 1.5));
            }
            if let Some(close) = self.data.value(high + 2, i) {
                self.items.push(line([x, y(close)], [x + tick, y(close)], Some(self.series_color(high + 2)), 1.5));
            }
        }
    }

    fn axes(&mut self) {
        let spec = self.data.spec;
        let categories = &spec.cat_axis;
        let values = &spec.val_axis;
        let scatter = spec.kind == ChartType::Scatter;
        let bar = self.data.is_bar();
        let y_scale = Scale::new(self.data.value_range(), values, false, if self.data.is_stacked() { 7.0 } else { 6.0 });
        let x_scale = scatter.then(|| {
            let range = (0..self.data.points)
                .map(|i| self.data.x_value(i))
                .fold((f64::INFINITY, f64::NEG_INFINITY), |(low, high), x| (low.min(x), high.max(x)));
            Scale::new(range, categories, true, 7.0)
        });
        let value_fmt = values.fmt.as_deref().or_else(|| self.data.entries.iter().find_map(|series| series.fmt.as_deref()));
        let value_fmt = Format::new(value_fmt);
        let category_fmt = Format::new(categories.fmt.as_deref());
        let y_ticks: Vec<_> = y_scale.ticks().map(|v| (v, value_fmt.render(v, Some(y_scale.step)))).collect();
        let x_ticks: Vec<_> = x_scale.into_iter().flat_map(Scale::ticks).map(|v| (v, category_fmt.render(v, x_scale.map(|s| s.step)))).collect();
        let left_labels = if bar { categories.labels } else { values.labels };
        let lower_labels = if bar { values.labels } else { categories.labels };
        let left_axis = if bar { categories } else { values };
        let lower_axis = if bar { values } else { categories };
        let left_title = left_axis.title.as_deref().map(clean_text).filter(|s| !s.is_empty());
        let lower_title = lower_axis.title.as_deref().map(clean_text).filter(|s| !s.is_empty());
        let [left, top, right, bottom] = self.limits;
        let widest = if bar {
            (0..self.data.points).map(|i| width(&self.data.category(i))).fold(0.0, f32::max)
        } else {
            y_ticks.iter().map(|(_, text)| width(text)).fold(0.0, f32::max)
        }
        .min((right - left) * 0.45);
        let x = left + if left_labels { widest + 4.0 } else { 0.0 } + if left_title.is_some() { LABEL_HEIGHT } else { 0.0 };
        let y = top + if left_labels && !bar { LABEL_HEIGHT * 0.5 } else { 0.0 };
        let mut bot = bottom;
        if lower_title.is_some() {
            bot -= LABEL_HEIGHT + 2.0;
        }
        if lower_labels {
            bot -= LABEL_HEIGHT + if lower_title.is_some() { 2.0 } else { 4.0 };
        }
        self.plot = [x, y, right - x, bot - y];
        let [_, _, w, h] = self.plot;
        if w < 18.0 || h < 18.0 {
            return;
        }
        if values.gridlines {
            for (value, _) in &y_ticks {
                let f = y_scale.fraction(*value);
                let (from, to) = if bar { ([x + f * w, y], [x + f * w, bot]) } else { ([x, bot - f * h], [right, bot - f * h]) };
                self.items.push(line(from, to, Some(GRID), 0.75));
            }
        }
        if categories.gridlines {
            let mut gridline = |f| {
                let (from, to) = if bar { ([x, bot - f * h], [right, bot - f * h]) } else { ([x + f * w, y], [x + f * w, bot]) };
                self.items.push(line(from, to, Some(GRID), 0.75));
            };
            if let Some(scale) = x_scale {
                for (value, _) in &x_ticks {
                    gridline(scale.fraction(*value));
                }
            } else {
                let count = self.data.points;
                for i in (0..count).step_by(count.div_ceil(256).max(1)) {
                    gridline((i as f32 + 0.5) / count as f32);
                }
            }
        }

        let annotations = if matches!(spec.kind, ChartType::Column | ChartType::Bar | ChartType::ColumnStacked | ChartType::BarStacked) {
            self.bars(y_scale)
        } else {
            self.lines(y_scale, x_scale)
        };

        let left_line = left_axis.line.then(|| line([x, y], [x, bot], Some(AXIS), 0.75));
        let lower_line = lower_axis.line.then(|| line([x, bot], [right, bot], Some(AXIS), 0.75));
        self.items.extend(if bar { [left_line, lower_line] } else { [lower_line, left_line] }.into_iter().flatten());
        self.items.extend(annotations);
        if values.labels {
            for (value, name) in y_ticks {
                let f = y_scale.fraction(value);
                if bar {
                    self.items.push(label(
                        centered([x + f * w, bot + 2.0 + LABEL_HEIGHT * 0.5], width(&name) + 4.0, LABEL_HEIGHT),
                        name,
                        TextAlign::Center,
                    ));
                } else {
                    self.items.push(label([x - widest - 4.0, bot - f * h - LABEL_HEIGHT * 0.5, widest, LABEL_HEIGHT], name, TextAlign::Right));
                }
            }
        }
        if categories.labels {
            if let Some(scale) = x_scale {
                for (value, name) in x_ticks {
                    self.items.push(label(
                        centered([x + w * scale.fraction(value), bot + 2.0 + LABEL_HEIGHT * 0.5], width(&name) + 4.0, LABEL_HEIGHT),
                        name,
                        TextAlign::Center,
                    ));
                }
            } else {
                let slot = if bar { h } else { w } / self.data.points as f32;
                let step = ((if bar { LABEL_HEIGHT } else { 14.0 } / slot).ceil() as usize).max(1);
                for i in (0..self.data.points).step_by(step) {
                    let name = self.data.category(i);
                    if bar {
                        self.items.push(label(
                            [x - widest - 4.0, bot - (i as f32 + 0.5) * slot - LABEL_HEIGHT * 0.5, widest, LABEL_HEIGHT],
                            name,
                            TextAlign::Right,
                        ));
                    } else {
                        self.items.push(label(
                            [x + (i as f32 + 0.5 - 0.5 * step as f32) * slot, bot + 2.0, slot * step as f32, LABEL_HEIGHT],
                            name,
                            TextAlign::Center,
                        ));
                    }
                }
            }
        }
        if let Some(title) = left_title {
            let mut item = label([left, y, LABEL_HEIGHT, h], title, TextAlign::Center);
            if let GraphicItem::Text { angle, .. } = &mut item {
                *angle = -90.0;
            }
            self.items.push(item);
        }
        if let Some(title) = lower_title {
            self.items.push(label([x, bottom - LABEL_HEIGHT, w, LABEL_HEIGHT], title, TextAlign::Center));
        }
    }

    fn bars(&mut self, scale: Scale) -> Vec<GraphicItem> {
        let [x, y, w, h] = self.plot;
        let horizontal = self.data.is_bar();
        let stacked = self.data.is_stacked();
        let count = if stacked { 1 } else { self.data.entries.len() };
        let band = (if horizontal { h } else { w }) / self.data.points as f32;
        let thickness = band / (count as f32 + 1.5);
        let mut totals = if stacked { vec![[0.0; 2]; self.data.points] } else { Vec::new() };
        let mut annotations = Vec::new();
        for (i, series) in self.data.entries.iter().enumerate() {
            let color = (!series.no_fill).then(|| self.series_color(i));
            let labels = series.labels.unwrap_or(self.data.spec.data_labels);
            let format = Format::new(series.fmt.as_deref().filter(|_| labels));
            for j in 0..self.data.points {
                let Some(value) = self.data.value(i, j) else { continue };
                let (base, top) = if let Some(sums) = totals.get_mut(j) {
                    let slot = &mut sums[usize::from(value < 0.0)];
                    let before = *slot;
                    *slot += bounded(value);
                    (before, *slot)
                } else {
                    (0.0, value)
                };
                let f0 = scale.fraction(base);
                let f1 = scale.fraction(top);
                let lower = f0.min(f1);
                let upper = f0.max(f1);
                let rank = if stacked { 0.0 } else { i as f32 };
                let delta = j as f32 * band + (rank + 0.75) * thickness;
                let rect = if horizontal {
                    [x + lower * w, y + h - delta - thickness, (upper - lower) * w, thickness]
                } else {
                    [x + delta, y + (1.0 - upper) * h, thickness, (upper - lower) * h]
                };
                if let Some(color) = color
                    && upper > lower
                {
                    self.items.push(rect_path(rect, color));
                }
                if labels {
                    let [rx, ry, rw, rh] = rect;
                    let (anchor, align, color) = if stacked {
                        ([rx + rw * 0.5, ry + rh * 0.5], TextAlign::Center, WHITE)
                    } else if horizontal {
                        ([x + f1 * w + 2.0, ry + rh * 0.5], TextAlign::Left, LABEL)
                    } else {
                        ([rx + rw * 0.5, y + (1.0 - f1) * h - LABEL_HEIGHT * 0.5], TextAlign::Center, LABEL)
                    };
                    annotations.push(annotation(anchor, value, &format, align, color));
                }
            }
        }
        annotations
    }

    fn lines(&mut self, vertical: Scale, horizontal: Option<Scale>) -> Vec<GraphicItem> {
        let [x, y, w, h] = self.plot;
        let band = w / self.data.points as f32;
        let area = self.data.spec.kind == ChartType::Area;
        let base = y + h * (1.0 - vertical.fraction(0.0));
        let mut annotations = Vec::new();
        let mut run = Vec::new();
        for (i, series) in self.data.entries.iter().enumerate() {
            let color = self.series_color(i);
            let markers = !area && series.markers.unwrap_or(horizontal.is_some());
            let draw_line = if area { !series.no_fill } else { !series.no_line };
            let mut segs = if draw_line { Vec::with_capacity(self.data.points) } else { Vec::new() };
            let mut marks = Vec::new();
            let labels = series.labels.unwrap_or(self.data.spec.data_labels);
            let format = Format::new(series.fmt.as_deref().filter(|_| labels));
            for j in 0..=self.data.points {
                let value = self.data.value(i, j).filter(|_| j < self.data.points);
                let plot_value = if area && j < self.data.points { Some(value.unwrap_or(0.0)) } else { value };
                if let Some(y_value) = plot_value {
                    let xp = x + horizontal.map_or((j as f32 + 0.5) * band, |s| s.fraction(self.data.x_value(j)) * w);
                    let yp = y + h * (1.0 - vertical.fraction(y_value));
                    if draw_line {
                        run.push([xp, yp]);
                    }
                    if markers {
                        marks.push(shape(centered([xp, yp], 6.0, 6.0), ShapeKind::Ellipse, Some(color), None, 0.0));
                    }
                    if let Some(value) = value.filter(|_| labels) {
                        let (pos, align, color) = if area {
                            ([xp, (yp + base) * 0.5], TextAlign::Center, WHITE)
                        } else {
                            ([xp + if markers { 5.0 } else { 2.0 }, yp], TextAlign::Left, LABEL)
                        };
                        annotations.push(annotation(pos, value, &format, align, color));
                    }
                } else if !run.is_empty() {
                    polyline(&mut segs, &run, series.smooth && !area, self.plot);
                    if area {
                        segs.extend(run.iter().rev().map(|point| PathSeg::Line(point[0], base)));
                        segs.push(PathSeg::Close);
                    }
                    run.clear();
                }
            }
            let line_w = series.line_w.filter(|w| w.is_finite()).unwrap_or(2.25).clamp(0.0, 20.0);
            if !segs.is_empty() && (area || line_w > 0.0) {
                self.items.push(if area { path(segs, Some(color), None, 0.0) } else { path(segs, None, Some(color), line_w) });
            }
            self.items.extend(marks);
        }
        annotations
    }
}

fn rect_path([x, y, w, h]: Rect, color: Rgb) -> GraphicItem {
    path(
        vec![PathSeg::Move(x, y), PathSeg::Line(x + w, y), PathSeg::Line(x + w, y + h), PathSeg::Line(x, y + h), PathSeg::Close],
        Some(color),
        None,
        0.0,
    )
}

fn annotation([x, y]: Point, value: f64, format: &Format, align: TextAlign, color: Rgb) -> GraphicItem {
    let name = format.render(value, None);
    let w = width(&name) + 4.0;
    let left = if align == TextAlign::Center { x - w * 0.5 } else { x };
    text([left, y - LABEL_HEIGHT * 0.5, w, LABEL_HEIGHT], name, LABEL_SIZE, color, align)
}

fn polyline(segs: &mut Vec<PathSeg>, run: &[Point], smooth: bool, [x, y, w, h]: Rect) {
    segs.push(PathSeg::Move(run[0][0], run[0][1]));
    for (i, pair) in run.windows(2).enumerate() {
        let [p, q] = [pair[0], pair[1]];
        if smooth && run.len() > 2 {
            let before = run[i.saturating_sub(1)];
            let after = run[(i + 2).min(run.len() - 1)];
            let control = |a: Point, b: Point, c: Point| [(a[0] + (b[0] - c[0]) / 6.0).clamp(x, x + w), (a[1] + (b[1] - c[1]) / 6.0).clamp(y, y + h)];
            let [ax, ay] = control(p, q, before);
            let [bx, by] = control(q, p, after);
            segs.push(PathSeg::Cubic(ax, ay, bx, by, q[0], q[1]));
        } else {
            segs.push(PathSeg::Line(q[0], q[1]));
        }
    }
}

fn on_circle([x, y]: Point, radius: f32, a: f32) -> Point {
    [x + radius * a.cos(), y + radius * a.sin()]
}

fn curve_arc(segs: &mut Vec<PathSeg>, center: Point, radius: f32, start: f32, end: f32) {
    let pieces = (((end - start).abs() / FRAC_PI_2).ceil() as usize).clamp(1, 4);
    let sweep = (end - start) / pieces as f32;
    let handle = radius * (4.0 / 3.0) * (sweep * 0.25).tan();
    let mut a = start;
    for _ in 0..pieces {
        let b = a + sweep;
        let [x0, y0] = on_circle(center, radius, a);
        let [x1, y1] = on_circle(center, radius, b);
        segs.push(PathSeg::Cubic(x0 - handle * a.sin(), y0 + handle * a.cos(), x1 + handle * b.sin(), y1 - handle * b.cos(), x1, y1));
        a = b;
    }
}
