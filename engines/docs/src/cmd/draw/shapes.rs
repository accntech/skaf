use std::{collections::HashSet, sync::Arc};

use serde_json::{Value, json};
use skaf_docs_geom::Rect;
use skaf_docs_layout::DocLayout;
use skaf_docs_model::{
    InlineObject, Pos,
    freeform::{FreePath, Freeform, InkTool},
    para::ShapeKind,
};

use crate::cmd::{
    ink_shape::{ArrowParts, InkShape, arrow_parts, pair_parts, recognise},
    pos_json,
};
use crate::{CmdError, CmdResult, Session, p};

use super::{
    canvas::{MARKER, drawings, remove_object},
    lasso::{lasso_selection, remember, required},
};

pub(super) fn toggle(editor: &mut Session, request: &Value) -> CmdResult {
    if let Some(value) = p::bool(request, "value") {
        editor.view.draw.ink_to_shape = value;
        return Ok(json!({"value":value}));
    }
    let convertible = lasso_selection(editor).is_some_and(|selection| {
        selection.items.iter().any(|position| {
            editor.doc.para_at(position).and_then(|paragraph| paragraph.object_at(position.off)).and_then(InlineObject::ink).is_some()
        })
    });
    if convertible {
        return editor.run("draw.convertInk", &json!({}));
    }
    editor.view.draw.ink_to_shape = !editor.view.draw.ink_to_shape;
    Ok(json!({"value":editor.view.draw.ink_to_shape}))
}

struct Piece {
    marker: Pos,
    bounds: Rect,
    order: Option<u32>,
    shape: ArrowParts,
}

fn adjacent(left: Rect, right: Rect) -> bool {
    let reach = 0.2 * left.w.max(left.h).max(right.w).max(right.h);
    reach.is_finite() && left.expand(reach).intersects(&right.expand(reach))
}

fn portions(editor: &Session, layout: &DocLayout, page: usize, focus: impl Fn(&Pos, Rect) -> bool) -> Vec<Piece> {
    drawings(editor, layout, page)
        .filter_map(|drawn| {
            if !drawn.spin.is_identity() || !focus(&drawn.pos, drawn.rect) {
                return None;
            }
            let InlineObject::Shape { kind, freeform: Some(geometry), float, .. } = drawn.object else { return None };
            if float.rot != 0.0 || float.flip_h || float.flip_v {
                return None;
            }
            let [path] = geometry.paths.as_slice() else { return None };
            let eligible = match geometry.ink {
                Some(InkTool::Pen | InkTool::Pencil) => !editor.view.hide_ink,
                None => *kind == ShapeKind::Freeform && matches!((path.pts.len(), path.closed), (2, false) | (3, true)),
                _ => false,
            };
            if !eligible {
                return None;
            }
            let Rect { x, y, w, h, .. } = drawn.rect;
            let (mut points, closed) = geometry.placed(x, y, w, h).into_iter().next()?;
            if closed && let Some(&start) = points.first() {
                points.push(start);
            }
            Some(Piece { marker: drawn.pos, bounds: drawn.rect, order: geometry.order, shape: arrow_parts(&points) })
        })
        .collect()
}

fn local_shape(shape: InkShape, frame: Rect) -> InkShape {
    let local = |[x, y]: [f32; 2]| [x - frame.x, y - frame.y];
    match shape {
        InkShape::Line { a, b } => InkShape::Line { a: local(a), b: local(b) },
        InkShape::Arrow { a, b, head_at_start, head_at_end } => InkShape::Arrow { a: local(a), b: local(b), head_at_start, head_at_end },
        InkShape::Rectangle { x, y, w, h } => InkShape::Rectangle { x: x - frame.x, y: y - frame.y, w, h },
        InkShape::Ellipse { x, y, w, h } => InkShape::Ellipse { x: x - frame.x, y: y - frame.y, w, h },
        InkShape::Polygon(mut corners) => {
            corners.iter_mut().for_each(|corner| *corner = local(*corner));
            InkShape::Polygon(corners)
        }
    }
}

fn recalc(position: &Pos, gone: &[Pos]) -> Pos {
    let limit = gone.partition_point(|marker| marker < position);
    let group = (position.story, &position.path);
    let begin = gone[..limit].partition_point(|marker| (marker.story, &marker.path) < group);
    Pos { off: position.off.saturating_sub((limit - begin).saturating_mul(MARKER)), ..position.clone() }
}

pub(super) fn join_latest(editor: &mut Session, page: usize, created: &Pos) -> Result<Option<Pos>, CmdError> {
    editor.touch();
    let layout = editor.layout();
    let Some(frame) = layout.object(created, page).map(|found| found.rect) else { return Ok(None) };
    let mut nearby = portions(editor, &layout, page, |marker, other| marker == created || adjacent(frame, other));
    let Some(index) = nearby.iter().position(|piece| &piece.marker == created) else { return Ok(None) };
    let newest = nearby.swap_remove(index);
    nearby.sort_by(|left, right| right.order.cmp(&left.order).then_with(|| right.marker.cmp(&left.marker)));
    for other in &nearby {
        for (shaft, point) in [(other, &newest), (&newest, other)] {
            if let Some(arrow) = pair_parts(&shaft.shape, &point.shape) {
                install(editor, &shaft.marker, local_shape(arrow, shaft.bounds))?;
                remove_object(editor, &point.marker)?;
                return Ok(Some(recalc(&shaft.marker, std::slice::from_ref(&point.marker))));
            }
        }
    }
    Ok(None)
}

pub(super) fn selected(editor: &mut Session, _: &Value) -> CmdResult {
    let mut selection = required(editor)?;
    let layout = editor.layout();
    let named: HashSet<_> = selection.items.iter().collect();
    let shapes = portions(editor, &layout, selection.page, |marker, _| named.contains(marker));
    let heads: Vec<_> = shapes.iter().filter(|candidate| !candidate.shape.heads.is_empty()).collect();
    let mut used = HashSet::new();
    let mut delete = Vec::new();
    let mut replacements = Vec::new();
    for shaft in shapes.iter().filter(|candidate| candidate.shape.line.is_some()) {
        if used.contains(&shaft.marker) {
            continue;
        }
        let pair = heads.iter().find_map(|&tip| {
            if shaft.marker == tip.marker || used.contains(&tip.marker) || !adjacent(shaft.bounds, tip.bounds) {
                return None;
            }
            pair_parts(&shaft.shape, &tip.shape).map(|arrow| (tip, arrow))
        });
        if let Some((tip, arrow)) = pair {
            install(editor, &shaft.marker, local_shape(arrow, shaft.bounds))?;
            used.insert(shaft.marker.clone());
            used.insert(tip.marker.clone());
            delete.push(tip.marker.clone());
            replacements.push((shaft.marker.clone(), "arrow"));
        }
    }
    for position in &selection.items {
        if !used.contains(position)
            && let Some(name) = one(editor, position)?
        {
            replacements.push((position.clone(), name));
        }
    }
    if replacements.is_empty() {
        return Err(CmdError::Failed("The selected ink strokes could not be converted to a shape.".into()));
    }

    delete.sort_unstable();
    for position in delete.iter().rev() {
        remove_object(editor, position)?;
    }
    selection.items.retain(|position| delete.binary_search(position).is_err());
    for position in &mut selection.items {
        *position = recalc(position, &delete);
    }
    let converted: Vec<_> =
        replacements.into_iter().map(|(position, name)| json!({"pos":pos_json(&recalc(&position,&delete)),"shape":name})).collect();
    remember(editor, selection);
    Ok(json!({"count":converted.len(),"converted":converted}))
}

pub(super) fn one(editor: &mut Session, position: &Pos) -> Result<Option<&'static str>, CmdError> {
    let source = editor.doc.para_at(position).and_then(|paragraph| paragraph.object_at(position.off));
    let Some(InlineObject::Shape { w, h, float, freeform: Some(geometry), .. }) = source else { return Ok(None) };
    if float.rot != 0.0 || float.flip_h || float.flip_v || geometry.paths.len() != 1 || !matches!(geometry.ink, Some(InkTool::Pen | InkTool::Pencil))
    {
        return Ok(None);
    }
    let shape = geometry.placed(0.0, 0.0, *w, *h).into_iter().next().and_then(|(sample, _)| recognise(&sample));
    let Some(found) = shape else { return Ok(None) };
    let name = found.name();
    install(editor, position, found)?;
    Ok(Some(name))
}

fn install(editor: &mut Session, position: &Pos, figure: InkShape) -> Result<(), CmdError> {
    let paragraph = editor.doc.para_mut(position.story, &position.path)?;
    let Some(InlineObject::Shape { kind, w, h, fill, float, freeform, extra, .. }) = paragraph.object_at_mut(position.off) else {
        return Err(CmdError::Failed("The chosen position has no drawing.".into()));
    };
    let [left, top, width, height] = figure.bounds();
    let (frame_width, frame_height) = (width.max(1.0), height.max(1.0));
    let polyline = |mut points: Vec<[f32; 2]>, closed| {
        for point in &mut points {
            *point = [point[0] - left, point[1] - top];
        }
        let record = Freeform { w: frame_width, h: frame_height, paths: vec![FreePath { pts: points, closed }], ..Freeform::default() };
        (ShapeKind::Freeform, Some(Arc::new(record.sanitized())))
    };

    (*kind, *freeform) = match figure {
        InkShape::Rectangle { .. } => (ShapeKind::Rectangle, None),
        InkShape::Ellipse { .. } => (ShapeKind::Ellipse, None),
        InkShape::Line { a, b } => polyline(vec![a, b], false),
        InkShape::Polygon(points) => polyline(points, true),
        InkShape::Arrow { a, b, head_at_start, head_at_end } => {
            float.flip_h = b[0] < a[0];
            float.flip_v = b[1] < a[1];
            extra.arrow_start = head_at_start;
            extra.arrow_end = head_at_end;
            (ShapeKind::StraightConnector, None)
        }
    };
    let connector = *kind == ShapeKind::StraightConnector;
    *w = if connector { width } else { frame_width };
    *h = if connector { height } else { frame_height };
    float.x += left;
    float.y += top;
    *fill = None;
    extra.odf_geometry = None;
    paragraph.touch();
    Ok(())
}
