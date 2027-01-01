//! Session-side coordination for the desktop recovery worker.

use crate::{CmdError, CmdResult, Session};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

/// The desktop and command APIs expose only these fields, never filesystem paths.
#[derive(Debug, Serialize, Deserialize, Clone, Eq, PartialEq)]
pub struct RecoveryInfo {
    pub id: String,
    pub name: String,
    #[serde(rename = "savedAt")]
    pub saved_at: String,
}

#[cfg(not(target_arch = "wasm32"))]
mod desktop;
#[cfg(not(target_arch = "wasm32"))]
pub(crate) use desktop::{
    DocRecovery, InPlaceBackupManifest, MAX_IN_PLACE_BACKUP_BYTES, Recovery, Slot, in_place_dir, lock_in_place_registration, new_record_id,
    write_in_place_manifest,
};

impl Session {
    /// A snapshot belongs to the worker until a restore or deletion finishes.
    /// Use the same exclusion rule for discovery and for commands sent by id.
    #[cfg(not(target_arch = "wasm32"))]
    fn unavailable_copies<'a>(&'a self, worker: &'a Recovery) -> impl Iterator<Item = &'a str> {
        let active = self.recovery_slots().filter_map(|entry| entry.2.record_id());
        let loading = worker.loaded_restore_id();
        active.chain(loading).chain(worker.closing())
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn visible_copies(&self) -> impl Iterator<Item = &RecoveryInfo> {
        self.recovery.iter().filter(|worker| !worker.documents.is_empty()).flat_map(|worker| {
            let hidden: std::collections::HashSet<_> = self.unavailable_copies(worker).collect();
            worker.documents.iter().filter(move |item| !hidden.contains(item.id.as_str()))
        })
    }

    #[cfg(target_arch = "wasm32")]
    fn visible_copies(&self) -> impl Iterator<Item = &RecoveryInfo> {
        std::iter::empty()
    }

    /// Return an owned snapshot for desktop callers, in the worker's newest-first order.
    pub fn recovery_documents(&self) -> Vec<RecoveryInfo> {
        self.visible_copies().cloned().collect()
    }

    pub fn recovery_ready(&self) -> bool {
        #[cfg(not(target_arch = "wasm32"))]
        return self.recovery.as_ref().is_some_and(Recovery::ready);
        #[cfg(target_arch = "wasm32")]
        false
    }

    pub fn recovery_busy(&self) -> bool {
        #[cfg(not(target_arch = "wasm32"))]
        return self.recovery.as_ref().is_some_and(Recovery::busy);
        #[cfg(target_arch = "wasm32")]
        false
    }

    pub fn recovery_retained_backup_count(&self) -> usize {
        #[cfg(not(target_arch = "wasm32"))]
        return self.recovery.as_ref().map_or(0, |recovery| recovery.retained_backup_count);
        #[cfg(target_arch = "wasm32")]
        0
    }

    pub fn recovery_error(&self) -> Option<&str> {
        #[cfg(not(target_arch = "wasm32"))]
        return self.recovery.as_ref().and_then(|recovery| recovery.error.as_deref());
        #[cfg(target_arch = "wasm32")]
        None
    }

    pub fn recovery_wait(&self) -> Option<std::time::Duration> {
        #[cfg(not(target_arch = "wasm32"))]
        return self.recovery.as_ref().and_then(|recovery| recovery.wait(self.recovery_slots()));
        #[cfg(target_arch = "wasm32")]
        None
    }

    /// Poll for completed work, install a requested restore and schedule the next due write.
    pub fn recovery_tick(&mut self) {
        #[cfg(not(target_arch = "wasm32"))]
        self.with_recovery(|session, recovery| {
            session.receive_recovery(recovery, false);
            session.install_recovered_document(recovery);
            if let Err(error) = recovery.tick(session.recovery_docs(), std::time::Instant::now()) {
                recovery.error = Some(error);
            }
            if let Some(error) = &recovery.error {
                session.status.clone_from(error);
            }
        });
    }

    /// Wait for any write in progress and clear obsolete records before desktop shutdown.
    pub fn finish_recovery(&mut self) {
        #[cfg(not(target_arch = "wasm32"))]
        self.with_recovery(|session, recovery| {
            session.receive_recovery(recovery, true);
            let closed = recovery.take_closed().into_iter().map(|id| (id, None));
            let saved =
                session.recovery_docs().filter(|doc| !doc.wants_copy).filter_map(|doc| Some((doc.slot.record_id()?.to_owned(), Some(doc.id))));
            let obsolete: Vec<_> = closed.chain(saved).collect();
            for (id, document) in obsolete {
                match recovery.discard_now(&id, document) {
                    Ok(event) => session.apply_recovery_event(recovery, event),
                    Err(error) => recovery.error = Some(error),
                }
            }
            if let Some(error) = &recovery.error {
                log::warn!("recovery: {error}");
            }
        });
    }

    /// Queue deletion of the active copy and wait for another edit before saving it again.
    pub fn discard_recovery_copy(&mut self) {
        #[cfg(not(target_arch = "wasm32"))]
        {
            let revision = self.rev();
            let Some(recovery) = self.recovery.as_mut() else { return };
            if let Some(key) = self.recovery_slot.detach_current(revision) {
                recovery.close(key);
            }
        }
    }

    /// Remove the current unencrypted snapshot before the application protects the document.
    pub(crate) fn clear_recovery_before_password(&mut self) -> Result<(), CmdError> {
        #[cfg(not(target_arch = "wasm32"))]
        self.with_recovery(|session, recovery| {
            session.receive_recovery(recovery, true);
            if let Some(id) = session.recovery_slot.record_id().map(str::to_owned) {
                let event = recovery.discard_now(&id, Some(session.document_id())).map_err(CmdError::Failed)?;
                session.apply_recovery_event(recovery, event);
                if session.recovery_slot.record_id().is_some() {
                    let message = recovery.error.clone().unwrap_or_else(|| "Could not delete the recovery copy".into());
                    return Err(CmdError::Failed(message));
                }
                session.recovery_slot.invalidate_revision();
            }
            Ok(())
        })
        .transpose()?;
        Ok(())
    }

    pub(crate) fn recover(&mut self, params: &Value) -> CmdResult {
        let actions = ["restore", "discard", "reclaimBackups"];
        let mut selected = actions.into_iter().filter_map(|name| params.get(name).map(|value| (name, value)));
        let action = selected.next().or_else(|| params.get("refresh").map(|value| ("refresh", value)));
        if selected.next().is_some() {
            return Err(CmdError::Params("Use restore, discard or reclaimBackups".into()));
        }
        if let Some((action, value)) = action {
            #[cfg(not(target_arch = "wasm32"))]
            self.queue_recovery_command(action, value)?;
            #[cfg(target_arch = "wasm32")]
            {
                let _ = (action, value);
                return Err(CmdError::Disabled("Open the desktop app to recover local files".into()));
            }
        }
        Ok(json!({
            "enabled": self.recovery_ready(),
            "busy": self.recovery_busy(),
            "documents": self.visible_copies().collect::<Vec<_>>(),
            "retainedBackupCount": self.recovery_retained_backup_count(),
            "error": self.recovery_error(),
        }))
    }
}

#[cfg(not(target_arch = "wasm32"))]
impl Session {
    pub(crate) fn request_recovery_refresh(&mut self) {
        let Some(worker) = self.recovery.as_mut() else { return };
        worker.request_refresh();
    }

    pub(crate) fn document_save_target(&self, allow_in_place: bool) -> crate::io::DocumentSaveTarget<'_> {
        match self.recovery.as_ref() {
            Some(worker) => crate::io::DocumentSaveTarget { allow_in_place, recovery_root: Some(worker.root()) },
            None => crate::io::DocumentSaveTarget::default(),
        }
    }

    /// Supply the profile folder and a callback to wake the host when work completes.
    pub fn enable_recovery(&mut self, root: std::path::PathBuf, wake: std::sync::Arc<dyn Fn() + Send + Sync>) -> Result<(), String> {
        let worker = Recovery::start(root, wake)?;
        self.recovery = Some(worker);
        Ok(())
    }

    fn with_recovery<T>(&mut self, work: impl FnOnce(&mut Session, &mut Recovery) -> T) -> Option<T> {
        let mut recovery = self.recovery.take()?;
        let result = work(self, &mut recovery);
        self.recovery = Some(recovery);
        Some(result)
    }

    fn receive_recovery(&mut self, recovery: &mut Recovery, wait: bool) {
        if let Some(event) = recovery.receive(wait) {
            self.apply_recovery_event(recovery, event);
        }
    }

    fn apply_recovery_event(&mut self, recovery: &mut Recovery, event: desktop::Event) {
        use desktop::Applied;
        match recovery.apply(event) {
            Applied::Nothing => {}
            Applied::RestoreRead(result) => recovery.complete_restore(result),
            outcome @ Applied::Failed { document, .. } => {
                if let Some(doc) = self.recovery_docs().find(|doc| doc.id == document) {
                    doc.slot.apply(&outcome);
                }
            }
            outcome @ Applied::Discarded(_) => {
                for doc in self.recovery_docs() {
                    doc.slot.apply(&outcome);
                }
            }
        }
    }

    fn install_recovered_document(&mut self, recovery: &mut Recovery) {
        use desktop::{BlankTarget, RestoreDelivery};
        let delivery = recovery.deliver_restore(|document, revision| {
            if document != self.document_id() && self.is_open(document) {
                // A parked blank receives its restored document when the user returns to it.
                BlankTarget::Parked
            } else if document == self.document_id() && revision == self.rev() && self.password.is_none() && self.is_untouched_blank() {
                BlankTarget::Current
            } else {
                BlankTarget::Changed
            }
        });
        let info = match delivery {
            RestoreDelivery::Unavailable | RestoreDelivery::AwaitingTab => return,
            RestoreDelivery::Rejected => {
                recovery.error = Some("Skaf stopped recovery because the document changed while the backup was loading.".into());
                return;
            }
            RestoreDelivery::ReplaceBlank(snapshot) => {
                self.set_document(snapshot.document);
                self.path = None;
                snapshot.info
            }
            RestoreDelivery::OpenCopy(snapshot) => {
                self.add_document(snapshot.document);
                snapshot.info
            }
        };
        self.dirty = true;
        self.recovery_slot.adopt(info.id, self.rev());
    }

    fn queue_recovery_command(&mut self, action: &str, value: &Value) -> Result<(), CmdError> {
        let disabled = || CmdError::Disabled("Use the desktop app for local recovery".into());
        let worker = self.recovery.as_ref().ok_or_else(disabled)?;
        if action == "restore" || action == "discard" {
            let id = value.as_str().ok_or_else(|| CmdError::Params(format!("{action} must be a recovery id")))?;
            if self.unavailable_copies(worker).any(|candidate| candidate == id) {
                return Err(CmdError::Failed("no such recovery copy".into()));
            }
            let request = if self.password.is_none() && self.is_untouched_blank() {
                desktop::Request::ReplaceBlank { document: self.document_id(), revision: self.rev() }
            } else {
                desktop::Request::OpenCopy
            };
            let recovery = self.recovery.as_mut().ok_or_else(disabled)?;
            let result = if action == "restore" { recovery.restore(id, request) } else { recovery.discard(id) };
            return result.map_err(CmdError::Failed);
        }
        if value.as_bool() != Some(true) {
            return Err(CmdError::Params(format!("{action} must be true")));
        }
        let recovery = self.recovery.as_mut().ok_or_else(disabled)?;
        if action == "reclaimBackups" { recovery.reclaim_retained_backups() } else { recovery.refresh() }.map_err(CmdError::Failed)
    }
}
