//! Keep presentation order independent of the overlapping document ranges.
use super::{Scope, after, fmt_revisions, position};
use crate::Session;
use serde_json::Value;
use skaf_docs_model::{Block, CharProps, Document, Paragraph, Path, Pos, StoryRef};
use std::collections::HashSet;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Kind {
    Insert,
    Delete,
    MoveSource,
    MoveDestination,
    Format,
    Merge,
    Split,
}

impl Kind {
    pub(super) fn name(self) -> &'static str {
        match self {
            Self::Insert => "insert",
            Self::Delete => "delete",
            Self::MoveSource => "moveFrom",
            Self::MoveDestination => "moveTo",
            Self::Format => "format",
            Self::Merge => "cellMerge",
            Self::Split => "cellSplit",
        }
    }

    fn of(doc: &Document, props: &CharProps) -> Option<(Self, u32)> {
        if let Some(revision) = props.ins {
            let kind = if doc.move_name(Some(revision)).is_some() { Self::MoveDestination } else { Self::Insert };
            Some((kind, revision))
        } else {
            let revision = props.del?;
            let kind = if doc.move_name(Some(revision)).is_some() { Self::MoveSource } else { Self::Delete };
            Some((kind, revision))
        }
    }
}

pub(super) struct Entry {
    pub start: Pos,
    pub end: Pos,
    pub kind: Kind,
    pub revision: u32,
    pub properties: Vec<Value>,
    pub scope: Option<Scope>,
    pub style: Option<String>,
}

impl Entry {
    fn new(kind: Kind, revision: u32, start: Pos, end: Pos) -> Self {
        Self { start, end, kind, revision, properties: Vec::new(), scope: None, style: None }
    }

    fn point(kind: Kind, revision: u32, at: Pos) -> Self {
        Self::new(kind, revision, at.clone(), at)
    }
}

struct Index<'a> {
    doc: &'a Document,
    formatting_only: bool,
    details: bool,
    output: Vec<Entry>,
}

impl Index<'_> {
    fn container(&mut self, route: &[u32], point: &impl Fn(usize) -> Pos) {
        let Some((table_key, row_index, cell_index)) = Path(route.to_vec()).cell() else { return };
        let Some(table) = self.doc.table(StoryRef::Body, &table_key) else { return };
        let Some(row) = table.rows.get(row_index) else { return };
        let Some(cell) = row.cells.get(cell_index) else { return };
        if cell.blocks.iter().position(|block| block.as_para().is_some()) != route.last().map(|&i| i as usize) {
            return;
        }
        let mut format = |scope, revision, properties| {
            let mut change = Entry::point(Kind::Format, revision, point(0));
            change.scope = Some(scope);
            change.properties = properties;
            self.output.push(change);
        };
        if cell_index == 0 {
            if row_index == 0
                && let Some(edit) = &table.props.fmt_change
            {
                format(Scope::Table, edit.edit.revision, if self.details { fmt_revisions::table_diff(&table.props) } else { Vec::new() });
            }
            if let Some(edit) = &row.props.fmt_change {
                format(Scope::Row, edit.edit.revision, if self.details { fmt_revisions::row_diff(&row.props) } else { Vec::new() });
            }
        }
        if let Some(edit) = &cell.props.fmt_change {
            format(Scope::Cell, edit.edit.revision, if self.details { fmt_revisions::cell_diff(&cell.props) } else { Vec::new() });
        }
        if !self.formatting_only
            && let Some(edit) = cell.props.merge_change
        {
            let event = if edit.current().is_some() { Kind::Merge } else { Kind::Split };
            let mut entry = Entry::point(event, edit.rev, point(0));
            entry.scope = Some(Scope::Merge);
            self.output.push(entry);
        }
    }

    fn paragraph(&mut self, route: &[u32], para: &Paragraph) {
        let point = |byte| position(StoryRef::Body, route, byte);
        let mut preceding_format = None;
        if route.len() > 1 {
            self.container(route, &point);
        }
        if let Some(change) = &para.props.fmt_change {
            let mut entry = Entry::new(Kind::Format, change.edit.revision, point(0), point(para.len()));
            // A zero-length paragraph-format entry can share a boundary with the
            // first run. Use actual diffs for coalescing even during navigation.
            entry.properties = fmt_revisions::para_diff(&para.props);
            preceding_format = Some(self.output.len());
            self.output.push(entry);
        }
        for (range, style) in para.run_ranges() {
            // An insertion/deletion pair separates distinct formatting entries
            // even when the caller asks only for the formatting results.
            if let Some((kind, revision)) = Kind::of(self.doc, style) {
                preceding_format = None;
                if !self.formatting_only {
                    self.output.push(Entry::new(kind, revision, point(range.start), point(range.end)));
                }
            }
            let Some(edit) = &style.fmt_change else {
                continue;
            };
            let properties = fmt_revisions::char_diff(style);
            let prior: Option<&mut Entry> = preceding_format.and_then(|i| self.output.get_mut(i));
            if let Some(entry) =
                prior.filter(|entry| entry.revision == edit.edit.revision && entry.end.off == range.start && entry.properties == properties)
            {
                entry.end.off = range.end;
            } else {
                let mut entry = Entry::new(Kind::Format, edit.edit.revision, point(range.start), point(range.end));
                entry.properties = properties;
                preceding_format = Some(self.output.len());
                self.output.push(entry);
            }
        }
        if let Some(change) = &para.mark.fmt_change {
            let mut entry = Entry::point(Kind::Format, change.edit.revision, point(para.len()));
            if self.details {
                entry.properties = fmt_revisions::char_diff(&para.mark);
            }
            self.output.push(entry);
        }
        if !self.formatting_only
            && let Some((kind, revision)) = Kind::of(self.doc, &para.mark)
        {
            let from = point(para.len());
            let to = after(self.doc, &from);
            self.output.push(Entry::new(kind, revision, from, to));
        }
        if let Some(section) = &para.section
            && let Some(change) = &section.fmt_change
        {
            let mut entry = Entry::point(Kind::Format, change.edit.revision, point(para.len()));
            if self.details {
                entry.properties = fmt_revisions::section_diff(section);
            }
            self.output.push(entry);
        }
    }
}

fn build(doc: &Document, formatting_only: bool, details: bool) -> Vec<Entry> {
    let mut builder = Index { doc, formatting_only, details, output: Vec::new() };
    let start = doc.start_of(StoryRef::Body);
    for style in &doc.styles.styles {
        for (revision, values) in fmt_revisions::style_diffs(style) {
            let mut item = Entry::point(Kind::Format, revision, start.clone());
            item.style = Some(style.id.clone());
            if details {
                item.properties = values;
            }
            builder.output.push(item);
        }
    }
    doc.visit_paragraphs(StoryRef::Body, |route, para| builder.paragraph(route, para));
    let section = &doc.last_section;
    if let Some(history) = &section.fmt_change {
        let mut item = Entry::point(Kind::Format, history.edit.revision, doc.end_of(StoryRef::Body));
        item.scope = Some(Scope::FinalSection);
        if details {
            item.properties = fmt_revisions::section_diff(section);
        }
        builder.output.push(item);
    }
    builder.output
}

pub(super) fn entries(editor: &Session, details: bool) -> Vec<Entry> {
    build(&editor.doc, false, details)
}

pub fn format_changes(editor: &Session) -> Vec<(Pos, String, Vec<Value>, Option<String>)> {
    build(&editor.doc, true, true)
        .into_iter()
        .map(|entry| {
            let author = editor.doc.revisions.get(entry.revision as usize).map(|r| r.author.clone()).unwrap_or_default();
            (entry.start, author, entry.properties, entry.style)
        })
        .collect()
}

pub fn move_changes(editor: &Session) -> Vec<(Pos, String, bool)> {
    let doc = &editor.doc;
    let mut output = Vec::new();
    if !doc.revisions.iter().any(|record| record.move_name.is_some()) {
        return output;
    }
    let mut found = HashSet::new();
    doc.visit_paragraphs(StoryRef::Body, |route, para| {
        let spans = para.run_ranges().map(|(span, props)| (span.start, props));
        for (byte, props) in spans.chain([(para.len(), &para.mark)]) {
            let Some((kind, revision)) = Kind::of(doc, props) else { continue };
            if matches!(kind, Kind::MoveSource | Kind::MoveDestination) {
                let source = kind == Kind::MoveSource;
                if let Some(record) = doc.revisions.get(revision as usize)
                    && found.insert((record.move_name.as_deref().unwrap_or_default(), source))
                {
                    output.push((position(StoryRef::Body, route, byte), record.author.clone(), source));
                }
            }
        }
    });
    output
}

pub fn has_format_changes(doc: &Document) -> bool {
    if doc.last_section.fmt_change.is_some() || doc.styles.styles.iter().any(|style| style.para_change.is_some() || style.chr_change.is_some()) {
        return true;
    }
    let mut remaining = vec![doc.body.iter()];
    while let Some(branch) = remaining.last_mut() {
        match branch.next().map(AsRef::as_ref) {
            Some(Block::Text(para)) => {
                if para.props.fmt_change.is_some()
                    || para.section.as_ref().is_some_and(|section| section.fmt_change.is_some())
                    || para.mark.fmt_change.is_some()
                    || para.runs.iter().any(|run| run.props.fmt_change.is_some())
                {
                    return true;
                }
            }
            Some(Block::Grid(table)) => {
                if table.props.fmt_change.is_some()
                    || table.rows.iter().any(|row| row.props.fmt_change.is_some() || row.cells.iter().any(|cell| cell.props.fmt_change.is_some()))
                {
                    return true;
                }
                for row in &table.rows {
                    for cell in &row.cells {
                        if !cell.blocks.is_empty() {
                            remaining.push(cell.blocks.iter());
                        }
                    }
                }
            }
            None => {
                remaining.pop();
            }
        }
    }
    false
}
