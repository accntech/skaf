//! Commands for drawings picked on the Docs canvas.
use crate::{
    Selection, Session,
    doc::{
        Pos,
        graphic::GraphicKind,
        para::{Anchor, FloatAlign, InlineObject, OBJ, Wrap},
    },
    layout::hit::ObjectHit,
    object_selection,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use skaf_docs_engine::{CmdError, CmdResult, CommandSpec, Registry, cmd::objects::edit_obj};

pub use skaf_docs_engine::cmd::objects::min_size;

pub const MOVE_SELECTION: &str = "arrange.moveSelection";
pub const DISTRIBUTE_SELECTION: &str = "arrange.distribute";
pub const ALIGN_TO_KEY: &str = "arrange.alignToKey";
pub const MATCH_SIZE: &str = "arrange.matchSize";
pub const MATCH_POSITION: &str = "arrange.matchPosition";
pub const MATCH_ROTATION: &str = "arrange.matchRotation";
pub const MATCH_FLIP: &str = "arrange.matchFlip";
pub const MATCH_STYLE: &str = "arrange.matchStyle";
pub const LOCK_POSITION: &str = "arrange.lockPosition";
pub const DELETE_SELECTION: &str = "edit.deleteDrawings";
const LOCK_BOOKMARK: &str = "_SkafPositionLock_";

#[derive(Clone, Serialize, Deserialize)]
pub struct MoveDrawing {
    pub pos: Pos,
    pub source_page: usize,
    pub page: usize,
    pub x: f32,
    pub y: f32,
}

pub(crate) fn install(commands: &mut Vec<CommandSpec>) {
    // Compose the lock check with the engine's existing geometry guards.
    macro_rules! guard_positions {
        ($spec:ident, $($id:literal),+ $(,)?) => {
            $spec.enabled = match $spec.id {
                $($id => |s| lock_refusal(s).or_else(|| engine_refusal($id, s)),)+
                _ => continue,
            };
        };
    }
    for spec in commands.iter_mut() {
        if spec.id == "arrange.bounds" {
            spec.enabled = bounds_refusal;
            spec.run = arrange_bounds;
            spec.params = r#"{"width"?: pt, "height"?: pt, "x"?: pt, "y"?: pt, "page"?: n, "to"?: Pos, "lockAspect"?: bool} (page coordinates float the drawing. With a chart, lockAspect scales both dimensions when only one is given.)"#;
            continue;
        }
        if spec.id == "arrange.wrap" {
            spec.enabled = |s| {
                lock_refusal(s).or_else(|| {
                    if s.member.is_none() && chart_selected(s) {
                        None
                    } else {
                        engine_refusal("arrange.wrap", s)
                    }
                })
            };
            continue;
        }
        if spec.id == "arrange.align" {
            spec.enabled = align_refusal;
            spec.run = align_drawings;
            spec.params =
                r#"{"value":"left|center|right|top|middle|bottom", "target"?:"margins|selection"}"#;
            continue;
        }
        guard_positions!(
            spec,
            "arrange.nudge",
            "arrange.position",
            "arrange.group",
            "arrange.ungroup",
            "arrange.bringForward",
            "arrange.sendBackward",
            "arrange.rotation",
            "arrange.rotate",
            "arrange.moveWithText",
            "picture.crop",
            "picture.change",
            "picture.size",
            "shape.size",
            "shape.rotation",
        );
    }
    commands.push(CommandSpec::new(
        MOVE_SELECTION,
        "Move drawings",
        "Layout › Arrange",
        move_drawings,
    ));
    commands.push(
        CommandSpec::new(
            DISTRIBUTE_SELECTION,
            "Distribute drawings",
            "Layout › Arrange",
            distribute_drawings,
        )
        .params(r#"{"axis":"horizontal|vertical"}"#)
        .when(distribute_refusal),
    );
    commands.push(
        CommandSpec::new(
            ALIGN_TO_KEY,
            "Align to key object",
            "Layout › Arrange",
            align_to_key,
        )
        .params(r#"{"value":"left|center|right|top|middle|bottom", "key":Pos}"#)
        .when(|s| {
            (s.also_selected.is_empty() || !whole_drawing_selected(s))
                .then_some("Select at least two drawings to align to a key object.")
        }),
    );
    commands.push(
        CommandSpec::new(
            MATCH_SIZE,
            "Match key object size",
            "Layout › Arrange",
            match_size,
        )
        .params(r#"{"axis":"width|height|both", "key":Pos}"#)
        .when(|s| {
            (s.also_selected.is_empty() || !whole_drawing_selected(s))
                .then_some("Select at least two drawings to match their size.")
        }),
    );
    commands.push(
        CommandSpec::new(
            MATCH_POSITION,
            "Match key object position",
            "Layout › Arrange",
            match_position,
        )
        .params(r#"{"axis":"x|y|both", "key":Pos}"#)
        .when(|s| {
            (s.also_selected.is_empty() || !whole_drawing_selected(s))
                .then_some("Select at least two drawings to match their position.")
        }),
    );
    commands.push(
        CommandSpec::new(
            MATCH_ROTATION,
            "Match key object rotation",
            "Layout › Arrange",
            match_rotation,
        )
        .params(r#"{"key":Pos}"#)
        .when(|s| {
            (s.also_selected.is_empty() || !whole_drawing_selected(s))
                .then_some("Select at least two drawings to match their rotation.")
        }),
    );
    commands.push(
        CommandSpec::new(
            MATCH_FLIP,
            "Match key object flip",
            "Layout › Arrange",
            match_flip,
        )
        .params(r#"{"axis":"horizontal|vertical|both", "key":Pos}"#)
        .when(|s| {
            (s.also_selected.is_empty() || !whole_drawing_selected(s))
                .then_some("Select at least two drawings to match their flips.")
        }),
    );
    commands.push(
        CommandSpec::new(
            MATCH_STYLE,
            "Match key object style",
            "Layout › Arrange",
            match_style,
        )
        .params(r#"{"key":Pos}"#)
        .when(|s| {
            (s.also_selected.is_empty() || !whole_drawing_selected(s))
                .then_some("Select at least two drawings to match their style.")
        }),
    );
    commands.push(CommandSpec::new(
        LOCK_POSITION,
        "Lock drawing position",
        "Layout › Arrange",
        lock_positions,
    ));
    commands.push(
        CommandSpec::new(
            DELETE_SELECTION,
            "Delete drawings",
            "Editing",
            delete_drawings,
        )
        .when(|s| (!whole_drawing_selected(s)).then_some("Select drawings to delete.")),
    );
}

pub fn selection(session: &Session) -> Vec<Pos> {
    let Some((primary, _)) = object_selection(session) else {
        return Vec::new();
    };
    std::iter::once(primary)
        .chain(session.also_selected.iter().cloned())
        .collect()
}

pub fn contains(session: &Session, pos: &Pos) -> bool {
    object_selection(session)
        .is_some_and(|(primary, _)| primary == *pos || session.also_selected.contains(pos))
}

pub fn whole_drawing_selected(session: &Session) -> bool {
    session.member.is_none() && object_selection(session).is_some()
}

fn object<'a>(session: &'a Session, pos: &Pos) -> Option<&'a InlineObject> {
    session
        .doc
        .para_at(pos)?
        .object_at(pos.off)
        .filter(|o| o.is_drawing())
}

/// Hidden bookmarks travel with the document through text edits and Word saves.
/// A matching pair must enclose just this drawing, so an orphan is never a lock.
fn lock_marks(session: &Session, pos: &Pos) -> Option<(usize, usize)> {
    let paragraph = session.doc.para_at(pos)?;
    let mut start = None;
    let mut name = None;
    for (off, object) in paragraph.objects_with_offsets() {
        if off == pos.off {
            continue;
        }
        match object {
            InlineObject::BookmarkStart { name: current } if current.starts_with(LOCK_BOOKMARK) => {
                if off > pos.off {
                    return None;
                }
                start = Some(off);
                name = Some(current);
            }
            InlineObject::BookmarkEnd { name: current } if name == Some(current) => {
                if off > pos.off {
                    return Some((start?, off));
                }
                start = None;
                name = None;
            }
            drawing if drawing.is_drawing() => {
                if off > pos.off {
                    return None;
                }
                start = None;
                name = None;
            }
            _ => {}
        }
    }
    None
}

pub fn is_locked(session: &Session, pos: &Pos) -> bool {
    object(session, pos).is_some() && lock_marks(session, pos).is_some()
}

fn engine_command(id: &str) -> Result<&'static CommandSpec, CmdError> {
    static ENGINE: std::sync::LazyLock<Registry> =
        std::sync::LazyLock::new(skaf_docs_engine::cmd::registry);
    ENGINE.get(id).ok_or_else(|| CmdError::Unknown(id.into()))
}

fn engine_refusal(id: &str, session: &Session) -> Option<&'static str> {
    engine_command(id).map_or(Some("The drawing command is unavailable."), |command| {
        (command.enabled)(session)
    })
}

fn lock_refusal(session: &Session) -> Option<&'static str> {
    let picked = selection(session);
    let locked = if picked.is_empty() {
        skaf_docs_engine::cmd::objects::selected_or_text_box(session)
            .is_some_and(|(pos, _)| is_locked(session, &pos))
    } else {
        picked.iter().any(|pos| is_locked(session, pos))
    };
    locked.then_some("Unlock the drawing before changing its position or size.")
}

fn chart(object: &InlineObject) -> bool {
    matches!(object, InlineObject::Graphic { graphic, .. } if graphic.kind == GraphicKind::Chart)
}

fn movable_object(object: &InlineObject) -> bool {
    chart(object) || !matches!(object, InlineObject::Graphic { .. })
}

fn chart_selected(session: &Session) -> bool {
    object_selection(session).is_some_and(|(_, object)| chart(object))
}

fn bounds_refusal(session: &Session) -> Option<&'static str> {
    lock_refusal(session).or_else(|| {
        if chart_selected(session) {
            None
        } else {
            engine_refusal("arrange.bounds", session)
        }
    })
}

fn arrange_bounds(session: &mut Session, params: &Value) -> CmdResult {
    let chart_frame = object_selection(session)
        .filter(|(_, object)| chart(object))
        .and_then(|(_, object)| object.frame());
    let width = params["width"].as_f64().map(|v| v as f32);
    let height = params["height"].as_f64().map(|v| v as f32);
    let resize_chart = chart_frame.is_some() && (width.is_some() || height.is_some());
    let mut adjusted;
    let params = if let Some((w, h, _)) = chart_frame
        && params["lockAspect"].as_bool() == Some(true)
        && w > 0.
        && h > 0.
        && width.is_some() != height.is_some()
    {
        let ratio = w / h;
        let (width, height) = width.map_or_else(
            || (height.unwrap_or(h) * ratio, height.unwrap_or(h)),
            |width| (width, width / ratio),
        );
        let (width, height) = skaf_docs_engine::cmd::objects::fit_size(width, height, true);
        adjusted = params.clone();
        adjusted["width"] = json!(width);
        adjusted["height"] = json!(height);
        &adjusted
    } else {
        params
    };
    let result = (engine_command("arrange.bounds")?.run)(session, params)?;
    // Imported items scale with their frame. Rebuilding would discard their original styling.
    // Keep the model identity so resizing a native chart does not close its open data grid.
    if resize_chart
        && let Some((pos, InlineObject::Graphic { graphic, .. })) = object_selection(session)
        && (graphic.source.is_none() || graphic.items.is_empty())
        && let Some(model) = graphic.chart.clone()
    {
        let theme = session.doc.settings.theme_colors.clone();
        edit_obj(session, &pos, |obj| {
            skaf_docs_engine::cmd::chart::redraw(obj, &theme);
            if let InlineObject::Graphic { graphic, .. } = obj {
                std::sync::Arc::make_mut(graphic).chart = Some(model.clone());
            }
        })?;
    }
    Ok(result)
}

pub fn can_move(session: &Session, positions: &[Pos]) -> bool {
    !positions.is_empty()
        && positions.iter().all(|pos| {
            pos.path.depth() == 0
                && match pos.story {
                    crate::doc::StoryRef::Body => true,
                    crate::doc::StoryRef(Some(id)) => {
                        session.doc.parts.get(&id).is_some_and(|part| {
                            matches!(
                                part.kind,
                                crate::doc::PartKind::Header | crate::doc::PartKind::Footer
                            )
                        })
                    }
                }
                && object(session, pos).is_some_and(movable_object)
                && !is_locked(session, pos)
        })
}

fn select(session: &mut Session, pos: Pos) {
    let focus = Pos {
        off: pos.off + OBJ.len_utf8(),
        ..pos.clone()
    };
    session.set_selection(Selection::new(pos, focus));
}

fn same_paragraph(a: &Pos, b: &Pos) -> bool {
    a.story == b.story && a.path == b.path
}

fn align_refusal(session: &Session) -> Option<&'static str> {
    lock_refusal(session)
        .or_else(|| engine_refusal("arrange.align", session))
        .or_else(|| {
            session
                .also_selected
                .iter()
                .any(|pos| {
                    object(session, pos).is_none_or(|o| matches!(o, InlineObject::Graphic { .. }))
                })
                .then_some("Every selected drawing must support alignment.")
        })
}

pub fn can_align_vertically(session: &Session) -> bool {
    whole_drawing_selected(session) && can_move(session, &selection(session))
}

fn can_arrange_together(session: &Session, positions: &[Pos]) -> bool {
    session.member.is_none()
        && can_move(session, positions)
        && positions.iter().all(|pos| pos.story == positions[0].story)
}

pub fn can_align_to_selection(session: &Session) -> bool {
    let positions = selection(session);
    positions.len() >= 2 && can_arrange_together(session, &positions)
}

pub fn can_align_to_key(session: &Session, key: &Pos) -> bool {
    if !whole_drawing_selected(session) || !contains(session, key) || object(session, key).is_none()
    {
        return false;
    }
    let peers: Vec<_> = selection(session)
        .into_iter()
        .filter(|pos| pos != key)
        .collect();
    can_move(session, &peers) && peers.iter().all(|pos| pos.story == key.story)
}

fn alignment(value: Option<&str>) -> (bool, FloatAlign) {
    let horizontal = !matches!(value, Some("top" | "middle" | "bottom"));
    let align = match value {
        Some("left" | "top") => FloatAlign::Start,
        Some("right" | "bottom") => FloatAlign::End,
        _ => FloatAlign::Center,
    };
    (horizontal, align)
}

fn align_drawings(session: &mut Session, params: &Value) -> CmdResult {
    let positions = selection(session);
    let (horizontal, align) = alignment(params["value"].as_str());
    let vertical = !horizontal;
    let to_selection = params["target"].as_str() == Some("selection");
    if !to_selection && !vertical && positions.len() < 2 {
        return (engine_command("arrange.align")?.run)(session, params);
    }
    if to_selection {
        return align_to_selection(session, &positions, horizontal, align);
    }
    if vertical && !can_align_vertically(session) {
        return Err(CmdError::Disabled(
            "Select movable drawings anchored in the page body, header, or footer.".into(),
        ));
    }
    let layout = vertical.then(|| session.layout());
    for pos in &positions {
        let inline_x = if let Some(layout) = &layout
            && object(session, pos).is_some_and(|o| !o.is_floating())
        {
            // Inline positions come from the text layout, so keep their visible x when floating them.
            Some(
                layout
                    .object(pos, session.page_hint)
                    .ok_or_else(|| {
                        CmdError::Disabled(
                            "Show the selected inline drawing before aligning it.".into(),
                        )
                    })?
                    .rect
                    .x,
            )
        } else {
            None
        };
        let paragraph = session.doc.para_mut(pos.story, &pos.path)?;
        let float = paragraph
            .object_at_mut(pos.off)
            .and_then(InlineObject::float_mut)
            .ok_or_else(|| CmdError::Failed("The selected drawing changed.".into()))?;
        if float.wrap == Wrap::Inline {
            float.wrap = Wrap::Square;
            if float.dist == 0. {
                float.dist = 9.;
            }
        }
        if let Some(x) = inline_x {
            float.h_rel = Anchor::Page;
            float.h_align = None;
            float.x = x;
        }
        // Resolve alignment in layout so relative-sized drawings use their displayed dimensions.
        if vertical {
            float.v_rel = Anchor::Margin;
            float.v_align = Some(align);
            float.y = 0.;
        } else {
            float.h_rel = Anchor::Margin;
            float.h_align = Some(align);
            float.x = 0.;
        }
        paragraph.touch();
    }
    Ok(json!({"alsoSelected": &positions[1..]}))
}

fn align_to_selection(
    session: &mut Session,
    positions: &[Pos],
    horizontal: bool,
    align: FloatAlign,
) -> CmdResult {
    if positions.len() < 2 || !can_arrange_together(session, positions) {
        return Err(CmdError::Disabled(
            "Select at least two movable drawings to align to the selection.".into(),
        ));
    }
    let hits = same_page_hits(session, positions)?;
    let (start, end) = hits.iter().map(|hit| frame_interval(hit, horizontal)).fold(
        (f32::INFINITY, f32::NEG_INFINITY),
        |(start, end), (left, right)| (start.min(left), end.max(right)),
    );
    let target = alignment_point((start, end), align);
    let moves = hits
        .into_iter()
        .map(|hit| {
            let shift = target - alignment_point(frame_interval(&hit, horizontal), align);
            (hit, shift)
        })
        .collect();
    shift_drawings_on_page(session, horizontal, moves)?;
    Ok(json!({"alsoSelected": &positions[1..]}))
}

fn alignment_point((start, end): (f32, f32), align: FloatAlign) -> f32 {
    match align {
        FloatAlign::Start => start,
        FloatAlign::End => end,
        _ => (start + end) / 2.,
    }
}

fn selected_key(session: &Session, params: &Value) -> Result<Pos, CmdError> {
    let key = skaf_docs_engine::cmd::parse_pos(&params["key"]).ok_or_else(|| {
        CmdError::Params("Choose a key object from the selected drawings.".into())
    })?;
    if !can_align_to_key(session, &key) {
        return Err(CmdError::Disabled(
            "Choose a selected key object and unlock any other selected drawings.".into(),
        ));
    }
    Ok(key)
}

fn align_to_key(session: &mut Session, params: &Value) -> CmdResult {
    let key = selected_key(session, params)?;
    let (horizontal, align) = alignment(params["value"].as_str());
    let positions = selection(session);
    let hits = same_page_hits(session, &positions)?;
    let original = hits
        .iter()
        .find(|hit| hit.pos() == key)
        .cloned()
        .ok_or_else(|| {
            CmdError::Disabled("The key object must be among the selected drawings.".into())
        })?;
    let target = alignment_point(frame_interval(&original, horizontal), align);
    let moves: Vec<_> = hits
        .into_iter()
        .filter(|hit| hit.pos() != key)
        .map(|hit| {
            let shift = target - alignment_point(frame_interval(&hit, horizontal), align);
            (hit, shift)
        })
        .collect();
    if moves.iter().any(|(_, shift)| shift.abs() > 0.01) {
        shift_drawings_on_page(session, horizontal, moves)?;
        let layout = layout_with_fixed_key(session, &key, &original)?;
        if positions.iter().filter(|pos| **pos != key).any(|pos| {
            layout.object(pos, original.page).is_none_or(|hit| {
                hit.page != original.page
                    || (alignment_point(frame_interval(&hit, horizontal), align) - target).abs()
                        > 0.05
            })
        }) {
            return Err(CmdError::Disabled(
                "The selected drawings cannot align to this key on the current page.".into(),
            ));
        }
    }
    Ok(json!({"alsoSelected": &positions[1..]}))
}

fn match_size(session: &mut Session, params: &Value) -> CmdResult {
    let key = selected_key(session, params)?;
    let (match_width, match_height) = match params["axis"].as_str() {
        Some("width") => (true, false),
        Some("height") => (false, true),
        Some("both") => (true, true),
        _ => return Err(CmdError::Params("Choose width, height, or both.".into())),
    };
    let positions = selection(session);
    let hits = selected_hits(session, &positions)?;
    let original = hits.iter().find(|hit| hit.pos() == key).ok_or_else(|| {
        CmdError::Disabled("The key object must be among the selected drawings.".into())
    })?;
    let peers: Vec<_> = hits
        .iter()
        .filter(|hit| hit.pos() != key)
        .map(|hit| {
            let width = if match_width {
                original.rect.w
            } else {
                hit.rect.w
            };
            let height = if match_height {
                original.rect.h
            } else {
                hit.rect.h
            };
            (hit, width, height)
        })
        .collect();
    let selection = session.sel.clone();
    let mut resized = false;
    for &(hit, width, height) in &peers {
        let width = ((width - hit.rect.w).abs() > 0.05).then_some(width);
        let height = ((height - hit.rect.h).abs() > 0.05).then_some(height);
        if width.is_some() || height.is_some() {
            // Run the engine's resize routine inside this command's single undo transaction.
            select(session, hit.pos());
            arrange_bounds(session, &json!({"width":width,"height":height}))?;
            resized = true;
        }
    }
    if resized {
        session.set_selection(selection);
        let layout = layout_with_fixed_key(session, &key, original)?;
        if peers.iter().any(|(hit, width, height)| {
            layout.object(&hit.pos(), hit.page).is_none_or(|current| {
                (current.rect.w - width).abs() > 0.05 || (current.rect.h - height).abs() > 0.05
            })
        }) {
            return Err(CmdError::Disabled(
                "The selected drawings cannot match that size exactly.".into(),
            ));
        }
    }
    Ok(json!({"alsoSelected": &positions[1..]}))
}

fn match_position(session: &mut Session, params: &Value) -> CmdResult {
    let key = selected_key(session, params)?;
    let (match_x, match_y) = match params["axis"].as_str() {
        Some("x") => (true, false),
        Some("y") => (false, true),
        Some("both") => (true, true),
        _ => return Err(CmdError::Params("Choose X, Y, or both.".into())),
    };
    let positions = selection(session);
    let hits = selected_hits(session, &positions)?;
    let original = hits.iter().find(|hit| hit.pos() == key).ok_or_else(|| {
        CmdError::Disabled("The key object must be among the selected drawings.".into())
    })?;
    let targets: Vec<_> = hits
        .iter()
        .filter(|hit| hit.pos() != key)
        .map(|hit| {
            let x = if match_x { original.rect.x } else { hit.rect.x };
            let y = if match_y { original.rect.y } else { hit.rect.y };
            let moved_x = (x - hit.rect.x).abs() > 0.01;
            let moved_y = (y - hit.rect.y).abs() > 0.01;
            (hit, x, y, moved_x, moved_y)
        })
        .collect();
    if targets
        .iter()
        .any(|(_, _, _, moved_x, moved_y)| *moved_x || *moved_y)
    {
        for &(hit, x, y, moved_x, moved_y) in &targets {
            let inline = !hit.floating();
            let x = (moved_x || inline).then_some(x);
            let y = (moved_y || inline).then_some(y);
            if x.is_some() || y.is_some() {
                place_drawing(session, hit, x, y)?;
            }
        }
        let layout = layout_with_fixed_key(session, &key, original)?;
        if targets.into_iter().any(|(hit, x, y, _, _)| {
            let mut expected = (*hit).clone();
            expected.rect.x = x;
            expected.rect.y = y;
            layout
                .object(&hit.pos(), hit.page)
                .is_none_or(|current| !same_frame(&expected, &current))
        }) {
            return Err(CmdError::Disabled(
                "The selected drawings cannot match the key object's position.".into(),
            ));
        }
    }
    Ok(json!({"alsoSelected": &positions[1..]}))
}

fn match_rotation(session: &mut Session, params: &Value) -> CmdResult {
    match_orientation(session, params, OrientationMatch::Rotation)
}

fn match_flip(session: &mut Session, params: &Value) -> CmdResult {
    let (horizontal, vertical) = match params["axis"].as_str() {
        Some("horizontal") => (true, false),
        Some("vertical") => (false, true),
        Some("both") => (true, true),
        _ => {
            return Err(CmdError::Params(
                "Choose horizontal, vertical, or both.".into(),
            ));
        }
    };
    match_orientation(
        session,
        params,
        OrientationMatch::Flips {
            horizontal,
            vertical,
        },
    )
}

enum OrientationMatch {
    Rotation,
    Flips { horizontal: bool, vertical: bool },
}

fn match_orientation(session: &mut Session, params: &Value, mode: OrientationMatch) -> CmdResult {
    let key = selected_key(session, params)?;
    let positions = selection(session);
    let hits = selected_hits(session, &positions)?;
    let original = hits.iter().find(|hit| hit.pos() == key).ok_or_else(|| {
        CmdError::Disabled("The key object must be among the selected drawings.".into())
    })?;
    let targets = || {
        hits.iter().map(|hit| {
            let mut spin = hit.spin;
            match mode {
                OrientationMatch::Rotation => spin.deg = original.spin.deg,
                OrientationMatch::Flips {
                    horizontal,
                    vertical,
                } => {
                    spin = crate::doc::geom::Spin::new(
                        spin.deg,
                        if horizontal {
                            original.spin.flip_h()
                        } else {
                            spin.flip_h()
                        },
                        if vertical {
                            original.spin.flip_v()
                        } else {
                            spin.flip_v()
                        },
                    );
                }
            }
            (hit, spin)
        })
    };
    let mut changed = false;
    for (hit, spin) in targets().filter(|(hit, spin)| hit.spin != *spin) {
        edit_obj(session, &hit.pos(), |object| {
            if let Some(float) = object.float_mut() {
                match mode {
                    OrientationMatch::Rotation => {
                        let mut current = float.spin();
                        current.deg = spin.deg;
                        float.set_spin(current);
                    }
                    OrientationMatch::Flips {
                        horizontal,
                        vertical,
                    } => {
                        // Keep imported rotation and line clearance when matching mirroring.
                        if horizontal {
                            float.flip_h = spin.flip_h();
                        }
                        if vertical {
                            float.flip_v = spin.flip_v();
                        }
                    }
                }
            }
        })?;
        changed = true;
    }
    if changed {
        let layout = layout_with_fixed_key(session, &key, original)?;
        if targets().any(|(hit, spin)| {
            layout
                .object(&hit.pos(), hit.page)
                .is_none_or(|current| current.spin != spin)
        }) {
            let property = match mode {
                OrientationMatch::Rotation => "rotation",
                OrientationMatch::Flips { .. } => "flips",
            };
            return Err(CmdError::Disabled(format!(
                "The selected drawings cannot match the key object's {property}."
            )));
        }
    }
    Ok(json!({"alsoSelected": &positions[1..]}))
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum StyleFamily {
    Shape,
    Canvas,
    Picture,
}

fn style_family(drawing: &InlineObject) -> Option<StyleFamily> {
    match drawing {
        InlineObject::Shape { .. } => Some(StyleFamily::Shape),
        InlineObject::Group {
            canvas: Some(_), ..
        } => Some(StyleFamily::Canvas),
        InlineObject::Image { .. } => Some(StyleFamily::Picture),
        _ => None,
    }
}

pub fn can_match_style(session: &Session, key: &Pos) -> bool {
    can_align_to_key(session, key)
        && object(session, key)
            .and_then(style_family)
            .is_some_and(|family| {
                selection(session)
                    .iter()
                    .all(|pos| object(session, pos).and_then(style_family) == Some(family))
            })
}

fn match_style(session: &mut Session, params: &Value) -> CmdResult {
    let key = selected_key(session, params)?;
    let incompatible = || {
        CmdError::Disabled(
            "Select only pictures, only shapes or text boxes, or only drawing canvases.".into(),
        )
    };
    if !can_match_style(session, &key) {
        return Err(incompatible());
    }
    let positions = selection(session);
    let peers = positions.iter().filter(|pos| **pos != key);
    match object(session, &key) {
        Some(
            key_object @ InlineObject::Shape {
                fill,
                stroke,
                stroke_width,
                effects,
                extra,
                ..
            },
        ) => {
            let (key_fill, key_stroke, key_width, key_effects) =
                (fill.clone(), *stroke, *stroke_width, *effects);
            let (key_dash, key_compound, key_cap, key_outline) = (
                extra.dash.clone(),
                extra.compound,
                extra.cap,
                extra.outline_fill.clone(),
            );
            let key_arrows = crate::doc::connector::supports_arrows(key_object).then_some((
                extra.arrow_start,
                extra.arrow_end,
                extra.start_style,
                extra.end_style,
            ));
            for pos in peers {
                edit_obj(session, pos, |drawing| {
                    let can_arrow = crate::doc::connector::supports_arrows(drawing);
                    if let InlineObject::Shape {
                        fill,
                        stroke,
                        stroke_width,
                        effects,
                        float,
                        extra,
                        ..
                    } = drawing
                    {
                        fill.clone_from(&key_fill);
                        *stroke = key_stroke;
                        *stroke_width = key_width;
                        extra.dash.clone_from(&key_dash);
                        extra.compound = key_compound;
                        extra.cap = key_cap;
                        extra.outline_fill.clone_from(&key_outline);
                        if can_arrow && let Some((start, end, start_style, end_style)) = key_arrows
                        {
                            extra.arrow_start = start;
                            extra.arrow_end = end;
                            extra.start_style = start_style;
                            extra.end_style = end_style;
                        }
                        if *effects != key_effects {
                            *effects = key_effects;
                            float.effect = key_effects.extent();
                        }
                    }
                })?;
            }
        }
        Some(InlineObject::Group {
            canvas: Some(style),
            ..
        }) => {
            let key_style = style.clone();
            for pos in peers {
                edit_obj(session, pos, |drawing| {
                    if let InlineObject::Group {
                        canvas: Some(style),
                        ..
                    } = drawing
                    {
                        style.clone_from(&key_style);
                    }
                })?;
            }
        }
        Some(InlineObject::Image { .. }) => {
            crate::picture_appearance::match_looks(session, &key, peers)?;
        }
        _ => return Err(incompatible()),
    }
    Ok(json!({"alsoSelected": &positions[1..]}))
}

fn layout_with_fixed_key(
    session: &mut Session,
    key: &Pos,
    original: &ObjectHit,
) -> Result<std::sync::Arc<crate::layout::DocLayout>, CmdError> {
    let mut layout = arranged_layout(session);
    let key_stayed = |layout: &crate::layout::DocLayout| {
        layout
            .object(key, original.page)
            .is_some_and(|hit| same_frame(original, &hit))
    };
    if !key_stayed(&layout) && !original.floating() && can_move(session, std::slice::from_ref(key))
    {
        // A change to a peer can shift an inline key as the surrounding text reflows.
        place_drawing(
            session,
            original,
            Some(original.rect.x),
            Some(original.rect.y),
        )?;
        layout = arranged_layout(session);
    }
    if !key_stayed(&layout) {
        return Err(CmdError::Disabled(
            "The page reflows when these drawings change, so the key object cannot stay in place."
                .into(),
        ));
    }
    Ok(layout)
}

fn arranged_layout(session: &mut Session) -> std::sync::Arc<crate::layout::DocLayout> {
    session.touch();
    // Validate after glued connectors settle, as the command registry does after edits.
    if skaf_docs_engine::cmd::connectors::reroute(session) {
        session.touch();
    }
    session.layout()
}

fn same_frame(original: &ObjectHit, current: &ObjectHit) -> bool {
    let a = original.bounds();
    let b = current.bounds();
    original.page == current.page
        && original.spin == current.spin
        && [
            a.x - b.x,
            a.y - b.y,
            a.w - b.w,
            a.h - b.h,
            original.rect.w - current.rect.w,
            original.rect.h - current.rect.h,
        ]
        .into_iter()
        .all(|delta| delta.abs() <= 0.05)
}

fn selected_hits(session: &mut Session, positions: &[Pos]) -> Result<Vec<ObjectHit>, CmdError> {
    let layout = session.layout();
    positions
        .iter()
        .map(|pos| {
            layout
                .object(pos, session.page_hint)
                .ok_or_else(|| CmdError::Disabled("Every selected drawing must be visible.".into()))
        })
        .collect()
}

fn same_page_hits(session: &mut Session, positions: &[Pos]) -> Result<Vec<ObjectHit>, CmdError> {
    let hits = selected_hits(session, positions)?;
    if let Some(first) = hits.first()
        && hits.iter().any(|hit| hit.page != first.page)
    {
        return Err(CmdError::Disabled(
            "Select drawings on the same page.".into(),
        ));
    }
    Ok(hits)
}

fn frame_interval(hit: &ObjectHit, horizontal: bool) -> (f32, f32) {
    let bounds = hit.bounds();
    if horizontal {
        (bounds.x, bounds.right())
    } else {
        (bounds.y, bounds.bottom())
    }
}

fn distribute_refusal(session: &Session) -> Option<&'static str> {
    let positions = selection(session);
    if positions.len() < 3 {
        return Some("Select at least three drawings to distribute.");
    }
    lock_refusal(session).or_else(|| {
        (!can_arrange_together(session, &positions))
            .then_some("Select movable drawings in the same part of the document.")
    })
}

fn distribute_drawings(session: &mut Session, params: &Value) -> CmdResult {
    let horizontal = match params["axis"].as_str() {
        Some("horizontal") => true,
        Some("vertical") => false,
        _ => {
            return Err(CmdError::Params(
                "Choose horizontal or vertical distribution.".into(),
            ));
        }
    };
    let positions = selection(session);
    let mut items: Vec<_> = same_page_hits(session, &positions)?
        .into_iter()
        .map(|hit| {
            let (start, end) = frame_interval(&hit, horizontal);
            (start, end, hit)
        })
        .collect();
    items.sort_by(|a, b| a.0.total_cmp(&b.0).then_with(|| a.1.total_cmp(&b.1)));
    let last = items.len() - 1;
    let middle_size: f32 = items[1..last]
        .iter()
        .map(|(start, end, _)| end - start)
        .sum();
    let room = items[last].0 - items[0].1;
    let gap = (room - middle_size) / last as f32;
    if gap < -0.01 {
        return Err(CmdError::Disabled(
            "Move the outer drawings farther apart to make room for even spacing.".into(),
        ));
    }
    let mut edge = items[0].1;
    let mut shifts = vec![0.; items.len()];
    for (shift, (start, end, _)) in shifts[1..last].iter_mut().zip(&items[1..last]) {
        *shift = edge + gap - start;
        edge += gap + end - start;
    }
    let moves = items
        .into_iter()
        .zip(shifts)
        .map(|((_, _, hit), shift)| (hit, shift))
        .collect();
    shift_drawings_on_page(session, horizontal, moves)?;
    Ok(json!({"alsoSelected": &positions[1..]}))
}

fn shift_drawings_on_page(
    session: &mut Session,
    horizontal: bool,
    moves: Vec<(ObjectHit, f32)>,
) -> Result<(), CmdError> {
    if moves.iter().all(|(_, shift)| shift.abs() <= 0.01) {
        return Ok(());
    }
    for (hit, shift) in moves {
        // Once inline drawings leave the flow, keep even stationary reference frames in place.
        if hit.floating() && shift.abs() <= 0.01 {
            continue;
        }
        let inline = !hit.floating();
        let x = (horizontal || inline).then_some(hit.rect.x + if horizontal { shift } else { 0. });
        let y = (!horizontal || inline).then_some(hit.rect.y + if horizontal { 0. } else { shift });
        place_drawing(session, &hit, x, y)?;
    }
    Ok(())
}

fn place_drawing(
    session: &mut Session,
    hit: &ObjectHit,
    x: Option<f32>,
    y: Option<f32>,
) -> Result<(), CmdError> {
    let paragraph = session.doc.para_mut(hit.story, &hit.path)?;
    let float = paragraph
        .object_at_mut(hit.off)
        .and_then(InlineObject::float_mut)
        .ok_or_else(|| CmdError::Failed("The selected drawing changed.".into()))?;
    if !hit.floating() {
        float.wrap = Wrap::Square;
        if float.dist == 0. {
            float.dist = 9.;
        }
    }
    if let Some(x) = x {
        float.h_rel = Anchor::Page;
        float.h_align = None;
        float.x = x;
    }
    if let Some(y) = y {
        float.v_rel = Anchor::Page;
        float.v_align = None;
        float.y = y;
    }
    paragraph.touch();
    Ok(())
}

fn delete_drawings(session: &mut Session, params: &Value) -> CmdResult {
    let mut targets = std::collections::BTreeSet::new();
    for pos in selection(session) {
        if object(session, &pos).is_none() {
            return Err(CmdError::Failed("The selected drawing changed.".into()));
        }
        // Remove the private lock markers with the drawing. Text between the markers stays.
        if let Some((start, end)) = lock_marks(session, &pos) {
            targets.insert(Pos {
                off: start,
                ..pos.clone()
            });
            targets.insert(Pos {
                off: end,
                ..pos.clone()
            });
        }
        targets.insert(pos);
    }
    let delete = engine_command("text.delete")?.run;
    // Later anchors are removed first so earlier drawing and bookmark offsets remain valid.
    for pos in targets.into_iter().rev() {
        select(session, pos);
        delete(session, params)?;
    }
    skaf_docs_engine::cmd::sel_result(session)
}

fn move_drawings(session: &mut Session, params: &Value) -> CmdResult {
    let moves: Vec<MoveDrawing> = serde_json::from_value(params["moves"].clone())
        .map_err(|_| CmdError::Params("Expected drawing positions and destinations.".into()))?;
    let mut positions: Vec<_> = moves.iter().map(|change| change.pos.clone()).collect();
    let distinct: std::collections::BTreeSet<_> = positions.iter().collect();
    if positions.len() < 2 || distinct.len() != positions.len() || !can_move(session, &positions) {
        return Err(CmdError::Disabled(
            "Select two or more movable drawings.".into(),
        ));
    }
    let len = OBJ.len_utf8();
    for (index, change) in moves.iter().enumerate() {
        let old = positions[index].clone();
        // Resolve against the original page, including repeated headers and footers.
        select(session, old.clone());
        session.page_hint = change.source_page;
        if let Some(reason) = bounds_refusal(session) {
            return Err(CmdError::Disabled(reason.into()));
        }
        let result = arrange_bounds(
            session,
            &json!({"page":change.page,"x":change.x,"y":change.y}),
        )?;
        let new = skaf_docs_engine::cmd::parse_pos(&result["pos"])
            .ok_or_else(|| CmdError::Failed("The moved drawing position was lost.".into()))?;
        if old != new {
            for (other, pos) in positions.iter_mut().enumerate() {
                if other == index {
                    continue;
                }
                if same_paragraph(pos, &old) && pos.off > old.off {
                    pos.off -= len;
                }
                if same_paragraph(pos, &new) && pos.off >= new.off {
                    pos.off += len;
                }
            }
            positions[index] = new;
        }
    }
    session.page_hint = moves[0].page;
    finish(session, positions)
}

fn lock_positions(session: &mut Session, params: &Value) -> CmdResult {
    let locked = params["locked"]
        .as_bool()
        .ok_or_else(|| CmdError::Params("Expected a lock state.".into()))?;
    let mut positions = selection(session);
    if positions.is_empty() || positions.iter().any(|pos| object(session, pos).is_none()) {
        return Err(CmdError::Disabled(
            "Select drawings to lock or unlock.".into(),
        ));
    }
    let len = OBJ.len_utf8();
    let mut bookmark = if locked { highest_bookmark(session) } else { 0 };
    for index in 0..positions.len() {
        let at = positions[index].clone();
        if let Some((start, end)) = lock_marks(session, &at) {
            if locked {
                continue;
            }
            let paragraph = session.doc.para_mut(at.story, &at.path)?;
            paragraph.delete(end, end + len)?;
            paragraph.delete(start, start + len)?;
            for pos in &mut positions {
                if same_paragraph(pos, &at) {
                    pos.off -= len * (usize::from(pos.off > end) + usize::from(pos.off > start));
                }
            }
        } else if locked {
            bookmark = bookmark.checked_add(1).ok_or_else(|| {
                CmdError::Failed("Drawing lock identifiers are exhausted.".into())
            })?;
            let name = format!("{LOCK_BOOKMARK}{bookmark}");
            let paragraph = session.doc.para_mut(at.story, &at.path)?;
            let props = paragraph.props_of_char(at.off).clone();
            paragraph.insert_object(
                at.off + len,
                InlineObject::BookmarkEnd { name: name.clone() },
                &props,
            )?;
            paragraph.insert_object(at.off, InlineObject::BookmarkStart { name }, &props)?;
            for pos in &mut positions {
                if same_paragraph(pos, &at) {
                    pos.off +=
                        len * (usize::from(pos.off > at.off) + usize::from(pos.off >= at.off));
                }
            }
        }
    }
    finish(session, positions)
}

fn highest_bookmark(session: &Session) -> u64 {
    let stories = std::iter::once(crate::doc::StoryRef::Body).chain(
        session
            .doc
            .parts
            .keys()
            .copied()
            .map(crate::doc::StoryRef::part),
    );
    stories
        .flat_map(|story| {
            session
                .doc
                .para_paths(story)
                .into_iter()
                .filter_map(move |path| session.doc.para(story, &path))
        })
        .flat_map(|paragraph| paragraph.objects.iter())
        .filter_map(|object| match object {
            InlineObject::BookmarkStart { name } | InlineObject::BookmarkEnd { name } => {
                name.strip_prefix(LOCK_BOOKMARK)?.parse::<u64>().ok()
            }
            _ => None,
        })
        .max()
        .unwrap_or(0)
}

fn finish(session: &mut Session, mut positions: Vec<Pos>) -> CmdResult {
    select(session, positions.remove(0));
    Ok(json!({"alsoSelected":positions}))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        Storage,
        doc::{
            Document, StoryRef,
            para::{RelSize, SizeFrom},
        },
        editor_session,
    };

    #[test]
    fn match_flip_sets_and_clears_requested_flags_in_one_undo() -> anyhow::Result<()> {
        let mut session = editor_session(Document::new());
        let mut picks = Vec::new();
        for (degrees, flip_h, flip_v) in [(31, true, false), (14, false, true), (-38, false, true)]
        {
            session.run(
                "insert.shape",
                &json!({"kind":"rectangle","width":51,"height":35}),
            )?;
            session.run(
                "arrange.rotation",
                &json!({"degrees":degrees,"flipH":flip_h,"flipV":flip_v}),
            )?;
            let pos = object_selection(&session).unwrap().0;
            let paragraph = session.doc.para_mut(pos.story, &pos.path)?;
            paragraph
                .object_at_mut(pos.off)
                .unwrap()
                .float_mut()
                .unwrap()
                .bare_turn = true;
            paragraph.touch();
            picks.push(pos);
            session.set_selection(Selection::caret(session.sel.drag.end.clone()));
        }
        session.touch();
        let floats: Vec<_> = picks
            .iter()
            .map(|pos| object(&session, pos).unwrap().frame().unwrap().2.clone())
            .collect();
        select(&mut session, picks[1].clone());
        let before = session.doc.clone();
        let steps = session.undo_history().len();
        let extras = vec![picks[0].clone(), picks[2].clone()];
        for (axis, horizontal, vertical) in [
            ("horizontal", true, false),
            ("vertical", false, true),
            ("both", true, true),
        ] {
            session.also_selected = extras.clone();
            let params = json!({"axis":axis,"key":picks[0]});
            let result = session.run(MATCH_FLIP, &params)?;
            assert_eq!(result["alsoSelected"], json!(extras));
            assert_eq!(session.undo_history().len(), steps + 1);
            for (index, (pos, original)) in picks.iter().zip(&floats).enumerate() {
                let mut expected = original.clone();
                if index != 0 && horizontal {
                    expected.flip_h = floats[0].flip_h;
                }
                if index != 0 && vertical {
                    expected.flip_v = floats[0].flip_v;
                }
                assert_eq!(object(&session, pos).unwrap().frame().unwrap().2, &expected);
            }
            let flipped = session.doc.clone();
            session.also_selected = extras.clone();
            session.run(MATCH_FLIP, &params)?;
            assert_eq!(session.undo_history().len(), steps + 1);
            assert!(session.undo());
            assert_eq!(session.doc, before);
            assert!(session.redo());
            assert_eq!(session.doc, flipped);
            assert!(session.undo());
        }
        Ok(())
    }

    #[test]
    fn match_position_uses_page_coordinates_for_each_peer_in_one_undo() -> anyhow::Result<()> {
        let mut session = editor_session(Document::new());
        let mut picks = Vec::new();
        for (page, x, y, width, degrees) in [
            (0, 84, 125, 78, 31),
            (0, 255, 225, 54, 17),
            (1, 325, 310, 63, 0),
        ] {
            if page == 1 {
                session.run("insert.pageBreak", &json!({}))?;
            }
            session.run(
                "insert.shape",
                &json!({"kind":"rectangle","width":width,"height":45}),
            )?;
            session.run("arrange.wrap", &json!({"wrap":"inFrontOfText"}))?;
            session.run("arrange.bounds", &json!({"page":page,"x":x,"y":y}))?;
            session.run("arrange.rotation", &json!({"degrees":degrees}))?;
            picks.push(object_selection(&session).unwrap().0);
            session.set_selection(Selection::caret(session.sel.drag.end.clone()));
        }
        let layout = session.layout();
        let frames: Vec<_> = picks
            .iter()
            .zip([0, 0, 1])
            .map(|(pos, page)| layout.object(pos, page).unwrap())
            .collect();
        assert_eq!(frames[2].page, 1);
        assert_ne!(frames[0].rect.x, frames[0].bounds().x);
        select(&mut session, picks[1].clone());
        let before = session.doc.clone();
        let steps = session.undo_history().len();
        for (axis, x, y) in [("x", true, false), ("y", false, true), ("both", true, true)] {
            session.also_selected = vec![picks[0].clone(), picks[2].clone()];
            let result = session.run(MATCH_POSITION, &json!({"axis":axis,"key":picks[0]}))?;
            assert_eq!(result["alsoSelected"], json!([picks[0], picks[2]]));
            assert_eq!(session.undo_history().len(), steps + 1);
            let layout = session.layout();
            for (index, (pos, frame)) in picks.iter().zip(&frames).enumerate() {
                let mut expected = frame.clone();
                if index != 0 && x {
                    expected.rect.x = frames[0].rect.x;
                }
                if index != 0 && y {
                    expected.rect.y = frames[0].rect.y;
                }
                assert!(same_frame(
                    &expected,
                    &layout.object(pos, frame.page).unwrap()
                ));
            }
            let matched = session.doc.clone();
            assert!(session.undo());
            assert_eq!(session.doc, before);
            assert!(session.redo());
            assert_eq!(session.doc, matched);
            assert!(session.undo());
        }
        Ok(())
    }

    #[test]
    fn match_size_uses_rendered_dimensions_for_all_peers_and_preserves_the_other_axis()
    -> anyhow::Result<()> {
        let mut session = editor_session(Document::new());
        let mut picks = Vec::new();
        for (x, width, height) in [(70, 85, 95), (260, 47, 39), (410, 71, 54)] {
            session.run(
                "insert.shape",
                &json!({"kind":"rectangle","width":width,"height":height}),
            )?;
            session.run("arrange.wrap", &json!({"wrap":"inFrontOfText"}))?;
            session.run("arrange.bounds", &json!({"page":0,"x":x,"y":180}))?;
            picks.push(object_selection(&session).unwrap().0);
            session.set_selection(Selection::caret(session.sel.drag.end.clone()));
        }
        let key = &picks[0];
        select(&mut session, key.clone());
        session.run("arrange.rotation", &json!({"degrees":26.}))?;
        let relative = RelSize::new(SizeFrom::Page, 18_000);
        for pos in &picks[..2] {
            let paragraph = session.doc.para_mut(pos.story, &pos.path)?;
            let float = paragraph
                .object_at_mut(pos.off)
                .unwrap()
                .float_mut()
                .unwrap();
            if pos == key {
                float.rel_w = Some(relative);
            } else {
                float.rel_h = Some(relative);
            }
            paragraph.touch();
        }
        session.touch();
        let layout = session.layout();
        let original: Vec<_> = picks
            .iter()
            .map(|pos| layout.object(pos, 0).unwrap())
            .collect();
        assert_ne!(original[0].rect.w, original[0].bounds().w);
        assert_ne!(original[0].rect.w, 85.);
        let before = session.doc.clone();
        let steps = session.undo_history().len();
        for (axis, width, height) in [
            ("width", true, false),
            ("height", false, true),
            ("both", true, true),
        ] {
            session.also_selected = picks[1..].to_vec();
            let result = session.run(MATCH_SIZE, &json!({"axis":axis,"key":key}))?;
            assert_eq!(result["alsoSelected"], json!(&picks[1..]));
            assert_eq!(session.undo_history().len(), steps + 1);
            assert_eq!(object_selection(&session).unwrap().0, *key);
            let layout = session.layout();
            assert!(same_frame(&original[0], &layout.object(key, 0).unwrap()));
            for (pos, prior) in picks[1..].iter().zip(&original[1..]) {
                let rect = layout.object(pos, 0).unwrap().rect;
                let expected_w = if width {
                    original[0].rect.w
                } else {
                    prior.rect.w
                };
                let expected_h = if height {
                    original[0].rect.h
                } else {
                    prior.rect.h
                };
                assert!((rect.w - expected_w).abs() < 0.05);
                assert!((rect.h - expected_h).abs() < 0.05);
            }
            let (_, _, float) = object(&session, &picks[1]).unwrap().frame().unwrap();
            assert_eq!(float.rel_h, (!height).then_some(relative));
            let matched = session.doc.clone();
            assert!(session.undo());
            assert_eq!(session.doc, before);
            assert!(session.redo());
            assert_eq!(session.doc, matched);
            assert!(session.undo());
        }
        Ok(())
    }

    #[test]
    fn key_alignment_pins_an_inline_reference_when_a_preceding_peer_leaves_the_flow()
    -> anyhow::Result<()> {
        let mut session = editor_session(Document::new());
        session.run(
            "insert.shape",
            &json!({"kind":"rectangle","width":42,"height":32}),
        )?;
        let peer = object_selection(&session).unwrap().0;
        session.set_selection(Selection::caret(session.sel.drag.end.clone()));
        session.run(
            "insert.shape",
            &json!({"kind":"ellipse","width":63,"height":32}),
        )?;
        let key = object_selection(&session).unwrap().0;
        select(&mut session, peer.clone());
        session.also_selected = vec![key.clone()];
        let original = session.layout().object(&key, 0).unwrap();
        assert!(!original.floating());
        let before = session.doc.clone();
        let steps = session.undo_history().len();
        session.run(ALIGN_TO_KEY, &json!({"value":"left","key":key}))?;
        let layout = session.layout();
        assert!(same_frame(&original, &layout.object(&key, 0).unwrap()));
        assert!((layout.object(&peer, 0).unwrap().bounds().x - original.bounds().x).abs() < 0.05);
        assert_eq!(session.undo_history().len(), steps + 1);
        assert!(session.undo());
        assert_eq!(session.doc, before);
        Ok(())
    }

    #[test]
    fn align_to_selection_keeps_an_inline_reference_and_does_not_repeat_the_edit()
    -> anyhow::Result<()> {
        let leading = "Text before the drawings ";
        let mut session = editor_session(Document::from_text(leading));
        session.set_selection(Selection::caret(Pos::body(0, leading.len())));
        let mut positions = Vec::new();
        for width in [42, 63] {
            session.run(
                "insert.shape",
                &json!({"kind":"rectangle","width":width,"height":32}),
            )?;
            positions.push(object_selection(&session).unwrap().0);
            session.set_selection(Selection::caret(session.sel.drag.end.clone()));
        }
        let bounds = |session: &mut Session| {
            let layout = session.layout();
            positions
                .iter()
                .map(|pos| layout.object(pos, 0).unwrap().bounds())
                .collect::<Vec<_>>()
        };
        let before = bounds(&mut session);
        select(&mut session, positions[0].clone());
        session.also_selected = positions[1..].to_vec();
        let history = session.undo_history().len();
        let command = json!({"value":"left","target":"selection"});
        session.run("arrange.align", &command)?;
        for (original, aligned) in before.iter().zip(bounds(&mut session)) {
            assert!((aligned.x - before[0].x).abs() < 0.1);
            assert!((aligned.y - original.y).abs() < 0.1);
        }
        assert_eq!(session.undo_history().len(), history + 1);
        session.also_selected = positions[1..].to_vec();
        session.run("arrange.align", &command)?;
        assert_eq!(session.undo_history().len(), history + 1);
        assert!(session.undo());
        assert_eq!(bounds(&mut session), before);
        Ok(())
    }

    #[test]
    fn vertical_alignment_keeps_an_inline_drawings_rendered_horizontal_position()
    -> anyhow::Result<()> {
        let text = "Some text before the shape ";
        let mut session = editor_session(Document::from_text(text));
        session.set_selection(Selection::caret(Pos::body(0, text.len())));
        session.run(
            "insert.shape",
            &json!({"kind":"rectangle","width":60,"height":40}),
        )?;
        let pos = object_selection(&session).unwrap().0;
        let before = session.layout().object(&pos, 0).unwrap();
        let steps = session.undo_history().len();
        session.run("arrange.align", &json!({"value":"bottom"}))?;
        let layout = session.layout();
        let after = layout.object(&pos, 0).unwrap();
        assert!(after.floating());
        assert!((after.rect.x - before.rect.x).abs() < 0.1);
        assert!((after.rect.bottom() - layout.pages[0].body.bottom()).abs() < 0.1);
        assert_eq!(session.undo_history().len(), steps + 1);
        assert!(session.undo());
        assert_eq!(session.layout().object(&pos, 0).unwrap().rect, before.rect);
        Ok(())
    }

    #[test]
    fn deleting_picked_drawings_preserves_the_text_and_objects_between_them() -> anyhow::Result<()>
    {
        let mut session = editor_session(Document::new());
        for (kind, following_text) in [("rectangle", "between"), ("ellipse", " and after")] {
            session.run("insert.shape", &json!({"kind":kind}))?;
            session.set_selection(Selection::caret(session.sel.drag.end.clone()));
            session.run("text.insert", &json!({"text":following_text}))?;
        }
        session.run("insert.shape", &json!({"kind":"triangle"}))?;
        session.run(LOCK_POSITION, &json!({"locked":true}))?;
        let last = object_selection(&session).unwrap().0;
        assert!(is_locked(&session, &last));
        // Pick from right to left, leaving an unselected drawing between the targets.
        session.also_selected = vec![Pos::body(0, 0)];
        let before = session.doc.clone();
        let steps = session.undo_history().len();
        session.run(DELETE_SELECTION, &json!({}))?;
        let p = session.doc.para_at(&Pos::body(0, 0)).unwrap();
        assert_eq!(p.text, format!("between{OBJ} and after"));
        assert_eq!(p.objects.len(), 1);
        assert!(matches!(p.objects[0], InlineObject::Shape { .. }));
        assert!(session.sel.is_collapsed() && session.also_selected.is_empty());
        let deleted = session.doc.clone();
        assert_eq!(session.undo_history().len(), steps + 1);
        assert!(session.undo());
        assert_eq!(session.doc, before);
        assert!(is_locked(&session, &last));
        assert!(session.redo());
        assert_eq!(session.doc, deleted);
        Ok(())
    }

    #[test]
    fn distribution_moves_inline_drawings_to_equal_gaps_and_keeps_the_outer_frames()
    -> anyhow::Result<()> {
        let mut session = editor_session(Document::new());
        let mut picks = Vec::new();
        for following in [" short ", " a longer gap between the drawings ", ""] {
            session.run(
                "insert.shape",
                &json!({"kind":"rectangle","width":32,"height":25}),
            )?;
            picks.push(object_selection(&session).unwrap().0);
            if !following.is_empty() {
                session.set_selection(Selection::caret(session.sel.drag.end.clone()));
                session.run("text.insert", &json!({"text":following}))?;
            }
        }
        let bounds = |s: &mut Session| {
            let layout = s.layout();
            picks
                .iter()
                .map(|pos| layout.object(pos, 0).unwrap().bounds())
                .collect::<Vec<_>>()
        };
        let before = bounds(&mut session);
        select(&mut session, picks[0].clone());
        session.also_selected = picks[1..].to_vec();
        let steps = session.undo_history().len();
        session.run(DISTRIBUTE_SELECTION, &json!({"axis":"horizontal"}))?;
        let after = bounds(&mut session);
        assert!((after[1].x - after[0].right() - (after[2].x - after[1].right())).abs() < 0.1);
        for index in [0, 2] {
            assert!((before[index].x - after[index].x).abs() < 0.1);
            assert!((before[index].y - after[index].y).abs() < 0.1);
        }
        assert_eq!(session.undo_history().len(), steps + 1);
        // An already distributed selection should leave the undo history alone.
        session.also_selected = picks[1..].to_vec();
        session.run(DISTRIBUTE_SELECTION, &json!({"axis":"horizontal"}))?;
        assert_eq!(session.undo_history().len(), steps + 1);
        assert!(session.undo());
        assert_eq!(bounds(&mut session), before);
        Ok(())
    }

    #[test]
    fn drawing_move_floats_inline_objects_in_one_atomic_edit() -> anyhow::Result<()> {
        let mut session = editor_session(Document::from_text("First paragraph"));
        let mut moves = Vec::new();
        for (kind, x) in [("rectangle", 145.), ("ellipse", 325.)] {
            session.run("insert.shape", &json!({"kind":kind}))?;
            let (pos, object) = object_selection(&session).unwrap();
            assert!(!object.is_floating());
            moves.push(MoveDrawing {
                pos,
                source_page: 0,
                page: 0,
                x,
                y: 160.,
            });
        }
        select(&mut session, moves[0].pos.clone());
        let original = session.doc.clone();
        let steps = session.undo_history().len();
        let mut invalid = moves.clone();
        invalid[1].page = 100;
        assert!(
            session
                .run(MOVE_SELECTION, &json!({"moves":invalid}))
                .is_err()
        );
        assert_eq!(session.doc, original);
        assert_eq!(session.undo_history().len(), steps);

        let result = session.run(MOVE_SELECTION, &json!({"moves":moves}))?;
        let layout = session.layout();
        let first = object_selection(&session).unwrap().0;
        let rest: Vec<Pos> = serde_json::from_value(result["alsoSelected"].clone())?;
        for (pos, change) in std::iter::once(first).chain(rest).zip(moves) {
            let hit = layout.object(&pos, 0).unwrap();
            assert!(hit.floating());
            assert!((hit.rect.x - change.x).abs() < 0.1);
            assert!((hit.rect.y - change.y).abs() < 0.1);
        }
        assert_eq!(session.undo_history().len(), steps + 1);
        assert!(session.undo());
        assert_eq!(session.doc, original);
        Ok(())
    }

    #[test]
    fn drawing_lock_follows_the_object_through_text_edits_and_docx() -> anyhow::Result<()> {
        let mut session = editor_session(Document::from_text("Some text"));
        session.run("insert.shape", &json!({"kind":"rectangle"}))?;
        session.run(LOCK_POSITION, &json!({"locked": true}))?;
        let (drawing, _) = object_selection(&session).unwrap();
        assert!(is_locked(&session, &drawing));
        assert!(
            session
                .run("arrange.bounds", &json!({"width": 60}))
                .is_err()
        );
        session.set_selection(Selection::caret(Pos::body(0, 0)));
        session.run("text.insert", &json!({"text":"Before the drawing. "}))?;
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("drawing.docx");
        Storage::default().save(&path, &session.doc, true)?;
        let (_, doc) = Storage::open(&path, std::fs::read(&path)?)?;
        let mut reopened = editor_session(doc);
        let path = reopened.doc.para_paths(StoryRef::Body).remove(0);
        let paragraph = reopened.doc.para(StoryRef::Body, &path).unwrap();
        let (off, _) = paragraph
            .objects_with_offsets()
            .find(|(_, o)| o.is_drawing())
            .unwrap();
        let drawing = Pos::new(StoryRef::Body, path, off);
        assert!(is_locked(&reopened, &drawing));
        select(&mut reopened, drawing);
        reopened.run(LOCK_POSITION, &json!({"locked": false}))?;
        let (drawing, _) = object_selection(&reopened).unwrap();
        assert!(!is_locked(&reopened, &drawing));
        assert!(reopened.undo());
        let (drawing, _) = object_selection(&reopened).unwrap();
        assert!(is_locked(&reopened, &drawing));
        Ok(())
    }
}
