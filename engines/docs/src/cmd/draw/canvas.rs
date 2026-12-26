use std::sync::Arc;

use crate::{CmdError, CmdResult, Session, p};
use serde_json::{Value, json};
use skaf_docs_geom::{Point, Rect, Spin};
use skaf_docs_layout::{DocLayout, Placed};
use skaf_docs_model::{
    CharProps, InlineObject, Pos, Rgb, StoryRef,
    freeform::{Freeform, InkTool, MAX_INK_PER_PAGE, MAX_POINTS},
    para::{Anchor, Float, OBJ, ShapeKind, Wrap},
};

use super::{
    page_objects::PageObjects,
    shapes,
    tools::{MAX_WIDTH, requested_tool, updated_style},
};
use crate::cmd::{objects, pos_json};

pub(super) const MARKER: usize = OBJ.len_utf8();
const ERASE_TOLERANCE: f32 = 3.0;

#[derive(Clone, Debug)]
pub struct PlacedInk {
    pub pos: Pos,
    pub rect: Rect,
    pub spin: Spin,
    pub freeform: Arc<Freeform>,
    pub color: Option<Rgb>,
    pub width: f32,
}

impl PlacedInk {
    pub fn paths(&self) -> Vec<Vec<[f32; 2]>> {
        let rect = self.rect;
        let mut paths = self.freeform.placed(rect.x, rect.y, rect.w, rect.h);
        if !self.spin.is_identity() {
            let (x, y) = center(rect);
            for (points, _) in &mut paths {
                for [px, py] in points {
                    [*px, *py] = self.spin.apply(x, y, *px, *py).into();
                }
            }
        }
        paths.into_iter().map(|(points, _)| points).collect()
    }
}

pub(super) fn center(rect: Rect) -> (f32, f32) {
    (rect.x + rect.w / 2.0, rect.y + rect.h / 2.0)
}

pub(super) struct Drawing<'a> {
    pub pos: Pos,
    pub rect: Rect,
    pub spin: Spin,
    pub object: &'a InlineObject,
}

pub(super) fn drawings<'a, 'b>(
    editor: &'a Session,
    layout: &'b DocLayout,
    page: usize,
) -> impl DoubleEndedIterator<Item = Drawing<'a>> + use<'a, 'b> {
    let mut document = PageObjects::for_document(&editor.doc);
    layout.pages.get(page).map_or(&[][..], |sheet| sheet.items.as_slice()).iter().filter_map(move |item| {
        let Placed::Object { story, path, off, rect, spin, .. } = item else { return None };
        let object = document.get(*story, path, *off)?;
        let pos = Pos::new(*story, path.clone(), *off);
        Some(Drawing { pos, rect: *rect, spin: *spin, object })
    })
}

impl Drawing<'_> {
    fn stroke(self) -> Option<PlacedInk> {
        let InlineObject::Shape { freeform: Some(freeform), stroke_width, stroke, .. } = self.object else { return None };
        freeform.is_ink().then(|| PlacedInk {
            pos: self.pos,
            rect: self.rect,
            spin: self.spin,
            freeform: Arc::clone(freeform),
            color: *stroke,
            width: *stroke_width,
        })
    }

    fn near(&self, [x, y]: [f32; 2]) -> bool {
        let InlineObject::Shape { freeform: Some(freeform), stroke_width, .. } = self.object else { return false };
        if !freeform.is_ink() {
            return false;
        }
        let (cx, cy) = center(self.rect);
        let (x, y) = self.spin.unapply(cx, cy, x, y);
        let width = if stroke_width.is_finite() { stroke_width.clamp(0.0, MAX_WIDTH) } else { 1.0 };
        let Rect { x: left, y: top, w, h, .. } = self.rect;
        freeform.distance(left, top, w, h, x, y).is_some_and(|distance| distance <= width / 2.0 + ERASE_TOLERANCE)
    }
}

pub fn ink_on(editor: &Session, layout: &DocLayout, page: usize) -> Vec<PlacedInk> {
    drawings(editor, layout, page).filter_map(Drawing::stroke).collect()
}

fn hit(editor: &Session, layout: &DocLayout, page: usize, x: f32, y: f32) -> Option<Pos> {
    if editor.view.hide_ink || !x.is_finite() || !y.is_finite() {
        return None;
    }
    drawings(editor, layout, page).rev().find_map(|drawn| drawn.near([x, y]).then_some(drawn.pos))
}

pub fn ink_at(editor: &mut Session, page: usize, x: f32, y: f32) -> Option<Pos> {
    if editor.view.hide_ink || !x.is_finite() || !y.is_finite() {
        return None;
    }
    let layout = editor.layout();
    hit(editor, &layout, page, x, y)
}

pub(super) fn page(editor: &mut Session, request: &Value) -> Result<(usize, Arc<DocLayout>), CmdError> {
    let number = p::u64(request, "page").ok_or_else(|| CmdError::Params("Supply a zero-based `page` number.".into()))?;
    let layout = editor.layout();
    let index =
        usize::try_from(number).ok().filter(|&value| value < layout.pages.len()).ok_or_else(|| CmdError::Params(format!("no page {number}")))?;
    Ok((index, layout))
}

pub(super) fn points(input: &Value, width: f32, height: f32) -> Result<Vec<[f32; 2]>, CmdError> {
    let positions =
        input.get("points").and_then(Value::as_array).ok_or_else(|| CmdError::Params("Supply coordinate pairs [[x, y], …] in `points`.".into()))?;
    let (w, h) = (width.max(1.0), height.clamp(1.0, 1e5));
    Ok(positions
        .iter()
        .take(MAX_POINTS)
        .filter_map(|position| {
            let data = position.as_array()?;
            let x = data.first()?.as_f64()? as f32;
            let y = data.get(1)?.as_f64()? as f32;
            (x.is_finite() && y.is_finite()).then(|| [x.clamp(0.0, w), y.clamp(0.0, h)])
        })
        .collect())
}

pub(super) fn stroke(editor: &mut Session, request: &Value) -> CmdResult {
    let (page, layout) = page(editor, request)?;
    let active = editor.view.draw.mode.pen().unwrap_or(InkTool::Pen);
    let chosen = requested_tool(request, "tool", active)?;
    let style = updated_style(request, editor.view.draw.settings(chosen))?;
    let sheet = &layout.pages[page];
    let mut points = points(request, sheet.w, sheet.h)?;
    let Some(&first) = points.first() else { return Err(CmdError::Params("Supply a valid coordinate in `points`.".into())) };
    let already = drawings(editor, &layout, page).filter(|item| item.object.ink().is_some()).take(MAX_INK_PER_PAGE).count();
    if already == MAX_INK_PER_PAGE {
        return Err(CmdError::Failed(format!("Page {page} reached its limit of {MAX_INK_PER_PAGE} ink strokes.")));
    }

    let (lo, hi) = points.iter().fold((first, first), |(lo, hi), &[x, y]| ([lo[0].min(x), lo[1].min(y)], [hi[0].max(x), hi[1].max(y)]));
    let [left, top] = lo.map(|value| value - style.width() / 2.0);
    let (width, height) = ((hi[0] - lo[0] + style.width()).max(1.0), (hi[1] - lo[1] + style.width()).max(1.0));
    for point in &mut points {
        point[0] -= left;
        point[1] -= top;
    }
    let mut order = 0;
    editor.doc.visit_paragraphs(StoryRef::Body, |_, paragraph| {
        for ink in paragraph.objects.iter().filter_map(InlineObject::ink) {
            order = order.max(ink.order.unwrap_or(0));
        }
    });
    let mut geometry = Freeform::ink(chosen, width, height, points);
    geometry.order = Some(order.saturating_add(1));
    let highlight = chosen == InkTool::Highlighter;
    let wrap = if highlight { Wrap::BehindText } else { Wrap::InFrontOfText };
    let object = InlineObject::Shape {
        kind: ShapeKind::Freeform,
        w: width,
        h: height,
        fill: None,
        stroke: Some(style.color),
        stroke_width: style.width(),
        float: Float { wrap, ..Float::default() },
        story: None,
        freeform: Some(Arc::new(geometry)),
        effects: Default::default(),
        extra: Default::default(),
    };
    let rect = Rect::new(left, top, width, height);
    let mut placed_at = place(editor, &layout, page, first, rect, object)?;
    let mut bounds = rect;
    let mut converted = None;
    if editor.view.draw.ink_to_shape && !highlight {
        if let Some(joined) = shapes::join_latest(editor, page, &placed_at)? {
            editor.touch();
            bounds = editor.layout().object(&joined, page).map_or(rect, |entry| entry.rect);
            placed_at = joined;
            converted = Some("arrow");
        } else {
            converted = shapes::one(editor, &placed_at)?;
        }
    }
    Ok(json!({"pos":pos_json(&placed_at),"page":page,"rect":[bounds.x,bounds.y,bounds.w,bounds.h],"shape":converted}))
}

fn place(editor: &mut Session, layout: &DocLayout, page: usize, [x, y]: [f32; 2], rect: Rect, object: InlineObject) -> Result<Pos, CmdError> {
    let body = StoryRef::Body;
    let paragraph = objects::anchor_paragraph(&editor.doc, layout, page, (x, y), body);
    let anchored = paragraph.is_some();
    let position = paragraph
        .map(|path| Pos::new(body, path, 0))
        .or_else(|| objects::nearest_line(layout, page, y, body))
        .ok_or_else(|| CmdError::Params("Choose a page with text that can anchor this item.".into()))?;
    editor.doc.insert_object(&position, object, &CharProps::default())?;
    for stop in [&mut editor.sel.drag.start, &mut editor.sel.drag.end] {
        if stop.story == body && stop.path == position.path && stop.off > position.off {
            stop.off += MARKER;
        }
    }
    let origin = if anchored {
        editor.touch();
        editor
            .layout()
            .object(&position, page)
            .map(|entry| entry.origin)
            .ok_or_else(|| CmdError::Failed("The stroke has no position in the current layout.".into()))?
    } else {
        Point::new(0., 0.)
    };
    let para = editor.doc.para_mut(body, &position.path)?;
    if let Some(InlineObject::Shape { float, .. }) = para.object_at_mut(position.off) {
        let (h, v) = if anchored { (Anchor::Column, Anchor::Paragraph) } else { (Anchor::Page, Anchor::Page) };
        float.h_rel = h;
        float.v_rel = v;
        float.x = rect.x - origin.x;
        float.y = rect.y - origin.y;
    }
    para.touch();
    if anchored && let Some(new_y) = objects::shifted_float_offset(editor, &position, page, rect.y, origin.y) {
        objects::edit_obj(editor, &position, |object| {
            if let Some(float) = object.float_mut() {
                float.y = new_y;
            }
        })?;
    }
    Ok(position)
}

pub(super) fn erase(editor: &mut Session, request: &Value) -> CmdResult {
    let (page, layout) = page(editor, request)?;
    let cursor = hit(editor, &layout, page, p::req_f32(request, "x")?, p::req_f32(request, "y")?)
        .ok_or_else(|| CmdError::Failed("Choose a position containing an ink stroke.".into()))?;
    remove_object(editor, &cursor)?;
    Ok(json!({"erased":pos_json(&cursor)}))
}

pub(super) fn remove_object(editor: &mut Session, marker: &Pos) -> Result<(), CmdError> {
    let after = Pos { off: marker.off.saturating_add(MARKER), ..marker.clone() };
    editor.doc.delete_range(marker, &after)?;
    for stop in [&mut editor.sel.drag.start, &mut editor.sel.drag.end] {
        if stop.story == marker.story && stop.path == marker.path && stop.off > marker.off {
            stop.off -= (stop.off - marker.off).min(MARKER);
        }
    }
    Ok(())
}

pub fn strokes_in_drawing_order(editor: &mut Session) -> Vec<(usize, PlacedInk)> {
    if editor.view.hide_ink {
        return Vec::new();
    }
    let layout = editor.layout();
    let mut strokes: Vec<_> = (0..layout.pages.len())
        .flat_map(|page| drawings(editor, &layout, page).filter_map(move |entry| entry.stroke().map(|ink| (page, ink))))
        .collect();
    strokes.sort_by_key(|(_, ink)| ink.freeform.order.unwrap_or_default());
    strokes
}

pub(super) fn replay(editor: &mut Session, request: &Value) -> CmdResult {
    let start = p::bool(request, "value").unwrap_or(!editor.view.draw.replay);
    let plan = if start {
        let strokes = strokes_in_drawing_order(editor);
        if strokes.is_empty() {
            return Err(CmdError::Failed("Draw an ink stroke before starting replay.".into()));
        }
        strokes
            .into_iter()
            .map(|(page, ink)| {
                json!({
                    "page":page,"pos":pos_json(&ink.pos),"order":ink.freeform.order,
                    "tool":ink.freeform.ink.map(InkTool::name),
                    "points":ink.freeform.paths.iter().map(|path| path.pts.len()).sum::<usize>(),
                })
            })
            .collect()
    } else {
        Vec::<Value>::new()
    };
    editor.view.draw.replay = start;
    Ok(json!({"replaying":start,"strokes":plan}))
}
