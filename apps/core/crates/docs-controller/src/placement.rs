//! Place native drawings on the document page in one undoable command.
use std::sync::Arc;

use crate::{
    Selection, Session,
    doc::{
        CharProps, Paragraph, PartKind, Pos, StoryRef,
        fill::Fill,
        freeform::{FreePath, Freeform, MAX_POINTS},
        para::{Anchor, Float, InlineObject, ShapeKind, Wrap},
        para_block,
        props::{Rgb, TextColor, TextVert, VAlign},
    },
    object_selection,
};
use serde::Deserialize;
use serde_json::{Value, json};
use skaf_docs_engine::{
    CmdError, CmdResult, CommandSpec,
    cmd::{objects::edit_obj, pos_json, type_text},
};

pub mod points;

pub(crate) fn install(commands: &mut Vec<CommandSpec>) {
    points::install(commands);
    commands.extend([
        CommandSpec::new("insert.drawingAt", "Draw Shape", "Insert", insert)
            .params(r#"{"page": 0-based, "kind": ShapeKind, "start"?: [x,y], "end"?: [x,y], "path"?: [[x,y],...], "closed"?: bool, "vertical"?: bool, "constrain"?: bool, "arrow"?: "none"|"start"|"end"|"both"} (page coordinates in points; specify start/end for presets or path for freeform)"#),
        CommandSpec::new("shape.editText", "Edit Shape Text", "Shape Format", edit_text)
            .params(r#"{"text"?: string}"#)
            .when(text_target_required),
        CommandSpec::new("select.shapeText", "Enter Shape Text", "Shape Format", enter_text)
            .pure()
            .when(|s| {
                (!matches!(editable_shape(s), Some((_, Some(_), _))))
                    .then_some("Select a shape that contains text.")
            }),
    ]);
}

#[derive(Clone, Copy, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
enum Arrowheads {
    #[default]
    None,
    Start,
    End,
    Both,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Placement {
    page: usize,
    kind: ShapeKind,
    start: Option<[f32; 2]>,
    end: Option<[f32; 2]>,
    path: Option<Vec<[f32; 2]>>,
    #[serde(default)]
    closed: bool,
    #[serde(default)]
    vertical: bool,
    #[serde(default)]
    constrain: bool,
    #[serde(default)]
    arrow: Arrowheads,
}

/// The drawing's unrotated frame as `[x, y, width, height]` in page points. The page canvas
/// uses this same calculation for the preview and the inserted object.
pub fn drawing_frame(
    kind: ShapeKind,
    vertical: bool,
    start: [f32; 2],
    end: [f32; 2],
    constrain: bool,
    page_size: [f32; 2],
) -> [f32; 4] {
    frame(kind, vertical, start, end, constrain, page_size).0
}

fn frame(
    kind: ShapeKind,
    vertical: bool,
    start: [f32; 2],
    end: [f32; 2],
    constrain: bool,
    page_size: [f32; 2],
) -> ([f32; 4], [bool; 2]) {
    let [pw, ph] = page_size.map(|size| size.max(1.));
    let [x, y] = [start[0].clamp(0., pw), start[1].clamp(0., ph)];
    let mut dx = end[0].clamp(0., pw) - x;
    let mut dy = end[1].clamp(0., ph) - y;
    let open = kind.is_open();
    let text_box = kind == ShapeKind::TextBox;
    if dx.hypot(dy) < 3. {
        let [w, h] = if open {
            [108., 0.]
        } else if text_box && vertical {
            [72., 144.]
        } else if text_box {
            [144., 72.]
        } else if constrain {
            [72., 72.]
        } else {
            [108., 72.]
        };
        dx = w;
        dy = h;
    } else if constrain {
        use std::f32::consts::FRAC_PI_4;
        if open {
            let length = dx.hypot(dy);
            let angle = (dy.atan2(dx) / FRAC_PI_4).round() * FRAC_PI_4;
            dx = (length * angle.cos()).round();
            dy = (length * angle.sin()).round();
        } else {
            let side = dx.abs().max(dy.abs());
            dx = side.copysign(dx);
            dy = side.copysign(dy);
        }
        // Shrink constrained geometry as a unit at the edge instead of changing its ratio.
        let fit = |d: f32, pos: f32, size: f32| {
            if d == 0. {
                1.
            } else {
                (if d < 0. { pos } else { size - pos } / d.abs()).min(1.)
            }
        };
        let scale = fit(dx, x, pw).min(fit(dy, y, ph));
        dx *= scale;
        dy *= scale;
    }
    let min = if text_box {
        18.
    } else if open {
        1.
    } else {
        4.
    };
    let w = dx.abs().clamp(min, 2000.).min(pw);
    let h = dy.abs().clamp(min, 2000.).min(ph);
    let x = (if dx < 0. { x - w } else { x }).clamp(0., pw - w);
    let y = (if dy < 0. { y - h } else { y }).clamp(0., ph - h);
    ([x, y, w, h], [open && dx < 0., open && dy < 0.])
}

fn insert(s: &mut Session, params: &Value) -> CmdResult {
    let p: Placement = serde_json::from_value(params.clone())
        .map_err(|err| CmdError::Params(format!("Invalid drawing placement: {err}")))?;
    let story = if s.in_header_footer() {
        s.sel.drag.end.story
    } else {
        StoryRef::Body
    };
    let layout = s.layout();
    let page = layout
        .pages
        .get(p.page)
        .ok_or_else(|| CmdError::Params("The drawing page no longer exists.".into()))?;
    let page_size = [page.w, page.h];
    let ([x, y, w, h], [flip_h, flip_v], freeform) = if p.kind == ShapeKind::Freeform {
        let path = p
            .path
            .ok_or_else(|| CmdError::Params("Freeform drawings need a path.".into()))?;
        let (frame, geometry) = freeform_frame(path, p.closed, page_size)?;
        (frame, [false; 2], Some(Arc::new(geometry)))
    } else {
        let (start, end) = p.start.zip(p.end).ok_or_else(|| {
            CmdError::Params("Drawing presets need start and end coordinates.".into())
        })?;
        if start.into_iter().chain(end).any(|v| !v.is_finite()) {
            return Err(CmdError::Params(
                "Drawing coordinates must be finite.".into(),
            ));
        }
        let (frame, flip) = frame(p.kind, p.vertical, start, end, p.constrain, page_size);
        (frame, flip, None)
    };
    let hit = layout.hit(p.page, x + w / 2., y, story).ok_or_else(|| {
        CmdError::Disabled("There is no text on this page to anchor a drawing.".into())
    })?;
    let at = s.doc.clamp(&hit);
    ensure_anchor_editable(s, &at)?;

    let z = s
        .doc
        .para_at(&at)
        .into_iter()
        .flat_map(|para| &para.objects)
        .filter_map(InlineObject::frame)
        .filter(|(_, _, float)| float.wrap != Wrap::Inline)
        .map(|(_, _, float)| float.z)
        .max()
        .unwrap_or(0)
        .saturating_add(1);
    let text_box = p.kind == ShapeKind::TextBox;
    let text_story = if text_box {
        let id = new_text_story(s, None)?;
        if p.vertical
            && let Some(part) = s.doc.parts.get_mut(&id)
        {
            part.body.vert = TextVert::Vert;
        }
        Some(id)
    } else {
        None
    };
    let fill = if p.kind.is_open() || (p.kind == ShapeKind::Freeform && !p.closed) {
        None
    } else {
        Some(Fill::solid(if text_box {
            Rgb::WHITE
        } else {
            Rgb(0x15, 0x60, 0x82)
        }))
    };
    let object = InlineObject::Shape {
        kind: p.kind,
        w,
        h,
        fill,
        stroke: Some(if text_box {
            Rgb::BLACK
        } else {
            Rgb(0x0E, 0x40, 0x5A)
        }),
        stroke_width: if text_box { 0.75 } else { 1. },
        float: Float {
            wrap: Wrap::InFrontOfText,
            h_rel: Anchor::Page,
            v_rel: Anchor::Page,
            x,
            y,
            flip_h,
            flip_v,
            outside_cell: at.path.depth() > 0,
            dist: 9.,
            z,
            ..Default::default()
        },
        story: text_story,
        freeform,
        effects: Default::default(),
        extra: crate::doc::connector::ShapeExtra {
            arrow_start: p.kind.is_open()
                && matches!(p.arrow, Arrowheads::Start | Arrowheads::Both),
            arrow_end: p.kind.is_open() && matches!(p.arrow, Arrowheads::End | Arrowheads::Both),
            ..Default::default()
        },
    };
    let end = s.doc.insert_object(&at, object, &CharProps::default())?;
    s.touch();
    let layout = s.layout();
    let placed = layout
        .object(&at, p.page)
        .filter(|hit| hit.page == p.page)
        .ok_or_else(|| CmdError::Failed("The drawing could not be placed on that page.".into()))?;
    // Like Word, keep the drawing with its paragraph where that paragraph starts on this page.
    // Anchoring to a page is needed for tables and for a paragraph continued from another page.
    if story == StoryRef::Body
        && at.path.depth() == 0
        && page_starts_paragraph(&layout.pages[p.page], &at)
    {
        edit_obj(s, &at, |object| {
            if let Some(float) = object.float_mut() {
                float.h_rel = Anchor::Column;
                float.v_rel = Anchor::Paragraph;
                float.x = x - placed.origin.x;
                float.y = y - placed.origin.y;
            }
        })?;
        s.touch();
        let resolved = s
            .layout()
            .object(&at, p.page)
            .filter(|hit| hit.page == p.page);
        if resolved.is_none_or(|hit| (hit.rect.x - x).abs() > 0.5 || (hit.rect.y - y).abs() > 0.5) {
            edit_obj(s, &at, |object| {
                if let Some(float) = object.float_mut() {
                    float.h_rel = Anchor::Page;
                    float.v_rel = Anchor::Page;
                    float.x = x;
                    float.y = y;
                }
            })?;
        }
    }

    s.math = None;
    s.also_selected.clear();
    s.page_hint = p.page;
    s.sel = match text_story {
        Some(id) => {
            s.clear_pending_formatting();
            Selection::caret(s.doc.start_of(StoryRef::part(id)))
        }
        None => Selection::new(at.clone(), end),
    };
    Ok(json!({"pos": pos_json(&at), "page": p.page, "story": text_story}))
}

fn freeform_frame(
    mut points: Vec<[f32; 2]>,
    closed: bool,
    [page_w, page_h]: [f32; 2],
) -> Result<([f32; 4], Freeform), CmdError> {
    if points.len() > MAX_POINTS || points.iter().flatten().any(|v| !v.is_finite()) {
        return Err(CmdError::Params(
            "The freeform path has too many points or invalid coordinates.".into(),
        ));
    }
    let (page_w, page_h) = (page_w.max(1.), page_h.max(1.));
    let mut left = page_w;
    let mut top = page_h;
    let mut right = 0_f32;
    let mut bottom = 0_f32;
    for [x, y] in &mut points {
        *x = x.clamp(0., page_w);
        *y = y.clamp(0., page_h);
        left = left.min(*x);
        top = top.min(*y);
        right = right.max(*x);
        bottom = bottom.max(*y);
    }
    points.dedup();
    if closed && points.len() > 1 && points.first() == points.last() {
        points.pop();
    }
    let distinct = points
        .first()
        .zip(points.get(1))
        .is_some_and(|(a, b)| !closed || points.iter().skip(2).any(|p| p != a && p != b));
    if !distinct {
        return Err(CmdError::Params(if closed {
            "A closed freeform shape needs at least three distinct points.".into()
        } else {
            "An open freeform shape needs at least two distinct points.".into()
        }));
    }
    let w = (right - left).max(1.);
    let h = (bottom - top).max(1.);
    left = left.min(page_w - w);
    top = top.min(page_h - h);
    for [x, y] in &mut points {
        *x -= left;
        *y -= top;
    }
    let geometry = Freeform {
        w,
        h,
        paths: vec![FreePath {
            pts: points,
            closed,
        }],
        ..Default::default()
    };
    Ok(([left, top, w, h], geometry))
}

fn page_starts_paragraph(page: &crate::layout::Page, at: &Pos) -> bool {
    page.items.iter().any(|item| {
        matches!(item,
            crate::layout::Placed::Lines { story, path, l0: 0, .. }
                if *story == at.story && *path == at.path
        )
    })
}

fn ensure_anchor_editable(s: &Session, at: &Pos) -> Result<(), CmdError> {
    if s.doc.control_at(at).is_some()
        && s.doc
            .control_ranges(at.story)
            .iter()
            .any(|range| range.contains(at) && !range.control.lock.can_edit())
    {
        return Err(CmdError::Disabled(
            "The drawing anchor is inside locked content.".into(),
        ));
    }
    Ok(())
}

fn new_text_story(s: &mut Session, color: Option<TextColor>) -> Result<u32, CmdError> {
    let paragraph = Paragraph {
        mark: CharProps {
            color,
            ..Default::default()
        },
        ..Default::default()
    };
    Ok(s.doc
        .try_add_part(PartKind::TextBox, vec![para_block(paragraph)])?)
}

fn editable_shape(s: &Session) -> Option<(Pos, Option<u32>, Option<Rgb>)> {
    if !s.also_selected.is_empty() {
        return None;
    }
    let (at, object) = object_selection(s)?;
    let InlineObject::Shape { story, fill, .. } = object else {
        return None;
    };
    if !shape_has_interior(object) {
        return None;
    }
    Some((at, *story, fill.as_ref().map(Fill::main_color)))
}

/// Whether a drawing is an open stroke that can carry arrowheads.
pub use crate::doc::connector::supports_arrows as shape_supports_arrows;

/// Whether a drawing is a closed shape suitable for a fill or an interior text story.
pub fn shape_has_interior(object: &InlineObject) -> bool {
    let InlineObject::Shape { kind, freeform, .. } = object else {
        return false;
    };
    if *kind == ShapeKind::Freeform {
        return freeform
            .as_ref()
            .is_some_and(|f| !f.is_ink() && f.paths.iter().any(|path| path.closed));
    }
    !kind.is_open()
}

fn text_target_required(s: &Session) -> Option<&'static str> {
    editable_shape(s)
        .is_none()
        .then_some("Select one shape that can hold text.")
}

fn text_story(s: &Session, box_id: u32) -> StoryRef {
    let story = s
        .doc
        .text_box_chain(box_id)
        .and_then(|chain| chain.first().copied());
    StoryRef::part(story.unwrap_or(box_id))
}

fn shape_text(params: &Value) -> Result<&str, CmdError> {
    params.get("text").map_or(Ok(""), |text| {
        text.as_str()
            .ok_or_else(|| CmdError::Params("Shape text must be a string.".into()))
    })
}

fn enter_text(s: &mut Session, _: &Value) -> CmdResult {
    let Some((at, Some(id), _)) = editable_shape(s) else {
        return Err(CmdError::Disabled(
            "Select a shape that contains text.".into(),
        ));
    };
    let story = text_story(s, id);
    s.math = None;
    s.clear_pending_formatting();
    s.sel = Selection::caret(s.doc.end_of(story));
    Ok(json!({"pos": pos_json(&at), "story": id}))
}

fn edit_text(s: &mut Session, params: &Value) -> CmdResult {
    let (at, story, fill) = editable_shape(s)
        .ok_or_else(|| CmdError::Disabled("Select one shape that can hold text.".into()))?;
    ensure_anchor_editable(s, &at)?;
    let text = shape_text(params)?;
    if story.is_some() && text.is_empty() {
        return Err(CmdError::Params(
            "Use select.shapeText to enter existing shape text.".into(),
        ));
    }
    let id = if let Some(id) = story {
        id
    } else {
        // Seed the paragraph mark with a readable color so initial typing inherits it and
        // the color survives saving the textbox to DOCX.
        let color = fill
            .filter(|rgb| rgb.luma() < 128.)
            .map(|_| TextColor::explicit(Rgb::WHITE));
        let id = new_text_story(s, color)?;
        if let Some(part) = s.doc.parts.get_mut(&id) {
            part.body.anchor = VAlign::Center;
        }
        edit_obj(s, &at, |object| {
            if let InlineObject::Shape { story, .. } = object {
                *story = Some(id);
            }
        })?;
        id
    };
    let story = text_story(s, id);
    s.math = None;
    s.clear_pending_formatting();
    s.sel = Selection::caret(s.doc.end_of(story));
    if !text.is_empty() {
        type_text(s, text)?;
    }
    Ok(json!({"pos": pos_json(&at), "story": id}))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Storage, doc::Document, editor_session};

    fn draw(
        s: &mut Session,
        kind: ShapeKind,
        page: usize,
        start: [f32; 2],
        end: [f32; 2],
        vertical: bool,
    ) -> CmdResult {
        s.run(
            "insert.drawingAt",
            &json!({
                "kind": kind,
                "page": page,
                "start": start,
                "end": end,
                "vertical": vertical,
            }),
        )
    }

    #[test]
    fn drawing_uses_target_page_and_undo_restores_original_selection() -> anyhow::Result<()> {
        let mut s = editor_session(Document::from_text("One"));
        s.run("caret.docEnd", &json!({}))?;
        s.run("insert.pageBreak", &json!({}))?;
        s.run("text.insert", &json!({"text": "Two"}))?;
        s.sel = Selection::new(Pos::body(0, 0), Pos::body(0, 3));
        let before = s.sel.clone();

        draw(
            &mut s,
            ShapeKind::RoundedRectangle,
            1,
            [190., 200.],
            [90., 146.],
            false,
        )?;
        let (at, object) = object_selection(&s).expect("new drawing should be selected");
        assert!(matches!(
            object,
            InlineObject::Shape {
                kind: ShapeKind::RoundedRectangle,
                ..
            }
        ));
        let frame = s.layout().object(&at, 1).expect("drawing on second page");
        assert_eq!(frame.page, 1);
        assert_eq!(frame.wrap, Wrap::InFrontOfText);
        assert!((frame.rect.x - 90.).abs() < 0.5);
        assert!((frame.rect.y - 146.).abs() < 0.5);
        assert_eq!([frame.rect.w, frame.rect.h], [100., 54.]);
        assert!(s.doc.plain_text(StoryRef::Body).contains("One"));

        s.run("edit.undo", &json!({}))?;
        assert_eq!(s.sel, before);
        assert!(s.layout().object(&at, 1).is_none());
        s.run("edit.redo", &json!({}))?;
        assert!(s.layout().object(&at, 1).is_some());
        Ok(())
    }

    #[test]
    fn reverse_line_keeps_the_arrow_on_the_drag_end() -> anyhow::Result<()> {
        let mut s = editor_session(Document::from_text("Caption"));
        s.run(
            "insert.drawingAt",
            &json!({
                "kind":"line",
                "page":0,
                "start":[240., 230.],
                "end":[120., 130.],
                "arrow":"end",
            }),
        )?;
        let (_, object) = object_selection(&s).expect("new arrow selected");
        let InlineObject::Shape {
            float, extra, w, h, ..
        } = object
        else {
            panic!("drawing should be a shape");
        };
        assert!(float.flip_h && float.flip_v && !extra.arrow_start && extra.arrow_end);
        assert_eq!([*w, *h], [120., 100.]);
        Ok(())
    }

    #[test]
    fn open_and_closed_freeforms_keep_native_paths_in_docx() -> anyhow::Result<()> {
        let mut session = editor_session(Document::from_text("Body"));
        let dir = tempfile::tempdir()?;
        for closed in [false, true] {
            let path = [[154., 205.], [112., 146.], [176., 155.]];
            let before = session.sel.clone();
            session.run(
                "insert.drawingAt",
                &json!({"page":0, "kind":"freeform", "path": path, "closed": closed}),
            )?;
            let (at, object) = object_selection(&session).expect("selected freeform");
            assert_eq!(shape_has_interior(object), closed);
            assert!(matches!(
                object,
                InlineObject::Shape { freeform: Some(f), fill, .. }
                    if fill.is_some() == closed && !f.is_ink()
            ));
            let expected = object.clone();
            let layout = session.layout();
            let placed = layout.object(&at, 0).expect("placed freeform");
            assert!((placed.rect.x - 112.).abs() < 0.5);
            assert!((placed.rect.y - 146.).abs() < 0.5);
            assert_eq!([placed.rect.w, placed.rect.h], [64., 59.]);
            session.run("edit.undo", &json!({}))?;
            assert_eq!(session.sel, before);
            assert!(session.doc.para_at(&at).unwrap().objects.is_empty());
            session.run("edit.redo", &json!({}))?;
            assert_eq!(object_selection(&session).unwrap().1, &expected);

            let file = dir
                .path()
                .join(if closed { "closed.docx" } else { "open.docx" });
            Storage::default().save(&file, &session.doc, true)?;
            let (_, reopened) = Storage::open(&file, std::fs::read(&file)?)?;
            let reopened = reopened
                .para_at(&at)
                .and_then(|para| para.object_at(at.off));
            let Some(InlineObject::Shape {
                kind,
                freeform: Some(f),
                fill,
                ..
            }) = reopened
            else {
                panic!("Freeform must reopen as an editable shape");
            };
            assert_eq!(*kind, ShapeKind::Freeform);
            assert!(!f.is_ink());
            assert_eq!(fill.is_some(), closed);
            assert_eq!(f.paths.len(), 1);
            assert_eq!(f.paths[0].closed, closed);
            assert_eq!(f.paths[0].pts, [[42., 59.], [0., 0.], [64., 9.]]);
            session.run("edit.undo", &json!({}))?;
        }
        Ok(())
    }

    #[test]
    fn degenerate_closed_freeform_changes_neither_revision_nor_selection() {
        let mut session = editor_session(Document::from_text("Body"));
        let before = session.sel.clone();
        let revision = session.rev();
        let result = session.run(
            "insert.drawingAt",
            &json!({"page":0, "kind":"freeform", "path": [[1., 1.], [3., 6.], [1., 1.]], "closed": true}),
        );
        assert!(result.is_err());
        assert_eq!(session.sel, before);
        assert_eq!(session.rev(), revision);
        assert!(
            session
                .doc
                .para_at(&before.drag.start)
                .unwrap()
                .objects
                .is_empty()
        );
    }

    #[test]
    fn vertical_text_box_keeps_its_story_and_direction_in_docx() -> anyhow::Result<()> {
        let mut s = editor_session(Document::from_text("Body"));
        let previous = s.doc.plain_text(StoryRef::Body);
        let r = draw(
            &mut s,
            ShapeKind::TextBox,
            0,
            [100., 150.],
            [160., 310.],
            true,
        )?;
        let StoryRef(Some(id)) = s.sel.drag.end.story else {
            panic!("caret should be inside the new box");
        };
        assert_eq!(r["story"], id);
        s.run("edit.undo", &json!({}))?;
        assert!(!s.doc.parts.contains_key(&id));
        assert_eq!(s.doc.plain_text(StoryRef::Body), previous);
        s.run("edit.redo", &json!({}))?;
        assert_eq!(s.sel.drag.end.story, StoryRef::part(id));

        s.run("text.insert", &json!({"text": "Text box content"}))?;
        // Size the active box with the caret inside it, then drag and lock the frame.
        s.run("picture.size", &json!({"width":75,"lockAspect":true}))?;
        s.run("arrange.bounds", &json!({"page":0,"x":155,"y":190}))?;
        s.run(crate::drawing::LOCK_POSITION, &json!({"locked":true}))?;
        let path = tempfile::tempdir()?;
        let file = path.path().join("vertical-box.docx");
        Storage::default().save(&file, &s.doc, true)?;
        let (_, reopened) = Storage::open(&file, std::fs::read(&file)?)?;
        let box_part = reopened
            .parts
            .values()
            .find(|part| part.kind == PartKind::TextBox)
            .expect("vertical box part");
        assert_eq!(box_part.body.vert, TextVert::Vert);
        assert_eq!(
            box_part.blocks[0].as_para().expect("text paragraph").text,
            "Text box content"
        );
        let mut reopened = editor_session(reopened);
        let path = &reopened.doc.para_paths(StoryRef::Body)[0];
        let (off, _) = reopened
            .doc
            .para(StoryRef::Body, path)
            .unwrap()
            .objects_with_offsets()
            .find(|(_, o)| o.is_drawing())
            .unwrap();
        let pos = Pos::new(StoryRef::Body, path.clone(), off);
        let hit = reopened.layout().object(&pos, 0).unwrap();
        assert_eq!(
            [hit.rect.x, hit.rect.y, hit.rect.w, hit.rect.h],
            [155., 190., 75., 200.]
        );
        assert!(crate::drawing::is_locked(&reopened, &pos));
        Ok(())
    }

    #[test]
    fn adds_text_to_shape_in_one_step_and_can_reenter_without_an_edit() -> anyhow::Result<()> {
        let mut s = editor_session(Document::from_text("Body"));
        draw(
            &mut s,
            ShapeKind::Rectangle,
            0,
            [190., 200.],
            [90., 136.],
            false,
        )?;
        let sel = s.sel.clone();
        let result = s.run("shape.editText", &json!({"text": "Label"}))?;
        let StoryRef(Some(id)) = s.sel.drag.end.story else {
            panic!("caret should be inside the shape");
        };
        assert_eq!(result["story"], id);
        assert_eq!(s.doc.plain_text(StoryRef::part(id)), "Label");

        s.run("edit.undo", &json!({}))?;
        assert_eq!(s.sel, sel);
        assert!(!s.doc.parts.contains_key(&id));
        let Some((_, InlineObject::Shape { story: None, .. })) = object_selection(&s) else {
            panic!("undo should leave the rectangle selected");
        };
        s.run("edit.redo", &json!({}))?;
        assert_eq!(s.doc.plain_text(StoryRef::part(id)), "Label");
        s.sel = sel;
        let rev = s.rev();
        s.run("select.shapeText", &json!({}))?;
        assert_eq!(s.sel.drag.end.story, StoryRef::part(id));
        assert_eq!(s.rev(), rev);
        Ok(())
    }

    #[test]
    fn dark_shape_caption_and_subsequent_typing_keep_readable_color() -> anyhow::Result<()> {
        let mut s = editor_session(Document::from_text("Body"));
        draw(
            &mut s,
            ShapeKind::Rectangle,
            0,
            [190., 200.],
            [90., 136.],
            false,
        )?;
        let shape_selection = s.sel.clone();
        s.run("shape.editText", &json!({"text": "Caption"}))?;
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("caption.docx");
        Storage::default().save(&path, &s.doc, true)?;
        let (mut storage, doc) = Storage::open(&path, std::fs::read(&path)?)?;
        let mut reopened = editor_session(doc);
        reopened.sel = shape_selection;
        reopened.run("select.shapeText", &json!({}))?;
        reopened.run("text.insert", &json!({"text": " continued"}))?;
        let after = dir.path().join("caption-continued.docx");
        storage.save(&after, &reopened.doc, true)?;
        let (_, doc) = Storage::open(&after, std::fs::read(&after)?)?;
        let part = doc
            .parts
            .values()
            .find(|part| part.kind == PartKind::TextBox)
            .expect("shape text part");
        let paragraph = part.blocks[0].as_para().expect("caption paragraph");
        let white = Some(TextColor::explicit(Rgb::WHITE));
        assert_eq!(paragraph.text, "Caption continued");
        assert_eq!(paragraph.mark.color, white);
        assert!(!paragraph.runs.is_empty());
        assert!(paragraph.runs.iter().all(|run| run.props.color == white));
        Ok(())
    }

    #[test]
    fn click_frame_fits_page_and_shift_preserves_square() {
        assert_eq!(
            drawing_frame(
                ShapeKind::TextBox,
                true,
                [200., 290.],
                [200., 290.],
                false,
                [210., 300.]
            ),
            [138., 156., 72., 144.]
        );
        assert_eq!(
            drawing_frame(
                ShapeKind::Rectangle,
                false,
                [20., 180.],
                [90., 192.],
                true,
                [200., 200.]
            ),
            [20., 180., 20., 20.]
        );
    }

    #[test]
    fn invalid_placement_leaves_document_and_selection_unchanged() {
        let mut s = editor_session(Document::from_text("Body"));
        let before = s.sel.clone();
        let rev = s.rev();
        assert!(
            draw(
                &mut s,
                ShapeKind::TextBox,
                34,
                [100., 200.],
                [160., 310.],
                true
            )
            .is_err()
        );
        assert_eq!(s.sel, before);
        assert_eq!(s.rev(), rev);
        assert!(s.doc.parts.is_empty());
    }
    #[test]
    fn read_only_document_refuses_placement_and_shape_text_changes() -> anyhow::Result<()> {
        let mut s = editor_session(Document::from_text("Body"));
        draw(
            &mut s,
            ShapeKind::Rectangle,
            0,
            [190., 200.],
            [90., 136.],
            false,
        )?;
        let at = s.sel.clone();
        s.run("shape.editText", &json!({"text": "Original"}))?;
        let story = s.sel.drag.end.story;
        s.doc.settings.protection = Some("readOnly".into());
        s.sel = at.clone();

        assert!(draw(&mut s, ShapeKind::TextBox, 0, [10., 20.], [80., 60.], false).is_err());
        assert!(s.run("shape.editText", &json!({"text": "Denied"})).is_err());
        assert_eq!(s.sel, at);
        s.run("select.shapeText", &json!({}))?;
        assert_eq!(s.sel.drag.end.story, story);
        assert_eq!(s.doc.plain_text(story), "Original");
        Ok(())
    }
}
