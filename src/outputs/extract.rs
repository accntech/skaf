use super::*;
use gpui_base::{LogicalStyledExt as _, Popover};
use gpui_component::{
    Disableable as _, Sizable as _,
    button::{Button as MenuButton, ButtonCustomVariant, ButtonRounded, ButtonVariants as _},
    checkbox::Checkbox,
    input::{InputGroup, InputGroupAddon, InputGroupAddonAlignment, InputGroupInput},
    menu::PopupMenuItem,
};
use ui::surface::SurfaceExt as _;
use ui::{action_button, btn, labeled, spacer};

pub(crate) const RAIL_WIDTH: f32 = 224.;

pub(crate) struct Organizer {
    pub(crate) inspector_open: bool,
    range: Entity<InputState>,
    range_error: Option<String>,
    extract_open: bool,
    delete: bool,
    separate: bool,
    busy: bool,
    extract_error: Option<String>,
}

impl Organizer {
    pub(crate) fn new(window: &mut Window, cx: &mut Context<Editor>) -> Self {
        let range = cx.new(|cx| InputState::new(window, cx).placeholder("e.g. 1, 3-5"));
        cx.subscribe_in(&range, window, |editor, range, event, window, cx| {
            if editor.grid && matches!(event, InputEvent::Change) {
                let text = range.read(cx).value();
                editor.update_organizer_range(&text, cx);
            }
            if editor.grid
                && matches!(event, InputEvent::PressEnter { .. })
                && editor.organizer.range_error.is_none()
            {
                window.focus(&editor.focus, cx);
            }
        })
        .detach();
        Self {
            inspector_open: false,
            range,
            range_error: None,
            extract_open: false,
            delete: false,
            separate: false,
            busy: false,
            extract_error: None,
        }
    }

    pub(crate) fn dismiss(&mut self) -> bool {
        let was_open = self.extract_open;
        if !self.busy {
            self.extract_open = false;
            self.extract_error = None;
            self.delete = false;
            self.separate = false;
        }
        was_open
    }

    pub(crate) fn busy(&self) -> bool {
        self.busy
    }

    pub(crate) fn selection_valid(&self) -> bool {
        self.range_error.is_none()
    }

    pub(crate) fn range_focused(&self, window: &Window, cx: &App) -> bool {
        self.range.focus_handle(cx).is_focused(window)
    }
}

impl Editor {
    pub(crate) fn sync_organizer_range(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let value = range_text(self.selection.iter().copied());
        self.organizer.range_error = None;
        if self.selection.len() == self.count() {
            self.organizer.delete = false;
        }
        self.organizer.range.update(cx, |field, cx| {
            if field.value().as_ref() != value {
                field.set_value(value, window, cx);
            }
        });
    }

    fn update_organizer_range(&mut self, text: &str, cx: &mut Context<Self>) {
        self.organizer.extract_error = None;
        match parse_pages(text, self.count()) {
            Ok(pages) => {
                self.organizer.range_error = None;
                let selected = pages.iter().copied().collect();
                if self.selection != selected {
                    self.selection = selected;
                    if let Some(id) = self.active {
                        self.tabs.entry(id).or_default().page = pages[0];
                    }
                    self.reveal_grid_page(pages[0]);
                }
                if self.selection.len() == self.count() {
                    self.organizer.delete = false;
                }
            }
            Err(error) => self.organizer.range_error = Some(error.to_string()),
        }
        cx.notify();
    }

    pub(crate) fn show_extraction(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<()> {
        self.id()?;
        self.split_setup = None;
        if !self.grid {
            self.exit_markup();
            self.content.clear();
            self.selected_text = None;
            self.tool = Tool::Select;
            self.grid = true;
            self.sync_organizer_range(window, cx);
        }
        if self.organizer.extract_open {
            self.organizer.dismiss();
        } else if self.organizer.range_error.is_none() && !self.selection.is_empty() {
            self.organizer.extract_open = true;
        }
        Ok(())
    }

    pub(crate) fn organizer_panel(&self, cx: &Context<Self>) -> Stateful<Div> {
        let c = self.colors();
        let busy = self.organizer.busy;
        let presets = self.page_range_presets(cx);
        let range = &self.organizer.range;
        let invalid = self.organizer.range_error.is_some();
        let page_actions = [
            ("g-dupe", "copy", "Duplicate pages", Command::Duplicate),
            ("g-blank", "file-plus", "Insert blank page", Command::Blank),
            (
                "g-import",
                "file-input",
                "Insert from file",
                Command::Pick(Pick::Insert),
            ),
            ("g-prev", "arrow-left", "Move earlier", Command::Move(-1)),
            ("g-next", "arrow-right", "Move later", Command::Move(1)),
        ];
        col()
            .id("organizer-controls")
            .w(px(RAIL_WIDTH))
            .flex_none()
            .min_h_0()
            .overflow_y_scroll()
            .border_r_1()
            .border_color(c.line)
            .bg(c.bg)
            .px(px(14.))
            .pt(px(10.))
            .gap(px(12.))
            .child(
                row()
                    .gap(px(5.))
                    .child(
                        btn(
                            "g-close",
                            "arrow-left",
                            "Close Organize pages",
                            Command::Grid,
                            cx,
                        )
                        .enabled(!busy),
                    )
                    .child(
                        div()
                            .text_size(px(15.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child("Organize pages"),
                    ),
            )
            .child(
                col()
                    .flex_none()
                    .gap(px(3.))
                    .child(
                        div()
                            .font_weight(FontWeight::MEDIUM)
                            .child("Pages selected"),
                    )
                    .child(
                        InputGroup::new("page-selection-group")
                            .with_size(gpui_component::Size::Medium)
                            .invalid(invalid)
                            .disabled(busy)
                            .input(InputGroupInput::new(range).aria_label("Pages selected"))
                            .addon(
                                InputGroupAddon::new("page-selection-addon")
                                    .align(InputGroupAddonAlignment::InlineEnd)
                                    .h_full()
                                    .p(px(0.))
                                    .w(px(32.))
                                    .border_s(px(1.), cx)
                                    .border_color(c.line)
                                    .child(presets),
                            ),
                    )
                    .child(
                        div()
                            .text_size(px(12.))
                            .text_color(if invalid { c.danger } else { c.muted })
                            .child(self.organizer.range_error.clone().unwrap_or_else(|| {
                                format!("{} of {} selected", self.selection.len(), self.count())
                            })),
                    ),
            )
            .child(
                col()
                    .flex_none()
                    .gap(px(4.))
                    .child(div().font_weight(FontWeight::MEDIUM).child("Page actions"))
                    .child(
                        row()
                            .gap(px(2.))
                            .child(
                                btn(
                                    "g-left",
                                    "rotate-ccw",
                                    "Rotate left",
                                    Command::Rotate(-90),
                                    cx,
                                )
                                .enabled(!busy && !invalid),
                            )
                            .child(
                                btn(
                                    "g-right",
                                    "rotate-cw",
                                    "Rotate right",
                                    Command::Rotate(90),
                                    cx,
                                )
                                .enabled(!busy && !invalid),
                            )
                            .child(
                                btn("g-delete", "trash", "Delete pages", Command::Delete, cx)
                                    .enabled(
                                        !busy && !invalid && self.selection.len() < self.count(),
                                    ),
                            )
                            .child(spacer())
                            .child(self.extract_popover(cx)),
                    )
                    .child(div().h(px(1.)).w_full().bg(c.line).my(px(2.)))
                    .child(
                        labeled("g-split", "scissors", "Split", Command::Split, cx)
                            .w_full()
                            .justify_start()
                            .enabled(!busy && self.count() > 1),
                    )
                    .children(
                        page_actions
                            .into_iter()
                            .map(|(id, symbol, label, command)| {
                                labeled(id, symbol, label, command, cx)
                                    .w_full()
                                    .justify_start()
                                    .enabled(
                                        !busy && (!invalid || matches!(id, "g-blank" | "g-import")),
                                    )
                            }),
                    ),
            )
    }

    fn page_range_presets(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        use gpui_component::menu::DropdownMenu as _;
        let editor = cx.weak_entity();
        let busy = self.organizer.busy;
        let c = self.colors();
        MenuButton::new("page-range-presets")
            .debug_selector(|| "page-range-presets".into())
            .accessibility_label("Page selection presets")
            .tooltip("Page selection presets")
            .custom(
                ButtonCustomVariant::new(cx)
                    .hover(c.hover.into())
                    .active(c.hover.into()),
            )
            .disabled(busy)
            .w(px(31.))
            .h(px(30.))
            .p_0()
            .rounded(ButtonRounded::None)
            .rounded_e(ui::surface::CONTROL - px(1.), cx)
            .child(icon("chevron-down", 15.))
            .dropdown_menu_with_anchor(Anchor::TopRight, move |mut menu, _, _| {
                for (label, parity) in [
                    ("All pages", None),
                    ("Odd pages", Some(0)),
                    ("Even pages", Some(1)),
                ] {
                    let editor = editor.clone();
                    menu = menu.item(PopupMenuItem::new(label).on_click(move |_, window, cx| {
                        let _ = editor.update(cx, |editor, cx| {
                            let pages: BTreeSet<_> = (0..editor.count())
                                .filter(|page| parity.is_none_or(|parity| page % 2 == parity))
                                .collect();
                            if !pages.is_empty() {
                                editor.selection = pages;
                                editor.sync_organizer_range(window, cx);
                                if let Some(&page) = editor.selection.first() {
                                    if let Some(id) = editor.active {
                                        editor.tabs.entry(id).or_default().page = page;
                                    }
                                    editor.reveal_grid_page(page);
                                }
                                cx.notify();
                            }
                        });
                    }));
                }
                menu
            })
    }

    fn extract_popover(&self, cx: &Context<Self>) -> Popover {
        let c = self.colors();
        let state = &self.organizer;
        let busy = state.busy;
        let allowed = !self.selection.is_empty() && state.range_error.is_none();
        let can_delete = self.selection.len() < self.count();
        let confirm = if busy { "Extracting…" } else { "Extract" };
        let trigger = action_button(
            "g-export",
            "Extract pages",
            cx.listener(|editor, event: &ClickEvent, window, cx| {
                if matches!(event, ClickEvent::Keyboard(_)) {
                    editor.dispatch(Command::Extract, window, cx);
                }
            }),
        )
        .h(px(32.))
        .px(px(7.))
        .gap(px(5.))
        .outline()
        .selected(state.extract_open)
        .enabled(allowed && !busy)
        .tip("Extract pages")
        .child(icon("file-output", 15.))
        .child("Extract");
        let content = col()
            .id("extract-options")
            .debug_selector(|| "extract-options".into())
            .w(px(254.))
            .gap(px(5.))
            .p(px(12.))
            .squircle_frame(px(10.), c.bg, c.line)
            .shadow_lg()
            .child(
                Checkbox::new("extract-delete")
                    .debug_selector(|| "extract-delete".into())
                    .w_full()
                    .h(px(28.))
                    .label("Delete pages after extracting")
                    .checked(state.delete && can_delete)
                    .disabled(busy || !can_delete)
                    .on_change(cx.listener(|editor, value: &bool, _, cx| {
                        editor.organizer.delete = *value;
                        editor.organizer.extract_error = None;
                        cx.notify();
                    })),
            )
            .child(
                Checkbox::new("extract-separate")
                    .debug_selector(|| "extract-separate".into())
                    .w_full()
                    .h(px(28.))
                    .label("Extract pages as separate files")
                    .checked(state.separate)
                    .disabled(busy)
                    .on_change(cx.listener(|editor, value: &bool, _, cx| {
                        editor.organizer.separate = *value;
                        editor.organizer.extract_error = None;
                        cx.notify();
                    })),
            )
            .when(!can_delete, |card| {
                card.child(
                    div()
                        .text_size(px(12.))
                        .text_color(c.muted)
                        .child("Keep at least one page in the source PDF."),
                )
            })
            .when(self.doc().is_some_and(|doc| doc.info.encrypted), |card| {
                card.child(
                    div()
                        .text_size(px(12.))
                        .text_color(c.muted)
                        .child("Extracted PDFs open without the source password."),
                )
            })
            .when_some(state.extract_error.clone(), |card, error| {
                card.child(div().text_size(px(12.)).text_color(c.danger).child(error))
            })
            .child(
                row().justify_end().mt(px(4.)).child(
                    action_button(
                        "confirm-extract",
                        confirm,
                        cx.listener(|editor, _, window, cx| {
                            if let Err(error) = editor.start_extraction(window, cx) {
                                editor.organizer.extract_error = Some(format!("{error:#}"));
                                cx.notify();
                            }
                        }),
                    )
                    .h(px(32.))
                    .px(px(12.))
                    .primary()
                    .enabled(allowed && !busy)
                    .child(confirm),
                ),
            );
        let editor = cx.weak_entity();
        Popover::new("extract-popover")
            .anchor(Anchor::LeftCenter)
            .offset(px(8.))
            .open(state.extract_open)
            .overlay_closable(!busy)
            .trigger_with(move |_, _, _| trigger.into_any_element())
            .on_open_change(move |open, _, cx| {
                let _ = editor.update(cx, |editor, cx| {
                    if !editor.organizer.busy {
                        if *open && allowed {
                            editor.organizer.extract_open = true;
                        } else {
                            editor.organizer.dismiss();
                        }
                        cx.notify();
                    }
                });
            })
            .content(move |_, _, _| content)
    }

    fn start_extraction(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Result<()> {
        if self.organizer.busy {
            return Ok(());
        }
        let doc = self.doc().context("Open a PDF first.")?;
        let pages = parse_pages(&self.organizer.range.read(cx).value(), self.count())?;
        let selection: BTreeSet<_> = pages.iter().copied().collect();
        let delete = self.organizer.delete;
        if delete {
            ensure!(
                selection.len() < self.count(),
                "Keep at least one page in the source PDF."
            );
        }
        let separate = self.organizer.separate;
        let (id, revision) = (doc.id, doc.edit_generation());
        let stem = Path::new(&doc.name)
            .file_stem()
            .and_then(|stem| stem.to_str())
            .map_or_else(|| "Document".into(), safe_default_stem);
        let source = Snapshot::capture(&self.session, doc, OutputKind::Extract)?;
        let open_files: Vec<_> = self
            .session
            .docs()
            .iter()
            .filter_map(|doc| doc.path.as_deref())
            .map(PathBuf::from)
            .collect();
        self.organizer.busy = true;
        self.organizer.extract_error = None;
        let destination = separate.then(|| {
            cx.prompt_for_paths(PathPromptOptions {
                files: false,
                directories: true,
                multiple: false,
                prompt: Some("Choose extraction folder".into()),
            })
        });
        let deleted: Vec<_> = if delete {
            selection.into_iter().collect()
        } else {
            Vec::new()
        };
        let preflight_delete = deleted.clone();
        cx.spawn_in(window, async move |editor, cx| {
            let result = async {
                let folder = match destination {
                    Some(picker) => match picker.await??.and_then(|paths| paths.into_iter().next())
                    {
                        Some(folder) => Some(folder),
                        None => return Ok(None),
                    },
                    None => None,
                };
                cx.background_executor()
                    .spawn(async move {
                        extract_selection(
                            source,
                            pages,
                            folder,
                            &stem,
                            &open_files,
                            preflight_delete,
                        )
                    })
                    .await
                    .map(Some)
            }
            .await;
            let _ = cx.update(|window, cx| {
                editor.update(cx, |editor, cx| {
                    editor.organizer.busy = false;
                    match result {
                        Ok(Some(output)) => {
                            if let Err(error) =
                                editor.finish_extraction(output, id, revision, deleted, window, cx)
                            {
                                editor.organizer.extract_error = Some(format!("{error:#}"));
                            }
                        }
                        Ok(None) => {}
                        Err(error) => editor.organizer.extract_error = Some(format!("{error:#}")),
                    }
                    if !editor.grid {
                        window.focus(&editor.focus, cx);
                    }
                    cx.notify();
                })
            });
        })
        .detach();
        cx.notify();
        Ok(())
    }

    fn finish_extraction(
        &mut self,
        output: CompletedOutput,
        source: DocId,
        revision: u64,
        deleted: Vec<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<()> {
        let (tab, disk) = match output {
            CompletedOutput::Tab(name, bytes) => (Some(self.session.open_new(name, bytes)?), None),
            CompletedOutput::Disk { path, count } => (None, Some((path, count))),
        };
        if let Some(&first) = deleted.first() {
            let removal = (|| -> Result<()> {
                let source_doc = self
                    .session
                    .get(source)
                    .context("The source PDF was closed.")?;
                ensure!(
                    source_doc.edit_generation() == revision,
                    "The source PDF changed during extraction."
                );
                self.session
                    .apply(source, Edit::DeletePages { pages: deleted })?;
                if self.active == Some(source) {
                    self.changed(first, cx);
                    if self.grid {
                        self.sync_organizer_range(window, cx);
                    }
                } else if let Some(view) = self.tabs.get_mut(&source) {
                    view.page = first.min(
                        self.session
                            .get(source)
                            .map_or(0, |doc| doc.info.pages.len().saturating_sub(1)),
                    );
                }
                Ok(())
            })();
            if let Err(error) = removal {
                if let Some(tab) = tab {
                    self.session.close(tab);
                    return Err(error);
                }
                if let Some((path, count)) = disk {
                    self.report_extracted_files(path, count, cx);
                }
                return Err(
                    error.context("The PDFs were saved. The source pages could not be removed.")
                );
            }
        }
        self.organizer.dismiss();
        if let Some(tab) = tab {
            self.switch(Some(tab), cx);
        }
        if let Some((path, count)) = disk {
            self.report_extracted_files(path, count, cx);
        }
        Ok(())
    }

    fn report_extracted_files(&mut self, path: PathBuf, count: usize, cx: &mut Context<Self>) {
        self.message(
            if count == 1 {
                format!("Saved {}", document::name(&path))
            } else {
                format!("Saved {count} PDFs in {}", document::name(&path))
            },
            cx,
        );
        self.last_output = Some(path);
        self.notice_action = Some(Command::RevealOutput);
    }
}

fn extract_selection(
    source: Snapshot,
    pages: Vec<usize>,
    folder: Option<PathBuf>,
    stem: &str,
    open_files: &[PathBuf],
    delete: Vec<usize>,
) -> Result<CompletedOutput> {
    let name = |suffix: &str| {
        let end = stem.floor_char_boundary(stem.len().min(255 - suffix.len() - ".pdf".len()));
        output_name(&format!("{}{suffix}", &stem[..end]), "pdf")
    };
    let (mut session, id) = source.for_editing()?;
    let Some(folder) = folder else {
        return Ok(CompletedOutput::Tab(
            name(" extracted")?,
            session.extract(id, &pages)?,
        ));
    };
    let pages: BTreeSet<_> = pages.into_iter().collect();
    let files = pages
        .iter()
        .map(|page| {
            Ok(OutputFile {
                name: name(&format!(" page {}", page + 1))?,
                detail: String::new(),
            })
        })
        .collect::<Result<Vec<_>>>()?;
    let mut output = StagedOutput::new(&folder, &files, open_files)?;
    for page in pages {
        output.stage(&session.extract(id, &[page])?)?;
    }
    if !delete.is_empty() {
        // Verify that the source can accept the edit before publishing files.
        session.apply(id, Edit::DeletePages { pages: delete })?;
    }
    output.finish()
}

fn range_text(pages: impl IntoIterator<Item = usize>) -> String {
    let mut pages = pages.into_iter().peekable();
    let mut parts = Vec::new();
    while let Some(first) = pages.next() {
        let mut last = first;
        while pages.next_if_eq(&(last + 1)).is_some() {
            last += 1;
        }
        parts.push(if first == last {
            (first + 1).to_string()
        } else {
            format!("{}-{}", first + 1, last + 1)
        });
    }
    parts.join(", ")
}

#[cfg(all(test, debug_assertions))]
mod tests;
