//! Desktop output plans. Keep file selection, previews and commits separate so
//! closing a picker cannot create tabs or write files.
mod view;
use super::*;
use skaf_pdf_engine::export::ImageFormat;
use std::{cell::RefCell, path::Path, sync::atomic::AtomicBool};
mod plan;
mod publish;
mod worker;
use plan::{
    Operation, OutputFile, Plan, custom_ranges, output_name, parse_count, parse_pages,
    safe_default_stem,
};
use publish::StagedOutput;
use worker::{CompletedOutput, OutputCancelled, Snapshot, run_output};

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
mod split_plan;
pub(crate) use split::SplitSetup;
use split_plan::SplitPlan;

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
        let pattern = self.name.read(cx).value();
        let plan = match self.kind {
            OutputKind::Split => Plan::split(
                self.split.clone().context("Choose a split rule first.")?,
                &pattern,
                self.page_count,
            )?,
            OutputKind::Extract => {
                let range = self.range.as_ref().map(|field| field.read(cx).value());
                Plan::extract(
                    range.as_ref().map_or("", |range| range.as_ref()),
                    &pattern,
                    self.page_count,
                )?
            }
            OutputKind::SaveAs | OutputKind::Images | OutputKind::Text => self
                .export
                .as_ref()
                .context("Open the export dialog again.")?
                .plan(&pattern, self.page_count, cx)?,
            OutputKind::StaticCopy => Plan::static_copy(&pattern, self.page_count)?,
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
                match self.session.open_new(name, bytes) {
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
                    if form.kind == OutputKind::Split {
                        self.split_setup = None;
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
                if form.export.is_some() && self.prefs.saving.reveal_export {
                    cx.reveal_path(&path);
                }
                self.last_output = Some(path);
                self.notice_action = Some(Command::RevealOutput);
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
