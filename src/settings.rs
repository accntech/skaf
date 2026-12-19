//! Local session history and optional recovery copies. A recovery copy never
//! becomes the document's save destination or clears its unsaved state.
use super::*;
use crate::preferences::Startup;
use std::{fs, io::Write};
use tempfile::TempPath;

#[derive(Default)]
pub(crate) struct Recovery {
    timer: Option<Task<()>>,
    copies: HashMap<DocId, (u64, TempPath)>,
}

impl Recovery {
    pub fn folder() -> Result<PathBuf> {
        let path = Preferences::config_dir()
            .context("Missing settings directory")?
            .join("baya-pdf/recovery");
        fs::create_dir_all(&path)?;
        Ok(path)
    }

    pub fn remove(&mut self, id: DocId) {
        self.copies.remove(&id);
    }

    fn write(snapshot: baya_pdf_engine::RecoverySnapshot, folder: PathBuf) -> Result<TempPath> {
        let mut file = tempfile::Builder::new()
            .prefix("Recovered-")
            .suffix(".pdf")
            .tempfile_in(folder)?;
        file.write_all(&snapshot.bytes)?;
        file.as_file().sync_all()?;
        Ok(file.into_temp_path())
    }
}

impl Editor {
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
        if minutes == 0 {
            self.recovery = Recovery::default();
            return;
        }
        self.recovery.timer = Some(cx.spawn(async move |editor, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_secs(60 * u64::from(minutes)))
                    .await;
                let Ok(jobs) = editor.update(cx, |e, _| {
                    let mut jobs = Vec::new();
                    for (id, generation, dirty) in e.session.autosave_docs() {
                        if !dirty {
                            e.recovery.remove(id);
                        } else if !e
                            .recovery
                            .copies
                            .get(&id)
                            .is_some_and(|(saved, _)| *saved == generation)
                        {
                            jobs.push((id, generation));
                        }
                    }
                    jobs
                }) else {
                    break;
                };
                for (id, generation) in jobs {
                    let Ok(Some(snapshot)) =
                        editor.update(cx, |e, _| e.session.recovery_snapshot(id))
                    else {
                        continue;
                    };
                    let Ok(folder) = Recovery::folder() else {
                        let _ = editor.update(cx, |e, cx| {
                            e.message("Cannot open the recovery folder.", cx)
                        });
                        break;
                    };
                    let copy = cx
                        .background_executor()
                        .spawn(async move { Recovery::write(snapshot, folder) })
                        .await;
                    let _ = editor.update(cx, |e, cx| {
                        if e.session
                            .get(id)
                            .is_some_and(|doc| doc.dirty && doc.edit_generation() == generation)
                        {
                            match copy {
                                Ok(path) => {
                                    e.recovery.copies.insert(id, (generation, path));
                                }
                                Err(error) => e.message(
                                    format!("Could not save a recovery copy. {error}"),
                                    cx,
                                ),
                            }
                        }
                    });
                }
            }
        }));
    }
}

#[cfg(test)]
mod tests {
    use super::Recovery;

    #[test]
    fn recovery_copy_leaves_document_dirty_and_is_removed_on_close() {
        let mut session = crate::document::session();
        let pdf = session.create_blank(300., 400., 1).unwrap();
        let id = session.open_new("draft.pdf", pdf.clone()).unwrap();
        let folder = tempfile::tempdir().unwrap();
        let snapshot = session.recovery_snapshot(id).unwrap();
        let file = Recovery::write(snapshot, folder.path().to_owned()).unwrap();
        let path = file.to_path_buf();
        assert_eq!(std::fs::read(&path).unwrap(), *pdf);
        assert!(session.get(id).unwrap().dirty);
        let mut recovery = Recovery::default();
        recovery.copies.insert(id, (0, file));
        recovery.remove(id);
        assert!(!path.exists());
    }
}
