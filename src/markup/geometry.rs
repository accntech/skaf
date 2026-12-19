use super::{BoxControl, BoxFrame, corners, editable_tool, ink, mark_tool, normalize};
use crate::{
    Tool,
    geometry::{Rect, dimensions, user_to_view, view_to_user},
};
use anyhow::{Context as _, Result};
use baya_pdf_engine::{DocId, Document, Edit, render::Annotation};

#[derive(Clone, Copy)]
pub(super) struct Frame {
    pub bounds: Rect,
    pub doc: DocId,
    pub generation: u64,
    pub page_number: usize,
    pub page: [f64; 2],
    pub(super) minimum: [f64; 2],
    pub uniform: bool,
    pub(super) read_only: bool,
    pub(super) locked: bool,
    pub rectangle: Option<corners::Rectangle>,
    /// Local axes for note symbols, rectangles and pencil strokes.
    pub symbol: Option<BoxFrame>,
}

impl Frame {
    pub fn for_mark(doc: &Document, page: usize, annotation: &Annotation) -> Option<Self> {
        let minimum = doc.annotation_resize_minimum(page, annotation.index)?;
        Self::new(doc, annotation, Some(minimum))
    }

    pub fn for_comment(doc: &Document, annotation: &Annotation) -> Option<Self> {
        let page = annotation.page;
        if doc.allows_annotation()
            && editable_tool(annotation).is_some()
            && let Some(frame) = Self::for_mark(doc, page, annotation)
        {
            return Some(frame);
        }
        if !doc.annotation_visible_on_page(page, annotation.index) {
            return None;
        }
        Self::new(doc, annotation, None)
    }

    fn new(doc: &Document, annotation: &Annotation, resize: Option<[f64; 2]>) -> Option<Self> {
        let page = annotation.page;
        let info = doc.info.pages.get(page)?;
        let [w, h] = resize.unwrap_or_default();
        let shown = |rect| user_to_view(info, annotation.shown(rect, info.rotation));
        let bounds = shown(annotation.rect.map(f64::from));
        let size = dimensions(bounds);
        if !size.iter().all(|v| v.is_finite() && *v > 0.) {
            return None;
        }
        let mut minimum = dimensions(shown([0., 0., w, h]));
        for axis in 0..2 {
            minimum[axis] = minimum[axis].max(4.).min(size[axis]);
        }
        let pencil = mark_tool(annotation) == Some(Tool::Pen);
        let orientation = match annotation.subtype.as_str() {
            "Text" => doc.note_orientation(page, annotation.index),
            "Square" => doc.rectangle_orientation(page, annotation.index),
            "Ink" if pencil => doc.ink_orientation(page, annotation.index),
            _ => None,
        };
        let mut symbol = orientation.map(|[angle, aspect]| {
            // Unrotated rectangles keep the user's displayed width and height axes
            // even on a page whose PDF /Rotate is 90 or 270 degrees.
            if annotation.subtype == "Square" && angle == 0. {
                return BoxFrame::from_rect(bounds);
            }
            let angle = normalize(
                angle
                    + if annotation.no_rotate {
                        0.
                    } else {
                        f64::from(info.rotation)
                    },
            );
            let (s, c) = angle.to_radians().sin_cos();
            let h = size[0] / (c.abs() * aspect + s.abs());
            BoxFrame {
                angle,
                size: [h * aspect, h],
                ..BoxFrame::from_rect(bounds)
            }
        });
        if pencil {
            // New drawings start upright on the displayed page. Only offer
            // rotation when we can preview and edit the actual stroke points.
            let shape = symbol.unwrap_or_else(|| BoxFrame::from_rect(bounds));
            symbol = ink::Paths::read(doc, page, annotation.index, shape).map(|paths| {
                minimum = paths.minimum();
                shape
            });
        }
        let rectangle = if annotation.subtype == "Square" {
            symbol.and_then(|shape| {
                corners::Rectangle::new(
                    doc,
                    annotation,
                    shape,
                    orientation.is_some_and(|[angle, _]| angle != 0.),
                )
            })
        } else {
            None
        };
        Some(Self {
            bounds,
            symbol,
            rectangle,
            doc: doc.id,
            generation: doc.edit_generation(),
            page_number: page,
            page: [info.width.into(), info.height.into()],
            minimum,
            uniform: annotation.subtype == "Text",
            read_only: resize.is_none(),
            locked: annotation.locked,
        })
    }

    pub fn size(self) -> [f64; 2] {
        self.symbol
            .map_or_else(|| dimensions(self.bounds), |f| f.size)
    }

    pub fn change_symbol(
        self,
        control: BoxControl,
        from: [f64; 2],
        to: [f64; 2],
        shift: bool,
    ) -> Option<BoxFrame> {
        let mut next =
            self.symbol?
                .drag_with_minimum(control, from, to, shift, self.page, self.minimum);
        if control == BoxControl::Rotate {
            let bounds = next.bounds();
            if (0..2).any(|i| bounds[i + 2] - bounds[i] > self.page[i]) {
                return self.symbol;
            }
            let clipped = crate::geometry::move_within(bounds, [0.; 2], self.page);
            next.center = BoxFrame::from_rect(clipped).center;
        }
        Some(next)
    }

    pub fn current(&self, doc: &Document, page: usize) -> bool {
        self.doc == doc.id
            && self.page_number == page
            && self.generation == doc.edit_generation()
            && (self.read_only || doc.allows_annotation())
            && !doc.comments_hidden()
    }

    pub fn edit(
        self,
        doc: &Document,
        index: usize,
        bounds: Rect,
        symbol: Option<BoxFrame>,
    ) -> Result<Edit> {
        let page = self.page_number;
        let info = doc.info.pages.get(page).context("Page unavailable.")?;
        let annotation = doc
            .info
            .annotations
            .iter()
            .find(|a| a.page == page && a.index == index)
            .context("Select the mark again.")?;
        let rect = annotation.rect_for_shown(view_to_user(info, bounds), info.rotation);
        if let Some(shape) = symbol {
            let angle = normalize(
                shape.angle
                    - if annotation.no_rotate {
                        0.
                    } else {
                        f64::from(info.rotation)
                    },
            );
            if annotation.subtype == "Ink" {
                let from = self.symbol.context("Select the drawing again.")?;
                let paths = ink::Paths::read(doc, page, index, from)
                    .context("Drawing points unavailable.")?;
                return Ok(Edit::TransformInk {
                    page,
                    index,
                    rect,
                    angle,
                    aspect: shape.size[0] / shape.size[1],
                    strokes: paths.map(shape, |[x, y]| info.view_to_user_f64(x, y)),
                });
            }
            if annotation.subtype == "Square" {
                if shape.angle == 0.
                    && doc
                        .rectangle_orientation(page, index)
                        .is_some_and(|o| o[0] == 0.)
                {
                    return Ok(Edit::ResizeAnnotation { page, index, rect });
                }
                return Ok(Edit::TransformRectangle {
                    page,
                    index,
                    rect,
                    angle,
                    aspect: shape.size[0] / shape.size[1],
                });
            }
            return Ok(Edit::TransformNote {
                page,
                index,
                rect,
                angle,
                aspect: shape.size[0] / shape.size[1],
            });
        }
        Ok(Edit::ResizeAnnotation { page, index, rect })
    }

    pub fn resize(self, grip: Grip, delta: [f64; 2], proportional: bool) -> Rect {
        let mut next = self.bounds;
        let size = dimensions(self.bounds);
        let mut wanted = size;
        let mut limit = size;
        for (axis, dir) in grip.0.into_iter().enumerate() {
            let opposite = if dir < 0 {
                self.bounds[axis + 2]
            } else {
                self.bounds[axis]
            };
            limit[axis] = if dir < 0 {
                opposite
            } else {
                self.page[axis] - opposite
            };
            wanted[axis] += delta[axis] * f64::from(dir);
        }
        if grip.corner() && (proportional || self.uniform) {
            let [w, h] = size;
            let factor = ((wanted[0] * w + wanted[1] * h) / (w * w + h * h))
                .max((self.minimum[0] / w).max(self.minimum[1] / h))
                .min((limit[0] / w).min(limit[1] / h).max(0.));
            wanted = [w * factor, h * factor];
        }
        for (axis, dir) in grip.0.into_iter().enumerate() {
            let length = wanted[axis]
                .max(self.minimum[axis])
                .min(limit[axis].max(0.));
            if dir < 0 {
                next[axis] = next[axis + 2] - length;
            }
            if dir > 0 {
                next[axis + 2] = next[axis] + length;
            }
        }
        next
    }

    // Small icons get a little extra space around them. Handles should never
    // cover the central area where the user grabs the mark to move it.
    pub(super) fn border(self, zoom: f32) -> [f32; 4] {
        let [l, t, r, b] = self.bounds.map(|v| v as f32 * zoom);
        let pad_x = 3.5_f32.max((20. - (r - l)) * 0.5);
        let pad_y = 3.5_f32.max((20. - (b - t)) * 0.5);
        let [w, h] = self.page.map(|v| v as f32 * zoom);
        [
            (l - pad_x).max(4.),
            (t - pad_y).max(4.),
            (r + pad_x).min(w - 4.),
            (b + pad_y).min(h - 4.),
        ]
    }

    pub(super) fn handles(self, zoom: f32) -> impl Iterator<Item = (Grip, [f32; 2])> {
        let [l, t, r, b] = self.border(zoom);
        let xs = [l, (l + r) * 0.5, r];
        let ys = [t, (t + b) * 0.5, b];
        [
            [-1, -1],
            [1, -1],
            [-1, 1],
            [1, 1],
            [-1, 0],
            [1, 0],
            [0, -1],
            [0, 1],
        ]
        .into_iter()
        .map(Grip)
        .filter(move |g| {
            g.corner()
                || !self.uniform
                    && if g.0[0] == 0 {
                        r - l >= 28.
                    } else {
                        b - t >= 28.
                    }
        })
        .map(move |g| (g, [xs[(g.0[0] + 1) as usize], ys[(g.0[1] + 1) as usize]]))
    }

    pub(super) fn has_handles(self) -> bool {
        !self.read_only
    }

    pub fn pick(self, at: [f64; 2], zoom: f32) -> Option<BoxControl> {
        if !self.has_handles() {
            return None;
        }
        if let Some(shape) = self.symbol {
            let hit = shape.pick(at, 1. / f64::from(zoom), self.page);
            if !matches!(hit, Some(BoxControl::Rotate | BoxControl::Resize(_)))
                && let Some(rect) = self.rectangle
            {
                // Near full radius two targets can overlap. Use the nearest
                // visible center and leave the empty parts of the corners clear.
                return rect
                    .widgets(shape, zoom)
                    .map(|(dir, [x, y])| (dir, (x - at[0]).hypot(y - at[1]) * f64::from(zoom)))
                    .filter(|(_, d)| *d <= 7.)
                    .min_by(|(_, a), (_, b)| a.total_cmp(b))
                    .map(|(dir, _)| BoxControl::Radius(dir));
            }
            return hit;
        }
        let [x, y] = at.map(|v| v as f32 * zoom);
        self.handles(zoom).find_map(|(g, [u, v])| {
            ((u - x).abs() <= 6. && (v - y).abs() <= 6.).then_some(BoxControl::Resize(g.0))
        })
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct Grip(pub [i8; 2]);

impl Grip {
    fn corner(self) -> bool {
        !self.0.contains(&0)
    }
}

#[cfg(test)]
mod tests {
    use super::{DocId, Frame, Grip};

    fn frame() -> Frame {
        Frame {
            bounds: [50., 60., 150., 110.],
            page: [300., 400.],
            minimum: [8., 6.],
            uniform: false,
            read_only: false,
            locked: false,
            symbol: None,
            rectangle: None,
            doc: DocId(5),
            generation: 1,
            page_number: 0,
        }
    }

    #[test]
    fn edges_change_one_dimension_and_corners_keep_the_opposite_anchor() {
        let f = frame();
        for zoom in [0.5, 1., 3.75] {
            assert_eq!(f.handles(zoom).count(), 8);
            for (grip, point) in f.handles(zoom) {
                let at = point.map(|v| f64::from(v / zoom));
                assert_eq!(f.pick(at, zoom), Some(super::BoxControl::Resize(grip.0)));
                let result = f.resize(grip, [10., 7.], false);
                for (axis, dir) in grip.0.into_iter().enumerate() {
                    let amount = [10., 7.][axis];
                    assert_eq!(
                        result[axis] - f.bounds[axis],
                        if dir < 0 { amount } else { 0. }
                    );
                    assert_eq!(
                        result[axis + 2] - f.bounds[axis + 2],
                        if dir > 0 { amount } else { 0. }
                    );
                }
            }
        }
        assert_eq!(
            f.resize(Grip([-1, 0]), [200., 50.], false),
            [142., 60., 150., 110.]
        );
        assert_eq!(
            f.resize(Grip([1, 1]), [500., 800.], false),
            [50., 60., 300., 400.]
        );
        assert_eq!(
            f.resize(Grip([1, 1]), [500., 800.], true),
            [50., 60., 300., 185.]
        );
    }

    #[test]
    fn imported_icons_keep_their_native_proportions() {
        let f = Frame {
            uniform: true,
            bounds: [20., 40., 40., 60.],
            ..frame()
        };
        for zoom in [0.25, 1., 4.] {
            assert_eq!(f.handles(zoom).count(), 4);
            assert_eq!(f.pick([30., 50.], zoom), None);
        }
        assert_eq!(
            f.resize(Grip([1, 1]), [20., 0.], false),
            [20., 40., 50., 70.]
        );
        assert_eq!(
            f.resize(Grip([-1, -1]), [-200., -200.], false),
            [0., 20., 40., 60.]
        );
    }

    #[test]
    fn comment_frames_choose_resize_or_symbol_edits_and_expire_after_commit() {
        use super::{BoxControl, Edit};
        use baya_pdf_engine::{NewAnnotation, Session, Shape, Style};
        for shape in [
            Shape::Rectangle {
                rect: [60., 60., 140., 120.],
            },
            Shape::Note {
                at: [80., 100.],
                icon: Default::default(),
            },
        ] {
            let mut session = Session::new();
            let bytes = session.create_blank(200., 200., 1).unwrap();
            let id = session.open_new("shapes.pdf", bytes).unwrap();
            session
                .apply(
                    id,
                    Edit::AddAnnotation(NewAnnotation {
                        page: 0,
                        style: Style::default_for(&shape),
                        shape,
                        author: String::new(),
                        contents: String::new(),
                    }),
                )
                .unwrap();
            let doc = session.get(id).unwrap();
            let mark = &doc.info.annotations[0];
            let frame = Frame::for_comment(doc, mark).unwrap();
            assert!(frame.current(doc, 0));
            assert!(!frame.current(doc, 1));
            assert!(frame.edit(doc, 42, frame.bounds, None).is_err());
            assert!(matches!(
                frame.edit(doc, mark.index, frame.bounds, None).unwrap(),
                Edit::ResizeAnnotation { .. }
            ));
            let original = frame.symbol.unwrap();
            if mark.subtype == "Square" {
                assert!(matches!(
                    frame
                        .edit(doc, mark.index, frame.bounds, Some(original))
                        .unwrap(),
                    Edit::ResizeAnnotation { .. }
                ));
            }
            let [x, y] = original.center;
            let rotated = frame
                .change_symbol(BoxControl::Rotate, [x + 10., y], [x, y + 10.], true)
                .unwrap();
            let edit = frame
                .edit(doc, mark.index, rotated.bounds(), Some(rotated))
                .unwrap();
            match (&edit, mark.subtype.as_str()) {
                (Edit::TransformNote { angle, .. }, "Text")
                | (Edit::TransformRectangle { angle, .. }, "Square") => assert_eq!(*angle, 90.),
                _ => panic!("expected a rotated symbol"),
            }
            let (_, style) = crate::markup::Appearance::existing(doc, mark).unwrap();
            assert!(style.edits(&style, 0, mark.index).is_empty());
            session.apply(id, edit).unwrap();
            assert!(!frame.current(session.get(id).unwrap(), 0));
        }
    }
}
