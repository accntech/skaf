use super::*;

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
        let dir = dirs::document_dir().unwrap_or_default();
        let rx = cx.prompt_for_new_path(&dir, Some(&name));
        cx.spawn_in(window, async move |this, cx| {
            let Ok(answer) = rx.await else { return };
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
        let target = path.canonicalize().unwrap_or_else(|_| path.clone());
        for open_path in self
            .session
            .docs()
            .iter()
            .filter_map(|d| d.path.as_deref())
            .map(Path::new)
        {
            ensure!(
                open_path != path && open_path.canonicalize().as_ref().ok() != Some(&target),
                SavePickerWarning("Choose a different name from the open file.")
            );
        }
        document::write_file(&path, data, true)?;
        if self.prefs.saving.record_folder(path.parent())
            && let Err(error) = self.prefs.persist()
        {
            eprintln!("Could not save the last output folder. {error}");
        }
        if self.prefs.saving.reveal_export {
            cx.reveal_path(&path);
        }
        self.message(format!("Exported {}", document::name(&path)), cx);
        self.last_output = Some(path);
        self.notice_action = Some(Command::RevealOutput);
        Ok(())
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
            if let Err(error) = self.finish_save(id, path, close, window, cx) {
                if quitting {
                    self.quit_tabs = None;
                }
                return Err(error);
            }
        } else {
            let dir = self
                .prefs
                .saving
                .folder(prev.as_deref())
                .or_else(|| prev.as_deref().and_then(Path::parent).map(PathBuf::from))
                .or_else(dirs::document_dir)
                .unwrap_or_default();
            let rx = cx.prompt_for_new_path(&dir, Some(&doc.name));
            cx.spawn_in(window, async move |this, cx| {
                let Ok(answer) = rx.await else { return };
                let _ = cx.update(|window, cx| {
                    this.update(cx, |this, cx| {
                        let result = answer.and_then(|path| {
                            let Some(mut path) = path else {
                                if quitting {
                                    this.quit_tabs = None;
                                }
                                return Ok(());
                            };
                            if path.extension().is_none() {
                                path.set_extension("pdf");
                                ensure!(
                                    !path.exists(),
                                    "That file exists. Include .pdf in the name to confirm replacement."
                                );
                            }
                            ensure!(
                                path.extension().is_some_and(|ext| ext.eq_ignore_ascii_case("pdf")),
                                SavePickerWarning("Use a .pdf filename. To save images, choose an image format in Save As.")
                            );
                            this.finish_save(id, &path, close, window, cx)
                        });
                        if let Err(error) = result {
                            if quitting {
                                this.quit_tabs = None;
                            }
                            this.report_pdf_save_picker_error(error, window, cx);
                        }
                    })
                });
            })
            .detach();
        }
        Ok(())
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
        close: Option<ClosePlan>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<()> {
        let previous = self
            .session
            .get(id)
            .context("The document was closed")?
            .edit_generation();
        let tab = OpenDocument::Pdf(id);
        let old_path = tab.path(self).map(PathBuf::from);
        document::save(&mut self.session, id, path)?;
        self.recovery.remove(id);
        if self.active == Some(id) {
            if let Some(doc) = self.session.get(id) {
                self.markup.after_save(doc, previous);
            }
            self.preview.refresh_preserving_marks();
        }
        if self.prefs.saving.record_folder(path.parent())
            && let Err(error) = self.prefs.persist()
        {
            eprintln!("Could not save the last output folder. {error}");
        }
        self.remember_saved_tab(tab, old_path, path);
        self.record_reading_position(cx);
        self.last_output = Some(path.to_path_buf());
        self.message(format!("Saved {}", document::name(path)), cx);
        self.notice_action = Some(Command::RevealOutput);
        if let Some(plan) = close {
            self.close_after_confirmation(id, matches!(plan, ClosePlan::Quit), cx);
            self.continue_close(plan, window, cx);
        }
        Ok(())
    }
}
