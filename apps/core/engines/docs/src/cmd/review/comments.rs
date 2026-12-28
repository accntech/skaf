//! Comment stories, discussion membership and the positions used by the review pane.
use super::super::{now_iso, pos_json, sel_result};
use crate::{CmdError, CmdResult, Selection, Session, p};
use serde_json::{Value, json};
use document::{Comment, Document, InlineObject, Paragraph, PartKind, Pos, StoryRef, para_block};
use std::collections::{HashMap, HashSet, VecDeque};

type Id = u32;

fn requested(args: &Value) -> Result<Option<Id>, CmdError> {
    args.get("id")
        .map(|value| {
            value
                .as_u64()
                .and_then(|n| Id::try_from(n).ok())
                .ok_or_else(|| CmdError::Params("Supply `id` as a non-negative 32-bit JSON integer.".into()))
        })
        .transpose()
}

fn required(args: &Value) -> Result<Id, CmdError> {
    requested(args)?.ok_or_else(|| CmdError::Params("Provide an `id` value.".into()))
}

fn lookup(doc: &Document, id: Id) -> Result<&Comment, CmdError> {
    doc.comments.get(&id).ok_or_else(|| CmdError::Params("The requested comment was not found.".into()))
}

pub(super) fn comments_change(session: &Session) -> Option<&'static str> {
    matches!(session.doc.settings.protection.as_deref(), Some("forms" | "readOnly")).then_some("Document protection prevents this change.")
}

fn create(session: &mut Session, parent: Option<Id>, text: &str) -> Result<(Id, u32), CmdError> {
    let ids = session.doc.comments.keys().copied();
    let id = document::free_id(ids.clone().next_back(), ids, 0).ok_or_else(|| CmdError::Failed("All comment IDs are in use.".into()))?;
    let content = Paragraph::with_text(text, Default::default());
    let part = session.doc.try_add_part(PartKind::Comment, vec![para_block(content)])?;
    let date = now_iso();
    let record = Comment {
        part,
        parent,
        date_utc: Some(date.clone()),
        date,
        initials: session.user_initials(),
        author: session.author.clone(),
        ..Comment::default()
    };
    session.doc.comments.insert(id, record);
    Ok((id, part))
}

pub(super) fn new_comment(session: &mut Session, args: &Value) -> CmdResult {
    let (mut start, mut end) = session.sel.ordered();
    if start == end
        && let Some(line) = session.doc.para_at(&start).filter(|p| !p.is_empty())
    {
        let (from, to) = line.word_at(start.off);
        start.off = from;
        end.off = line.text.get(from..to).map_or(to, |word| from + word.trim_end().len());
    }
    let (id, story) = create(session, None, p::str(args, "text").unwrap_or_default())?;
    // Insert backwards so the left boundary cannot displace the right one.
    for (at, object) in [(end, InlineObject::CommentEnd { id }), (start, InlineObject::CommentStart { id })] {
        session.doc.insert_object(&at, object, &Default::default())?;
    }
    if !(session.prefs.markup.comments && session.balloons_shown()) {
        session.view.comments_pane = true
    }
    Ok(json!({"id":id,"story":story}))
}

pub(super) fn reply(session: &mut Session, args: &Value) -> CmdResult {
    let parent = required(args)?;
    lookup(&session.doc, parent)?;
    let (id, _) = create(session, Some(parent), p::req_str(args, "text")?)?;
    Ok(json!({"id":id}))
}

pub(super) fn edit_comment(session: &mut Session, args: &Value) -> CmdResult {
    let id = required(args)?;
    let text = p::req_str(args, "text")?;
    let target = StoryRef::part(lookup(&session.doc, id)?.part);
    const LIMIT: usize = 10_000;
    let mut lines = text.split('\n');
    if lines.clone().nth(LIMIT).is_some() {
        return Err(CmdError::Params(format!("a comment can have at most {LIMIT} paragraphs")));
    }
    let content = lines.by_ref().map(|line| para_block(Paragraph::with_text(line.trim_end_matches('\r'), Default::default()))).collect();
    session.doc.set_story(target, content)?;
    Ok(json!({"id":id}))
}

#[derive(Clone, Copy)]
enum Edge {
    Open(Id),
    Close(Id),
}
impl Edge {
    fn id(self) -> Id {
        match self {
            Self::Open(id) | Self::Close(id) => id,
        }
    }
}

fn anchors(line: &Paragraph) -> impl Iterator<Item = (usize, Edge)> + '_ {
    line.objects_with_offsets().filter_map(|(offset, obj)| match obj {
        InlineObject::CommentStart { id } => Some((offset, Edge::Open(*id))),
        InlineObject::CommentEnd { id } => Some((offset, Edge::Close(*id))),
        _ => None,
    })
}

fn has_start(doc: &Document, id: Id) -> bool {
    doc.shown_stories().into_iter().any(|story| {
        doc.para_paths(story).into_iter().any(|path| {
            doc.para(story, &path).is_some_and(|line| line.objects.iter().any(|obj| matches!(obj,InlineObject::CommentStart{id:found} if *found==id)))
        })
    })
}

pub fn comment_range_at_caret(session: &Session) -> Option<Id> {
    let caret = &session.sel.drag.end;
    let line = session.doc.para_at(caret)?;
    let mut active = HashMap::new();
    for (at, edge) in anchors(line).take_while(|(at, _)| *at <= caret.off) {
        match edge {
            Edge::Open(id) => {
                active.insert(id, at);
            }
            Edge::Close(id) => {
                if active.remove(&id).is_none() && at == caret.off && session.doc.comments.contains_key(&id) && !has_start(&session.doc, id) {
                    return Some(id);
                }
            }
        }
    }
    active.into_iter().max_by_key(|&(_, at)| at).map(|(id, _)| id)
}

pub(super) fn comment_at_caret(session: &Session) -> Option<Id> {
    comment_range_at_caret(session).or_else(|| {
        let line = session.doc.para_at(&session.sel.drag.end)?;
        anchors(line).next().map(|(_, edge)| edge.id())
    })
}

pub fn resolve_comment_target(session: &Session, args: &Value) -> Result<Id, CmdError> {
    let id = requested(args)?.or_else(|| comment_at_caret(session)).ok_or_else(|| CmdError::Params("Provide an `id` value.".into()))?;
    lookup(&session.doc, id)?;
    Ok(id)
}

/// Stop on the first repeated ID even when an imported file has a parent cycle.
pub fn discussion_root(doc: &Document, mut id: Id) -> Id {
    let mut visited = HashSet::new();
    while let Some(next) = doc.comments.get(&id).and_then(|entry| entry.parent) {
        if !visited.insert(id) || !doc.comments.contains_key(&next) {
            break;
        }
        id = next;
    }
    id
}

/// Preserve sibling order and process each edge at most once.
fn discussion(doc: &Document, roots: impl IntoIterator<Item = Id>) -> Vec<Id> {
    let mut pending: VecDeque<_> = roots.into_iter().collect();
    if pending.is_empty() {
        return Vec::new();
    }
    let mut replies: HashMap<Id, Vec<Id>> = HashMap::new();
    for (&id, note) in &doc.comments {
        if let Some(parent) = note.parent {
            replies.entry(parent).or_default().push(id)
        }
    }
    let mut visited = HashSet::new();
    let mut ordered = Vec::new();
    while let Some(id) = pending.pop_front() {
        if visited.insert(id) {
            ordered.push(id);
            if let Some(next) = replies.remove(&id) {
                pending.extend(next)
            }
        }
    }
    ordered
}

pub(super) fn resolve_comment(session: &mut Session, args: &Value) -> CmdResult {
    let focus = resolve_comment_target(session, args)?;
    let resolved = match p::bool(args, "value") {
        Some(value) => value,
        None => !lookup(&session.doc, focus)?.resolved,
    };
    let doc = &mut session.doc;
    let thread = discussion(doc, [discussion_root(doc, focus)]);
    thread.into_iter().for_each(|key| {
        if let Some(comment) = doc.comments.get_mut(&key) {
            comment.resolved = resolved
        }
    });
    sel_result(session)
}

pub(in crate::cmd) fn remove_anchors(doc: &mut Document, discard: impl Fn(Id) -> bool) -> Result<(), CmdError> {
    let matches = |item: &InlineObject| matches!(item, InlineObject::CommentStart{id} | InlineObject::CommentEnd{id} if discard(*id));
    let parts: Vec<_> = doc.parts.keys().copied().collect();
    let mut affected = Vec::new();
    for story in std::iter::once(StoryRef::Body).chain(parts.into_iter().map(StoryRef::part)) {
        doc.visit_paragraphs(story, |path, line| {
            if line.objects.iter().any(matches) {
                affected.push(document::Path(path.to_vec()));
            }
        });
        for path in affected.drain(..) {
            doc.para_mut(story, &path)?.remove_objects_where(matches);
        }
    }
    Ok(())
}

fn erase(doc: &mut Document, ids: &[Id]) -> Result<(), CmdError> {
    if ids.is_empty() {
        return Ok(());
    }
    let remove: HashSet<_> = ids.iter().copied().collect();
    remove_anchors(doc, |id| remove.contains(&id))?;
    // Never remove an unrelated story if a malformed comment points at it.
    let mut orphaned = HashSet::new();
    for id in ids {
        if let Some(note) = doc.comments.remove(id) {
            orphaned.insert(note.part);
        }
    }
    for note in doc.comments.values() {
        orphaned.remove(&note.part);
    }
    for part in orphaned {
        if doc.parts.get(&part).is_some_and(|p| p.kind == PartKind::Comment) {
            doc.parts.remove(&part);
        }
    }
    Ok(())
}

pub(super) fn delete_comment(session: &mut Session, args: &Value) -> CmdResult {
    let explicit = requested(args)?;
    let doc = &session.doc;
    let ids = if p::bool(args, "resolved") == Some(true) {
        discussion(doc, doc.comments.iter().filter_map(|(&id, entry)| entry.resolved.then_some(id)))
    } else if p::bool(args, "all") == Some(true) {
        doc.comments.keys().copied().collect()
    } else {
        let id = explicit.or_else(|| comment_at_caret(session)).ok_or_else(|| CmdError::Params("The chosen position has no comment.".into()))?;
        lookup(doc, id)?;
        discussion(doc, [id])
    };
    erase(&mut session.doc, &ids)?;
    session.clamp_selection();
    Ok(json!({"deleted":ids}))
}

type Entry = (Id, Option<Pos>);

/// Keep the first end marker as a provisional point anchor. A later start
/// invalidates it. This avoids sorting by part IDs or rescanning earlier text.
fn collect(doc: &Document, stories: &[StoryRef]) -> Vec<Entry> {
    let mut result = Vec::with_capacity(doc.comments.len());
    let mut starts = HashSet::new();
    let mut points = HashMap::new();
    for &story in stories {
        for path in doc.para_paths(story) {
            let Some(line) = doc.para(story, &path).filter(|p| !p.objects.is_empty()) else { continue };
            for (off, edge) in anchors(line) {
                let id = edge.id();
                match edge {
                    Edge::Open(_) => {
                        starts.insert(id);
                        if let Some(index) = points.remove(&id) {
                            let slot: &mut Entry = &mut result[index];
                            slot.1 = None;
                        }
                    }
                    Edge::Close(_) => {
                        if starts.contains(&id) || !doc.comments.contains_key(&id) || points.contains_key(&id) {
                            continue;
                        }
                        points.insert(id, result.len());
                    }
                }
                result.push((id, Some(Pos::new(story, path.clone(), off))));
            }
        }
    }
    result.retain(|(_, pos)| pos.is_some());
    result.extend(doc.comments.keys().filter(|key| !starts.contains(*key) && !points.contains_key(*key)).map(|&id| (id, None)));
    result
}

pub fn comment_list(session: &Session) -> Vec<Entry> {
    let doc = &session.doc;
    if doc.comments.is_empty() {
        return Vec::new();
    }
    collect(doc, &doc.shown_stories())
}

pub fn comment_anchor_ranges(session: &Session) -> HashMap<Id, (Pos, Pos)> {
    let doc = &session.doc;
    let mut starts: HashMap<Id, Pos> = HashMap::new();
    let mut ends: HashMap<Id, Pos> = HashMap::new();
    if doc.comments.is_empty() {
        return HashMap::new();
    }
    for story in doc.shown_stories() {
        for path in doc.para_paths(story) {
            let Some(line) = doc.para(story, &path).filter(|p| !p.objects.is_empty()) else { continue };
            for (off, edge) in anchors(line) {
                let id = edge.id();
                if !doc.comments.contains_key(&id) {
                    continue;
                }
                let pos = Pos::new(story, path.clone(), off);
                match edge {
                    Edge::Open(_) => {
                        starts.entry(id).or_insert(pos);
                    }
                    Edge::Close(_) => {
                        ends.insert(id, pos);
                    }
                }
            }
        }
    }
    let mut ranges = HashMap::new();
    for (&id, start) in &starts {
        let end = ends.get(&id).cloned().unwrap_or_else(|| start.clone());
        ranges.insert(id, (start.clone(), end));
    }
    for (id, end) in ends {
        ranges.entry(id).or_insert_with(|| (end.clone(), end));
    }
    ranges
}

pub(super) fn list_comments(session: &mut Session, _: &Value) -> CmdResult {
    let doc = &session.doc;
    let data = comment_list(session).into_iter().filter_map(|(id, position)| {
        let entry = doc.comments.get(&id)?;
        let text = doc.plain_text(StoryRef::part(entry.part));
        let anchor = position.as_ref().map(pos_json);
        Some(json!({"author":entry.author,"date":entry.date,"id":id,"parent":entry.parent,
                    "resolved":entry.resolved,"anchor":anchor,"text":text}))
    });
    Ok(Value::Array(data.collect()))
}

pub(super) fn nav_comment(session: &mut Session, dir: i32) -> CmdResult {
    if session.doc.comments.is_empty() {
        return sel_result(session);
    }
    let stories = session.doc.shown_stories();
    let positions = collect(&session.doc, &stories);
    let rank: HashMap<_, _> = stories.into_iter().enumerate().map(|(i, story)| (story, i)).collect();
    let focus = &session.sel.drag.end;
    let mut targets = positions.iter().filter_map(|(_, pos)| pos.as_ref());
    let compare = |pos: &&Pos| {
        let Some(index) = rank.get(&focus.story) else { return false };
        let order = (rank.get(&pos.story), &pos.path, pos.off).cmp(&(Some(index), &focus.path, focus.off));
        if dir > 0 { order.is_gt() } else { order.is_lt() }
    };
    let chosen = if dir > 0 {
        targets.clone().find(compare).or_else(|| targets.next())
    } else {
        targets.clone().rfind(compare).or_else(|| targets.next_back())
    };
    if let Some(target) = chosen {
        session.sel = Selection::caret(target.clone());
    }
    sel_result(session)
}
