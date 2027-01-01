//! Desktop output plans. Keep file selection, previews and commits separate so
//! closing a picker cannot create tabs or write files.
mod view;
use super::*;
use crate::saving::ImageSettings as _;
use skaf_pdf_engine::export::ImageFormat;
use std::{cell::RefCell, path::Path, sync::atomic::AtomicBool};
pub(crate) mod autofill;
mod plan;
mod publish;
mod worker;
use plan::{
    Operation, OutputFile, Plan, custom_ranges, output_name, parse_count, parse_pages,
    safe_default_stem,
};
use publish::StagedOutput;
use worker::{
    CompletedOutput, ImageDestination, OutputCancelled, Snapshot, run_output, run_single_image,
};

mod export;
use export::ExportOptions;
pub(super) mod extract;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum OutputKind {
    Split,
    Extract,
    Images,
    Text,
    StaticCopy,
}

mod split;
mod split_plan;
pub(crate) use split::SplitSetup;
use split_plan::SplitPlan;

#[derive(Default)]
struct OutputSession {
    folder: Option<PathBuf>,
    phase: OutputPhase,
}

#[derive(Default)]
enum OutputPhase {
    #[default]
    Ready,
    ChoosingFolder,
    ChoosingFile,
    ConfirmingReplacement,
    Writing {
        cancelled: Arc<AtomicBool>,
    },
}

impl OutputSession {
    fn ready(&self) -> bool {
        matches!(self.phase, OutputPhase::Ready)
    }

    fn choosing_destination(&self) -> bool {
        matches!(
            self.phase,
            OutputPhase::ChoosingFolder
                | OutputPhase::ChoosingFile
                | OutputPhase::ConfirmingReplacement
        )
    }

    fn busy(&self) -> bool {
        matches!(self.phase, OutputPhase::Writing { .. })
    }

    fn start_writing(&mut self) -> Arc<AtomicBool> {
        let cancelled = Arc::new(AtomicBool::new(false));
        self.phase = OutputPhase::Writing {
            cancelled: cancelled.clone(),
        };
        cancelled
    }

    fn cancel(&self) {
        if let OutputPhase::Writing { cancelled } = &self.phase {
            cancelled.store(true, Ordering::Relaxed);
        }
    }
}

#[derive(Clone)]
enum OutputRoute {
    Split {
        plan: SplitPlan,
        intent: SplitIntent,
    },
    Extract(Entity<InputState>),
    Images(Box<ExportOptions>),
    Text(Box<ExportOptions>),
    StaticCopy,
}

#[derive(Clone, Copy)]
enum SplitIntent {
    Configure,
    Write,
}

#[derive(Clone)]
pub(super) struct OutputForm {
    route: OutputRoute,
    document: Option<(DocId, u64)>,
    page_count: usize,
    encrypted: bool,
    name: Entity<InputState>,
    state: Rc<RefCell<OutputSession>>,
}

impl OutputForm {
    fn kind(&self) -> OutputKind {
        match self.route {
            OutputRoute::Split { .. } => OutputKind::Split,
            OutputRoute::Extract(_) => OutputKind::Extract,
            OutputRoute::Images(_) => OutputKind::Images,
            OutputRoute::Text(_) => OutputKind::Text,
            OutputRoute::StaticCopy => OutputKind::StaticCopy,
        }
    }

    fn export(&self) -> Option<&ExportOptions> {
        match &self.route {
            OutputRoute::Images(options) | OutputRoute::Text(options) => Some(options),
            _ => None,
        }
    }

    fn configures_split(&self) -> bool {
        matches!(
            self.route,
            OutputRoute::Split {
                intent: SplitIntent::Configure,
                ..
            }
        )
    }

    pub(crate) fn has_page_export(&self) -> bool {
        self.export().is_some()
    }

    pub(super) fn cancel(&self) {
        self.state.borrow().cancel();
    }

    pub(super) fn title(&self) -> &'static str {
        match self.kind() {
            OutputKind::Split if self.configures_split() => "Output options",
            OutputKind::Split => "Save split files",
            OutputKind::Extract => "Extract pages",
            OutputKind::Images => "Export pages as images",
            OutputKind::Text => "Export plain text",
            OutputKind::StaticCopy => "Save flattened copy",
        }
    }

    pub(super) fn action(&self) -> &'static str {
        match self.kind() {
            OutputKind::Split if self.configures_split() => "Done",
            OutputKind::Split if matches!(&self.route, OutputRoute::Split { plan, .. } if plan.is_manual()) => {
                "Save"
            }
            OutputKind::Split => "Split",
            OutputKind::Images | OutputKind::Text => "Export…",
            OutputKind::Extract | OutputKind::StaticCopy => "Save PDF",
        }
    }

    fn name_label(&self) -> &'static str {
        if self.kind() == OutputKind::Split {
            "Filename pattern"
        } else {
            "Filename"
        }
    }

    fn plan(&self, cx: &App, in_tab: bool) -> Result<Plan> {
        let pattern = self.name.read(cx).value();
        let plan = match &self.route {
            OutputRoute::Split { plan, .. } => {
                Plan::split(plan.clone(), &pattern, self.page_count)?
            }
            OutputRoute::Extract(range) => {
                Plan::extract(&range.read(cx).value(), &pattern, self.page_count)?
            }
            OutputRoute::Images(options) | OutputRoute::Text(options) => {
                options.plan(&pattern, self.page_count, cx)?
            }
            OutputRoute::StaticCopy => Plan::static_copy(&pattern, self.page_count)?,
        };
        plan.validate(in_tab)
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
        let (route, name) = match kind {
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
                (
                    OutputRoute::Extract(output_input(pages, window, cx)),
                    format!("{stem} extracted"),
                )
            }
            OutputKind::Images | OutputKind::Text => {
                doc.check_copying()?;
                let (format, name) = if kind == OutputKind::Images {
                    (
                        plan::Format::Image(self.prefs.saving.format()),
                        format!("{stem} page {{page}}"),
                    )
                } else {
                    (plan::Format::Text, stem)
                };
                let options = Box::new(ExportOptions::new(
                    format,
                    self.page(),
                    &self.prefs.saving,
                    &name,
                    window,
                    cx,
                ));
                let route = if kind == OutputKind::Images {
                    OutputRoute::Images(options)
                } else {
                    OutputRoute::Text(options)
                };
                (route, name)
            }
            OutputKind::StaticCopy => (OutputRoute::StaticCopy, format!("{stem} flattened")),
        };
        let document = Some((doc.id, doc.edit_generation()));
        let encrypted = doc.info.encrypted;
        let folder = self.prefs.saving.folder(doc.path.as_deref().map(Path::new));
        let form = OutputForm {
            route,
            document,
            page_count,
            encrypted,
            name: output_input(name, window, cx),
            state: Rc::new(RefCell::new(OutputSession {
                folder,
                ..Default::default()
            })),
        };
        self.show(Form::Output(form), window, cx);
        Ok(())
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
            if !state.ready() {
                return;
            }
            state.phase = OutputPhase::ChoosingFolder;
        }
        let chosen = if form.kind() == OutputKind::Images {
            file_picker::choose_folder(window, cx, &self.image_output_directory(&form))
        } else {
            let answer = cx.prompt_for_paths(PathPromptOptions {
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
            cx.spawn(async move |_, _| {
                Ok(answer
                    .await
                    .unwrap_or(Ok(None))?
                    .and_then(|paths| paths.into_iter().next()))
            })
        };
        cx.spawn_in(window, async move |this, cx| {
            let answer = chosen.await;
            form.state.borrow_mut().phase = OutputPhase::Ready;
            let _ = cx.update(|w, cx| {
                this.update(cx, |editor, cx| {
                    if !editor.is_current_output(&form) {
                        return;
                    }
                    match answer {
                        Ok(Some(path)) => {
                            form.state.borrow_mut().folder = Some(path);
                            if let Some(dialog) = editor.dialog.as_mut() {
                                dialog.error = None;
                            }
                            if export_immediately
                                && let Err(error) = editor.start_output(&form, false, w, cx)
                            {
                                editor.error(error, w, cx);
                            }
                        }
                        Err(error) => editor.error(error, w, cx),
                        Ok(None) => {}
                    }
                    cx.notify();
                })
            });
        })
        .detach();
    }

    fn image_output_directory(&self, form: &OutputForm) -> PathBuf {
        form.state
            .borrow()
            .folder
            .clone()
            .or_else(|| {
                let doc = self.workspace.primary.session.get(form.document?.0)?;
                Path::new(doc.path.as_deref()?).parent().map(PathBuf::from)
            })
            .or_else(dirs::document_dir)
            .unwrap_or_default()
    }

    fn save_single_image(
        &mut self,
        form: OutputForm,
        name: &str,
        format: ImageFormat,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let directory = self.image_output_directory(&form);
        {
            let mut state = form.state.borrow_mut();
            if !state.ready() {
                return;
            }
            state.phase = OutputPhase::ChoosingFile;
        }
        let chosen = file_picker::save(window, cx, &directory, name);
        let background = cx.background_executor().clone();
        cx.notify();
        cx.spawn_in(window, async move |this, cx| {
            let selected: Result<Option<ImageDestination>> = async {
                let Some(path) = chosen.await? else {
                    return Ok(None);
                };
                let path = image_save_path(path, format)?;
                let checked = path.clone();
                let replacement = background
                    .spawn(
                        async move { skaf_docs::SaveReplacement::prepare_regular_file(&checked) },
                    )
                    .await?;
                if replacement.is_some() {
                    form.state.borrow_mut().phase = OutputPhase::ConfirmingReplacement;
                    let confirmation = cx.update(|w, cx| {
                        let active = this
                            .upgrade()
                            .is_some_and(|editor| editor.read(cx).is_current_output(&form));
                        active.then(|| file_picker::confirm_replace(w, cx, &path))
                    })?;
                    let Some(confirmation) = confirmation else {
                        return Ok(None);
                    };
                    if !confirmation.await {
                        return Ok(None);
                    }
                }
                Ok(Some(ImageDestination { path, replacement }))
            }
            .await;
            form.state.borrow_mut().phase = OutputPhase::Ready;
            let _ = cx.update(|w, cx| {
                this.update(cx, |editor, cx| {
                    if !editor.is_current_output(&form) {
                        return;
                    }
                    let result = selected.and_then(|destination| {
                        if let Some(destination) = destination {
                            editor.start_output_to(&form, false, Some(destination), w, cx)?;
                        }
                        Ok(())
                    });
                    if let Err(error) = result {
                        editor.error(error, w, cx);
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
        if form.export().is_some() {
            // Enter in a field must respect the same live validation as the button.
            if let Ok(plan) = form.plan(cx, false) {
                if let Operation::Images(_, _, format) = plan.operation
                    && let [file] = plan.files.as_slice()
                {
                    self.save_single_image(form, &file.name, format, w, cx);
                    return Ok(());
                }
                if form.state.borrow().folder.is_some() {
                    return self.start_output(&form, false, w, cx);
                }
                self.choose_output_folder(form, true, w, cx);
            }
            return Ok(());
        }
        if form.configures_split() {
            form.plan(cx, false)?;
            let setup = self.split_setup_mut().context("Open Split PDF again.")?;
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
        self.start_output_to(form, in_tab, None, w, cx)
    }

    fn start_output_to(
        &mut self,
        form: &OutputForm,
        in_tab: bool,
        single: Option<ImageDestination>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<()> {
        let state = form.state.borrow();
        if !state.ready() {
            return Ok(());
        }
        let plan = form.plan(cx, in_tab)?;
        let destination = if in_tab || single.is_some() {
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
            let doc = self.workspace.primary.session.get(id).context("The source PDF was closed. Open the output dialog again.")?;
            ensure!(doc.edit_generation() == revision, "The source PDF changed. Open the output dialog again to refresh the page ranges.");
            Snapshot::capture(&self.workspace.primary.session, doc, form.kind())
        }).transpose()?;
        let open_files: Vec<_> = self
            .workspace
            .primary
            .session
            .docs()
            .iter()
            .filter_map(|doc| doc.path.as_deref())
            .map(PathBuf::from)
            .collect();
        let form = form.clone();
        let cancelled = form.state.borrow_mut().start_writing();
        if let Some(dialog) = self.dialog.as_mut() {
            dialog.error = None;
        }
        cx.notify();
        let image_options = match &plan.operation {
            Operation::Images(_, dpi, format) => Some((*format, *dpi as u32)),
            _ => None,
        };
        let task = cx.background_executor().spawn(async move {
            if let Some(single) = single {
                run_single_image(
                    plan,
                    source.context("The source PDF was closed.")?,
                    single,
                    &open_files,
                    &cancelled,
                )
            } else {
                run_output(plan, source, destination, open_files, &cancelled)
            }
        });
        cx.spawn_in(w, async move |this, cx| {
            let result = task.await;
            form.state.borrow_mut().phase = OutputPhase::Ready;
            let _ = cx.update(|w, cx| {
                this.update(cx, |this, cx| {
                    this.complete_output(&form, result, image_options, w, cx);
                    cx.notify();
                })
            });
        })
        .detach();
        Ok(())
    }

    fn complete_output(
        &mut self,
        form: &OutputForm,
        result: Result<CompletedOutput>,
        image_options: Option<(ImageFormat, u32)>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let current = self.is_current_output(form);
        match result {
            Ok(CompletedOutput::Tab(name, bytes)) if current => {
                match self.workspace.primary.session.open_new(name, bytes) {
                    Ok(id) => {
                        self.close_dialog(w, cx);
                        self.switch(Some(id), cx);
                    }
                    Err(error) => self.error(error, w, cx),
                }
            }
            Ok(CompletedOutput::Tab(..)) => {}
            Ok(CompletedOutput::Disk { path, count }) => {
                if current {
                    self.close_dialog(w, cx);
                    if form.kind() == OutputKind::Split {
                        self.close_split_setup();
                        w.focus(&self.focus, cx);
                    }
                }
                self.message(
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
                let folder_changed = self.prefs.saving.record_folder(folder);
                let options_changed = image_options
                    .is_some_and(|(format, dpi)| self.prefs.saving.record_image(format, dpi));
                if (folder_changed || options_changed)
                    && let Err(error) = self.prefs.persist()
                {
                    eprintln!("Could not save the last export settings. {error}");
                }
                if form.export().is_some() && self.prefs.saving.reveal_export {
                    cx.reveal_path(&path);
                }
                self.notices.last_output = Some(path);
                self.notices.set_action(Command::RevealOutput);
            }
            Err(error) => self.report_output_failure(error, current, w, cx),
        }
    }

    fn report_output_failure(
        &mut self,
        error: anyhow::Error,
        current: bool,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if error.is::<OutputCancelled>() {
            return;
        }
        if current || self.dialog.is_none() {
            self.error(error, w, cx);
        } else {
            self.message(format!("Couldn’t finish the output. {error:#}"), cx);
        }
    }

    pub(super) fn reveal_output(&self, cx: &App) -> Result<()> {
        let path = self
            .notices
            .last_output
            .as_ref()
            .context("Save an export to see it in Finder.")?;
        ensure!(path.exists(), "The last output was moved or removed.");
        cx.reveal_path(path);
        Ok(())
    }
}

fn image_save_path(mut path: PathBuf, format: ImageFormat) -> Result<PathBuf> {
    ensure!(path.file_name().is_some(), "Enter an image filename.");
    if path.extension().is_none() {
        path.set_extension(format.extension());
    }
    let valid = path
        .extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| {
            ext.eq_ignore_ascii_case(format.extension())
                || (format.label() == "JPEG" && ext.eq_ignore_ascii_case("jpeg"))
                || (format.label() == "TIFF" && ext.eq_ignore_ascii_case("tiff"))
        });
    ensure!(
        valid,
        "Use a .{} filename for {} export.",
        format.extension(),
        format.label()
    );
    Ok(path)
}

fn output_input(
    value: impl Into<SharedString>,
    w: &mut Window,
    cx: &mut Context<Editor>,
) -> Entity<InputState> {
    let state = cx.new(|cx| InputState::new(w, cx).default_value(value));
    cx.subscribe_in(&state, w, |this, _, event, w, cx| match event {
        InputEvent::Change => {
            if let Some(dialog) = this.dialog.as_mut()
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

fn input_field(label: &'static str, state: &Entity<InputState>, colors: Colors) -> Div {
    labeled_input(
        label,
        colors,
        ::ui::field(state, false, |input| input.aria_label(label)),
    )
}

fn labeled_input(label: &'static str, colors: Colors, field: Div) -> Div {
    col()
        .child(
            div()
                .text_size(px(13.))
                .font_weight(FontWeight::MEDIUM)
                .text_color(colors.fg)
                .child(label),
        )
        .child(field.m(px(-::ui::FIELD_GUTTER)).mt(px(-4.)))
}

fn output_button(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    glyph: &'static str,
    colors: Colors,
    cx: &Context<Editor>,
    action: impl Fn(&mut Editor, &mut Window, &mut Context<Editor>) + Clone + 'static,
) -> ::ui::Control {
    let label = label.into();
    let pointer_action = action.clone();
    ::ui::control(id, label.clone(), colors)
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

#[cfg(test)]
mod tests;
