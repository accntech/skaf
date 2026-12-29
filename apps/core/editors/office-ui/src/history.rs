use std::collections::VecDeque;

const HISTORY_LIMIT: usize = 100;
const BYTE_LIMIT: usize = 32 << 20;

struct Revision<T> {
    id: u64,
    weight: usize,
    value: T,
}

pub(crate) struct History<T> {
    current: u64,
    next: u64,
    saved: Option<u64>,
    bytes: usize,
    undo: VecDeque<Revision<T>>,
    redo: Vec<Revision<T>>,
}

impl<T> Default for History<T> {
    fn default() -> Self {
        Self {
            current: 0,
            next: 1,
            saved: Some(0),
            bytes: 0,
            undo: VecDeque::new(),
            redo: Vec::new(),
        }
    }
}

impl<T: Clone> History<T> {
    pub(crate) fn dirty(&self) -> bool {
        self.saved != Some(self.current)
    }

    pub(crate) fn mark_unsaved(&mut self) {
        self.saved = None;
    }

    pub(crate) fn mark_saved(&mut self) {
        self.saved = Some(self.current);
    }

    pub(crate) fn revision(&self) -> u64 {
        self.current
    }

    pub(crate) fn apply(&mut self, old: T, weight: usize) {
        for revision in self.redo.drain(..) {
            self.bytes = self.bytes.saturating_sub(revision.weight);
        }
        self.bytes = self.bytes.saturating_add(weight);
        self.undo.push_back(Revision {
            id: self.current,
            weight,
            value: old,
        });
        self.current = self.next;
        self.next += 1;
        self.trim();
    }

    pub(crate) fn peek(&self, redo: bool) -> Option<T> {
        if redo {
            self.redo.last()
        } else {
            self.undo.back()
        }
        .map(|revision| revision.value.clone())
    }

    pub(crate) fn step(&mut self, old: T, weight: usize, redo: bool) {
        let Some(revision) = (if redo {
            self.redo.pop()
        } else {
            self.undo.pop_back()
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
            value: old,
        };
        if redo {
            self.undo.push_back(moved);
        } else {
            self.redo.push(moved);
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
        if redo {
            !self.redo.is_empty()
        } else {
            !self.undo.is_empty()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::History;

    #[test]
    fn undo_redo_and_branches_check_the_saved_revision() {
        let mut h = History::default();
        h.apply("original", 128);
        h.mark_saved();
        h.apply("first edit", 128);
        assert!(h.dirty());
        assert_eq!(h.peek(false), Some("first edit"));
        h.step("second edit", 128, false);
        assert!(!h.dirty());
        assert_eq!(h.peek(true), Some("second edit"));
        h.step("first edit", 128, true);
        assert!(h.dirty());
        h.step("second edit", 128, false);
        h.apply("first edit", 128);
        assert!(h.dirty());
        assert!(!h.can_step(true));
    }
}
