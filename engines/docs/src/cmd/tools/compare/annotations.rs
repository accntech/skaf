//! Turn edits inside existing comments into regular story revisions.
//! Require the same thread membership and anchor IDs. A newly imported
//! thread needs its own anchors and a decision about author metadata.
use super::*;
use skaf_docs_model::PartKind;
use std::collections::HashSet;

pub(super) fn matching(a: &Document, b: &Document) -> Option<Vec<(u32, u32)>> {
    if a.comments.len() != b.comments.len() {
        return None;
    }
    let mut result = Vec::with_capacity(a.comments.len());
    let mut seen = [HashSet::new(), HashSet::new()];
    for (id, old) in &a.comments {
        let new = b.comments.get(id)?;
        if old.parent != new.parent
            || old.resolved != new.resolved
            || old.author != new.author
            || matches!((&old.durable_id,&new.durable_id),(Some(x),Some(y)) if x!=y)
            || old.parent.is_some_and(|parent| !a.comments.contains_key(&parent) || parent == *id)
            || !seen[0].insert(old.part)
            || !seen[1].insert(new.part)
            || a.parts.get(&old.part)?.kind != PartKind::Comment
            || b.parts.get(&new.part)?.kind != PartKind::Comment
        {
            return None;
        }
        result.push((old.part, new.part));
    }
    Some(result)
}
