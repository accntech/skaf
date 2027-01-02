use std::collections::VecDeque;

const HISTORY_LIMIT: usize = 100;
const BYTE_LIMIT: usize = 32 << 20;

#[derive(Clone)]
pub(crate) enum Entry<T, V> {
    Document(T),
    View(V),
}

struct Revision<T, V, M> {
    id: u64,
    weight: usize,
    value: Entry<T, V>,
    metadata: Option<M>,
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

pub(crate) struct History<T, V, M = ()> {
    current: u64,
    next: u64,
    saved: SavePoint,
    bytes: usize,
    undo: VecDeque<Revision<T, V, M>>,
    redo: Vec<Revision<T, V, M>>,
}

impl<T, V, M> Default for History<T, V, M> {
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

impl<T: Clone, V: Clone, M> History<T, V, M> {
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

    pub(crate) fn next_document_revision(&self) -> u64 {
        self.next
    }

    pub(crate) fn apply(&mut self, old: T, weight: usize) {
        self.apply_with_metadata(old, weight, None);
    }

    pub(crate) fn apply_with_metadata(&mut self, old: T, weight: usize, metadata: Option<M>) {
        self.record(Entry::Document(old), weight, metadata);
        self.current = self.next;
        self.next += 1;
    }

    /// View changes share the undo order but do not change the saved document revision.
    pub(crate) fn apply_view(&mut self, old: V) {
        self.record(Entry::View(old), size_of::<V>(), None);
    }

    fn record(&mut self, value: Entry<T, V>, weight: usize, metadata: Option<M>) {
        for revision in self.redo.drain(..) {
            self.bytes = self.bytes.saturating_sub(revision.weight);
        }
        self.bytes = self.bytes.saturating_add(weight);
        self.undo.push_back(Revision {
            id: self.current,
            weight,
            value,
            metadata,
        });
        self.trim();
    }

    pub(crate) fn peek(&self, redo: bool) -> Option<Entry<T, V>> {
        self.peek_revision(redo)
            .map(|revision| revision.value.clone())
    }

    pub(crate) fn peek_metadata(&self, redo: bool) -> Option<&M> {
        self.peek_revision(redo)?.metadata.as_ref()
    }

    fn peek_revision(&self, redo: bool) -> Option<&Revision<T, V, M>> {
        match Direction::from_redo(redo) {
            Direction::Redo => self.redo.last(),
            Direction::Undo => self.undo.back(),
        }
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
            metadata: revision.metadata,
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

    #[test]
    fn metadata_follows_its_entry_across_view_changes_and_history_branches() {
        let mut history = History::<_, _, _>::default();
        history.apply_with_metadata("original", 128, Some("shift"));
        history.apply_view(10);
        history.apply("shifted", 128);

        assert_eq!(history.peek_metadata(false), None);
        history.step("formatted", 128, false);
        assert_eq!(history.peek_metadata(false), None);
        history.step_view(20, false);
        assert_eq!(history.peek_metadata(false), Some(&"shift"));
        history.step("shifted", 128, false);
        assert_eq!(history.peek_metadata(true), Some(&"shift"));

        history.step("original", 128, true);
        assert_eq!(history.peek_metadata(false), Some(&"shift"));
        assert_eq!(history.peek_metadata(true), None);
        history.step("shifted", 128, false);
        history.apply("original", 128);
        assert!(!history.can_step(true));
        assert_eq!(history.peek_metadata(false), None);
    }
}
