//! Compare table cells in grid order, retaining destination revision records when possible.
use super::*;
use skaf_docs_model::{
    props::{CellProps, ParaProps, PropChange, RowProps, TableProps, VMerge},
    section::SectionProps,
    table::{MAX_TABLE_DEPTH, Row, Table},
};

#[derive(Clone, Copy)]
struct Carry {
    formatting: bool,
    deleted: bool,
}

impl Carry {
    fn any(self) -> bool {
        self.formatting || self.deleted
    }
}

pub(super) fn diff_matched_table(
    doc: &mut Document,
    original: (Option<&Arc<Block>>, &Table),
    revised: (Option<&Arc<Block>>, &Table),
    context: &mut DiffCtx<'_>,
    depth: usize,
    result: &mut Vec<Arc<Block>>,
) {
    let (old_block, old) = original;
    let (new_block, new) = revised;
    let equal = old == new;
    let field_changes = !equal && context.opts.fields != FieldMode::Default && [old, new].into_iter().any(has_inline_fields);
    if equal || !field_changes && table_media_keys(old) == table_media_keys(new) {
        if let Some(source) = new_block {
            let mut block = strip_arc_block_revisions(source, context.preserve_del);
            let flags = Carry { formatting: context.opts.formatting, deleted: context.preserve_del.is_some() };
            let wanted = table_history(old, flags);
            if wanted.any()
                && let Block::Grid(table) = Arc::make_mut(&mut block)
            {
                let retained = retain_table(old, table, wanted, context.opts);
                context.changes = context.changes.saturating_add(retained);
            }
            result.push(block);
        } else {
            result.extend(old_block.cloned());
        }
        return;
    }
    if depth < MAX_TABLE_DEPTH && comparable(old, new, tracks_format(context)) {
        result.push(Arc::new(Block::Grid(rebuild(doc, old, new, context, depth))));
    } else {
        let fallback = old_block.cloned().or_else(|| new_block.map(|block| strip_arc_block_revisions(block, context.preserve_del)));
        result.extend(fallback);
        *context.table_fallbacks = context.table_fallbacks.saturating_add(1);
        context.field_fallback |= field_changes;
    }
}

fn has_inline_fields(root: &Table) -> bool {
    let mut tables = vec![root];
    while let Some(table) = tables.pop() {
        for block in table.rows.iter().flat_map(|row| &row.cells).flat_map(|cell| &cell.blocks) {
            match block.as_ref() {
                Block::Text(para) if para.objects.iter().any(|object| matches!(object, InlineObject::Field { .. })) => return true,
                Block::Grid(table) => tables.push(table),
                Block::Text(_) => {}
            }
        }
    }
    false
}

fn tracks_format(context: &DiffCtx<'_>) -> bool {
    context.opts.formatting && !context.plain_revised
}

fn paragraph_history(p: &Paragraph, want: Carry) -> Carry {
    let format = want.formatting
        && (p.props.fmt_change.is_some()
            || p.props.num_change.is_some()
            || p.mark.fmt_change.is_some()
            || p.section.as_ref().is_some_and(|s| s.fmt_change.is_some())
            || p.runs.iter().any(|r| r.props.fmt_change.is_some()));
    let deleted = want.deleted && (p.mark.del.is_some() || p.runs.iter().any(|run| run.props.del.is_some()));
    Carry { formatting: format, deleted }
}

fn row_history(row: &Row) -> bool {
    row.props.fmt_change.is_some() || row.props.exceptions.as_ref().is_some_and(|ex| ex.fmt_change.is_some())
}

fn table_history(table: &Table, want: Carry) -> Carry {
    let mut status = Carry { formatting: false, deleted: false };
    if !want.any() {
        return status;
    }
    let mut pending = vec![table];
    while let Some(grid) = pending.pop() {
        status.formatting |= want.formatting && grid.props.fmt_change.is_some();
        for row in &grid.rows {
            status.formatting |= want.formatting && row_history(row);
            for cell in &row.cells {
                status.formatting |= want.formatting && (cell.props.fmt_change.is_some() || cell.props.merge_change.is_some());
                for block in &cell.blocks {
                    match &**block {
                        Block::Grid(child) => pending.push(child),
                        Block::Text(p) => {
                            let history = paragraph_history(
                                p,
                                Carry { formatting: want.formatting && !status.formatting, deleted: want.deleted && !status.deleted },
                            );
                            status.formatting |= history.formatting;
                            status.deleted |= history.deleted;
                        }
                    }
                }
                if status.formatting == want.formatting && status.deleted == want.deleted {
                    return status;
                }
            }
        }
    }
    status
}

pub(super) fn strip_section_props(props: &SectionProps) -> SectionProps {
    SectionProps { headers: Default::default(), footers: Default::default(), fmt_change: None, ..props.clone() }
}

fn port_table(props: &TableProps) -> TableProps {
    TableProps { fmt_change: None, ..props.clone() }
}

fn port_row(props: &RowProps) -> RowProps {
    let exceptions = props.exceptions.as_deref().map(port_table).map(Box::new);
    RowProps { fmt_change: None, exceptions, ..props.clone() }
}

fn port_cell(props: &CellProps) -> CellProps {
    CellProps { span: 0, vmerge: VMerge::None, merge_change: None, fmt_change: None, ..props.clone() }
}

pub(super) fn preserve_base_fmt<T: Clone + PartialEq>(
    base: &T,
    new: &T,
    snapshot: fn(&T) -> T,
    prior: fn(&T) -> &Option<Box<PropChange<T>>>,
) -> Option<Box<PropChange<T>>> {
    if prior(new).is_some() {
        return None;
    }
    let saved = prior(base).as_ref()?;
    if snapshot(base) == snapshot(new) { Some(saved.clone()) } else { None }
}

fn push_run_segment(runs: &mut Vec<skaf_docs_model::para::Run>, len: usize, props: &CharProps) {
    match runs.last_mut().filter(|run| run.props == *props) {
        Some(run) => run.len = run.len.saturating_add(len),
        None => runs.push(skaf_docs_model::para::Run::new(len, props.clone())),
    }
}

fn import_runs(
    old: &Paragraph,
    new: &Paragraph,
    translation: Option<&[usize]>,
    mut apply: impl FnMut(&CharProps, &CharProps) -> Option<CharProps>,
) -> Option<Vec<skaf_docs_model::para::Run>> {
    let mut offsets = old
        .runs
        .iter()
        .scan((0usize, 0usize), |(base, end), run| {
            *base = base.saturating_add(run.len);
            let at = if let Some(map) = translation {
                map.get((*base).min(old.text.len())).copied().unwrap_or(new.text.len()).clamp(*end, new.text.len())
            } else {
                *base
            };
            let begin = *end;
            *end = at;
            Some((begin..at, &run.props))
        })
        .filter(|(range, _)| !range.is_empty())
        .peekable();
    let mut target_end = 0usize;
    let mut resolved = Vec::new();
    let mut did_change = false;
    for run in &new.runs {
        let mut cursor = target_end;
        target_end = target_end.saturating_add(run.len);
        while cursor < target_end {
            while offsets.peek().is_some_and(|(range, _)| range.end <= cursor) {
                offsets.next();
            }
            let (stop, source) = match offsets.peek() {
                Some((range, _)) if range.start > cursor => (target_end.min(range.start), None),
                Some((range, properties)) => (target_end.min(range.end), Some(*properties)),
                _ => (target_end, None),
            };
            let overlay = if new.text.is_char_boundary(cursor) && new.text.is_char_boundary(stop) {
                source.and_then(|props| apply(props, &run.props))
            } else {
                None
            };
            did_change |= overlay.is_some();
            push_run_segment(&mut resolved, stop - cursor, overlay.as_ref().unwrap_or(&run.props));
            cursor = stop;
        }
    }
    did_change.then_some(resolved)
}

pub(super) fn preserve_base_para_pending_deletions(old: &Paragraph, new: &mut Paragraph, opts: &CompareOptions) -> bool {
    let mut changed = false;
    if old.runs.iter().any(|run| run.props.del.is_some()) {
        let align = if old.text == new.text {
            Some(None)
        } else if opts.key(&old.text) == opts.key(&new.text) {
            Some(Some(map_byte_offsets(&old.text, &new.text, opts)))
        } else {
            None
        };
        if let Some(mapping) = align
            && let Some(runs) = import_runs(old, new, mapping.as_deref(), |from, to| {
                if to.del.is_some() {
                    return None;
                }
                Some(CharProps { del: Some(from.del?), ..to.clone() })
            })
        {
            new.runs = runs;
            changed = true;
        }
    }
    if new.mark.del.is_none() && old.mark.del.is_some() {
        new.mark.del = old.mark.del;
        changed = true;
    }
    if changed {
        new.normalize();
        new.touch();
    }
    changed
}

fn retain_paragraph_format(old: &Paragraph, new: &mut Paragraph) {
    let mut changed = false;
    if old.runs.iter().any(|run| run.props.fmt_change.is_some())
        && let Some(runs) = import_runs(old, new, None, |from, to| {
            let change = preserve_base_fmt(from, to, CharProps::formatting, |p| &p.fmt_change)?;
            Some(CharProps { fmt_change: Some(change), ..to.clone() })
        })
    {
        new.runs = runs;
        changed = true;
    }
    if let Some(change) = preserve_base_fmt(&old.mark, &new.mark, CharProps::formatting, |p| &p.fmt_change) {
        new.mark.fmt_change = Some(change);
        changed = true;
    }
    if let Some(change) = preserve_base_fmt(&old.props, &new.props, ParaProps::formatting, |p| &p.fmt_change) {
        new.props.fmt_change = Some(change);
        changed = true;
    }
    if new.props.num_change.is_none() && old.props.num_change.is_some() && old.props.formatting() == new.props.formatting() {
        new.props.num_change = old.props.num_change.clone();
        changed = true;
    }
    if let (Some(old_section), Some(new_section)) = (old.section.as_deref(), new.section.as_deref_mut())
        && let Some(record) = preserve_base_fmt(old_section, new_section, strip_section_props, |props| &props.fmt_change)
    {
        new_section.fmt_change = Some(record);
        changed = true;
    }
    if changed {
        new.normalize();
        new.touch();
    }
}

fn same_grid(base: &Table, new: &Table, include_width: bool) -> bool {
    base.rows.len() == new.rows.len() && base.boundary.markers() == new.boundary.markers() && (!include_width || base.grid == new.grid)
}

fn same_row(base: &Row, new: &Row) -> bool {
    base.cells.len() == new.cells.len()
        && base.boundary.markers() == new.boundary.markers()
        && (base.props.grid_before, base.props.grid_after) == (new.props.grid_before, new.props.grid_after)
}

fn comparable(base: &Table, new: &Table, formatting: bool) -> bool {
    same_grid(base, new, formatting)
        && base.rows.iter().zip(&new.rows).all(|(a, b)| {
            same_row(a, b)
                && a.cells
                    .iter()
                    .zip(&b.cells)
                    .all(|(a, b)| (a.span(), a.props.vmerge) == (b.span(), b.props.vmerge) && a.boundary.markers() == b.boundary.markers())
        })
}

/// For a row, compute the last continuation at each occupied logical position.
fn merge_tails(grid: &Table) -> Vec<Vec<usize>> {
    let mut tails = Vec::with_capacity(grid.rows.len());
    let mut lower = std::collections::HashMap::new();
    let mut current = std::collections::HashMap::new();
    for row in grid.rows.iter().rev() {
        let mut position = row.first_grid();
        let mut distances = Vec::with_capacity(row.cells.len());
        for cell in &row.cells {
            let span = cell.span();
            let key = (position, span);
            position = position.saturating_add(span);
            let carry = lower.get(&key).copied().unwrap_or(0usize);
            distances.push(carry);
            if cell.props.vmerge == VMerge::Continue {
                current.insert(key, carry.saturating_add(1));
            }
        }
        tails.push(distances);
        std::mem::swap(&mut lower, &mut current);
        current.clear();
    }
    tails.reverse();
    tails
}

fn retain_table(base: &Table, new: &mut Table, want: Carry, options: &CompareOptions) -> usize {
    let mut retained = 0usize;
    let mut todo = vec![(base, new, want)];
    while let Some((old, new, wanted)) = todo.pop() {
        if !same_grid(old, new, true) {
            continue;
        }
        if wanted.formatting
            && let Some(change) = preserve_base_fmt(&old.props, &new.props, port_table, |p| &p.fmt_change)
        {
            new.props.fmt_change = Some(change);
        }
        let lifetime = wanted.formatting.then(|| (merge_tails(old), merge_tails(new)));
        for (ri, (a, b)) in old.rows.iter().zip(&mut new.rows).enumerate() {
            if !same_row(a, b) {
                continue;
            }
            if wanted.formatting {
                if let Some(change) = preserve_base_fmt(&a.props, &b.props, port_row, |p| &p.fmt_change) {
                    b.props.fmt_change = Some(change);
                }
                retain_exception(&a.props, &mut b.props);
            }
            let mut starts = (a.first_grid(), b.first_grid());
            for (ci, (before, after)) in a.cells.iter().zip(&mut b.cells).enumerate() {
                let spans = (before.span(), after.span());
                let format = wanted.formatting
                    && starts.0 == starts.1
                    && spans.0 == spans.1
                    && before.boundary.markers() == after.boundary.markers()
                    && before.props.vmerge == after.props.vmerge
                    && (before.props.vmerge == VMerge::None || lifetime.as_ref().is_some_and(|(a, b)| a[ri][ci] == b[ri][ci]));
                starts.0 = starts.0.saturating_add(spans.0);
                starts.1 = starts.1.saturating_add(spans.1);
                if format {
                    if let Some(change) = preserve_base_fmt(&before.props, &after.props, port_cell, |p| &p.fmt_change) {
                        after.props.fmt_change = Some(change);
                    }
                    after.props.merge_change = after.props.merge_change.or(before.props.merge_change);
                }
                let include = Carry { formatting: format, deleted: wanted.deleted };
                if include.any() && before.blocks.len() == after.blocks.len() {
                    transfer_content(&before.blocks, &mut after.blocks, include, options, &mut todo, &mut retained);
                }
            }
        }
    }
    retained
}

fn transfer_content<'a, 'b>(
    base: &'a [Arc<Block>],
    target: &'b mut [Arc<Block>],
    flags: Carry,
    options: &CompareOptions,
    todo: &mut Vec<(&'a Table, &'b mut Table, Carry)>,
    retained: &mut usize,
) {
    for (old, new) in base.iter().zip(target) {
        match (&**old, &**new) {
            (Block::Text(a), Block::Text(b)) => {
                let wanted = Carry { formatting: flags.formatting && a.text == b.text, deleted: flags.deleted };
                let decision = paragraph_history(a, wanted);
                if decision.any()
                    && let Block::Text(p) = Arc::make_mut(new)
                {
                    if decision.formatting {
                        retain_paragraph_format(a, p);
                    }
                    if decision.deleted && preserve_base_para_pending_deletions(a, p, options) {
                        *retained = retained.saturating_add(1);
                    }
                }
            }
            (Block::Grid(a), Block::Grid(b)) if same_grid(a, b, true) => {
                let wanted = table_history(a, flags);
                if wanted.any()
                    && let Block::Grid(grid) = Arc::make_mut(new)
                {
                    todo.push((a, grid, wanted));
                }
            }
            _ => {}
        }
    }
}

fn retain_exception(source: &RowProps, target: &mut RowProps) {
    if let (Some(before), Some(after)) = (source.exceptions.as_deref(), target.exceptions.as_deref_mut())
        && let Some(change) = preserve_base_fmt(before, after, port_table, |p| &p.fmt_change)
    {
        after.fmt_change = Some(change);
    }
}

pub(super) fn fmt_prop_change<T: PartialEq>(doc: &mut Document, ctx: &DiffCtx<'_>, old: T, new: &T) -> Option<Box<PropChange<T>>> {
    if tracks_format(ctx) && old != *new { PropChange::boxed(format_revision(doc, ctx.author, ctx.date), old) } else { None }
}

fn revision_record<T: Clone + PartialEq>(
    document: &mut Document,
    ctx: &mut DiffCtx<'_>,
    base: &T,
    revised: &T,
    formatting: fn(&T) -> T,
    stored: fn(&T) -> &Option<Box<PropChange<T>>>,
) -> Option<Box<PropChange<T>>> {
    if !tracks_format(ctx) {
        return None;
    }
    let before = formatting(base);
    let after = formatting(revised);
    if before == after {
        return stored(base).clone();
    }
    let change = PropChange::boxed(format_revision(document, ctx.author, ctx.date), before);
    if change.is_some() {
        ctx.changes = ctx.changes.saturating_add(1);
    }
    change
}

fn replace_cell_revision(document: &mut Document, ctx: &mut DiffCtx<'_>, base: &CellProps, revised: &mut CellProps) {
    revised.fmt_change = None;
    revised.merge_change = None;
    let format = tracks_format(ctx);
    let changed_media = base.picture != revised.picture;
    if ctx.plain_revised || !format && !changed_media {
        return;
    }
    let before = port_cell(base);
    let after = port_cell(revised);
    if before == after {
        if format {
            revised.fmt_change = base.fmt_change.clone();
        }
    } else {
        revised.fmt_change = PropChange::boxed(format_revision(document, ctx.author, ctx.date), before);
        ctx.changes = ctx.changes.saturating_add(1);
    }
    if format && base.vmerge == revised.vmerge {
        revised.merge_change = base.merge_change;
    }
}

fn rebuild(document: &mut Document, base: &Table, revised: &Table, ctx: &mut DiffCtx<'_>, depth: usize) -> Table {
    let track = tracks_format(ctx);
    let mut result = revised.clone();
    result.props.fmt_change = None;
    result.props.fmt_change = revision_record(document, ctx, &base.props, &result.props, port_table, |props| &props.fmt_change);
    for (old, new) in base.rows.iter().zip(&mut result.rows) {
        new.props.fmt_change = None;
        if let Some(ex) = new.props.exceptions.as_deref_mut() {
            ex.fmt_change = None;
        }
        new.props.fmt_change = revision_record(document, ctx, &old.props, &new.props, port_row, |props| &props.fmt_change);
        if track {
            retain_exception(&old.props, &mut new.props);
        }
        for (before, after) in old.cells.iter().zip(&mut new.cells) {
            replace_cell_revision(document, ctx, &before.props, &mut after.props);
            if before.blocks == after.blocks {
                for block in &mut after.blocks {
                    if block_needs_revision_strip(block, ctx.preserve_del) {
                        strip_block_revisions(Arc::make_mut(block), ctx.preserve_del);
                    }
                }
                if track {
                    let mut descendants = Vec::new();
                    let mut ignored = 0;
                    transfer_content(
                        &before.blocks,
                        &mut after.blocks,
                        Carry { formatting: true, deleted: false },
                        ctx.opts,
                        &mut descendants,
                        &mut ignored,
                    );
                    for (old, new, kind) in descendants {
                        retain_table(old, new, kind, ctx.opts);
                    }
                }
            } else {
                let changed = diff_blocks(document, &before.blocks, &after.blocks, ctx, depth + 1);
                after.blocks = changed;
                if after.blocks.is_empty() {
                    after.blocks.push(para_block(Paragraph::new()));
                }
            }
        }
    }
    result
}

fn format_revision(doc: &mut Document, author: &str, date: &str) -> u32 {
    let previously = doc
        .revisions
        .iter()
        .enumerate()
        .rev()
        .find_map(|(i, record)| (record.kind == RevisionKind::Format && record.author == author && record.instant() == date).then_some(i));
    let id = previously.unwrap_or_else(|| {
        let id = doc.revisions.len();
        doc.revisions.push(crate::cmd::made_revision(RevisionKind::Format, author.to_owned(), date.to_owned()));
        id
    });
    u32::try_from(id).unwrap_or(u32::MAX)
}
