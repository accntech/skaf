//! Revisions let clients distinguish changes to file state, editing state, and the open document identity.
use super::super::{DOCUMENT_IDS, Session};

enum Change {
    Content,
    Password,
}
impl Session {
    // A password-only edit must not invalidate text layout.
    fn changed(&mut self, change: Change) {
        let clock = match change {
            Change::Content => &mut self.rev,
            Change::Password => &mut self.password_rev,
        };
        *clock = clock.wrapping_add(1);
        self.dirty = true;
    }
    pub fn document_id(&self) -> u64 {
        self.document_id
    }

    pub fn rev(&self) -> u64 {
        self.rev
    }

    pub fn touch(&mut self) {
        self.changed(Change::Content);
    }

    pub fn password_rev(&self) -> u64 {
        self.password_rev
    }

    pub fn note_password_change(&mut self) {
        self.changed(Change::Password);
    }

    pub fn ime_body_epoch(&self) -> u64 {
        self.ime_body_epoch
    }

    /// Retire stale body IME context whenever the underlying story is replaced.
    pub fn note_body_replaced(&mut self) {
        match self.ime_body_epoch.checked_add(1) {
            Some(epoch) => self.ime_body_epoch = epoch,
            None => {
                let refreshed = DOCUMENT_IDS.allocate();
                if let Some(active) = self.order.iter_mut().find(|id| **id == self.document_id) {
                    *active = refreshed;
                }
                self.document_id = refreshed;
                self.ime_body_epoch = 0;
            }
        }
    }
}
