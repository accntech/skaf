use super::{run, s};
use crate::{Selection, Session};
use serde_json::json;
use skaf_docs_model::{Pos, StoryRef, props::Align};

const SOURCE: &str = "Recipe notes for sourdough.";
const TARGET: &str = "Record the first proof.";
const LAST: &str = "Record the final bake.";

fn select(session: &mut Session, text: &str) {
    run(session, "select.text", json!({"text": text}));
}

fn scenario() -> Session {
    let mut session = s();
    let text = format!("{SOURCE}\n{TARGET}\n{LAST}");
    run(&mut session, "document.setText", json!({"text": text}));
    select(&mut session, SOURCE);
    run(&mut session, "para.alignCenter", json!({}));
    session
}

fn at(session: &Session, line: usize, offset: usize) -> Pos {
    Pos::new(StoryRef::Body, session.doc.para_paths(StoryRef::Body)[line].clone(), offset)
}

fn centered(session: &Session, position: &Pos) -> bool {
    session.doc.para_at(position).unwrap().props.align == Some(Align::Center)
}

#[test]
fn format_painter_paragraph_selection_matrix() {
    for (operator, brush) in [("edit.copyFormat", false), ("edit.formatPainter", true)] {
        for (source, include_mark) in [("Recipe", false), (SOURCE, false), (SOURCE, true)] {
            for target in ["Record", "first", TARGET] {
                let mut session = scenario();
                select(&mut session, source);
                if include_mark {
                    session.sel.drag.end = at(&session, 1, 0);
                }
                run(&mut session, operator, json!({}));
                select(&mut session, target);
                run(&mut session, "edit.pasteFormat", json!({}));
                assert_eq!(
                    centered(&session, &at(&session, 1, 0)),
                    source == SOURCE && (brush || target == TARGET),
                    "{operator}, {source:?}, {include_mark}, {target:?}"
                );
                assert!(!centered(&session, &at(&session, 2, 0)));
            }
        }
    }
}

#[test]
fn paste_format_paragraph_carets_and_cross_paragraph_targets() {
    use SelectionShape::{Caret, CrossParagraph, Mark, Partial, Whole};
    for source in [Partial, Whole, Caret] {
        for target in [Caret, CrossParagraph, Mark, Whole, Partial] {
            let mut session = scenario();
            match source {
                Partial => select(&mut session, "notes"),
                Caret => session.sel = Selection::caret(at(&session, 0, 9)),
                _ => {}
            }
            run(&mut session, "edit.copyFormat", json!({}));
            session.sel = match target {
                Caret => Selection::caret(at(&session, 1, 10)),
                CrossParagraph => Selection::new(at(&session, 1, 9), at(&session, 2, 14)),
                Mark => Selection::new(at(&session, 1, 0), at(&session, 2, 0)),
                Whole => Selection::new(at(&session, 1, 0), at(&session, 1, TARGET.len())),
                Partial => Selection::new(at(&session, 1, 7), at(&session, 1, 10)),
            };
            let changed = source != Partial && target != Partial;
            run(&mut session, "edit.pasteFormat", json!({}));
            assert_eq!(centered(&session, &at(&session, 1, 0)), changed, "{source:?}, {target:?}");
            assert_eq!(centered(&session, &at(&session, 2, 0)), changed && target == CrossParagraph, "{source:?}, {target:?}");
            if changed {
                run(&mut session, "edit.undo", json!({}));
                assert!(!centered(&session, &at(&session, 1, 0)));
                assert!(!centered(&session, &at(&session, 2, 0)));
            }
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SelectionShape {
    Caret,
    CrossParagraph,
    Mark,
    Partial,
    Whole,
}

#[test]
fn a_used_up_brush_keeps_its_pick_but_partial_paste_keeps_the_target_alignment() {
    let mut session = scenario();
    run(&mut session, "format.bold", json!({}));
    run(&mut session, "edit.formatPainter", json!({}));
    for (word, line, copies_alignment) in [("first", 1, true), ("final", 2, false)] {
        select(&mut session, word);
        run(&mut session, "edit.pasteFormat", json!({}));
        let state = session.run("format.state", &json!({})).unwrap();
        assert_eq!(state["bold"], true);
        assert_eq!(centered(&session, &at(&session, line, 0)), copies_alignment);
    }
}
