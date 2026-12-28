//! Read-only page queries. Preserve original engine indices across every filter.
use super::{BoxFrame, InventoryKey, contains, intersects, picture::added_frame};
use crate::geometry::{Rect, dimensions, user_to_view};
use skaf_pdf_engine::{
    AddedContent, ContentTarget, Document, PageImage, TextBlock, VectorArtwork, render::PageInfo,
};
use std::collections::BTreeSet;

pub(super) struct Inventory {
    pub(super) key: InventoryKey,
    pub(super) blocks: Vec<TextBlock>,
    pub(super) frames: Vec<Option<skaf_pdf_engine::TextFrame>>,
    pub(super) images: Vec<PageImage>,
    // Keep the engine's image indices intact when hiding codes from artwork tools.
    pub(super) qr_images: BTreeSet<usize>,
    pub(super) vectors: Vec<VectorArtwork>,
}

impl Inventory {
    fn images_at(&self, user: [f64; 2]) -> impl Iterator<Item = (usize, &PageImage)> {
        self.images
            .iter()
            .enumerate()
            .rev()
            .filter(move |(_, image)| image.contains(user))
    }

    fn vectors_at(&self, user: [f64; 2], scale: f32) -> impl Iterator<Item = &VectorArtwork> {
        let tolerance = 2. / f64::from(scale).max(0.1);
        self.vectors
            .iter()
            .rev()
            .filter(move |path| path.contains(user, tolerance))
    }
    pub(super) fn picture_at(
        &self,
        at: [f64; 2],
        info: &PageInfo,
        scale: f32,
    ) -> Option<(usize, Rect, bool)> {
        let user = info.view_to_user_f64(at[0], at[1]);
        let pictures = self
            .images_at(user)
            .filter(|(index, _)| !self.qr_images.contains(index))
            .map(|(index, image)| (index, user_to_view(info, image.rect), false));
        let paths = self
            .vectors_at(user, scale)
            .map(|path| (path.index, user_to_view(info, path.rect), true));
        pictures.chain(paths).min_by(|a, b| {
            let area = |rect| dimensions(rect).into_iter().product::<f64>();
            area(a.1).total_cmp(&area(b.1))
        })
    }

    // Move chooses the foremost visible object. Edit Image instead picks the
    // smallest enclosing artwork and excludes QR objects.
    pub(super) fn component_at(
        &self,
        doc: &Document,
        info: &PageInfo,
        at: [f64; 2],
        scale: f32,
        text: Option<(usize, &TextBlock)>,
    ) -> Option<(ContentTarget, Rect)> {
        let user = info.view_to_user_f64(at[0], at[1]);
        // The image and path inventories are in paint order. Compare their foremost
        // hits with the text hit using operator positions shared across all three.
        let image = self
            .images_at(user)
            .find(|(_, image)| doc.image_shows_at(image, user))
            .map(|(index, image)| (ContentTarget::Image(index), image.rect, image.paint_order()));
        let vector = self.vectors_at(user, scale).next().map(|path| {
            (
                ContentTarget::Vector(path.index),
                path.rect,
                path.paint_order,
            )
        });
        let text =
            text.map(|(index, block)| (ContentTarget::Text(index), block.rect, block.paint_order));
        let (target, rect, _) = [image, vector, text]
            .into_iter()
            .flatten()
            .max_by_key(|hit| hit.2)?;
        let bounds = user_to_view(info, rect);
        Some((target, bounds))
    }

    pub(super) fn visible_bounds<'a>(
        &'a self,
        info: &'a PageInfo,
    ) -> impl Iterator<Item = Rect> + 'a {
        let page_box = [0., 0., f64::from(info.width), f64::from(info.height)];
        let bounds = self.blocks.iter().map(|block| block.rect).chain(
            self.images
                .iter()
                .enumerate()
                .filter(|(index, _)| !self.qr_images.contains(index))
                .map(|(_, image)| image.rect)
                .chain(self.vectors.iter().map(|v| v.rect)),
        );
        bounds
            .map(|rect| user_to_view(info, rect))
            .filter(move |rect| intersects(*rect, page_box))
    }
}

pub(super) fn page_codes(
    doc: &Document,
    page: usize,
) -> impl Iterator<Item = (usize, &skaf_pdf_engine::AddedImage)> {
    doc.added()
        .iter()
        .filter(move |item| item.page == page)
        .enumerate()
        .filter_map(|(index, item)| match &item.content {
            AddedContent::Image(image) if image.qr_text.is_some() => Some((index, image)),
            _ => None,
        })
}

pub(super) fn qr_at(
    doc: &Document,
    page: usize,
    at: [f64; 2],
) -> Option<(usize, BoxFrame, String)> {
    let info = doc.info.pages.get(page)?;
    let (index, image) = page_codes(doc, page)
        .filter(|(_, image)| {
            let area = added_frame(info, image);
            contains(area.rect(), area.local(at), 0.)
        })
        .last()?;
    Some((index, added_frame(info, image), image.qr_text.clone()?))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Tool;
    use skaf_pdf_engine::{Edit, Session};
    use std::sync::Arc;

    #[test]
    fn artwork_and_move_resolve_overlapping_codes_by_their_own_rules() {
        let mut session = Session::new();
        let bytes = session.create_blank(300., 400., 1).unwrap();
        let id = session.open_new("Hits.pdf", bytes).unwrap();
        let mut png = std::io::Cursor::new(Vec::new());
        image::RgbImage::new(24, 24)
            .write_to(&mut png, image::ImageFormat::Png)
            .unwrap();
        let bytes = Arc::new(png.into_inner());
        session
            .apply(
                id,
                Edit::AddImage {
                    page: 0,
                    rect: Some([50., 50., 110., 110.]),
                    name: "Photo.png".into(),
                    bytes: bytes.clone(),
                },
            )
            .unwrap();
        session
            .apply(
                id,
                Edit::SetQrCode {
                    page: 0,
                    index: None,
                    rect: [40., 40., 140., 140.],
                    angle: 0.,
                    text: "code".into(),
                    png: bytes,
                },
            )
            .unwrap();
        let doc = session.get(id).unwrap();
        let info = &doc.info.pages[0];
        let at = [80., 320.];
        let inventory = Inventory {
            key: (id, 0, doc.edit_generation(), Tool::EditImage),
            blocks: vec![],
            frames: vec![],
            images: doc.page_images(0),
            qr_images: BTreeSet::from([1]),
            vectors: vec![],
        };
        assert_eq!(inventory.visible_bounds(info).count(), 1);
        assert!(matches!(
            inventory.picture_at(at, info, 1.),
            Some((0, _, false))
        ));
        assert!(matches!(
            inventory.component_at(doc, info, at, 1., None),
            Some((ContentTarget::Image(1), _))
        ));
        let (index, _, text) = qr_at(doc, 0, at).unwrap();
        assert_eq!((index, text.as_str()), (1, "code"));
        for point in [[0., 0.], [301., 401.]] {
            assert!(inventory.picture_at(point, info, 1.).is_none());
            assert!(inventory.component_at(doc, info, point, 1., None).is_none());
            assert!(qr_at(doc, 0, point).is_none());
        }
        assert!(qr_at(doc, 1, at).is_none());
    }
}
