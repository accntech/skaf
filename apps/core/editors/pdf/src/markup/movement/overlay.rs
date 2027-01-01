use super::*;

impl ResizeArt {
    fn draw(&self, transform: Transform, scale: f32) -> impl IntoElement + use<> {
        use crate::canvas::Mark;
        let mut marks = Vec::new();
        match self {
            Self::Rectangle(style) => {
                let (frame, corners) =
                    if let (Some(rect), Some(frame)) = (transform.rectangle, transform.symbol) {
                        (rect.path(frame), rect.corners)
                    } else {
                        let mut frame = BoxFrame::from_rect(transform.to);
                        frame.size = frame.size.map(|v| (v - style.width).max(0.));
                        (frame, Corners::default())
                    };
                marks.push(Mark::Rectangle(frame, corners, style.clone()));
            }
            Self::Ink(paths, style) => {
                let target = transform
                    .symbol
                    .unwrap_or_else(|| BoxFrame::from_rect(transform.to));
                for points in paths.map(target, |p| p.map(|v| v as f32)) {
                    marks.push(Mark::Path(points, style.clone()));
                }
            }
        }
        gpui::canvas(
            |_, _, _| (),
            move |bounds, _, w, _| {
                for mark in marks {
                    mark.paint(bounds, scale, None, w);
                }
            },
        )
        .absolute()
        .inset_0()
        .size_full()
    }
}

impl Transform {
    fn draw(self, mark: Arc<RenderImage>, scale: f32, page: [f64; 2]) -> impl IntoElement {
        let [w, h] = dimensions(self.from);
        let [dw, dh] = dimensions(self.to);
        let sx = dw / w.max(0.0001);
        let sy = dh / h.max(0.0001);
        let coord = |v: f64| px(v as f32 * scale);
        img(mark)
            .absolute()
            .left(coord(self.to[0] - self.from[0] * sx))
            .top(coord(self.to[1] - self.from[1] * sy))
            .w(coord(page[0] * sx))
            .h(coord(page[1] * sy))
            .object_fit(ObjectFit::Fill)
    }
}

impl Markup {
    fn visible_layers(&self) -> Option<(&Layers, Transform)> {
        if let Some(d) = self.movement.overlay.drag()
            && d.moved()
            && let Some(layers) = d.preview.layers()
        {
            return Some((
                layers,
                Transform {
                    from: d.hit.bounds,
                    to: d.bounds,
                    symbol: d.symbol,
                    rectangle: d.rectangle,
                },
            ));
        }
        self.movement
            .overlay
            .held()
            .map(|preview| (&preview.layers, preview.transform))
    }

    pub(crate) fn move_background(&self) -> Option<Arc<RenderImage>> {
        self.visible_layers().map(|(l, _)| l.page.clone())
    }

    // A successful save advances the revision without changing the selected mark.
}

impl Markup {
    pub(crate) fn move_overlay(
        &self,
        scale: f32,
        page: [f64; 2],
        doc: Option<&Document>,
        n: usize,
    ) -> Option<Div> {
        let drag = self.movement.overlay.drag().filter(|d| d.moved());
        let layers = self.visible_layers();
        let selection = doc.and_then(|d| self.selection_frame(d, n));
        if drag.is_none() && layers.is_none() && selection.is_none() {
            return None;
        }
        let mut overlay = div().absolute().inset_0().size_full().overflow_hidden();
        if let Some((images, transform)) = layers {
            overlay = if let (Some((icon, style)), Some(area)) = (&images.symbol, transform.symbol)
            {
                overlay.child(note::draw_symbol(*icon, style, area, scale))
            } else if let Some(art) = &images.art {
                overlay.child(art.draw(transform, scale))
            } else {
                overlay.child(transform.draw(images.mark.clone(), scale, page))
            };
        }
        if let Some(d) = drag {
            if let Some((mut frame, grip)) = d.operation.adjustment() {
                frame.bounds = d.bounds;
                frame.symbol = d.symbol;
                frame.rectangle = d.rectangle;
                overlay = overlay.child(frame.outline(scale, Some(grip)));
                if let (BoxControl::Radius(_), Some(rect)) = (grip, d.rectangle) {
                    overlay = overlay.child(resize::measure_label(
                        d.bounds,
                        scale,
                        page,
                        format!("R {:.1} pt", rect.corners.radius),
                    ));
                } else if let (BoxControl::Rotate, Some(shape)) = (grip, d.symbol) {
                    overlay = overlay.child(resize::measure_label(
                        d.bounds,
                        scale,
                        page,
                        format!("{:.1}°", shape.angle),
                    ));
                } else if matches!(grip, BoxControl::Resize(_)) {
                    overlay =
                        overlay.child(resize::measure_size(d.bounds, frame.size(), scale, page));
                }
            } else {
                let [l, t, r, b] = d.bounds.map(|v| v as f32 * scale);
                overlay = overlay.child(
                    div()
                        .absolute()
                        .left(px(l - 3.))
                        .top(px(t - 3.))
                        .w(px(r - l + 6.))
                        .h(px(b - t + 6.))
                        .border_1()
                        .border_color(resize::selection_accent())
                        .rounded(px(2.)),
                );
            }
        } else if let Some((_, frame)) = selection {
            overlay = overlay.child(frame.outline(scale, self.movement.hover.handle()));
        }
        Some(overlay)
    }
}
