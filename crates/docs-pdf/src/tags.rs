use std::collections::{BTreeMap, HashMap};
use std::num::NonZeroU32;
use std::sync::Arc;

use skaf_docs_model::Table;
use skaf_docs_model::props::VMerge;

use super::{ArtifactType, DocPath, Document, Draw, GraphicKind, Node, StoryRef, TableHeaderScope, Tag, TagGroup, TagKind, TagTree};

pub(crate) fn holds_picture(draw: &Draw) -> bool {
    contains_draw(draw, |item| matches!(item, Draw::Image { .. }))
}

pub(crate) fn holds_text(draw: &Draw) -> bool {
    contains_draw(draw, |item| matches!(item, Draw::Glyphs { .. } | Draw::Turned { .. }))
}

fn contains_draw(root: &Draw, test: impl Fn(&Draw) -> bool) -> bool {
    let mut stack: Vec<&[Draw]> = Vec::new();
    let mut node = root;
    loop {
        if test(node) {
            return true;
        }
        if let Draw::Clip { items, .. } | Draw::Rotated { items, .. } = node
            && let Some((first, rest)) = items.split_first()
        {
            if !rest.is_empty() {
                stack.push(rest);
            }
            node = first;
            continue;
        }
        let Some(siblings) = stack.last_mut() else { return false };
        let Some((next, rest)) = siblings.split_first() else { return false };
        *siblings = rest;
        node = next;
        if rest.is_empty() {
            stack.pop();
        }
    }
}

pub(crate) fn figure_alt(alt: &str, kind: Option<GraphicKind>) -> &str {
    match kind {
        Some(kind) if alt.trim().is_empty() => kind.noun(),
        _ => alt,
    }
}

pub(crate) struct TagEntry {
    pub(crate) kind: TagKind,
    pub(crate) children: Vec<Node>,
    pub(crate) source: Option<TagSource>,
    /// Page and reading-order index, even when draw order differs.
    pub(crate) at: (usize, usize),
}

pub(crate) struct TagSource {
    pub(crate) story: StoryRef,
    // The writer's paragraph index borrows the same path allocation.
    pub(crate) indices: Arc<[u32]>,
}

#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Role<'a> {
    Para(usize),
    Artifact(ArtifactType),
    /// Generated artwork has no editable document position.
    Illustration,
    /// A figure attached to a specific paragraph or nested story.
    Anchored {
        story: StoryRef,
        path: &'a DocPath,
    },
}

impl<'a> Role<'a> {
    pub(crate) fn figure(at: Option<(StoryRef, &'a DocPath)>) -> Self {
        match at {
            Some((story, path)) => Self::Anchored { story, path },
            None => Self::Illustration,
        }
    }
}

#[derive(Default)]
struct Section {
    items: Vec<Structure>,
    // Index the latest table fragment in this section. A continued table can join
    // that fragment on the same page or while it is still the final item.
    latest: HashMap<usize, usize>,
}

enum Structure {
    Text(TagGroup),
    TextBox { id: u32, page: usize, section: Section },
    Table(Fragment),
}

struct Fragment {
    table: usize,
    page: usize,
    rows: BTreeMap<usize, BTreeMap<usize, Section>>,
    continuation: bool,
    sequence: Option<usize>,
}

#[derive(Default)]
struct TableIndex<'a> {
    ids: HashMap<StoryRef, HashMap<Vec<u32>, usize>>,
    tables: Vec<TableInfo<'a>>,
}

struct TableInfo<'a> {
    source: Option<&'a Table>,
    headers: usize,
    span_starts: HashMap<(usize, usize), u32>,
}

impl<'a> TableIndex<'a> {
    fn id(&mut self, doc: &'a Document, story: StoryRef, path: &[u32]) -> usize {
        let ids = self.ids.entry(story).or_default();
        if let Some(&id) = ids.get(path) {
            return id;
        }

        let path = DocPath(path.to_vec());
        let source = doc.table(story, &path);
        let headers = source.map_or(0, |table| table.rows.iter().take_while(|row| row.props.header).count());
        let span_starts = source.map_or_else(HashMap::new, vertical_spans);
        let id = self.tables.len();
        self.tables.push(TableInfo { source, headers, span_starts });
        ids.insert(path.0, id);
        id
    }
}

/// Scan bottom-up. A continuation is live only if the next row also starts one at the
/// same grid coordinate, so each table cell is examined once even in tall merged columns.
fn vertical_spans(table: &Table) -> HashMap<(usize, usize), u32> {
    let mut after = HashMap::<usize, u32>::new();
    let mut here = HashMap::new();
    let mut spans = HashMap::new();
    for (row_idx, row) in table.rows.iter().enumerate().rev() {
        let mut col = row.first_grid();
        for (cell_idx, cell) in row.cells.iter().enumerate() {
            match cell.props.vmerge {
                VMerge::Continue => {
                    let count = after.get(&col).copied().unwrap_or(0).saturating_add(1);
                    here.entry(col).or_insert(count);
                }
                VMerge::Restart => {
                    if let Some(&below) = after.get(&col) {
                        spans.insert((row_idx, cell_idx), below.saturating_add(1));
                    }
                }
                _ => {}
            }
            col = col.saturating_add(cell.span());
        }
        std::mem::swap(&mut here, &mut after);
        here.clear();
    }
    spans
}

impl Section {
    fn cell(&mut self, table: usize, page: usize, row: usize, cell: usize) -> Option<&mut Section> {
        let reused = self
            .latest
            .get(&table)
            .copied()
            .filter(|&i| i + 1 == self.items.len() || matches!(&self.items[i], Structure::Table(fragment) if fragment.page == page));
        let index = if let Some(index) = reused {
            index
        } else {
            let index = self.items.len();
            self.items.push(Structure::Table(Fragment { table, page, rows: BTreeMap::new(), continuation: false, sequence: None }));
            self.latest.insert(table, index);
            index
        };
        let Structure::Table(fragment) = self.items.get_mut(index)? else { return None };
        fragment.page = page;
        Some(fragment.rows.entry(row).or_default().entry(cell).or_default())
    }

    fn text_box(&mut self, id: u32, page: usize) -> Option<&mut Section> {
        if !matches!(self.items.last(), Some(Structure::TextBox { id: current, page: at, .. }) if *current == id && *at == page) {
            self.items.push(Structure::TextBox { id, page, section: Section::default() });
        }
        match self.items.last_mut()? {
            Structure::TextBox { section, .. } => Some(section),
            _ => None,
        }
    }
}

pub(crate) fn build_tag_tree(doc: &Document, tags: Vec<TagEntry>) -> TagTree {
    let mut root = Section::default();
    let mut tables = TableIndex::default();
    for TagEntry { kind, children, source, at: (page, _) } in tags {
        if children.is_empty() && source.as_ref().is_none_or(|source| source.indices.len() < 4) {
            continue;
        }
        let section = match &source {
            Some(TagSource { story: StoryRef(Some(id)), .. })
                if doc.parts.get(id).is_some_and(|part| part.kind == skaf_docs_model::PartKind::TextBox) =>
            {
                let Some(section) = root.text_box(*id, page) else { continue };
                section
            }
            _ => &mut root,
        };
        insert(doc, &mut tables, section, source.as_ref(), page, (!children.is_empty()).then(|| TagGroup::with_children(kind, children)));
    }

    let mut previous = vec![None; tables.tables.len()];
    let mut seen = vec![false; tables.tables.len()];
    let mut ends = Vec::new();
    mark_fragments(&mut root, &tables.tables, &mut previous, &mut seen, &mut ends, false);
    let mut tree = TagTree::new().with_lang(doc.styles.default_chr.lang.clone());
    for item in root.items {
        tree.push(tag_group(item, &tables.tables, &ends));
    }
    tree
}

fn insert<'a>(
    doc: &'a Document,
    tables: &mut TableIndex<'a>,
    mut section: &mut Section,
    source: Option<&TagSource>,
    page: usize,
    group: Option<TagGroup>,
) {
    if let Some(TagSource { story, indices }) = source {
        for offset in (0..indices.len().saturating_sub(3)).step_by(3) {
            let table = tables.id(doc, *story, &indices[..=offset]);
            let Some(cell) = section.cell(table, page, indices[offset + 1] as usize, indices[offset + 2] as usize) else { return };
            section = cell;
        }
    }
    if let Some(group) = group {
        section.items.push(Structure::Text(group));
    }
}

/// Link successive fragments so spanning cells stop at the page break. Tables inside
/// repeated headers are copies, so they do not mark new boundaries for the original table.
fn mark_fragments(
    section: &mut Section,
    info: &[TableInfo<'_>],
    previous: &mut [Option<usize>],
    seen: &mut [bool],
    ends: &mut Vec<Option<usize>>,
    is_copy: bool,
) {
    for item in &mut section.items {
        match item {
            Structure::Text(_) => {}
            Structure::TextBox { section, .. } => mark_fragments(section, info, previous, seen, ends, is_copy),
            Structure::Table(fragment) => {
                let id = fragment.table;
                let headers = info[id].headers;
                fragment.continuation = std::mem::replace(&mut seen[id], true);
                if !is_copy {
                    let first = fragment.rows.range(headers..).next().or_else(|| fragment.rows.first_key_value()).map_or(0, |(&row, _)| row);
                    let current = ends.len();
                    ends.push(None);
                    if let Some(last) = previous[id].replace(current) {
                        ends[last] = Some(first);
                    }
                    fragment.sequence = Some(current);
                }
                for (&row, cells) in &mut fragment.rows {
                    let is_copy = is_copy || (fragment.continuation && row < headers);
                    for cell in cells.values_mut() {
                        mark_fragments(cell, info, previous, seen, ends, is_copy);
                    }
                }
            }
        }
    }
}

fn child_nodes(section: Section, tables: &[TableInfo<'_>], ends: &[Option<usize>]) -> Vec<Node> {
    section.items.into_iter().map(|item| Node::Group(tag_group(item, tables, ends))).collect()
}

fn tag_group(item: Structure, tables: &[TableInfo<'_>], ends: &[Option<usize>]) -> TagGroup {
    match item {
        Structure::Text(group) => group,
        Structure::TextBox { section, .. } => TagGroup::with_children(Tag::Section, child_nodes(section, tables, ends)),
        Structure::Table(fragment) => {
            let table = &tables[fragment.table];
            let next = fragment.sequence.and_then(|i| ends[i]);
            let end = next.map(|next| next.max(fragment.rows.last_key_value().map_or(0, |(&last, _)| last.saturating_add(1))));
            let mut spans = HashMap::<usize, usize>::new();
            let mut rows = Vec::with_capacity(fragment.rows.len());
            for (row, mut contents) in fragment.rows {
                let header = row < table.headers;
                let remaining = end.map_or(u32::MAX, |end| u32::try_from(end.saturating_sub(row).max(1)).unwrap_or(u32::MAX));
                let source = table.source.and_then(|table| table.rows.get(row));
                let mut nodes = Vec::with_capacity(source.map_or(contents.len(), |row| row.cells.len()));
                if let Some(source) = source {
                    let mut grid = source.first_grid();
                    for (i, cell) in source.cells.iter().enumerate() {
                        let children = contents.remove(&i);
                        let cols = cell.span();
                        let columns = grid..grid.saturating_add(cols);
                        let covered = children.is_none()
                            && cell.props.vmerge == VMerge::Continue
                            && columns.clone().all(|col| spans.get(&col).is_some_and(|&until| row < until));
                        if !covered {
                            let rows = table.span_starts.get(&(row, i)).copied().unwrap_or(1).min(remaining);
                            if rows > 1 {
                                let end = row.saturating_add(rows as usize);
                                for col in columns {
                                    spans.entry(col).and_modify(|until| *until = (*until).max(end)).or_insert(end);
                                }
                            }
                            nodes.push(cell_tag(header, cols, rows, children, tables, ends));
                        }
                        grid = grid.saturating_add(cols);
                    }
                }
                nodes.extend(contents.into_values().map(|section| cell_tag(header, 1, 1, Some(section), tables, ends)));
                rows.push(Node::Group(TagGroup::with_children(Tag::TR, nodes)));
            }
            TagGroup::with_children(Tag::Table, rows)
        }
    }
}

fn cell_tag(header: bool, cols: usize, rows: u32, contents: Option<Section>, tables: &[TableInfo<'_>], ends: &[Option<usize>]) -> Node {
    let cols = u32::try_from(cols).ok().filter(|&n| n > 1).and_then(NonZeroU32::new);
    let rows = NonZeroU32::new(rows).filter(|n| n.get() > 1);
    let tag: TagKind = if header {
        Tag::TH(TableHeaderScope::Column).with_col_span(cols).with_row_span(rows).into()
    } else {
        Tag::TD.with_col_span(cols).with_row_span(rows).into()
    };
    Node::Group(TagGroup::with_children(tag, contents.map_or_else(Vec::new, |section| child_nodes(section, tables, ends))))
}

#[test]
fn a_clipped_rotation_is_text_only_when_it_contains_a_text_run() {
    let rotate = |items| Draw::Rotated { cx: 10.0, cy: 20.0, spin: Default::default(), items };
    let clip = |items| Draw::Clip { rect: Default::default(), items };
    let leaf = Draw::Turned { x: 5.0, y: 8.0, turn: Default::default(), items: Vec::new() };
    for drawing in [rotate(vec![]), clip(vec![rotate(vec![]), rotate(vec![clip(vec![])])])] {
        assert!(!holds_text(&drawing));
        assert!(!holds_picture(&drawing));
    }
    assert!(holds_text(&rotate(vec![leaf.clone()])));
    assert!(holds_text(&rotate(vec![clip(vec![rotate(vec![]), rotate(vec![leaf])])])));
}
