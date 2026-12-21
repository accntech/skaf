//! Position changes for drawings picked on the Docs canvas.
use crate::{
    Selection, Session,
    doc::{
        Pos,
        para::{InlineObject, OBJ},
    },
    object_selection,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use wordcraft_engine::{CmdError, CmdResult, CommandSpec, Registry};

pub const MOVE_SELECTION: &str = "arrange.moveSelection";
pub const LOCK_POSITION: &str = "arrange.lockPosition";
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
                $($id => |s| lock_refusal(s).or_else(|| (engine_command($id).enabled)(s)),)+
                _ => continue,
            };
        };
    }
    for spec in commands.iter_mut() {
        guard_positions!(
            spec,
            "arrange.bounds",
            "arrange.nudge",
            "arrange.align",
            "arrange.position",
            "arrange.group",
            "arrange.ungroup",
            "arrange.wrap",
            "arrange.bringForward",
            "arrange.sendBackward",
            "arrange.rotation",
            "arrange.rotate",
            "arrange.moveWithText",
            "picture.crop",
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
    commands.push(CommandSpec::new(
        LOCK_POSITION,
        "Lock drawing position",
        "Layout › Arrange",
        lock_positions,
    ));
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

fn engine_command(id: &str) -> &'static CommandSpec {
    static ENGINE: std::sync::LazyLock<Registry> =
        std::sync::LazyLock::new(wordcraft_engine::cmd::registry);
    ENGINE
        .get(id)
        .expect("geometry command in the pinned engine")
}

fn lock_refusal(session: &Session) -> Option<&'static str> {
    let picked = selection(session);
    let locked = if picked.is_empty() {
        wordcraft_engine::cmd::objects::selected_or_text_box(session)
            .is_some_and(|(pos, _)| is_locked(session, &pos))
    } else {
        picked.iter().any(|pos| is_locked(session, pos))
    };
    locked.then_some("Unlock the drawing before changing its position or size.")
}

pub fn can_move(session: &Session, positions: &[Pos]) -> bool {
    !positions.is_empty()
        && positions.iter().all(|pos| {
            pos.path.depth() == 0
                && match pos.story {
                    crate::doc::StoryRef::Body => true,
                    crate::doc::StoryRef::Part(id) => {
                        session.doc.parts.get(&id).is_some_and(|part| {
                            matches!(
                                part.kind,
                                crate::doc::PartKind::Header | crate::doc::PartKind::Footer
                            )
                        })
                    }
                }
                && object(session, pos).is_some_and(|o| !matches!(o, InlineObject::Graphic { .. }))
                && !is_locked(session, pos)
        })
}

fn select(session: &mut Session, pos: Pos) {
    session.set_selection(Selection {
        focus: Pos {
            off: pos.off + OBJ.len_utf8(),
            ..pos.clone()
        },
        anchor: pos,
    });
}

fn same_paragraph(a: &Pos, b: &Pos) -> bool {
    a.story == b.story && a.path == b.path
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
    let bounds = engine_command("arrange.bounds");
    let len = OBJ.len_utf8();
    for (index, change) in moves.iter().enumerate() {
        let old = positions[index].clone();
        // Resolve against the original page, including repeated headers and footers.
        select(session, old.clone());
        session.page_hint = change.source_page;
        if let Some(reason) = (bounds.enabled)(session) {
            return Err(CmdError::Disabled(reason.into()));
        }
        let result = (bounds.run)(
            session,
            &json!({"page":change.page,"x":change.x,"y":change.y}),
        )?;
        let new = wordcraft_engine::cmd::parse_pos(&result["pos"])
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
            .map(crate::doc::StoryRef::Part),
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
        doc::{Document, StoryRef},
        editor_session,
    };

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
