use std::collections::BTreeMap;

use gridcraft_engine::formula::adjust::Edit;
use opc::{LazyPackage, Rel};
use xml_tree::{El, Local, Node};

use super::{Coord, Error, Shift, adjusted_formula, put_text, range_coords, worksheet};
use crate::editing::session::pictures::rewrite_camera_links;

pub(super) fn shift_attachment(
    package: &mut LazyPackage<'_>,
    relation: &Rel,
    sheet: &El,
    shift: Option<Shift>,
    (host, edited, edit): (&str, &str, &Edit),
    replacements: &mut BTreeMap<String, Vec<u8>>,
) -> Result<(), Error> {
    if shift.is_none() && relation.kind() != "drawing" {
        return Ok(());
    }
    if relation.kind() == "vmlDrawing"
        && !sheet.children(Local("legacyDrawing")).any(|drawing| {
            drawing
                .attrs
                .iter()
                .any(|(key, id)| key.ends_with(":id") && id == &relation.id)
        })
    {
        return Ok(());
    }
    let bytes = package
        .read(&relation.target)?
        .ok_or(Error::Edit("A worksheet attachment is missing."))?;
    let mut root = xml_tree::parse(&bytes)
        .map_err(|_| Error::Edit("A worksheet attachment has invalid XML."))?;
    match (relation.kind(), shift) {
        ("comments", Some(shift)) => {
            if let Some(entries) = root.child_mut(Local("commentList")) {
                shift_comment_refs(entries, "comment", shift)?;
            }
        }
        ("threadedComment", Some(shift)) => {
            shift_comment_refs(&mut root, "threadedComment", shift)?
        }
        ("vmlDrawing", Some(shift)) => shift_vml(&mut root, shift)?,
        ("drawing", shift) => {
            if let Some(shift) = shift {
                shift_drawing(&mut root, shift)?;
            }
            let changed = rewrite_camera_links(&mut root, host, &mut |reference| {
                adjusted_formula(reference, host, edited, edit)
            });
            if shift.is_none() && !changed {
                return Ok(());
            }
        }
        _ => return Ok(()),
    }
    replacements.insert(opc::normalize(&relation.target), opc::encode_xml(&root));
    Ok(())
}

fn shift_comment_refs(root: &mut El, tag: &'static str, shift: Shift) -> Result<(), Error> {
    let mut output = Vec::with_capacity(root.children.len());
    for mut node in std::mem::take(&mut root.children) {
        if let Node::El(note) = &mut node
            && note.is(Local(tag))
            && let Some(reference) = note.attr("ref")
        {
            let (point, _) = range_coords(reference)?;
            let Some(moved) = shift.point(point)? else {
                continue;
            };
            note.set_attr("ref", worksheet::reference(moved));
        }
        output.push(node);
    }
    root.children = output;
    Ok(())
}

fn shift_vml(root: &mut El, shift: Shift) -> Result<(), Error> {
    let mut output = Vec::with_capacity(root.children.len());
    for mut node in std::mem::take(&mut root.children) {
        if let Node::El(el) = &mut node {
            let shape = el.is(Local("shape"));
            if shape {
                if let Some(data) = el.child_mut(Local("ClientData"))
                    && data.attr("ObjectType") == Some("Note")
                {
                    if let Some(point) = vml_point(data) {
                        let Some(moved) = shift.point(point)? else {
                            continue;
                        };
                        move_vml_anchor(data, point, moved);
                        set_index(data, "Row", moved.0);
                        set_index(data, "Column", moved.1);
                    }
                }
            } else if !el.children.is_empty() {
                shift_vml(el, shift)?;
            }
        }
        output.push(node);
    }
    root.children = output;
    Ok(())
}

fn vml_point(el: &El) -> Option<Coord> {
    Some((index(el, "Row")?, index(el, "Column")?))
}

fn index(el: &El, child: &'static str) -> Option<u32> {
    el.child(Local(child))?.deep_text().trim().parse().ok()
}

fn set_index(el: &mut El, child: &'static str, value: u32) {
    if let Some(position) = el.child_mut(Local(child)) {
        put_text(position, value.to_string());
    }
}

fn move_vml_anchor(el: &mut El, old: Coord, new: Coord) {
    let Some(anchor) = el.child_mut(Local("Anchor")) else {
        return;
    };
    let raw = anchor.deep_text();
    let Some(mut coords) = raw
        .split(',')
        .map(|value| value.trim().parse::<i64>().ok())
        .collect::<Option<Vec<_>>>()
    else {
        return;
    };
    if coords.len() != 8 {
        return;
    }
    for i in [0, 4] {
        coords[i] = coords[i]
            .saturating_add(i64::from(new.1) - i64::from(old.1))
            .clamp(0, i64::from(worksheet::MAX_COLUMNS - 1));
    }
    for i in [2, 6] {
        coords[i] = coords[i]
            .saturating_add(i64::from(new.0) - i64::from(old.0))
            .clamp(0, i64::from(worksheet::MAX_ROWS - 1));
    }
    put_text(
        anchor,
        coords
            .into_iter()
            .map(|value| value.to_string())
            .collect::<Vec<_>>()
            .join(", "),
    );
}

fn shift_drawing(root: &mut El, shift: Shift) -> Result<(), Error> {
    for anchor in root.elements_mut() {
        if anchor.attr("editAs") == Some("absolute") || anchor.is(Local("absoluteAnchor")) {
            continue;
        }
        let mut correction = None;
        if anchor.attr("editAs") == Some("oneCell") {
            if let Some(first) = anchor.child(Local("from"))
                && let (Some(row), Some(col)) = (index(first, "row"), index(first, "col"))
            {
                let moved = move_attachment_point(shift, (row, col))?;
                correction = Some((
                    i64::from(moved.0) - i64::from(row),
                    i64::from(moved.1) - i64::from(col),
                ));
            }
        }
        for child in anchor
            .elements_mut()
            .filter(|el| matches!(el.local(), "from" | "to"))
        {
            let (Some(row), Some(col)) = (index(child, "row"), index(child, "col")) else {
                continue;
            };
            let moved = if let Some((down, right)) = correction {
                let row =
                    (i64::from(row) + down).clamp(0, i64::from(worksheet::MAX_ROWS - 1)) as u32;
                let col =
                    (i64::from(col) + right).clamp(0, i64::from(worksheet::MAX_COLUMNS - 1)) as u32;
                (row, col)
            } else {
                move_attachment_point(shift, (row, col))?
            };
            set_index(child, "row", moved.0);
            set_index(child, "col", moved.1);
        }
    }
    Ok(())
}

fn move_attachment_point(shift: Shift, position: Coord) -> Result<Coord, Error> {
    Ok(shift.point(position)?.unwrap_or_else(|| {
        let (_, lane) = shift.orient(position);
        shift.orient((shift.start, lane))
    }))
}
