//! Section coordinates use the inline axis first. Map the result to physical
//! paper after pagination, keeping the contents of floating frames upright.
use crate::{Page, Placed, turn_point, turn_rect};
use document::{StoryRef, props::TextDirection, section::SectionProps};
use std::collections::HashMap;
use units::{Point, Rect};

pub(crate) fn unturned_sect(paper: &SectionProps, top: f32) -> SectionProps {
    let mut result = SectionProps { page_w: paper.page_h, page_h: paper.page_w, gutter: 0., ..paper.clone() };
    let rotate = match paper.text_direction {
        TextDirection::Horizontal => return result,
        TextDirection::Down | TextDirection::DownLeftToRight => 1,
        TextDirection::Up => 3,
    };
    let mut sides = [top, paper.margin_right, paper.margin_bottom.abs(), paper.margin_left + paper.gutter];
    sides.rotate_left(rotate);
    [result.margin_top, result.margin_right, result.margin_bottom, result.margin_left] = sides;
    result
}

struct Frames {
    // Multiple frames can share an ID. Story membership and geometry both
    // resolve to the first matching frame in page order.
    stories: HashMap<u32, (f32, f32)>,
    areas: Vec<(Rect, (f32, f32))>,
}

impl Frames {
    fn offset(&self, item: &Placed) -> Option<(f32, f32)> {
        if self.areas.is_empty() {
            return None;
        }
        if let Placed::Lines { story: StoryRef(Some(key)), .. } = item
            && let Some(shift) = self.stories.get(key)
        {
            return Some(*shift);
        }
        let area = match item {
            Placed::Rule { x0, x1, y0, y1, .. } | Placed::PageRule { x0, x1, y0, y1, .. } => {
                Rect::new(x0.min(*x1), y0.min(*y1), (x0 - x1).abs(), (y0 - y1).abs())
            }
            Placed::Lines { para, l0, l1, x, y, turn, .. } => {
                if turn.is_turned() {
                    item.turned_bounds()?
                } else {
                    let slice = para.lines.get(*l0..*l1)?;
                    let bottom = slice.last()?;
                    let height = bottom.top + bottom.height - slice.first()?.top;
                    let width = slice.iter().fold(0.0_f32, |w, l| w.max(l.right));
                    Rect::new(*x, *y, width, height)
                }
            }
            Placed::Object { .. } => return None,
            Placed::PageArt { rect, .. }
            | Placed::Graphic { rect, .. }
            | Placed::Fill { rect, .. }
            | Placed::Clip { rect, .. }
            | Placed::Image { rect, .. }
            | Placed::Cell { rect, .. }
            | Placed::Shape { rect, .. } => *rect,
        };
        let a = Point::new(area.x, area.y);
        let b = Point::new(area.right(), area.bottom());
        self.areas.iter().find_map(|(outer, d)| (outer.contains(a) && outer.contains(b)).then_some(*d))
    }
}

pub(crate) fn turn_page(page: &mut Page, direction: TextDirection, paper: &SectionProps) {
    let (left, top) = match direction {
        TextDirection::Horizontal => return,
        TextDirection::Down | TextDirection::DownLeftToRight => (paper.page_w, 0.0),
        TextDirection::Up => (0.0, paper.page_h),
    };
    (page.w, page.h) = (paper.page_w, paper.page_h);
    page.body = turn_rect(direction, left, top, page.body);
    let reposition = |rect: &mut Rect| {
        let (dx, dy) = (rect.w * 0.5, rect.h * 0.5);
        let center = turn_point(direction, left, top, rect.x + dx, rect.y + dy);
        rect.x = center.0 - dx;
        rect.y = center.1 - dy;
    };
    let mut frames = Frames { stories: HashMap::new(), areas: Vec::new() };
    for element in &mut page.items {
        let Placed::Object { origin, rect, text_box, .. } = element else { continue };
        (origin.x, origin.y) = turn_point(direction, left, top, origin.x, origin.y);
        let before = *rect;
        reposition(rect);
        if let Some(key) = *text_box {
            let shift = (rect.x - before.x, rect.y - before.y);
            frames.stories.entry(key).or_insert(shift);
            frames.areas.push((before.expand(0.5), shift));
        }
    }
    for element in &mut page.items {
        if let Some((x, y)) = frames.offset(element) {
            element.translate(x, y);
            continue;
        }
        match element {
            Placed::Object { .. } => {}
            Placed::Shape { rect, .. } | Placed::Graphic { rect, .. } | Placed::Image { rect, .. } => reposition(rect),
            other => other.turn(direction, left, top),
        }
    }
}
