use crate::{
    Selection, Session,
    doc::{
        Align, Block, Document, Paragraph, Pos, RevisionKind, StoryRef,
        math::MathJc,
        para::{InlineObject, OBJ, PAGE_BREAK},
        props::TextFrame,
    },
    layout::Placed,
};
use serde_json::Value;
use wordcraft_engine::{CmdError, CmdResult, CommandSpec, cmd};

/// The document position immediately after an equation's inline object.
pub fn equation_end(at: &Pos) -> Pos {
    Pos {
        off: at.off + OBJ.len_utf8(),
        ..at.clone()
    }
}

/// The live equation at a document position, excluding tracked deletions.
pub fn movable_equation<'a>(doc: &'a Document, at: &Pos) -> Option<&'a InlineObject> {
    let paragraph = doc.para_at(at)?;
    let object = paragraph.object_at(at.off)?;
    (matches!(object, InlineObject::Equation { .. })
        && paragraph.props_of_char(at.off).del.is_none())
    .then_some(object)
}

/// An equation selected as a single object in the document's text flow.
pub fn selected_equation(session: &Session) -> Option<(Pos, &InlineObject)> {
    let (start, end) = session.sel.ordered();
    if end != equation_end(&start)
        || !session.also_selected.is_empty()
        || session.cell_range().is_some()
        || session.column_segments().is_some()
    {
        return None;
    }
    let object = movable_equation(&session.doc, &start)?;
    Some((start, object))
}

pub(super) fn move_command() -> CommandSpec {
    CommandSpec::new(
        "equation.moveObject",
        "Move Equation",
        "Equation",
        move_equation,
    )
    .when(|session| {
        selected_equation(session)
            .is_none()
            .then_some("Select an equation.")
    })
}

/// Keep display-size math on its own line, but respect the paragraph's
/// alignment instead of accepting the engine's center-group default.
pub fn insert_equation(session: &mut Session, linear: &str) -> CmdResult {
    let params = serde_json::json!({"linear": linear, "edit": false});
    session.run_prepared_edit("insert.equation", &params, |s| {
        let insert = s
            .registry
            .get("insert.equation")
            .ok_or_else(|| CmdError::Disabled("Equation insertion unavailable.".into()))?;
        let result = (insert.run)(s, &params)?;
        let resolved = cmd::para::selection_para(s);
        let end = &s.sel.focus;
        let paragraph = s.doc.para_mut(end.story, &end.path)?;
        if let Some(InlineObject::Equation {
            display: true,
            math,
            ..
        }) = paragraph.object_at_mut(end.off.saturating_sub(OBJ.len_utf8()))
        {
            math.jc = match resolved.align.visual(resolved.bidi) {
                Align::Center => MathJc::Center,
                Align::Right => MathJc::Right,
                _ => MathJc::Left,
            };
            paragraph.touch();
        }
        Ok(result)
    })
}

/// A page frame belongs to a top-level body paragraph. Keep tracked moves in
/// the text flow so the engine can record both sides of the revision.
pub fn can_position_equation(session: &Session, source: &Pos) -> bool {
    source.story == StoryRef::Body
        && source.path.depth() == 0
        && !session.doc.settings.track_changes
        && session.doc.control_at(source).is_none()
}

fn position_equation(session: &mut Session, source: Pos, params: &Value) -> CmdResult {
    if !can_position_equation(session, &source) {
        return Err(CmdError::Disabled(
            "Move this equation within the text.".into(),
        ));
    }
    let [x, y]: [f32; 2] = serde_json::from_value(params["position"].clone())
        .ok()
        .filter(|pair: &[f32; 2]| pair.iter().all(|v| v.is_finite() && *v >= 0.))
        .ok_or_else(|| CmdError::Params("Choose a position on the page.".into()))?;
    let frame = TextFrame {
        x,
        // Zero without an alignment means keep the line in normal flow.
        y: y.max(0.05),
        h_anchor: "page".into(),
        v_anchor: "page".into(),
        wrap: "around".into(),
        ..Default::default()
    };
    let destination = params
        .get("page")
        .map(|value| {
            serde_json::from_value::<usize>(value.clone())
                .map_err(|_| CmdError::Params("Choose a document page.".into()))
        })
        .transpose()?;
    let other_page = if let Some(page) = destination {
        let layout = session.layout();
        let eq = layout
            .equation_box(&source, session.page_hint)
            .ok_or_else(|| CmdError::Failed("The selected equation changed.".into()))?;
        if page >= layout.pages.len() {
            return Err(CmdError::Params("Choose a document page.".into()));
        }
        (eq.page != page).then_some(page)
    } else {
        None
    };
    session.math = None;
    let paragraph = session
        .doc
        .para_at(&source)
        .ok_or_else(|| CmdError::Failed("The selected equation changed.".into()))?;
    let standalone = paragraph.text.len() == OBJ.len_utf8();
    if standalone && other_page.is_none() {
        // Auto width fits the native math, including after operand edits.
        cmd::para::fmt(session, &|props| props.frame = Some(frame.clone()))
    } else {
        // Never float surrounding prose along with an inline equation.
        let mut detached = Paragraph::new();
        let object = movable_equation(&session.doc, &source)
            .ok_or_else(|| CmdError::Failed("The selected equation changed.".into()))?;
        detached.insert_object(0, object.clone(), paragraph.props_of_char(source.off))?;
        detached.props.frame = Some(frame);
        // A detached frame has no place in the text flow. Remove it as a
        // block on subsequent moves so trips between pages don't add lines.
        let framed = standalone && paragraph.props.frame.is_some();
        if framed && paragraph.section.is_none() {
            session.doc.remove_block(source.story, &source.path)?;
        } else {
            cmd::delete_selection(session)?;
            if framed {
                let p = session.doc.para_mut(source.story, &source.path)?;
                p.props.frame = None;
                p.touch();
            }
        }
        let anchor = if let Some(page) = other_page {
            anchor_on_page(session, page, detached)?
        } else {
            let anchor = Pos::body(source.path.last() + 1, 0);
            session
                .doc
                .insert_block(anchor.story, &anchor.path, Block::Para(detached))?;
            anchor
        };
        session.set_selection(Selection {
            focus: equation_end(&anchor),
            anchor,
        });
        Ok(Value::Null)
    }
}

// Page coordinates apply on the page where the frame's paragraph occurs.
// Lay out after removal, since deleting the original math can move a page break.
fn anchor_on_page(
    session: &mut Session,
    page: usize,
    equation: Paragraph,
) -> Result<Pos, CmdError> {
    session.touch();
    let layout = session.layout();
    let unavailable = || {
        CmdError::Disabled(
            "No paragraph on this page can hold the equation here. Drop it into text instead."
                .into(),
        )
    };
    let sheet = layout.pages.get(page).ok_or_else(unavailable)?;
    // Prefer a boundary after a paragraph that establishes this page. Inserting
    // before it can put the frame before its page break or automatic overflow.
    let boundary = sheet.items.iter().find_map(|item| {
        let Placed::Lines {
            story: StoryRef::Body,
            path,
            para,
            l1,
            ..
        } = item
        else {
            return None;
        };
        if path.depth() != 0 || *l1 != para.lines.len() {
            return None;
        }
        let p = session.doc.para(StoryRef::Body, path)?;
        // On a blank page the only paragraph is the break ending the
        // page. The frame belongs before that break, after the previous one.
        let ends_page = p.section.is_some() || p.text.ends_with(PAGE_BREAK);
        Some(path.last() + usize::from(!ends_page))
    });
    for index in boundary
        .into_iter()
        .chain(std::iter::once(sheet.first_block))
    {
        let at = Pos::body(index, 0);
        if index > session.doc.body.len() || session.doc.control_at(&at).is_some() {
            continue;
        }
        let trial = session.preview_layout_with(|copy| {
            copy.doc
                .insert_block(at.story, &at.path, Block::Para(equation.clone()))?;
            Ok(Value::Null)
        });
        if let Some((doc, _, preview)) = trial
            && preview
                .equation_box(&at, page)
                .is_some_and(|eq| eq.page == page)
        {
            session.doc = doc;
            return Ok(at);
        }
    }
    Err(unavailable())
}

fn move_equation(session: &mut Session, params: &Value) -> CmdResult {
    let Some((source, object)) = selected_equation(session) else {
        return Err(CmdError::Disabled("Select an equation.".into()));
    };
    if params.get("position").is_some() {
        return position_equation(session, source, params);
    }
    let mut target: Pos = serde_json::from_value(params["to"].clone())
        .map_err(|_| CmdError::Params("Choose where to move the equation.".into()))?;
    if target.story != source.story || session.doc.para_at(&target).is_none() {
        return Err(CmdError::Params(
            "Choose a text position in the same story.".into(),
        ));
    }
    target = session.doc.clamp(&target);
    let end = equation_end(&source);
    if target == source || target == end {
        return Ok(Value::Null);
    }

    let Some(paragraph) = session.doc.para_at(&source) else {
        return Err(CmdError::Failed("The selected equation changed.".into()));
    };
    let source_len = paragraph.text.len();
    let clear_frame = source_len == OBJ.len_utf8()
        && paragraph.props.frame.is_some()
        && !session.doc.settings.track_changes;
    let mut props = paragraph.props_of_char(source.off).clone();
    let mut object = object.clone();
    session.math = None;
    cmd::delete_selection(session)?;
    if clear_frame {
        let paragraph = session.doc.para_mut(source.story, &source.path)?;
        paragraph.props.frame = None;
        paragraph.touch();
    }
    cmd::controls::restore_placeholder(session)?;
    if target.path == source.path && target.off > end.off {
        // Tracked deletions retain bytes, and restoring a placeholder can add bytes.
        let remaining = session.doc.para_at(&source).map_or(0, |p| p.text.len());
        target.off = target
            .off
            .saturating_add(remaining)
            .saturating_sub(source_len);
    }

    session.set_selection(Selection::caret(target));
    cmd::controls::prepare_edit(session)?;
    let target = cmd::delete_selection(session)?;
    // Display math always breaks onto a line of its own, even mid-sentence.
    if let InlineObject::Equation { display, .. } = &mut object
        && session
            .doc
            .para_at(&target)
            .is_some_and(|p| !p.text.is_empty())
    {
        *display = false;
    }
    if session.doc.settings.track_changes {
        props.ins = Some(cmd::new_revision(session, RevisionKind::Insert));
        props.del = None;
        props.fmt_change = None;
    }
    let end = session.doc.insert_object(&target, object, &props)?;
    session.set_selection(Selection {
        anchor: target,
        focus: end,
    });
    Ok(Value::Null)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{doc::Document, editor_session};
    use serde_json::json;

    #[test]
    fn insertion_uses_paragraph_alignment_in_one_undo_step() -> anyhow::Result<()> {
        for (command, proportion) in [
            ("para.alignLeft", 0.),
            ("para.alignCenter", 0.5),
            ("para.alignRight", 1.),
        ] {
            let mut session = editor_session(Document::new());
            session.run(command, &json!({}))?;
            let before = session.doc.clone();
            insert_equation(&mut session, "a/b")?;
            let layout = session.layout();
            let eq = layout.equation_box(&Pos::body(0, 0), 0).unwrap();
            let body = layout.pages[0].body;
            let expected = body.x + (body.w - eq.math.width) * proportion;
            assert!((eq.x - expected).abs() < 0.1, "{command}");
            assert!(session.undo());
            assert_eq!(session.doc, before);
        }
        Ok(())
    }

    #[test]
    fn free_placement_round_trips_without_moving_surrounding_text() -> anyhow::Result<()> {
        for text in ["", "before after"] {
            let mut session = editor_session(Document::from_text(text));
            let source = Pos::body(0, text.find(' ').unwrap_or_default());
            session.set_selection(Selection::caret(source.clone()));
            session.run(
                "insert.equation",
                &json!({"linear":"(x^2+1)/30","edit":false}),
            )?;
            session.set_selection(Selection {
                focus: equation_end(&source),
                anchor: source,
            });
            let before = session.doc.clone();
            let at = Pos::body(usize::from(!text.is_empty()), 0);
            let check = |session: &mut Session| {
                let eq = session.layout().equation_box(&at, 0).unwrap();
                assert!(
                    (eq.x - 146.5).abs() < 0.1 && (eq.top - 231.).abs() < 0.1,
                    "expected page position, got {}, {}",
                    eq.x,
                    eq.top
                );
                if !text.is_empty() {
                    let prose = session.doc.para_at(&Pos::body(0, 0)).unwrap();
                    assert_eq!(prose.text, text);
                    assert!(prose.props.frame.is_none());
                }
            };
            session.run("equation.moveObject", &json!({"position":[146.5,231.]}))?;
            assert_eq!(selected_equation(&session).unwrap().0, at);
            check(&mut session);
            let dir = tempfile::tempdir()?;
            let path = dir.path().join("position.docx");
            crate::Storage::default().save(&path, &session.doc, true)?;
            let (_, reopened) = crate::Storage::open(&path, std::fs::read(&path)?)?;
            check(&mut editor_session(reopened));
            assert!(session.undo());
            assert_eq!(session.doc, before);
            assert!(session.redo());
            check(&mut session);
        }
        Ok(())
    }

    #[test]
    fn crossing_a_paragraph_page_break_keeps_the_break_with_its_text() -> anyhow::Result<()> {
        let mut session = editor_session(Document::from_text("One\nTwo"));
        session.set_selection(Selection::caret(Pos::body(1, 0)));
        session.run("para.pageBreakBefore", &json!({"value":true}))?;
        let at = Pos::body(0, 3);
        session.set_selection(Selection::caret(at.clone()));
        insert_equation(&mut session, "x^2")?;
        session.set_selection(Selection {
            focus: equation_end(&at),
            anchor: at,
        });
        let before = session.doc.clone();
        let steps = session.undo_history().len();
        assert!(
            session
                .run(
                    "equation.moveObject",
                    &json!({"page":2,"position":[80.,240.]})
                )
                .is_err()
        );
        assert_eq!(session.doc, before);
        assert_eq!(session.undo_history().len(), steps);
        session.run(
            "equation.moveObject",
            &json!({"page":1,"position":[80.,240.]}),
        )?;
        let (at, _) = selected_equation(&session).unwrap();
        let layout = session.layout();
        assert_eq!(layout.equation_box(&at, 1).unwrap().page, 1);
        assert_eq!(layout.page_of(&Pos::body(1, 0)), Some(1));
        assert_eq!(session.doc.body[0].as_para().unwrap().text, "One");
        assert_eq!(session.doc.body[1].as_para().unwrap().text, "Two");
        assert!(session.undo());
        assert_eq!(session.doc, before);
        assert!(session.redo());
        assert_eq!(session.layout().equation_box(&at, 1).unwrap().page, 1);
        Ok(())
    }

    #[test]
    fn a_blank_page_between_two_breaks_can_receive_a_frame() -> anyhow::Result<()> {
        let mut session = editor_session(Document::new());
        insert_equation(&mut session, "a/b")?;
        session.run("insert.blankPage", &json!({}))?;
        session.run("text.insert", &json!({"text":"Last"}))?;
        let at = Pos::body(0, 0);
        session.set_selection(Selection {
            focus: equation_end(&at),
            anchor: at,
        });
        session.run(
            "equation.moveObject",
            &json!({"page":1,"position":[90.,310.]}),
        )?;
        let (at, _) = selected_equation(&session).unwrap();
        let layout = session.layout();
        assert_eq!(layout.pages.len(), 3);
        assert_eq!(layout.equation_box(&at, 1).unwrap().page, 1);
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("blank.docx");
        crate::Storage::default().save(&path, &session.doc, true)?;
        let (_, reopened) = crate::Storage::open(&path, std::fs::read(&path)?)?;
        let layout = editor_session(reopened).layout();
        assert_eq!(layout.pages.len(), 3);
        let eq = layout.equation_box(&at, 1).unwrap();
        assert_eq!((eq.page, eq.x, eq.top), (1, 90., 310.));
        Ok(())
    }

    #[test]
    fn move_between_pages_preserves_breaks_and_round_trips() -> anyhow::Result<()> {
        let mut session = editor_session(Document::new());
        insert_equation(&mut session, "(x^2+1)/30")?;
        for text in ["Middle", "Last"] {
            session.run("insert.pageBreak", &json!({}))?;
            session.run("text.insert", &json!({"text": text}))?;
        }
        let at = Pos::body(0, 0);
        session.set_selection(Selection {
            focus: equation_end(&at),
            anchor: at,
        });
        let before = session.doc.clone();
        let mut blocks = None;
        for page in [2, 0, 1, 2] {
            session.run(
                "equation.moveObject",
                &json!({"page":page,"position":[144.,235.]}),
            )?;
            let (at, _) = selected_equation(&session).unwrap();
            let layout = session.layout();
            assert_eq!(layout.pages.len(), 3);
            assert_eq!(
                session.doc.body.len(),
                *blocks.get_or_insert(session.doc.body.len())
            );
            let eq = layout.equation_box(&at, page).unwrap();
            assert_eq!((eq.page, eq.x, eq.top), (page, 144., 235.));
            let dir = tempfile::tempdir()?;
            let path = dir.path().join("pages.docx");
            crate::Storage::default().save(&path, &session.doc, true)?;
            let (_, reopened) = crate::Storage::open(&path, std::fs::read(&path)?)?;
            let layout = editor_session(reopened).layout();
            let eq = layout.equation_box(&at, page).unwrap();
            assert_eq!((eq.page, eq.x, eq.top), (page, 144., 235.));
        }
        for _ in 0..4 {
            assert!(session.undo());
        }
        assert_eq!(session.doc, before);
        Ok(())
    }

    #[test]
    fn forward_move_accounts_for_the_source_bytes_kept_by_track_changes() {
        for tracked in [false, true] {
            let mut session = editor_session(Document::from_text("abc"));
            session
                .run(
                    "insert.equation",
                    &json!({"linear": "x^2/3", "edit": false}),
                )
                .unwrap();
            let start = Pos::body(0, 0);
            let end = equation_end(&start);
            session.set_selection(Selection {
                anchor: start,
                focus: end,
            });
            session.doc.settings.track_changes = tracked;
            let before = session.doc.clone();
            let target = Pos::body(0, OBJ.len_utf8() + "abc".len());
            session
                .run("equation.moveObject", &json!({"to": target}))
                .unwrap();
            let expected_offset = "abc".len() + if tracked { OBJ.len_utf8() } else { 0 };
            let (moved, _) = selected_equation(&session).unwrap();
            assert_eq!(moved, Pos::body(0, expected_offset));
            if tracked {
                let paragraph = session.doc.para_at(&moved).unwrap();
                assert!(paragraph.props_of_char(0).del.is_some());
                assert!(paragraph.props_of_char(moved.off).ins.is_some());
                let deleted = Pos::body(0, 0);
                session.set_selection(Selection {
                    anchor: deleted.clone(),
                    focus: equation_end(&deleted),
                });
                assert!(selected_equation(&session).is_none());
                assert!(
                    session
                        .run("equation.moveObject", &json!({"to": target}))
                        .is_err()
                );
            }
            assert!(session.undo());
            assert_eq!(session.doc, before);
        }
    }
}
