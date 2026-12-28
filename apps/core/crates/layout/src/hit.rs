//! Locate document positions and drawings from the retained page geometry.
#[path = "hit_joins.rs"]
mod joins;
#[path = "hit_objects.rs"]
mod objects;
#[path = "hit_selection.rs"]
mod selection;

pub use objects::{ObjectHit, ObjectIndex};
pub use selection::ColumnSelection;

use crate::{
    DocLayout, Page, Placed,
    para::{ClKind, Line, LineEnd, ParaLayout, StyleRun},
};
use document::{
    Document, InlineObject, Path, Pos, StoryRef,
    props::{NumRef, TextDirection},
    resolve::ResolvedPara,
};
use std::{ops::Range, sync::Arc};
use units::{Point, Rect};

/// A caret in page points. Vertical writing can have a horizontal caret.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Caret {
    pub page: usize,
    pub bar: CaretBar,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CaretBar {
    pub x: f32,
    pub top: f32,
    pub height: f32,
    pub width: f32,
}

impl std::ops::Deref for Caret {
    type Target = CaretBar;
    fn deref(&self) -> &Self::Target {
        &self.bar
    }
}
impl std::ops::DerefMut for Caret {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.bar
    }
}

impl Caret {
    pub const fn within(page: usize, rect: Rect) -> Self {
        Self { page, bar: CaretBar { x: rect.x, top: rect.y, height: rect.h, width: rect.w } }
    }

    /// Translate the bar without changing its extent or page.
    pub fn translated(mut self, horizontal: f32, vertical: f32) -> Self {
        self.bar.x += horizontal;
        self.bar.top += vertical;
        self
    }

    /// Scale the bar about the page origin.
    pub fn scaled(mut self, factor: f32) -> Self {
        let bar = &mut self.bar;
        bar.x *= factor;
        bar.top *= factor;
        bar.width *= factor;
        bar.height *= factor;
        self
    }
}

/// The equation and the visible band that contains it.
#[derive(Clone, Debug)]
pub struct EquationBox {
    pub page: usize,
    pub x: f32,
    pub base: f32,
    pub top: f32,
    pub bottom: f32,
    pub math: Arc<crate::math::MathLayout>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum VisualStep<P = Pos> {
    Position(P),
    Boundary(VisualBoundary),
}

/// The line's byte range and its direction when it offers no further caret stop.
#[derive(Clone, Debug, PartialEq)]
pub struct VisualBoundary {
    pub bytes: Range<usize>,
    pub last_line: bool,
    pub right_to_left: bool,
}

impl VisualStep {
    fn from_fragment(fragment: Fragment<'_>, next: Option<usize>, index: usize, line: &Line) -> Self {
        match next {
            Some(off) => Self::Position(fragment.pos(off)),
            None => Self::Boundary(VisualBoundary {
                bytes: line.start..line.stop,
                last_line: index + 1 == fragment.text.lines.len(),
                right_to_left: line.rtl,
            }),
        }
    }
}

/// A paragraph fragment and its searchable band. Clipping changes the
/// hit interval without moving the underlying paragraph origin.
#[derive(Clone, Copy, Debug)]
pub struct LineHit<'a> {
    pub source: LineSource<'a>,
    pub band: LineBand,
}

#[derive(Clone, Copy, Debug)]
pub struct LineSource<'a> {
    pub story: StoryRef,
    pub path: &'a Path,
    pub para: &'a ParaLayout,
    pub li: usize,
}

#[derive(Clone, Copy, Debug)]
pub struct LineBand {
    pub x: f32,
    pub top: f32,
    pub bottom: f32,
    pub left: f32,
    pub right: f32,
}

impl<'a> std::ops::Deref for LineHit<'a> {
    type Target = LineBand;
    fn deref(&self) -> &Self::Target {
        &self.band
    }
}
impl std::ops::DerefMut for LineHit<'_> {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.band
    }
}

impl<'a> LineHit<'a> {
    fn placed(chunk: Fragment<'a>, index: usize, line: &Line) -> Self {
        let x = chunk.x;
        let top = chunk.y + chunk.line_top(line);
        Self {
            source: LineSource { path: chunk.path, story: chunk.story, para: chunk.text, li: index },
            band: LineBand { x, left: x + line.left, right: x + line.right, top, bottom: top + line.height },
        }
    }

    /// Move the searchable band and its underlying paragraph origin together.
    pub fn translated(mut self, horizontal: f32, vertical: f32) -> Self {
        let band = &mut self.band;
        band.x += horizontal;
        band.left += horizontal;
        band.right += horizontal;
        band.top += vertical;
        band.bottom += vertical;
        self
    }

    pub fn scaled(mut self, factor: f32) -> Self {
        let band = &mut self.band;
        band.x *= factor;
        band.left *= factor;
        band.right *= factor;
        band.top *= factor;
        band.bottom *= factor;
        self
    }

    fn continuation(&self) -> bool {
        self.source.li == 0 && self.source.para.shares_line()
    }

    fn clip_at(&mut self, start: f32, end: f32, x: f32) {
        let touches = self.top < end && start < self.bottom;
        if touches && self.bounds_strict(x) {
            self.right = x;
        }
    }

    fn bounds_strict(&self, x: f32) -> bool {
        self.left < x && x < self.right
    }

    fn hit(&self, x: f32) -> Pos {
        Pos::new(self.source.story, self.source.path.clone(), self.source.para.off_at_x(self.source.li, x - self.x))
    }

    fn horizontal(&self, x: f32, padding: f32) -> f32 {
        band(x, self.left - padding, self.right + padding)
    }

    fn vertical(&self, y: f32) -> f32 {
        band(y, self.top, self.bottom)
    }
}

#[derive(Clone, Copy)]
struct Fragment<'a> {
    item: &'a Placed,
    story: StoryRef,
    path: &'a Path,
    text: &'a ParaLayout,
    x: f32,
    y: f32,
    turn: TextDirection,
    start: usize,
    end: usize,
    anchor: f32,
}

impl<'a> Fragment<'a> {
    fn read(item: &'a Placed) -> Option<Self> {
        let &Placed::Lines { story, ref path, ref para, l0, l1, x, y, turn } = item else { return None };
        let first = para.lines.get(l0)?;
        Some(Self { item, story, path, text: para, x, y, turn, start: l0, end: l1.min(para.lines.len()), anchor: first.top })
    }

    fn lines(self) -> impl DoubleEndedIterator<Item = (usize, &'a Line)> {
        let span = self.start..self.end;
        self.text.lines.get(span.clone()).unwrap_or_default().iter().zip(span).map(|(line, id)| (id, line))
    }

    fn contains(self, offset: usize) -> Option<(usize, &'a Line)> {
        let index = self.text.line_of(offset);
        (self.start..self.end).contains(&index).then(|| (index, &self.text.lines[index]))
    }

    fn line_top(self, line: &Line) -> f32 {
        line.top - self.anchor
    }

    fn rect(self, rect: Rect) -> Rect {
        crate::turn_rect(self.turn, self.x, self.y, rect)
    }

    fn pos(self, offset: usize) -> Pos {
        Pos::new(self.story, self.path.clone(), offset)
    }

    fn turned_hit(self, x: f32, y: f32) -> Option<Pos> {
        let (u, v) = crate::unturn_point(self.turn, self.x, self.y, x, y);
        let distance = |line: &Line| {
            let y = self.line_top(line);
            band(v, y, y + line.height)
        };
        let (index, _) = self.lines().min_by(|(_, a), (_, b)| distance(a).total_cmp(&distance(b)))?;
        Some(self.pos(self.text.off_at_x(index, u)))
    }
}

fn band(n: f32, min: f32, max: f32) -> f32 {
    if n < min {
        min - n
    } else if n > max {
        n - max
    } else {
        0.
    }
}

fn story_items(page: &Page, story: StoryRef) -> impl Iterator<Item = &Placed> {
    let (head, tail) = match story {
        StoryRef::Body => ([].as_slice(), [].as_slice()),
        StoryRef(Some(_)) => (page.header.as_slice(), page.footer.as_slice()),
    };
    head.iter().chain(tail).chain(&page.items).inspect(|_| crate::work::steps(1))
}

fn fragments(page: &Page, story: StoryRef) -> impl Iterator<Item = Fragment<'_>> {
    story_items(page, story).filter_map(Fragment::read).filter(move |fragment| fragment.story == story)
}

fn horizontal_lines(page: &Page, story: StoryRef) -> impl Iterator<Item = LineHit<'_>> {
    fragments(page, story)
        .filter(|chunk| !chunk.turn.is_turned())
        .flat_map(|chunk| chunk.lines().map(move |(index, line)| LineHit::placed(chunk, index, line)))
}

pub fn page_lines(page: &Page, story: StoryRef) -> Vec<LineHit<'_>> {
    let mut lines: Vec<_> = horizontal_lines(page, story).collect();
    joins::clip(&mut lines);
    lines
}

#[derive(Clone, Copy)]
struct CellRef<'a> {
    table: &'a Path,
    row: usize,
    column: usize,
}

impl CellRef<'_> {
    fn contains(self, path: &Path) -> bool {
        let Some(inside) = path.0.strip_prefix(self.table.0.as_slice()) else { return false };
        matches!(inside, [r, c, ..] if *r == self.row as u32 && *c == self.column as u32)
    }
}

fn table_cell(page: &Page, story: StoryRef, point: Point) -> Option<CellRef<'_>> {
    story_items(page, story)
        .filter_map(|item| {
            let Placed::Cell { story: owner, table, rect, row, cell, covered: false, .. } = item else { return None };
            (*owner == story && rect.contains(point)).then_some(CellRef { table, row: *row, column: *cell })
        })
        .max_by_key(|slot| slot.table.0.len())
}

fn floating_areas(page: &Page) -> Vec<(&Path, Rect)> {
    use std::collections::HashMap;
    if page.float_tables.is_empty() {
        return Vec::new();
    }
    let mut floats: HashMap<&Path, Option<Rect>> = page.float_tables.iter().map(|path| (path, None)).collect();
    for item in &page.items {
        if let Placed::Cell { rect, story: StoryRef::Body, table, .. } = item
            && let Some(area) = floats.get_mut(table)
        {
            *area = Some(area.map_or(*rect, |existing| existing.union(rect)));
        }
    }
    floats.into_iter().filter_map(|(path, area)| Some((path, area?))).collect()
}

fn turned_at(page: &Page, story: StoryRef, point: Point, accept: impl Fn(&Path) -> bool, closest: bool) -> Option<Pos> {
    let found = fragments(page, story).filter(|f| accept(f.path)).filter_map(|f| Some((f, f.item.turned_bounds()?)));
    let chosen = if closest {
        let distance = |area: &Rect| band(point.x, area.x, area.right()).hypot(band(point.y, area.y, area.bottom()));
        found.min_by(|(_, a), (_, b)| distance(a).total_cmp(&distance(b)))
    } else {
        found.into_iter().find(|(_, area)| area.expand(2.).contains(point))
    };
    chosen.and_then(|(f, _)| f.turned_hit(point.x, point.y))
}

fn visual_neighbor(path: &Path, other: &Path) -> bool {
    path.0.iter().zip(&other.0).position(|(a, b)| a != b).is_some_and(|depth| depth % 3 == 2)
}

#[derive(Clone, Copy)]
struct Direction {
    up: bool,
}

impl Direction {
    fn comes_first(self, a: f32, b: f32) -> std::cmp::Ordering {
        if self.up { b.total_cmp(&a) } else { a.total_cmp(&b) }
    }

    fn ahead(self, line: &LineHit<'_>, caret: Caret) -> bool {
        let mid = (line.top + line.bottom) / 2.;
        let here = caret.top + caret.height / 2.;
        if self.up { mid < here - 1. && line.bottom <= here } else { mid > here + 1. && line.top >= here }
    }

    fn page(self, page: usize) -> Option<usize> {
        if self.up { page.checked_sub(1) } else { page.checked_add(1) }
    }

    fn nearest<'a, 'b>(self, lines: impl Iterator<Item = &'b LineHit<'a>>) -> Option<&'b LineHit<'a>> {
        if self.up { lines.max_by(|a, b| a.top.total_cmp(&b.top)) } else { lines.min_by(|a, b| a.top.total_cmp(&b.top)) }
    }

    fn across<'a, 'b>(self, lines: impl Iterator<Item = &'b LineHit<'a>> + Clone, x: f32) -> Option<&'b LineHit<'a>> {
        let n = self.nearest(lines.clone())?;
        lines
            .filter(|l| (l.source.path == n.source.path && l.source.li == n.source.li) || visual_neighbor(n.source.path, l.source.path))
            .min_by(|a, b| a.horizontal(x, 0.).total_cmp(&b.horizontal(x, 0.)).then(self.comes_first(a.top, b.top)))
    }
}

impl DocLayout {
    /// Generated list labels, in page coordinates, and their paragraph anchors.
    pub fn list_markers(&self, page: usize, story: StoryRef) -> impl Iterator<Item = (Pos, Rect, NumRef)> {
        self.list_marker_rows(page, story).map(|(chunk, line, label, number)| {
            let baseline = line.baseline - chunk.anchor;
            let ink = Rect::new(label.x, baseline - label.ascent, label.width, label.ascent);
            (chunk.pos(0), chunk.rect(ink), number)
        })
    }

    /// The label and its following gap, in page coordinates.
    pub fn list_marker_highlights(&self, page: usize, story: StoryRef) -> impl Iterator<Item = (Pos, [Rect; 2], NumRef)> {
        const MARKER_PADDING: f32 = 3.;
        const TEXT_CLEARANCE: f32 = 2.;
        self.list_marker_rows(page, story).map(|(chunk, line, label, number)| {
            let top = chunk.line_top(line);
            let baseline = line.baseline - chunk.anchor;
            let descent = if label.picture.is_some() {
                0.
            } else {
                label
                    .runs
                    .iter()
                    .filter_map(|run| chunk.text.styles.get(run.style as usize))
                    .map(|style| style.descent - style.shift)
                    .fold(0., f32::max)
            };
            let upper = (baseline - label.ascent - 1.).max(top);
            let lower = (baseline + descent + 1.).min(top + line.height);
            let left = label.x;
            let right = left + label.width;
            let text_edge = if line.rtl {
                line.vis.iter().map(|cluster| cluster.x + cluster.w).reduce(f32::max).or_else(|| line.xs.first().copied())
            } else {
                line.vis.iter().map(|cluster| cluster.x).reduce(f32::min).or_else(|| line.xs.first().copied())
            };
            // Take the inner padding from the existing gap so the highlight
            // can never grow into the item text, even with no list suffix.
            let available = if line.rtl { left - text_edge.unwrap_or(left) } else { text_edge.unwrap_or(right) - right }.max(0.);
            let usable = (available - TEXT_CLEARANCE).max(0.);
            let inner = usable.min(MARKER_PADDING);
            let gap_width = usable - inner;
            let (marker_x, gap_x) = if line.rtl { (left - inner, left - usable) } else { (left - MARKER_PADDING, right + inner) };
            let marker = chunk.rect(Rect::new(marker_x, upper, label.width + MARKER_PADDING + inner, lower - upper));
            let gap = chunk.rect(Rect::new(gap_x, upper, gap_width, lower - upper));
            (chunk.pos(0), [marker, gap], number)
        })
    }

    fn list_marker_rows(&self, page: usize, story: StoryRef) -> impl Iterator<Item = (Fragment<'_>, &Line, &crate::para::Label, NumRef)> {
        self.pages.get(page).into_iter().flat_map(move |sheet| fragments(sheet, story)).filter_map(|chunk| {
            let label = chunk.text.label.as_ref()?;
            let index = chunk.text.label_line();
            if !(chunk.start..chunk.end).contains(&index) || label.width <= 0. || label.ascent <= 0. {
                return None;
            }
            Some((chunk, &chunk.text.lines[index], label, chunk.text.rp.numbering?))
        })
    }

    pub fn hit(&self, page: usize, x: f32, y: f32, story: StoryRef) -> Option<Pos> {
        let sheet = self.pages.get(page)?;
        let point = Point::new(x, y);
        let floats = if story == StoryRef::Body { floating_areas(sheet) } else { vec![] };
        let visible =
            |path: &Path| !floats.iter().any(|&(table, area)| path.0.len() > table.0.len() && path.0.starts_with(&table.0) && !area.contains(point));
        let cell = table_cell(sheet, story, point);
        let in_cell = |path: &Path| cell.is_none_or(|address| address.contains(path));
        let anywhere = |_: &Path| true;
        if let Some(turned) = turned_at(sheet, story, point, |path| visible(path) && in_cell(path), false) {
            return Some(turned);
        }
        let lines = page_lines(sheet, story);
        let score = |line: &LineHit| 4. * line.vertical(y) + line.horizontal(x, 4.);
        let rank = |a: &&LineHit, b: &&LineHit| score(a).total_cmp(&score(b));
        if cell.is_some() {
            if let Some(nearest) = lines.iter().filter(|line| in_cell(line.source.path)).min_by(rank) {
                return Some(nearest.hit(x));
            }
            if let Some(nearest) = turned_at(sheet, story, point, in_cell, true) {
                return Some(nearest);
            }
        }
        if let Some(nearest) = lines.iter().filter(|line| visible(line.source.path)).min_by(rank) {
            return Some(nearest.hit(x));
        }
        let turned = turned_at(sheet, story, point, visible, true);
        if lines.is_empty() {
            turned.or_else(|| turned_at(sheet, story, point, anywhere, true))
        } else {
            turned.or_else(|| turned_at(sheet, story, point, anywhere, false)).or_else(|| lines.iter().min_by(rank).map(|line| line.hit(x)))
        }
    }

    /// Identify a displayed merge field at the pointer, using its shaped
    /// cluster rather than the nearest caret position.
    pub fn autofill_field_hit(&self, doc: &Document, page: usize, x: f32, y: f32, story: StoryRef) -> Option<(String, Pos)> {
        let sheet = self.pages.get(page)?;
        let point = Point::new(x, y);
        let cell = table_cell(sheet, story, point);
        let floats = if story == StoryRef::Body { floating_areas(sheet) } else { Vec::new() };
        fragments(sheet, story)
            .filter(|fragment| cell.is_none_or(|cell| cell.contains(fragment.path)))
            .filter(|fragment| {
                !floats
                    .iter()
                    .any(|(path, area)| fragment.path.0.len() > path.0.len() && fragment.path.0.starts_with(&path.0) && !area.contains(point))
            })
            .find_map(|fragment| {
                let (u, v) = crate::unturn_point(fragment.turn, fragment.x, fragment.y, x, y);
                let layout = fragment.text;
                fragment.lines().find_map(|(_, line)| {
                    let top = fragment.line_top(line);
                    if !(top..top + line.height).contains(&v) {
                        return None;
                    }
                    let start = layout.shown.partition_point(|(slot, ..)| *slot < line.c0);
                    layout.shown[start..].iter().take_while(|(slot, ..)| *slot < line.c1).find_map(|(slot, shown, _)| {
                        if shown.is_empty() || !(line.cl_left(*slot)?..line.cl_right(*slot)?).contains(&u) {
                            return None;
                        }
                        let offset = layout.clusters.get(*slot)?.start;
                        let InlineObject::Field { instr, code: false, .. } = doc.para(story, fragment.path)?.object_at(offset)? else { return None };
                        let name = crate::fields::autofill_field_name(instr)?;
                        Some((name, fragment.pos(offset)))
                    })
                })
            })
    }

    fn line_fragment<'a>(&'a self, pos: &Pos, hint: usize) -> Option<(usize, Fragment<'a>, usize, &'a Line)> {
        let locate = |(page, fragment): (usize, Fragment<'a>)| {
            let (index, line) = fragment.contains(pos.off)?;
            Some((page, fragment, index, line))
        };
        if pos.story == StoryRef::Body {
            // A single paragraph can span many pages. Stop at the first matching
            // range instead of building an owned list of all its fragments.
            return selection::body_fragments(self, &pos.path).find_map(locate);
        }
        selection::pieces(self, pos.story, &pos.path, hint).into_iter().find_map(locate)
    }

    pub fn para_props_at(&self, pos: &Pos, page_hint: usize) -> Option<&ResolvedPara> {
        selection::pieces(self, pos.story, &pos.path, page_hint).first().map(|(_, f)| &f.text.rp)
    }

    /// Return the generated list label at this paragraph, if it has one.
    pub fn paragraph_label_at(&self, pos: &Pos, page_hint: usize) -> Option<&str> {
        let (_, fragment, _, _) = self.line_fragment(pos, page_hint)?;
        Some(&fragment.text.label.as_ref()?.text)
    }

    pub fn caret(&self, pos: &Pos) -> Option<Caret> {
        self.caret_on(pos, 0)
    }

    pub fn caret_on(&self, pos: &Pos, page_hint: usize) -> Option<Caret> {
        let (page, f, index, line) = self.line_fragment(pos, page_hint)?;
        let x = f.text.x_of(index, pos.off)?.min(f.text.caret_limit(index).unwrap_or(f32::INFINITY));
        let (asc, desc) = f.text.caret_metrics(index);
        let y = f.line_top(line);
        let baseline = y + line.baseline - line.top;
        let top = (baseline - asc).max(y);
        let geometry = f.rect(Rect::new(x, top, 0., (baseline + desc - top).max(4.)));
        Some(Caret::within(page, geometry))
    }

    pub fn typing_style(&self, pos: &Pos, page_hint: usize) -> Option<(StyleRun, f32)> {
        let (_, f, _, line) = self.line_fragment(pos, page_hint)?;
        if f.turn != TextDirection::Horizontal {
            return None;
        }
        let style_at = |offset| {
            let clusters = &f.text.clusters;
            let index = clusters.partition_point(|c| c.end <= offset);
            let cluster = clusters.get(index).filter(|c| c.start <= offset)?;
            f.text.styles.get(cluster.style as usize)
        };
        let style = pos.off.checked_sub(1).and_then(style_at).or_else(|| style_at(pos.off)).or_else(|| f.text.styles.first())?;
        Some((style.clone(), f.y + line.baseline - f.anchor - style.shift))
    }

    pub fn turn_at(&self, pos: &Pos, page_hint: usize) -> Option<TextDirection> {
        selection::pieces(self, pos.story, &pos.path, page_hint)
            .into_iter()
            .find_map(|(_, f)| (f.turn.is_turned() && f.contains(pos.off).is_some()).then_some(f.turn))
    }

    pub fn turned_line(&self, pos: &Pos, goal: Option<f32>, next: bool, page_hint: usize) -> Option<(Pos, f32)> {
        let (page, current, index, _) = self.line_fragment(pos, page_hint)?;
        let parent = pos.path.parent();
        let lines = |sheet| {
            fragments(sheet, pos.story)
                .filter(|f| f.turn.is_turned() && f.path.parent() == parent)
                .flat_map(|f| f.lines().map(move |(index, _)| (f, index)))
        };
        let under_cursor = |f: Fragment, li| f.path == &pos.path && f.text.line_of(pos.off) == li;
        let sheet = self.pages.get(page)?;
        let iter = lines(sheet);
        let candidate = if next {
            let mut iter = iter.skip_while(|&(f, id)| !under_cursor(f, id));
            iter.next()?;
            iter.next()
        } else {
            let mut before = None;
            let mut cursor = false;
            for (f, id) in iter {
                if under_cursor(f, id) {
                    cursor = true;
                    break;
                }
                before = Some((f, id));
            }
            if !cursor {
                return None;
            }
            before
        };
        let key = (&pos.path, index);
        let (target, slot) = match candidate {
            Some(pair) => pair,
            None if pos.story == StoryRef::Body => {
                let neighbor = self.pages.get(Direction { up: !next }.page(page)?)?;
                if next {
                    lines(neighbor).find(|&(f, line)| (f.path, line) > key)?
                } else {
                    lines(neighbor).filter(|&(f, line)| (f.path, line) < key).last()?
                }
            }
            None => return None,
        };
        let x = goal.or_else(|| current.text.x_of(index, pos.off))?;
        Some((target.pos(target.text.off_at_x(slot, x)), x))
    }

    pub fn vertical(&self, pos: &Pos, goal_x: Option<f32>, dir: i32, hint: usize) -> Option<(Pos, f32)> {
        let caret = self.caret_on(pos, hint)?;
        let line_direction = Direction { up: dir < 0 };
        let x = goal_x.unwrap_or(caret.x);
        let sheet = self.pages.get(caret.page)?;
        let all = page_lines(sheet, pos.story);
        let eligible = all.iter().filter(|line| line_direction.ahead(line, caret));
        let aligned = line_direction.nearest(eligible.clone().filter(|line| line.left - 2. <= x && x <= line.right + 2.));
        let target = if let Some(at_x) = aligned {
            let a = &pos.path;
            let b = at_x.source.path;
            let (from, to) = if a <= b { (a, b) } else { (b, a) };
            let missed = eligible.filter(|line| {
                let encountered_first = if line_direction.up { line.top > at_x.top } else { line.top < at_x.top };
                encountered_first
                    && line.source.path > from
                    && line.source.path < to
                    && !visual_neighbor(a, line.source.path)
                    && !visual_neighbor(b, line.source.path)
            });
            line_direction.across(missed, x).or(Some(at_x))
        } else {
            line_direction.across(eligible, x)
        };
        let target = if let Some(target) = target {
            target.hit(x)
        } else {
            let next = self.pages.get(line_direction.page(caret.page)?)?;
            line_direction.nearest(page_lines(next, pos.story).iter())?.hit(x)
        };
        Some((target, x))
    }

    pub fn line_toward(&self, pos: &Pos, hint: usize, x: f32, y: f32, dir: i32) -> Option<Pos> {
        let caret = self.caret_on(pos, hint)?;
        let toward = Direction { up: dir < 0 };
        let page = self.pages.get(caret.page)?;
        page_lines(page, pos.story)
            .into_iter()
            .filter(|line| toward.ahead(line, caret))
            .min_by(|a, b| a.vertical(y).total_cmp(&b.vertical(y)).then(a.horizontal(x, 0.).total_cmp(&b.horizontal(x, 0.))))
            .map(|best| best.hit(x))
    }

    pub fn line_bounds(&self, pos: &Pos, hint: usize) -> Option<(Pos, Pos)> {
        let (_, f, index, line) = self.line_fragment(pos, hint)?;
        let limit = match line.end {
            LineEnd::LineBreak | LineEnd::PageBreak | LineEnd::ColumnBreak if line.stop > line.start => {
                f.text.clusters.get(line.c1.saturating_sub(1)).map_or(line.stop, |cluster| cluster.start)
            }
            LineEnd::Wrap => f.text.line_offsets(index).into_iter().max().unwrap_or(line.stop),
            _ => line.stop,
        };
        Some((f.pos(line.start), f.pos(limit)))
    }

    pub fn line_span(&self, pos: &Pos, hint: usize) -> Option<(Pos, Pos, bool)> {
        let (_, f, index, line) = self.line_fragment(pos, hint)?;
        let next = f.text.lines.get(index + 1);
        let end = next.map_or(line.stop, |following| following.start).max(line.start);
        Some((f.pos(line.start), f.pos(end), next.is_none()))
    }

    pub fn selection_bar_at(&self, index: usize, x: f32, y: f32) -> Option<Pos> {
        let page = self.pages.get(index)?;
        if !x.is_finite() || !y.is_finite() || x < 0. || x > page.w || y < page.body.y || y > page.body.bottom() {
            return None;
        }
        let gutter = match (x < page.body.x, x > page.body.right()) {
            (true, _) => Gutter::Left(page.body.x - 0.5),
            (false, true) => Gutter::Right(page.body.right() + 0.5),
            _ => return None,
        };
        let hit = line_by_height(page, y, false)?;
        let line = hit.source.para.lines.get(hit.source.li)?;
        if hit.source.path.0.len() > 1 || !gutter.selects(page, &hit, line.rtl) {
            return None;
        }
        Some(Pos::new(StoryRef::Body, hit.source.path.clone(), line.start))
    }

    /// Find the first body text position in document order on a rendered page.
    pub fn page_body_start(&self, index: usize) -> Option<Pos> {
        fragments(self.pages.get(index)?, StoryRef::Body)
            .filter_map(|fragment| {
                let line = fragment.text.lines.get(fragment.start)?;
                Some(Pos::new(StoryRef::Body, fragment.path.clone(), line.start))
            })
            .min()
    }

    pub fn body_line_at(&self, index: usize, y: f32) -> Option<Pos> {
        if !y.is_finite() {
            return None;
        }
        let target = line_by_height(self.pages.get(index)?, y, true)?;
        Some(Pos::new(StoryRef::Body, target.source.path.clone(), target.source.para.lines.get(target.source.li)?.start))
    }

    pub fn visual_step(&self, pos: &Pos, left: bool, hint: usize) -> Option<VisualStep> {
        let (_, f, index, line) = self.line_fragment(pos, hint)?;
        let from = f.text.x_of(index, pos.off)?;
        let threshold = if left { from - 0.01 } else { from + 0.01 };
        let mut best = None;
        let mut distance = f32::INFINITY;
        for (offset, x) in f.text.line_carets(index) {
            let Some(x) = x else { continue };
            if (left && x >= threshold) || (!left && x <= threshold) {
                continue;
            }
            let delta = (x - from).abs();
            if delta >= distance {
                continue;
            }
            let omissions = &f.text.left_out;
            let next = omissions.partition_point(|span| span.end <= offset);
            if omissions.get(next).is_some_and(|span| span.start < offset) {
                continue;
            }
            best = Some(offset);
            distance = delta;
        }
        Some(VisualStep::from_fragment(f, best, index, line))
    }

    pub fn equation_geom(&self, pos: &Pos, hint: usize) -> Option<(usize, f32, f32, Arc<crate::math::MathLayout>)> {
        let EquationBox { page, x, base, math, .. } = self.equation_box(pos, hint)?;
        Some((page, x, base, math))
    }

    pub fn equation_box(&self, pos: &Pos, hint: usize) -> Option<EquationBox> {
        for (page, f) in selection::pieces(self, pos.story, &pos.path, hint) {
            if f.turn != TextDirection::Horizontal {
                continue;
            }
            let Some((_, line)) = f.contains(pos.off) else { continue };
            let clusters = f.text.clusters.get(line.c0..line.c1)?;
            let start = clusters.partition_point(|c| c.start < pos.off);
            if let Some((relative, math)) =
                clusters[start..].iter().take_while(|c| c.start == pos.off).enumerate().find_map(|(i, c)| Some((i, equation(f.text, c.kind)?)))
            {
                let x = f.x + line.cl_left(line.c0 + start + relative)?;
                let top = f.y + f.line_top(line);
                let base = top + line.baseline - line.top;
                return Some(EquationBox {
                    page,
                    x,
                    base,
                    top: (base - math.ascent).min(top),
                    bottom: (base + math.descent).max(top + line.height),
                    math: math.clone(),
                });
            }
        }
        None
    }

    pub fn equation_hit(&self, page: usize, x: f32, y: f32, story: StoryRef) -> Option<(Pos, document::math_edit::MathPos)> {
        let sheet = self.pages.get(page)?;
        for f in fragments(sheet, story).filter(|f| !f.turn.is_turned() && !f.text.maths.is_empty()) {
            for (_, line) in f.lines() {
                let base = f.y + f.line_top(line) + (line.baseline - line.top);
                let clusters = f.text.clusters.get(line.c0..line.c1).unwrap_or_default();
                for (index, cluster) in clusters.iter().enumerate() {
                    let Some(math) = equation(f.text, cluster.kind) else { continue };
                    let left = f.x + line.cl_left(line.c0 + index).unwrap_or_default();
                    if x < left - 2. || x > left + math.width + 2. || y < base - math.ascent - 2. || y > base + math.descent + 2. {
                        continue;
                    }
                    let slot = math.hit(x - left, base - y)?;
                    return Some((f.pos(cluster.start), document::math_edit::MathPos::new(slot.path.clone(), slot.off)));
                }
            }
        }
        None
    }

    pub fn page_of(&self, pos: &Pos) -> Option<usize> {
        let (page, run, index, _) = self.line_fragment(pos, 0)?;
        // Keep the same validity check as caret_on, without computing glyph
        // ascent, line bounds or the rotated cursor rectangle.
        run.text.x_of(index, pos.off)?;
        Some(page)
    }

    pub fn cell_at(&self, page: usize, x: f32, y: f32) -> Option<(StoryRef, Path, usize, usize)> {
        let point = Point::new(x, y);
        self.pages.get(page)?.items.iter().rev().find_map(|item| {
            let Placed::Cell { story, table, row, cell, rect, covered: false, .. } = item else { return None };
            rect.contains(point).then(|| (*story, table.clone(), *row, *cell))
        })
    }
}

#[cfg(test)]
mod autofill_tests {
    use super::*;

    #[test]
    fn autofill_field_hit_uses_only_the_shaped_field_cluster() {
        let mut doc = Document::from_text("Dear reader");
        doc.insert_object(
            &Pos::body(0, 5),
            InlineObject::Field {
                instr: "MERGEFIELD \"Customer name\"".into(),
                result: "«Customer name»".into(),
                locked: false,
                dirty: false,
                code: false,
                form: String::new(),
            },
            &Default::default(),
        )
        .unwrap();
        let layout = crate::layout(&doc, &mut crate::LayoutCache::new(), &Default::default());
        let line = page_lines(&layout.pages[0], StoryRef::Body)[0];
        let slot = line.source.para.shown[0].0;
        let shape = &line.source.para.lines[line.source.li];
        let left = line.x + shape.cl_left(slot).unwrap();
        let right = line.x + shape.cl_right(slot).unwrap();
        let mid = (line.top + line.bottom) / 2.;
        let hit = |x, y| layout.autofill_field_hit(&doc, 0, x, y, StoryRef::Body);
        assert_eq!(hit((left + right) / 2., mid), Some(("Customer name".into(), Pos::body(0, 5))));
        assert_eq!(hit(left - 0.5, mid), None);
        assert_eq!(hit(right + 0.5, mid), None);
        assert_eq!(hit((left + right) / 2., line.bottom + 0.5), None);

        let paragraph = doc.para_mut(StoryRef::Body, &Path::top(0)).unwrap();
        let InlineObject::Field { code, .. } = &mut paragraph.objects[0] else { panic!("expected a field") };
        *code = true;
        paragraph.touch();
        let layout = crate::layout(&doc, &mut crate::LayoutCache::new(), &Default::default());
        assert_eq!(layout.autofill_field_hit(&doc, 0, (left + right) / 2., mid, StoryRef::Body), None);
    }
}

#[derive(Clone, Copy)]
enum Gutter {
    Left(f32),
    Right(f32),
}

impl Gutter {
    fn selects(&self, page: &Page, hit: &LineHit<'_>, rtl: bool) -> bool {
        match (*self, rtl) {
            (Self::Left(start), false) => hit.left >= start,
            (Self::Right(end), true) => {
                if hit.right <= end {
                    return true;
                }
                // A joined paragraph can clip the right edge. Stop at the
                // first join that puts the text back inside the gutter.
                horizontal_lines(page, StoryRef::Body).any(|next| {
                    next.left <= end && next.continuation() && hit.top < next.bottom && next.top < hit.bottom && hit.bounds_strict(next.left)
                })
            }
            _ => false,
        }
    }
}

fn line_by_height(page: &Page, y: f32, root_only: bool) -> Option<LineHit<'_>> {
    horizontal_lines(page, StoryRef::Body)
        .filter(|line| !root_only || line.source.path.0.len() <= 1)
        .min_by(|a, b| a.vertical(y).total_cmp(&b.vertical(y)).then(a.left.total_cmp(&b.left)))
}

fn equation(para: &ParaLayout, kind: ClKind) -> Option<&Arc<crate::math::MathLayout>> {
    let ClKind::Object(object) = kind else { return None };
    let index = para.maths.binary_search_by_key(&object, |&(id, _)| id).ok()?;
    Some(&para.maths[index].1)
}
