//! Store enough of each formatting change to review or reverse it.

use std::{collections::HashMap, fmt::Write, ops::Range, sync::Arc};

use serde::Serialize;
use serde_json::{Value, json};
use skaf_docs_model::{
    Block, Document, Paragraph, Path, Revision, RevisionKind, StoryRef,
    para::Run,
    props::{CellProps, CharProps, NumRef, ParaProps, PropChange, RowProps, TableProps, VMerge},
    section::SectionProps,
    styles::{Style, StyleSheet},
    table::{Cell, Row, Table},
};

use crate::{CmdError, Session};

const CONTAINER_LIMIT: usize = 16;
type Change<T> = Option<Box<PropChange<T>>>;
type Update<T> = Option<Change<T>>;

#[derive(Clone, Copy)]
enum Authorship<'a> {
    Original(&'a [Revision]),
    OwnerMask(&'a [bool]),
    Single(Option<u32>),
}

struct Journal<'a> {
    author: &'a str,
    date: &'a str,
    original: Authorship<'a>,
    log: &'a mut Vec<Revision>,
    new_revision: Option<u32>,
}

impl<'a> Journal<'a> {
    fn for_paragraph(author: &'a str, date: &'a str, log: &'a mut Vec<Revision>, origin: Option<u32>) -> Self {
        Self { original: Authorship::Single(origin), author, date, log, new_revision: None }
    }
    fn author_was(&self, id: u32) -> bool {
        match self.original {
            Authorship::Original(revisions) => revisions.get(id as usize).is_some_and(|entry| entry.author == self.author),
            Authorship::OwnerMask(mask) => mask.get(id as usize).copied().unwrap_or(false),
            Authorship::Single(own) => own == Some(id),
        }
    }

    fn tracking_id(&mut self) -> Option<u32> {
        if self.new_revision.is_none() {
            let previous =
                self.log.iter().rposition(|entry| entry.kind == RevisionKind::Format && entry.author == self.author && entry.instant() == self.date);
            let id = u32::try_from(previous.unwrap_or(self.log.len())).ok()?;
            if previous.is_none() {
                self.log.push(super::made_revision(RevisionKind::Format, self.author.into(), self.date.into()));
            }
            self.new_revision = Some(id);
        }
        self.new_revision
    }

    fn compare<T: PartialEq + Clone>(&mut self, earlier: &T, current: &T, extract: fn(&T) -> T, entry: fn(&T) -> &Change<T>) -> Update<T> {
        if earlier == current {
            return None;
        }
        self.changed(extract(earlier), extract(current), entry(earlier), entry(current))
    }

    fn changed<T: PartialEq + Clone>(&mut self, earlier: T, current: T, original: &Change<T>, existing: &Change<T>) -> Update<T> {
        let revision = if earlier == current {
            if existing.is_some() {
                return None;
            }
            original.clone()
        } else {
            let owned = original.as_deref().filter(|record| self.author_was(record.edit.revision));
            let (baseline, id) = if let Some(record) = owned { (record.edit.previous.clone(), Some(record.edit.revision)) } else { (earlier, None) };
            if baseline == current {
                None
            } else {
                let id = id.or_else(|| self.tracking_id())?;
                PropChange::boxed(id, baseline)
            }
        };
        if revision == *existing { None } else { Some(revision) }
    }

    fn span_changes(&mut self, original: &Paragraph, current: &Paragraph) -> Vec<(Range<usize>, Change<CharProps>)> {
        let mut changes = Vec::new();
        let mut original_ranges = original.run_ranges();
        let mut current_ranges = current.run_ranges();
        let mut left = original_ranges.next();
        let mut right = current_ranges.next();

        while let (Some((earlier, a)), Some((now, b))) = (&left, &right) {
            let from = earlier.start.max(now.start);
            let to = earlier.end.min(now.end);
            let advance_old = earlier.end <= now.end;
            let advance_new = earlier.end >= now.end;
            let own_insertion = b.ins.and_then(|id| self.log.get(id as usize)).is_some_and(|rev| rev.author == self.author);
            if from < to
                && !own_insertion
                && current.text.is_char_boundary(from)
                && current.text.is_char_boundary(to)
                && let Some(change) = self.compare(*a, *b, CharProps::formatting, |props| &props.fmt_change)
            {
                changes.push((from..to, change));
            }
            if advance_old {
                left = original_ranges.next();
            }
            if advance_new {
                right = current_ranges.next();
            }
        }
        changes
    }

    fn paragraph(&mut self, original: &Paragraph, current: &mut Paragraph) {
        let spans = self.span_changes(original, current);
        let mark = self.compare(&original.mark, &current.mark, CharProps::formatting, |props| &props.fmt_change);
        let props = self.compare(&original.props, &current.props, ParaProps::formatting, |props| &props.fmt_change);
        let formatted = !spans.is_empty() || mark.is_some() || props.is_some();
        if !spans.is_empty() {
            write_span_changes(current, spans);
        }
        if let Some(record) = mark {
            current.mark.fmt_change = record;
        }
        if let Some(record) = props {
            current.props.fmt_change = record;
        }
        if formatted {
            current.normalize();
            current.touch();
        }
    }

    fn section(&mut self, original: &Paragraph, current: &mut Paragraph) {
        if let Some((old, new)) = original.section.as_deref().zip(current.section.as_deref_mut())
            && let Some(change) = self.compare(old, new, section_format, |props| &props.fmt_change)
        {
            new.fmt_change = change;
        }
    }

    fn document_blocks(&mut self, original: &[Arc<Block>], current: &mut [Arc<Block>], depth: usize) {
        if original.len() != current.len() || depth > CONTAINER_LIMIT {
            return;
        }
        for (prior, active) in original.iter().zip(current) {
            if Arc::ptr_eq(prior, active) {
                continue;
            }
            match (prior.as_ref(), active.as_ref()) {
                (Block::Text(before), Block::Text(after)) if before.text == after.text => {
                    if let Block::Text(after) = Arc::make_mut(active) {
                        self.paragraph(before, after);
                        self.section(before, after);
                    }
                }
                (Block::Grid(before), Block::Grid(after)) if before.rows.len() == after.rows.len() && before.grid == after.grid => {
                    if let Block::Grid(after) = Arc::make_mut(active) {
                        self.table(before, after, depth);
                    }
                }
                _ => {}
            }
        }
    }

    fn table(&mut self, before: &Table, after: &mut Table, depth: usize) {
        if let Some(change) = self.compare(&before.props, &after.props, table_format, |props| &props.fmt_change) {
            after.props.fmt_change = change;
        }
        for (previous, row) in before.rows.iter().zip(&mut after.rows) {
            if let Some(change) = self.compare(&previous.props, &row.props, row_format, |props| &props.fmt_change) {
                row.props.fmt_change = change;
            }
            if previous.cells.len() != row.cells.len() {
                continue;
            }
            for (previous, cell) in previous.cells.iter().zip(&mut row.cells) {
                if let Some(change) = self.compare(&previous.props, &cell.props, comparable_cell, |props| &props.fmt_change) {
                    cell.props.fmt_change = change;
                }
                self.document_blocks(&previous.blocks, &mut cell.blocks, depth + 1);
            }
        }
    }

    fn styles(&mut self, baseline: &StyleSheet, current: &mut StyleSheet) {
        let mut by_id = HashMap::with_capacity(baseline.styles.len());
        for style in &baseline.styles {
            by_id.entry(style.id.as_str()).or_insert(style);
        }
        for style in &mut current.styles {
            let Some(&before) = by_id.get(style.id.as_str()).filter(|&&original| original != style) else { continue };
            let separate = self.new_revision;
            let keeping = before
                .para_change
                .iter()
                .map(|change| change.edit.revision)
                .chain(before.chr_change.iter().map(|change| change.edit.revision))
                .find(|&id| self.author_was(id));
            if let Some(id) = keeping {
                self.new_revision = Some(id);
            }
            if let Some(change) = self.changed(before.para.formatting(), style.para.formatting(), &before.para_change, &style.para_change) {
                style.para_change = change;
            }
            if let Some(change) = self.changed(before.chr.formatting(), style.chr.formatting(), &before.chr_change, &style.chr_change) {
                style.chr_change = change;
            }
            if keeping.is_some() {
                self.new_revision = separate;
            }
        }
    }
}

/// Merge sorted changes with the live runs in one pass. Each input range
/// comes from one overlap of two runs, so it is contained in a live run.
fn write_span_changes(para: &mut Paragraph, spans: Vec<(Range<usize>, Change<CharProps>)>) {
    let mut patches = spans.into_iter().peekable();
    let mut out = Vec::with_capacity(para.runs.len());
    let mut start: usize = 0;
    for run in std::mem::take(&mut para.runs) {
        let end = start.saturating_add(run.len);
        while let Some((range, change)) = patches.next_if(|(range, _)| range.end <= end) {
            let gap = range.start.saturating_sub(start);
            if gap != 0 {
                Run::new(gap, run.props.clone()).coalesce_into(&mut out);
            }
            let mut props = run.props.clone();
            props.fmt_change = change;
            Run::new(range.len(), props).coalesce_into(&mut out);
            start = range.end;
        }
        Run::new(end - start, run.props).coalesce_into(&mut out);
        start = end;
    }
    para.runs = out;
}

fn table_format(props: &TableProps) -> TableProps {
    let mut result = props.clone();
    result.fmt_change = None;
    result
}

fn row_format(props: &RowProps) -> RowProps {
    let mut result = props.clone();
    result.fmt_change = None;
    result
}

fn cell_format(props: &CellProps) -> CellProps {
    let mut result = props.clone();
    result.fmt_change = None;
    result.merge_change = None;
    result
}

fn comparable_cell(props: &CellProps) -> CellProps {
    let mut result = cell_format(props);
    result.span = 0;
    result.vmerge = VMerge::None;
    result
}

fn section_format(props: &SectionProps) -> SectionProps {
    let mut result = props.clone();
    result.fmt_change = None;
    result.headers = Default::default();
    result.footers = Default::default();
    result
}

fn tracking(session: &Session) -> bool {
    session.doc.settings.track_changes && session.prefs.markup.track_formatting
}

pub(crate) fn record(session: &mut Session, command: &str, original: &Document) {
    let skip = command.starts_with("file.")
        || command.starts_with("review.accept")
        || command.starts_with("review.reject")
        || matches!(command, "edit.undo" | "edit.redo" | "review.compare" | "review.combine");
    if skip || !tracking(session) {
        return;
    }
    let date = super::now_iso();
    let doc = &mut session.doc;
    let mut writer = Journal {
        author: &session.author,
        date: &date,
        original: Authorship::Original(&original.revisions),
        log: &mut doc.revisions,
        new_revision: None,
    };
    writer.document_blocks(&original.body, &mut doc.body, 0);
    for (id, live) in &mut doc.parts {
        if let Some(before) = original.parts.get(id) {
            writer.document_blocks(&before.blocks, &mut live.blocks, 0);
        }
    }
    if !Arc::ptr_eq(&original.styles, &doc.styles) {
        writer.styles(&original.styles, Arc::make_mut(&mut doc.styles));
    }
}

/// Lightweight ownership snapshot for edits that update text and paragraph properties together.
pub(crate) struct ParaPropTracker {
    own: Vec<bool>,
    date: String,
}

impl ParaPropTracker {
    pub(crate) fn new(session: &Session) -> Self {
        if tracking(session) {
            Self { own: session.doc.revisions.iter().map(|rev| rev.author == session.author).collect(), date: super::now_iso() }
        } else {
            Self { own: Vec::new(), date: String::new() }
        }
    }

    pub(crate) fn changed(&self, session: &mut Session, before: &ParaProps, after: &ParaProps) -> Change<ParaProps> {
        if !tracking(session) {
            return after.fmt_change.clone();
        }
        let mut journal = Journal {
            author: &session.author,
            date: &self.date,
            original: Authorship::OwnerMask(&self.own),
            log: &mut session.doc.revisions,
            new_revision: None,
        };
        journal.compare(before, after, ParaProps::formatting, |p| &p.fmt_change).unwrap_or_else(|| after.fmt_change.clone())
    }
}

pub(crate) fn record_para_props(session: &mut Session, story: StoryRef, path: &Path, before: &ParaProps) -> Result<(), CmdError> {
    if !tracking(session) {
        return Ok(());
    }
    let Some(after) = session.doc.para(story, path).map(|paragraph| paragraph.props.clone()) else { return Ok(()) };
    let owner = before
        .fmt_change
        .as_ref()
        .map(|change| change.edit.revision)
        .filter(|&id| session.doc.revisions.get(id as usize).is_some_and(|rev| rev.author == session.author));
    let date = super::now_iso();
    let mut journal = Journal::for_paragraph(&session.author, &date, &mut session.doc.revisions, owner);
    if let Some(delta) = journal.compare(before, &after, ParaProps::formatting, |props| &props.fmt_change) {
        let paragraph = session.doc.para_mut(story, path)?;
        paragraph.props.fmt_change = delta;
        paragraph.touch();
    }
    Ok(())
}

pub(crate) fn compare_formatting(before: &Paragraph, after: &mut Paragraph, revisions: &mut Vec<Revision>, author: &str, date: &str) -> bool {
    let mut journal = Journal::for_paragraph(author, date, revisions, None);
    journal.paragraph(before, after);
    journal.new_revision.is_some()
}

/// Serialize formatting differences in two passes. Added and changed
/// properties come first, followed by those reset to their default values.
pub fn diff<T: Serialize>(old: &T, new: &T) -> Vec<Value> {
    let (Ok(Value::Object(previous)), Ok(Value::Object(current))) = (serde_json::to_value(old), serde_json::to_value(new)) else {
        return Vec::new();
    };
    let mut updated: Vec<_> = current.iter().filter(|(field, value)| previous.get(*field) != Some(*value)).collect();
    let mut reset: Vec<_> = previous.iter().filter(|(field, _)| !current.contains_key(*field)).collect();
    // The workspace can enable JSON insertion order through another package.
    // Keep the review output stable when feature resolution changes.
    updated.sort_unstable_by_key(|(field, _)| *field);
    reset.sort_unstable_by_key(|(field, _)| *field);
    updated
        .into_iter()
        .map(|(field, value)| json!({"prop": field, "value": value}))
        .chain(reset.into_iter().map(|(field, value)| {
            let default = if value.is_boolean() { Value::Bool(false) } else { Value::Null };
            json!({"prop": field, "value": default})
        }))
        .collect()
}

fn describe_slot<T: Serialize>(current: &T, slot: &Change<T>, extract: fn(&T) -> T) -> Vec<Value> {
    slot.as_ref().map_or_else(Vec::new, |history| diff(&extract(&history.edit.previous), &extract(current)))
}

pub fn char_diff(props: &CharProps) -> Vec<Value> {
    describe_slot(props, &props.fmt_change, CharProps::formatting)
}

pub fn para_diff(props: &ParaProps) -> Vec<Value> {
    describe_slot(props, &props.fmt_change, ParaProps::formatting)
}

pub fn table_diff(props: &TableProps) -> Vec<Value> {
    describe_slot(props, &props.fmt_change, table_format)
}

pub fn row_diff(props: &RowProps) -> Vec<Value> {
    describe_slot(props, &props.fmt_change, row_format)
}

pub fn cell_diff(props: &CellProps) -> Vec<Value> {
    describe_slot(props, &props.fmt_change, cell_format)
}

pub fn section_diff(props: &SectionProps) -> Vec<Value> {
    describe_slot(props, &props.fmt_change, section_format)
}

pub fn style_diffs(style: &Style) -> Vec<(u32, Vec<Value>)> {
    let para = style.para_change.as_ref().map(|history| {
        (history.edit.revision, json!({"prop": "para", "value": diff(&history.edit.previous.formatting(), &style.para.formatting())}))
    });
    let chr = style
        .chr_change
        .as_ref()
        .map(|history| (history.edit.revision, json!({"prop": "chr", "value": diff(&history.edit.previous.formatting(), &style.chr.formatting())})));
    match (para, chr) {
        (Some((first, p)), Some((second, c))) if first == second => vec![(first, vec![p, c])],
        (left, right) => left.into_iter().chain(right).map(|(rev, value)| (rev, vec![value])).collect(),
    }
}

fn readable(name: &str) -> String {
    let mut result = String::new();
    let mut letters = name.chars().take(64);
    if let Some(first) = letters.next() {
        result.extend(first.to_uppercase());
    }
    for next in letters {
        if next.is_uppercase() {
            result.push(' ');
            result.extend(next.to_lowercase());
        } else {
            result.push(next);
        }
    }
    result
}

pub fn describe(changes: &[Value]) -> String {
    let mut result = String::from("Formatted");
    for (index, entry) in changes.iter().enumerate() {
        result.push_str(if index == 0 { ": " } else { ", " });
        let label = readable(entry["prop"].as_str().unwrap_or_default());
        match &entry["value"] {
            Value::Bool(true) => result.push_str(&label),
            Value::Bool(false) => {
                let _ = write!(result, "Not {}", label.to_lowercase());
            }
            Value::Null => {
                let _ = write!(result, "{label}: (default)");
            }
            Value::String(text) => {
                let _ = write!(result, "{label}: {text}");
            }
            Value::Number(number) => {
                let decimal = number.as_f64().filter(|n| n.is_finite()).unwrap_or_default();
                let decimal = format!("{decimal:.2}");
                let _ = write!(result, "{label}: {}", decimal.trim_end_matches('0').trim_end_matches('.'));
            }
            value => {
                let _ = write!(result, "{label}: {value}");
            }
        }
    }
    result
}

pub fn resolve_char(props: &mut CharProps, accept: bool) {
    if let Some(history) = props.fmt_change.take().filter(|_| !accept) {
        *props = CharProps {
            ins: props.ins,
            del: props.del,
            link: props.link.take(),
            link_location: props.link_location.take(),
            link_history: props.link_history,
            link_tooltip: props.link_tooltip.take(),
            link_target_frame: props.link_target_frame.take(),
            smart_tags: props.smart_tags.take(),
            ..history.edit.previous.formatting()
        };
    }
}

pub fn resolve_para(props: &mut ParaProps, accept: bool) {
    props.num_change = None;
    if let Some(history) = props.fmt_change.take().filter(|_| !accept) {
        *props = history.edit.previous.formatting();
    }
}

pub(crate) fn recompute_inherited_numbering(sheet: &mut StyleSheet) -> Vec<String> {
    const CHAIN_LIMIT: usize = 32;
    let inherited = |style: &Style| style.numbering_from_base.then_some(style.para.numbering).flatten();
    if !sheet.styles.iter().any(|style| inherited(style).is_some()) {
        return Vec::new();
    }
    let updates = {
        let mut by_id = HashMap::with_capacity(sheet.styles.len());
        for (index, style) in sheet.styles.iter().enumerate() {
            by_id.entry(style.id.as_str()).or_insert(index);
        }
        let parents: Vec<_> = sheet.styles.iter().map(|style| style.based_on.as_deref().and_then(|id| by_id.get(id)).copied()).collect();
        let mut result = Vec::new();
        for (index, style) in sheet.styles.iter().enumerate() {
            let Some(previous) = inherited(style) else { continue };
            if parents[index].is_none() {
                continue;
            }

            // Descendants retain their level and take the nearest explicit list.
            // Imported style chains can contain cycles and unresolvable bases.
            let mut visited = [usize::MAX; CHAIN_LIMIT];
            let mut length = 0;
            let mut current = parents[index];
            let mut source = None;
            while let Some(parent) = current {
                if length == CHAIN_LIMIT || visited[..length].contains(&parent) {
                    break;
                }
                let base = &sheet.styles[parent];
                if source.is_none() && !base.numbering_from_base {
                    source = base.para.numbering;
                }
                visited[length] = parent;
                length += 1;
                current = parents[parent];
            }
            let next = source.map(|number| NumRef::new(number.num(), previous.level()));
            if next != Some(previous) {
                let depth = if current.is_none() && length < CHAIN_LIMIT { length + 1 } else { usize::MAX };
                result.push((depth, index, next));
            }
        }
        result
    };

    let mut updates = updates;
    updates.sort_unstable_by_key(|&(depth, index, _)| (depth, index));
    updates
        .into_iter()
        .map(|(_, index, next)| {
            let target = &mut sheet.styles[index];
            target.para.numbering = next;
            target.id.clone()
        })
        .collect()
}

fn review_pending(blocks: &[Arc<Block>], depth: usize) -> bool {
    depth <= CONTAINER_LIMIT
        && blocks.iter().any(|block| match block.as_ref() {
            Block::Text(paragraph) => paragraph.section.as_ref().is_some_and(|section| section.fmt_change.is_some()),
            Block::Grid(table) => table_pending(table, depth),
        })
}

fn table_pending(table: &Table, depth: usize) -> bool {
    table.props.fmt_change.is_some()
        || table.rows.iter().any(|row| {
            row.props.fmt_change.is_some()
                || row
                    .cells
                    .iter()
                    .any(|cell| cell.props.fmt_change.is_some() || cell.props.merge_change.is_some() || review_pending(&cell.blocks, depth + 1))
        })
}

pub fn resolve_containers(blocks: &mut [Arc<Block>], accept: bool, depth: usize) {
    if depth > CONTAINER_LIMIT {
        return;
    }
    for block in blocks {
        if !review_pending(std::slice::from_ref(block), depth) {
            continue;
        }
        match Arc::make_mut(block) {
            Block::Text(para) => {
                if let Some(section) = &mut para.section {
                    resolve_section(section, accept);
                    para.touch();
                }
            }
            Block::Grid(table) => {
                resolve_table(table, accept);
                for row in &mut table.rows {
                    resolve_row(row, accept);
                    for cell in &mut row.cells {
                        resolve_cell(cell, accept);
                        resolve_containers(&mut cell.blocks, accept, depth + 1);
                    }
                }
            }
        }
    }
}

pub fn resolve_table(table: &mut Table, accept: bool) {
    if let Some(record) = table.props.fmt_change.take().filter(|_| !accept) {
        table.props = record.edit.previous;
        table.props.fmt_change = None;
    }
}

pub fn resolve_row(row: &mut Row, accept: bool) {
    if let Some(record) = row.props.fmt_change.take().filter(|_| !accept) {
        row.props = record.edit.previous;
        row.props.fmt_change = None;
    }
}

pub fn resolve_cell(cell: &mut Cell, accept: bool) {
    let live = &mut cell.props;
    live.merge_change = None;
    if let Some(record) = live.fmt_change.take().filter(|_| !accept) {
        let (span, merge) = (live.span, live.vmerge);
        *live = record.edit.previous;
        live.span = span;
        live.vmerge = merge;
        live.fmt_change = None;
        live.merge_change = None;
    }
}

fn resolve_style_value<T>(property: &mut T, delta: &mut Change<T>, choose: Option<u32>, accept: bool) {
    let restore = delta.take_if(|change| choose.is_none_or(|id| change.edit.revision == id));
    if let Some(change) = restore.filter(|_| !accept) {
        *property = change.edit.previous;
    }
}

pub fn resolve_style(style: &mut Style, accept: bool) {
    resolve_style_value(&mut style.para, &mut style.para_change, None, accept);
    resolve_style_value(&mut style.chr, &mut style.chr_change, None, accept);
}

pub fn resolve_style_rev(style: &mut Style, rev: u32, accept: bool) {
    resolve_style_value(&mut style.para, &mut style.para_change, Some(rev), accept);
    resolve_style_value(&mut style.chr, &mut style.chr_change, Some(rev), accept);
}

pub fn resolve_section(section: &mut SectionProps, accept: bool) {
    if let Some(history) = section.fmt_change.take().filter(|_| !accept) {
        let headers = std::mem::take(&mut section.headers);
        let footers = std::mem::take(&mut section.footers);
        *section = history.edit.previous;
        section.fmt_change = None;
        section.headers = headers;
        section.footers = footers;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tracked_formatting_diff_splits_utf8_runs_and_preserves_links_on_reject() {
        let original_mark = CharProps { bold: Some(true), ..CharProps::default() };
        let tracked_mark = CharProps { link: Some("https://example.org/".into()), link_tooltip: Some("link".into()), ..CharProps::default() };
        let mut original = Paragraph::new();
        original.text.push_str("é界a");
        original.runs = vec![Run::new(2, original_mark), Run::new(4, CharProps::default())];
        let mut current = Paragraph::new();
        current.text.clone_from(&original.text);
        current.runs.push(Run::new(current.text.len(), tracked_mark));
        let mut revisions = Vec::new();
        assert!(compare_formatting(&original, &mut current, &mut revisions, "Ada", "2026-01-01T00:00:00Z"));
        assert_eq!(current.runs.iter().map(|run| run.len).collect::<Vec<_>>(), [2, 4]);
        assert_eq!(revisions.len(), 1);
        assert!(current.runs[0].props.fmt_change.is_some());
        assert!(current.runs[1].props.fmt_change.is_none());
        resolve_char(&mut current.runs[0].props, false);
        assert_eq!(current.runs[0].props.bold, Some(true));
        assert_eq!(current.runs[0].props.link_tooltip.as_deref(), Some("link"));
    }
}
