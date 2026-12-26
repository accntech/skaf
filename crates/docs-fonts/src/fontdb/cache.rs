//! Bounded storage for immutable rasterizer results. Use a circular queue
//! for eviction. Repeated publication of a key cannot push other keys out.
use std::collections::{HashMap, VecDeque};
use std::hash::Hash;

pub(super) struct BoundedCache<K, V> {
    entries: HashMap<K, (V, usize)>,
    queue: VecDeque<K>,
    slots: usize,
    budget: usize,
    available: usize,
}

impl<K: Copy + Eq + Hash, V> BoundedCache<K, V> {
    pub(super) fn new(slots: usize) -> Self {
        Self::with_budget(slots, usize::MAX)
    }
    pub(super) fn with_budget(slots: usize, available: usize) -> Self {
        Self { budget: available, slots: slots.max(1), available, entries: Default::default(), queue: Default::default() }
    }

    #[cfg(test)]
    pub(super) fn len(&self) -> usize {
        self.entries.len()
    }
    pub(super) fn get(&self, key: &K) -> Option<&V> {
        self.entries.get(key).map(|entry| &entry.0)
    }
    #[cfg(test)]
    pub(super) fn insert(&mut self, key: K, value: V) {
        self.publish(key, value, 0)
    }
    pub(super) fn publish(&mut self, key: K, value: V, weight: usize) {
        // Two threads may compute the same path outside the lock.
        // Keep the existing immutable result and its place in the queue.
        if weight > self.budget || self.entries.contains_key(&key) {
            return;
        }
        while self.queue.len() >= self.slots || weight > self.available {
            let Some(old) = self.queue.pop_front() else {
                return;
            };
            self.discard(old);
        }
        self.available -= weight;
        self.entries.insert(key, (value, weight));
        self.queue.push_back(key);
    }
    fn discard(&mut self, key: K) {
        if let Some((_, charge)) = self.entries.remove(&key) {
            self.available += charge;
        }
    }
    pub(super) fn invalidate(&mut self, stale: impl Fn(K) -> bool) {
        let Self { entries, queue, available, .. } = self;
        queue.retain(|&key| {
            if !stale(key) {
                return true;
            }
            if let Some((_, weight)) = entries.remove(&key) {
                *available += weight;
            }
            false
        });
    }
}

/// Compute expensive paths outside the mutex. A competing publication
/// wins even when the caller started drawing the glyph first.
fn draw_cached<K: Copy + Eq + Hash, V: Clone>(
    store: &super::DrawingCache<K, V>,
    face: &super::FontFace,
    key: K,
    build: impl FnOnce() -> V,
    cost: impl FnOnce(&V) -> usize,
) -> V {
    let lock = || store.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    if let Some(value) = lock().get(&key).cloned() {
        return value;
    }
    let value = build();
    let mut cache = lock();
    if let Some(hit) = cache.get(&key) {
        return hit.clone();
    }
    if !face.retired.load(super::Ordering::Acquire) {
        cache.publish(key, value.clone(), cost(&value));
    }
    value
}

impl super::FontDb {
    /// Return the outline in font units with positive y pointing down the page.
    pub fn outline(&self, face: &super::FontFace, gid: u32) -> super::Arc<super::BezPath> {
        draw_cached(&self.outlines, face, (face.id, gid), || super::Arc::new(face.glyph_outline(gid)), |p| std::mem::size_of_val(p.elements()))
    }

    /// A failed hinting attempt can be shared for this face, glyph and exact size.
    pub fn hinted_outline(&self, face: &super::FontFace, gid: u32, ppem: f32) -> Option<super::Arc<super::BezPath>> {
        if !super::face::HINT_PPEM.contains(&ppem) || face.hinting_off.load(super::Ordering::Relaxed) {
            return None;
        }
        let size = ppem.to_bits();
        draw_cached(
            &self.hinted,
            face,
            (face.id, gid, size),
            || {
                let hint = draw_cached(&self.hinters, face, (face.id, size), || face.screen_hinter(ppem).map(super::Arc::new), |_| 0)?;
                face.hinted_glyph_outline(gid, &hint).map(super::Arc::new)
            },
            |outline| outline.as_ref().map_or(0, |p| std::mem::size_of_val(p.elements())),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn oversized_values_do_not_flush_the_cache() {
        let mut paths = BoundedCache::with_budget(4, 10);
        paths.publish('a', 1, 6);
        paths.publish('b', 2, 4);
        paths.publish('a', 1, 6);
        paths.publish('c', 3, usize::MAX);
        assert_eq!(paths.len(), 2);
        paths.publish('d', 4, 7);
        assert_eq!(paths.len(), 1);
        assert_eq!(paths.get(&'d'), Some(&4));
        paths.invalidate(|letter| letter == 'd');
        assert_eq!(paths.available, 10);
        paths.publish('e', 5, 10);
        assert_eq!(paths.get(&'e'), Some(&5));
    }
}
