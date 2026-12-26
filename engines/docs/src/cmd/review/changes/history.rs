//! Revision indices appear in live formatting and in saved property records.
use skaf_docs_model::{
    Block, BuildingBlock, Cell, CharProps, Document, InlineObject, NoteSeparators, ParaProps, Paragraph, Part, Row, Table,
    control::ControlWrap,
    numbering::{AbstractNum, Level, Num, Numbering},
    props::{CellMergeChange, CellProps, NumChange, PropChange, RowProps, TableProps},
    section::SectionProps,
    styles::{PartFormat, Style, StyleSheet, TableStyleParts},
};
use std::{collections::BTreeMap, sync::Arc};

type Visit<'a> = dyn FnMut(u32) -> bool + 'a;

struct Indices(Vec<Option<u32>>);

impl Indices {
    fn get(&self, old: u32) -> Option<u32> {
        self.0.get(old as usize).copied().flatten()
    }

    fn affects(&self, node: &impl References) -> bool {
        let mut changed = false;
        node.scan(&mut |old| {
            let new = self.get(old);
            changed |= new != Some(old);
            new.is_some()
        });
        changed
    }
}

trait References {
    fn scan(&self, visit: &mut Visit<'_>);
    fn rewrite(&mut self, ids: &Indices) -> bool;
}

impl<T: References> References for Option<T> {
    fn scan(&self, visit: &mut Visit<'_>) {
        if let Some(value) = self {
            value.scan(visit);
        }
    }

    fn rewrite(&mut self, ids: &Indices) -> bool {
        self.as_mut().is_some_and(|record| record.rewrite(ids))
    }
}

impl<T: References> References for Vec<T> {
    fn scan(&self, visit: &mut Visit<'_>) {
        for item in self {
            item.scan(visit);
        }
    }

    fn rewrite(&mut self, ids: &Indices) -> bool {
        let mut changed = false;
        for item in self {
            changed |= item.rewrite(ids);
        }
        changed
    }
}

impl<K, V: References> References for BTreeMap<K, V> {
    fn scan(&self, visit: &mut Visit<'_>) {
        for item in self.values() {
            item.scan(visit);
        }
    }

    fn rewrite(&mut self, ids: &Indices) -> bool {
        let mut changed = false;
        for item in self.values_mut() {
            changed |= item.rewrite(ids);
        }
        changed
    }
}

impl<T: References> References for Box<T> {
    fn scan(&self, visit: &mut Visit<'_>) {
        (**self).scan(visit);
    }

    fn rewrite(&mut self, ids: &Indices) -> bool {
        (**self).rewrite(ids)
    }
}

impl<T: References + Clone> References for Arc<T> {
    fn scan(&self, visit: &mut Visit<'_>) {
        (**self).scan(visit);
    }

    fn rewrite(&mut self, ids: &Indices) -> bool {
        ids.affects(self) && Arc::make_mut(self).rewrite(ids)
    }
}

impl References for Option<u32> {
    fn scan(&self, visit: &mut Visit<'_>) {
        if let Some(old) = *self {
            visit(old);
        }
    }

    fn rewrite(&mut self, ids: &Indices) -> bool {
        let new = self.and_then(|old| ids.get(old));
        let old = std::mem::replace(self, new);
        old != new
    }
}

macro_rules! optional_revision {
    ($item:ty, $($field:ident).+) => {
        impl References for Option<$item> {
            fn scan(&self, visit: &mut Visit<'_>) {
                if let Some(item) = self {
                    visit(item.$($field).+);
                }
            }
            fn rewrite(&mut self, ids: &Indices) -> bool {
                if let Some(item) = self {
                    let old = item.$($field).+;
                    if let Some(next) = ids.get(old) {
                        item.$($field).+ = next;
                        return old != next;
                    }
                    *self = None;
                    return true;
                }
                false
            }
        }
    };
}
optional_revision!(CellMergeChange, rev);
optional_revision!(Box<NumChange>, edit.revision);

impl<T: References> References for Option<Box<PropChange<T>>> {
    fn scan(&self, visit: &mut Visit<'_>) {
        if let Some(history) = self
            && visit(history.edit.revision)
        {
            history.edit.previous.scan(visit);
        }
    }

    fn rewrite(&mut self, ids: &Indices) -> bool {
        let mut changed = false;
        if let Some(old) = update_link(self, ids, &mut changed) {
            changed |= old.rewrite(ids);
        }
        changed
    }
}

fn update_link<'a, T>(link: &'a mut Option<Box<PropChange<T>>>, indices: &Indices, touched: &mut bool) -> Option<&'a mut T> {
    let previous = link.as_ref()?.edit.revision;
    if let Some(now) = indices.get(previous) {
        let history = link.as_deref_mut()?;
        *touched |= previous != now;
        history.edit.revision = now;
        Some(&mut history.edit.previous)
    } else {
        // Dropping a malformed parent also drops all of its history.
        *link = None;
        *touched = true;
        None
    }
}

// Property history forms a linked list. Iterate even on imported documents
// with long histories. Other fields of each record follow the same schema
// during discovery and during mutation.
macro_rules! chain {
    ($item:ty $(, $child:ident)* $(,)?) => {
        impl References for $item {
            #[allow(clippy::while_let_loop)]
            fn scan(&self, visit: &mut Visit<'_>) {
                let mut record = self;
                loop {
                    $(record.$child.scan(visit);)*
                    match record.fmt_change.as_ref().filter(|link| visit(link.edit.revision)) {
                        Some(link) => record = &link.edit.previous,
                        None => break,
                    }
                }
            }

            fn rewrite(&mut self, ids: &Indices) -> bool {
                let mut changed = false;
                let mut record = self;
                loop {
                    $(changed |= record.$child.rewrite(ids);)*
                    match update_link(&mut record.fmt_change, ids, &mut changed) {
                        Some(old) => record = old,
                        None => break,
                    }
                }
                changed
            }
        }
    };
}

chain!(CharProps, ins, del);
chain!(ParaProps, num_change);
chain!(SectionProps);
chain!(TableProps);
chain!(RowProps, exceptions);
chain!(CellProps, merge_change);

macro_rules! fields {
    ($item:ty => $first:tt $(, $child:tt)* $(,)?) => {
        impl References for $item {
            fn scan(&self, visit: &mut Visit<'_>) {
                self.$first.scan(visit);
                $(self.$child.scan(visit);)*
            }

            fn rewrite(&mut self, ids: &Indices) -> bool {
                self.$first.rewrite(ids) $( | self.$child.rewrite(ids) )*
            }
        }
    };
}

fields!(skaf_docs_model::para::Run => props);
fields!(skaf_docs_model::control::ContentControl => run_props);
fields!(ControlWrap => open);
fields!(PartFormat => chr);
fields!(TableStyleParts => header_chr, band_chr, first_col_chr, total_chr, last_col_chr, col_band_chr, regions, region_paragraphs);
fields!(Style => para, chr, para_change, chr_change, table);
fields!(StyleSheet => default_chr, default_para, styles);
fields!(Level => chr);
fields!(AbstractNum => levels);
fields!((u8, Level) => 1);
fields!(Num => level_overrides);
fields!(Numbering => abstracts, nums);
fields!(Part => blocks);
fields!(BuildingBlock => blocks);
fields!(NoteSeparators => separator, continuation_separator, continuation_notice);
fields!(Document => body, last_section, parts, footnote_separators, endnote_separators, glossary, styles, numbering);

impl References for InlineObject {
    fn scan(&self, visit: &mut Visit<'_>) {
        let mut object = Some(self);
        let mut siblings = Vec::new();
        loop {
            match object.take() {
                Some(Self::Ruby { props, .. }) => props.scan(visit),
                Some(Self::ControlStart { control }) => control.run_props.scan(visit),
                Some(Self::Group { children, .. }) if !children.is_empty() => siblings.push(children.iter()),
                _ => {}
            }
            while let Some(group) = siblings.last_mut() {
                if let Some(child) = group.next() {
                    object = Some(&child.obj);
                    break;
                }
                siblings.pop();
            }
            if object.is_none() {
                return;
            }
        }
    }

    fn rewrite(&mut self, ids: &Indices) -> bool {
        let mut object = Some(self);
        let mut siblings = Vec::new();
        let mut changed = false;
        loop {
            match object.take() {
                Some(Self::Ruby { props, .. }) => changed |= props.rewrite(ids),
                Some(Self::ControlStart { control }) => changed |= control.run_props.rewrite(ids),
                Some(Self::Group { children, .. }) if !children.is_empty() => siblings.push(children.iter_mut()),
                _ => {}
            }
            while let Some(group) = siblings.last_mut() {
                if let Some(child) = group.next() {
                    object = Some(&mut child.obj);
                    break;
                }
                siblings.pop();
            }
            if object.is_none() {
                return changed;
            }
        }
    }
}

impl References for Paragraph {
    fn scan(&self, visit: &mut Visit<'_>) {
        self.props.scan(visit);
        self.mark.scan(visit);
        self.section.scan(visit);
        self.runs.scan(visit);
        self.objects.scan(visit);
    }

    fn rewrite(&mut self, ids: &Indices) -> bool {
        let changed =
            self.props.rewrite(ids) | self.mark.rewrite(ids) | self.section.rewrite(ids) | self.runs.rewrite(ids) | self.objects.rewrite(ids);
        if changed {
            self.touch();
        }
        changed
    }
}

// The explicit stack grows with table nesting. It does not keep a work
// item for each of the many sibling cells in a large flat table.
enum Nodes<'a> {
    Block(&'a Block),
    Rows(std::slice::Iter<'a, Row>),
    Cells(std::slice::Iter<'a, Cell>),
    Blocks(std::slice::Iter<'a, Arc<Block>>),
}

impl References for Block {
    fn scan(&self, visit: &mut Visit<'_>) {
        if let Self::Text(para) = self {
            para.scan(visit);
            return;
        }
        let mut todo = vec![Nodes::Block(self)];
        while let Some(task) = todo.pop() {
            match task {
                Nodes::Block(Self::Text(para)) => para.scan(visit),
                Nodes::Block(Self::Grid(table)) => {
                    table.props.scan(visit);
                    table.boundary.markers().scan(visit);
                    todo.push(Nodes::Rows(table.rows.iter()));
                }
                Nodes::Rows(mut rows) => {
                    if let Some(row) = rows.next() {
                        row.props.scan(visit);
                        row.boundary.markers().scan(visit);
                        todo.extend([Nodes::Rows(rows), Nodes::Cells(row.cells.iter())]);
                    }
                }
                Nodes::Cells(mut cells) => {
                    if let Some(cell) = cells.next() {
                        cell.props.scan(visit);
                        cell.boundary.markers().scan(visit);
                        todo.extend([Nodes::Cells(cells), Nodes::Blocks(cell.blocks.iter())]);
                    }
                }
                Nodes::Blocks(mut blocks) => {
                    if let Some(block) = blocks.next() {
                        todo.extend([Nodes::Blocks(blocks), Nodes::Block(block)]);
                    }
                }
            }
        }
    }

    fn rewrite(&mut self, ids: &Indices) -> bool {
        if let Self::Text(para) = self {
            return para.rewrite(ids);
        }
        enum Pending<'a> {
            Table(&'a mut Table),
            Rows(std::slice::IterMut<'a, Row>),
            Cells(std::slice::IterMut<'a, Cell>),
            Blocks(std::slice::IterMut<'a, Arc<Block>>),
        }
        let Self::Grid(root) = self else { return false };
        let mut todo = vec![Pending::Table(root)];
        let mut changed = false;
        while let Some(task) = todo.pop() {
            match task {
                Pending::Table(table) => {
                    changed |= table.props.rewrite(ids) | table.boundary.existing_markers_mut().is_some_and(|markers| markers.rewrite(ids));
                    todo.push(Pending::Rows(table.rows.iter_mut()));
                }
                Pending::Rows(mut rows) => {
                    if let Some(row) = rows.next() {
                        changed |= row.props.rewrite(ids) | row.boundary.existing_markers_mut().is_some_and(|markers| markers.rewrite(ids));
                        todo.extend([Pending::Rows(rows), Pending::Cells(row.cells.iter_mut())]);
                    }
                }
                Pending::Cells(mut cells) => {
                    if let Some(cell) = cells.next() {
                        changed |= cell.props.rewrite(ids) | cell.boundary.existing_markers_mut().is_some_and(|markers| markers.rewrite(ids));
                        todo.extend([Pending::Cells(cells), Pending::Blocks(cell.blocks.iter_mut())]);
                    }
                }
                Pending::Blocks(mut blocks) => {
                    if let Some(block) = blocks.next() {
                        todo.push(Pending::Blocks(blocks));
                        if ids.affects(block) {
                            match Arc::make_mut(block) {
                                Self::Text(para) => changed |= para.rewrite(ids),
                                Self::Grid(nested) => todo.push(Pending::Table(nested)),
                            }
                        }
                    }
                }
            }
        }
        changed
    }
}

pub(super) fn compact(doc: &mut Document) {
    let count = doc.revisions.len();
    let mut reachable = Vec::<bool>::new();
    let mut invalid = false;
    doc.scan(&mut |revision| {
        let index = revision as usize;
        if index >= count {
            invalid = true;
            return false;
        }
        if reachable.is_empty() {
            reachable.resize(count, false);
        }
        reachable[index] = true;
        true
    });
    let kept = reachable.iter().filter(|&&used| used).count();
    if kept == count && !invalid {
        return;
    }
    if kept == 0 {
        doc.revisions.clear();
        if invalid {
            doc.rewrite(&Indices(Vec::new()));
        }
        return;
    }
    let mut offset = 0usize;
    let mut reindex = invalid;
    let indices = Indices(
        reachable
            .iter()
            .enumerate()
            .map(|(old, keep)| {
                if !keep {
                    return None;
                }
                reindex |= old != offset;
                let new = u32::try_from(offset).ok();
                offset += 1;
                new
            })
            .collect(),
    );
    let mut mask = reachable.into_iter();
    doc.revisions.retain(|_| mask.next().unwrap_or(false));
    if reindex {
        doc.rewrite(&indices);
    }
}
