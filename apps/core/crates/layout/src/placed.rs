//! Page items and the mapping between local writing coordinates and page points.
//! In page space the positive Y axis points down.
use super::{Arc, Border, ParaLayout, Path, Rect, Rgb, Spin, StoryRef, TextDirection, Wrap};
use document::{Pos, connector::ShapeExtra, effects::ShapeEffects, fill::Fill, freeform::Freeform, graphic::Graphic, para::ShapeKind, picfx::PicFx};
use units::Point;

/// Preferred header or footer slot and its fallback policy.
#[derive(Debug, PartialEq, Eq, Default, Clone, Copy)]
pub enum HfSlot {
    #[default]
    Primary,
    Override(HeaderOverride),
}

#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub enum HeaderOverride {
    TitlePage,
    EvenPage,
}

#[allow(non_upper_case_globals)]
impl HfSlot {
    pub const Default: Self = Self::Primary;
    pub const First: Self = Self::Override(HeaderOverride::TitlePage);
    pub const Even: Self = Self::Override(HeaderOverride::EvenPage);

    pub(crate) fn for_page(first: bool, even: bool) -> Self {
        if first {
            Self::Override(HeaderOverride::TitlePage)
        } else if even {
            Self::Override(HeaderOverride::EvenPage)
        } else {
            Self::Primary
        }
    }

    pub(crate) fn select<T: Copy>(self, primary: T, first: T, alternate: Option<T>) -> T {
        match self {
            Self::Primary => primary,
            Self::Override(HeaderOverride::TitlePage) => first,
            Self::Override(HeaderOverride::EvenPage) => alternate.unwrap_or(primary),
        }
    }
}

#[test]
fn first_page_wins_and_missing_even_reuses_primary() {
    assert_eq!(HfSlot::for_page(true, true).select(1, 2, Some(3)), 2);
    assert_eq!(HfSlot::for_page(false, true).select(1, 2, None), 1);
    assert_eq!(HfSlot::for_page(false, true).select(1, 2, Some(3)), 3);
}

#[derive(Debug, Clone)]
pub enum Placed {
    /// `l0..l1` identifies a fragment of a shared paragraph. Its first line
    /// starts at (x,y) along the frame's local writing direction.
    Lines { story: StoryRef, path: Path, para: Arc<ParaLayout>, l0: usize, l1: usize, x: f32, y: f32, turn: TextDirection },
    /// Solid background behind text or a cell.
    Fill { rect: Rect, color: Rgb },
    /// Endpoints can be in either order.
    Rule { x0: f32, y0: f32, x1: f32, y1: f32, border: Border },
    /// Page-only dash fitting keeps a complete mark at both ends of this side.
    PageRule { x0: f32, y0: f32, x1: f32, y1: f32, border: Border },
    /// Repeated vector art is expanded only when drawing this page.
    PageArt { rect: Rect, sides: Box<[Option<crate::page_art::Edge>; 4]> },
    /// Media reference, with the source position retained for hit testing.
    Image { rect: Rect, media: String, crop: [f32; 4], story: StoryRef, path: Path, off: usize, spin: Spin, fx: PicFx },
    /// A preset outline or shared editable geometry and its presentation.
    Shape {
        rect: Rect,
        kind: ShapeKind,
        fill: Option<Fill>,
        stroke: Option<Rgb>,
        stroke_width: f32,
        freeform: Option<Arc<Freeform>>,
        effects: ShapeEffects,
        spin: Spin,
        extra: Box<ShapeExtra>,
        object: Option<Pos>,
        alt: String,
    },
    /// A chart, diagram or imported drawing.
    Graphic { rect: Rect, graphic: Arc<Graphic>, story: StoryRef, path: Path, off: usize, spin: Spin },
    /// Child geometry and the clipping frame share the same coordinate system.
    Clip { rect: Rect, spin: Spin, items: Vec<Placed> },
    /// A source cell, including continuations of merged cells.
    Cell { rect: Rect, covered: bool, table: Path, row: usize, cell: usize, story: StoryRef, clip: bool },
    /// The origin is in page points. Text box offsets within a group are
    /// relative to its top left corner, so translation never changes them.
    Object {
        rect: Rect,
        spin: Spin,
        story: StoryRef,
        path: Path,
        off: usize,
        text_box: Option<u32>,
        wrap: Wrap,
        origin: Point,
        group_boxes: Vec<(Rect, u32)>,
    },
}

use TextDirection::{Down, DownLeftToRight, Horizontal, Up};

/// Map a position within a writing frame to a page point.
pub fn turn_point(direction: TextDirection, x: f32, y: f32, along: f32, across: f32) -> (f32, f32) {
    let (dx, dy) = match direction {
        Down | DownLeftToRight => (-across, along),
        Up => (across, -along),
        Horizontal => (along, across),
    };
    (x + dx, y + dy)
}

/// Map a hit on the page back to a writing frame.
pub fn unturn_point(direction: TextDirection, x: f32, y: f32, px: f32, py: f32) -> (f32, f32) {
    let (dx, dy) = (px - x, py - y);
    match direction {
        Down | DownLeftToRight => (dy, -dx),
        Up => (-dy, dx),
        Horizontal => (dx, dy),
    }
}

/// A quarter turn moves the old top left to another corner. Compensate
/// along the axis that now runs in the negative direction.
pub fn turn_rect(direction: TextDirection, x: f32, y: f32, local: Rect) -> Rect {
    let (left, top) = turn_point(direction, x, y, local.x, local.y);
    match direction {
        Horizontal => Rect { x: left, y: top, ..local },
        Up => Rect::new(left, top - local.w, local.h, local.w),
        Down | DownLeftToRight => Rect::new(left - local.h, top, local.h, local.w),
    }
}

impl Placed {
    pub fn turned_bounds(&self) -> Option<Rect> {
        let Self::Lines { x, y, turn, l0, l1, para, .. } = self else { return None };
        if *turn == Horizontal {
            return None;
        }
        let fragment = para.lines.get(*l0..*l1)?;
        let start = fragment.first()?.top;
        let end = fragment.last()?;
        let advance = fragment.iter().fold(0_f32, |extent, line| extent.max(line.right));
        let local = Rect::new(0., 0., advance, end.top + end.height - start);
        Some(turn_rect(*turn, *x, *y, local))
    }

    pub fn vertical_span(&self) -> (f32, f32) {
        let span = |r: &Rect| (r.y, r.y + r.h);
        match self {
            Self::Rule { y0, y1, .. } | Self::PageRule { y0, y1, .. } => (y0.min(*y1), y1.max(*y0)),
            Self::Lines { y, l0, l1, para, .. } => match self.turned_bounds() {
                Some(bounds) => span(&bounds),
                None => (*y, super::page::item_bottom(*y, para, *l0, *l1).unwrap_or(*y)),
            },
            Self::Clip { rect, .. }
            | Self::Object { rect, .. }
            | Self::Cell { rect, .. }
            | Self::Shape { rect, .. }
            | Self::Image { rect, .. }
            | Self::Graphic { rect, .. }
            | Self::PageArt { rect, .. }
            | Self::Fill { rect, .. } => span(rect),
        }
    }

    pub(crate) fn translate(&mut self, dx: f32, dy: f32) {
        self.turn(Horizontal, dx, dy);
    }

    pub(crate) fn turn(&mut self, direction: TextDirection, x: f32, y: f32) {
        let map = |a: &mut f32, b: &mut f32| (*a, *b) = turn_point(direction, x, y, *a, *b);
        // Only nested clips with unvisited siblings need stack space.
        let mut stack = Vec::new();
        let mut level = std::slice::from_mut(self);
        loop {
            let Some((item, siblings)) = level.split_first_mut() else {
                let Some(parent) = stack.pop() else { break };
                level = parent;
                continue;
            };
            level = siblings;
            match item {
                Self::Lines { x: a, y: b, turn, .. } => {
                    map(a, b);
                    if *turn == Horizontal {
                        *turn = direction;
                    }
                }
                Self::Rule { x0, y0, x1, y1, .. } | Self::PageRule { x0, y0, x1, y1, .. } => {
                    map(x0, y0);
                    map(x1, y1);
                }
                Self::Clip { rect, items, .. } => {
                    *rect = turn_rect(direction, x, y, *rect);
                    if !items.is_empty() {
                        if !level.is_empty() {
                            stack.push(level);
                        }
                        level = items.as_mut_slice();
                    }
                }
                Self::Object { rect, origin, group_boxes, .. } => {
                    map(&mut origin.x, &mut origin.y);
                    if direction != Horizontal {
                        // Work locally so large page offsets cannot round away small box offsets.
                        let (ox, oy) = if direction == Down { (rect.h, 0.) } else { (0., rect.w) };
                        for (child, _) in group_boxes {
                            *child = turn_rect(direction, ox, oy, *child);
                        }
                    }
                    *rect = turn_rect(direction, x, y, *rect);
                }
                Self::Graphic { rect, .. }
                | Self::PageArt { rect, .. }
                | Self::Fill { rect, .. }
                | Self::Shape { rect, .. }
                | Self::Cell { rect, .. }
                | Self::Image { rect, .. } => *rect = turn_rect(direction, x, y, *rect),
            }
        }
    }
}

#[cfg(test)]
mod tests;
