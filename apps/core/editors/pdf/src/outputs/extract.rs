mod view;
use super::*;
use crate::ui::{action_button, btn, labeled};
use ::ui::surface::SurfaceExt as _;
use document::range_text;
use gpui_base::{LogicalStyledExt as _, Popover};
use gpui_component::{
    Disableable as _, Sizable as _,
    button::{Button as MenuButton, ButtonCustomVariant, ButtonRounded, ButtonVariants as _},
    checkbox::Checkbox,
    input::{InputGroup, InputGroupAddon, InputGroupAddonAlignment, InputGroupInput},
    menu::PopupMenuItem,
};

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
        let value = range_text(self.selection.iter().copied(), |page| page.to_string());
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
                    if let Some(id) = self.pdf_active() {
                        self.workspace.primary.tabs.view_mut(id).page = pages[0];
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
        let source = Snapshot::capture(&self.workspace.primary.session, doc, OutputKind::Extract)?;
        let open_files: Vec<_> = self
            .workspace
            .primary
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
                    editor.complete_extraction(result, id, revision, deleted, window, cx);
                })
            });
        })
        .detach();
        cx.notify();
        Ok(())
    }

    fn complete_extraction(
        &mut self,
        result: Result<Option<CompletedOutput>>,
        source: DocId,
        revision: u64,
        deleted: Vec<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.organizer.busy = false;
        let result = result.and_then(|output| match output {
            Some(output) => self.finish_extraction(output, source, revision, deleted, window, cx),
            None => Ok(()),
        });
        if let Err(error) = result {
            self.organizer.extract_error = Some(format!("{error:#}"));
        }
        if !self.grid {
            window.focus(&self.focus, cx);
        }
        cx.notify();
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
            CompletedOutput::Tab(name, bytes) => (
                Some(self.workspace.primary.session.open_new(name, bytes)?),
                None,
            ),
            CompletedOutput::Disk { path, count } => (None, Some((path, count))),
        };
        if let Some(&first) = deleted.first() {
            let removal = (|| -> Result<()> {
                let source_doc = self
                    .workspace
                    .primary
                    .session
                    .get(source)
                    .context("The source PDF was closed.")?;
                ensure!(
                    source_doc.edit_generation() == revision,
                    "The source PDF changed during extraction."
                );
                self.workspace
                    .primary
                    .session
                    .apply(source, Edit::DeletePages { pages: deleted })?;
                if self.pdf_active() == Some(source) {
                    self.changed(first, cx);
                    if self.grid {
                        self.sync_organizer_range(window, cx);
                    }
                } else if let Some(view) = self.workspace.primary.tabs.get_mut(&source) {
                    view.page = first.min(
                        self.workspace
                            .primary
                            .session
                            .get(source)
                            .map_or(0, |doc| doc.info.pages.len().saturating_sub(1)),
                    );
                }
                Ok(())
            })();
            if let Err(error) = removal {
                if let Some(tab) = tab {
                    self.workspace.primary.session.close(tab);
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
        self.notices.last_output = Some(path);
        self.notices.notice_action = Some(Command::RevealOutput);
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

#[cfg(all(test, debug_assertions))]
#[allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    reason = "GPUI's test attribute does not mark its function body as a Rust test for Clippy"
)]
mod tests;
