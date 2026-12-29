//! Convert selection frames between page points and PDF user space.
pub(crate) use desktop_shell::handles::{BoxFrame, Control, bounds_of, normalize, resize_handle};
use skaf_pdf_engine::{TextFrame, render::PageInfo};

pub(super) fn unit(page: &PageInfo) -> f64 {
    let [x, y] = page.view_to_user_f64(0., 0.);
    let [u, v] = page.view_to_user_f64(1., 0.);
    (x - u).hypot(y - v).max(1e-6)
}

pub(super) fn from_pdf(frame: TextFrame, page: &PageInfo) -> BoxFrame {
    BoxFrame {
        center: page.user_to_view_f64(frame.center[0], frame.center[1]),
        size: frame.size.map(|v| v / unit(page)),
        angle: normalize(f64::from(page.rotation) - frame.rotation),
    }
}

pub(super) fn to_pdf(frame: BoxFrame, page: &PageInfo) -> TextFrame {
    TextFrame {
        center: page.view_to_user_f64(frame.center[0], frame.center[1]),
        size: frame.size.map(|v| v * unit(page)),
        rotation: normalize(f64::from(page.rotation) - frame.angle),
    }
}
