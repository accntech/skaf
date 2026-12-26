//! Drawing items emitted for the visible anchors of a paragraph fragment.
use skaf_docs_model::{PartKind, Pos, para::ShapeKind};

use super::anchors::{AnchoredFloat, LateFloats};
use super::{Arc, CharProps, Ctx, Float, HashMap, InlineObject, PageFrame, Paragraph, Rect, Wrap, drawn_size, float_rect, left_out_objects, para};
use crate::{ParaLayout, Path, Placed, Point, Spin, StoryRef, display, textbox};

#[derive(Clone, Copy)]
pub(crate) struct ObjFrame<'a> {
    pub(crate) page: Option<PageFrame<'a>>,
    pub(crate) col: (f32, f32),
    pub(crate) para_y: f32,
    anchors: AnchorSource<'a>,
}

#[derive(Clone, Copy)]
enum AnchorSource<'a> {
    Inline,
    Paginated(&'a LateFloats),
    Box { font: Option<&'a CharProps>, positions: &'a HashMap<usize, Rect> },
}

impl<'a> ObjFrame<'a> {
    pub(crate) fn new(page: Option<PageFrame<'a>>, col: (f32, f32), para_y: f32) -> Self {
        Self { page, col, para_y, anchors: AnchorSource::Inline }
    }

    pub(crate) fn with_breaks(mut self, placements: &'a LateFloats) -> Self {
        self.anchors = AnchorSource::Paginated(placements);
        self
    }

    pub(crate) fn in_box(mut self, font: Option<&'a CharProps>, positions: &'a HashMap<usize, Rect>) -> Self {
        self.anchors = AnchorSource::Box { font, positions };
        self
    }

    fn deferred(&self) -> Option<&'a LateFloats> {
        match self.anchors {
            AnchorSource::Paginated(info) => Some(info),
            _ => None,
        }
    }
}

/// Resolve a page fragment once for all its inline and floating objects.
/// Floating anchors may be deferred from outside the visible line range.
#[derive(Clone, Copy)]
pub(crate) struct PaintSlice<'a> {
    layout: &'a ParaLayout,
    start: usize,
    end: usize,
    first_top: Option<f32>,
    origin: (f32, f32),
}
impl<'a> PaintSlice<'a> {
    pub(crate) fn new(layout: &'a ParaLayout, (start, end): (usize, usize), origin: (f32, f32)) -> Self {
        let first_top = layout.lines.get(start).map(|line| line.top);
        Self { layout, start, end: end.min(layout.lines.len()), first_top, origin }
    }
    fn inline_origin(&self, row: usize, line: &para::Line, cluster: usize) -> Option<(f32, f32)> {
        if !(self.start..self.end).contains(&row) {
            return None;
        }
        let (x, y) = self.origin;
        Some((x + line.cl_left(cluster).unwrap_or_default(), y + (line.baseline - self.first_top?)))
    }
}

pub(crate) struct ObjectPlacement<'a> {
    pub fragment: PaintSlice<'a>,
    pub at: &'a ObjFrame<'a>,
    pub floats: &'a HashMap<usize, AnchoredFloat>,
    pub p: &'a Paragraph,
    pub path: &'a [u32],
    pub story: StoryRef,
    pub depth: usize,
}

struct ObjectPaint {
    items: Vec<Placed>,
    under: usize,
}

impl ObjectPaint {
    fn add_to(self, rear: &mut Vec<Placed>, face: &mut Vec<Placed>) {
        let mut items = self.items.into_iter();
        rear.extend(items.by_ref().take(self.under));
        face.extend(items);
    }
}

#[derive(Clone, Copy)]
struct Position {
    rect: Rect,
    anchor_y: f32,
    pinned: bool,
}

impl ObjectPlacement<'_> {
    fn position(
        &self,
        ctx: &mut Ctx,
        index: (usize, usize),
        line: &para::Line,
        cluster: &para::Cluster,
        object: &InlineObject,
        frame: (f32, f32, &Float),
    ) -> Option<Position> {
        let (row, cluster_index) = index;
        let (width, height, placement) = frame;
        let at = self.at;

        if placement.wrap == Wrap::Inline {
            let (x, y) = self.fragment.inline_origin(row, line, cluster_index)?;
            let modern = ctx.doc.settings.effective_compat_mode() >= skaf_docs_model::COMPAT_MODE_CURRENT;
            let room = self.fragment.layout.rule_room(line, cluster_index);
            let rect = display::inline_rect(Some(object), x, y, cluster.adv, (cluster.obj_h, cluster.obj_d), room, modern);
            return Some(Position { rect, anchor_y: at.para_y, pinned: false });
        }

        let para::ClKind::Object(index) = cluster.kind else { return None };
        let late = at.deferred().and_then(|late| late.here(index));
        if at.deferred().is_some_and(|late| late.placed.contains_key(&index)) {
            late?;
        } else if self.fragment.start != 0 {
            return None;
        }
        if let AnchorSource::Box { positions, .. } = at.anchors
            && let Some(&rect) = positions.get(&index)
        {
            return Some(Position { rect, anchor_y: at.para_y, pinned: true });
        }
        let (rect, anchor_y) = if let Some(late) = late {
            (late.rect, late.top)
        } else if let Some(known) = self.floats.get(&index) {
            (known.rect, known.pushed_origin.unwrap_or(at.para_y))
        } else {
            let (w, h) = drawn_size(ctx, at.page.as_ref(), object, width, height, placement);
            (float_rect(at.page, at.col, at.para_y, w, h, placement), at.para_y)
        };
        Some(Position { rect, anchor_y, pinned: false })
    }
}

pub(crate) fn place_objects(ctx: &mut Ctx, request: &ObjectPlacement) -> (Vec<Placed>, Vec<Placed>) {
    let (mut rear, mut face) = (Vec::new(), Vec::new());
    let PaintSlice { start, end, layout, first_top, .. } = request.fragment;
    if request.p.objects.is_empty() || first_top.is_none() {
        return (rear, face);
    }
    let font = match request.at.anchors {
        AnchorSource::Box { font, .. } => font,
        _ => None,
    };
    let ignored = left_out_objects(ctx.doc, request.p, font, ctx.opts.show_hidden, ctx.hide_deleted);
    let own = if start == 0 { 0..layout.lines.len() } else { start..end };
    let mut external = Vec::new();
    if start != 0
        && let Some(late) = request.at.deferred()
    {
        external.extend(late.lines_here().filter(|index| !own.contains(index)));
        external.sort_unstable();
        external.dedup();
    }
    let split = external.partition_point(|&index| index < start);
    let rows = external.iter().take(split).copied().chain(own).chain(external.iter().skip(split).copied());
    let mut order = Vec::new();
    let mut topmost = 0;
    let mut needs_sort = false;
    for row in rows {
        crate::work::steps(1);
        let Some(line) = layout.lines.get(row) else { continue };
        let clusters = layout.clusters.get(line.c0..line.c1).unwrap_or_default();
        for (offset, cluster) in clusters.iter().enumerate() {
            let para::ClKind::Object(index) = cluster.kind else { continue };
            let Some(object) = request.p.objects.get(index).filter(|_| !ignored(index)) else { continue };
            let Some(frame) = object.frame() else { continue };
            let Some(position) = request.position(ctx, (row, line.c0 + offset), line, cluster, object, frame) else { continue };
            let placement = frame.2;
            let source = Pos::new(request.story, Path(request.path.to_vec()), cluster.start);
            let painted = paint_object(ctx, object, placement, position, source, (request.at.col.0, request.depth));
            if position.pinned {
                if let Some(pin) = ctx.pin.as_mut()
                    && pin.seen.insert((request.path.to_vec(), cluster.start))
                {
                    painted.add_to(&mut pin.behind, &mut pin.front);
                }
                continue;
            }
            let z = if placement.wrap != Wrap::Inline && placement.z != 0 { placement.z } else { topmost };
            needs_sort |= z < topmost;
            topmost = topmost.max(z);
            order.push((z, painted));
        }
    }
    if needs_sort {
        order.sort_by_key(|item| item.0);
    }
    for (_, object) in order {
        object.add_to(&mut rear, &mut face);
    }
    (rear, face)
}

fn paint_object(
    ctx: &mut Ctx,
    object: &InlineObject,
    placement: &Float,
    position: Position,
    source: Pos,
    (anchor_x, depth): (f32, usize),
) -> ObjectPaint {
    let rect = position.rect;
    let spin = placement.spin();
    let mut items = Vec::new();
    if placement.wrap != Wrap::Inline {
        draw(&mut items, object, rect, spin, &source);
    }

    let part = match object {
        InlineObject::Shape { story: Some(id), .. } if text_box(ctx, *id) => Some(*id),
        _ => None,
    };
    let target = part.map(|id| textbox::shown_story(ctx, id));
    let group = matches!(object, InlineObject::Group { .. });
    let mut boxes = Vec::new();
    if group {
        let mid = center(rect);
        boxes.extend(visible_members(object, rect).filter_map(|(rect, object)| {
            let id = object.text_box().filter(|&id| text_box(ctx, id))?;
            Some((id, carried(rect, spin, mid)))
        }));
    }
    let group_boxes = boxes
        .iter()
        .map(|&(id, member)| {
            let local = Rect::new(member.x - rect.x, member.y - rect.y, member.w, member.h);
            (local, textbox::shown_story(ctx, id))
        })
        .collect();
    let hit = Placed::Object {
        rect,
        spin,
        story: source.story,
        path: source.paragraph.path,
        off: source.off,
        text_box: target,
        wrap: placement.wrap,
        origin: Point::new(anchor_x, position.anchor_y),
        group_boxes,
    };

    let behind = placement.wrap == Wrap::BehindText;
    let after = if behind {
        Some(hit)
    } else {
        items.push(hit);
        None
    };
    for (id, area) in boxes.into_iter().chain(part.map(|id| (id, rect))) {
        items.extend(textbox::box_items(ctx, id, area, depth));
    }

    let under = if let Some(hit) = after {
        let under = items.len();
        items.push(hit);
        under
    } else {
        0
    };
    ObjectPaint { items, under }
}

fn text_box(ctx: &Ctx, id: u32) -> bool {
    ctx.doc.parts.get(&id).is_some_and(|part| part.kind == PartKind::TextBox)
}

fn draw(output: &mut Vec<Placed>, object: &InlineObject, rect: Rect, spin: Spin, source: &Pos) {
    if !matches!(object, InlineObject::Group { .. }) {
        if let Some(item) = drawing(object, rect, spin, source) {
            output.push(item);
        }
        return;
    }

    if let Some(canvas) = object.canvas_style() {
        output.push(Placed::Shape {
            rect,
            kind: ShapeKind::Rectangle,
            fill: canvas.fill.clone(),
            stroke: canvas.stroke,
            stroke_width: canvas.stroke_width,
            effects: Default::default(),
            freeform: None,
            spin,
            extra: Default::default(),
            object: Some(source.clone()),
            alt: String::new(),
        });
        let inside = visible_members(object, rect)
            .filter_map(|(rect, member)| {
                let own = member.frame().map(|(_, _, position)| position.spin())?;
                drawing(member, rect, own, source)
            })
            .collect();
        output.push(Placed::Clip { rect, spin, items: inside });
    } else {
        let center = center(rect);
        output.extend(visible_members(object, rect).filter_map(|(rect, member)| {
            let own = member.frame().map(|(_, _, position)| position.spin())?;
            drawing(member, carried(rect, spin, center), own.within(spin), source)
        }));
    }
}

fn drawing(object: &InlineObject, rect: Rect, spin: Spin, source: &Pos) -> Option<Placed> {
    let item = match object {
        InlineObject::Shape { kind, fill, stroke, stroke_width, freeform, extra, effects, .. } => Placed::Shape {
            rect,
            kind: *kind,
            fill: fill.clone(),
            stroke: *stroke,
            stroke_width: *stroke_width,
            freeform: freeform.clone(),
            effects: *effects,
            spin,
            extra: Box::new(extra.clone()),
            object: Some(source.clone()),
            alt: shape_figure_alt(object).unwrap_or_default().to_owned(),
        },
        InlineObject::Graphic { graphic, .. } => {
            Placed::Graphic { rect, graphic: Arc::clone(graphic), story: source.story, path: source.path.clone(), off: source.off, spin }
        }
        InlineObject::Image { media, crop, fx, .. } => {
            Placed::Image { rect, media: media.clone(), crop: *crop, story: source.story, path: source.path.clone(), off: source.off, spin, fx: *fx }
        }
        _ => return None,
    };
    Some(item)
}

fn visible_members(object: &InlineObject, rect: Rect) -> impl Iterator<Item = (Rect, &InlineObject)> {
    object.group_rects(rect.x, rect.y, rect.w, rect.h).into_iter().filter_map(|([x, y, w, h], member)| {
        let (_, _, position) = member.frame()?;
        (!position.hidden).then_some((Rect::new(x, y, w, h), member))
    })
}

fn center(rect: Rect) -> Point {
    Point::new(rect.x + rect.w / 2.0, rect.y + rect.h / 2.0)
}

pub(crate) fn carried(rect: Rect, spin: Spin, pivot: Point) -> Rect {
    let mid = center(rect);
    let (x, y) = spin.apply(pivot.x, pivot.y, mid.x, mid.y);
    Rect { x: rect.x + x - mid.x, y: rect.y + y - mid.y, ..rect }
}

pub fn shape_figure_alt(object: &InlineObject) -> Option<&str> {
    let InlineObject::Shape { story: None, float, .. } = object else { return None };
    let description = &float.alt.text;
    (!float.alt.decorative && !description.trim().is_empty()).then_some(description.as_str())
}
