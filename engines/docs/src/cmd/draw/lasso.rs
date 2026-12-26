use std::collections::{BTreeMap, HashSet};

use serde_json::{Value, json};
use skaf_docs_geom::{Rect, Spin};
use skaf_docs_layout::DocLayout;
use skaf_docs_model::{
    InlineObject, Pos,
    freeform::{Freeform, MAX_PATHS, MAX_POINTS},
    para::OBJ,
};

use crate::cmd::pos_json;
use crate::{CmdError, CmdResult, Session, p};

use super::{
    DrawMode,
    canvas::{center, drawings, page, points, remove_object},
    tools::{read_color, response},
};

const LOOP_LIMIT: usize = 512;
const STROKE_SAMPLES: usize = 64;
const MAX_DELTA: f32 = 10_000.;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct LassoSelection<Positions = Vec<Pos>> {
    pub page: usize,
    pub items: Positions,
    document_revision: Option<std::num::Wrapping<u64>>,
}

impl<Positions: AsRef<[Pos]>> LassoSelection<Positions> {
    fn active(&self, revision: u64) -> bool {
        self.document_revision == Some(std::num::Wrapping(revision)) && !self.items.as_ref().is_empty()
    }

    fn borrowed(&self) -> LassoSelection<&[Pos]> {
        LassoSelection { page: self.page, items: self.items.as_ref(), document_revision: self.document_revision }
    }

    fn bounds(&self, layout: &DocLayout) -> Option<(usize, Rect)> {
        let mut visible = self.items.as_ref().iter().filter_map(|pos| layout.object(pos, self.page).map(|drawn| drawn.rect));
        let first = visible.next()?;
        Some((self.page, visible.fold(first, |extent, rect| extent.union(&rect))))
    }
}

pub fn lasso_selection(editor: &Session) -> Option<&LassoSelection> {
    editor.view.draw.lasso.as_ref().filter(|current| current.active(editor.rev()))
}

pub(super) fn remember(editor: &mut Session, mut selection: LassoSelection) {
    selection.document_revision = Some(std::num::Wrapping(editor.rev()) + std::num::Wrapping(1));
    editor.view.draw.lasso = Some(selection);
}

pub(crate) fn rekey_lasso(editor: &mut Session, touched: u64, restored: u64) {
    if let Some(selection) = &mut editor.view.draw.lasso
        && selection.document_revision.is_some_and(|revision| [touched, touched.wrapping_add(1)].contains(&revision.0))
    {
        selection.document_revision = Some(std::num::Wrapping(restored));
    }
}

pub(super) fn required(editor: &Session) -> Result<LassoSelection, CmdError> {
    lasso_selection(editor).cloned().ok_or_else(|| CmdError::Failed("Use the lasso to select ink first.".into()))
}

pub fn lasso_bounds(editor: &Session, layout: &DocLayout) -> Option<(usize, Rect)> {
    lasso_selection(editor)?.borrowed().bounds(layout)
}

struct Polygon {
    boundary: Vec<[f32; 2]>,
    min: [f32; 2],
    max: [f32; 2],
}

impl Polygon {
    fn new(boundary: Vec<[f32; 2]>) -> Option<Self> {
        let stride = boundary.len().div_ceil(LOOP_LIMIT).max(1);
        let boundary: Vec<_> = boundary.into_iter().step_by(stride).collect();
        if boundary.len() < 3 {
            return None;
        }
        let mut min = boundary[0];
        let mut max = min;
        for point in &boundary[1..] {
            for axis in 0..2 {
                min[axis] = min[axis].min(point[axis]);
                max[axis] = max[axis].max(point[axis]);
            }
        }
        Some(Self { boundary, min, max })
    }

    fn includes(&self, [x, y]: [f32; 2]) -> bool {
        if x < self.min[0] || y < self.min[1] || x > self.max[0] || y > self.max[1] {
            return false;
        }
        let Some(&closing) = self.boundary.last() else { return false };
        let mut previous = closing;
        let mut parity = false;
        for &[ex, ey] in &self.boundary {
            let [px, py] = previous;
            if (ey > y) != (py > y) && x < ex + (px - ex) * (y - ey) / (py - ey) {
                parity = !parity;
            }
            previous = [ex, ey];
        }
        parity
    }

    fn includes_ink(&self, ink: &Freeform, rect: Rect, spin: Spin) -> bool {
        let available = ink.paths.iter().take(MAX_PATHS);
        let total: usize = available.clone().map(|path| path.pts.len().min(MAX_POINTS)).sum();
        if total == 0 {
            return false;
        }
        let stride = total.div_ceil(STROKE_SAMPLES);
        let scale = |target, original| {
            if original > 0.0 {
                let ratio: f32 = target / original;
                if ratio.is_finite() {
                    return ratio;
                }
            }
            1.0
        };
        let (sx, sy) = (scale(rect.w, ink.w), scale(rect.h, ink.h));
        let (cx, cy) = center(rect);
        let (mut seen, mut sampled, mut inside) = (0, 0, 0);
        for path in available {
            let length = path.pts.len().min(MAX_POINTS);
            let mut index = seen;
            while index < length {
                let [x, y] = path.pts[index];
                let point = spin.apply(cx, cy, rect.x + x * sx, rect.y + y * sy);
                sampled += 1;
                inside += usize::from(self.includes(point.into()));
                index += stride;
            }
            seen = index - length;
        }
        inside * 10 >= sampled * 6
    }
}

pub(super) fn select(editor: &mut Session, request: &Value) -> CmdResult {
    if p::bool(request, "clear") == Some(true) {
        editor.view.draw.lasso = None;
        return Ok(json!({"selected":[],"count":0}));
    }
    if request.get("points").is_none() {
        editor.view.draw.mode = DrawMode::Lasso;
        return response(editor);
    }
    let (page, layout) = page(editor, request)?;
    let sheet = &layout.pages[page];
    let loop_points = points(request, sheet.w, sheet.h)?;
    let polygon = Polygon::new(loop_points).ok_or_else(|| CmdError::Params("Draw a lasso with at least three points.".into()))?;
    let mut recognized = HashSet::new();
    let items: Vec<_> = drawings(editor, &layout, page)
        .filter_map(|item| {
            let included = if let Some(ink) = item.object.ink() {
                !editor.view.hide_ink && polygon.includes_ink(ink, item.rect, item.spin)
            } else {
                let (x, y) = center(item.rect);
                item.object.frame().is_some() && polygon.includes([x, y])
            };
            (included && recognized.insert(item.pos.clone())).then_some(item.pos)
        })
        .collect();
    let selected: Vec<_> = items.iter().map(pos_json).collect();
    editor.view.draw.lasso = (!items.is_empty()).then(|| LassoSelection { page, items, document_revision: Some(std::num::Wrapping(editor.rev())) });
    Ok(json!({"page":page,"count":selected.len(),"selected":selected}))
}

fn mutate(editor: &mut Session, selection: &LassoSelection, mut edit: impl FnMut(&mut InlineObject) -> bool) -> Result<usize, CmdError> {
    let mut paragraphs = BTreeMap::<_, Vec<usize>>::new();
    for mark in &selection.items {
        paragraphs.entry((mark.story, &mark.path)).or_default().push(mark.off);
    }
    let mut total = 0;
    for ((story, path), mut offsets) in paragraphs {
        offsets.sort_unstable();
        let paragraph = editor.doc.para_mut(story, path)?;
        let mut selected = offsets.into_iter().peekable();
        let mut changed = 0;
        for ((offset, _), object) in paragraph.text.match_indices(OBJ).zip(&mut paragraph.objects) {
            while selected.peek().is_some_and(|&target| target < offset) {
                selected.next();
            }
            let Some(&target) = selected.peek() else { break };
            if target == offset {
                changed += usize::from(edit(object));
                selected.next();
            }
        }
        if changed > 0 {
            paragraph.touch();
            total += changed;
        }
    }
    Ok(total)
}

pub(super) fn move_items(editor: &mut Session, request: &Value) -> CmdResult {
    let selection = required(editor)?;
    let distance = |key| p::req_f32(request, key).map(|delta| if delta.is_finite() { delta.clamp(-MAX_DELTA, MAX_DELTA) } else { 0.0 });
    let (dx, dy) = (distance("dx")?, distance("dy")?);
    let moved = mutate(editor, &selection, |object| {
        if !object.is_floating() {
            return false;
        }
        let Some(float) = object.float_mut() else { return false };
        if float.h_align.is_none() {
            float.x += dx
        }
        if float.v_align.is_none() {
            float.y += dy
        }
        true
    })?;
    if moved == 0 {
        return Err(CmdError::Failed("The selection has no movable items.".into()));
    }
    remember(editor, selection);
    Ok(json!({"moved":moved}))
}

pub(super) fn color(editor: &mut Session, request: &Value) -> CmdResult {
    let selection = required(editor)?;
    let color = read_color(p::req_str(request, "color")?)?;
    let recolored = mutate(editor, &selection, |object| {
        let InlineObject::Shape { stroke, .. } = object else { return false };
        *stroke = Some(color);
        true
    })?;
    if recolored == 0 {
        return Err(CmdError::Failed("Select an item with an outline before changing its colour.".into()));
    }
    remember(editor, selection);
    Ok(json!({"recolored":recolored,"color":color.hex()}))
}

pub(super) fn delete(editor: &mut Session, _: &Value) -> CmdResult {
    let mut selection = required(editor)?;
    selection.items.sort_unstable();
    selection.items.dedup();
    let mut count = 0;
    for pos in selection.items.into_iter().rev() {
        if editor.doc.para_at(&pos).and_then(|paragraph| paragraph.object_at(pos.off)).is_some() {
            remove_object(editor, &pos)?;
            count += 1;
        }
    }
    editor.view.draw.lasso = None;
    if count == 0 {
        return Err(CmdError::Failed("Select an item before deleting it.".into()));
    }
    Ok(json!({"deleted":count}))
}
