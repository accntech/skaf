//! Compare the contents of standalone body frames as stories. Refuse an
//! ambiguous mapping before changing any anchors in the incoming snapshot.
use super::*;

fn anchors(document: &Document) -> Option<Vec<(usize, usize, u32)>> {
    let mut result = Vec::new();
    let mut valid = true;
    let mut index = 0;
    for_each_para(&document.body, |p| {
        for (object, shape) in p.objects.iter().enumerate() {
            match shape {
                InlineObject::Shape { story: Some(id), .. } => result.push((index, object, *id)),
                InlineObject::Group { .. } if !shape.text_boxes().is_empty() => valid = false,
                _ => (),
            }
        }
        index += 1;
    });
    for part in document.parts.values() {
        if part.kind == skaf_docs_model::PartKind::TextBox && part.body.next.is_some() {
            return None;
        }
        for_each_para(&part.blocks, |p| valid &= !p.objects.iter().any(|obj| !obj.text_boxes().is_empty()));
        if !valid {
            return None;
        }
    }
    valid.then_some(result)
}

pub(super) fn pairs(base: &Document, other: &Document) -> Option<Vec<(u32, u32)>> {
    let old = anchors(base)?;
    let new = anchors(other)?;
    if old.len() != new.len() {
        return None;
    }
    let mut map = BTreeMap::new();
    let mut reverse = BTreeMap::new();
    for ((p, i, a), (q, j, b)) in old.into_iter().zip(new) {
        if (p, i) != (q, j)
            || base.parts.get(&a)?.kind != skaf_docs_model::PartKind::TextBox
            || other.parts.get(&b)?.kind != skaf_docs_model::PartKind::TextBox
            || map.insert(a, b).is_some()
            || reverse.insert(b, a).is_some()
        {
            return None;
        }
    }
    Some(map.into_iter().collect())
}

pub(super) fn attach(incoming: &mut Document, pairs: &[(u32, u32)]) {
    let ids: BTreeMap<_, _> = pairs.iter().filter(|(a, b)| a != b).map(|&(a, b)| (b, a)).collect();
    if !ids.is_empty() {
        incoming.objects_mut(&|obj| matches!(obj,InlineObject::Shape { story:Some(id),.. } if ids.contains_key(id)), &mut |obj| {
            if let InlineObject::Shape { story: Some(id), .. } = obj
                && let Some(local) = ids.get(id)
            {
                *id = *local
            }
        });
    }
}
