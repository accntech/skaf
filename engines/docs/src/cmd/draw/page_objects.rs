//! Map byte positions from the page layout to the corresponding drawing objects.
use skaf_docs_model::{Document, InlineObject, Path, StoryRef, para::OBJ};
use std::collections::HashMap;

pub(super) struct PageObjects<'doc> {
    source: &'doc Document,
    // Paragraphs stay immovable throughout this shared borrow. Their addresses
    // distinguish stories and nested cells without copying a Path at each hit.
    indices: Option<HashMap<usize, Vec<usize>>>,
}

impl<'doc> PageObjects<'doc> {
    pub(super) fn for_document(source: &'doc Document) -> Self {
        Self { source, indices: None }
    }

    pub(super) fn get(&mut self, story: StoryRef, path: &Path, offset: usize) -> Option<&'doc InlineObject> {
        let para = self.source.para(story, path)?;
        if para.objects.is_empty() || !para.text.get(offset..)?.starts_with(OBJ) {
            return None;
        }
        if let [only] = para.objects.as_slice() {
            skaf_docs_model::work::steps(offset.saturating_add(OBJ.len_utf8()));
            return (!para.text[..offset].contains(OBJ)).then_some(only);
        }
        let key = std::ptr::from_ref(para).addr();
        let hits = self.indices.get_or_insert_with(HashMap::new).entry(key).or_default();
        let start = match hits.last().copied() {
            Some(last) if last >= offset => {
                let i = hits.binary_search(&offset).ok()?;
                return para.objects.get(i);
            }
            Some(last) => last + OBJ.len_utf8(),
            None => 0,
        };
        let slots = para.objects.len().saturating_sub(hits.len());
        if slots == 0 {
            return None;
        }
        // The requested byte is a known marker. Only scan the gap before it.
        let gap = para.text.get(start..offset)?;
        skaf_docs_model::work::steps(gap.len() + OBJ.len_utf8());
        hits.extend(gap.match_indices(OBJ).take(slots).map(|(relative, _)| start + relative));
        let object = para.objects.get(hits.len())?;
        hits.push(offset);
        Some(object)
    }
}
