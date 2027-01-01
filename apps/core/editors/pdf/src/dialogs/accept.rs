use super::*;

enum Unlocked {
    Pdf(Box<skaf_pdf_engine::PreparedDocument>),
    Word(Box<(skaf_docs::Storage, skaf_docs::doc::Document)>),
}

impl Editor {
    pub(super) fn run_command(&mut self, cmd: Command, w: &mut Window, cx: &mut Context<Self>) {
        if !self.menu_item_enabled(&cmd, cx) {
            return;
        }
        self.close_dialog(w, cx);
        w.focus(&self.focus, cx);
        self.dispatch(cmd, w, cx);
    }

    pub fn accept(&mut self, w: &mut Window, cx: &mut Context<Self>) -> Result<()> {
        let Some(d) = self.dialog.as_ref() else {
            return Ok(());
        };
        if let Form::ProtectWord(id) | Form::RemoveWordPassword(id) = d.form {
            return self.accept_word_password(
                id,
                matches!(d.form, Form::ProtectWord(_)),
                d.input.clone(),
                d.password_confirmation.clone(),
                w,
                cx,
            );
        }
        if let Form::Unlock(path) | Form::UnlockWord(path) = &d.form {
            if self.files.is_opening() {
                return Ok(());
            }
            let input = d.input.clone().context("Open the password dialog.")?;
            let password = skaf_docs::Password::new(&input.read(cx).value());
            ensure!(!password.is_empty(), "Enter the document password.");
            let pdf = matches!(d.form, Form::Unlock(_))
                .then(|| self.workspace.primary.session.open_context());
            self.unlock_document(path.clone(), input, password, pdf, w, cx);
            return Ok(());
        }
        if let Form::SignPdfCopy {
            identity,
            doc,
            revision,
        } = &d.form
        {
            let password = d
                .input
                .as_ref()
                .context("Open the digital identity password dialog.")?;
            let password = skaf_docs::Password::new(&password.read(cx).value());
            let (identity, doc, revision) = (identity.clone(), *doc, *revision);
            self.close_dialog(w, cx);
            return self.sign_pdf_copy(identity, doc, revision, password, w, cx);
        }
        let text = d
            .input
            .as_ref()
            .map(|i| i.read(cx).value().to_string())
            .unwrap_or_default();
        let form = d.form.clone();
        let mut number = || {
            form.parse_number(&text).inspect_err(|_| {
                if let Some(input) = &d.input {
                    input.focus_handle(cx).focus(w, cx);
                }
            })
        };
        let page = self.page();
        if d.input.is_some()
            && !form.requires_number()
            && !form.is_menu()
            && !matches!(
                form,
                Form::Field(_) | Form::CommentAuthor | Form::WordStyle(_)
            )
        {
            ensure!(!text.trim().is_empty(), "Enter a value to continue.");
        }
        match form {
            Form::ChartData => return self.accept_chart_worksheet(w, cx),
            Form::ExamChoices => return self.accept_exam_choices(w, cx),
            Form::WordStyle(id) => return self.accept_word_style(id.as_deref(), &text, w, cx),
            Form::Settings(_) => {
                self.save_settings(w, cx);
                return Ok(());
            }
            Form::Error(_) | Form::MissingRecent(_) => {}
            Form::RepairWord(repair) => {
                let (storage, doc) = repair.into_copy();
                self.close_dialog(w, cx);
                self.add_word(storage, doc, w, cx);
                self.open_next(w, cx);
                return Ok(());
            }
            Form::QrCode => {
                let qr = d.qr.preview().context("Enter a shorter text or URL.")?;
                self.export("QR code.png".into(), qr.png()?, w, cx);
            }
            Form::WordQrCode { editing } => {
                let field = d.word_qr.clone().context("Open the QR code editor.")?;
                return self.accept_word_qr(&field, editing, d.qr.preview().is_some(), w, cx);
            }
            Form::Watermark | Form::NumberPages => {
                if form.requires_number() {
                    number()?;
                }
                let (_, edit) = self.stamp_edit(d, cx)?;
                self.edit(edit, cx)?;
            }
            Form::Print => return self.submit_print(w, cx),
            Form::New(settings) => {
                let count = number()?;
                let (width, height) = settings.points();
                let bytes = self
                    .workspace
                    .primary
                    .session
                    .create_blank(width, height, count)?;
                let id = self
                    .workspace
                    .primary
                    .session
                    .open_new("Untitled.pdf", bytes)?;
                self.switch(Some(id), cx);
            }
            Form::Close(plan) => {
                self.close_dialog(w, cx);
                if self.word().is_some() {
                    self.save_word(
                        false,
                        false,
                        Some(crate::docs_host::docs_close_plan(plan)),
                        w,
                        cx,
                    )?;
                } else if let Some(id) = self.active_office() {
                    self.save_office(id, Some(plan), w, cx);
                } else {
                    self.save_dialog(false, Some(plan), w, cx)?;
                }
                return Ok(());
            }
            Form::SaveOverlap { command, ticket } => {
                return self.save_with_content_overlap(*command, ticket, w, cx);
            }
            Form::Bookmark => {
                let index = self.doc().context("No document")?.info.outline.len();
                self.edit(
                    Edit::AddBookmark {
                        parent: vec![],
                        index,
                        title: text,
                        page,
                        left: None,
                        top: None,
                    },
                    cx,
                )?;
                self.bookmarks = true;
                self.left = true;
                self.close_grid();
                if w.viewport_size().width < px(945.) {
                    self.panel = None;
                }
            }
            Form::CommentAuthor => {
                self.prefs.set_comment_author(&text)?;
                self.workspace
                    .secondary
                    .set_annotation_author(self.prefs.annotation_author());
            }
            Form::EditNote(page, index, _) => {
                self.edit(Edit::SetAnnotationContents { page, index, text }, cx)?
            }
            Form::Reply(page, index) => self.edit(
                Edit::ReplyToAnnotation {
                    page,
                    index,
                    text,
                    author: self.prefs.annotation_author().into(),
                },
                cx,
            )?,
            Form::Studio(property) => self.studio_set_property(property, text.trim(), cx)?,
            Form::Field(i) => {
                let options = d.field_options.clone();
                self.apply_field(i, options.as_ref(), text, cx)?;
            }
            Form::DuplicateFields(pages, at) => self.copy_form_pages(pages, at, true, cx)?,
            Form::Output(f) => {
                self.accept_output(f, w, cx)?;
                return Ok(());
            }
            Form::Compressed(data, _) => self.export("compressed.pdf".into(), data, w, cx),
            Form::Protect => {
                let confirmation = d
                    .password_confirmation
                    .as_ref()
                    .context("Confirm the opening password.")?;
                if text != confirmation.read(cx).value().as_str() {
                    confirmation.focus_handle(cx).focus(w, cx);
                    anyhow::bail!("The passwords don't match.");
                }
                let changing = self
                    .doc()
                    .is_some_and(|doc| doc.security_summary().is_some());
                self.edit(
                    Edit::Protect(Protection {
                        open_password: Some(text),
                        ..Default::default()
                    }),
                    cx,
                )?;
                self.message(
                    if changing {
                        "Password changed. Save the document to apply it."
                    } else {
                        "Password set. Save the document to apply it."
                    },
                    cx,
                );
            }
            Form::RemovePdfPassword => {
                self.edit(Edit::RemoveProtection, cx)?;
                self.message(
                    "Password removed. Save the document to apply the change.",
                    cx,
                );
            }
            Form::Unlock(_)
            | Form::UnlockWord(_)
            | Form::SignPdfCopy { .. }
            | Form::ProtectWord(_)
            | Form::RemoveWordPassword(_) => {
                return Ok(());
            }
            Form::Documents => {
                if let Some(entry) = d.documents.get(d.selected) {
                    self.run_command(entry.command.clone(), w, cx);
                }
                return Ok(());
            }
            Form::NewFile | Form::Commands | Form::More | Form::CompactTools => {
                let cmd = self
                    .editor_menu_items(&form, &text, cx)
                    .into_iter()
                    .nth(d.selected)
                    .context("No matching command.")?
                    .2;
                self.run_command(cmd, w, cx);
                return Ok(());
            }
        }
        self.dispatch(Command::Dismiss, w, cx);
        Ok(())
    }

    fn unlock_document(
        &mut self,
        path: PathBuf,
        field: Entity<InputState>,
        password: skaf_docs::Password,
        pdf: Option<skaf_pdf_engine::OpenContext>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let source = path.clone();
        self.files.phase = OpenPhase::Unlocking {
            path,
            field: field.clone(),
        };
        if let Some(dialog) = self.dialog.as_mut() {
            dialog.error = None;
        }
        field.update(cx, |input, cx| input.set_value("", w, cx));
        let job = cx.background_spawn(async move {
            let bytes = input::read(&source)?;
            if let Some(pdf) = pdf {
                let prepared = pdf.prepare_open(
                    document::name(&source),
                    Some(source.to_string_lossy().into_owned()),
                    Arc::new(bytes),
                    Some(password.as_str()),
                )?;
                Ok::<_, anyhow::Error>(Unlocked::Pdf(Box::new(prepared)))
            } else {
                let word = skaf_docs::Storage::open_encrypted(&source, bytes, password)?;
                Ok(Unlocked::Word(Box::new(word)))
            }
        });
        cx.spawn_in(w, async move |this, cx| {
            let result = job.await;
            let _ = cx.update(|w, cx| {
                this.update(cx, |this, cx| {
                    let Some((path, field)) = this.files.finish_unlocking() else {
                        return;
                    };
                    let current = this
                        .dialog
                        .as_mut()
                        .filter(|dialog| dialog.input.as_ref() == Some(&field));
                    if let Some(dialog) = current {
                        match result {
                            Ok(Unlocked::Word(word)) => {
                                let (storage, doc) = *word;
                                this.close_dialog(w, cx);
                                this.add_word(storage, doc, w, cx);
                                this.prefs.remember(&path);
                            }
                            Ok(Unlocked::Pdf(prepared)) => {
                                this.close_dialog(w, cx);
                                let id = this.workspace.primary.session.commit_open(*prepared);
                                this.restore_tab_pin(OpenDocument::Pdf(id));
                                this.switch(Some(id), cx);
                                this.prefs.remember(&path);
                            }
                            Err(error) => dialog.error = Some(error.to_string()),
                        }
                    }
                    this.open_next(w, cx);
                    cx.notify();
                })
            });
        })
        .detach();
    }
}
