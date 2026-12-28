//! Move a freeform vertex as one document edit.
use super::*;
use crate::layout::hit::ObjectHit;

pub const MOVE: &str = "shape.movePoint";

pub(super) fn install(commands: &mut Vec<CommandSpec>) {
    commands.push(
        CommandSpec::new(MOVE, "Move Shape Point", "Shape Format", move_point)
            .params(r#"{"page": 0-based, "path": index, "point": index, "at": [x,y]} (page coordinates in points)"#)
            .when(|s| {
                selected(s)
                    .is_none()
                    .then_some("Select one freeform shape to edit its points.")
            }),
    );
}

pub struct Selection<'a> {
    pub pos: Pos,
    pub geometry: &'a Freeform,
    pub flexible: bool,
}

/// The selected freeform. Inline drawings and automatically laid-out floats keep their frame.
pub fn selected(session: &Session) -> Option<Selection<'_>> {
    if !session.also_selected.is_empty() {
        return None;
    }
    let (pos, object) = object_selection(session)?;
    let InlineObject::Shape {
        kind: ShapeKind::Freeform,
        freeform: Some(geometry),
        extra,
        float,
        ..
    } = object
    else {
        return None;
    };
    if crate::drawing::is_locked(session, &pos)
        || geometry.is_ink()
        || !geometry.paths.iter().any(|path| path.pts.len() > 1)
        || extra.odf_geometry.is_some()
    {
        return None;
    }
    let flexible = matches!(float.wrap, Wrap::InFrontOfText | Wrap::BehindText)
        && float.h_align.is_none()
        && float.v_align.is_none()
        && float.rel_w.is_none()
        && float.rel_h.is_none();
    Some(Selection {
        pos,
        geometry,
        flexible,
    })
}

/// Convert a point in the unrotated shape's local point coordinates to its on-page location.
pub fn on_page(hit: &ObjectHit, [x, y]: [f32; 2]) -> [f32; 2] {
    let rect = hit.rect;
    let (x, y) = hit.spin.apply(
        rect.x + rect.w / 2.,
        rect.y + rect.h / 2.,
        rect.x + x,
        rect.y + y,
    );
    [x, y]
}

/// Convert a page position to the frame used to edit the shape's geometry.
pub fn edit_location(
    hit: &ObjectHit,
    [x, y]: [f32; 2],
    [page_w, page_h]: [f32; 2],
    flexible: bool,
) -> [f32; 2] {
    let unturned = hit.unspin(x.clamp(0., page_w), y.clamp(0., page_h));
    let [x, y] = [unturned.x - hit.rect.x, unturned.y - hit.rect.y];
    if flexible {
        [x, y]
    } else {
        [x.clamp(0., hit.rect.w), y.clamp(0., hit.rect.h)]
    }
}

#[derive(Deserialize)]
struct Move {
    page: usize,
    path: usize,
    point: usize,
    at: [f32; 2],
}

fn move_point(session: &mut Session, params: &Value) -> CmdResult {
    let edit: Move = serde_json::from_value(params.clone())
        .map_err(|err| CmdError::Params(format!("Invalid freeform point edit: {err}")))?;
    if edit.at.iter().any(|v| !v.is_finite()) {
        return Err(CmdError::Params("Point coordinates must be finite.".into()));
    }
    let Selection {
        pos,
        flexible,
        geometry,
    } = selected(session).ok_or_else(|| {
        CmdError::Disabled("Select one freeform shape to edit its points.".into())
    })?;
    ensure_anchor_editable(session, &pos)?;
    let mut geometry = geometry.clone();
    let layout = session.layout();
    let page = layout
        .pages
        .get(edit.page)
        .ok_or_else(|| CmdError::Params("The drawing page no longer exists.".into()))?;
    let hit = layout
        .object(&pos, edit.page)
        .filter(|hit| hit.page == edit.page)
        .ok_or_else(|| CmdError::Params("The drawing is no longer on this page.".into()))?;
    let destination = edit_location(&hit, edit.at, [page.w, page.h], flexible);
    let rect = hit.rect;
    geometry.paths = geometry
        .placed(0., 0., rect.w, rect.h)
        .into_iter()
        .map(|(pts, closed)| FreePath { pts, closed })
        .collect();
    let point = geometry
        .paths
        .get_mut(edit.path)
        .and_then(|path| path.pts.get_mut(edit.point))
        .ok_or_else(|| CmdError::Params("The drawing point no longer exists.".into()))?;
    *point = destination;
    let (mut w, mut h, mut dx, mut dy) = (rect.w, rect.h, 0., 0.);
    if flexible {
        let (left, top, right, bottom) = geometry.paths.iter().flat_map(|path| &path.pts).fold(
            (
                f32::INFINITY,
                f32::INFINITY,
                f32::NEG_INFINITY,
                f32::NEG_INFINITY,
            ),
            |(l, t, r, b), &[x, y]| (l.min(x), t.min(y), r.max(x), b.max(y)),
        );
        w = (right - left).max(1.);
        h = (bottom - top).max(1.);
        // Recenter about the new bounds. Applying the old turn here keeps every untouched
        // vertex in place, including when the shape has been rotated or flipped.
        let [new_cx, new_cy] = on_page(&hit, [left + w / 2., top + h / 2.]);
        dx = new_cx - w / 2. - rect.x;
        dy = new_cy - h / 2. - rect.y;
        for [x, y] in geometry.paths.iter_mut().flat_map(|p| &mut p.pts) {
            *x -= left;
            *y -= top;
        }
    }
    geometry.w = w;
    geometry.h = h;
    let geometry = Arc::new(geometry);
    edit_obj(session, &pos, |object| {
        if let InlineObject::Shape {
            freeform, float, ..
        } = object
        {
            *freeform = Some(geometry.clone());
            if flexible {
                float.x += dx;
                float.y += dy;
                object.set_size(w, h);
            }
        }
    })?;
    Ok(json!({"pos":pos_json(&pos), "page":edit.page}))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{doc::Document, editor_session};

    fn page_path(session: &mut Session) -> Vec<[f32; 2]> {
        let Selection { pos, geometry, .. } = selected(session).unwrap();
        let geometry = geometry.clone();
        let hit = session.layout().object(&pos, 0).unwrap();
        geometry.placed(0., 0., hit.rect.w, hit.rect.h)[0]
            .0
            .iter()
            .map(|&point| on_page(&hit, point))
            .collect()
    }

    #[test]
    fn moving_a_rotated_vertex_keeps_other_vertices_in_place_and_undoes() -> anyhow::Result<()> {
        let mut session = editor_session(Document::from_text("Body"));
        session.run(
            "insert.drawingAt",
            &json!({"page":0, "kind":"freeform", "path":[[124., 188.], [210., 193.], [212., 244.]], "closed":true}),
        )?;
        session.run("shape.rotation", &json!({"degrees":45.}))?;
        let original = page_path(&mut session);
        let destination = [original[0][0] - 30., original[0][1] + 12.];
        let change = json!({"page":0, "path":0, "point":0, "at": destination});
        session.run(crate::drawing::LOCK_POSITION, &json!({"locked":true}))?;
        assert!(session.run(MOVE, &change).is_err());
        session.run("edit.undo", &json!({}))?;
        session.run(MOVE, &change)?;
        let after = page_path(&mut session);
        for (actual, expected) in after.iter().zip([destination, original[1], original[2]]) {
            for (a, b) in actual.iter().zip(expected) {
                assert!(
                    (a - b).abs() < 0.05,
                    "moved {actual:?}, expected {expected:?}"
                );
            }
        }
        session.run("edit.undo", &json!({}))?;
        assert_eq!(page_path(&mut session), original);
        Ok(())
    }
}
