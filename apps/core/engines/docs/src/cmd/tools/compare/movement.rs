//! Link exact whole-paragraph relocations across an unchanged boundary.
//! A repeated label cannot identify which copy the user moved.
use super::*;
use std::collections::{HashMap, HashSet};

#[derive(Default)]
struct Occurrences {
    from: Option<(usize, usize)>,
    to: Option<(usize, usize)>,
    ambiguous: bool,
}
fn movements(doc: &Document, ctx: &DiffCtx) -> Vec<(usize, usize)> {
    let mut seen = HashMap::<&str, Occurrences>::new();
    let mut segment = 0;
    for (index, block) in doc.body.iter().enumerate() {
        let Some(p) = block.as_para() else { continue };
        let marks = (p.mark.ins, p.mark.del);
        let side = match marks {
            (Some(i), None) if i == ctx.ins => Some(true),
            (None, Some(d)) if d == ctx.del => Some(false),
            _ => None,
        };
        if side.is_none() {
            segment += 1;
        }
        if p.text.trim().is_empty() {
            continue;
        }
        let record = seen.entry(&p.text).or_default();
        if p.section.is_some() || !p.objects.is_empty() || p.runs.iter().any(|r| (r.props.ins, r.props.del) != marks) {
            record.ambiguous = true;
            continue;
        }
        let target = match side {
            Some(true) => &mut record.to,
            Some(false) => &mut record.from,
            None => {
                record.ambiguous = true;
                continue;
            }
        };
        record.ambiguous |= target.replace((index, segment)).is_some();
    }
    let mut pairs = seen
        .into_values()
        .filter_map(|r| {
            let (from, a) = r.from?;
            let (to, b) = r.to?;
            (!r.ambiguous && a != b).then_some((from, to))
        })
        .collect::<Vec<_>>();
    pairs.sort_unstable();
    pairs
}

pub(super) fn link(doc: &mut Document, ctx: &DiffCtx) -> bool {
    let pairs = movements(doc, ctx);
    if pairs.is_empty() {
        return true;
    }
    if doc.revisions.len().saturating_add(pairs.len().saturating_mul(2)) > u32::MAX as usize {
        return false;
    }
    let mut used =
        doc.revisions.iter().filter_map(|rev| rev.move_name.as_deref()?.strip_prefix("move")?.parse::<usize>().ok()).collect::<HashSet<_>>();
    let mut serial = 0;
    for (from, to) in pairs {
        loop {
            serial += 1;
            if used.insert(serial) {
                break;
            }
        }
        let name = format!("move{serial}");
        for (index, insertion) in [(from, false), (to, true)] {
            let template = if insertion { ctx.ins } else { ctx.del };
            let mut revision = doc.revisions[template as usize].clone();
            revision.move_name = Some(name.clone());
            let id = doc.revisions.len() as u32;
            doc.revisions.push(revision);
            mark_block_mut(Arc::make_mut(&mut doc.body[index]), &|style| {
                if insertion { style.ins = Some(id) } else { style.del = Some(id) }
            });
        }
    }
    true
}
