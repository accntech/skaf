use super::*;

pub(super) fn preview(kind: ChartType, three_d: bool, c: Colors) -> impl IntoElement {
    draw(kind, three_d, c, 1.)
}

pub(super) fn icon(preset: ChartPreset, c: Colors) -> impl IntoElement {
    // Keep the same column width while giving round charts a larger silhouette.
    let scale = if preset.kind.is_round() { 0.74 } else { 0.6 };
    row()
        .w(px(26.))
        .h(px(21.))
        .justify_center()
        .overflow_hidden()
        .child(draw(preset.kind, preset.three_d, c, scale))
}

fn draw(kind: ChartType, three_d: bool, c: Colors, scale: f32) -> impl IntoElement {
    canvas(
        |_, _, _| (),
        move |bounds, (), w, _| {
            let colors = [c.accent, c.accent.alpha(0.43), c.accent.alpha(0.72)];
            let mut plot = Plot {
                bounds,
                window: w,
                scale,
            };
            if !kind.is_round() {
                plot.line(&[[2., 3.], [2., 26.], [41., 26.]], c.muted.alpha(0.55));
            }
            match kind {
                ChartType::Column | ChartType::ColumnStacked => {
                    for (index, (first, second)) in [(7., 4.), (11., 6.), (8., 5.), (14., 8.)]
                        .into_iter()
                        .enumerate()
                    {
                        let x = 5. + index as f32 * 9.;
                        plot.block([x, 25. - first, 3., first], colors[0], three_d);
                        let (left, bottom) = if kind == ChartType::ColumnStacked {
                            (x, 25. - first)
                        } else {
                            (x + 4., 25.)
                        };
                        plot.block([left, bottom - second, 3., second], colors[1], three_d);
                    }
                }
                ChartType::Bar | ChartType::BarStacked => {
                    for (index, (first, second)) in [(10., 5.), (16., 7.), (12., 6.), (23., 9.)]
                        .into_iter()
                        .enumerate()
                    {
                        let y = 3. + index as f32 * 6.;
                        plot.block([3., y, first, 2.], colors[0], three_d);
                        let (left, top) = if kind == ChartType::BarStacked {
                            (3. + first, y)
                        } else {
                            (3., y + 2.5)
                        };
                        plot.block([left, top, second, 2.], colors[1], three_d);
                    }
                }
                ChartType::Line | ChartType::Area => {
                    let trend = [[3., 23.], [13., 15.], [21., 18.], [30., 8.], [39., 4.]];
                    if three_d {
                        let mut face = trend.to_vec();
                        face.extend(trend.iter().rev().map(|&[x, y]| [x + 3., y - 2.5]));
                        plot.fill(&face, colors[2]);
                    }
                    if kind == ChartType::Area {
                        let mut area = trend.to_vec();
                        area.extend([[39., 25.], [3., 25.]]);
                        if three_d {
                            plot.fill(&[[39., 4.], [42., 1.5], [42., 22.5], [39., 25.]], colors[2]);
                        }
                        plot.fill(&area, colors[1]);
                    } else {
                        plot.line(
                            &[[3., 24.], [13., 21.], [21., 23.], [30., 16.], [40., 14.]],
                            colors[1],
                        );
                    }
                    plot.line(&trend, colors[0]);
                }
                ChartType::Scatter => {
                    let r = (1.3 / scale).max(1.5);
                    for (x, y) in [
                        (6., 21.),
                        (12., 17.),
                        (16., 24.),
                        (20., 11.),
                        (23., 16.),
                        (29., 13.),
                        (33., 6.),
                        (37., 9.),
                    ] {
                        plot.fill(&[[x - r, y], [x, y - r], [x + r, y], [x, y + r]], colors[0]);
                    }
                }
                ChartType::Pie | ChartType::Doughnut => {
                    let radius = if kind == ChartType::Doughnut { 5.5 } else { 0. };
                    let point = |step, radius| {
                        let angle = (step as f32 / 32. - 0.25) * std::f32::consts::TAU;
                        [
                            21. + angle.cos() * radius,
                            13. + angle.sin() * radius * if three_d { 0.63 } else { 1. },
                        ]
                    };
                    let sectors = [(0, 15), (15, 24), (24, 32)];
                    if three_d {
                        for (i, (start, end)) in sectors.into_iter().enumerate() {
                            let (start, end) = (start.max(8), end.min(24));
                            if start < end {
                                let wall: Vec<_> = (start..=end)
                                    .map(|step| point(step, 12.))
                                    .chain((start..=end).rev().map(|step| {
                                        let [x, y] = point(step, 12.);
                                        [x, y + 4.]
                                    }))
                                    .collect();
                                plot.fill(&wall, colors[i].alpha(0.42));
                            }
                        }
                    }
                    for (index, (start, end)) in sectors.into_iter().enumerate() {
                        let points: Vec<_> = (start..=end)
                            .map(|step| point(step, 12.))
                            .chain((start..=end).rev().map(|step| point(step, radius)))
                            .collect();
                        plot.fill(&points, colors[index]);
                    }
                }
            }
        },
    )
    .flex_none()
    .w(px(43. * scale))
    .h(px(28. * scale))
}

struct Plot<'a> {
    bounds: Bounds<Pixels>,
    window: &'a mut Window,
    scale: f32,
}

impl Plot<'_> {
    fn block(&mut self, [x, y, width, height]: [f32; 4], color: Rgba, three_d: bool) {
        let right = x + width;
        let bottom = y + height;
        if three_d {
            let [dx, dy] = [2.0, -1.5];
            self.fill(
                &[[x, y], [x + dx, y + dy], [right + dx, y + dy], [right, y]],
                color.alpha(0.48),
            );
            self.fill(
                &[
                    [right, y],
                    [right + dx, y + dy],
                    [right + dx, bottom + dy],
                    [right, bottom],
                ],
                color.alpha(0.62),
            );
        }
        self.fill(&[[x, y], [right, y], [right, bottom], [x, bottom]], color);
    }

    fn fill(&mut self, points: &[[f32; 2]], color: Rgba) {
        self.paint(PathBuilder::fill(), points, color, true);
    }

    fn line(&mut self, points: &[[f32; 2]], color: Rgba) {
        self.paint(
            PathBuilder::stroke(px((1.3 * self.scale).max(1.))),
            points,
            color,
            false,
        );
    }

    fn paint(&mut self, mut path: PathBuilder, points: &[[f32; 2]], color: Rgba, close: bool) {
        let Some((&first, remaining)) = points.split_first() else {
            return;
        };
        let at =
            |[x, y]: [f32; 2]| self.bounds.origin + point(px(x * self.scale), px(y * self.scale));
        path.move_to(at(first));
        for &point in remaining {
            path.line_to(at(point));
        }
        if close {
            path.close();
        }
        if let Ok(path) = path.build() {
            self.window.paint_path(path, color);
        }
    }
}
