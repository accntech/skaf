use std::collections::VecDeque;

const HISTORY_LIMIT: usize = 100;
const BYTE_LIMIT: usize = 32 << 20;

#[derive(Clone)]
pub(crate) enum Entry<T, V> {
    Document(T),
    View(V),
}

struct Revision<T, V> {
    id: u64,
    weight: usize,
    value: Entry<T, V>,
}

#[derive(PartialEq, Eq)]
enum SavePoint {
    Missing,
    Revision(u64),
}

enum Direction {
    Undo,
    Redo,
}

impl Direction {
    fn from_redo(redo: bool) -> Self {
        if redo { Self::Redo } else { Self::Undo }
    }
}

pub(crate) struct History<T, V> {
    current: u64,
    next: u64,
    saved: SavePoint,
    bytes: usize,
    undo: VecDeque<Revision<T, V>>,
    redo: Vec<Revision<T, V>>,
}

impl<T, V> Default for History<T, V> {
    fn default() -> Self {
        Self {
            current: 0,
            next: 1,
            saved: SavePoint::Revision(0),
            bytes: 0,
            undo: VecDeque::new(),
            redo: Vec::new(),
        }
    }
}

impl<T: Clone, V: Clone> History<T, V> {
    pub(crate) fn dirty(&self) -> bool {
        self.saved != SavePoint::Revision(self.current)
    }

    pub(crate) fn mark_unsaved(&mut self) {
        self.saved = SavePoint::Missing;
    }

    pub(crate) fn mark_saved(&mut self) {
        self.saved = SavePoint::Revision(self.current);
    }

    pub(crate) fn revision(&self) -> u64 {
        self.current
    }

    pub(crate) fn apply(&mut self, old: T, weight: usize) {
        self.record(Entry::Document(old), weight);
        self.current = self.next;
        self.next += 1;
    }

    /// View changes share the undo order but do not change the saved document revision.
    pub(crate) fn apply_view(&mut self, old: V) {
        self.record(Entry::View(old), size_of::<V>());
    }

    fn record(&mut self, value: Entry<T, V>, weight: usize) {
        for revision in self.redo.drain(..) {
            self.bytes = self.bytes.saturating_sub(revision.weight);
        }
        self.bytes = self.bytes.saturating_add(weight);
        self.undo.push_back(Revision {
            id: self.current,
            weight,
            value,
        });
        self.trim();
    }

    pub(crate) fn peek(&self, redo: bool) -> Option<Entry<T, V>> {
        match Direction::from_redo(redo) {
            Direction::Redo => self.redo.last(),
            Direction::Undo => self.undo.back(),
        }
        .map(|revision| revision.value.clone())
    }

    pub(crate) fn step(&mut self, old: T, weight: usize, redo: bool) {
        self.move_entry(Entry::Document(old), weight, Direction::from_redo(redo));
    }

    pub(crate) fn step_view(&mut self, old: V, redo: bool) {
        self.move_entry(Entry::View(old), size_of::<V>(), Direction::from_redo(redo));
    }

    fn move_entry(&mut self, value: Entry<T, V>, weight: usize, direction: Direction) {
        let Some(revision) = (match direction {
            Direction::Redo => self.redo.pop(),
            Direction::Undo => self.undo.pop_back(),
        }) else {
            return;
        };
        self.bytes = self
            .bytes
            .saturating_sub(revision.weight)
            .saturating_add(weight);
        let moved = Revision {
            id: std::mem::replace(&mut self.current, revision.id),
            weight,
            value,
        };
        match direction {
            Direction::Redo => self.undo.push_back(moved),
            Direction::Undo => self.redo.push(moved),
        }
        self.trim();
    }

    fn trim(&mut self) {
        let total = |history: &Self| history.undo.len() + history.redo.len();
        while total(self) > 1 && (total(self) > HISTORY_LIMIT || self.bytes > BYTE_LIMIT) {
            let discard = if self.undo.len() > self.redo.len() {
                self.undo.pop_front()
            } else {
                Some(self.redo.remove(0))
            };
            if let Some(old) = discard {
                self.bytes = self.bytes.saturating_sub(old.weight);
            }
        }
    }

    pub(crate) fn can_step(&self, redo: bool) -> bool {
        match Direction::from_redo(redo) {
            Direction::Redo => !self.redo.is_empty(),
            Direction::Undo => !self.undo.is_empty(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Entry, History};

    #[test]
    fn undo_redo_and_branches_check_the_saved_revision() {
        let mut h = History::<_, ()>::default();
        h.apply("original", 128);
        h.mark_saved();
        h.apply("first edit", 128);
        assert!(h.dirty());
        assert!(matches!(h.peek(false), Some(Entry::Document("first edit"))));
        h.step("second edit", 128, false);
        assert!(!h.dirty());
        assert!(matches!(h.peek(true), Some(Entry::Document("second edit"))));
        h.step("first edit", 128, true);
        assert!(h.dirty());
        h.step("second edit", 128, false);
        h.apply("first edit", 128);
        assert!(h.dirty());
        assert!(!h.can_step(true));
    }
}
