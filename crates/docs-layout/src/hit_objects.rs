use super::*;
use skaf_docs_geom::Spin;
use skaf_docs_model::para::Wrap;
use std::collections::{HashMap, HashSet};

/// One occurrence of an object. The frame is in page coordinates before applying its rotation.
#[derive(Clone, Debug, PartialEq)]
pub struct ObjectHit {
    pub page: usize,
    pub story: StoryRef,
    pub path: Path,
    pub off: usize,
    pub rect: Rect,
    pub spin: Spin,
    pub text_box: Option<u32>,
    pub wrap: Wrap,
    pub origin: Point,
    pub member: Option<usize>,
}

impl ObjectHit {
    pub fn pos(&self) -> Pos {
        Pos::new(self.story, self.path.clone(), self.off)
    }

    pub fn floating(&self) -> bool {
        self.wrap != Wrap::Inline
    }

    pub fn behind(&self) -> bool {
        self.wrap == Wrap::BehindText
    }

    pub fn unspin(&self, x: f32, y: f32) -> Point {
        unrotate(self.rect, self.spin, Point::new(x, y))
    }

    pub fn bounds(&self) -> Rect {
        if self.spin.deg == 0.0 {
            // Flips preserve the axis-aligned envelope.
            Rect::new(self.rect.x, self.rect.y, self.rect.w, self.rect.h)
        } else {
            self.spin.bounds(self.rect)
        }
    }
}

fn unrotate(rect: Rect, spin: Spin, p: Point) -> Point {
    let (x, y) = spin.unapply(rect.x + rect.w / 2., rect.y + rect.h / 2., p.x, p.y);
    Point::new(x, y)
}

#[derive(Clone, Copy)]
struct View<'a> {
    rect: Rect,
    spin: Spin,
    address: (StoryRef, &'a Path, usize),
    text: Option<u32>,
    wrap: Wrap,
    origin: Point,
    group: &'a [(Rect, u32)],
}

impl<'a> View<'a> {
    fn from(item: &'a Placed) -> Option<Self> {
        let &Placed::Object { rect, spin, story, ref path, off, text_box, wrap, origin, ref group_boxes } = item else { return None };
        Some(Self { rect, spin, address: (story, path, off), text: text_box, wrap, origin, group: group_boxes })
    }

    fn owned(self, page: usize) -> ObjectHit {
        let (story, path, off) = self.address;
        ObjectHit {
            story,
            path: path.clone(),
            off,
            page,
            rect: self.rect,
            spin: self.spin,
            text_box: self.text,
            wrap: self.wrap,
            origin: self.origin,
            member: None,
        }
    }

    fn box_contains(self, point: Point, rotation: bool) -> Option<u32> {
        let target = if rotation { unrotate(self.rect, self.spin, point) } else { point };
        self.text.filter(|_| self.rect.contains(target))
    }

    fn boxes(self) -> impl Iterator<Item = (Rect, u32)> + 'a {
        self.group.iter().rev().map(move |&(rect, part)| (Rect::new(self.rect.x + rect.x, self.rect.y + rect.y, rect.w, rect.h), part))
    }
}

fn topmost(items: &[Placed]) -> impl Iterator<Item = View<'_>> {
    items.iter().rev().inspect(|_| skaf_docs_model::work::steps(1)).filter_map(View::from)
}

fn page_objects(page: &Page) -> impl Iterator<Item = View<'_>> {
    [&page.items, &page.header, &page.footer].into_iter().flat_map(|items| topmost(items))
}

fn margin_objects(page: &Page) -> impl Iterator<Item = View<'_>> {
    [&page.header, &page.footer].into_iter().flat_map(|items| topmost(items))
}

#[derive(Default)]
pub struct ObjectIndex {
    entries: HashMap<Pos, Vec<ObjectHit>>,
}

impl ObjectIndex {
    pub fn object(&self, pos: &Pos, page_hint: usize) -> Option<&ObjectHit> {
        let pages = self.entries.get(pos)?;
        let index = pages.binary_search_by_key(&page_hint, |item| item.page).unwrap_or_default();
        pages.get(index)
    }
}

fn body_text(page: &Page, point: Point) -> Option<StoryRef> {
    let text_boxes: HashSet<_> = topmost(&page.items).filter_map(|object| object.text).map(StoryRef::part).collect();
    page.items.iter().filter_map(Fragment::read).find_map(|f| {
        if f.story == crate::DECOR_STORY || text_boxes.contains(&f.story) {
            return None;
        }
        if f.turn.is_turned() {
            return f.item.turned_bounds().filter(|area| area.expand(2.).contains(point)).map(|_| f.story);
        }
        let end = f.text.lines.get(f.end.checked_sub(1)?)?;
        let bottom = f.y + end.top + end.height - f.anchor;
        (point.y >= f.y - 2. && point.y <= bottom + 2. && point.x >= f.x - 40. && point.x <= f.x + end.right + 40.).then_some(f.story)
    })
}

fn margin_text(page: &Page, story: StoryRef, point: Point) -> bool {
    page.header.iter().chain(&page.footer).filter_map(Fragment::read).filter(|f| f.story == story).any(|f| {
        f.lines().any(|(_, line)| {
            let top = f.y + line.top - f.anchor;
            point.y >= top - 2. && point.y <= top + line.height + 2. && point.x >= f.x + line.left - 40. && point.x <= f.x + line.right + 40.
        })
    })
}

enum Hit {
    Outside,
    Frame,
    Text,
}

fn frame_hit(view: View<'_>, point: Point, edge: f32) -> Hit {
    let adjusted = unrotate(view.rect, view.spin, point);
    let rect = view.rect;
    let center = view.text.is_some() && rect.expand(-edge).contains(adjusted) && rect.w.min(rect.h) > edge * 3.;
    if rect.expand(edge).contains(adjusted) && !center {
        Hit::Frame
    } else if view.text.is_some() && rect.contains(adjusted) {
        Hit::Text
    } else {
        Hit::Outside
    }
}

fn page_order(len: usize, preferred: usize) -> impl Iterator<Item = usize> {
    std::iter::once(preferred).filter(move |&index| index < len).chain((0..len).filter(move |&index| index != preferred))
}

impl DocLayout {
    pub fn story_at(&self, index: usize, x: f32, y: f32) -> Option<StoryRef> {
        let page = self.pages.get(index)?;
        let point = Point::new(x, y);
        let box_at = |behind| {
            topmost(&page.items)
                .filter(|v| (v.wrap == Wrap::BehindText) == behind)
                .find_map(|v| v.box_contains(point, true).or_else(|| v.boxes().find_map(|(r, id)| r.contains(point).then_some(id))))
                .map(StoryRef::part)
        };
        box_at(false).or_else(|| body_text(page, point)).or_else(|| box_at(true))
    }

    pub fn object_at(&self, page: usize, x: f32, y: f32, edge: f32) -> Option<ObjectHit> {
        let body = self.pages.get(page)?;
        Self::pick_object(page, body, x, y, edge, StoryRef::Body)
    }

    pub fn object_at_in(&self, index: usize, x: f32, y: f32, edge: f32, story: StoryRef) -> Option<ObjectHit> {
        Self::pick_object(index, self.pages.get(index)?, x, y, edge, story)
    }

    fn pick_object(index: usize, page: &Page, x: f32, y: f32, edge: f32, story: StoryRef) -> Option<ObjectHit> {
        let point = Point::new(x, y);
        let scope = |owner| story == StoryRef::Body || owner == story;
        let mut behind = None;
        let mut winner = None;
        let picks =
            [&page.items[..], if story == StoryRef::Body { &[] } else { &page.header }, if story == StoryRef::Body { &[] } else { &page.footer }];
        for view in picks.into_iter().flat_map(topmost).filter(|v| scope(v.address.0)) {
            match (view.wrap == Wrap::BehindText, frame_hit(view, point, edge)) {
                (_, Hit::Outside) => {}
                (true, hit) => {
                    behind.get_or_insert((view, hit));
                }
                (false, hit) => {
                    winner = Some((view, hit));
                    break;
                }
            }
        }
        let (view, hit) = winner.or_else(|| {
            let text = if story == StoryRef::Body { body_text(page, point).is_some() } else { margin_text(page, story, point) };
            if text { None } else { behind }
        })?;
        if !matches!(hit, Hit::Frame) {
            return None;
        }
        // Repeated placements at the same address can share a group story.
        if page_objects(page)
            .filter(|v| v.address == view.address)
            .any(|v| v.boxes().any(|(area, _)| area.w.min(area.h) > edge * 3. && area.expand(-edge).contains(point)))
        {
            return None;
        }
        Some(view.owned(index))
    }

    pub fn header_footer_text_box_at(&self, index: usize, x: f32, y: f32) -> Option<u32> {
        let page = self.pages.get(index)?;
        let point = Point::new(x, y);
        margin_objects(page)
            .find_map(|view| view.box_contains(point, false))
            .or_else(|| margin_objects(page).flat_map(View::boxes).find_map(|(area, part)| area.contains(point).then_some(part)))
    }

    pub fn object(&self, pos: &Pos, page_hint: usize) -> Option<ObjectHit> {
        self.search(page_hint, |view| view.address == (pos.story, &pos.path, pos.off))
    }

    fn search(&self, hint: usize, test: impl Fn(View<'_>) -> bool) -> Option<ObjectHit> {
        page_order(self.pages.len(), hint).find_map(|index| page_objects(&self.pages[index]).find(|&v| test(v)).map(|view| view.owned(index)))
    }

    pub fn object_index(&self) -> ObjectIndex {
        let mut result = ObjectIndex::default();
        for (index, page) in self.pages.iter().enumerate() {
            for view in page_objects(page) {
                let (story, path, off) = view.address;
                let slots = result.entries.entry(Pos::new(story, path.clone(), off)).or_default();
                if slots.last().is_none_or(|candidate| candidate.page != index) {
                    slots.push(view.owned(index));
                }
            }
        }
        result
    }

    pub fn text_box(&self, part: u32, hint: usize) -> Option<ObjectHit> {
        self.search(hint, |v| v.text == Some(part))
    }

    pub fn text_box_story(&self, part: u32, hint: usize) -> Option<StoryRef> {
        self.text_box(part, hint).map(|object| object.story).or_else(|| {
            page_order(self.pages.len(), hint)
                .find_map(|page| page_objects(&self.pages[page]).find(|object| object.group.iter().any(|&(_, id)| id == part)).map(|v| v.address.0))
        })
    }

    pub fn find_object(&self, hint: usize, test: impl Fn(&ObjectHit) -> bool) -> Option<ObjectHit> {
        page_order(self.pages.len(), hint).find_map(|index| page_objects(&self.pages[index]).map(|view| view.owned(index)).find(|hit| test(hit)))
    }

    pub fn header_footer_at(&self, page: usize, y: f32) -> Option<(StoryRef, bool)> {
        let (story, header) = self.header_footer_zone(page, y)?;
        Some((story?, header))
    }

    pub fn header_footer_zone(&self, index: usize, y: f32) -> Option<(Option<StoryRef>, bool)> {
        let page = self.pages.get(index)?;
        y.is_finite().then_some(())?;
        match (y < page.body.y, y > page.body.bottom()) {
            (true, _) => Some((page.header_story.map(StoryRef::part), true)),
            (false, true) => Some((page.footer_story.map(StoryRef::part), false)),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture(pos: &Pos, at: f32) -> Placed {
        let (story, path, off) = pos.clone().into_parts();
        Placed::Object {
            story,
            path,
            off,
            rect: Rect::new(at, 40., 20., 30.),
            spin: Spin::default(),
            origin: Point::new(0., 0.),
            wrap: Wrap::InFrontOfText,
            text_box: None,
            group_boxes: Vec::new(),
        }
    }

    #[test]
    fn direct_and_indexed_lookups_resolve_duplicate_pages_and_layers() {
        let body = Pos::body(0, 4);
        let margin = Pos::new(StoryRef::part(27), Path::top(2), 8);
        let foot = Pos::new(StoryRef::part(28), Path::top(0), 19);
        let unseen = Pos::new(StoryRef::part(27), Path::top(0), 8);
        let initial = Page { items: vec![fixture(&body, 33.), fixture(&body, 73.)], header: vec![fixture(&margin, 73.)], ..Page::default() };
        let subsequent = Page {
            items: vec![fixture(&body, 40.)],
            header: vec![fixture(&margin, 57.), fixture(&margin, 19.)],
            footer: vec![fixture(&foot, 120.)],
            ..Page::default()
        };
        let layout = DocLayout { pages: vec![initial, Page::default(), subsequent], ..DocLayout::default() };
        let index = layout.object_index();
        for target in [&body, &margin, &foot, &unseen, &Pos::body(90, 0)] {
            for page in [0, 1, 2, 3, usize::MAX] {
                assert_eq!(index.object(target, page), layout.object(target, page).as_ref());
            }
        }
        assert_eq!(index.object(&body, 0).unwrap().rect.x, 73.);
        assert_eq!(index.object(&margin, 2).unwrap().rect.x, 19.);
        assert!(DocLayout::default().object_index().object(&body, 0).is_none());
    }

    #[test]
    fn the_document_meter_observes_each_object_and_non_object_examined() {
        let p = Pos::body(2, 3);
        let spacer = Placed::Fill { rect: Rect::new(0., 0., 3., 7.), color: skaf_docs_model::props::Rgb::BLACK };
        let layout = DocLayout {
            pages: vec![Page { items: vec![fixture(&p, 73.), spacer.clone()], ..Page::default() }, Page { items: vec![spacer], ..Page::default() }],
            ..DocLayout::default()
        };
        for (target, expected, count) in [(&p, Some(0), 2), (&Pos::body(90, 0), None, 3)] {
            let mut observed = 0;
            let layout_steps = crate::work::count(|| {
                observed = skaf_docs_model::work::count(|| assert_eq!(layout.object(target, 0).map(|object| object.page), expected));
            });
            assert_eq!((observed, layout_steps), (count, 0));
        }
    }
}
