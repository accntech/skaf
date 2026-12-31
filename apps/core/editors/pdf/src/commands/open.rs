use super::*;

enum Opened {
    Pdf(Box<skaf_pdf_engine::PreparedDocument>),
    Word(skaf_docs::WordOpen),
    Office(Box<skaf_office_ui::PreparedOffice>),
}

impl Editor {
    pub(crate) fn refresh_recents(&mut self, cx: &mut Context<Self>) {
        // A disconnected volume can block metadata lookups. Keep them out of render
        // and replace the previous check so it cannot overwrite a newer result.
        let paths = self.prefs.recent.clone();
        if paths.is_empty() {
            return;
        }
        let check = cx.background_spawn(async move {
            paths
                .into_iter()
                .filter(|p| p.metadata().is_err_and(|e| is_missing(&e)))
                .collect::<BTreeSet<_>>()
        });
        self.files.recent_check = Some(cx.spawn(async move |this, cx| {
            let mut missing = check.await;
            let _ = this.update(cx, |this, cx| {
                missing.retain(|p| this.prefs.recent.contains(p));
                if this.files.missing_recents != missing {
                    this.files.missing_recents = missing;
                    cx.notify();
                }
            });
        }));
    }

    pub(super) fn remove_recent_path(&mut self, path: &Path) -> Result<()> {
        let mut updated = self.prefs.clone();
        updated.recent.retain(|p| p != path);
        updated.prune_history();
        updated.persist()?;
        self.prefs = updated;
        self.files.missing_recents.remove(path);

        Ok(())
    }
}

impl Editor {
    pub fn enqueue(&mut self, paths: Vec<PathBuf>, window: &mut Window, cx: &mut Context<Self>) {
        if !self.finish_comment(window, cx) || !self.finish_inline_field(window, cx) {
            return;
        }
        self.files.queued.extend(paths);
        self.open_next(window, cx);
    }

    pub(crate) fn open_paths(
        &mut self,
        paths: Vec<PathBuf>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.dialog.is_some() || self.organizer.busy() {
            self.enqueue(paths, window, cx);
        } else {
            self.dispatch(Command::OpenPaths(paths), window, cx);
        }
    }

    pub(crate) fn open_next(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.files.opening
            || self.dialog.is_some()
            || self.comment.is_some()
            || self.inline_field.is_some()
            || (self.content.is_editing()
                && !self.clean_text_format(cx)
                && !self.clean_picture_selection())
        {
            return;
        }
        while !self.files.queued.is_empty() {
            let requested = self.files.queued.remove(0);
            let path = requested
                .canonicalize()
                .unwrap_or_else(|_| requested.clone());
            if let Some(doc) = self
                .workspace
                .primary
                .session
                .docs()
                .iter()
                .find(|d| d.path.as_deref() == path.to_str() && d.path.is_some())
            {
                self.switch(Some(doc.id), cx);
                continue;
            }
            if let Some(id) = self.workspace.secondary.find_by_path(&path) {
                self.switch_word(id, cx);
                continue;
            }
            if let Some(id) = self.office_for_path(&path) {
                self.switch_office(id, cx);
                continue;
            }
            self.files.opening = true;
            let context = self.workspace.primary.session.open_context();
            let source = path.clone();
            let job = cx.background_spawn(async move {
                if skaf_office_ui::supports(&source) {
                    std::fs::metadata(&source).map_err(FileOpenError::Read)?;
                    return skaf_office_ui::PreparedOffice::open(source)
                        .map(|office| Opened::Office(Box::new(office)))
                        .map_err(FileOpenError::Office);
                }
                let raw = input::read(&source).map_err(FileOpenError::Read)?;
                if !raw.starts_with(b"%PDF")
                    && source
                        .extension()
                        .and_then(|x| x.to_str())
                        .is_some_and(|ext| {
                            skaf_docs::EXTENSIONS
                                .iter()
                                .any(|x| ext.eq_ignore_ascii_case(x))
                        })
                {
                    return skaf_docs::Storage::open_for_editor(&source, raw)
                        .map(Opened::Word)
                        .map_err(FileOpenError::Word);
                }
                let raw = Arc::new(raw);
                let name = document::name(&source);
                let pdf = source
                    .extension()
                    .is_some_and(|e| e.eq_ignore_ascii_case("pdf"))
                    || raw.starts_with(b"%PDF");
                let file = if pdf {
                    Some(source.to_string_lossy().into_owned())
                } else {
                    None
                };
                let (name, bytes) = if pdf {
                    (name, raw)
                } else {
                    let (_, data) = document::session()
                        .convert_to_pdf(&name, &raw)
                        .map_err(FileOpenError::Conversion)?;
                    (format!("{name}.pdf"), data)
                };
                context
                    .prepare_open(name, file, bytes, None)
                    .map(|pdf| Opened::Pdf(Box::new(pdf)))
                    .map_err(FileOpenError::Pdf)
            });
            cx.spawn_in(window, async move |this, cx| {
                let result = job.await;
                let _ = cx.update(|window, cx| {
                    this.update(cx, |this, cx| {
                        this.files.opening = false;
                        if this.dialog.is_some()
                            || this.comment.is_some()
                            || this.inline_field.is_some()
                            || (this.content.is_editing()
                                && !this.clean_text_format(cx)
                                && !this.clean_picture_selection())
                        {
                            this.files.queued.insert(0, requested);
                            return;
                        }
                        // A retry can find a restored file even if its contents are invalid.
                        if result.is_err() && this.prefs.recent.contains(&requested) {
                            this.refresh_recents(cx);
                        }
                        match result {
                            Ok(Opened::Word(skaf_docs::WordOpen::Original(word))) => {
                                let (storage, doc) = *word;
                                this.add_word(storage, doc, window, cx);
                                this.prefs.remember(&path);
                                this.open_next(window, cx);
                            }
                            Ok(Opened::Word(skaf_docs::WordOpen::Repair(repair))) => {
                                this.show(Form::RepairWord(repair), window, cx);
                            }
                            Ok(Opened::Word(skaf_docs::WordOpen::PasswordRequired)) => {
                                this.show(Form::UnlockWord(path), window, cx);
                            }
                            Ok(Opened::Office(office)) => {
                                let format = if office.is_workbook() {
                                    FileFormat::Sheets
                                } else {
                                    FileFormat::Slides
                                };
                                this.add_office(
                                    format,
                                    Some(*office),
                                    Some(path.clone()),
                                    window,
                                    cx,
                                );
                                this.prefs.remember(&path);
                                this.open_next(window, cx);
                            }
                            Ok(Opened::Pdf(prepared)) => {
                                let id = this.workspace.primary.session.commit_open(*prepared);
                                this.restore_tab_pin(OpenDocument::Pdf(id));
                                this.switch(Some(id), cx);
                                this.prefs.remember(&path);
                                this.open_next(window, cx);
                            }
                            Err(FileOpenError::Read(error))
                                if is_missing(&error) && this.prefs.recent.contains(&requested) =>
                            {
                                this.files.missing_recents.insert(requested.clone());
                                this.show(Form::MissingRecent(requested), window, cx);
                            }
                            Err(FileOpenError::Read(error)) => {
                                this.error(
                                    format!("{}: {error}", document::name(&path)),
                                    window,
                                    cx,
                                );
                            }
                            Err(FileOpenError::Word(error) | FileOpenError::Office(error)) => {
                                this.error(
                                    format!("{}: {error}", document::name(&path)),
                                    window,
                                    cx,
                                );
                            }
                            Err(FileOpenError::Conversion(error)) => this.error(error, window, cx),
                            Err(FileOpenError::Pdf(
                                OpenError::NeedsPassword | OpenError::WrongPassword,
                            )) => this.show(Form::Unlock(path), window, cx),
                            Err(FileOpenError::Pdf(error)) => this.error(error, window, cx),
                        }
                        cx.notify();
                    })
                });
            })
            .detach();
            break;
        }
    }

    pub(super) fn pick(&mut self, which: Pick, window: &mut Window, cx: &mut Context<Self>) {
        let (prompt, types) = match which {
            Pick::Combine => {
                self.open_combine(window, cx);
                return;
            }
            Pick::Open => ("Open", Some(FileTypes::Documents)),
            Pick::OpenFormat(format) => {
                let (prompt, filter) = file_picker::open_format(format);
                (prompt, Some(filter))
            }
            Pick::Insert => ("Insert pages", Some(FileTypes::Documents)),
            Pick::Image => ("Choose an image", Some(FileTypes::Images)),
            Pick::Attach => ("Attach", None),
        };
        let answer = file_picker::choose(
            window,
            cx,
            PathPromptOptions {
                files: true,
                directories: false,
                multiple: !matches!(which, Pick::Image | Pick::Attach),
                prompt: Some(prompt.into()),
            },
            types,
        );
        cx.spawn_in(window, async move |this, cx| {
            let answer = answer.await;
            let _ = cx.update(|window, cx| {
                this.update(cx, |this, cx| {
                    let result = answer.and_then(|paths| {
                        let Some(paths) = paths.filter(|p| !p.is_empty()) else {
                            return Ok(());
                        };
                        let page = this.page();
                        match which {
                            Pick::Open | Pick::OpenFormat(_) => this.enqueue(paths, window, cx),
                            Pick::Combine => {
                                anyhow::bail!("Open the Combine Files workspace first.")
                            }
                            Pick::Insert => {
                                let id = this.id()?;
                                document::insert_files(
                                    &mut this.workspace.primary.session,
                                    id,
                                    page,
                                    paths,
                                )?;
                                this.changed(page + 1, cx);
                            }
                            Pick::Attach => {
                                let path = &paths[0];
                                this.edit(
                                    Edit::AddAttachment {
                                        name: document::name(path),
                                        bytes: input::read(path)?,
                                        description: None,
                                        mime: None,
                                    },
                                    cx,
                                )?;
                                this.panel = Some(Panel::Files);
                                this.grid = false;
                            }
                            Pick::Image => this.stage_image(&paths[0], window, cx)?,
                        }
                        Ok(())
                    });
                    if let Err(e) = result {
                        this.error(e, window, cx);
                    }
                    cx.notify();
                })
            });
        })
        .detach();
    }
}
