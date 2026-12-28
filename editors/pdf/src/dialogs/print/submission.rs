use super::*;

impl Editor {
    pub(in crate::dialogs) fn submit_print(
        &mut self,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<()> {
        if let Err(err) = self.try_submit_print(w, cx)
            && let Some(setup) = self.print_setup()
        {
            setup.submission_error = Some(format!("{err:#}"));
            cx.notify();
        }
        Ok(())
    }

    fn try_submit_print(&mut self, w: &mut Window, cx: &mut Context<Self>) -> Result<()> {
        let dialog = self.dialog.as_ref().context("Print dialog closed.")?;
        let setup = dialog.print.as_deref().context("Print dialog closed.")?;
        if !setup.action(cx).1 {
            return Ok(());
        }
        let scope = dialog.scope.clone();
        let job = setup.prepared.clone().context("Wait for the preview.")?;
        let (doc_name, plan, docs_markup) = match setup.source {
            Source::Pdf(..) => {
                let doc = self.doc().context("The source PDF was closed.")?;
                (doc.name.clone(), setup.plan_pdf(doc, cx)?, None)
            }
            Source::Docs(id, rev) | Source::Autofill(id, rev) => {
                ensure!(
                    self.words.active == Some(id),
                    "The source document was closed."
                );
                let tab = self
                    .words
                    .tabs
                    .get(&id)
                    .context("The source document was closed.")?;
                ensure!(
                    tab.session.rev() == rev,
                    "Reopen Print to refresh the document."
                );
                let docs = setup.docs.as_ref().context("Document unavailable.")?;
                let markup = (docs.has_markup && matches!(setup.source, Source::Docs(..)))
                    .then_some((id, docs.markup));
                (tab.name.clone(), setup.plan_docs(&docs.pages, cx)?, markup)
            }
        };
        let collate = setup.collate();
        if let Some(printer) = setup.printer().cloned() {
            let copies = setup.copies(cx)?;
            let duplex = setup.duplex();
            let defaults = setup.printer_preset(
                plan.settings.layout,
                self.prefs.printing.get(&printer.name),
                copies,
                cx,
            );
            let driver_options = defaults.driver.clone();
            if let Some((id, markup)) = docs_markup
                && let Some(tab) = self.words.tabs.get_mut(&id)
            {
                tab.session.prefs.print_markup = markup;
            }
            // A later spooler result must never overwrite a newer Print click.
            self.prefs.last_printer = Some(printer.name.clone());
            self.prefs.printing.insert(printer.name.clone(), defaults);
            let save_error = self.prefs.persist().err();
            self.mark_print_submitting(cx);
            #[cfg(test)]
            let gate = self
                .print_setup()
                .and_then(|setup| setup.submission_gate.take());
            let work = cx.background_spawn(async move {
                job.print(&printer, copies, collate, Some(duplex), driver_options)
                    .map(|_| printer.name)
                    .context("Couldn’t send the print job. Check the printer and try again.")
            });
            cx.spawn_in(w, async move |editor, cx| {
                let result = work.await;
                #[cfg(test)]
                if let Some(gate) = &gate
                    && (gate.ready.send(()).await.is_err() || gate.release.recv().await.is_err())
                {
                    return;
                }
                let _ = cx.update(|w, cx| {
                    editor.update(cx, |editor, cx| match result {
                        Ok(name) => {
                            let message = match save_error {
                                Some(err) => {
                                    format!("Sent to {name}. Couldn’t save settings. {err}")
                                }
                                None => format!("Sent to {name}"),
                            };
                            editor.message(message, cx);
                            editor.finish_print_submission(&scope, Ok(true), w, cx);
                        }
                        Err(err) => editor.finish_print_submission(&scope, Err(err), w, cx),
                    })
                });
                #[cfg(test)]
                if let Some(gate) = gate {
                    let _ = gate.finished.send(()).await;
                }
            })
            .detach();
        } else {
            if let Some((id, markup)) = docs_markup
                && let Some(tab) = self.words.tabs.get_mut(&id)
            {
                tab.session.prefs.print_markup = markup;
            }
            let stem = doc_name
                .rsplit_once('.')
                .map_or(doc_name.as_str(), |(stem, _)| stem);
            let data = job.pdf()?;
            let name = format!("{stem} - Print.pdf");
            let dir = dirs::document_dir().unwrap_or_default();
            let rx = cx.prompt_for_new_path(&dir, Some(&name));
            self.mark_print_submitting(cx);
            cx.spawn_in(w, async move |editor, cx| {
                let answer = rx.await;
                let _ = cx.update(|w, cx| {
                    editor.update(cx, |editor, cx| {
                        if !editor.print_submission_is_current(&scope) {
                            return;
                        }
                        let result = answer
                            .context("Couldn’t open the save dialog. Try again.")
                            .flatten()
                            .and_then(|path| {
                                if let Some(path) = path {
                                    editor
                                        .finish_export(path, &data, cx)
                                        .context("Couldn’t save the print PDF. Choose a writable location and try again.")?;
                                    Ok(true)
                                } else {
                                    Ok(false)
                                }
                            });
                        editor.finish_print_submission(&scope, result, w, cx);
                    })
                });
            })
            .detach();
        }
        Ok(())
    }

    fn mark_print_submitting(&mut self, cx: &mut Context<Self>) {
        if let Some(setup) = self.print_setup() {
            setup.submitting = true;
            setup.submission_error = None;
        }
        cx.notify();
    }

    fn print_submission_is_current(&self, scope: &FocusHandle) -> bool {
        self.dialog.as_ref().is_some_and(|dialog| {
            dialog.scope == *scope && dialog.print.as_ref().is_some_and(|setup| setup.submitting)
        })
    }

    fn finish_print_submission(
        &mut self,
        scope: &FocusHandle,
        result: Result<bool>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.print_submission_is_current(scope) {
            return;
        }
        if let Some(setup) = self.print_setup() {
            setup.submitting = false;
            setup.submission_error = result.as_ref().err().map(|err| format!("{err:#}"));
        }
        if matches!(result, Ok(true)) {
            self.close_dialog(w, cx);
            self.open_next(w, cx);
        }
        cx.notify();
    }
}
