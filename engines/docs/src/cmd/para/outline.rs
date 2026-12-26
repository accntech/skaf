//! Paragraph movement, ordering, and outline levels.

use std::{cmp::Ordering, ops::RangeInclusive, sync::Arc};

use serde_json::Value;
use skaf_docs_model::{
    Block, Document, InlineObject, Paragraph, Path, Pos, StoryRef,
    collate::{SortKey, sort_key},
    props::ParaProps,
    styles::StyleSheet,
};

use crate::{
    CmdError, CmdResult, Selection, Session,
    cmd::{default_lang, outline, para_lang, sel_result, selected_paths},
    p,
};

use super::{format::drop_direct_indents, lists::touch_all};

fn shared_container(start: &Pos, end: &Pos) -> bool {
    start.story == end.story && start.path.parent() == end.path.parent()
}

fn selected_blocks(start: &Pos, end: &Pos) -> RangeInclusive<usize> {
    let first = start.path.last();
    let last = end.path.last();
    first..=last - usize::from(last > first && end.off == 0)
}

pub(super) fn move_paras(session: &mut Session, up: bool) -> CmdResult {
    if let Some(result) = outline::move_shown(session, up) {
        return result;
    }
    let (start, end) = session.sel.ordered();
    if !shared_container(&start, &end) {
        return Err(CmdError::Failed("Select paragraphs within one story or table cell before moving them.".into()));
    }
    let selected = selected_blocks(&start, &end);
    let (first, last) = (*selected.start(), *selected.end());
    let container = session.doc.container(start.story, &start.path).ok_or_else(bad_range)?;
    let count = container.len();
    let adjacent = if up {
        first.checked_sub(1).ok_or_else(|| CmdError::Failed("The item is already at the top.".into()))?
    } else {
        last.checked_add(1).filter(|&index| index < count).ok_or_else(|| CmdError::Failed("The item is already at the bottom.".into()))?
    };
    if container.get(adjacent).and_then(|block| block.as_para()).is_none() {
        return Err(CmdError::Failed("A table occupies the target location.".into()));
    }
    let affected = first.min(adjacent)..=last.max(adjacent);
    let blocks = container.get(affected.clone()).ok_or_else(bad_range)?;
    if blocks.iter().any(|block| block.as_para().is_some_and(|para| para.section.is_some())) {
        return Err(CmdError::Failed("Choose a destination within the current section.".into()));
    }
    let len = blocks.len();
    let slice = session.doc.container_mut(start.story, &start.path)?.get_mut(affected).ok_or_else(bad_range)?;
    slice.rotate_left(if up { 1 } else { len - 1 });

    let adjust = |position: &Pos| {
        let mut result = position.clone();
        let index = result.path.last();
        if selected.contains(&index) {
            result.path = result.path.with_last(if up { index - 1 } else { index + 1 });
        } else if !up && index == adjacent {
            let following = adjacent + 1;
            let (index, offset) = if following < count { (following, 0) } else { (adjacent, usize::MAX) };
            (result.path, result.off) = (result.path.with_last(index), offset);
        }
        session.doc.clamp(&result)
    };
    session.sel = Selection::new(adjust(&session.sel.drag.start), adjust(&session.sel.drag.end));
    session.goal_x = None;
    sel_result(session)
}

fn bad_range() -> CmdError {
    CmdError::Failed("bad range".into())
}

fn level(doc: &Document, formatting: &ParaProps) -> Option<u8> {
    doc.styles.resolve_para(formatting).outline_level.filter(|&depth| depth < 9).map(|depth| depth + 1)
}

pub(crate) fn set_heading(session: &mut Session, story: StoryRef, path: &Path, heading: Option<u8>) -> Result<(), CmdError> {
    // Fail before installing styles if the selected paragraph was removed.
    if heading.is_some() && session.doc.para(story, path).is_none() {
        session.doc.para_mut(story, path)?;
    }
    let style = heading.map(|level| ensure_heading_style(session, level.clamp(1, 9)));
    let line = session.doc.para_mut(story, path)?;
    line.props.outline_level = None;
    line.props.style = style;
    line.touch();
    Ok(())
}

pub(crate) fn ensure_heading_style(session: &mut Session, heading: u8) -> String {
    let id = format!("Heading{heading}");
    if session.doc.styles.get(&id).is_none() {
        let companion = format!("{id}Char");
        import_styles(session, &[&companion, &id], false);
    }
    id
}

fn import_styles(session: &mut Session, roots: &[&str], dependencies: bool) {
    let builtin = StyleSheet::builtin();
    let mut queue = roots.to_vec();
    let mut changed = false;
    while let Some(id) = queue.pop() {
        if session.doc.styles.get(id).is_some() {
            continue;
        }
        let Some(entry) = builtin.get(id) else { continue };
        if dependencies {
            if session.doc.styles.find(&entry.name).is_some() {
                continue;
            }
            if let Some(parent) = &entry.based_on {
                queue.push(parent)
            }
            if let Some(peer) = &entry.linked {
                queue.push(peer)
            }
        }
        Arc::make_mut(&mut session.doc.styles).upsert(entry.clone());
        changed = true;
    }
    if changed {
        touch_all(session)
    }
}

pub(crate) fn ensure_builtin_style(session: &mut Session, id: &str) {
    if session.doc.styles.get(id).is_none() {
        import_styles(session, &[id], true)
    }
}

fn prior_heading(doc: &Document, start: &Pos) -> u8 {
    doc.para_paths(start.story)
        .into_iter()
        .rev()
        .skip_while(|path| path >= &start.path)
        .find_map(|path| doc.para(start.story, &path).and_then(|para| level(doc, &para.props)))
        .unwrap_or(1)
}

pub(super) fn outline_step(session: &mut Session, promote: bool) -> CmdResult {
    let collapsed = outline::hidden_subheadings(session);
    let (start, end) = session.sel.ordered();
    let paths =
        if session.cell_range().is_some_and(|range| !range.stream) { selected_paths(session) } else { session.doc.paths_between(&start, &end) };
    let mut changed = false;
    let mut body_level = None;
    for path in paths {
        let Some(para) = session.doc.para(start.story, &path) else { continue };
        if let Some(mut number) = para.props.numbering.filter(|reference| reference.num() != 0) {
            let old = number.level();
            number.set_level(if promote { old.saturating_sub(1) } else { old.saturating_add(1).min(8) });
            if number.level() != old {
                let target = session.doc.para_mut(start.story, &path)?;
                target.props.numbering = Some(number);
                drop_direct_indents(&mut target.props);
                target.touch();
                changed = true;
            }
            continue;
        }
        let next = match (level(&session.doc, &para.props), promote) {
            (Some(old), true) if old > 1 => old - 1,
            (Some(old), false) if old < 9 => old + 1,
            (None, true) => *body_level.get_or_insert_with(|| prior_heading(&session.doc, &start)),
            _ => continue,
        };
        set_heading(session, start.story, &path, Some(next))?;
        changed = true;
    }
    if !changed {
        return Err(CmdError::Failed(
            if promote { "Select a heading that can move up a level." } else { "Select a heading that can move down a level." }.into(),
        ));
    }
    for (block, depth) in collapsed {
        let next = if promote { depth.saturating_sub(1).max(1) } else { depth.saturating_add(1).min(9) };
        if depth != next {
            set_heading(session, StoryRef::Body, &Path::top(block), Some(next))?;
        }
    }
    sel_result(session)
}

fn contains_open_control(paragraph: &Paragraph) -> bool {
    let balance = paragraph.objects.iter().try_fold(0usize, |depth, object| match object {
        InlineObject::ControlStart { .. } => depth.checked_add(1),
        InlineObject::ControlEnd => depth.checked_sub(1),
        _ => Some(depth),
    });
    balance != Some(0)
}

struct SortEntry {
    prefix: Option<f64>,
    collation: SortKey,
    block: Arc<Block>,
}

impl SortEntry {
    fn from_block(block: &Arc<Block>, lang: Option<&str>) -> Self {
        let text = block.as_para().map(Paragraph::plain_text).unwrap_or_default();
        let leading = text.trim_start().as_bytes().iter().take_while(|byte| byte.is_ascii_digit()).count();
        let prefix = text.trim_start()[..leading].parse::<f64>().ok();
        Self { prefix, collation: sort_key(&text, lang), block: block.clone() }
    }

    fn compare(&self, right: &Self) -> Ordering {
        match (self.prefix, right.prefix) {
            (Some(a), Some(b)) => a.total_cmp(&b),
            (Some(_), None) => Ordering::Less,
            (None, Some(_)) => Ordering::Greater,
            (None, None) => Ordering::Equal,
        }
        .then_with(|| self.collation.cmp(&right.collation))
    }
}

pub(super) fn sort(session: &mut Session, request: &Value) -> CmdResult {
    let (start, end) = session.sel.ordered();
    if !shared_container(&start, &end) {
        return Err(CmdError::Failed("Keep the paragraphs to sort in one story or table cell.".into()));
    }
    let range = selected_blocks(&start, &end);
    let blocks = session.doc.container(start.story, &start.path).and_then(|container| container.get(range.clone())).ok_or_else(bad_range)?;
    for (offset, block) in blocks.iter().enumerate() {
        let para = block.as_para().ok_or_else(|| CmdError::Failed("Sort table contents with Sort on the Table tab.".into()))?;
        if offset + 1 < blocks.len() && para.section.is_some() {
            return Err(CmdError::Failed("Keep section breaks outside the paragraphs you sort.".into()));
        }
    }
    if blocks.iter().filter_map(|block| block.as_para()).any(contains_open_control) {
        return Err(CmdError::Failed("Keep content control edges within a single paragraph when sorting.".into()));
    }

    let language = session.doc.para_at(&start).and_then(|para| para_lang(&session.doc, para)).or_else(|| default_lang(session));
    let reverse = p::bool(request, "descending").unwrap_or(false);
    let mut ordered: Vec<_> = blocks.iter().map(|block| SortEntry::from_block(block, language.as_deref())).collect();
    // Section properties belong to the boundary at the end of the selected range.
    let boundary = if let Some(source) = ordered.last_mut().filter(|entry| entry.block.as_para().is_some_and(|para| para.section.is_some()))
        && let Block::Text(para) = Arc::make_mut(&mut source.block)
    {
        para.touch();
        para.section.take()
    } else {
        None
    };
    ordered.sort_by(|a, b| if reverse { b.compare(a) } else { a.compare(b) });
    if let Some(section) = boundary
        && let Some(last) = ordered.last_mut()
        && let Block::Text(para) = Arc::make_mut(&mut last.block)
    {
        para.section = Some(section);
        para.touch();
    }
    let target = session.doc.container_mut(start.story, &start.path)?.get_mut(range).ok_or_else(bad_range)?;
    for (slot, entry) in target.iter_mut().zip(ordered) {
        *slot = entry.block;
    }
    session.sel = Selection::new(Pos { off: 0, ..start }, end);
    sel_result(session)
}
