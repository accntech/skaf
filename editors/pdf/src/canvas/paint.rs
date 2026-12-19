use super::*;

fn mark_color([r, g, b]: [f64; 3], opacity: f64) -> Rgba {
    Rgba {
        r: r as f32,
        g: g as f32,
        b: b as f32,
        a: opacity as f32,
    }
}

impl Mark {
    pub(super) fn drawing(tool: Tool, points: &[[f32; 2]], markup: &markup::Markup) -> Self {
        let style = markup.style(tool);
        if tool != Tool::Box {
            return Self::Path(points.into(), style);
        }
        let [x, y] = points[0].map(f64::from);
        let [r, b] = points[points.len() - 1].map(f64::from);
        let half = style.width.min((r - x).abs()).min((b - y).abs()) / 2.;
        let shape = content::handles::BoxFrame::from_rect([
            x.min(r) + half,
            y.min(b) + half,
            x.max(r) - half,
            y.max(b) - half,
        ]);
        Self::Rectangle(shape, markup.rectangle_corners(), style)
    }

    pub(crate) fn text(tool: Tool, rects: Rc<[[f32; 4]]>, style: Style) -> Self {
        Self::Text(tool, rects, style)
    }

    pub(crate) fn style(&self) -> &Style {
        match self {
            Self::Path(_, style) | Self::Text(_, _, style) | Self::Rectangle(_, _, style) => style,
        }
    }

    pub(crate) fn highlight_style(&self) -> Option<&Style> {
        match self {
            Self::Text(Tool::Highlight, _, style) => Some(style),
            _ => None,
        }
    }

    pub(crate) fn paint(
        &self,
        paper: Bounds<Pixels>,
        z: f32,
        highlight: Option<&Arc<RenderImage>>,
        window: &mut Window,
    ) {
        let origin = paper.origin;
        let pos = |[x, y]: [f32; 2]| origin + point(px(x * z), px(y * z));
        let style = self.style();
        let color = mark_color(style.color, style.opacity);
        match self {
            Self::Text(tool, rects, _) => {
                let color = if *tool == Tool::Select {
                    rgba(0x3985fc60)
                } else if *tool == Tool::Highlight {
                    if style.color == [1.; 3] {
                        return;
                    }
                    mark_color(style.color, style.fill_opacity.unwrap_or(style.opacity))
                } else {
                    color
                };
                if color.a <= 0. {
                    return;
                }
                for &[x, y, r, b] in rects.iter() {
                    let (top, height) = if *tool == Tool::Underline {
                        // Match the PDF appearance stream's centerline and stroke width.
                        let h = b - y;
                        let thickness = style.width as f32 * z;
                        ((b - 0.08 * h) * z - thickness / 2., thickness)
                    } else {
                        (y * z, (b - y) * z)
                    };
                    let bounds = Bounds::new(
                        origin + point(px(x * z), px(top)),
                        size(px((r - x) * z), px(height)),
                    );
                    if let Some(image) = highlight {
                        // Clip the original page mapping. Rescaling a cropped
                        // texture can shift glyphs at fractional zoom levels.
                        let painted = window.with_content_mask(Some(ContentMask { bounds }), |w| {
                            w.paint_image(paper, paper, Corners::default(), image.clone(), 0, false)
                        });
                        if painted.is_ok() {
                            continue;
                        }
                    }
                    // Keep text legible if the Multiply texture is still loading.
                    let fallback = if *tool == Tool::Highlight {
                        color.opacity(0.4)
                    } else {
                        color
                    };
                    window.paint_quad(fill(bounds, fallback));
                }
            }
            Self::Rectangle(shape, corners, _) => corners.paint(*shape, style, origin, z, window),
            Self::Path(points, _) if points.len() > 1 && style.width > 0. && color.a > 0. => {
                let mut path =
                    PathBuilder::default().with_style(PathStyle::Stroke(StrokeOptions {
                        line_width: style.width as f32 * z,
                        line_cap: LineCap::Round,
                        line_join: LineJoin::Round,
                        ..Default::default()
                    }));
                path.move_to(pos(points[0]));
                // Match the smooth ink appearance written to the PDF.
                let pts: Vec<_> = points
                    .iter()
                    .map(|&[x, y]| (f64::from(x), f64::from(y)))
                    .collect();
                let point = |(x, y): (f64, f64)| pos([x as f32, y as f32]);
                for [a, b, end] in skaf_pdf_engine::annot_text::smooth_segments(&pts) {
                    path.cubic_bezier_to(point(end), point(a), point(b));
                }
                if let Ok(path) = path.build() {
                    window.paint_path(path, color);
                }
            }
            _ => {}
        }
    }
}
