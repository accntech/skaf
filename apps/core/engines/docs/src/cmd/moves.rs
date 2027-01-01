//! Link the deletion and insertion made by a tracked cut and paste.
use crate::{CmdError, Selection, Session};
use document::{CharProps, Document, Path, Pos, Revision, RevisionKind, StoryRef, edit::Fragment, walk::each_para};
use std::{collections::BTreeSet, ops::Range};

#[derive(Debug, Clone)]
pub struct PendingMove {
    pub author: String,
    pub rev: u32,
    pub text: String,
}

pub fn move_sized(input: &str) -> bool {
    if input.as_bytes().contains(&b'\n') {
        return true;
    }
    let end = input.trim_end_matches([' ', '\u{a0}']).trim_end_matches(['”', '’', '"', '\'', ')']);
    matches!(end.chars().next_back(), Some('!' | '?' | '…' | '.')) && end.split_whitespace().take(2).count() == 2
}

// Check revision membership without allocating every paragraph path.
fn marked(blocks: &document::Blocks, test: impl Fn(u32) -> bool) -> bool {
    blocks.iter().any(|block| {
        let mut seen = false;
        each_para(block, 0, &mut |p| {
            seen |= !seen
                && std::iter::once(&p.mark).chain(p.runs.iter().map(|r| &r.props)).flat_map(|style| [style.ins, style.del]).flatten().any(&test);
        });
        seen
    })
}

fn referenced(doc: &Document, id: u32) -> bool {
    let uses = |rev| rev == id;
    marked(&doc.body, uses) || doc.parts.values().any(|part| marked(&part.blocks, uses))
}

pub fn has_moves(doc: &Document) -> bool {
    doc.revisions.iter().any(|entry| entry.move_name.is_some()) && marked(&doc.body, |id| doc.move_name(Some(id)).is_some())
}

pub fn cut_tracked(editor: &mut Session) -> Result<bool, CmdError> {
    let settings = &editor.doc.settings;
    if !(settings.track_changes && settings.track_moves && move_sized(&editor.clipboard_text))
        || editor.sel.is_collapsed()
        || editor.sel.drag.start.story != editor.sel.drag.end.story
    {
        return Ok(false);
    }
    let id = u32::try_from(editor.doc.revisions.len()).map_err(|_| CmdError::Failed("Too many revisions".into()))?;
    let (lo, hi) = editor.sel.ordered();
    let author = editor.author.clone();
    let deletion = super::made_revision(RevisionKind::Delete, author.clone(), super::now_iso());
    editor.doc.revisions.push(deletion);
    let changed = super::track_delete_as(editor, &lo, &hi, id)?;
    editor.sel = Selection::caret(lo);
    editor.pending_move = (changed && referenced(&editor.doc, id)).then(|| PendingMove { author, rev: id, text: editor.clipboard_text.clone() });
    Ok(true)
}

// With N entries the first free canonical number cannot exceed N+1.
// Non-canonical spellings, such as move01, do not reserve move1.
fn fresh_name(entries: &[Revision]) -> String {
    let mut occupied = vec![false; entries.len() + 1];
    for revision in entries {
        if let Some(suffix) = revision.move_name.as_deref().and_then(|s| s.strip_prefix("move"))
            && matches!(suffix.as_bytes().first(), Some(b'1'..=b'9'))
            && let Ok(number) = suffix.parse::<usize>()
            && let Some(slot) = occupied.get_mut(number - 1)
        {
            *slot = true;
        }
    }
    let index = occupied.iter().position(|b| !*b).unwrap_or(occupied.len());
    format!("move{}", index + 1)
}

struct MovePair {
    cut: u32,
    paste: u32,
    link: String,
    destination: Revision,
}

impl PendingMove {
    fn match_paste(self, editor: &Session, content: &Fragment) -> Option<MovePair> {
        if !editor.doc.settings.track_moves || editor.author != self.author || content.is_foreign_radio_copy(editor.document_id()) {
            return None;
        }
        let book = &editor.doc;
        let paste = u32::try_from(book.revisions.len()).ok()?;
        let record = book.revisions.get(self.rev as usize)?;
        if record.kind != RevisionKind::Delete || record.move_name.is_some() || self.text != content.plain_text() || !referenced(book, self.rev) {
            return None;
        }
        let link = fresh_name(&book.revisions);
        let destination = Revision {
            kind: RevisionKind::Insert,
            author: self.author,
            move_name: Some(link.clone()),
            timing: From::from((record.timing.local.clone(), record.timing.utc.clone())),
        };
        Some(MovePair { cut: self.rev, paste, link, destination })
    }
}

impl MovePair {
    fn publish(self, doc: &mut Document) -> Option<u32> {
        doc.revisions.get_mut(self.cut as usize)?.move_name = Some(self.link);
        doc.revisions.push(self.destination);
        Some(self.paste)
    }
}

pub fn take_paste(editor: &mut Session, content: &Fragment) -> Option<u32> {
    editor.pending_move.take()?.match_paste(editor, content)?.publish(&mut editor.doc)
}

pub fn selected_moves(editor: &Session, start: &Pos, stop: &Pos, mark: Option<&Path>) -> (BTreeSet<String>, BTreeSet<u32>) {
    let doc = &editor.doc;
    let mut ids = BTreeSet::new();
    let mut include = |style: &CharProps| {
        ids.extend([style.ins, style.del].into_iter().flatten().filter(|&id| doc.move_name(Some(id)).is_some()));
    };
    for path in doc.paths_between(start, stop) {
        let Some(paragraph) = doc.para(start.story, &path) else { continue };
        if mark == Some(&path) || path != stop.path {
            include(&paragraph.mark)
        }
        let left = if path == start.path { start.off } else { 0 };
        let right = if path == stop.path { stop.off } else { paragraph.len() };
        for (run, properties) in paragraph.run_ranges() {
            if run.start > right {
                break;
            }
            let intersects = if left == right { (run.start..=run.end).contains(&left) } else { run.start < right && left < run.end };
            if intersects {
                include(properties)
            }
        }
    }
    let names = ids.iter().filter_map(|&id| doc.move_name(Some(id))).map(str::to_owned).collect();
    (names, ids)
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct Change {
    insert: bool,
    delete: bool,
}

impl Change {
    fn remove(self, accept: bool) -> bool {
        if accept { self.delete } else { self.insert }
    }
    fn clear(self, properties: &mut CharProps) {
        if self.delete {
            properties.del = None;
        }
        if self.insert {
            properties.ins = None;
        }
    }
}

pub fn resolve(editor: &mut Session, links: &BTreeSet<String>, accept: bool) -> Result<(), CmdError> {
    if links.is_empty() {
        return Ok(());
    }
    let included: Vec<bool> = editor.doc.revisions.iter().map(|r| r.move_name.as_ref().is_some_and(|name| links.contains(name))).collect();
    let matches = |id: Option<u32>| id.and_then(|n| included.get(n as usize)).copied().unwrap_or(false);
    let changes = |props: &CharProps| {
        let edit = Change { insert: matches(props.ins), delete: matches(props.del) };
        (edit.insert || edit.delete).then_some(edit)
    };
    let parts: Vec<_> = editor.doc.parts.keys().copied().map(StoryRef::part).collect();
    let mut pending = Vec::<(Range<usize>, Change)>::new();
    for story in std::iter::once(StoryRef::Body).chain(parts) {
        for path in editor.doc.para_paths(story).into_iter().rev() {
            let Some(original) = editor.doc.para(story, &path) else { continue };
            let boundary = changes(&original.mark);
            // Combine adjacent runs that have the same revision outcome.
            // Backwards mutation keeps the original byte offsets valid.
            for (bytes, style) in original.run_ranges() {
                let Some(edit) = changes(style) else { continue };
                if let Some((prior, action)) = pending.last_mut()
                    && *action == edit
                    && prior.end == bytes.start
                {
                    prior.end = bytes.end;
                } else {
                    pending.push((bytes, edit));
                }
            }
            if !pending.is_empty() {
                let p = editor.doc.para_mut(story, &path)?;
                for (span, edit) in pending.drain(..).rev() {
                    if edit.remove(accept) {
                        p.delete(span.start, span.end)?;
                    } else {
                        p.format(span.start, span.end, &|style| edit.clear(style))?;
                    }
                }
            }
            if let Some(mark) = boundary {
                if mark.remove(accept) && super::join_next_para(editor, story, &path)? {
                    continue;
                }
                let p = editor.doc.para_mut(story, &path)?;
                mark.clear(&mut p.mark);
                p.touch();
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};

    fn press(s: &mut Session, key: &str) -> Value {
        s.run(key, &json!({})).unwrap()
    }
    fn choose(s: &mut Session, a: Pos, b: Pos) {
        s.run("select.range", &json!({"anchor":a,"focus":b})).unwrap();
    }
    fn tracking(input: &str) -> Session {
        let mut s = Session::new(Document::from_text(input));
        s.run("file.setAuthor", &json!({"name":"Kai"})).unwrap();
        s.run("review.trackChanges", &json!({"value":true})).unwrap();
        s
    }
    fn relocate(track: bool, interrupt: bool) -> Session {
        let mut s = tracking("Read it.\nWrite it.\nCheck it.");
        if !track {
            s.run("review.trackingOptions", &json!({"trackMoves":false})).unwrap();
        }
        choose(&mut s, Pos::body(1, 0), Pos::body(2, 0));
        press(&mut s, "edit.cut");
        if interrupt {
            assert!(s.run("format.charStyle", &json!({"style":"unknown-style"})).is_err());
        }
        s.run("caret.set", &json!({"pos":Pos::body(0,0)})).unwrap();
        press(&mut s, "edit.paste");
        let actual: Vec<_> = s.doc.body.iter().map(|b| b.as_para().unwrap().text.as_str()).collect();
        assert_eq!(actual, ["Write it.", "Read it.", "Write it.", "Check it."]);
        s
    }
    fn verify_pair(d: &Document) {
        let p = |n: usize| d.body[n].as_para().unwrap();
        let id = d.move_name(p(0).mark.ins).unwrap();
        for revision in [p(0).runs[0].props.ins, p(2).mark.del, p(2).runs[0].props.del] {
            assert_eq!(d.move_name(revision), Some(id));
        }
        assert!(p(1).runs[0].props.ins.is_none());
    }

    #[test]
    fn linked_marks_and_text_survive_docx() {
        let s = relocate(true, false);
        verify_pair(&s.doc);
        let bytes = docx::write(&s.doc).unwrap();
        verify_pair(&docx::read(&bytes).unwrap());
    }

    #[test]
    fn rejected_formatting_does_not_consume_cut() {
        let mut s = relocate(true, true);
        let changes = press(&mut s, "review.changes");
        let mut kinds = BTreeSet::new();
        for row in changes.as_array().unwrap() {
            assert_eq!(row["move"], "move1");
            kinds.insert(row["kind"].as_str().unwrap());
        }
        assert_eq!(kinds, BTreeSet::from(["moveTo", "moveFrom"]));
    }

    #[test]
    fn disabled_tracking_keeps_independent_revisions() {
        let mut s = relocate(false, false);
        assert!(s.doc.revisions.iter().all(|r| r.move_name.is_none()));
        let records = press(&mut s, "review.changes");
        let kinds: BTreeSet<_> = records
            .as_array()
            .unwrap()
            .iter()
            .map(|r| {
                assert!(r["move"].is_null());
                r["kind"].as_str().unwrap()
            })
            .collect();
        assert_eq!(kinds, BTreeSet::from(["insert", "delete"]));
    }

    #[test]
    fn a_single_word_is_too_short() {
        let mut s = tracking("blue ink");
        choose(&mut s, Pos::body(0, 0), Pos::body(0, 5));
        for id in ["edit.cut", "caret.docEnd", "edit.paste"] {
            press(&mut s, id);
        }
        let list = press(&mut s, "review.changes");
        assert_eq!(list.as_array().unwrap().len(), 2);
        assert_eq!(list[0]["kind"], "delete");
        assert_eq!(list[1]["kind"], "insert");
        assert!(move_sized("“Blue ink!”\u{a0}"));
        assert!(!move_sized("Blue!"));
    }

    fn finish(s: &mut Session, accept: bool) {
        press(s, if accept { "review.accept" } else { "review.reject" });
        let rows: Vec<_> = s.doc.body.iter().map(|p| p.as_para().unwrap().text.as_str()).collect();
        if accept {
            assert_eq!(rows, ["Write it.", "Read it.", "Check it."]);
        } else {
            assert_eq!(rows, ["Read it.", "Write it.", "Check it."]);
        }
        assert_eq!(press(s, "review.changes"), json!([]));
    }

    #[test]
    fn either_end_can_settle_the_pair() {
        for (row, accept) in [(2, true), (0, false)] {
            let mut s = relocate(true, false);
            s.run("caret.set", &json!({"pos":Pos::body(row,3)})).unwrap();
            finish(&mut s, accept);
        }
    }

    #[test]
    fn accepting_a_move_over_a_prior_insertion_removes_the_source() {
        for row in [0, 2] {
            let mut s = relocate(true, false);
            let extra = s.doc.revisions.len() as u32;
            s.doc.revisions.push(Revision::new(RevisionKind::Insert, "Tess", ""));
            let p = s.doc.para_mut(StoryRef::Body, &Path::top(2)).unwrap();
            p.mark.ins = Some(extra);
            p.format(0, p.len(), &|attrs| attrs.ins = Some(extra)).unwrap();
            choose(&mut s, Pos::body(row, 0), Pos::body(row + 1, 0));
            finish(&mut s, true);
        }
    }

    #[test]
    fn use_first_unclaimed_canonical_number() {
        let ids = ["move3", "move1", "move02", "move+2", "move99999999999999999999999999999"];
        let entries = ids.map(|key| {
            let mut r = Revision::new(RevisionKind::Insert, "User", "");
            r.move_name = Some(key.into());
            r
        });
        assert_eq!(fresh_name(&entries), "move2");
    }
}
