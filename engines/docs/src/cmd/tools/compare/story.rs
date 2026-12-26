//! Reconnect the two documents' stories before aligning their blocks.
//! Note IDs belong to a document and are never compared as global IDs.
use super::*;
use skaf_docs_model::{Blocks, PartKind, edit::Fragment};
use std::collections::{HashMap, HashSet};

type Payloads = BTreeMap<String, Arc<Vec<u8>>>;
type Aliases = BTreeMap<String, String>;
#[derive(Default)]
pub(super) struct StoryPlan {
    pub(super) updates: Vec<(u32, u32)>,
    added: Vec<u32>,
    gone: Vec<u32>,
}

pub(super) fn prepare_notes(
    base: &mut Document,
    other: &mut Document,
    files: &mut Payloads,
    aliases: &mut Aliases,
    settings: &CompareOptions,
    track: bool,
    del: Option<u32>,
) -> StoryPlan {
    let mut budget = MAX_NOTE_ALIGN_BUDGET;
    let mut plan = StoryPlan::default();
    let mut ids = HashMap::new();
    let mut imports = vec![];
    for kind in [PartKind::Footnote, PartKind::Endnote] {
        let before = document_note_ids(base, kind);
        let after = document_note_ids(other, kind);
        if before.is_empty() && after.is_empty() {
            continue;
        }
        let (matched, created, removed) = align_notes(base, &before, other, &after, kind, settings, &mut budget);
        for &(local, source) in &matched {
            ids.insert(source, local);
        }
        for source in created {
            let local = base.add_part(kind, Blocks::new());
            ids.insert(source, local);
            imports.push((local, source));
            if track {
                plan.added.push(local);
            }
        }
        if track {
            plan.updates.extend(matched);
            plan.gone.extend(removed);
        }
    }
    if ids.iter().any(|(old, new)| old != new) {
        let bodies = other.parts.values_mut().flat_map(|p| &mut p.blocks);
        for block in other.body.iter_mut().chain(bodies) {
            *block = Arc::new(remap_note_refs(block, &ids, 0));
        }
    }
    for (local, source) in imports {
        let imported = copy_story(base, other, source, del, files, aliases);
        if let Some(slot) = base.parts.get_mut(&local) {
            slot.blocks = imported;
        }
    }
    plan
}

fn copy_story(base: &mut Document, other: &Document, id: u32, del: Option<u32>, files: &mut Payloads, aliases: &mut Aliases) -> Blocks {
    let Some(source) = other.parts.get(&id) else { return vec![] };
    let mut imported = BTreeMap::new();
    let mut pending = vec![];
    let mut copy = |block: &mut Block| {
        strip_block_revisions(block, del);
        remap_block_media(block, &mut |name| adopt_media_key(base, files, aliases, name));
    };
    let links = |blocks: &Blocks, stack: &mut Vec<u32>| {
        for_each_para(blocks, |p| stack.extend(p.objects.iter().flat_map(InlineObject::text_boxes)));
    };
    links(&source.blocks, &mut pending);
    let roots: Vec<_> = source
        .blocks
        .iter()
        .map(|arc| {
            let mut block = (**arc).clone();
            copy(&mut block);
            block
        })
        .collect();
    while let Some(key) = pending.pop() {
        if imported.contains_key(&key) {
            continue;
        }
        if let Some(item) = other.parts.get(&key).filter(|part| part.kind == PartKind::TextBox) {
            let mut part = item.clone();
            links(&part.blocks, &mut pending);
            pending.extend(part.body.next);
            for block in &mut part.blocks {
                copy(Arc::make_mut(block));
            }
            imported.insert(key, part);
        }
    }
    let adopted = if imported.is_empty() { roots } else { base.adopt_fragment(&Fragment::new(roots, imported, BTreeMap::new())) };
    adopted.into_iter().map(Arc::new).collect()
}

/// Find the notes that still have an anchor after rejection. Ignore objects
/// inside inserted runs, and visit a linked text frame at most once.
fn protected_notes(doc: &Document) -> HashSet<u32> {
    let mut live = HashSet::new();
    let mut visited = HashSet::new();
    let mut todo = vec![None];
    let mut edges = HashSet::new();
    while let Some(part) = todo.pop() {
        let content = match part {
            None => &doc.body,
            Some(id) => {
                if !visited.insert(id) {
                    continue;
                }
                let Some(story) = doc.parts.get(&id).filter(|p| p.kind == PartKind::TextBox) else { continue };
                if let Some(next) = story.body.next {
                    edges.insert(next);
                }
                &story.blocks
            }
        };
        for_each_para(content, |p| {
            let mut stream = p.run_ranges().peekable();
            for (at, item) in p.objects_with_offsets() {
                while stream.peek().is_some_and(|(span, _)| span.end <= at) {
                    stream.next();
                }
                let props = stream.peek().filter(|(span, _)| span.contains(&at)).map_or(&p.mark, |r| r.1);
                if props.ins.is_none() {
                    collect_object_story_refs(item, part, &mut live, &mut edges);
                }
            }
        });
        todo.extend(edges.drain().map(Some));
    }
    live
}
pub(super) fn diff_stories(doc: &mut Document, other: &Document, files: &mut Payloads, aliases: &mut Aliases, notes: &StoryPlan, ctx: &mut DiffCtx) {
    for &(current, source) in &notes.updates {
        let Some(prior) = doc.parts.get(&current).map(|p| p.blocks.clone()) else { continue };
        let after = copy_story(doc, other, source, ctx.preserve_del, files, aliases);
        let blocks = diff_blocks(doc, &prior, &after, ctx, 0);
        if let Some(part) = doc.parts.get_mut(&current) {
            part.blocks = blocks;
        }
    }
    let keep = if !notes.added.is_empty() && ctx.preserve_del.is_some() { protected_notes(doc) } else { HashSet::new() };
    for (inserted, keys) in [(true, &notes.added), (false, &notes.gone)] {
        for id in keys {
            if inserted && keep.contains(id) {
                continue;
            }
            if let Some(story) = doc.parts.get_mut(id) {
                for b in &mut story.blocks {
                    mark_block_mut(Arc::make_mut(b), &|style| {
                        if inserted {
                            style.ins = Some(ctx.ins);
                            if ctx.preserve_del.is_none() {
                                style.del = None;
                            }
                        } else {
                            style.del.get_or_insert(ctx.del);
                        }
                    });
                }
            }
        }
    }
}

fn strip_paragraph(p: &mut Paragraph, retain: Option<u32>) {
    let mut changed = p.props.fmt_change.take().is_some();
    changed |= p.props.num_change.take().is_some();
    changed |= p.section.as_mut().is_some_and(|section| section.fmt_change.take().is_some());
    for style in p.runs.iter_mut().map(|r| &mut r.props).chain(std::iter::once(&mut p.mark)) {
        changed |= style.ins.take().is_some();
        changed |= style.fmt_change.take().is_some();
        if style.del.is_some() && style.del != retain {
            style.del = retain;
            changed = true;
        }
    }
    if changed {
        p.normalize();
        p.touch();
    }
}

pub(super) fn block_needs_revision_strip(input: &Block, retain: Option<u32>) -> bool {
    let mut visit = vec![input];
    while let Some(item) = visit.pop() {
        match item {
            Block::Text(p) => {
                if p.props.num_change.is_some() || p.props.fmt_change.is_some() || p.section.as_ref().is_some_and(|s| s.fmt_change.is_some()) {
                    return true;
                }
                if std::iter::once(&p.mark)
                    .chain(p.runs.iter().map(|r| &r.props))
                    .any(|style| style.ins.is_some() || style.fmt_change.is_some() || style.del.is_some() && style.del != retain)
                {
                    return true;
                }
            }
            Block::Grid(grid) => {
                if grid.props.fmt_change.is_some() {
                    return true;
                }
                for row in &grid.rows {
                    if row.props.fmt_change.is_some() || row.props.exceptions.as_ref().is_some_and(|e| e.fmt_change.is_some()) {
                        return true;
                    }
                    for c in &row.cells {
                        if c.props.merge_change.is_some() || c.props.fmt_change.is_some() {
                            return true;
                        }
                        visit.extend(c.blocks.iter().map(Arc::as_ref));
                    }
                }
            }
        }
    }
    false
}

pub(super) fn strip_arc_block_revisions(item: &Arc<Block>, prior: Option<u32>) -> Arc<Block> {
    let mut owned = Arc::clone(item);
    if block_needs_revision_strip(item, prior) {
        strip_block_revisions(Arc::make_mut(&mut owned), prior);
    }
    owned
}

pub(super) fn strip_block_revisions(root: &mut Block, retain: Option<u32>) {
    let mut work = vec![root];
    while let Some(next) = work.pop() {
        match next {
            Block::Text(line) => strip_paragraph(line, retain),
            Block::Grid(table) => {
                table.props.fmt_change.take();
                for record in &mut table.rows {
                    if let Some(p) = record.props.exceptions.as_mut() {
                        p.fmt_change.take();
                    }
                    record.props.fmt_change.take();
                    for c in &mut record.cells {
                        c.props.merge_change.take();
                        c.props.fmt_change.take();
                        work.extend(c.blocks.iter_mut().map(Arc::make_mut));
                    }
                }
            }
        }
    }
}

pub(super) fn has_wrapped_fields(doc: &Document, include_notes: bool, include_running: bool, include_boxes: bool, include_comments: bool) -> bool {
    let mut found = false;
    let mut inspect = |line: &Paragraph| {
        found |= line.objects.iter().any(|obj| matches!(obj, InlineObject::FieldStart { .. } | InlineObject::FieldEnd));
    };
    for_each_para(&doc.body, &mut inspect);
    if include_notes || include_running || include_boxes || include_comments {
        for part in doc.parts.values().filter(|part| match part.kind {
            PartKind::Endnote | PartKind::Footnote => include_notes,
            PartKind::Header | PartKind::Footer => include_running,
            PartKind::TextBox => include_boxes,
            PartKind::Comment => include_comments,
        }) {
            for_each_para(&part.blocks, &mut inspect);
        }
    }
    found
}

fn alignment_text(block: &Block, depth: usize, fields: FieldMode) -> String {
    if fields == FieldMode::Default {
        return block_text(block, depth);
    }
    fn collect(value: &mut String, block: &Block, depth: usize) {
        match block {
            Block::Text(para) => {
                let mut objects = para.objects.iter();
                for (index, chunk) in para.text.split(OBJ).enumerate() {
                    if index != 0 {
                        match objects.next() {
                            Some(InlineObject::Field { .. }) => value.push(OBJ),
                            Some(obj) => value.push_str(obj.plain_text()),
                            None => {}
                        }
                    }
                    value.push_str(chunk);
                }
            }
            Block::Grid(grid) if depth < skaf_docs_model::table::MAX_TABLE_DEPTH => {
                let children = grid.rows.iter().flat_map(|row| &row.cells).flat_map(|cell| &cell.blocks);
                for (index, child) in children.enumerate() {
                    if index != 0 {
                        value.push('\t');
                    }
                    collect(value, child, depth + 1);
                }
            }
            Block::Grid(_) => {}
        }
    }
    let mut key = String::new();
    collect(&mut key, block, depth);
    key
}

fn retained(doc: &mut Document, x: &Paragraph, y: &Paragraph, context: &mut DiffCtx) -> Paragraph {
    if !same_objects(&doc.parts, context.opts, x, y) {
        context.changes += 1;
        return word_diff(doc, x, y, context);
    }
    let mut next = y.clone();
    if context.opts.fields == FieldMode::KeepOriginal {
        let mut changed = false;
        for (original, incoming) in x.objects.iter().zip(&mut next.objects) {
            if matches!((original, &*incoming), (InlineObject::Field { .. }, InlineObject::Field { .. })) && original != incoming {
                incoming.clone_from(original);
                changed = true;
            }
        }
        if changed {
            next.touch();
        }
    }
    strip_paragraph(&mut next, context.preserve_del);
    if context.preserve_del.is_some() && preserve_base_para_pending_deletions(x, &mut next, context.opts) {
        context.changes += 1;
    }
    if context.opts.formatting && x.text == next.text {
        let changed = crate::cmd::fmt_revisions::compare_formatting(x, &mut next, &mut doc.revisions, context.author, context.date);
        context.changes += usize::from(changed);
        if let (Some(a), Some(b)) = (&x.section, &mut next.section)
            && let Some(previous) = preserve_base_fmt(a.as_ref(), b.as_ref(), strip_section_props, |s| &s.fmt_change)
        {
            b.fmt_change = Some(previous);
            next.touch();
        }
        if x.props.num_change.is_some() && next.props.num_change.is_none() && x.props.formatting() == next.props.formatting() {
            next.props.num_change.clone_from(&x.props.num_change);
            next.touch();
        }
    }
    next
}

fn edit_group(doc: &mut Document, ctx: &mut DiffCtx, out: &mut Blocks, removed: &[Arc<Block>], added: &[Arc<Block>]) {
    let size = removed.len().max(added.len());
    ctx.changes = ctx.changes.saturating_add(size);
    for n in 0..size {
        let old = removed.get(n).map(Arc::as_ref);
        let new = added.get(n).map(Arc::as_ref);
        if let (Some(Block::Text(a)), Some(Block::Text(b))) = (old, new) {
            out.push(para_block(word_diff(doc, a, b, ctx)));
            continue;
        }
        if let Some(block) = old {
            let struck = mark_block(block, &|s| {
                s.del.get_or_insert(ctx.del);
            });
            out.push(Arc::new(struck));
        }
        if let Some(block) = new {
            let mut copy = block.clone();
            strip_block_revisions(&mut copy, ctx.preserve_del);
            mark_block_mut(&mut copy, &|style| style.ins = Some(ctx.ins));
            out.push(Arc::new(copy));
        }
    }
}

pub(super) fn diff_blocks(doc: &mut Document, original: &[Arc<Block>], revised: &[Arc<Block>], ctx: &mut DiffCtx, depth: usize) -> Blocks {
    let script = {
        // The type is a separate key. User text may contain any sentinel.
        let keys = |blocks: &[Arc<Block>]| {
            blocks
                .iter()
                .map(|block| (matches!(**block, Block::Grid(_)), ctx.opts.key(&alignment_text(block, depth, ctx.opts.fields))))
                .collect::<Vec<_>>()
        };
        lcs_ops(&keys(original), &keys(revised), ctx.budget)
    };
    let mut output = Vec::with_capacity(revised.len());
    let (mut old, mut new) = (original, revised);
    for region in script.chunk_by(|x, y| (*x == Op::Same) == (*y == Op::Same)) {
        if region.first() == Some(&Op::Same) {
            for (x, y) in old.iter().zip(new).take(region.len()) {
                match (x.as_ref(), y.as_ref()) {
                    (Block::Text(a), Block::Text(b)) => output.push(para_block(retained(doc, a, b, ctx))),
                    (Block::Grid(a), Block::Grid(b)) => diff_matched_table(doc, (Some(x), a), (Some(y), b), ctx, depth, &mut output),
                    _ => edit_group(doc, ctx, &mut output, std::slice::from_ref(x), std::slice::from_ref(y)),
                }
            }
            old = &old[region.len()..];
            new = &new[region.len()..];
        } else {
            let removed = region.iter().filter(|&&step| step == Op::Del).count();
            let added = region.len() - removed;
            edit_group(doc, ctx, &mut output, &old[..removed], &new[..added]);
            old = &old[removed..];
            new = &new[added..];
        }
    }
    output
}
