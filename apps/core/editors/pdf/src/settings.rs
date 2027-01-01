//! Local session history and optional recovery copies. A recovery copy never
//! becomes the document's save destination or clears its unsaved state.
use super::*;
use crate::preferences::Startup;
use desktop_shell::recovery::{Format, Pending};
use std::fs;
use tempfile::TempPath;

#[derive(Default)]
pub(crate) struct Recovery {
    schedule: RecoverySchedule,
    copies: HashMap<OpenDocument, PublishedCopy>,
}

#[derive(Default)]
enum RecoverySchedule {
    #[default]
    Disabled,
    Periodic {
        _timer: Task<()>,
    },
}

#[derive(Clone, Copy)]
struct CopyRequest {
    document: OpenDocument,
    revision: (u64, u64),
}

struct PublishedCopy {
    revision: (u64, u64),
    _file: TempPath,
}

enum Snapshot {
    Pdf(skaf_pdf_engine::RecoverySnapshot),
    Word(Box<skaf_docs::WordRecovery>),
}

impl Recovery {
    fn configured_folder() -> Option<PathBuf> {
        Some(Preferences::config_dir()?.join("skaf/recovery"))
    }

    pub fn folder() -> Result<PathBuf> {
        let path = Self::configured_folder().context("Missing settings directory")?;
        fs::create_dir_all(&path)?;
        Ok(path)
    }

    pub(super) fn remove(&mut self, id: OpenDocument) {
        self.copies.remove(&id);
    }

    fn write(snapshot: Snapshot, folder: PathBuf) -> Result<Pending> {
        match snapshot {
            Snapshot::Pdf(pdf) => Pending::write(&folder, Format::Pdf, &pdf.bytes),
            Snapshot::Word(word) => Pending::write(&folder, Format::Docx, &word.into_bytes()?),
        }
    }

    fn request(&self, document: OpenDocument, revision: (u64, u64)) -> Option<CopyRequest> {
        if self
            .copies
            .get(&document)
            .is_some_and(|copy| copy.revision == revision)
        {
            return None;
        }
        Some(CopyRequest { document, revision })
    }

    fn publish(
        &mut self,
        request: CopyRequest,
        copy: Result<Pending>,
        current: Option<(u64, u64)>,
    ) -> Result<()> {
        if current == Some(request.revision) {
            let file = copy?.publish()?;
            self.copies.insert(
                request.document,
                PublishedCopy {
                    revision: request.revision,
                    _file: file,
                },
            );
        }
        Ok(())
    }
}

impl Editor {
    fn recovery_revision(&self, id: OpenDocument) -> Option<(u64, u64)> {
        match id {
            OpenDocument::Pdf(id) => self
                .workspace
                .primary
                .session
                .get(id)
                .filter(|doc| doc.dirty)
                .map(|doc| (doc.edit_generation(), 0)),
            OpenDocument::Word(id) => self.workspace.secondary.get(id)?.recovery_revision(),
            OpenDocument::Office(_) => None,
        }
    }

    fn recovery_snapshot(&self, id: OpenDocument) -> Option<Snapshot> {
        match id {
            OpenDocument::Pdf(id) => self
                .workspace
                .primary
                .session
                .recovery_snapshot(id)
                .map(Snapshot::Pdf),
            OpenDocument::Word(id) => self
                .workspace
                .secondary
                .get(id)?
                .recovery_snapshot()
                .map(|snapshot| Snapshot::Word(Box::new(snapshot))),
            OpenDocument::Office(_) => None,
        }
    }

    pub(crate) fn remember_open_tabs(&mut self) {
        self.recovery = Recovery::default();
        self.flush_reading_history();
        if self.prefs.startup == Startup::Restore && self.prefs.remember_recent {
            self.prefs.open_tabs = self.restorable_tab_paths();
            if let Err(err) = self.prefs.persist() {
                eprintln!("Could not remember open tabs. {err}");
            }
        }
    }

    pub(crate) fn start_recovery(&mut self, cx: &mut Context<Self>) {
        let minutes = self.prefs.recovery_minutes;
        skaf_office_ui::configure_recovery(minutes, Recovery::configured_folder(), cx);
        if minutes == 0 {
            self.recovery = Recovery::default();
            return;
        }
        let timer = cx.spawn(async move |editor, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_secs(60 * u64::from(minutes)))
                    .await;
                let Ok(jobs) = editor.update(cx, |e, _| {
                    let ids = e.open_document_ids().collect::<Vec<_>>();
                    ids.into_iter()
                        .filter_map(|id| {
                            let Some(revision) = e.recovery_revision(id) else {
                                e.recovery.remove(id);
                                return None;
                            };
                            e.recovery.request(id, revision)
                        })
                        .collect::<Vec<_>>()
                }) else {
                    break;
                };
                for request in jobs {
                    let Ok(Some(snapshot)) = editor.update(cx, |e, _| {
                        (e.recovery_revision(request.document) == Some(request.revision))
                            .then(|| e.recovery_snapshot(request.document))
                            .flatten()
                    }) else {
                        continue;
                    };
                    let copy = cx
                        .background_executor()
                        .spawn(async move { Recovery::write(snapshot, Recovery::folder()?) })
                        .await;
                    let _ = editor.update(cx, |e, cx| {
                        let current = e.recovery_revision(request.document);
                        if let Err(error) = e.recovery.publish(request, copy, current) {
                            e.message(format!("Could not save a recovery copy. {error}"), cx);
                        }
                    });
                }
            }
        });
        self.recovery.schedule = RecoverySchedule::Periodic { _timer: timer };
    }
}

#[cfg(test)]
mod tests {
    use super::{OpenDocument, PublishedCopy, Recovery, Snapshot};

    #[test]
    fn recovery_copy_leaves_document_dirty_and_is_removed_on_close() {
        let mut session = crate::document::session();
        let pdf = session.create_blank(300., 400., 1).unwrap();
        let id = session.open_new("draft.pdf", pdf.clone()).unwrap();
        let folder = tempfile::tempdir().unwrap();
        let snapshot = session.recovery_snapshot(id).unwrap();
        let file = Recovery::write(Snapshot::Pdf(snapshot), folder.path().to_owned())
            .unwrap()
            .publish()
            .unwrap();
        let path = file.to_path_buf();
        assert_eq!(std::fs::read(&path).unwrap(), *pdf);
        assert!(session.get(id).unwrap().dirty);
        let mut recovery = Recovery::default();
        recovery.copies.insert(
            OpenDocument::Pdf(id),
            PublishedCopy {
                revision: (0, 0),
                _file: file,
            },
        );
        recovery.remove(OpenDocument::Pdf(id));
        assert!(!path.exists());
    }
}
