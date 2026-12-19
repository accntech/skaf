use crate::geometry::{Rect, user_to_view};
use baya_pdf_engine::{ComponentTarget, PageImage, TextBlock, VectorArtwork, render::PageInfo};

pub(super) struct MovedComponent {
    pub(super) target: ComponentTarget,
    pub(super) bounds: Rect,
    pub(super) text: Option<String>,
}

impl MovedComponent {
    pub(super) fn resolve(
        self,
        info: &PageInfo,
        blocks: &[TextBlock],
        images: &[PageImage],
        vectors: &[VectorArtwork],
    ) -> Option<(ComponentTarget, Rect)> {
        let matches = |rect: Rect| {
            rect.iter()
                .zip(self.bounds)
                .all(|(&actual, expected)| (actual - expected).abs() < 0.05)
        };
        let same = |rect| matches(user_to_view(info, rect));
        // Text reading order and clipped artwork can change after translation. Only retain an unambiguous match.
        let target = match self.target {
            ComponentTarget::Annotation(_) => self.target,
            ComponentTarget::Text(_) => ComponentTarget::Text(unique(
                blocks.iter().enumerate().filter_map(|(index, block)| {
                    (Some(&block.text) == self.text.as_ref() && same(block.rect)).then_some(index)
                }),
            )?),
            ComponentTarget::Image(_) => ComponentTarget::Image(unique(
                images
                    .iter()
                    .enumerate()
                    .filter_map(|(index, image)| same(image.rect).then_some(index)),
            )?),
            ComponentTarget::Vector(_) => ComponentTarget::Vector(unique(
                vectors
                    .iter()
                    .filter_map(|vector| same(vector.rect).then_some(vector.index)),
            )?),
        };
        Some((target, self.bounds))
    }
}
fn unique(mut matches: impl Iterator<Item = usize>) -> Option<usize> {
    let index = matches.next()?;
    matches.next().is_none().then_some(index)
}

pub(super) fn translated([l, t, r, b]: Rect, [x, y]: [f64; 2]) -> Rect {
    [l + x, t + y, r + x, b + y]
}

pub(super) fn enclosing_rect(a: Rect, b: Rect) -> Rect {
    [
        a[0].min(b[0]),
        a[1].min(b[1]),
        a[2].max(b[2]),
        a[3].max(b[3]),
    ]
}

pub(super) fn bounded_offset(bounds: Rect, delta: [f64; 2], size: [f64; 2]) -> [f64; 2] {
    std::array::from_fn(|axis| {
        delta[axis].clamp(
            (-bounds[axis]).min(0.),
            (size[axis] - bounds[axis + 2]).max(0.),
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::content::{plan::test_page, text::new_block};

    #[test]
    fn reselects_reordered_text_only_when_the_match_is_unique() {
        let page = test_page();
        let mut block = new_block([0., 10., 20., 40.]);
        block.text = "A".into();
        let item = || MovedComponent {
            target: ComponentTarget::Text(0),
            bounds: user_to_view(&page, block.rect),
            text: Some("A".into()),
        };
        let other = new_block(block.rect);
        assert_eq!(
            item()
                .resolve(&page, &[other, block.clone()], &[], &[])
                .unwrap()
                .0,
            ComponentTarget::Text(1)
        );
        assert!(
            item()
                .resolve(&page, &[block.clone(), block.clone()], &[], &[])
                .is_none()
        );
        assert!(item().resolve(&page, &[], &[], &[]).is_none());
    }

    #[test]
    fn group_translation_respects_outer_bounds_without_resizing() {
        let group = enclosing_rect([1., 2., 4., 6.], [3., 5., 9., 10.]);
        let offset = bounded_offset(group, [-20., 30.], [12., 14.]);
        assert_eq!(translated(group, offset), [0., 6., 8., 14.]);
    }

    #[test]
    fn artwork_reselection_rejects_ambiguous_bounds_and_preserves_annotation_ids() {
        use baya_pdf_engine::{Edit, Session};
        let mut session = Session::new();
        let bytes = crate::content::tests::page_fixture("0 0 1 rg 240 200 100 80 re f");
        let id = session.open_new("Artwork.pdf", bytes).unwrap();
        let mut png = std::io::Cursor::new(Vec::new());
        image::RgbImage::new(4, 3)
            .write_to(&mut png, image::ImageFormat::Png)
            .unwrap();
        session
            .apply(
                id,
                Edit::AddImage {
                    page: 0,
                    rect: Some([60., 340., 160., 420.]),
                    name: "Image.png".into(),
                    bytes: png.into_inner().into(),
                },
            )
            .unwrap();
        let doc = session.get(id).unwrap();
        let info = &doc.info.pages[0];
        let images = doc.page_images(0);
        let vectors = doc.canvas_vectors_job(0).unwrap()();
        let item = |target, rect| MovedComponent {
            target,
            bounds: user_to_view(info, rect),
            text: None,
        };
        let image = || item(ComponentTarget::Image(4), images[0].rect);
        assert_eq!(
            image().resolve(info, &[], &images, &vectors).unwrap().0,
            ComponentTarget::Image(0)
        );
        assert!(
            image()
                .resolve(info, &[], &[images[0].clone(), images[0].clone()], &vectors)
                .is_none()
        );
        let vector = || item(ComponentTarget::Vector(4), vectors[0].rect);
        assert_eq!(
            vector().resolve(info, &[], &images, &vectors).unwrap().0,
            ComponentTarget::Vector(vectors[0].index)
        );
        assert!(vector().resolve(info, &[], &images, &[]).is_none());
        let annotation = ComponentTarget::Annotation(7);
        assert_eq!(
            item(annotation, images[0].rect)
                .resolve(info, &[], &[], &[])
                .unwrap()
                .0,
            annotation
        );
    }
}
