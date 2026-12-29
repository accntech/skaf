use super::*;
use anyhow::bail;
use skaf_pdf_engine::{a11y, ocr, pdfa};
use std::fmt::Write as _;

impl Editor {
    pub(super) fn choose_signing_identity(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<()> {
        let doc = self.doc().context("Open the PDF to sign first.")?;
        let (id, revision) = (doc.id, doc.edit_generation());
        let picked = file_picker::choose(
            window,
            cx,
            PathPromptOptions {
                files: true,
                directories: false,
                multiple: false,
                prompt: Some("Choose a digital identity".into()),
            },
            Some(FileTypes::SigningIdentities),
        );
        cx.spawn_in(window, async move |editor, cx| {
            let result = picked.await;
            let _ = cx.update(|window, cx| {
                editor.update(cx, |editor, cx| match result {
                    Ok(Some(paths)) => {
                        if let Some(identity) = paths.into_iter().next() {
                            editor.dispatch(
                                Command::Ask(Form::SignPdfCopy {
                                    identity,
                                    doc: id,
                                    revision,
                                }),
                                window,
                                cx,
                            );
                        }
                    }
                    Ok(None) => {}
                    Err(error) => editor.error(error, window, cx),
                })
            });
        })
        .detach();
        Ok(())
    }

    pub(crate) fn sign_pdf_copy(
        &self,
        identity: PathBuf,
        source: DocId,
        revision: u64,
        password: skaf_docs::Password,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<()> {
        let doc = self
            .doc()
            .filter(|doc| doc.id == source && doc.edit_generation() == revision)
            .context("The PDF changed. Choose Create Digitally Signed Copy again.")?;
        let page = self.page();
        let name = report_name(&doc.name, "signed", "pdf");
        let worker = self.workspace.primary.session.output_copy_job(source)?;
        self.prepare_export_copy(
            name,
            doc.path.as_deref().map(Path::new),
            move || {
                let (session, id) = worker()?;
                let bundle = zeroize::Zeroizing::new(input::read_limited(identity, 16 << 20)?);
                let signer = skaf_pdf_engine::sign::pkcs12::open(&bundle, password.as_str())?;
                let options = skaf_pdf_engine::SignOptions {
                    page,
                    ..Default::default()
                };
                let signed = session.sign(id, &signer, options)?;
                session.check_save(id, &signed)?;
                Ok((Arc::unwrap_or_clone(signed), 0))
            },
            window,
            cx,
        );
        Ok(())
    }

    pub(super) fn pdf_signature_report(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<()> {
        let doc = self.doc().context("Open a PDF first.")?;
        let name = report_name(&doc.name, "signature validation", "txt");
        let signatures = doc.signatures.clone();
        self.prepare_export_copy(
            name,
            doc.path.as_deref().map(Path::new),
            move || {
                let mut report = String::from("Skaf PDF signature validation\n\n");
                if signatures.is_empty() {
                    report.push_str("This PDF has no digital signature fields.\n");
                }
                for item in signatures.iter() {
                    writeln!(report, "{} · {}", item.field, item.summary())?;
                    if let Some(signer) = &item.signer {
                        writeln!(report, "  Signer · {signer}")?;
                    }
                    for detail in &item.details {
                        writeln!(report, "  {}", detail.message)?;
                    }
                }
                Ok((report.into_bytes(), 0))
            },
            window,
            cx,
        );
        Ok(())
    }

    pub(super) fn pdf_report(
        &self,
        level: Option<pdfa::Level>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<()> {
        let doc = self.doc().context("Open a PDF first.")?;
        let tag = if level.is_some() {
            "PDF-A check"
        } else {
            "accessibility check"
        };
        let name = report_name(&doc.name, tag, "txt");
        let worker = self.workspace.primary.session.output_copy_job(doc.id)?;
        self.prepare_export_copy(
            name,
            doc.path.as_deref().map(Path::new),
            move || {
                let (session, id) = worker()?;
                let doc = session
                    .get(id)
                    .context("The prepared PDF is unavailable.")?;
                let report = match level {
                    Some(level) => standards_report(doc, level)?,
                    None => accessibility_report(doc)?,
                };
                Ok((report.into_bytes(), 0))
            },
            window,
            cx,
        );
        Ok(())
    }

    pub(super) fn compare_pdf(&self, window: &mut Window, cx: &mut Context<Self>) -> Result<()> {
        let doc = self.doc().context("Open the newer PDF first.")?;
        doc.check_copying()?;
        let current = self.workspace.primary.session.output_copy_job(doc.id)?;
        let picked = file_picker::choose(
            window,
            cx,
            PathPromptOptions {
                files: true,
                directories: false,
                multiple: false,
                prompt: Some("Open the older PDF for comparison".into()),
            },
            Some(FileTypes::Pdfs),
        );
        cx.spawn_in(window, async move |editor, cx| {
            let result = async {
                let Some(path) = picked.await?.and_then(|files| files.into_iter().next()) else {
                    return Ok(None);
                };
                cx.background_spawn(async move {
                    let (mut session, newer) = current()?;
                    let bytes = Arc::new(input::read(&path)?);
                    let older = session.open(document::name(&path), None, bytes, None)?;
                    Ok::<_, anyhow::Error>(Some(session.compare_report(older, newer)?))
                })
                .await
            }
            .await;
            let _ = cx.update(|window, cx| {
                editor.update(cx, |editor, cx| {
                    let opened = result.and_then(|report| {
                        if let Some(bytes) = report {
                            let id = editor
                                .workspace
                                .primary
                                .session
                                .open_new("PDF comparison.pdf", bytes)?;
                            editor.switch(Some(id), cx);
                        }
                        Ok(())
                    });
                    if let Err(error) = opened {
                        editor.error(error, window, cx);
                    }
                })
            });
        })
        .detach();
        Ok(())
    }

    pub(super) fn recognize_page(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<()> {
        let doc = self.doc().context("Open a PDF first.")?;
        ensure!(
            doc.allows_modification(),
            "This PDF does not permit editing."
        );
        ensure!(
            self.recognizing.is_none(),
            "Text recognition is already running."
        );
        let id = doc.id;
        let page = self.page();
        let job = self
            .workspace
            .primary
            .session
            .ocr_job(id, &[page], ocr::OcrSettings::default())
            .context("The PDF page is unavailable.")?;
        let guard = job.guard.clone();
        let worker = cx.background_spawn(async move {
            let recognizers = ocr::recognizers(&job.settings).map_err(anyhow::Error::msg)?;
            let result = job.run(&recognizers, |_, _| true);
            Ok::<_, anyhow::Error>(result)
        });
        let job = cx.spawn_in(window, async move |editor, cx| {
            let result = worker.await;
            let _ = cx.update(|window, cx| {
                editor.update(cx, |editor, cx| {
                    editor.recognizing = None;
                    let outcome = result.and_then(|result| {
                        ensure!(
                            editor.pdf_active() == Some(id),
                            "Return to the original PDF and run text recognition again."
                        );
                        if let Some(reason) = result.iter().find_map(|page| page.skipped.as_deref())
                        {
                            editor.message(reason.to_owned(), cx);
                            return Ok(());
                        }
                        let added = editor
                            .workspace
                            .primary
                            .session
                            .apply_ocr_checked(id, &result, &guard)
                            .map_err(anyhow::Error::msg)?;
                        if added == 0 {
                            editor.message("No new words found.", cx);
                        } else {
                            editor.changed(editor.page(), cx);
                            editor.message(
                                format!(
                                    "Added {added} recognized words. Review them before saving."
                                ),
                                cx,
                            );
                        }
                        Ok(())
                    });
                    if let Err(error) = outcome {
                        editor.error(error, window, cx);
                    }
                    cx.notify();
                })
            });
        });
        self.recognizing = Some(job);
        self.message("Recognizing text on this page…", cx);
        Ok(())
    }

    pub(super) fn mark_selected_redaction(&mut self, cx: &mut Context<Self>) -> Result<()> {
        let doc = self.doc().context("Open a PDF first.")?;
        ensure!(
            doc.allows_modification() && !doc.is_signed(),
            "Choose an editable, unsigned PDF."
        );
        let (shape, _) = self.selection_markup(Tool::Highlight)?;
        let Shape::TextMarkup { quads, .. } = shape else {
            bail!("Select text to mark for redaction.")
        };
        self.annotate(
            Shape::Redact {
                quads,
                overlay: String::new(),
                look: Default::default(),
            },
            String::new(),
            None,
            cx,
        )?;
        self.message(
            "Marked text for redaction. Create a redacted copy to remove it.",
            cx,
        );
        Ok(())
    }

    pub(super) fn redaction_audit(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<()> {
        let doc = self.doc().context("Open a PDF first.")?;
        doc.check_copying()?;
        let name = report_name(&doc.name, "redaction audit", "txt");
        let worker = self.workspace.primary.session.output_copy_job(doc.id)?;
        self.prepare_export_copy(name, doc.path.as_deref().map(Path::new), move || {
            let (session, id) = worker()?;
            let doc = session.get(id).context("The prepared PDF is unavailable.")?;
            let findings = doc.audit_redactions().map_err(anyhow::Error::msg)?;
            let mut report = format!("Skaf PDF redaction audit\n{} finding(s)\n\nReview pending marks and text covered by rectangles.\n\n", findings.len());
            for item in findings {
                let [left, bottom, right, top] = item.rect;
                writeln!(report, "Page {} · {} · [{left:.1}, {bottom:.1}, {right:.1}, {top:.1}]", item.page + 1, item.kind.id())?;
            }
            Ok((report.into_bytes(), 0))
        }, window, cx);
        Ok(())
    }

    pub(super) fn redacted_copy(&self, window: &mut Window, cx: &mut Context<Self>) -> Result<()> {
        let doc = self.doc().context("Open a PDF first.")?;
        ensure!(doc.redaction_marks() > 0, "Mark text for redaction first.");
        ensure!(
            doc.allows_modification() && !doc.is_signed(),
            "Choose an editable, unsigned PDF."
        );
        ensure!(
            doc.info.attachments.is_empty(),
            "Remove the PDF attachments before making a redacted copy."
        );
        let name = report_name(&doc.name, "redacted", "pdf");
        let worker = self.workspace.primary.session.output_copy_job(doc.id)?;
        self.prepare_export_copy(name, doc.path.as_deref().map(Path::new), move || {
            let (mut session, id) = worker()?;
            session.apply(id, Edit::ApplyRedactions { pages: None })?;
            let doc = session.get(id).context("The redacted PDF is unavailable.")?;
            ensure!(doc.redaction_marks() == 0, "Some redaction marks could not be applied.");
            ensure!(doc.redaction_elsewhere().is_none_or(|report| !report.unsearched && report.total() == 0),
                "Skaf could not rule out copies of the marked text in comments, bookmarks, metadata, or attachment names.");
            let bytes = session.save_full_bytes(id)?;
                session.check_save(id, &bytes)?;
            drop(session);
            Ok((Arc::unwrap_or_clone(bytes), 0))
        }, window, cx);
        Ok(())
    }
}

fn standards_report(doc: &Document, level: pdfa::Level) -> Result<String> {
    let issues = doc
        .pdfa_verify_checked(level)
        .context("The PDF structure is unavailable for checking.")?;
    let mut text = format!(
        "Skaf {} check\n{} finding(s)\n\n",
        level.label(),
        issues.len()
    );
    for issue in issues {
        write!(text, "Clause {}", issue.clause)?;
        if let Some(page) = issue.page {
            write!(text, " · Page {}", page + 1)?;
        }
        writeln!(text, " · {}", issue.message)?;
    }
    Ok(text)
}

fn accessibility_report(doc: &Document) -> Result<String> {
    let report = doc
        .accessibility_check(&a11y::Options::default())
        .context("The PDF structure is unavailable for checking.")?;
    let mut text = String::from("Skaf PDF accessibility check\n\n");
    for row in report.results {
        writeln!(text, "{} · {}", row.rule.name(), row.status.label())?;
        for finding in row.findings {
            if let Some(page) = finding.page {
                write!(text, "  Page {} · ", page + 1)?;
            } else {
                text.push_str("  ");
            }
            writeln!(text, "{}", finding.message)?;
        }
    }
    Ok(text)
}

fn report_name(name: &str, suffix: &str, extension: &str) -> String {
    let stem = Path::new(name)
        .file_stem()
        .and_then(|name| name.to_str())
        .unwrap_or("Document");
    format!("{stem} {suffix}.{extension}")
}
