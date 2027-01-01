//! Track input receipts and deliver application changes independently.
use crate::ime::{ImeCaretState, next_ime_state_revision};
use crate::{CmdError, ImeEditOutcome};
use serde_json::Value;

use super::Session;

#[derive(Default)]
pub(super) enum ImeReceipt {
    #[default]
    Unobserved,
    Current {
        caret: ImeCaretState,
        revision: u64,
    },
    Exhausted,
}

#[derive(Default)]
pub(super) struct InputReport {
    pub(super) edit: ImeEditOutcome,
    pub(super) changed: bool,
}

impl InputReport {
    fn drain_application_change(&mut self) -> bool {
        let notified = self.changed;
        self.changed = false;
        notified
    }

    pub(super) fn finish(&mut self, selection_changed: bool, may_edit: bool) -> bool {
        let edit = &mut self.edit;
        edit.selection_changed = selection_changed;
        let inferred = may_edit && !edit.classified;
        edit.state_changed |= edit.content_changed || inferred;
        edit.state_changed
    }
}

impl Session {
    /// The effect reported by the current command for IME receipt processing.
    pub fn ime_edit_outcome(&self) -> ImeEditOutcome {
        self.input_report.edit
    }

    pub(crate) fn set_ime_edit_outcome(&mut self, outcome: ImeEditOutcome) {
        self.input_report.edit = outcome;
    }

    /// Drain the notification that an application command changed the IME state.
    pub fn take_pending_ime_application_change(&mut self) -> bool {
        self.input_report.drain_application_change()
    }

    /// Pin revision allocation to the exhausted state for producer tests.
    #[cfg(any(test, feature = "test-support"))]
    #[doc(hidden)]
    pub fn exhaust_ime_state_revision(&mut self) {
        self.ime_receipt = ImeReceipt::Exhausted;
    }

    /// Return the revision of the current body selection or equation edit position.
    pub fn ime_state_revision(&mut self) -> Option<u64> {
        // Receipt producers may ask several times at the same caret. Clone the path only when the caret moved.
        match &self.ime_receipt {
            ImeReceipt::Current { caret, revision } if self.ime_caret_matches(caret) => Some(*revision),
            ImeReceipt::Exhausted => None,
            ImeReceipt::Unobserved | ImeReceipt::Current { .. } => self.refresh_ime_receipt(self.current_ime_caret_state()),
        }
    }

    pub(super) fn ime_caret_matches(&self, last: &ImeCaretState) -> bool {
        match (last, &self.math) {
            (ImeCaretState::Body(previous), None) => previous == &self.sel,
            (ImeCaretState::Equation { session, pos }, Some(math)) => *session == math.session && pos == &math.pos,
            _ => false,
        }
    }

    pub(super) fn current_ime_caret_state(&self) -> ImeCaretState {
        self.math
            .as_ref()
            .map_or_else(|| ImeCaretState::Body(self.sel.clone()), |math| ImeCaretState::Equation { session: math.session, pos: math.pos.clone() })
    }

    pub(super) fn refresh_ime_receipt(&mut self, caret: ImeCaretState) -> Option<u64> {
        if matches!(self.ime_receipt, ImeReceipt::Exhausted) {
            return None;
        }
        let revision = next_ime_state_revision();
        self.ime_receipt = revision.map_or(ImeReceipt::Exhausted, |revision| ImeReceipt::Current { caret, revision });
        revision
    }

    /// Execute an IME-originated command without setting the application-change notification.
    pub fn run_ime(&mut self, id: &str, params: &Value) -> Result<Value, CmdError> {
        if self.ime_origin {
            return self.run(id, params);
        }
        self.ime_origin = true;
        let outcome = self.run(id, params);
        self.ime_origin = false;
        outcome
    }
}
