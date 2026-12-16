//! One recency queue for all sessions. Keep version identity once per document.
use baya_pdf_engine::DocId;
use baya_pdf_render::PageText;
#[cfg(test)]
use baya_pdf_render::TextGlyph;
use std::collections::{BTreeMap, HashMap};
use std::sync::{Arc, Weak};
const BYTE_BUDGET: usize = 64 << 20;
const PAGE_BUDGET: usize = 4096;
struct Page {
    data: Arc<PageText>,
    cost: usize,
    age: u64,
}
struct DocumentPages {
    source: Weak<Vec<u8>>,
    items: HashMap<usize, Page>,
}
pub(super) struct TextCache {
    docs: HashMap<DocId, DocumentPages>,
    order: BTreeMap<u64, (DocId, usize)>,
    bytes: usize,
    budget: usize,
    clock: u64,
}
impl Default for TextCache {
    fn default() -> Self {
        Self { docs: Default::default(), order: Default::default(), bytes: 0, budget: BYTE_BUDGET, clock: 0 }
    }
}
impl TextCache {
    #[cfg(test)]
    pub(super) fn new(budget: usize) -> Self {
        Self { budget, ..Self::default() }
    }
    pub(super) fn remove(&mut self, id: &DocId) {
        if let Some(old) = self.docs.remove(id) {
            for p in old.items.into_values() {
                self.order.remove(&p.age);
                self.bytes -= p.cost;
            }
        }
    }
    pub(super) fn prepare(&mut self, id: DocId, version: &Arc<Vec<u8>>) {
        if self.docs.get(&id).is_some_and(|d| !std::ptr::eq(d.source.as_ptr(), Arc::as_ptr(version))) {
            self.remove(&id)
        }
    }
    fn tick(&mut self) -> u64 {
        if let Some(next) = self.clock.checked_add(1) {
            self.clock = next
        } else {
            self.docs.clear();
            self.order.clear();
            self.bytes = 0;
            self.clock = 1
        }
        self.clock
    }
    pub(super) fn get(&mut self, id: DocId, page: usize) -> Option<Arc<PageText>> {
        let now = self.tick();
        let hit = self.docs.get_mut(&id)?.items.get_mut(&page)?;
        let old = std::mem::replace(&mut hit.age, now);
        self.order.remove(&old);
        self.order.insert(now, (id, page));
        Some(Arc::clone(&hit.data))
    }
    fn discard(&mut self, id: DocId, n: usize) {
        let Some(doc) = self.docs.get_mut(&id) else { return };
        if let Some(page) = doc.items.remove(&n) {
            self.bytes -= page.cost;
            self.order.remove(&page.age);
        }
        if doc.items.is_empty() {
            self.docs.remove(&id);
        }
    }
    pub(super) fn insert(&mut self, id: DocId, n: usize, version: &Arc<Vec<u8>>, data: Arc<PageText>) {
        self.prepare(id, version);
        self.discard(id, n);
        let cost = retained_bytes(&data);
        let Some(room) = self.budget.checked_sub(cost) else { return };
        let age = self.tick();
        while self.bytes > room || self.order.len() >= PAGE_BUDGET {
            let Some((&_, &(doc, page))) = self.order.first_key_value() else { break };
            self.discard(doc, page);
        }
        let doc = self.docs.entry(id).or_insert_with(|| DocumentPages { source: Arc::downgrade(version), items: HashMap::new() });
        doc.items.insert(n, Page { data, cost, age });
        self.bytes += cost;
        self.order.insert(age, (id, n));
    }
    #[cfg(test)]
    pub(super) fn len(&self) -> usize {
        self.order.len()
    }
    #[cfg(test)]
    pub(super) fn bytes(&self) -> usize {
        self.bytes
    }
}
fn retained_bytes(p: &PageText) -> usize {
    fn bytes<T>(v: &Vec<T>) -> usize {
        v.capacity().saturating_mul(size_of::<T>())
    }
    [size_of::<PageText>(), size_of::<[usize; 2]>(), bytes(&p.glyphs), bytes(&p.line_of), bytes(&p.space_before)]
        .into_iter()
        .chain(p.glyphs.iter().map(|g| g.text.capacity()))
        .fold(0usize, usize::saturating_add)
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn budget_counts_owned_capacity_and_lru_is_shared_across_documents() {
        let mut text = PageText::default();
        text.glyphs.reserve(32);
        text.line_of.reserve(48);
        text.space_before.reserve(64);
        let mut word = String::with_capacity(1000);
        word.push('a');
        text.glyphs.push(TextGlyph { text: word, rect: [0.0; 4], quad: [[0.0; 2]; 4], direction: [1.0, 0.0] });
        let cost = retained_bytes(&text);
        assert!(cost >= 32 * std::mem::size_of::<TextGlyph>() + 48 * 4 + 64 + 1000);
        let text = Arc::new(text);
        let version = Arc::new(vec![1]);
        let mut cache = TextCache::new(cost * 2);
        cache.insert(DocId(1), 0, &version, text.clone());
        cache.insert(DocId(2), 0, &version, text.clone());
        assert!(Arc::ptr_eq(&cache.get(DocId(1), 0).unwrap(), &text));
        cache.insert(DocId(3), 0, &version, text.clone());
        assert!(cache.get(DocId(2), 0).is_none(), "least recently used page in another document is evicted");
        assert_eq!(cache.bytes, 2 * cost);
        cache.insert(DocId(1), 0, &version, text.clone());
        assert_eq!(cache.bytes, 2 * cost, "replacement does not double-count");
        let next_version = Arc::new(vec![1]);
        cache.prepare(DocId(1), &next_version);
        assert!(cache.get(DocId(1), 0).is_none(), "equal bytes in a new Arc are a new version");
        assert_eq!(cache.bytes, cost);
        cache.remove(&DocId(3));
        assert_eq!((cache.bytes, cache.len(), cache.order.len()), (0, 0, 0));
        assert_eq!(Arc::strong_count(&version), 1, "the cache never retains a PDF byte buffer");
    }

    #[test]
    fn oversized_pages_bypass_cache_and_empty_pages_have_a_bookkeeping_limit() {
        let text = Arc::new(PageText::default());
        let version = Arc::new(vec![]);
        let cost = retained_bytes(&text);
        let mut tiny = TextCache::new(cost - 1);
        tiny.insert(DocId(1), 0, &version, text.clone());
        assert_eq!((tiny.bytes, tiny.len()), (0, 0));
        let mut cache = TextCache::default();
        for page in 0..PAGE_BUDGET + 50 {
            cache.insert(DocId(1), page, &version, text.clone());
        }
        assert_eq!(cache.len(), PAGE_BUDGET);
        assert!(cache.get(DocId(1), 0).is_none());
        assert!(cache.get(DocId(1), PAGE_BUDGET + 49).is_some());
        assert_eq!(cache.bytes, PAGE_BUDGET * cost);
        cache.clock = u64::MAX;
        cache.insert(DocId(2), 0, &version, text);
        assert_eq!((cache.bytes, cache.len()), (cost, 1), "recency counter rollover safely clears old state");
    }
}
