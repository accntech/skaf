//! Input methods can hold an edit receipt past a selection change, including
//! when another document takes focus. Revisions must be unique across sessions.
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

#[derive(Debug, Clone, Eq, PartialEq)]
pub(super) enum ImeCaretState {
    Body(crate::doc_state::Selection),
    Equation { session: u64, pos: skaf_docs_model::math_edit::MathPos },
}

struct Revisions(AtomicU64);

impl Revisions {
    fn issue(&self) -> Option<u64> {
        // This sequence only allocates identifiers. No document data is
        // published through the counter. Reserve MAX as the exhausted state.
        let mut slot = self.0.load(Relaxed);
        loop {
            let next = slot.checked_add(1)?;
            match self.0.compare_exchange_weak(slot, next, Relaxed, Relaxed) {
                Ok(id) => return Some(id),
                Err(observed) => slot = observed,
            }
        }
    }
}

pub(super) fn next_ime_state_revision() -> Option<u64> {
    static PROCESS: Revisions = Revisions(AtomicU64::new(1));
    PROCESS.issue()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Session, doc_state::Selection};
    use serde_json::json;
    use skaf_docs_model::{Document, Pos};

    #[test]
    fn the_last_receipt_can_only_be_issued_once() {
        let source = Revisions(AtomicU64::new(u64::MAX - 1));
        assert_eq!(source.issue(), Some(u64::MAX - 1));
        assert_eq!(source.issue(), None);
        assert_eq!(source.0.load(Relaxed), u64::MAX);
    }

    #[test]
    #[cfg(not(target_arch = "wasm32"))]
    fn concurrent_producers_get_disjoint_receipts() {
        let source = Revisions(AtomicU64::new(1));
        let mut ids = std::thread::scope(|scope| {
            let handles = (0..4).map(|_| scope.spawn(|| (0..512).map(|_| source.issue().unwrap()).collect::<Vec<_>>())).collect::<Vec<_>>();
            handles.into_iter().flat_map(|h| h.join().unwrap()).collect::<Vec<_>>()
        });
        ids.sort_unstable();
        assert!(ids.into_iter().eq(1..=2048));
    }

    #[test]
    fn caret_reads_stabilize_after_direct_motion_selection_and_edits() {
        let mut editor = Session::new(Document::from_text("sample"));
        let mut last = editor.ime_state_revision().unwrap();
        assert_eq!(editor.ime_state_revision(), Some(last));
        for action in [None, Some("select.all"), Some("para.alignCenter")] {
            match action {
                None => editor.sel = Selection::caret(Pos::body(0, 3)),
                Some(command) => {
                    editor.run(command, &json!({})).unwrap();
                }
            }
            let revision = editor.ime_state_revision().unwrap();
            assert!(revision > last);
            assert_eq!(editor.ime_state_revision(), Some(revision));
            last = revision;
        }
    }

    #[test]
    fn exhaustion_preserves_the_classification_of_equation_input() {
        let mut editor = Session::new(Document::new());
        editor.run("insert.equation", &json!({})).unwrap();
        editor.exhaust_ime_state_revision();
        assert!(editor.ime_state_revision().is_none());
        editor.run_ime("equation.type", &json!({"text":"y"})).unwrap();
        let result = editor.ime_edit_outcome();
        assert_eq!((result.classified, result.content_changed, result.state_changed), (true, true, true));
        assert!(editor.ime_state_revision().is_none());
    }

    #[test]
    fn input_notifications_distinguish_application_commands() {
        let mut editor = Session::new(Document::from_text("draft"));
        editor.run("para.alignCenter", &json!({})).unwrap();
        assert!(editor.take_pending_ime_application_change());
        assert!(!editor.take_pending_ime_application_change());
        let insert = json!({"text":"字"});
        editor.run_ime("text.insert", &insert).unwrap();
        assert!(!editor.take_pending_ime_application_change());
        editor.run("text.insert", &insert).unwrap();
        assert!(editor.take_pending_ime_application_change());
    }

    #[test]
    fn failed_input_and_nested_macro_restore_the_callers_origin() {
        let mut editor = Session::new(Document::from_text("paragraph"));
        let define = json!({"define":{"name":"align","steps":[{"params":{},"command":"para.alignCenter"}]}});
        editor.run("tools.macros", &define).unwrap();
        editor.take_pending_ime_application_change();
        for id in ["unknown.test", "equation.backspace"] {
            assert!(editor.run_ime(id, &json!({})).is_err());
            assert!(!editor.take_pending_ime_application_change());
        }
        let invoke = json!({"run":"align"});
        editor.run_ime("tools.macros", &invoke).unwrap();
        assert!(!editor.take_pending_ime_application_change());
        editor.run("tools.macros", &invoke).unwrap();
        assert!(editor.take_pending_ime_application_change());
    }
}
