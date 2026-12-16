//! Work in the drawing's own axes so the preview and the saved /InkList
//! keep the same stroke weight and margins, including after a turn.
use super::*;
use crate::content::handles::bounds_of;

pub(super) struct Paths {
    lines: Vec<Vec<[f64; 2]>>,
    size: [f64; 2],
    inner: [f64; 4],
}

impl Paths {
    pub fn read(doc: &Document, page: usize, index: usize, frame: BoxFrame) -> Option<Self> {
        let info = doc.info.pages.get(page)?;
        let mut lines = doc.resize_strokes(page, index)?;
        for p in lines.iter_mut().flatten() {
            *p = frame.local(info.user_to_view_f64(p[0], p[1]));
        }
        let inner = bounds_of(lines.iter().flatten().copied());
        Some(Self {
            lines,
            size: frame.size,
            inner,
        })
    }

    pub fn minimum(&self) -> [f64; 2] {
        std::array::from_fn(|i| {
            let margin = self.inner[i].max(0.) + (self.size[i] - self.inner[i + 2]).max(0.);
            (margin + 1.).max(4.).min(self.size[i])
        })
    }

    pub fn map<P, Line: FromIterator<P>>(
        &self,
        target: BoxFrame,
        project: impl Fn([f64; 2]) -> P,
    ) -> Vec<Line> {
        let point = |p: &[f64; 2]| {
            let local = std::array::from_fn(|i| {
                let low = self.inner[i];
                let high = self.inner[i + 2];
                // A straight stroke can acquire a tiny extent after a rotation round trip.
                let fraction = if high - low > 1e-6 {
                    (p[i] - low) / (high - low)
                } else {
                    0.5
                };
                p[i] + fraction * (target.size[i] - self.size[i])
            });
            project(target.world(local))
        };
        self.lines
            .iter()
            .map(|line| line.iter().map(point).collect())
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::{BoxFrame, Frame};
    use baya_pdf_engine::{Edit, NewAnnotation, Session, Shape, Style};

    #[test]
    fn straight_pencil_line_stays_centered_and_locked_handles_are_inert() {
        let mut session = Session::new();
        let bytes = session.create_blank(200., 200., 1).unwrap();
        let id = session.open_new("Line.pdf", bytes).unwrap();
        let shape = Shape::Ink {
            strokes: vec![vec![[50., 100.], [150., 100.]]],
        };
        let style = Style::default_for(&shape);
        session
            .apply(
                id,
                Edit::AddAnnotation(NewAnnotation {
                    page: 0,
                    shape,
                    style,
                    author: String::new(),
                    contents: String::new(),
                }),
            )
            .unwrap();
        let doc = session.get(id).unwrap();
        let frame = Frame::for_mark(doc, 0, &doc.info.annotations[0]).unwrap();
        let original = frame.symbol.unwrap();
        let target = BoxFrame {
            angle: 90.,
            size: [original.size[0], 32.],
            ..original
        };
        let turn = frame.edit(doc, 0, target.bounds(), Some(target)).unwrap();
        session.apply(id, turn.clone()).unwrap();
        let doc = session.get(id).unwrap();
        let points = doc.resize_strokes(0, 0).unwrap();
        for (p, y) in points[0].iter().zip([150., 50.]) {
            assert!((p[0] - 100.).hypot(p[1] - y) < 0.0001);
        }
        let layer = doc
            .comment_layer(0, &[0])
            .unwrap()
            .unwrap()
            .render(1.)
            .unwrap();
        let alpha = |x: usize, y: usize| layer.rgba[4 * (layer.width as usize * y + x) + 3];
        assert!(alpha(100, 70) > 0);
        assert_eq!(alpha(70, 100), 0);
        session
            .apply(
                id,
                Edit::LockAnnotation {
                    page: 0,
                    index: 0,
                    locked: true,
                },
            )
            .unwrap();
        let doc = session.get(id).unwrap();
        let locked = Frame::for_comment(doc, &doc.info.annotations[0]).unwrap();
        let shape = locked.symbol.unwrap();
        assert_eq!(shape.angle, 90.);
        let border = shape.outline(1.);
        assert_eq!(
            locked.pick(border.rotation_handle(1., locked.page).1, 1.),
            None
        );
        assert_eq!(locked.pick(border.grip([1, 0]), 1.), None);
        assert!(session.apply(id, turn).is_err());
        assert_eq!(
            session.get(id).unwrap().resize_strokes(0, 0).unwrap(),
            points
        );
    }
}
