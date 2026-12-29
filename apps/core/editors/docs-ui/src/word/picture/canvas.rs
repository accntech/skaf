use super::*;

type Position = [f64; 2];

const GRIPS: [[i8; 2]; 8] = [
    [-1, -1],
    [0, -1],
    [1, -1],
    [1, 0],
    [1, 1],
    [0, 1],
    [-1, 1],
    [-1, 0],
];

#[derive(Clone, Copy)]
struct Geometry {
    source: BoxFrame,
    flip: [bool; 2],
}

impl Geometry {
    fn new(hit: &ObjectHit) -> Self {
        Self {
            source: frame(hit),
            flip: [hit.spin.flip_h(), hit.spin.flip_v()],
        }
    }

    fn kept(self, [mut left, mut top, mut right, mut bottom]: [f32; 4]) -> [f64; 4] {
        // The engine clips the source before applying its display flips.
        if self.flip[0] {
            std::mem::swap(&mut left, &mut right);
        }
        if self.flip[1] {
            std::mem::swap(&mut top, &mut bottom);
        }
        let [w, h] = self.source.size;
        [
            f64::from(left) * w,
            f64::from(top) * h,
            w - f64::from(right) * w,
            h - f64::from(bottom) * h,
        ]
    }

    fn crop_frame(self, offsets: [f32; 4]) -> BoxFrame {
        let [l, t, r, b] = self.kept(offsets);
        BoxFrame {
            center: self.source.world([(l + r) / 2., (t + b) / 2.]),
            size: [r - l, b - t],
            angle: self.source.angle,
        }
    }

    fn local(self, position: Point<Pixels>, scale: f32) -> Position {
        self.source.local([
            f64::from(f32::from(position.x) / scale),
            f64::from(f32::from(position.y) / scale),
        ])
    }

    fn pick(self, offsets: [f32; 4], point: Point<Pixels>, scale: f32) -> Option<[i8; 2]> {
        let crop = self.crop_frame(offsets);
        let p = [f32::from(point.x), f32::from(point.y)].map(|v| f64::from(v / scale));
        if let Some((grip, distance)) = GRIPS
            .map(|grip| {
                let [x, y] = crop.grip(grip);
                (grip, (p[0] - x).hypot(p[1] - y))
            })
            .into_iter()
            .min_by(|a, b| a.1.total_cmp(&b.1))
            && distance * f64::from(scale) <= 8.
        {
            return Some(grip);
        }
        let [x, y] = crop.local(p);
        (x >= 0. && x <= crop.size[0] && y >= 0. && y <= crop.size[1]).then_some([0, 0])
    }

    fn page_point(self, [x, y]: Position, scale: f32) -> Point<Pixels> {
        let [x, y] = self.source.world([x, y]);
        point(px(x as f32 * scale), px(y as f32 * scale))
    }
}

pub(in crate::word) struct CropDrag {
    page: usize,
    position: Pos,
    start: [f32; 4],
    grip: [i8; 2],
    anchor: Position,
}

impl WordTab {
    pub(in crate::word) fn start_crop_drag(&mut self, hit: &ObjectHit, at: Point<Pixels>) -> bool {
        let Some(start) = self.crop_offsets() else {
            return false;
        };
        let geometry = Geometry::new(hit);
        let scale = self.viewport.stack.scale;
        let p = at - self.bounds.get().origin - self.viewport.stack.sheet(hit.page).origin;
        let Some(grip) = geometry.pick(start, p, scale) else {
            return false;
        };
        self.picture.crop_drag = Some(CropDrag {
            page: hit.page,
            position: hit.pos(),
            start,
            grip,
            anchor: geometry.local(p, scale),
        });
        true
    }

    pub(super) fn move_crop_drag(&mut self, at: Point<Pixels>) -> bool {
        let Some(drag) = self.picture.crop_drag.as_ref() else {
            return false;
        };
        let (start, grip, anchor, page) = (drag.start, drag.grip, drag.anchor, drag.page);
        let position = drag.position.clone();
        let source = self.crop_source_preview();
        let layout = source.map_or_else(|| self.session.layout(), |frame| frame.layout.clone());
        let Some(hit) = layout.object(&position, page) else {
            return false;
        };
        if !self.viewport.stack.visible().contains(&hit.page) {
            return false;
        }
        let geometry = Geometry::new(&hit);
        let p = at - self.bounds.get().origin - self.viewport.stack.sheet(hit.page).origin;
        let local = geometry.local(p, self.viewport.stack.scale);
        let grip = std::array::from_fn(|i| if geometry.flip[i] { -grip[i] } else { grip[i] });
        let delta = std::array::from_fn(|i| {
            let sign = if geometry.flip[i] { -1. } else { 1. };
            (sign * (local[i] - anchor[i]) / geometry.source.size[i].max(0.01)) as f32
        });
        self.update_crop_drag(start, grip, delta)
    }

    pub(in crate::word) fn crop_layer<Editor: crate::Host>(
        &self,
        hit: &ObjectHit,
        overflow: Option<Arc<RenderImage>>,
        cx: &Context<Editor>,
    ) -> Div {
        let Some(offsets) = self.crop_offsets() else {
            return div();
        };
        let scale = self.viewport.stack.scale;
        let paper = self.viewport.stack.sheet(hit.page);
        let area = hit.bounds();
        let image = Bounds::new(
            paper.origin + point(px(area.x * scale), px(area.y * scale)),
            size(px(area.w * scale), px(area.h * scale)),
        );
        // Include the full 16px grip hit boxes. The rotated source and its
        // bounding box share a center, now relative to this layer.
        let layer = image.dilate(px(8.));
        let mut geometry = Geometry::new(hit);
        geometry.source.center = [layer.size.width, layer.size.height]
            .map(|length| f64::from(f32::from(length) / scale) / 2.);
        let [w, h] = geometry.source.size;
        let crop = geometry.crop_frame(offsets);
        let active = self.picture.crop_drag.as_ref().map(|d| d.grip);
        let accent = rgb(0x1564d2);
        let [l, t, r, b] = geometry.kept(offsets);
        let mut result = vec![
            gpui::canvas(
                |_, _, _| (),
                move |bounds, _, window, _| {
                    if let Some(raster) = overflow {
                        let offset = bounds.origin - layer.origin;
                        paint_overflow(
                            window,
                            Bounds::new(image.origin + offset, image.size),
                            Bounds::new(paper.origin + offset, paper.size),
                            raster,
                        );
                    }
                    let positions = |[l, t, r, b]: [f64; 4]| {
                        [[l, t], [r, t], [r, b], [l, b]]
                            .map(|p| bounds.origin + geometry.page_point(p, scale))
                    };
                    for band in [[0., 0., w, t], [0., t, l, b], [r, t, w, b], [0., b, w, h]] {
                        if band[0] < band[2] && band[1] < band[3] {
                            paint_polygon(
                                window,
                                PathBuilder::fill(),
                                positions(band),
                                rgba(0x00000066),
                            );
                        }
                    }
                    paint_polygon(
                        window,
                        PathBuilder::stroke(px(1.)),
                        positions([l, t, r, b]),
                        accent,
                    );
                    // Crop brackets distinguish trimming from the normal round resize grips.
                    // Keep their stroke width constant as the document zoom changes.
                    let arm = (10. / f64::from(scale)).min((r - l).min(b - t) / 4.);
                    for [gx, gy] in GRIPS {
                        let x = (l + r) / 2. + f64::from(gx) * (r - l) / 2.;
                        let y = (t + b) / 2. + f64::from(gy) * (b - t) / 2.;
                        let (p, q) = match (gx, gy) {
                            (0, _) => ([x - arm * 0.65, y], [x + arm * 0.65, y]),
                            (_, 0) => ([x, y - arm * 0.65], [x, y + arm * 0.65]),
                            _ => ([x - f64::from(gx) * arm, y], [x, y - f64::from(gy) * arm]),
                        };
                        let ink = if active == Some([gx, gy]) {
                            accent
                        } else {
                            rgb(0x171717)
                        };
                        for (width, color) in [(5., rgb(0xffffff)), (3., ink)] {
                            let mut path = PathBuilder::stroke(px(width));
                            let screen = |p| bounds.origin + geometry.page_point(p, scale);
                            path.move_to(screen(p));
                            path.line_to(screen([x, y]));
                            path.line_to(screen(q));
                            if let Ok(path) = path.build() {
                                window.paint_path(path, color);
                            }
                        }
                    }
                },
            )
            .absolute()
            .inset_0()
            .size_full()
            .into_any_element(),
            desktop_shell::handles::frame(crop.bounds(), scale)
                .debug_selector(|| "word-crop-frame".into())
                .cursor(if active == Some([0, 0]) {
                    CursorStyle::ClosedHand
                } else {
                    CursorStyle::OpenHand
                })
                .into_any_element(),
        ];
        for grip in GRIPS {
            let [x, y] = crop.grip(grip).map(|v| px(v as f32 * scale));
            result.push(
                div()
                    .absolute()
                    .left(x - px(8.))
                    .top(y - px(8.))
                    .size(px(16.))
                    .debug_selector(move || format!("word-crop-grip-{}-{}", grip[0], grip[1]))
                    .cursor(Control::Resize(grip).cursor(crop.angle))
                    .into_any_element(),
            );
        }
        let hit = hit.clone();
        div()
            .absolute()
            .left(layer.left())
            .top(layer.top())
            .w(layer.size.width)
            .h(layer.size.height)
            .children(result)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |editor, event: &MouseDownEvent, w, cx| {
                    w.prevent_default();
                    if let Some(tab) = editor.word_mut()
                        && tab.start_crop_drag(&hit, event.position)
                    {
                        cx.notify();
                    }
                    w.focus(editor.focus(), cx);
                    cx.stop_propagation();
                }),
            )
    }
}

// Keep in-page compositing intact, including translucent pictures. Each
// outside strip samples the same full image without overlapping its neighbors.
fn paint_overflow(
    window: &mut Window,
    image: Bounds<Pixels>,
    paper: Bounds<Pixels>,
    raster: Arc<RenderImage>,
) {
    let (l, t, r, b) = (image.left(), image.top(), image.right(), image.bottom());
    let top = paper.top().clamp(t, b);
    let bottom = paper.bottom().clamp(t, b);
    for [x0, y0, x1, y1] in [
        [l, t, r, top],
        [l, bottom, r, b],
        [l, top, paper.left().min(r), bottom],
        [paper.right().max(l), top, r, bottom],
    ] {
        if x0 < x1 && y0 < y1 {
            let strip = Bounds::new(point(x0, y0), size(x1 - x0, y1 - y0));
            let _ = window.paint_image(strip, image, Default::default(), raster.clone(), 0, false);
        }
    }
}

fn paint_polygon(
    window: &mut Window,
    mut path: PathBuilder,
    [a, b, c, d]: [Point<Pixels>; 4],
    color: Rgba,
) {
    path.move_to(a);
    for p in [b, c, d] {
        path.line_to(p);
    }
    path.close();
    if let Ok(path) = path.build() {
        window.paint_path(path, color);
    }
}

#[cfg(test)]
mod tests {
    use super::{BoxFrame, GRIPS, Geometry, point, px};

    #[test]
    fn crop_grips_follow_source_flips_rotation_and_zoom() {
        let geometry = Geometry {
            source: BoxFrame {
                center: [60., 80.],
                size: [100., 80.],
                angle: 37.,
            },
            flip: [true, true],
        };
        let offsets = [0.125, 0.25, 0.375, 0.125];
        assert_eq!(geometry.kept(offsets), [37.5, 10., 87.5, 60.]);
        let crop = geometry.crop_frame(offsets);
        for zoom in [0.75, 1., 2.25] {
            for grip in GRIPS {
                let [x, y] = crop.grip(grip);
                let p = point(px(x as f32 * zoom), px(y as f32 * zoom));
                assert_eq!(geometry.pick(offsets, p, zoom), Some(grip));
            }
            let [x, y] = crop.center;
            let p = point(px(x as f32 * zoom), px(y as f32 * zoom));
            assert_eq!(geometry.pick(offsets, p, zoom), Some([0, 0]));
        }
    }
}
