use std::collections::HashMap;

use document::para::OBJ;
use document::wordart::TextWarp;

use super::glyphs::{Authors, upright_east_asian};
use super::lines::{LineRender, lines};
use super::objects::{ShapeLook, effects_in, graphic_draws, object_draws, shape_draws, spun};
use super::options::{DisplayOptions, Hidden};
use super::paint::Stroke;
use super::{Border, BorderStyle, ChangeBar, Document, Draw, InlineObject, Rect, Rgb, Spin, StoryRef, TextDirection, Underline};
use crate::{CommentRanges, Page, Placed, para::LineEnd};

/// Shared colour for both ends of a tracked move.
pub const MOVE_COLOR: Rgb = Rgb(26, 127, 55);

/// Automatic change-bar colour.
pub const CHANGE_BAR: Rgb = Rgb(80, 80, 80);

pub fn revision_color(author: u32) -> Rgb {
    const AUTHORS: [Rgb; 6] = [Rgb(176, 30, 143), Rgb(30, 110, 176), Rgb(46, 139, 62), Rgb(192, 90, 16), Rgb(112, 60, 176), Rgb(14, 124, 134)];
    AUTHORS[author as usize % AUTHORS.len()]
}

pub(super) fn stroke_of(underline: Underline) -> Stroke {
    match underline {
        Underline::DashHeavy | Underline::Dash => Stroke::Dashed,
        Underline::DoubleWave | Underline::Wave => Stroke::Wave,
        Underline::Double => Stroke::Double,
        Underline::DotDotDash => Stroke::DotDotDash,
        Underline::DotDash => Stroke::DotDash,
        Underline::Dotted => Stroke::Dotted,
        _ => Stroke::Solid,
    }
}

pub fn page_display(doc: &Document, page: &Page, opts: &DisplayOptions) -> Vec<Draw> {
    let authors = Authors::new(doc);
    let mut drawing = Vec::new();
    for (body, items) in [(false, page.header.as_slice()), (false, page.footer.as_slice()), (true, page.items.as_slice())] {
        let painter = Painter { doc, authors: &authors, opts, alpha: opacity(opts, body), comments: page.comment_ranges.as_deref() };
        painter.story(items, &mut drawing);
    }
    Painter { doc, authors: &authors, opts, alpha: opacity(opts, true), comments: page.comment_ranges.as_deref() }.change_bars(
        page,
        &page.items,
        &mut drawing,
    );
    drawing
}

/// Each layer is drawn at full opacity so compositing does not darken overlapping borders.
pub fn page_layers(doc: &Document, page: &Page, opts: &DisplayOptions) -> [(f32, Vec<Draw>); 2] {
    let authors = Authors::new(doc);
    let painter = Painter { doc, authors: &authors, opts, alpha: 1.0, comments: page.comment_ranges.as_deref() };
    let [mut margins, mut body] = std::array::from_fn(|_| Vec::new());
    for part in [&page.header, &page.footer] {
        painter.story(part, &mut margins);
    }
    painter.story(&page.items, &mut body);
    painter.change_bars(page, &page.items, &mut body);
    [(opacity(opts, false), margins), (opacity(opts, true), body)]
}

fn opacity(options: &DisplayOptions, body: bool) -> f32 {
    match if body { options.dim_body } else { options.dim_header } {
        true => 0.45,
        false => 1.0,
    }
}

fn story_items(page: &Page) -> [&[Placed]; 3] {
    [&page.header, &page.footer, &page.items]
}

/// Page-wide drawing indices shared by callers emitting and tagging each item individually.
pub struct ItemDisplay<'a> {
    doc: &'a Document,
    page: &'a Page,
    authors: Authors<'a>,
    clips: CellClips,
    warps: WarpIndex<'a>,
    frames: Frames,
}

impl<'a> ItemDisplay<'a> {
    pub fn new(doc: &'a Document, page: &'a Page) -> Self {
        let parts = story_items(page);
        let clips = CellClips::new(parts.into_iter().flatten());
        let warps = WarpIndex::new(parts.into_iter().flat_map(|part| find_warps(doc, part)), parts.into_iter().flatten());
        let frames = Frames::new([page.items.as_slice(), page.header.as_slice(), page.footer.as_slice()].into_iter().flatten());
        Self { doc, page, authors: Authors::new(doc), clips, warps, frames }
    }

    pub fn draws(&self, placed: &Placed, opts: &DisplayOptions) -> Vec<Draw> {
        let mut output = Vec::new();
        let painter =
            Painter { doc: self.doc, authors: &self.authors, opts, alpha: opacity(opts, true), comments: self.page.comment_ranges.as_deref() };
        if let Some(warp) = self.warps.for_line(placed) {
            if warp.lines.first().is_some_and(|first| std::ptr::eq(*first, placed)) {
                painter.warp(warp.frame, warp.transform, warp.lines.iter().copied(), &mut output);
            } else if !story_items(self.page).iter().any(|part| part.as_ptr_range().contains(&std::ptr::from_ref(placed))) {
                painter.isolated(placed, &self.clips, &mut output);
            }
        } else {
            let frame = self.frames.turned(placed);
            if let Some((_, frame)) = frame {
                painter.isolated(placed, &self.clips, &mut output);
                output = vec![Draw::rotated(frame.rect, frame.spin, output)];
            } else {
                painter.isolated(placed, &self.clips, &mut output);
            }
        }
        painter.change_bars(self.page, std::slice::from_ref(placed), &mut output);
        output
    }
}

/// Render the floating-object drag preview over an otherwise empty drawing.
pub fn object_display(doc: &Document, page: &Page, object: &InlineObject, rect: Rect, text_box: Option<u32>, opts: &DisplayOptions) -> Vec<Draw> {
    let mut output = Vec::new();
    object_draws(object, rect, Spin::default(), 1.0, opts, None, &mut output);
    let Some(story) = text_box else { return output };
    let authors = Authors::new(doc);
    let painter = Painter { doc, authors: &authors, opts, alpha: 1.0, comments: page.comment_ranges.as_deref() };
    for part in [&page.items, &page.header, &page.footer] {
        let matching = || part.iter().filter(|placed| text_story(placed) == Some(story));
        let selected = find_warps(doc, part).into_iter().find(|warp| warp.story == story);
        if let Some(warp) = selected.filter(|_| matching().next().is_some()) {
            painter.warp(warp.frame, warp.transform, matching(), &mut output);
        } else {
            for line in matching() {
                painter.item(line, Spin::default(), &mut output);
            }
        }
    }
    output
}

struct Painter<'a, 'authors> {
    doc: &'a Document,
    authors: &'authors Authors<'a>,
    opts: &'a DisplayOptions,
    alpha: f32,
    comments: Option<&'a CommentRanges>,
}

impl Painter<'_, '_> {
    fn story(&self, placed: &[Placed], output: &mut Vec<Draw>) {
        let hidden = self.opts.hide_object.as_ref().map(|path| Hidden::new(self.doc, path));
        let frames = Frames::new(placed.iter());
        let mut groups = Vec::new();
        let mut frame_for_line = Vec::new();
        if frames.has_rotation {
            groups.resize_with(frames.count, Vec::new);
            frame_for_line.reserve(placed.len());
            for item in placed {
                let frame = frames.turned(item);
                if let Some((index, _)) = frame {
                    groups[index].push(item);
                }
                frame_for_line.push(frame);
            }
        }
        let mut warps = WarpIndex::new(find_warps(self.doc, placed), placed.iter());
        let clips = CellClips::new(placed.iter());

        for (index, item) in placed.iter().enumerate() {
            if hidden.as_ref().is_some_and(|visibility| visibility.hides(item)) {
                continue;
            }
            let frame = frame_for_line.get(index).copied().flatten();
            if frame.is_none()
                && let Some(rect) = clips.for_line(item)
            {
                self.clipped(item, rect, output);
            } else if let Some(warp) = warps.for_line_mut(item) {
                if !warp.lines.is_empty() {
                    self.warp(warp.frame, warp.transform, std::mem::take(&mut warp.lines).into_iter(), output);
                }
            } else if let Some((key, transform)) = frame {
                let group = std::mem::take(&mut groups[key]);
                if !group.is_empty() {
                    let mut children = Vec::new();
                    for member in group {
                        self.with_clip(member, &clips, &mut children);
                    }
                    spun(transform.spin, transform.rect, children, output);
                }
            } else {
                self.item(item, Spin::default(), output);
            }
        }
    }

    fn isolated(&self, item: &Placed, clips: &CellClips, output: &mut Vec<Draw>) {
        let hidden = self.opts.hide_object.as_ref().map(|path| Hidden::new(self.doc, path));
        if !hidden.as_ref().is_some_and(|visibility| visibility.hides(item)) {
            self.with_clip(item, clips, output);
        }
    }

    fn with_clip(&self, item: &Placed, clips: &CellClips, output: &mut Vec<Draw>) {
        if let Some(rect) = clips.for_line(item) {
            self.clipped(item, rect, output);
        } else {
            self.item(item, Spin::default(), output);
        }
    }

    fn clipped(&self, item: &Placed, rect: Rect, output: &mut Vec<Draw>) {
        let mut children = Vec::new();
        self.item(item, Spin::default(), &mut children);
        output.push(Draw::Clip { rect, items: children });
    }
}

#[derive(Clone, Copy)]
struct Frame {
    rect: Rect,
    spin: Spin,
}

#[derive(Default)]
struct Frames {
    by_story: HashMap<u32, Vec<(usize, Frame)>>,
    count: usize,
    has_rotation: bool,
}

impl Frames {
    fn new<'a>(placed: impl Iterator<Item = &'a Placed>) -> Self {
        let mut frames = Self::default();
        for item in placed {
            if let Placed::Object { rect, spin, text_box: Some(id), .. } = item {
                let degrees = spin.deg + if spin.flip_v() { 180.0 } else { 0.0 };
                let spin = Spin::new(degrees, false, false);
                frames.has_rotation |= !spin.is_identity();
                frames.by_story.entry(*id).or_default().push((frames.count, Frame { rect: *rect, spin }));
                frames.count += 1;
            }
        }
        frames
    }

    fn turned(&self, placed: &Placed) -> Option<(usize, Frame)> {
        if !self.has_rotation {
            return None;
        }
        let Placed::Lines { story: StoryRef(Some(id)), x, y, .. } = placed else { return None };
        let distance = |rect: Rect| {
            let dx = (rect.x - x).max(x - rect.right()).max(0.0);
            let dy = (rect.y - y).max(y - rect.bottom()).max(0.0);
            dx * dx + dy * dy
        };
        let closest = self.by_story.get(id)?.iter().min_by(|a, b| distance(a.1.rect).total_cmp(&distance(b.1.rect)))?;
        (!closest.1.spin.is_identity()).then_some(*closest)
    }
}

fn text_story(item: &Placed) -> Option<u32> {
    match item {
        Placed::Lines { story: StoryRef(Some(id)), .. } => Some(*id),
        _ => None,
    }
}

#[derive(Default)]
struct CellClips {
    by_story: HashMap<StoryRef, HashMap<Vec<u32>, (usize, Rect)>>,
}

impl CellClips {
    fn new<'a>(placements: impl Iterator<Item = &'a Placed>) -> Self {
        let mut index = Self::default();
        for (order, placement) in placements.enumerate() {
            if let Placed::Cell { clip: true, story, table, row, cell, rect, .. } = placement
                && let (Ok(row), Ok(cell)) = (u32::try_from(*row), u32::try_from(*cell))
            {
                crate::work::steps(1);
                let mut address = Vec::with_capacity(table.0.len() + 2);
                address.extend_from_slice(&table.0);
                address.extend([row, cell]);
                index.by_story.entry(*story).or_default().entry(address).or_insert((order, *rect));
            }
        }
        index
    }

    fn for_line(&self, placement: &Placed) -> Option<Rect> {
        let Placed::Lines { story, path, .. } = placement else { return None };
        self.lookup(*story, &path.0)
    }

    fn lookup(&self, story: StoryRef, path: &[u32]) -> Option<Rect> {
        let cells = self.by_story.get(&story)?;
        let mut winner = None;
        for depth in 2..=path.len() {
            crate::work::steps(1);
            if let Some(&(order, bounds)) = cells.get(&path[..depth])
                && winner.is_none_or(|(prior, _)| order < prior)
            {
                winner = Some((order, bounds));
            }
        }
        winner.map(|(_, bounds)| bounds)
    }
}

#[derive(Clone, Copy)]
struct WarpPlacement<'a> {
    story: u32,
    frame: Rect,
    transform: &'a TextWarp,
}

struct WarpedBox<'a> {
    frame: Rect,
    transform: &'a TextWarp,
    lines: Vec<&'a Placed>,
}

struct WarpIndex<'a>(HashMap<u32, WarpedBox<'a>>);

impl<'a> WarpIndex<'a> {
    fn new(warps: impl IntoIterator<Item = WarpPlacement<'a>>, lines: impl Iterator<Item = &'a Placed>) -> Self {
        let mut index = HashMap::new();
        for warp in warps {
            index.entry(warp.story).or_insert(WarpedBox { frame: warp.frame, transform: warp.transform, lines: Vec::new() });
        }
        if !index.is_empty() {
            for placed in lines {
                crate::work::steps(1);
                if let Some(warp) = text_story(placed).and_then(|story| index.get_mut(&story)) {
                    warp.lines.push(placed);
                }
            }
        }
        Self(index)
    }

    fn for_line(&self, item: &Placed) -> Option<&WarpedBox<'a>> {
        self.0.get(&text_story(item)?)
    }

    fn for_line_mut(&mut self, item: &Placed) -> Option<&mut WarpedBox<'a>> {
        self.0.get_mut(&text_story(item)?)
    }
}

fn find_warps<'a>(doc: &'a Document, placed: &[Placed]) -> Vec<WarpPlacement<'a>> {
    #[derive(Default)]
    struct Requests<'a> {
        objects: HashMap<usize, Option<&'a InlineObject>>,
    }

    let mut paragraphs: HashMap<_, Requests<'a>> = HashMap::new();
    for item in placed {
        if let Placed::Object { story, path, off, .. } = item {
            paragraphs.entry((*story, path)).or_default().objects.entry(*off).or_insert(None);
        }
    }
    for ((story, path), requests) in &mut paragraphs {
        let Some(para) = doc.para(*story, path) else { continue };
        let end = requests
            .objects
            .keys()
            .copied()
            .filter(|&offset| para.text.get(offset..).is_some_and(|rest| rest.starts_with(OBJ)))
            .max()
            .map_or(0, |last| last + OBJ.len_utf8());
        for ((offset, _), object) in para.text[..end].match_indices(OBJ).zip(&para.objects) {
            if let Some(slot) = requests.objects.get_mut(&offset) {
                *slot = Some(object);
            }
        }
    }

    let mut warps = Vec::new();
    for item in placed {
        let Placed::Object { rect, spin, story, path, off, text_box, .. } = item else { continue };
        let Some(object) = paragraphs.get(&(*story, path)).and_then(|entry| entry.objects.get(off)).and_then(|matched| *matched) else { continue };
        match object {
            InlineObject::Shape { extra, .. } => {
                if let (Some(story), Some(transform)) = (*text_box, extra.warp.as_ref().filter(|warp| !warp.is_plain())) {
                    warps.push(WarpPlacement { story, frame: *rect, transform });
                }
            }
            InlineObject::Group { .. } => {
                let centre = units::Point::new(rect.x + rect.w / 2.0, rect.y + rect.h / 2.0);
                for ([x, y, width, height], child) in object.group_rects(rect.x, rect.y, rect.w, rect.h) {
                    if let InlineObject::Shape { story: Some(story), float, extra, .. } = child
                        && !float.hidden
                        && let Some(transform) = extra.warp.as_ref().filter(|warp| !warp.is_plain())
                    {
                        let frame = crate::floats::carried(Rect::new(x, y, width, height), *spin, centre);
                        warps.push(WarpPlacement { story: *story, frame, transform });
                    }
                }
            }
            _ => {}
        }
    }
    warps
}

impl Painter<'_, '_> {
    fn warp<'a>(&self, rect: Rect, transform: &TextWarp, lines: impl Iterator<Item = &'a Placed>, output: &mut Vec<Draw>) {
        use crate::wordart::{Warp, glyph_path, path_box, warp_path};
        let mut original = Vec::new();
        for line in lines {
            self.item(line, Spin::default(), &mut original);
        }

        let art: Vec<_> = original
            .iter()
            .enumerate()
            .filter_map(|(index, draw)| {
                let path = match draw {
                    Draw::Art { path, .. } => std::borrow::Cow::Borrowed(path),
                    Draw::Glyphs { face, size, glyphs, alpha, synth_italic, .. } if *alpha > 0.0 => {
                        std::borrow::Cow::Owned(glyph_path(face, *size, glyphs, *synth_italic))
                    }
                    _ => return None,
                };
                Some((index, path))
            })
            .collect();
        let inset = Rect::new(rect.x + 7.2, rect.y + 3.6, (rect.w - 14.4).max(1.0), (rect.h - 7.2).max(1.0));
        let Some(bounds) = art.iter().filter_map(|(_, path)| path_box(path)).reduce(|left, right| left.union(right)) else {
            output.extend(original);
            return;
        };
        let ratio = (bounds.height() / bounds.width().max(1e-3)) as f32;
        let Some(warp) = Warp::new(transform, inset, ratio) else {
            output.extend(original);
            return;
        };
        for (index, path) in art {
            let (effects, color, alpha) = match &original[index] {
                Draw::Art { fx, color, alpha, .. } => (fx.clone(), *color, *alpha),
                Draw::Glyphs { color, alpha, .. } => (Box::default(), *color, *alpha),
                _ => continue,
            };
            output.push(Draw::Art { path: warp_path(&path, bounds, &warp), fx: effects, color, alpha, text_bg: None });
        }
        // Keep searchable glyph runs at zero opacity alongside the visible outlines.
        output.extend(original.into_iter().filter_map(|mut draw| {
            if let Draw::Glyphs { alpha, .. } = &mut draw {
                *alpha = 0.0;
                Some(draw)
            } else {
                None
            }
        }));
    }
}

impl Painter<'_, '_> {
    fn change_bars(&self, page: &Page, items: &[Placed], output: &mut Vec<Draw>) {
        let marks = &self.opts.revisions;
        let (text, formats) = (marks.insertions_deletions, marks.formatting);
        if !self.opts.markup || !(text || formats) || marks.changed_lines == ChangeBar::None {
            return;
        }
        let outside_right = self.doc.settings.mirror_margins && page.number % 2 == 1;
        let right = marks.changed_lines == ChangeBar::Right || (marks.changed_lines == ChangeBar::Outside && outside_right);
        let x = if right { page.body.right() + 9.0 } else { page.body.x - 9.0 };
        let color = marks.changed_lines_color.unwrap_or(CHANGE_BAR);
        for item in items {
            let Placed::Lines { story, path, para, l0, l1, y, turn, .. } = item else { continue };
            if turn.is_turned() {
                continue;
            }
            let Some(first) = para.lines.get(*l0) else { continue };
            let model = self.doc.para(*story, path);
            let whole = formats && model.is_some_and(|p| p.props.fmt_change.is_some());
            let terminal = model.is_some_and(|p| {
                let mark = &p.mark;
                (text && (mark.ins.is_some() || mark.del.is_some())) || (formats && mark.fmt_change.is_some())
            });
            for line in para.lines.iter().skip(*l0).take(l1.saturating_sub(*l0)) {
                let affected = whole
                    || (terminal && line.end == LineEnd::Para)
                    || para
                        .clusters
                        .iter()
                        .skip(line.c0)
                        .take(line.c1.saturating_sub(line.c0))
                        .filter_map(|cluster| para.styles.get(cluster.style as usize))
                        .any(|style| {
                            let props = &style.rc;
                            (text && (props.ins.is_some() || props.del.is_some())) || (formats && props.fmt.is_some())
                        });
                if affected {
                    let top = y + (line.top - first.top);
                    output.push(Draw::Line {
                        x0: x,
                        y0: top,
                        x1: x,
                        y1: top + line.height,
                        color,
                        width: 0.75,
                        stroke: Stroke::Solid,
                        alpha: self.alpha,
                        text_bg: None,
                    });
                }
            }
        }
    }

    fn item(&self, item: &Placed, outer: Spin, output: &mut Vec<Draw>) {
        let alpha = self.alpha;
        match item {
            Placed::Lines { story, path, para, l0, l1, x, y, turn } => {
                let is_turned = turn.is_turned();
                let down = matches!(turn, TextDirection::Down | TextDirection::DownLeftToRight);
                let render = LineRender {
                    doc: self.doc,
                    story: *story,
                    path,
                    pl: para,
                    range: *l0..*l1,
                    origin: if is_turned { (0.0, 0.0) } else { (*x, *y) },
                    opts: self.opts,
                    authors: self.authors,
                    comments: self
                        .comments
                        .filter(|_| self.opts.markup && self.opts.revisions.comments)
                        .map_or(&[], |ranges| ranges.in_story(*story)),
                    alpha,
                    down,
                };
                if is_turned {
                    let mut glyphs = Vec::new();
                    lines(render, &mut glyphs);
                    let cell = path.cell().and_then(|(table, row, col)| self.doc.table(*story, &table)?.rows.get(row)?.cells.get(col));
                    if !cell.is_some_and(|cell| cell.props.text_direction.is_turned()) {
                        for glyph in &mut glyphs {
                            if let Draw::Glyphs { link, .. } = glyph {
                                *link = None;
                            }
                        }
                    }
                    if down {
                        glyphs = upright_east_asian(glyphs);
                    }
                    output.push(Draw::Turned { x: *x, y: *y, turn: *turn, items: glyphs });
                } else {
                    lines(render, output);
                }
            }
            Placed::Clip { rect, spin, items } => {
                let mut drawing = Vec::new();
                let absolute = spin.within(outer);
                for child in items {
                    self.item(child, absolute, &mut drawing);
                }
                Draw::in_frame(*rect, *spin, output, |output| output.push(Draw::Clip { rect: *rect, items: drawing }));
            }
            Placed::Fill { rect, color } => output.push(Draw::Fill { rect: *rect, color: *color, alpha, text_bg: false }),
            Placed::Rule { x0, y0, x1, y1, border } => output.push(border_line((*x0, *y0), (*x1, *y1), border, alpha)),
            Placed::PageArt { rect, sides } => {
                crate::page_art::paint([rect.x, rect.y, rect.right(), rect.bottom()], **sides, |segs, color| {
                    output.push(Draw::Path {
                        segs,
                        fill: Some(super::Paint::solid(color)),
                        stroke: None,
                        stroke_width: 0.,
                        dash: Vec::new(),
                        cap: Default::default(),
                    });
                });
            }
            Placed::PageRule { x0, y0, x1, y1, border } => {
                output.push(stroke_line((*x0, *y0), (*x1, *y1), border, crate::page_border::stroke(border.style), alpha));
            }
            Placed::Image { rect, media, crop, spin, fx, story, path, off } => {
                let link = self.doc.para(*story, path).and_then(|p| {
                    let link = p.props_of_char(*off).link.as_ref().filter(|link| !link.is_empty())?;
                    matches!(p.object_at(*off), Some(InlineObject::Image { .. })).then(|| link.clone())
                });
                Draw::in_frame(*rect, *spin, output, |output| {
                    output.push(Draw::Image {
                        media: media.clone(),
                        rect: *rect,
                        crop: *crop,
                        fx: *fx,
                        alpha: alpha * fx.opacity(),
                        alt: String::new(),
                        decorative: false,
                        link,
                    });
                });
            }
            Placed::Shape { rect, kind, fill, stroke, stroke_width, effects, freeform, spin, extra, .. } => {
                let look = ShapeLook {
                    kind: *kind,
                    fill: fill.as_ref(),
                    stroke: *stroke,
                    stroke_width: *stroke_width,
                    effects: effects_in(*effects, spin.within(outer)),
                    freeform: freeform.as_deref(),
                    extra,
                };
                Draw::in_frame(*rect, *spin, output, |output| shape_draws(*rect, &look, self.opts, output));
            }
            Placed::Graphic { rect, graphic, spin, .. } => {
                let draw = graphic_draws(self.doc, graphic, *rect, alpha);
                spun(*spin, *rect, draw, output);
            }
            Placed::Cell { .. } | Placed::Object { .. } => {}
        }
    }
}

pub(crate) fn rule_width(border: &Border) -> f32 {
    let minimum = if matches!(border.style, BorderStyle::Thick) { 1.5 } else { 0.25 };
    border.metrics.width.max(minimum)
}

fn border_line(from: (f32, f32), to: (f32, f32), border: &Border, alpha: f32) -> Draw {
    if matches!(border.style, BorderStyle::DashDotStroked | BorderStyle::Wave) {
        let width = rule_width(border);
        let wave = border.style == BorderStyle::Wave;
        return Draw::Path {
            segs: if wave { crate::page_border::wave_path(from, to, width) } else { crate::page_border::striped_path(from, to, width) },
            fill: None,
            stroke: Some(border.color.unwrap_or(Rgb::BLACK)),
            stroke_width: width * if wave { 0.8 } else { 0.65 },
            dash: Vec::new(),
            cap: if wave { document::connector::LineCap::Round } else { Default::default() },
        };
    }
    stroke_line(from, to, border, crate::page_border::rule_stroke(border.style), alpha)
}

fn stroke_line(from: (f32, f32), to: (f32, f32), border: &Border, stroke: Stroke, alpha: f32) -> Draw {
    Draw::Line {
        x0: from.0,
        y0: from.1,
        x1: to.0,
        y1: to.1,
        width: rule_width(border),
        color: border.color.unwrap_or(Rgb::BLACK),
        stroke,
        alpha,
        text_bg: None,
    }
}

pub(super) fn char_box(border: &Border, start: f32, end: f32, top: f32, bottom: f32, alpha: f32, output: &mut Vec<Draw>) {
    let left = start - border.metrics.space;
    let right = end + border.metrics.space;
    let overlap = 0.5 * rule_width(border);
    for height in [top, bottom] {
        output.push(border_line((left - overlap, height), (right + overlap, height), border, alpha));
    }
    for side in [left, right] {
        output.push(border_line((side, top), (side, bottom), border, alpha));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use document::{Block, CharProps, Paragraph, PartKind, Path, Table};

    fn cell(table: &[u32], row: u32, column: u32, story: StoryRef, clip: bool, marker: f32) -> Placed {
        Placed::Cell {
            table: Path(table.to_vec()),
            row: row as usize,
            cell: column as usize,
            rect: Rect::new(marker, 0.0, 1.0, 1.0),
            clip,
            story,
            covered: false,
        }
    }

    #[test]
    fn clip_index_selects_the_first_containing_cell_in_the_correct_story() {
        let body = StoryRef::Body;
        let footer = StoryRef::part(7);
        let page = [
            cell(&[0], 0, 0, footer, true, 4.0),
            cell(&[0], 0, 1, body, false, 1.0),
            cell(&[2], 1, 0, body, true, 2.0),
            cell(&[2, 1, 0, 3], 0, 0, body, true, 3.0),
        ];
        let index = CellClips::new(page.iter());
        for (story, address, expected) in [
            (body, &[2, 1, 0, 0][..], Some(2.0)),
            (body, &[2, 1, 0, 3, 0, 0, 1][..], Some(2.0)),
            (body, &[0, 0, 1, 0][..], None),
            (body, &[2, 0, 0, 0][..], None),
            (footer, &[0, 0, 0, 2][..], Some(4.0)),
            (body, &[0, 0, 0, 2][..], None),
        ] {
            assert_eq!(index.lookup(story, address).map(|rect| rect.x), expected, "{story:?} {address:?}");
        }
    }

    #[test]
    fn clip_index_scales_with_the_number_of_lookups_and_cells() {
        let fixture = |count| (0..count as u32).map(|row| cell(&[0], row, 0, StoryRef::Body, true, row as f32)).collect::<Vec<_>>();
        crate::tests::linear::assert_linear_steps("exact-height cell clip lookup", 1000, fixture, |content| {
            let index = CellClips::new(content.iter());
            for row in 0..content.len() as u32 {
                assert_eq!(index.lookup(StoryRef::Body, &[0, row, 0, 0]).map(|rect| rect.x), Some(row as f32));
            }
        });
    }

    fn shape(preset: Option<&str>) -> InlineObject {
        let mut object = crate::tests::rect_shape(100.0, 30.0, Default::default());
        let InlineObject::Shape { story, extra, stroke_width, .. } = &mut object else { panic!("rectangle fixture must return a shape") };
        *story = Some(7);
        *stroke_width = 0.0;
        extra.warp = preset.and_then(TextWarp::new);
        object
    }

    fn paragraph(text: String, objects: Vec<InlineObject>) -> Paragraph {
        let len = text.len();
        let run = document::para::Run::new(len, CharProps::default());
        Paragraph { text, objects, runs: vec![run], ..Paragraph::new() }
    }

    fn one_para(para: Paragraph) -> Document {
        let mut doc = Document::new();
        doc.body = vec![Block::Text(para).into()];
        doc
    }

    fn placement(story: StoryRef, path: Path, offset: usize, story_id: Option<u32>) -> Placed {
        Placed::Object {
            rect: Rect::new(offset as f32, 2.0, 100.0, 30.0),
            spin: Spin::default(),
            story,
            path,
            off: offset,
            text_box: story_id,
            wrap: Default::default(),
            origin: Default::default(),
            group_boxes: vec![],
        }
    }

    fn body_placement(offset: usize, id: Option<u32>) -> Placed {
        placement(StoryRef::Body, Path::top(0), offset, id)
    }

    fn values(doc: &Document, items: &[Placed]) -> Vec<(u32, Rect, TextWarp)> {
        find_warps(doc, items).into_iter().map(|warp| (warp.story, warp.frame, warp.transform.clone())).collect()
    }

    #[test]
    fn warp_search_preserves_order_and_skips_unmatched_requests() {
        let objects = vec![
            InlineObject::BookmarkStart { name: "object anchor".into() },
            shape(None),
            shape(Some("textPlain")),
            shape(Some("textArchUp")),
            InlineObject::FieldEnd,
            shape(Some("textWave1")),
        ];
        let mut doc = one_para(paragraph(format!("é{}λ", OBJ.to_string().repeat(objects.len() + 1)), objects));
        let marker = |index| 2 + index * OBJ.len_utf8();
        let cases = [(5, Some(11)), (0, Some(8)), (1, Some(9)), (2, Some(10)), (3, Some(11)), (3, Some(12)), (5, None), (6, Some(13))];
        let mut placed: Vec<_> = cases.into_iter().map(|(index, id)| body_placement(marker(index), id)).collect();
        placed.extend([
            body_placement(3, Some(14)),
            body_placement(0, Some(14)),
            placement(StoryRef::Body, Path::top(1), 2, Some(14)),
            placement(StoryRef::part(7), Path::top(0), 2, Some(14)),
        ]);
        let expected = [(11, 5, "textWave1"), (11, 3, "textArchUp"), (12, 3, "textArchUp")]
            .map(|(id, index, name)| (id, Rect::new(marker(index) as f32, 2.0, 100.0, 30.0), TextWarp::new(name).unwrap()));
        assert_eq!(values(&doc, &placed), expected);
        doc.para_mut(StoryRef::Body, &Path::top(0)).unwrap().text.truncate(marker(4));
        assert_eq!(values(&doc, &placed), expected[1..]);
        assert!(find_warps(&doc, &[]).is_empty());
    }

    #[test]
    fn warp_search_keeps_each_model_story_and_paragraph_separate() {
        let presets = ["textArchUp", "textWave1", "textArchDown", "textSlantUp"];
        let [first, second, nested, header] = presets.map(|preset| paragraph(OBJ.to_string(), vec![shape(Some(preset))]));
        let mut doc = one_para(first);
        doc.body.push(Block::Text(second).into());
        let mut table = Table::new(1, 1, 100.0);
        table.rows[0].cells[0].blocks = vec![Block::Text(nested).into()];
        doc.body.push(Block::Grid(table).into());
        let header = doc.add_part(PartKind::Header, vec![Block::Text(header).into()]);
        let objects = [
            (StoryRef::Body, Path::top(0)),
            (StoryRef::Body, Path::top(1)),
            (StoryRef::Body, Path(vec![2, 0, 0, 0])),
            (StoryRef::part(header), Path::top(0)),
        ]
        .map(|(story, path)| placement(story, path, 0, Some(1)));
        let expected = presets.map(|preset| (1, Rect::new(0.0, 2.0, 100.0, 30.0), TextWarp::new(preset).unwrap()));
        assert_eq!(values(&doc, &objects), expected);
    }

    #[test]
    #[ignore = "performance regression; run explicitly"]
    fn discovering_plain_boxes_scales_with_the_requested_prefix() {
        let fixture = |count| {
            let mut cursor = 0;
            let mut objects = Vec::new();
            let placements = (0..count)
                .map(|number| {
                    objects.extend((0..16).map(|_| InlineObject::BookmarkEnd { name: "padding".into() }));
                    cursor += 16 * OBJ.len_utf8();
                    let placed = body_placement(cursor, Some(number));
                    objects.push(shape(None));
                    cursor += OBJ.len_utf8();
                    placed
                })
                .collect::<Vec<_>>();
            (one_para(paragraph(OBJ.to_string().repeat(objects.len()), objects)), placements)
        };
        let small = fixture(500);
        let large = fixture(4000);
        let check = |(doc, items): &(Document, Vec<Placed>)| assert!(std::hint::black_box(find_warps(doc, items)).is_empty());
        let (a, b, ratio) = crate::tests::cost_ratio(8, || check(&small), || check(&large));
        assert!(ratio < 24.0, "eight times the boxes: {a:.6}s -> {b:.6}s ({ratio:.2}x)");
    }

    #[test]
    #[ignore = "performance regression; run explicitly"]
    fn invalid_warp_offsets_do_not_extend_the_scan_to_the_unrelated_suffix() {
        let items = [0, usize::MAX, 1, OBJ.len_utf8()].map(|offset| body_placement(offset, Some(7)));
        let fixture = |suffix| one_para(paragraph(format!("{OBJ}{}", "x".repeat(suffix)), vec![shape(Some("textArchUp"))]));
        let short = fixture(0);
        let long = fixture(1_000_000);
        let expected = [(7, Rect::new(0.0, 2.0, 100.0, 30.0), TextWarp::new("textArchUp").unwrap())];
        for doc in [&short, &long] {
            assert_eq!(values(doc, &items), expected);
        }
        let sample = |doc| {
            for _ in 0..1000 {
                std::hint::black_box(find_warps(doc, &items));
            }
        };
        let (a, b, _) = crate::tests::cost_ratio(1, || sample(&short), || sample(&long));
        assert!(b <= a * 8.0 + 0.005, "million-byte suffix: {a:.6}s -> {b:.6}s");
    }
}
