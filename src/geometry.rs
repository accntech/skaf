//! Desktop rectangles in PDF user space or top-left page view coordinates.
use baya_pdf_engine::render::PageInfo;

pub(crate) type Rect = [f64; 4];

pub(crate) fn user_to_view(page: &PageInfo, rect: Rect) -> Rect {
    let [x1, y1] = page.user_to_view_f64(rect[0], rect[1]);
    let [x2, y2] = page.user_to_view_f64(rect[2], rect[3]);
    normalized([x1, y1], [x2, y2])
}

pub(crate) fn view_to_user(page: &PageInfo, rect: Rect) -> Rect {
    let [x1, y1] = page.view_to_user_f64(rect[0], rect[1]);
    let [x2, y2] = page.view_to_user_f64(rect[2], rect[3]);
    normalized([x1, y1], [x2, y2])
}

pub(crate) fn normalized(a: [f64; 2], b: [f64; 2]) -> Rect {
    [
        a[0].min(b[0]),
        a[1].min(b[1]),
        a[0].max(b[0]),
        a[1].max(b[1]),
    ]
}

pub(crate) fn dimensions(rect: Rect) -> [f64; 2] {
    [rect[2] - rect[0], rect[3] - rect[1]]
}

pub(crate) fn move_within(rect: Rect, delta: [f64; 2], page_size: [f64; 2]) -> Rect {
    let [w, h] = dimensions(rect);
    let x = (rect[0] + delta[0]).clamp(0., (page_size[0] - w).max(0.));
    let y = (rect[1] + delta[1]).clamp(0., (page_size[1] - h).max(0.));
    [x, y, x + w.min(page_size[0]), y + h.min(page_size[1])]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rotated_crop_round_trip_preserves_fractional_coordinates() {
        for rotation in [0, 90, 180, 270] {
            let (width, height) = if rotation % 180 == 0 {
                (400., 600.)
            } else {
                (600., 400.)
            };
            let page = PageInfo {
                width,
                height,
                rotation,
                crop: [-10., 5., 190., 305.],
                label: String::new(),
            };
            let rect = [3.123456789, 8.25, 102., 195.5];
            let view = user_to_view(&page, rect);
            assert!(dimensions(view).iter().all(|&d| d > 0.));
            for (original, actual) in rect.into_iter().zip(view_to_user(&page, view)) {
                assert!((original - actual).abs() < 1e-10);
            }
        }
    }

    #[test]
    fn movement_clamps_position_and_clips_oversized_rectangles() {
        let rect = normalized([23., 46.], [3., 6.]);
        assert_eq!(
            move_within(rect, [-8., 64.], [30., 50.]),
            [0., 10., 20., 50.]
        );
        assert_eq!(move_within(rect, [0.; 2], [10., 20.]), [0., 0., 10., 20.]);
    }
}
