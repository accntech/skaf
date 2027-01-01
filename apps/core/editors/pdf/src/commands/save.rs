use super::*;
use skaf_docs::SaveReplacement;

enum SaveMode {
    Current,
    Selected(Option<SaveReplacement>),
}

struct SavePathRequest {
    id: DocId,
    generation: u64,
    close: Option<ClosePlan>,
}

impl SavePathRequest {
    fn quitting(&self) -> bool {
        matches!(self.close, Some(ClosePlan::Quit))
    }
}

struct SaveCandidate {
    request: SavePathRequest,
    path: PathBuf,
}

enum SaveDestination {
    Ready {
        candidate: SaveCandidate,
        mode: SaveMode,
    },
    NeedsConfirmation {
        candidate: SaveCandidate,
        replacement: SaveReplacement,
    },
}

#[derive(Debug)]
struct SavePickerWarning(&'static str);

impl std::fmt::Display for SavePickerWarning {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.0)
    }
}

impl std::error::Error for SavePickerWarning {}

impl Editor {
    pub fn export(
        &self,
        name: String,
        data: Arc<Vec<u8>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let tab = self.active_document();
        let dir = self
            .prefs
            .saving
            .folder(tab.and_then(|tab| tab.path(self)))
            .or_else(dirs::document_dir)
            .unwrap_or_default();
        self.export_in(name, data, dir, window, cx);
    }

    pub(super) fn export_in(
        &self,
        name: String,
        data: Arc<Vec<u8>>,
        directory: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let chosen = file_picker::save(window, cx, &directory, &name);
        cx.spawn_in(window, async move |this, cx| {
            let answer = chosen.await;
            let _ = cx.update(|window, cx| {
                this.update(cx, |this, cx| {
                    let res = answer.and_then(|path| {
                        if let Some(path) = path {
                            this.finish_export(path, &data, cx)?;
                        }
                        Ok(())
                    });
                    if let Err(error) = res {
                        this.report_pdf_save_picker_error(error, window, cx);
                    }
                })
            });
        })
        .detach();
    }

    pub(crate) fn finish_export(
        &mut self,
        path: PathBuf,
        data: &[u8],
        cx: &mut Context<Self>,
    ) -> Result<()> {
        ensure!(
            !self.output_targets_open_tab(&path, None),
            SavePickerWarning("Choose a different name from the open file.")
        );
        document::write_file(&path, data, true)?;
        self.report_saved_output(&path, true, cx);
        Ok(())
    }

    pub(crate) fn output_targets_open_tab(
        &self,
        path: &Path,
        except: Option<OpenDocument>,
    ) -> bool {
        let target = path.canonicalize().ok();
        self.open_document_ids()
            .filter(|tab| Some(*tab) != except)
            .filter_map(|tab| tab.path(self))
            .any(|open| {
                open == path
                    || target
                        .as_ref()
                        .is_some_and(|target| open.canonicalize().as_ref().ok() == Some(target))
            })
    }

    pub(crate) fn report_saved_output(
        &mut self,
        path: &Path,
        export: bool,
        cx: &mut Context<Self>,
    ) {
        if self.prefs.saving.record_folder(path.parent())
            && let Err(error) = self.prefs.persist()
        {
            eprintln!("Could not save the last output folder. {error}");
        }
        if export && self.prefs.saving.reveal_export {
            cx.reveal_path(path);
        }
        let verb = if export { "Exported" } else { "Saved" };
        self.message(format!("{verb} {}", document::name(path)), cx);
        self.notices.last_output = Some(path.to_owned());
        self.notices.set_action(Command::RevealOutput);
    }

    pub fn save_dialog(
        &mut self,
        as_new: bool,
        close: Option<ClosePlan>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<()> {
        let doc = self.doc().context("Open a PDF first.")?;
        let id = doc.id;
        let quitting = matches!(close, Some(ClosePlan::Quit));
        let prev = doc.path.as_deref().map(PathBuf::from);
        if !as_new && let Some(path) = prev.as_ref() {
            let result = self.finish_save(id, path, SaveMode::Current, close, window, cx);
            if result.is_err() && quitting {
                self.workspace.cancel_quit();
            }
            return result;
        }

        let request = SavePathRequest {
            id,
            generation: doc.edit_generation(),
            close,
        };
        let dir = self
            .prefs
            .saving
            .folder(prev.as_deref())
            .or_else(|| prev.as_deref().and_then(Path::parent).map(PathBuf::from))
            .or_else(dirs::document_dir)
            .unwrap_or_default();
        let name = match prev.as_deref() {
            Some(path) => {
                let stem = path.file_stem().unwrap_or_default().to_string_lossy();
                format!("{stem} copy.pdf")
            }
            None => doc.name.clone(),
        };
        let chosen = file_picker::save(window, cx, &dir, &name);
        cx.spawn_in(window, async move |this, cx| {
            let answer = chosen.await;
            let _ = cx.update(|window, cx| {
                this.update(cx, |this, cx| {
                    let quitting = request.quitting();
                    match answer {
                        Ok(Some(path)) => {
                            let result = this.save_destination(request, path);
                            match result {
                                Ok(destination) => this.continue_save(destination, window, cx),
                                Err(error) => this.fail_save_prompt(quitting, error, window, cx),
                            }
                        }
                        Ok(None) if quitting => this.workspace.cancel_quit(),
                        Ok(None) => {}
                        Err(error) => this.fail_save_prompt(quitting, error, window, cx),
                    }
                })
            });
        })
        .detach();
        Ok(())
    }

    fn save_destination(
        &self,
        request: SavePathRequest,
        mut path: PathBuf,
    ) -> Result<SaveDestination> {
        if path.extension().is_none() {
            path.set_extension("pdf");
        }
        ensure!(
            path.extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("pdf")),
            SavePickerWarning(
                "Use a .pdf filename. For images, choose File → Export → Pages as Images."
            )
        );
        let doc = self.pdf_at_save_generation(request.id, request.generation)?;
        let same_source = doc.path.as_deref().map(Path::new).is_some_and(|current| {
            current == path
                || current
                    .canonicalize()
                    .ok()
                    .zip(path.canonicalize().ok())
                    .is_some_and(|(current, target)| current == target)
        });
        let candidate = SaveCandidate { request, path };
        if same_source {
            return Ok(SaveDestination::Ready {
                candidate,
                mode: SaveMode::Current,
            });
        }

        self.workspace
            .primary
            .session
            .check_tab_save_destination(candidate.request.id, &candidate.path)?;
        Ok(match SaveReplacement::prepare(&candidate.path)? {
            Some(replacement) => SaveDestination::NeedsConfirmation {
                candidate,
                replacement,
            },
            None => SaveDestination::Ready {
                candidate,
                mode: SaveMode::Selected(None),
            },
        })
    }

    fn continue_save(
        &mut self,
        destination: SaveDestination,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match destination {
            SaveDestination::Ready { candidate, mode } => {
                self.commit_save_candidate(candidate, mode, window, cx)
            }
            SaveDestination::NeedsConfirmation {
                candidate,
                replacement,
            } => {
                let confirmed = file_picker::confirm_replace(window, cx, &candidate.path);
                cx.spawn_in(window, async move |this, cx| {
                    let replace = confirmed.await;
                    let _ = cx.update(|window, cx| {
                        this.update(cx, |this, cx| {
                            if replace {
                                this.commit_save_candidate(
                                    candidate,
                                    SaveMode::Selected(Some(replacement)),
                                    window,
                                    cx,
                                );
                            } else if candidate.request.quitting() {
                                this.workspace.cancel_quit();
                            }
                        })
                    });
                })
                .detach();
            }
        }
    }

    fn commit_save_candidate(
        &mut self,
        candidate: SaveCandidate,
        mode: SaveMode,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let SaveCandidate { request, path } = candidate;
        let quitting = request.quitting();
        let result = self
            .pdf_at_save_generation(request.id, request.generation)
            .map(|_| ())
            .and_then(|()| self.finish_save(request.id, &path, mode, request.close, window, cx));
        if let Err(error) = result {
            self.fail_save_prompt(quitting, error, window, cx);
        }
    }

    fn fail_save_prompt(
        &mut self,
        quitting: bool,
        error: anyhow::Error,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if quitting {
            self.workspace.cancel_quit();
        }
        self.report_pdf_save_picker_error(error, window, cx);
    }

    fn pdf_at_save_generation(&self, id: DocId, generation: u64) -> Result<&Document> {
        self.workspace
            .primary
            .session
            .get(id)
            .filter(|doc| doc.edit_generation() == generation)
            .ok_or_else(|| SavePickerWarning("This document changed. Save it again.").into())
    }

    fn report_pdf_save_picker_error(
        &mut self,
        error: anyhow::Error,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if error.is::<SavePickerWarning>()
            || matches!(
                error.downcast_ref::<skaf_pdf_engine::EditError>(),
                Some(skaf_pdf_engine::EditError::SaveDestinationOpen)
            )
        {
            self.notice_error(error, cx);
        } else {
            self.error(error, window, cx);
        }
    }

    fn finish_save(
        &mut self,
        id: DocId,
        path: &Path,
        mode: SaveMode,
        close: Option<ClosePlan>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<()> {
        let previous = self
            .workspace
            .primary
            .session
            .get(id)
            .context("The document was closed")?
            .edit_generation();
        let tab = OpenDocument::Pdf(id);
        let old_path = tab.path(self).map(PathBuf::from);
        ensure!(
            !self.output_targets_open_tab(path, Some(tab)),
            SavePickerWarning("Choose a different name from the open file.")
        );
        match mode {
            SaveMode::Current => document::save(&mut self.workspace.primary.session, id, path)?,
            SaveMode::Selected(replacement) => {
                document::save_selected(
                    &mut self.workspace.primary.session,
                    id,
                    path,
                    replacement,
                )?;
            }
        }
        self.recovery.remove(OpenDocument::Pdf(id));
        if self.pdf_active() == Some(id) {
            if let Some(doc) = self.workspace.primary.session.get(id) {
                self.markup.after_save(doc, previous);
            }
            self.preview.refresh_preserving_marks();
        }
        self.remember_saved_tab(tab, old_path, path);
        self.record_reading_position(cx);
        self.report_saved_output(path, false, cx);
        if let Some(plan) = close {
            self.close_after_confirmation(id, matches!(plan, ClosePlan::Quit), cx);
            self.continue_close(plan, window, cx);
        }
        Ok(())
    }
}
