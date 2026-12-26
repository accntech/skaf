//! Pair running stories by section and use, never by package-local identifiers.
use super::*;

// Only publish a mapping when the linked-section structure is preserved.
// Splitting a shared story or creating a new slot requires a section revision.
pub(super) fn pair_running(base: &Document, incoming: &mut Document) -> Option<Vec<(u32, u32)>> {
    let old = base.sections();
    let new = incoming.sections();
    if old.len() != new.len() {
        return None;
    }
    let mut pairs = BTreeMap::new();
    let mut reverse = BTreeMap::new();
    let mut breaks = Vec::new();
    for (ordinal, ((_, a), (index, b))) in old.into_iter().zip(&new).enumerate() {
        for (kind, local, foreign) in
            [(skaf_docs_model::PartKind::Header, a.headers, b.headers), (skaf_docs_model::PartKind::Footer, a.footers, b.footers)]
        {
            for slot in [(local.default, foreign.default), (local.first, foreign.first), (local.even, foreign.even)] {
                match slot {
                    (None, None) => (),
                    (Some(x), Some(y)) if base.parts.get(&x)?.kind == kind && incoming.parts.get(&y)?.kind == kind => {
                        if pairs.insert(x, y).is_some_and(|id| id != y) || reverse.insert(y, x).is_some_and(|id| id != x) {
                            return None;
                        }
                    }
                    _ => return None,
                }
            }
        }
        if ordinal + 1 < new.len() && (a.headers != b.headers || a.footers != b.footers) {
            breaks.push((*index, a.headers, a.footers));
        }
    }
    // Body paragraphs can be adopted directly during comparison. Keep
    // their running-story references valid in the receiving document.
    for (index, head, foot) in breaks {
        if let Block::Text(line) = Arc::make_mut(&mut incoming.body[index])
            && let Some(section) = &mut line.section
        {
            section.headers = head;
            section.footers = foot;
        }
    }
    Some(pairs.into_iter().collect())
}
