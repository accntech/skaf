//! Desktop output plans. Keep file selection, previews and commits separate so
//! closing a picker cannot create tabs or write files.
use super::*;
use baya_pdf_engine::export::{ExportSource, Exporter, ImageFormat};
use std::{cell::RefCell, io::Write as _, path::Path, sync::atomic::AtomicBool};
use tempfile::{NamedTempFile, TempPath};

mod export;
use export::ExportOptions;
pub(super) mod extract;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum OutputKind {
    Split,
    Extract,
    SaveAs,
    Images,
    Text,
    StaticCopy,
}

mod split;
use split::SplitPlan;
pub(crate) use split::SplitSetup;

#[derive(Default)]
struct OutputSession {
    folder: Option<PathBuf>,
    choosing_folder: bool,
    busy: bool,
    cancelled: Arc<AtomicBool>,
}

#[derive(Clone)]
pub(super) struct OutputForm {
    kind: OutputKind,
    document: Option<(DocId, u64)>,
    page_count: usize,
    encrypted: bool,
    range: Option<Entity<InputState>>,
    export: Option<Box<ExportOptions>>,
    split: Option<SplitPlan>,
    options_only: bool,
    name: Entity<InputState>,
    state: Rc<RefCell<OutputSession>>,
}

enum Operation {
    Split(SplitPlan, String),
    Extract(Vec<usize>),
    Images(Vec<usize>, f64, ImageFormat),
    Text(Vec<usize>),
    StaticCopy,
}

struct OutputFile {
    name: String,
    detail: String,
}

struct Plan {
    operation: Operation,
    files: Vec<OutputFile>,
}

impl OutputForm {
    pub(super) fn cancel(&self) {
        self.state.borrow().cancelled.store(true, Ordering::Relaxed);
    }

    pub(super) fn title(&self) -> &'static str {
        match self.kind {
            OutputKind::Split if self.options_only => "Output options",
            OutputKind::Split => "Save split files",
            OutputKind::Extract => "Extract pages",
            OutputKind::SaveAs => "Save as",
            OutputKind::Images => "Export pages as images",
            OutputKind::Text => "Export plain text",
            OutputKind::StaticCopy => "Save flattened copy",
        }
    }

    pub(super) fn action(&self) -> &'static str {
        match self.kind {
            OutputKind::Split if self.options_only => "Done",
            OutputKind::Split if self.split.as_ref().is_some_and(SplitPlan::is_manual) => "Save",
            OutputKind::Split => "Split",
            OutputKind::SaveAs | OutputKind::Images | OutputKind::Text => "Export…",
            OutputKind::Extract | OutputKind::StaticCopy => "Save PDF",
        }
    }

    fn name_label(&self) -> &'static str {
        if self.kind == OutputKind::Split {
            "Filename pattern"
        } else {
            "Filename"
        }
    }

    fn plan(&self, cx: &App, in_tab: bool) -> Result<Plan> {
        let input = self.range.as_ref().map(|i| i.read(cx).value());
        let field = || input.as_ref().map_or("", |s| s.as_ref());
        let pattern = self.name.read(cx).value();
        let pattern = pattern.as_ref();
        let mut files = Vec::new();
        let operation = match self.kind {
            OutputKind::Split => {
                let split = self.split.clone().context("Choose a split rule first.")?;
                files = split.preview(pattern, self.page_count)?;
                Operation::Split(split, pattern.into())
            }
            OutputKind::Extract => {
                let pages = document::pages(field(), self.page_count)?;
                files.push(OutputFile {
                    name: output_name(pattern, "pdf")?,
                    detail: if pages.len() == 1 {
                        format!("Page {}", pages[0] + 1)
                    } else {
                        format!("{} pages in the requested order", pages.len())
                    },
                });
                Operation::Extract(pages)
            }
            OutputKind::SaveAs | OutputKind::Images | OutputKind::Text => {
                let export = self
                    .export
                    .as_ref()
                    .context("Open the export dialog again.")?;
                let plan = export.plan(pattern, self.page_count, cx)?;
                files = plan.files;
                plan.operation
            }
            OutputKind::StaticCopy => {
                files.push(OutputFile {
                    name: output_name(pattern, "pdf")?,
                    detail: format!("{} pages · fields and comments flattened", self.page_count),
                });
                Operation::StaticCopy
            }
        };
        let mut used = BTreeSet::new();
        for file in &files {
            ensure!(
                used.insert(file.name.to_lowercase()),
                "The pattern needs a page or part number so each file has a different name."
            );
        }
        if in_tab {
            ensure!(
                matches!(operation, Operation::Extract(_)),
                "This output needs a destination folder."
            );
        }
        Ok(Plan { operation, files })
    }
}

impl Editor {
    pub(super) fn open_output(
        &mut self,
        kind: OutputKind,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<()> {
        let doc = self.doc().context("Open a PDF first.")?;
        let page_count = doc.info.pages.len();
        let stem = Path::new(&doc.name)
            .file_stem()
            .and_then(|b| b.to_str())
            .map(safe_default_stem)
            .unwrap_or_else(|| "Document".into());
        let (range, name) = match kind {
            OutputKind::Split => anyhow::bail!("Open the split workspace first."),
            OutputKind::Extract => {
                let pages = if self.selection.is_empty() {
                    (self.page() + 1).to_string()
                } else {
                    self.selection
                        .iter()
                        .map(|page| (page + 1).to_string())
                        .collect::<Vec<_>>()
                        .join(", ")
                };
                (Some(pages), format!("{stem} extracted"))
            }
            OutputKind::SaveAs | OutputKind::Images => (None, format!("{stem} page {{page}}")),
            OutputKind::Text => (None, stem),
            OutputKind::StaticCopy => (None, format!("{stem} flattened")),
        };
        let document = Some((doc.id, doc.edit_generation()));
        let encrypted = doc.info.encrypted;
        let export = if matches!(
            kind,
            OutputKind::SaveAs | OutputKind::Images | OutputKind::Text
        ) {
            doc.check_copying()?;
            Some(Box::new(ExportOptions::new(
                kind,
                self.page(),
                &self.prefs.saving,
                window,
                cx,
            )))
        } else {
            None
        };
        let folder = self.prefs.saving.folder(doc.path.as_deref().map(Path::new));
        let form = OutputForm {
            kind,
            document,
            page_count,
            encrypted,
            range: range.map(|value| output_input(value, window, cx)),
            split: None,
            options_only: false,
            export,
            name: output_input(name, window, cx),
            state: Rc::new(RefCell::new(OutputSession {
                folder,
                ..Default::default()
            })),
        };
        self.show(Form::Output(form), window, cx);
        Ok(())
    }

    pub(super) fn output_fields(&self, form: &OutputForm, cx: &Context<Self>) -> Stateful<Div> {
        let colors = self.colors();
        let state = form.state.borrow();
        let mut fields = col()
            .id("output-fields")
            .min_h_0()
            .overflow_y_scroll()
            .gap(px(12.))
            .mt(px(12.));
        let details = match form.kind {
            OutputKind::Split => {
                "Use {name} for the source name and {part}, {first} or {last} for numbers."
            }
            OutputKind::Extract => {
                "Enter pages in the order you want them, such as 3, 1-2. Save to a folder or open the result in a new tab."
            }
            OutputKind::SaveAs | OutputKind::Images | OutputKind::Text => {
                unreachable!("dedicated export controls")
            }
            OutputKind::StaticCopy => {
                "Drawn signatures, comments and form entries become part of the page. The original stays editable."
            }
        };
        fields = fields.child(div().text_color(colors.muted).child(details));
        if form.encrypted && matches!(form.kind, OutputKind::Split | OutputKind::Extract) {
            fields = fields.child(
                div()
                    .text_color(colors.muted)
                    .child("These output files open without the source PDF’s password."),
            );
        }
        if let Some(range) = &form.range {
            fields = fields.child(input_field("Pages or ranges", range, colors, false));
        }
        if let Some(split) = &form.split {
            if split.uses_bookmarks() {
                fields = fields.child(
                    div()
                        .text_color(colors.muted)
                        .child("Use {bookmark} to name files after bookmarks."),
                );
            }
            fields = fields.children(split.source_list(colors));
        }
        fields = fields.child(input_field(form.name_label(), &form.name, colors, false));
        fields = fields.child(self.output_destination(form, state.folder.as_deref(), cx));
        if form.kind == OutputKind::Split {
            fields = fields.child(
                div()
                    .text_color(colors.muted)
                    .child("Existing files are protected from overwrite."),
            );
        }
        if state.busy {
            fields = fields.child(div().text_color(colors.muted).child("Preparing output…"));
        }
        match form.plan(cx, false) {
            Ok(plan) => {
                let count = plan.files.len();
                let summarize = if count == 0 {
                    "File ranges will be calculated from the size limit when splitting.".into()
                } else if form
                    .split
                    .as_ref()
                    .is_some_and(|split| !split.sources.is_empty())
                {
                    format!("{count} files from the open PDF")
                } else if count == 1 {
                    "1 output file".into()
                } else {
                    format!("{count} output files")
                };
                fields = fields.child(
                    col()
                        .id("output-file-preview")
                        .gap(px(3.))
                        .max_h(px(138.))
                        .overflow_y_scroll()
                        .child(
                            div()
                                .text_size(px(13.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .child(summarize),
                        )
                        .children(plan.files.into_iter().take(100).map(|file| {
                            row()
                                .flex_none()
                                .gap(px(12.))
                                .child(div().flex_1().min_w_0().truncate().child(file.name))
                                .child(
                                    div()
                                        .flex_none()
                                        .text_color(colors.muted)
                                        .child(file.detail),
                                )
                        }))
                        .when(count > 100, |s| {
                            s.child(
                                div()
                                    .text_color(colors.muted)
                                    .child(format!("{} more files", count - 100)),
                            )
                        }),
                );
            }
            Err(error) => {
                if self.dialog.as_ref().is_none_or(|d| d.error.is_none()) {
                    fields = fields.child(div().text_color(colors.muted).child(error.to_string()));
                }
            }
        }
        if form.kind == OutputKind::Extract {
            let extract = form.clone();
            fields = fields.child(output_button(
                "output-as-extracted-tab",
                "Open in new tab",
                "external-link",
                colors,
                cx,
                move |this, w, cx| {
                    if let Err(error) = this.start_output(&extract, true, w, cx) {
                        this.error(error, w, cx);
                    }
                },
            ));
        }
        fields
    }

    fn output_destination(
        &self,
        form: &OutputForm,
        folder: Option<&Path>,
        cx: &Context<Self>,
    ) -> Div {
        let colors = self.colors();
        let choosing = form.clone();
        let label = if folder.is_some() {
            "Change folder…"
        } else {
            "Choose folder…"
        };
        let location = folder.map_or_else(
            || "Choose where to save the files.".into(),
            |path| path.to_string_lossy().into_owned(),
        );
        row()
            .w_full()
            .gap(px(8.))
            .child(
                col()
                    .flex_1()
                    .min_w_0()
                    .child(
                        div()
                            .font_weight(FontWeight::MEDIUM)
                            .child("Destination folder"),
                    )
                    .child(div().text_color(colors.muted).truncate().child(location)),
            )
            .child(output_button(
                "choose-output-folder",
                label,
                "folder-open",
                colors,
                cx,
                move |this, w, cx| {
                    this.choose_output_folder(choosing.clone(), false, w, cx);
                },
            ))
    }

    fn choose_output_folder(
        &mut self,
        form: OutputForm,
        export_immediately: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        {
            let mut state = form.state.borrow_mut();
            if state.busy || state.choosing_folder {
                return;
            }
            state.choosing_folder = true;
        }
        let chosen = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some(
                if export_immediately {
                    "Export here"
                } else {
                    "Choose output folder"
                }
                .into(),
            ),
        });
        cx.spawn_in(window, async move |this, cx| {
            let answer = chosen.await;
            form.state.borrow_mut().choosing_folder = false;
            let _ = cx.update(|w, cx| {
                this.update(cx, |editor, cx| {
                    if !editor.is_current_output(&form) {
                        return;
                    }
                    match answer {
                        Ok(Ok(Some(paths))) => {
                            if let Some(path) = paths.into_iter().next() {
                                form.state.borrow_mut().folder = Some(path);
                                if let Some(dialog) = &mut editor.dialog {
                                    dialog.error = None;
                                }
                                if export_immediately
                                    && let Err(error) = editor.start_output(&form, false, w, cx)
                                {
                                    editor.error(error, w, cx);
                                }
                            }
                        }
                        Ok(Err(error)) => editor.error(error, w, cx),
                        Ok(Ok(None)) | Err(_) => {}
                    }
                    cx.notify();
                })
            });
        })
        .detach();
    }

    fn is_current_output(&self, form: &OutputForm) -> bool {
        self.dialog.as_ref().is_some_and(
            |d| matches!(&d.form, Form::Output(active) if Rc::ptr_eq(&active.state, &form.state)),
        )
    }

    pub(super) fn accept_output(
        &mut self,
        form: OutputForm,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<()> {
        if form.export.as_deref().is_some_and(ExportOptions::saves_pdf) {
            // PDF Save As changes the active tab's path and saved revision.
            let doc = self.doc().context("The source PDF was closed.")?;
            ensure!(
                form.document == Some((doc.id, doc.edit_generation())),
                "The source PDF changed. Open Save As again."
            );
            self.close_dialog(w, cx);
            return self.save_dialog(true, None, w, cx);
        }
        if form.export.is_some() {
            // Enter in a field must respect the same live validation as the button.
            if form.plan(cx, false).is_ok() {
                if form.state.borrow().folder.is_some() {
                    return self.start_output(&form, false, w, cx);
                }
                self.choose_output_folder(form, true, w, cx);
            }
            return Ok(());
        }
        if form.options_only {
            form.plan(cx, false)?;
            let setup = self.split_setup.as_mut().context("Open Split PDF again.")?;
            setup.set_output(
                form.state.borrow().folder.clone(),
                form.name.read(cx).value(),
            );
            self.close_dialog(w, cx);
            return Ok(());
        }
        self.start_output(&form, false, w, cx)
    }

    fn start_output(
        &mut self,
        form: &OutputForm,
        in_tab: bool,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<()> {
        let state = form.state.borrow();
        if state.busy || state.choosing_folder {
            return Ok(());
        }
        let plan = form.plan(cx, in_tab)?;
        let destination = if in_tab {
            None
        } else {
            Some(
                state
                    .folder
                    .clone()
                    .context("Choose an output folder first.")?,
            )
        };
        drop(state);
        let source = form.document.map(|(id, revision)| {
            let doc = self.session.get(id).context("The source PDF was closed. Open the output dialog again.")?;
            ensure!(doc.edit_generation() == revision, "The source PDF changed. Open the output dialog again to refresh the page ranges.");
            Snapshot::capture(&self.session, doc, form.kind)
        }).transpose()?;
        let open_files = self
            .session
            .docs()
            .iter()
            .filter_map(|doc| doc.path.as_deref())
            .map(PathBuf::from)
            .collect();
        let form = form.clone();
        let cancelled = {
            let mut state = form.state.borrow_mut();
            state.busy = true;
            state.cancelled.store(false, Ordering::Relaxed);
            state.cancelled.clone()
        };
        if let Some(dialog) = &mut self.dialog {
            dialog.error = None;
        }
        cx.notify();
        let image_options = match &plan.operation {
            Operation::Images(_, dpi, format) => Some((*format, *dpi as u32)),
            _ => None,
        };
        let task = cx
            .background_executor()
            .spawn(async move { run_output(plan, source, destination, open_files, &cancelled) });
        cx.spawn_in(w, async move |this, cx| {
            let result = task.await;
            form.state.borrow_mut().busy = false;
            let _ = cx.update(|w, cx| {
                this.update(cx, |this, cx| {
                    let current = this.is_current_output(&form);
                    match result {
                        Ok(CompletedOutput::Tab(name, bytes)) if current => {
                            match this.session.open_new(name, bytes) {
                                Ok(id) => {
                                    this.close_dialog(w, cx);
                                    this.switch(Some(id), cx);
                                }
                                Err(error) => this.error(error, w, cx),
                            }
                        }
                        Ok(CompletedOutput::Tab(..)) => {}
                        Ok(CompletedOutput::Disk { path, count }) => {
                            if current {
                                this.close_dialog(w, cx);
                                if form.kind == OutputKind::Split {
                                    this.split_setup = None;
                                    w.focus(&this.focus, cx);
                                }
                            }
                            this.message(
                                if count == 1 {
                                    format!("Saved {}", document::name(&path))
                                } else {
                                    format!("Saved {count} files in {}", document::name(&path))
                                },
                                cx,
                            );
                            let folder = if count == 1 {
                                path.parent()
                            } else {
                                Some(path.as_path())
                            };
                            let folder_changed = this.prefs.saving.record_folder(folder);
                            let options_changed = image_options.is_some_and(|(format, dpi)| {
                                this.prefs.saving.record_image(format, dpi)
                            });
                            if (folder_changed || options_changed)
                                && let Err(error) = this.prefs.persist()
                            {
                                eprintln!("Could not save the last export settings. {error}");
                            }
                            if form.export.is_some() && this.prefs.saving.reveal_export {
                                cx.reveal_path(&path);
                            }
                            this.last_output = Some(path);
                            this.notice_action = Some(Command::RevealOutput);
                        }
                        Err(error) if error.is::<OutputCancelled>() => {}
                        Err(error) if current || this.dialog.is_none() => this.error(error, w, cx),
                        Err(error) => {
                            this.message(format!("Couldn’t finish the output. {error:#}"), cx)
                        }
                    }
                    cx.notify();
                })
            });
        })
        .detach();
        Ok(())
    }

    pub(super) fn reveal_output(&self, cx: &App) -> Result<()> {
        let path = self
            .last_output
            .as_ref()
            .context("Save an export to see it in Finder.")?;
        ensure!(path.exists(), "The last output was moved or removed.");
        cx.reveal_path(path);
        Ok(())
    }
}

fn output_input(
    value: impl Into<SharedString>,
    w: &mut Window,
    cx: &mut Context<Editor>,
) -> Entity<InputState> {
    let state = cx.new(|cx| InputState::new(w, cx).default_value(value));
    cx.subscribe_in(&state, w, |this, _, event, w, cx| match event {
        InputEvent::Change => {
            if let Some(dialog) = &mut this.dialog
                && matches!(dialog.form, Form::Output(_))
            {
                dialog.error = None;
            }
            cx.notify();
        }
        InputEvent::PressEnter { .. } => this.dispatch(Command::Accept, w, cx),
        InputEvent::Focus | InputEvent::Blur => cx.notify(),
    })
    .detach();
    state
}

fn input_field(
    label: &'static str,
    state: &Entity<InputState>,
    colors: Colors,
    digits_only: bool,
) -> Div {
    col()
        .child(
            div()
                .text_size(px(13.))
                .font_weight(FontWeight::MEDIUM)
                .text_color(colors.fg)
                .child(label),
        )
        .child(
            ui::field(state, false, |input| {
                input.aria_label(label).when(digits_only, ui::numeric_input)
            })
            .m(px(-ui::FIELD_GUTTER))
            .mt(px(-4.)),
        )
}

fn output_button(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    glyph: &'static str,
    colors: Colors,
    cx: &Context<Editor>,
    action: impl Fn(&mut Editor, &mut Window, &mut Context<Editor>) + Clone + 'static,
) -> ui::Control {
    let label = label.into();
    let pointer_action = action.clone();
    ui::control(id, label.clone(), colors)
        .surface(colors.footer, Some(colors.line))
        .h(px(32.))
        .px(px(8.))
        .gap(px(6.))
        .child(icon(glyph, 14.))
        .child(label)
        .on_click(cx.listener(move |this, _, w, cx| pointer_action(this, w, cx)))
        .on_key_down(cx.listener(move |this, e: &KeyDownEvent, w, cx| {
            if matches!(e.keystroke.key.as_str(), "enter" | "space") {
                w.prevent_default();
                cx.stop_propagation();
                action(this, w, cx);
            }
        }))
}

fn parse_pages(value: &str, count: usize) -> Result<Vec<usize>> {
    if value.trim().eq_ignore_ascii_case("all") {
        ensure!(count > 0, "There are no pages to export.");
        Ok((0..count).collect())
    } else {
        document::pages(value, count)
    }
}

fn parse_count(value: &str, pages: usize) -> Result<usize> {
    value
        .trim()
        .parse()
        .ok()
        .filter(|count| (1..pages).contains(count))
        .with_context(|| {
            format!(
                "Enter a pages-per-file count between 1 and {}.",
                pages.saturating_sub(1)
            )
        })
}

fn custom_ranges(value: &str, pages: usize) -> Result<Vec<(usize, usize)>> {
    let mut ranges = Vec::new();
    let mut next = 1;
    for group in value.split(',') {
        let (from, to) = group.split_once('-').unwrap_or((group, group));
        let first = from.trim().parse::<usize>().ok();
        let last = to.trim().parse::<usize>().ok();
        ensure!(
            first == Some(next) && last.is_some_and(|end| (next..=pages).contains(&end)),
            "Use consecutive ranges from page 1 through {pages}, without gaps or overlaps."
        );
        let last = last.expect("validated page range");
        ranges.push((next, last));
        next = last.saturating_add(1);
    }
    ensure!(
        ranges.len() > 1 && next > pages,
        "Create at least two ranges and include every page through {pages}."
    );
    Ok(ranges)
}

fn safe_default_stem(stem: &str) -> String {
    let stem: String = stem
        .chars()
        .map(|c| {
            if c.is_control() || matches!(c, '/' | '\\' | ':' | '{' | '}') {
                ' '
            } else {
                c
            }
        })
        .collect();
    let stem = stem.trim().trim_matches('.');
    if stem.is_empty() {
        "Document".into()
    } else {
        stem.into()
    }
}

fn output_name(name: &str, ext: &str) -> Result<String> {
    let name = name.trim();
    ensure!(
        !matches!(name, "" | "." | "..")
            && !name
                .chars()
                .any(|c| c.is_control() || matches!(c, '/' | '\\' | ':' | '{' | '}')),
        "Enter a filename without slashes, colons or unrecognized patterns."
    );
    let has_extension = Path::new(name)
        .extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|given| given.eq_ignore_ascii_case(ext));
    let result = if has_extension {
        name.into()
    } else {
        format!("{name}.{ext}")
    };
    ensure!(
        result.len() <= 255,
        "Shorten the filename to 255 bytes or less."
    );
    Ok(result)
}

type EditingJob = Box<dyn FnOnce() -> Result<(Session, DocId), baya_pdf_engine::EditError> + Send>;

enum Snapshot {
    Edit(EditingJob),
    Render(ExportSource),
}

impl Snapshot {
    fn capture(session: &Session, doc: &Document, kind: OutputKind) -> Result<Self> {
        if matches!(
            kind,
            OutputKind::SaveAs | OutputKind::Images | OutputKind::Text
        ) {
            doc.check_copying()?;
            return Ok(Self::Render(doc.export_source()));
        }
        if kind == OutputKind::StaticCopy {
            ensure!(
                !doc.is_signed(),
                "This PDF has a digital signature. Keep the signed file intact."
            );
        }
        Ok(Self::Edit(Box::new(session.output_copy_job(doc.id)?)))
    }

    fn for_editing(self) -> Result<(Session, DocId)> {
        let Self::Edit(open) = self else {
            anyhow::bail!("Couldn’t prepare the PDF output.");
        };
        Ok(open()?)
    }

    fn for_rendering(self) -> Result<Exporter> {
        let Self::Render(source) = self else {
            anyhow::bail!("Couldn’t prepare the page render.");
        };
        Ok(Exporter::from_source(source))
    }
}

enum CompletedOutput {
    Tab(String, Arc<Vec<u8>>),
    Disk { path: PathBuf, count: usize },
}

#[derive(Debug)]
struct OutputCancelled;

impl std::fmt::Display for OutputCancelled {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("The output was cancelled.")
    }
}

impl std::error::Error for OutputCancelled {}

fn run_output(
    plan: Plan,
    source: Option<Snapshot>,
    destination: Option<PathBuf>,
    open_files: Vec<PathBuf>,
    cancelled: &AtomicBool,
) -> Result<CompletedOutput> {
    let check_cancelled = || {
        ensure!(!cancelled.load(Ordering::Relaxed), OutputCancelled);
        Ok::<_, anyhow::Error>(())
    };
    check_cancelled()?;
    let Plan { operation, files } = plan;
    if let Some(destination) = destination {
        if let Operation::Split(split, pattern) = operation {
            return split.run(
                source.context("The source PDF was closed.")?,
                &destination,
                &pattern,
                open_files,
                check_cancelled,
            );
        }
        let mut writer = StagedOutput::new(&destination, &files, &open_files)?;
        let source = source.context("The source PDF was closed.")?;
        match operation {
            Operation::Split(..) => unreachable!("split output stages its own files"),
            Operation::Extract(pages) => {
                let (session, id) = source.for_editing()?;
                let bytes = session.extract(id, &pages)?;
                writer.stage(&bytes)?;
            }
            Operation::Images(pages, dpi, format) => {
                let mut exporter = source.for_rendering()?;
                for page in pages {
                    check_cancelled()?;
                    let bytes = exporter
                        .image(page, dpi, format)
                        .map_err(anyhow::Error::msg)?;
                    writer.stage(&bytes)?;
                }
            }
            Operation::Text(pages) => {
                let mut exporter = source.for_rendering()?;
                writer.stage_with(|file| {
                    let mut has_text = false;
                    for page in pages {
                        check_cancelled()?;
                        let text = exporter.text(page).map_err(anyhow::Error::msg)?;
                        has_text |= !text.trim().is_empty();
                        file.write_all(text.as_bytes())?;
                        file.write_all(b"\n\n")?;
                    }
                    ensure!(has_text, "The selected pages have no selectable text.");
                    Ok(())
                })?;
            }
            Operation::StaticCopy => {
                let (mut session, id) = source.for_editing()?;
                session.apply(
                    id,
                    Edit::Flatten {
                        comments: true,
                        fields: true,
                    },
                )?;
                let bytes = session.save_full_bytes(id)?;
                session.check_save(id, &bytes)?;
                writer.stage(&bytes)?;
            }
        }
        check_cancelled()?;
        return writer.finish();
    }
    let name = files
        .into_iter()
        .next()
        .context("No output file was selected.")?
        .name;
    let bytes = match operation {
        Operation::Extract(pages) => {
            let (session, id) = source
                .context("The source PDF was closed.")?
                .for_editing()?;
            session.extract(id, &pages)?
        }
        _ => anyhow::bail!("Choose an output folder first."),
    };
    check_cancelled()?;
    Ok(CompletedOutput::Tab(name, bytes))
}

// Staging avoids leaving a half-exported set when PDF rendering or encoding
// fails. Persist without replacing a file someone creates while we work.
struct StagedOutput {
    folder: PathBuf,
    destinations: Vec<PathBuf>,
    names: BTreeSet<String>,
    staged: Vec<TempPath>,
}

impl StagedOutput {
    fn new(folder: &Path, files: &[OutputFile], open_files: &[PathBuf]) -> Result<Self> {
        let folder = folder
            .canonicalize()
            .context("The output folder is no longer available.")?;
        ensure!(folder.is_dir(), "Choose an output folder.");
        let mut output = Self {
            folder,
            destinations: Vec::new(),
            names: BTreeSet::new(),
            staged: Vec::new(),
        };
        output.add_files(files, open_files)?;
        Ok(output)
    }

    fn add_files(&mut self, files: &[OutputFile], open_files: &[PathBuf]) -> Result<()> {
        let folder = &self.folder;
        let open_files: BTreeSet<_> = open_files
            .iter()
            .filter_map(|p| {
                let dir = p.parent()?.canonicalize().ok()?;
                Some(dir.join(p.file_name()?))
            })
            .collect();
        let destinations = files
            .iter()
            .map(|file| {
                ensure!(
                    self.names.insert(file.name.to_lowercase()),
                    "More than one output is named {}. Include the source name or page numbers in the filename pattern.",
                    file.name
                );
                let path = folder.join(&file.name);
                ensure!(
                    !open_files.contains(&path),
                    "Choose a different filename from the open document {}.",
                    file.name
                );
                match path.symlink_metadata() {
                    Ok(_) => anyhow::bail!(
                        "{} already exists. Change the filename or choose a different folder.",
                        file.name
                    ),
                    Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(path),
                    Err(error) => {
                        Err(error).with_context(|| format!("Couldn’t check {}", file.name))
                    }
                }
            })
            .collect::<Result<Vec<_>>>()?;
        ensure!(!destinations.is_empty(), "There are no files to save.");
        self.destinations.extend(destinations);
        Ok(())
    }

    fn stage(&mut self, bytes: &[u8]) -> Result<()> {
        self.stage_with(|file| Ok(file.write_all(bytes)?))
    }

    fn stage_with(&mut self, write: impl FnOnce(&mut NamedTempFile) -> Result<()>) -> Result<()> {
        let dest = self
            .destinations
            .get(self.staged.len())
            .context("More files were generated than expected.")?;
        let mut file = NamedTempFile::new_in(&self.folder)
            .with_context(|| format!("Couldn’t create {} in this folder", document::name(dest)))?;
        write(&mut file)?;
        file.as_file().sync_all()?;
        self.staged.push(file.into_temp_path());
        Ok(())
    }

    fn finish(self) -> Result<CompletedOutput> {
        let count = self.destinations.len();
        ensure!(
            count == self.staged.len(),
            "Fewer files were generated than expected."
        );
        let path = if count == 1 {
            self.destinations[0].clone()
        } else {
            self.folder.clone()
        };
        for (written, (file, path)) in self.staged.into_iter().zip(self.destinations).enumerate() {
            file.persist_noclobber(&path).with_context(|| {
                let name = document::name(&path);
                if written == 0 {
                    format!("Couldn’t save {name}. Choose a new filename or folder and try again.")
                } else {
                    format!(
                        "Saved {written} of {count} files to {}. Couldn’t write {name}. The saved files are available in that folder.",
                        self.folder.display(),
                    )
                }
            })?;
        }
        Ok(CompletedOutput::Disk { path, count })
    }
}

#[cfg(test)]
mod tests {
    use super::{
        CompletedOutput, Operation, OutputFile, Plan, Snapshot, StagedOutput, output_name,
        parse_count, parse_pages, run_output,
    };
    use crate::document;
    use anyhow::Result;
    use baya_pdf_engine::{SplitBy, split_ranges};
    use std::fs;
    use std::sync::atomic::AtomicBool;

    fn file(name: impl Into<String>) -> OutputFile {
        OutputFile {
            name: name.into(),
            detail: String::new(),
        }
    }

    fn source(pages: usize, kind: super::OutputKind) -> Result<Snapshot> {
        let mut session = document::session();
        let pdf = session.create_blank(612., 792., pages)?;
        let id = session.open_new("Source.pdf", pdf)?;
        let doc = session.get(id).unwrap();
        Snapshot::capture(&session, doc, kind)
    }

    #[test]
    fn ranges_support_single_and_partial_parts() -> Result<()> {
        assert_eq!(parse_count(" 3 ", 7).unwrap(), 3);
        assert!(parse_count("7", 7).is_err());
        assert!(parse_count("0", 7).is_err());
        assert_eq!(
            split_ranges(7, &SplitBy::PageCount(3)),
            vec![0..3, 3..6, 6..7]
        );
        assert_eq!(parse_pages("3, 1-2", 3).unwrap(), vec![2, 0, 1]);
        assert_eq!(parse_pages("All", 3).unwrap(), vec![0, 1, 2]);
        assert_eq!(
            super::custom_ranges("1-2, 3, 4-6", 6)?,
            vec![(1, 2), (3, 3), (4, 6)]
        );
        assert!(super::custom_ranges("1-2, 4-6", 6).is_err());
        assert!(super::custom_ranges("1-2, 2-6", 6).is_err());
        assert!(super::custom_ranges("1-2, 3-5", 6).is_err());
        assert!(super::custom_ranges("1-6", 6).is_err());
        Ok(())
    }

    #[test]
    fn validates_filenames_and_refuses_overwrites_during_commit() -> Result<()> {
        assert!(output_name("../outside", "pdf").is_err());
        assert!(output_name("trail {typo}", "pdf").is_err());
        assert_eq!(output_name("trail.PDF", "pdf")?, "trail.PDF");
        let folder = tempfile::tempdir()?;
        let path = folder.path().join("trail.pdf");
        let files = [file("trail.pdf")];
        assert!(StagedOutput::new(folder.path(), &files, std::slice::from_ref(&path)).is_err());
        let mut writer = StagedOutput::new(folder.path(), &files, &[])?;
        writer.stage(b"new output")?;
        fs::write(&path, b"other data")?;
        assert!(writer.finish().is_err());
        assert_eq!(fs::read(&path)?, b"other data");
        assert!(StagedOutput::new(folder.path(), &files, &[]).is_err());
        Ok(())
    }

    #[test]
    fn splitting_21_pages_writes_21_independent_pdf_files() -> Result<()> {
        let folder = tempfile::tempdir()?;
        let files = (1..=21).map(|n| file(format!("Part {n}.pdf"))).collect();
        let output = run_output(
            Plan {
                operation: Operation::Split(
                    super::split::SplitPlan::page_count("Test.pdf", 1),
                    "Part {part}".into(),
                ),
                files,
            },
            Some(source(21, super::OutputKind::Split)?),
            Some(folder.path().to_path_buf()),
            vec![],
            &AtomicBool::new(false),
        )?;
        let CompletedOutput::Disk { path, count } = output else {
            panic!("expected saved files")
        };
        assert_eq!(count, 21);
        let session = document::session();
        for i in 1..=21 {
            let bytes = std::sync::Arc::new(fs::read(path.join(format!("Part {i}.pdf")))?);
            assert_eq!(session.page_count_of("Part.pdf", &bytes)?, 1);
        }
        Ok(())
    }

    #[test]
    fn whitespace_only_text_leaves_no_staged_files() -> Result<()> {
        let folder = tempfile::tempdir()?;
        let output = run_output(
            Plan {
                operation: Operation::Text(vec![0, 0]),
                files: vec![file("Empty.txt")],
            },
            Some(source(1, super::OutputKind::Text)?),
            Some(folder.path().to_path_buf()),
            vec![],
            &AtomicBool::new(false),
        );
        assert!(matches!(output, Err(error) if error.to_string().contains("no selectable text")));
        assert!(folder.path().read_dir()?.next().is_none());
        Ok(())
    }

    #[test]
    fn staged_text_keeps_repeated_pages_and_separators() -> Result<()> {
        let folder = tempfile::tempdir()?;
        let mut session = document::session();
        let pdf = session.create_from_text("Greeting", "Hello")?;
        let id = session.open_new("Greeting.pdf", pdf)?;
        let snapshot =
            Snapshot::capture(&session, session.get(id).unwrap(), super::OutputKind::Text)?;
        run_output(
            Plan {
                operation: Operation::Text(vec![0, 0]),
                files: vec![file("Greeting.txt")],
            },
            Some(snapshot),
            Some(folder.path().to_path_buf()),
            vec![],
            &AtomicBool::new(false),
        )?;
        assert_eq!(
            fs::read_to_string(folder.path().join("Greeting.txt"))?,
            "Hello\n\nHello\n\n"
        );
        Ok(())
    }

    #[test]
    fn png_export_honors_resolution() -> Result<()> {
        let folder = tempfile::tempdir()?;
        run_output(
            Plan {
                operation: Operation::Images(vec![0, 1], 72., super::ImageFormat::Png),
                files: vec![file("1.png"), file("2.png")],
            },
            Some(source(2, super::OutputKind::Images)?),
            Some(folder.path().to_path_buf()),
            vec![],
            &AtomicBool::new(false),
        )?;
        for n in 1..=2 {
            assert_eq!(
                image::image_dimensions(folder.path().join(format!("{n}.png")))?,
                (612, 792)
            );
        }
        Ok(())
    }

    #[test]
    fn static_copy_preserves_source_fields_and_open_password() -> Result<()> {
        use baya_pdf_engine::{Edit, FieldValue, Protection};
        use std::sync::Arc;

        let mut session = document::session();
        let id = session.open_new("Source.pdf", Arc::new(document::GUIDE.to_vec()))?;
        let name = session.get(id).unwrap().info.fields[0].name.clone();
        session.apply(
            id,
            Edit::SetFieldValue {
                name,
                value: FieldValue::Text("Mira".into()),
            },
        )?;
        session.apply(
            id,
            Edit::Protect(Protection {
                open_password: Some("sample-password".into()),
                ..Default::default()
            }),
        )?;
        let doc = session.get(id).unwrap();
        let original = doc.bytes.clone();
        let snapshot = Snapshot::capture(&session, doc, super::OutputKind::StaticCopy)?;
        let folder = tempfile::tempdir()?;
        run_output(
            Plan {
                operation: Operation::StaticCopy,
                files: vec![file("Flattened.pdf")],
            },
            Some(snapshot),
            Some(folder.path().to_path_buf()),
            vec![],
            &AtomicBool::new(false),
        )?;
        let flat = Arc::new(fs::read(folder.path().join("Flattened.pdf"))?);
        let mut verify = document::session();
        assert!(
            verify
                .open("Flattened.pdf", None, flat.clone(), None)
                .is_err()
        );
        let flat_id = verify.open("Flattened.pdf", None, flat, Some("sample-password"))?;
        let saved = verify.get(flat_id).unwrap();
        assert!(saved.info.fields.is_empty());
        let source = session.get(id).unwrap();
        assert!(source.info.encrypted);
        assert_eq!(source.info.fields[0].value.as_deref(), Some("Mira"));
        assert!(Arc::ptr_eq(&original, &source.bytes));
        Ok(())
    }

    #[test]
    fn extraction_respects_requested_page_order() -> Result<()> {
        let mut session = document::session();
        let sources = [
            ("Right.pdf".into(), session.create_blank(600., 700., 1)?),
            ("Left.pdf".into(), session.create_blank(500., 700., 1)?),
        ];
        let bytes = session.combine(&sources)?;
        let id = session.open_new("Source.pdf", bytes)?;
        let doc = session.get(id).unwrap();
        let extract = run_output(
            Plan {
                operation: Operation::Extract(vec![1, 0]),
                files: vec![file("Extracted.pdf")],
            },
            Some(Snapshot::capture(
                &session,
                doc,
                super::OutputKind::Extract,
            )?),
            None,
            vec![],
            &AtomicBool::new(false),
        )?;
        let CompletedOutput::Tab(name, bytes) = extract else {
            panic!("expected a new tab")
        };
        let extracted = session.open_new(name, bytes)?;
        let doc = session.get(extracted).unwrap();
        assert_eq!(doc.info.pages[0].width, 500.);
        assert_eq!(doc.info.pages[1].width, 600.);
        Ok(())
    }

    #[test]
    fn legacy_encryption_preserves_owner_rights_without_disclosing_credentials() -> Result<()> {
        use baya_pdf_engine::{Algorithm, Edit, Protection};
        let mut session = document::session();
        let id = session.open_new("Source.pdf", session.create_blank(612., 792., 2)?)?;
        session.apply(
            id,
            Edit::Protect(Protection {
                open_password: Some("open-secret".into()),
                permissions_password: Some("owner-secret".into()),
                algorithm: Algorithm::Aes128,
                ..Default::default()
            }),
        )?;
        let bytes = session.save_bytes(id)?;
        let source = session.open("Source.pdf", None, bytes.clone(), Some("owner-secret"))?;
        let user = session.open("Source.pdf", None, bytes, Some("open-secret"))?;
        let (detached_owner, owned) = session.output_copy_job(source)?()?;
        let (detached_user, restricted) = session.output_copy_job(user)?()?;
        assert!(detached_owner.extract(owned, &[0]).is_ok());
        assert!(detached_user.extract(restricted, &[0]).is_err());
        Ok(())
    }

    #[test]
    fn cancelling_an_export_creates_no_files() -> Result<()> {
        let folder = tempfile::tempdir()?;
        let output = run_output(
            Plan {
                operation: Operation::Split(
                    super::split::SplitPlan::page_count("Test.pdf", 1),
                    "Part {part}".into(),
                ),
                files: vec![file("Part 1.pdf"), file("Part 2.pdf")],
            },
            Some(source(2, super::OutputKind::Split)?),
            Some(folder.path().to_path_buf()),
            vec![],
            &AtomicBool::new(true),
        );
        assert!(matches!(output, Err(error) if error.is::<super::OutputCancelled>()));
        assert!(folder.path().read_dir()?.next().is_none());
        Ok(())
    }

    #[gpui::test]
    fn split_dialog_cancels_folder_picker_then_saves_without_opening_tabs(
        cx: &mut gpui::TestAppContext,
    ) {
        use crate::{Command, Editor, Form, Preferences, Root};
        use gpui::{AppContext as _, VisualTestContext, px, size};
        use std::sync::Arc;

        cx.update(gpui_component::init);
        let mut editor = None;
        let window = cx.open_window(size(px(800.), px(540.)), |w, cx| {
            let entity = cx.new(|cx| {
                let mut editor = Editor::new(vec![], Preferences::default(), w, cx);
                let bytes = editor.session.create_blank(612., 792., 3).unwrap();
                let id = editor
                    .session
                    .open_new("Original.pdf", Arc::clone(&bytes))
                    .unwrap();
                editor.switch(Some(id), cx);
                editor
            });
            editor = Some(entity.clone());
            Root::new(entity, w, cx)
        });
        let editor = editor.unwrap();
        let mut view = VisualTestContext::from_window(window.into(), cx);
        let (form, doc) = view.update(|w, cx| {
            editor.update(cx, |editor, cx| {
                editor.dispatch(Command::Split, w, cx);
                assert!(editor.grid && editor.dialog.is_none());
                editor.show_split_options(false, false, w, cx);
                let Form::Output(form) = &editor.dialog.as_ref().unwrap().form else {
                    panic!("split opens an output dialog")
                };
                let form = form.clone();
                let doc = editor.id().unwrap();
                editor.choose_output_folder(form.clone(), false, w, cx);
                (form, doc)
            })
        });
        assert!(cx.did_prompt_for_paths());
        cx.simulate_path_prompt_response(|options| {
            assert!(options.directories);
            assert!(!options.files);
            None
        });
        view.run_until_parked();
        assert!(form.state.borrow().folder.is_none());
        assert!(!form.state.borrow().choosing_folder);

        let folder = tempfile::tempdir().unwrap();
        view.update(|w, cx| {
            editor.update(cx, |editor, cx| {
                editor.choose_output_folder(form.clone(), false, w, cx)
            })
        });
        cx.simulate_path_prompt_response(|_| Some(vec![folder.path().to_path_buf()]));
        view.run_until_parked();
        assert_eq!(form.state.borrow().folder.as_deref(), Some(folder.path()));
        view.update(|w, cx| {
            editor.update(cx, |editor, cx| editor.dispatch(Command::Accept, w, cx))
        });
        view.run_until_parked();
        view.update(|_, cx| {
            let editor = editor.read(cx);
            assert!(editor.dialog.is_none());
            assert_eq!(editor.id().unwrap(), doc);
            assert_eq!(
                editor.last_output.as_deref(),
                Some(folder.path().canonicalize().unwrap().as_path())
            );
        });
        assert_eq!(folder.path().read_dir().unwrap().count(), 3);
    }
}
