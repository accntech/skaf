//! Selection removal and revision handling shared by typing and commands.
use super::{CmdError, Session, canvas, controls, local_offset_secs, now_iso, text};
use skaf_docs_model::{Paragraph, PartKind, Path, Pos, Revision, RevisionKind, StoryRef};
use std::collections::{BTreeSet, HashSet};
use std::ops::Range;

pub(crate) fn anchored_text_boxes_before_delete(editor: &Session) -> Option<BTreeSet<u32>> {
    let doc = &editor.doc;
    if doc.settings.track_changes {
        return None;
    }
    doc.parts.values().any(|part| part.body.next.is_some() && part.kind == PartKind::TextBox).then(|| doc.shown_text_boxes())
}

pub(crate) fn repair_deleted_text_boxes(editor: &mut Session, old: &BTreeSet<u32>) {
    let doc = &mut editor.doc;
    let visible = doc.shown_text_boxes();
    let gone: HashSet<_> = old.difference(&visible).copied().collect();
    if gone.is_empty() {
        return;
    }
    for chain in doc.text_box_chains() {
        let Some((&root, rest)) = chain.split_first() else { continue };
        if !gone.contains(&root) {
            continue;
        }
        if let Some(id) = rest.iter().find(|id| visible.contains(id))
            && let Some(source) = doc.parts.get_mut(&root)
        {
            source.body.next = None;
            let story = std::mem::take(&mut source.blocks);
            if let Some(part) = doc.parts.get_mut(id) {
                part.blocks = story;
            }
        }
    }
    // Only bridge links that actually lost an anchor. Bound walks even if
    // a damaged file contains a ring or several links to the same box.
    let mut traversed = HashSet::new();
    for id in old.intersection(&visible) {
        let next = |id: &u32| doc.parts.get(id).and_then(|p| p.body.next);
        let Some(first) = next(id).filter(|to| gone.contains(to)) else { continue };
        let mut candidate = Some(first);
        traversed.clear();
        while let Some(node) = candidate {
            if node == *id || !traversed.insert(node) {
                candidate = None;
                break;
            }
            if !gone.contains(&node) {
                break;
            }
            candidate = next(&node);
        }
        if let Some(member) = doc.parts.get_mut(id) {
            member.body.next = candidate;
        }
    }
}

pub fn made_revision(kind: RevisionKind, author: String, utc: String) -> Revision {
    let stamp = match crate::io_ext::word_date(&utc, local_offset_secs) {
        Some(local) => local,
        None => utc.clone(),
    };
    Revision::made_at(kind, author, stamp, utc)
}

pub fn new_revision(editor: &mut Session, kind: RevisionKind) -> u32 {
    let stamp = now_iso();
    let reserved = editor.pending_move.as_ref().map(|item| item.rev as usize);
    let history = &mut editor.doc.revisions;
    for i in (0..history.len()).rev() {
        let record = &history[i];
        if Some(i) != reserved && record.kind == kind && record.move_name.is_none() && record.author == editor.author && record.instant() == stamp {
            return i as u32;
        }
    }
    let next = history.len();
    history.push(made_revision(kind, editor.author.clone(), stamp));
    next as u32
}

fn following(path: &Path) -> Path {
    path.with_last(path.last().saturating_add(1))
}
pub fn has_next_para(editor: &Session, story: StoryRef, path: &Path) -> bool {
    editor.doc.para(story, &following(path)).is_some()
}
pub fn join_next_para(editor: &mut Session, story: StoryRef, path: &Path) -> Result<bool, CmdError> {
    let next = following(path);
    let doc = &mut editor.doc;
    let Some(right) = doc.para(story, &next) else { return Ok(false) };
    let terminator = right.mark.clone();
    let start = Pos::new(story, path.clone(), doc.para(story, path).map_or(0, Paragraph::len));
    doc.delete_range(&start, &Pos::new(story, next, 0))?;
    let combined = doc.para_mut(story, path)?;
    combined.mark = terminator;
    combined.touch();
    Ok(true)
}
pub fn remove_empty_para(editor: &mut Session, story: StoryRef, path: &Path) -> Result<bool, CmdError> {
    let can_remove = editor.doc.para(story, path).is_some_and(|p| p.section.is_none() && p.is_empty()) && has_next_para(editor, story, path);
    if can_remove {
        editor.doc.remove_block(story, path)?;
    }
    Ok(can_remove)
}

#[derive(Debug)]
pub(crate) enum SelectionDelete {
    Unchanged(Pos),
    Changed(Pos),
}

impl SelectionDelete {
    pub(crate) fn changed(&self) -> bool {
        matches!(self, Self::Changed(_))
    }

    pub(crate) fn position(&self) -> &Pos {
        match self {
            Self::Unchanged(at) | Self::Changed(at) => at,
        }
    }

    pub(crate) fn into_position(self) -> Pos {
        match self {
            Self::Unchanged(at) | Self::Changed(at) => at,
        }
    }
}

pub(crate) fn delete_selection_effect(editor: &mut Session) -> Result<SelectionDelete, CmdError> {
    let (start, end) = editor.sel.ordered();
    delete_bounds(editor, start, &end)
}

pub(crate) fn delete_bounds(editor: &mut Session, left: Pos, right: &Pos) -> Result<SelectionDelete, CmdError> {
    if &left == right {
        return Ok(SelectionDelete::Unchanged(left));
    }
    canvas::check_member_replacement(editor)?;
    controls::check_delete(editor, &left, right)?;
    let (at, changed) = if editor.doc.settings.track_changes {
        let changed = mark(editor, &left, right, None)?;
        (left, changed)
    } else {
        (editor.doc.delete_range(&left, right)?, true)
    };
    editor.sel = crate::Selection::caret(at.clone());
    Ok(if changed { SelectionDelete::Changed(at) } else { SelectionDelete::Unchanged(at) })
}

pub fn delete_selection(editor: &mut Session) -> Result<Pos, CmdError> {
    text::delete_text_selection_effect(editor).map(SelectionDelete::into_position)
}

fn span(begin: &Pos, end: &Pos, path: &Path, length: usize) -> Range<usize> {
    let left = if begin.path == *path { begin.off } else { 0 };
    let right = if end.path == *path { end.off } else { length };
    left..right
}
fn runs<'a>(line: &'a Paragraph, bounds: Range<usize>) -> impl Iterator<Item = (Range<usize>, Option<u32>)> + 'a {
    line.run_ranges().filter_map(move |(part, style)| {
        if style.del.is_some() || part.start >= bounds.end || part.end <= bounds.start {
            return None;
        }
        Some((part.start.max(bounds.start)..part.end.min(bounds.end), style.ins))
    })
}

fn mark(editor: &mut Session, begin: &Pos, end: &Pos, mut revision: Option<u32>) -> Result<bool, CmdError> {
    let story = begin.story;
    let mut edits = Vec::new();
    let mut changed = false;
    // Removing an insertion physically changes later byte positions. Walk
    // backward, including when the paragraph mark itself was inserted.
    for path in editor.doc.paths_between(begin, end).into_iter().rev() {
        let Some(line) = editor.doc.para(story, &path) else { continue };
        let ours = |id: Option<u32>| id.and_then(|k| editor.doc.revisions.get(k as usize)).is_some_and(|r| r.author == editor.author);
        let boundary =
            if path != end.path && line.mark.del.is_none() && has_next_para(editor, story, &path) { Some(ours(line.mark.ins)) } else { None };
        let selected = span(begin, end, &path, line.len());
        edits.extend(runs(line, selected).map(|(bytes, author)| (bytes, ours(author))));
        if edits.is_empty() && boundary.is_none() {
            continue;
        }
        let key = *revision.get_or_insert_with(|| new_revision(editor, RevisionKind::Delete));
        changed = true;
        let row = editor.doc.para_mut(story, &path)?;
        for (bytes, erase) in edits.drain(..).rev() {
            if erase {
                row.delete(bytes.start, bytes.end)?;
            } else {
                row.format(bytes.start, bytes.end, &|props| props.del = Some(key))?;
            }
        }
        match boundary {
            Some(true) => {
                join_next_para(editor, story, &path)?;
            }
            Some(false) => {
                row.mark.del = Some(key);
                row.touch();
            }
            None => {}
        }
    }
    Ok(changed)
}

pub(crate) fn track_delete(editor: &mut Session, begin: &Pos, end: &Pos) -> Result<Pos, CmdError> {
    mark(editor, begin, end, None)?;
    Ok(begin.clone())
}

pub(crate) fn track_delete_as(editor: &mut Session, begin: &Pos, end: &Pos, id: u32) -> Result<bool, CmdError> {
    mark(editor, begin, end, Some(id))
}
