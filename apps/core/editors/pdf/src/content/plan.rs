use super::handles::{BoxFrame, to_pdf};
use crate::geometry::Rect;
use skaf_pdf_engine::{BlockStyle, ParagraphRequest, render::PageInfo};
use std::sync::Arc;

// The same flip converts between top-left view and bottom-left added-content coordinates.
pub(super) fn view_to_added(page: &PageInfo, [left, top, right, bottom]: Rect) -> Rect {
    let height = f64::from(page.height);
    [left, height - bottom, right, height - top]
}

pub(super) fn capped_scale(page: &PageInfo, requested: f32) -> f32 {
    let cap =
        (3200. / page.width.max(page.height)).min((8_000_000. / (page.width * page.height)).sqrt());
    requested.min(cap)
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum FrameSource {
    Automatic,
    Drawn,
    Saved,
}

impl FrameSource {
    pub(super) fn transformed(self, moved: bool) -> Self {
        if self == Self::Automatic && moved {
            Self::Drawn
        } else {
            self
        }
    }

    pub(super) fn original(self) -> Self {
        if self == Self::Saved {
            Self::Saved
        } else {
            Self::Automatic
        }
    }
}

pub(super) struct Paragraph {
    pub page: usize,
    pub block: Option<usize>,
    pub area: BoxFrame,
    pub original: BoxFrame,
    pub frame: FrameSource,
    pub invisible: bool,
    pub text: String,
    pub style: BlockStyle,
    pub reflow: bool,
    pub imports: Vec<(String, Arc<Vec<u8>>)>,
}

impl Paragraph {
    pub(super) fn request(self, info: &PageInfo) -> ParagraphRequest {
        let mut style = self.style;
        let mut frame = (self.frame != FrameSource::Automatic).then(|| to_pdf(self.area, info));
        if self.block.is_some()
            && let Some(placement) = frame
        {
            // The writer first lays out along the source baseline. Turn that
            // layout about the new centre, so resizing pins the far edge.
            let unturned = BoxFrame {
                angle: self.original.angle,
                ..self.area
            };
            let origin = |f: BoxFrame| {
                let [x, y] = f.world([0., 0.]);
                info.view_to_user_f64(x, y)
            };
            let a = origin(unturned);
            let b = origin(self.original);
            let delta = [a[0] - b[0], a[1] - b[1]];
            style.offset = (delta[0].hypot(delta[1]) > 1e-5).then_some(delta);
            if self.frame == FrameSource::Saved
                || (self.area.size[0] - self.original.size[0]).abs() > 1e-5
            {
                style.width = Some(placement.size[0].max(4.));
            }
            // Scans need the existing paper/ink replacement path. Never turn
            // the cover rectangle that hides the original words on a scan.
            if self.invisible && (self.area.angle - self.original.angle).abs() < 1e-5 {
                frame = None;
            }
        }
        let area = BoxFrame {
            angle: 0.,
            ..self.area
        }
        .bounds();
        ParagraphRequest {
            page: self.page,
            block: self.block,
            box_rect: view_to_added(info, area),
            frame,
            text: self.text,
            style,
            reflow: self.reflow,
            imports: self.imports,
        }
    }
}

#[cfg(test)]
pub(super) fn test_page() -> PageInfo {
    PageInfo {
        width: 200.,
        height: 300.,
        label: String::new(),
        rotation: 0,
        crop: [0., 0., 200., 300.],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn translated_scan_keeps_cover_unrotated_and_uses_pdf_offsets() {
        let original = BoxFrame::from_rect([0., 0., 20., 10.]);
        let moved = BoxFrame::from_rect([5., 8., 45., 18.]);
        let request = Paragraph {
            page: 0,
            block: Some(1),
            area: moved,
            original,
            frame: FrameSource::Drawn,
            invisible: true,
            text: "new".into(),
            style: Default::default(),
            reflow: false,
            imports: vec![],
        }
        .request(&test_page());
        assert!(request.frame.is_none());
        assert_eq!(request.style.offset, Some([5., -8.]));
        assert_eq!(request.style.width, Some(40.));
        assert_eq!(request.box_rect, [5., 282., 45., 292.]);
    }

    #[test]
    fn saved_text_frame_keeps_its_width_when_drawing_alone_would_not() {
        let area = BoxFrame::from_rect([0., 0., 20., 10.]);
        let request = |frame| {
            Paragraph {
                page: 0,
                block: Some(1),
                area,
                original: area,
                frame,
                invisible: false,
                text: "new".into(),
                style: Default::default(),
                reflow: false,
                imports: vec![],
            }
            .request(&test_page())
        };
        assert!(request(FrameSource::Automatic).frame.is_none());
        assert!(request(FrameSource::Drawn).frame.is_some());
        assert_eq!(request(FrameSource::Drawn).style.width, None);
        assert_eq!(request(FrameSource::Saved).style.width, Some(20.));
        assert!(FrameSource::Drawn.original() == FrameSource::Automatic);
        assert!(FrameSource::Saved.transformed(false) == FrameSource::Saved);
    }

    #[test]
    fn scale_respects_both_edge_and_pixel_budgets() {
        let page = test_page();
        assert_eq!(capped_scale(&page, 2.), 2.);
        assert_eq!(capped_scale(&page, 50.), 3200. / 300.);
        let page = PageInfo {
            width: 4000.,
            height: 4000.,
            ..page
        };
        assert_eq!(capped_scale(&page, 2.), 0.5_f32.sqrt());
    }
}
