//! Canvas alignment in displayed page points.
use crate::handles::{BoxFrame, Control};
use gpui::{Bounds, Pixels, Rgba, Window, fill, point, px, rgba, size};
use serde::{Deserialize, Serialize};

type Point = [f64; 2];
type Rect = [f64; 4];

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
pub enum Spacing {
    Six,
    Twelve,
    #[default]
    TwentyFour,
    ThirtySix,
}

impl Spacing {
    pub const ALL: [(Self, &'static str); 4] =
        [(Self::Six, "6 pt"), (Self::Twelve, "12 pt"), (Self::TwentyFour, "24 pt"), (Self::ThirtySix, "36 pt")];

    fn points(self) -> f64 {
        match self {
            Self::Six => 6.,
            Self::Twelve => 12.,
            Self::TwentyFour => 24.,
            Self::ThirtySix => 36.,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub grid: bool,
    pub snap_grid: bool,
    pub snap_page: bool,
    pub spacing: Spacing,
}

#[derive(Clone, Copy)]
pub enum Change {
    ShowGrid,
    SnapGrid,
    SnapPage,
    Spacing(Spacing),
}

impl Settings {
    pub fn change(&mut self, change: Change) {
        match change {
            Change::ShowGrid => self.grid = !self.grid,
            Change::SnapGrid => self.snap_grid = !self.snap_grid,
            Change::SnapPage => self.snap_page = !self.snap_page,
            Change::Spacing(spacing) => self.spacing = spacing,
        }
    }

    pub fn snap(self, page: Point, zoom: f32) -> Snap {
        Snap { tolerance: self.snap_page.then(|| 6. / f64::from(zoom)), ..self.grid_snap(page) }
    }

    pub fn grid_snap(self, page: Point) -> Snap {
        Snap { spacing: self.snap_grid.then(|| self.spacing.points()), page, tolerance: None }
    }

    pub fn items(self) -> [(&'static str, Change, bool); 3] {
        [
            ("Show Grid", Change::ShowGrid, self.grid),
            ("Snap to Grid", Change::SnapGrid, self.snap_grid),
            ("Snap to Page", Change::SnapPage, self.snap_page),
        ]
    }
}

#[derive(Clone, Copy)]
pub struct Snap {
    spacing: Option<f64>,
    page: Point,
    tolerance: Option<f64>,
}

impl Snap {
    pub fn enabled(self) -> bool {
        self.spacing.is_some() || self.tolerance.is_some()
    }

    fn grid(self, value: f64, axis: usize) -> Option<f64> {
        let spacing = self.spacing?;
        let limit = self.page[axis];
        (0. ..limit).contains(&value).then(|| (value / spacing).round().min((limit / spacing).floor()) * spacing)
    }

    fn coordinate(self, value: f64, axis: usize) -> Option<f64> {
        let end = self.page[axis];
        nearest([0., end / 2., end].map(|target| target - value), self.tolerance).map(|delta| value + delta).or_else(|| self.grid(value, axis))
    }

    pub fn point(self, at: Point) -> Point {
        std::array::from_fn(|axis| self.coordinate(at[axis], axis).unwrap_or(at[axis]))
    }

    /// Place a new object in displayed page points, then clip it to the page.
    pub fn place(self, size: Point, at: Point) -> Rect {
        let rect = [0., 0., size[0], size[1]];
        crate::handles::move_within(rect, self.movement(rect, at, false), self.page)
    }

    pub fn movement(self, bounds: Rect, mut delta: Point, shift: bool) -> Point {
        let locked = shift.then(|| usize::from(delta[0].abs() >= delta[1].abs()));
        if let Some(axis) = locked {
            delta[axis] = 0.;
        }
        if !self.enabled() || delta == [0.; 2] {
            return delta;
        }
        std::array::from_fn(|axis| {
            if locked == Some(axis) {
                return 0.;
            }
            let start = bounds[axis];
            let end = bounds[axis + 2];
            let moved = start + delta[axis];
            let page_offsets = [-moved, (self.page[axis] - (end - start)) / 2. - moved, self.page[axis] - (end - start) - moved];
            nearest(page_offsets, self.tolerance).map_or_else(|| self.grid(moved, axis).unwrap_or(moved) - start, |offset| delta[axis] + offset)
        })
    }

    /// Snap a constrained handle along its permitted line of travel.
    pub fn resize_delta(self, anchor: Point, delta: Point, direction: Option<Point>) -> Point {
        if !self.enabled() || delta == [0.; 2] {
            return delta;
        }
        if let Some(direction) = direction {
            let length = direction[0].hypot(direction[1]);
            if length == 0. {
                return delta;
            }
            let unit = direction.map(|value| value / length);
            let travel = unit[0] * delta[0] + unit[1] * delta[1];
            let target = std::array::from_fn::<_, 2, _>(|axis| anchor[axis] + unit[axis] * travel);
            let candidates = (0..2)
                .filter(|&axis| unit[axis].abs() > 1e-6)
                .filter_map(|axis| self.coordinate(target[axis], axis).map(|coordinate| (coordinate - target[axis]) / unit[axis]));
            return candidates.min_by(|a, b| a.abs().total_cmp(&b.abs())).map_or(delta, |adjustment| unit.map(|value| value * (travel + adjustment)));
        }
        std::array::from_fn(|axis| {
            let target = anchor[axis] + delta[axis];
            self.coordinate(target, axis).unwrap_or(target) - anchor[axis]
        })
    }

    pub fn frame_resize_delta(self, frame: BoxFrame, dir: [i8; 2], delta: Point, lock_aspect: bool) -> Point {
        let anchor = frame.grip(dir);
        let direction = (dir.contains(&0) || lock_aspect).then(|| [anchor[0] - frame.center[0], anchor[1] - frame.center[1]]);
        self.resize_delta(anchor, delta, direction)
    }

    pub fn frame_pointer(self, frame: BoxFrame, control: Control, from: Point, at: Point, shift: bool) -> Point {
        if !self.enabled() || from == at {
            return at;
        }
        let delta = [at[0] - from[0], at[1] - from[1]];
        let offset = match control {
            Control::Move => self.movement(frame.bounds(), delta, shift),
            Control::Resize(dir) => self.frame_resize_delta(frame, dir, delta, !shift),
            Control::Radius(_) | Control::Rotate => return at,
        };
        [from[0] + offset[0], from[1] + offset[1]]
    }
}

fn nearest(offsets: [f64; 3], tolerance: Option<f64>) -> Option<f64> {
    let tolerance = tolerance?;
    offsets.into_iter().filter(|offset| offset.abs() <= tolerance).min_by(|a, b| a.abs().total_cmp(&b.abs()))
}

fn line(paper: Bounds<Pixels>, axis: usize, position: Pixels, color: Rgba, window: &mut Window) {
    let (offset, dimensions) = if axis == 0 {
        (point(position, px(0.)), size(px(1.), paper.size.height))
    } else {
        (point(px(0.), position), size(paper.size.width, px(1.)))
    };
    window.paint_quad(fill(Bounds::new(paper.origin + offset, dimensions), color));
}

pub fn paint(settings: Settings, paper: Bounds<Pixels>, viewport: Bounds<Pixels>, zoom: f32, moving: Option<Rect>, window: &mut Window) {
    if zoom <= 0. || !zoom.is_finite() {
        return;
    }
    let lengths = [paper.size.width, paper.size.height];
    for axis in 0..2 {
        if settings.grid {
            let mut step = (settings.spacing.points() * f64::from(zoom)) as f32;
            while step < 8. {
                step *= 2.;
            }
            let (offset, visible) = if axis == 0 {
                (viewport.origin.x - paper.origin.x, viewport.size.width)
            } else {
                (viewport.origin.y - paper.origin.y, viewport.size.height)
            };
            let first = (f32::from(offset) / step).ceil().max(1.) as u32;
            let end = f32::from((offset + visible).min(lengths[axis]));
            for index in first..=((end - 1.) / step).floor() as u32 {
                let position = px(index as f32 * step);
                let color = if index % 4 == 0 { rgba(0x287bc243) } else { rgba(0x287bc224) };
                line(paper, axis, position, color, window);
            }
        }
        if let Some(bounds) = moving.filter(|_| settings.snap_page) {
            let length = f64::from(f32::from(lengths[axis])) / f64::from(zoom);
            let edges = [bounds[axis], (bounds[axis] + bounds[axis + 2]) / 2., bounds[axis + 2]];
            for (target, edge) in [0., length / 2., length].into_iter().zip(edges) {
                if (target - edge).abs() < 0.001 {
                    let position = px((target * f64::from(zoom)) as f32).clamp(px(0.), (lengths[axis] - px(1.)).max(px(0.)));
                    line(paper, axis, position, rgba(0xb51d83e6), window);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn placement_snaps_before_clipping_and_uses_display_tolerance() {
        for (snap_grid, snap_page, origin) in [(false, false, 89.5), (true, false, 96.), (false, true, 90.), (true, true, 90.)] {
            let settings = Settings { snap_grid, snap_page, ..Default::default() };
            let snap = settings.snap([200.; 2], 1.);
            assert_eq!(snap.place([20.; 2], [89.5; 2]), [origin, origin, origin + 20., origin + 20.]);
            assert_eq!(snap.place([20.; 2], [0.; 2]), [0., 0., 20., 20.]);
            assert_eq!(snap.place([20.; 2], [-7., 210.]), [0., 180., 20., 200.]);
            assert_eq!(settings.snap([3., 7.], 1.).place([20., 20.], [10., -2.]), [0., 0., 3., 7.]);
        }
        let settings = Settings { snap_page: true, ..Default::default() };
        assert_eq!(settings.snap([200.; 2], 1.).place([20.; 2], [85., 176.]), [90., 180., 110., 200.]);
        assert_eq!(settings.snap([200.; 2], 2.).place([20.; 2], [85., 176.]), [85., 176., 105., 196.]);
        // A grid snap after clipping would move the origin back from 170 to 168.
        let grid = Settings { snap_grid: true, ..Default::default() }.snap([200.; 2], 1.);
        assert_eq!(grid.place([30.; 2], [190.; 2]), [170., 170., 200., 200.]);
    }

    #[test]
    fn page_snap_uses_screen_distance_and_preserves_the_locked_axis() {
        let settings = Settings { snap_grid: true, snap_page: true, ..Default::default() };
        let bounds = [31., 45., 91., 85.];
        let page = [400., 600.];
        assert_eq!(settings.snap(page, 1.).movement(bounds, [135., 5.], true), [139., 0.]);
        assert_eq!(settings.snap(page, 2.).movement(bounds, [135., 5.], true), [137., 0.]);
        assert_eq!(settings.snap(page, 1.).movement(bounds, [-30., 513.], false), [-31., 515.]);
    }

    #[test]
    fn a_snapped_proportional_resize_keeps_the_opposite_corner() {
        let page = [400., 600.];
        let snap = Settings { snap_grid: true, ..Default::default() }.snap(page, 1.);
        let frame = BoxFrame::from_rect([20., 30., 100., 70.]);
        let control = Control::Resize([1, 1]);
        let from = [104., 74.];
        let pointer = snap.frame_pointer(frame, control, from, [126., 85.], false);
        assert_eq!(frame.drag(control, from, pointer, false, page).bounds(), [20., 30., 120., 80.]);
    }
}
