use super::*;

impl Editor {
    pub(super) fn run_command(&mut self, cmd: Command, w: &mut Window, cx: &mut Context<Self>) {
        self.close_dialog(w, cx);
        w.focus(&self.focus, cx);
        self.dispatch(cmd, w, cx);
    }

    pub fn accept(&mut self, w: &mut Window, cx: &mut Context<Self>) -> Result<()> {
        let Some(d) = self.dialog.as_ref() else {
            return Ok(());
        };
        if let Form::ProtectWord(id) | Form::RemoveWordPassword(id) = d.form {
            ensure!(
                self.words.active == Some(id),
                "Switch back to this document to manage its password."
            );
            let password = if matches!(d.form, Form::ProtectWord(_)) {
                let input = d.input.as_ref().context("Enter the opening password.")?;
                let confirmation = d
                    .password_confirmation
                    .as_ref()
                    .context("Confirm the opening password.")?;
                let password = skaf_docs::Password::new(&input.read(cx).value());
                ensure!(!password.is_empty(), "Enter an opening password.");
                if password.as_str() != confirmation.read(cx).value().as_str() {
                    confirmation.focus_handle(cx).focus(w, cx);
                    anyhow::bail!("The passwords don't match.");
                }
                Some(password)
            } else {
                None
            };
            let tab = self
                .words
                .tabs
                .get_mut(&id)
                .context("The document was closed.")?;
            tab.check_can_manage_password()?;
            let message = if let Some(password) = password {
                let changing = tab.storage.is_encrypted();
                tab.storage.set_open_password(password)?;
                if changing {
                    "Password changed. Save the document to apply it."
                } else {
                    "Password set. Save the document to apply it."
                }
            } else {
                tab.storage.remove_open_password()?;
                "Password removed. Save the document to apply the change."
            };
            tab.session.note_password_change();
            self.close_dialog(w, cx);
            self.message(message, cx);
            return Ok(());
        }
        if let Form::UnlockWord(path) = &d.form {
            if self.opening {
                return Ok(());
            }
            let input = d.input.clone().context("Open the Word password dialog.")?;
            let password = skaf_docs::Password::new(&input.read(cx).value());
            ensure!(!password.is_empty(), "Enter the document password.");
            self.unlock_word(path.clone(), input, password, w, cx);
            return Ok(());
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
                let qr = d.qr.as_ref().context("Enter a shorter text or URL.")?;
                self.export("QR code.png".into(), qr.png()?, w, cx);
            }
            Form::WordQrCode { editing } => {
                let field = d.word_qr.as_ref().context("Open the QR code editor.")?;
                let command = if editing {
                    "qrCode.edit"
                } else {
                    "insert.qrCode"
                };
                ensure!(
                    self.words.active == Some(field.tab)
                        && self
                            .word()
                            .is_some_and(|tab| tab.session.rev() == field.revision
                                && tab.session.sel == field.selection
                                && tab.command_enabled(command)),
                    "The document or selection changed. Reopen the QR code editor to continue."
                );
                ensure!(
                    d.qr.is_some(),
                    "Enter text or a URL that fits in a QR code."
                );
                let text = field.input.read(cx).value();
                self.close_dialog(w, cx);
                self.run_word(command, serde_json::json!({"text": text.as_str()}), w, cx);
                return Ok(());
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
                let bytes = self.session.create_blank(width, height, count)?;
                let id = self.session.open_new("Untitled.pdf", bytes)?;
                self.switch(Some(id), cx);
            }
            Form::Close(plan) => {
                self.close_dialog(w, cx);
                if self.word().is_some() {
                    self.save_word(false, false, Some(plan), w, cx)?;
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
                self.grid = false;
                if w.viewport_size().width < px(945.) {
                    self.panel = None;
                }
            }
            Form::CommentAuthor => {
                self.prefs.set_comment_author(&text)?;
                let author = self.prefs.annotation_author().to_owned();
                for tab in self.words.tabs.values_mut() {
                    tab.session.author.clone_from(&author);
                }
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
            Form::Unlock(path) => {
                let id = self.session.open(
                    document::name(&path),
                    Some(path.to_string_lossy().into_owned()),
                    Arc::new(input::read(&path)?),
                    Some(&text),
                )?;
                self.restore_tab_pin(OpenDocument::Pdf(id));
                self.switch(Some(id), cx);
                self.prefs.remember(&path);
            }
            Form::UnlockWord(_) | Form::ProtectWord(_) | Form::RemoveWordPassword(_) => {
                return Ok(());
            }
            Form::Documents => {
                if let Some(entry) = d.documents.get(d.selected) {
                    self.run_command(entry.command.clone(), w, cx);
                }
                return Ok(());
            }
            Form::NewFile | Form::Commands | Form::More | Form::CompactTools => {
                let cmd = menu_items(&form, self.active.is_some(), self.word().is_some(), &text)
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

    fn unlock_word(
        &mut self,
        path: PathBuf,
        field: Entity<InputState>,
        password: skaf_docs::Password,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.opening = true;
        if let Some(dialog) = self.dialog.as_mut() {
            dialog.error = None;
        }
        field.update(cx, |input, cx| input.set_value("", w, cx));
        let source = path.clone();
        let job = cx.background_spawn(async move {
            skaf_docs::Storage::open_encrypted_docx(&source, input::read(&source)?, password)
        });
        cx.spawn_in(w, async move |this, cx| {
            let result = job.await;
            let _ = cx.update(|w, cx| {
                this.update(cx, |this, cx| {
                    this.opening = false;
                    let current = this
                        .dialog
                        .as_mut()
                        .filter(|dialog| dialog.input.as_ref() == Some(&field));
                    if let Some(dialog) = current {
                        match result {
                            Ok((storage, doc)) => {
                                this.close_dialog(w, cx);
                                this.add_word(storage, doc, w, cx);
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
