//! Picture edits use PDF user coordinates for existing artwork and displayed
//! bottom-left coordinates for added images, including QR codes.
use super::{BoxFrame, handles, plan::view_to_added};
use crate::geometry::{Rect, view_to_user};
use skaf_pdf_engine::{AddedContent, AddedImage, ContentTarget, Edit, ImageEdit, render::PageInfo};
use std::sync::Arc;

pub(super) enum ImageSource {
    New {
        name: String,
        bytes: Arc<Vec<u8>>,
        shape: [f64; 2],
    },
    QrCode {
        index: Option<usize>,
        text: String,
        bytes: Arc<Vec<u8>>,
    },
    Existing(PicturePlacement),
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum PictureTarget {
    Image(usize),
    Vector(usize),
    // Index among the page's added items, independent of the artwork inventory.
    Added(usize),
}

#[derive(Clone, Copy)]
pub(super) struct PicturePlacement {
    pub(super) qr_code: bool,
    pub(super) target: PictureTarget,
    pub(super) area: BoxFrame,
}

// The inventory rectangle is axis-aligned. Recover the actual sides of a
// rotated bitmap from its unit-square matrix, including page rotation.
pub(super) fn image_frame(
    image: &skaf_pdf_engine::PageImage,
    info: &PageInfo,
    bounds: Rect,
) -> BoxFrame {
    let frame = BoxFrame::from_rect(bounds);
    let [a, b, c, d, _, _] = image.matrix;
    let (w, h) = (a.hypot(b), c.hypot(d));
    if image.is_form || w * h < 1e-9 || (a * c + b * d).abs() > 1e-5 * w * h {
        return frame;
    }
    let unit = handles::unit(info);
    BoxFrame {
        size: [w / unit, h / unit],
        angle: handles::normalize(f64::from(info.rotation) - b.atan2(a).to_degrees()),
        ..frame
    }
}

pub(super) fn added_frame(info: &PageInfo, image: &AddedImage) -> BoxFrame {
    BoxFrame {
        angle: image.angle,
        ..BoxFrame::from_rect(view_to_added(info, image.rect))
    }
}

// Map the old local axes to the new ones in PDF user space. A resize
// along the rotated edges must not stretch the axis-aligned bounding box.
fn transform(info: &PageInfo, from: BoxFrame, to: BoxFrame) -> [f64; 6] {
    let old = handles::to_pdf(from, info);
    let new = handles::to_pdf(to, info);
    let (s, c) = old.rotation.to_radians().sin_cos();
    let (sin, cos) = new.rotation.to_radians().sin_cos();
    let sx = new.size[0] / old.size[0];
    let sy = new.size[1] / old.size[1];
    let a = cos * sx * c + sin * sy * s;
    let b = sin * sx * c - cos * sy * s;
    let d = sin * sx * s + cos * sy * c;
    let c = cos * sx * s - sin * sy * c;
    let [x, y] = old.center;
    [
        a,
        b,
        c,
        d,
        new.center[0] - a * x - c * y,
        new.center[1] - b * x - d * y,
    ]
}

impl PicturePlacement {
    pub(super) fn from_target(
        target: ContentTarget,
        area: BoxFrame,
        qr_code: bool,
    ) -> Option<Self> {
        let target = match target {
            ContentTarget::Image(index) => PictureTarget::Image(index),
            ContentTarget::Vector(index) => PictureTarget::Vector(index),
            ContentTarget::Text(_) => return None,
        };
        Some(Self {
            qr_code,
            target,
            area,
        })
    }
}
impl ImageSource {
    pub(super) fn edit(
        &self,
        page: usize,
        info: &PageInfo,
        area: BoxFrame,
        added: Option<&AddedImage>,
    ) -> Option<Edit> {
        let rect = area.unrotated_bounds();
        let [w, h] = area.size;
        if w < 1. || h < 1. {
            return None;
        }
        Some(match self {
            ImageSource::New { name, bytes, .. } => Edit::AddImage {
                page,
                rect: Some(view_to_added(info, rect)),
                name: name.clone(),
                bytes: bytes.clone(),
            },
            ImageSource::QrCode {
                index, text, bytes, ..
            } => Edit::SetQrCode {
                page,
                index: *index,
                rect: view_to_added(info, rect),
                angle: area.angle,
                text: text.clone(),
                png: bytes.clone(),
            },
            ImageSource::Existing(original) => {
                if original.area == area {
                    return None;
                }
                match original.target {
                    PictureTarget::Vector(index) => Edit::MoveVectorArtwork {
                        page,
                        index,
                        rect: view_to_user(info, rect),
                    },
                    PictureTarget::Image(index) => Edit::EditPageImage {
                        page,
                        index,
                        change: if original.area.angle == 0. && area.angle == 0. {
                            ImageEdit::Move(view_to_user(info, rect))
                        } else {
                            ImageEdit::Transform(transform(info, original.area, area))
                        },
                    },
                    PictureTarget::Added(index) => {
                        let mut image = added?.clone();
                        image.rect = view_to_added(info, rect);
                        image.angle = area.angle;
                        Edit::UpdateContent {
                            page,
                            index,
                            content: AddedContent::Image(image),
                        }
                    }
                }
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn existing_artwork_requires_a_change_and_added_items_require_the_original() {
        let info = super::super::plan::test_page();
        let rect = [5., 10., 25., 40.];
        let mut placement = PicturePlacement::from_target(
            ContentTarget::Image(4),
            BoxFrame::from_rect(rect),
            false,
        )
        .unwrap();
        assert!(
            ImageSource::Existing(placement)
                .edit(0, &info, BoxFrame::from_rect(rect), None)
                .is_none()
        );
        let moved = [10., 20., 30., 50.];
        assert!(
            matches!(ImageSource::Existing(placement).edit(0, &info, BoxFrame::from_rect(moved), None), Some(Edit::EditPageImage {index:4, change: ImageEdit::Move(r),..}) if r == view_to_user(&info,moved))
        );
        placement.target = PictureTarget::Added(0);
        assert!(
            ImageSource::Existing(placement)
                .edit(0, &info, BoxFrame::from_rect(moved), None)
                .is_none()
        );
        assert!(
            PicturePlacement::from_target(ContentTarget::Text(0), BoxFrame::from_rect(rect), false)
                .is_none()
        );
    }

    #[test]
    fn qr_code_replacement_flips_y_and_rejects_tiny_rectangles() {
        let info = super::super::plan::test_page();
        let source = ImageSource::QrCode {
            index: Some(3),
            text: "abc".into(),
            bytes: Arc::new(vec![7]),
        };
        assert!(
            source
                .edit(2, &info, BoxFrame::from_rect([0., 0., 0.5, 2.]), None)
                .is_none()
        );
        assert!(
            matches!(source.edit(2, &info, BoxFrame::from_rect([1.,2.,8.,9.]), None), Some(Edit::SetQrCode {page:2,index:Some(3),rect,..}) if rect == [1.,291.,8.,298.])
        );
    }

    #[test]
    fn new_and_added_images_keep_their_source_and_vectors_use_pdf_space() {
        use skaf_pdf_engine::Session;
        let rect = [10., 20., 50., 80.];
        let mut session = Session::new();
        let bytes = session.create_blank(200., 300., 1).unwrap();
        let id = session.open_new("images.pdf", bytes).unwrap();
        let info = &session.get(id).unwrap().info.pages[0];
        let mut png = std::io::Cursor::new(Vec::new());
        image::RgbaImage::new(2, 2)
            .write_to(&mut png, image::ImageFormat::Png)
            .unwrap();
        let source = ImageSource::New {
            name: "mark.png".into(),
            bytes: Arc::new(png.into_inner()),
            shape: [2., 2.],
        };
        let edit = source
            .edit(0, info, BoxFrame::from_rect(rect), None)
            .unwrap();
        session.apply(id, edit).unwrap();
        let doc = session.get(id).unwrap();
        let info = &doc.info.pages[0];
        let image = super::super::added_image(doc, 0, 0).unwrap();
        assert_eq!(image.rect, view_to_added(info, rect));
        let moved = [20., 30., 60., 90.];
        let source = ImageSource::Existing(PicturePlacement {
            target: PictureTarget::Added(0),
            area: BoxFrame::from_rect(rect),
            qr_code: false,
        });
        let Some(Edit::UpdateContent {
            content: AddedContent::Image(next),
            ..
        }) = source.edit(0, info, BoxFrame::from_rect(moved), Some(image))
        else {
            panic!("expected image update")
        };
        assert_eq!(next.rect, view_to_added(info, moved));
        assert_eq!(next.image, image.image);
        let vector = PicturePlacement::from_target(
            ContentTarget::Vector(3),
            BoxFrame::from_rect(rect),
            false,
        )
        .unwrap();
        assert!(
            matches!(ImageSource::Existing(vector).edit(0,info,BoxFrame::from_rect(moved),None), Some(Edit::MoveVectorArtwork{index:3,rect,..}) if rect==view_to_user(info,moved))
        );
    }
}
