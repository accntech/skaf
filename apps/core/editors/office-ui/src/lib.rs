//! Native editing windows for Excel and PowerPoint Open XML documents.
#![forbid(unsafe_code)]

mod document;
mod history;
mod recovery;
mod render;
mod slide_canvas;

use anyhow::{Result, anyhow};
use document::{
    CellKind, Contents, DraftValue, Edits, GridCell, Kind, Loaded, Opened, Projection, Source,
    Target,
};
use gpui::{prelude::*, *};
use gpui_component::input::TextareaState;
use history::History;
use std::{
    path::{Path, PathBuf},
    time::Duration,
};
use ui::{InputState, Root};

actions!(skaf_office, [SaveCopy, CloseOffice, UndoOffice, RedoOffice]);

struct OfficeBindings;
impl Global for OfficeBindings {}

pub use recovery::{EXTENSION as RECOVERY_EXTENSION, configure as configure_recovery};

pub fn supports(path: &Path) -> bool {
    Source::recovery_path(path) || Source::from_path(path.to_owned()).is_some()
}

pub fn open(path: PathBuf, cx: &mut App) -> Result<()> {
    let source = if Source::recovery_path(&path) {
        Source {
            kind: Kind::Workbook,
            path: Some(path),
            extension: RECOVERY_EXTENSION,
        }
    } else {
        Source::from_path(path)
            .ok_or_else(|| anyhow!("Choose an XLSX, XLSM, PPTX, or Skaf Office recovery file."))?
    };
    start(source, cx);
    Ok(())
}

pub fn new_workbook(cx: &mut App) -> Result<()> {
    start(
        Source {
            kind: Kind::Workbook,
            path: None,
            extension: "xlsx",
        },
        cx,
    );
    Ok(())
}

pub fn new_presentation(cx: &mut App) -> Result<()> {
    start(
        Source {
            kind: Kind::Presentation,
            path: None,
            extension: "pptx",
        },
        cx,
    );
    Ok(())
}

fn start(source: Source, cx: &mut App) {
    if cx.try_global::<OfficeBindings>().is_none() {
        let (save, close, undo, redo) = if cfg!(target_os = "macos") {
            ("cmd-shift-s", "cmd-w", "cmd-z", "cmd-shift-z")
        } else {
            ("ctrl-shift-s", "ctrl-w", "ctrl-z", "ctrl-y")
        };
        cx.bind_keys([
            KeyBinding::new(save, SaveCopy, Some("SkafOffice")),
            KeyBinding::new(close, CloseOffice, Some("SkafOffice")),
            KeyBinding::new(undo, UndoOffice, Some("SkafOffice && !Input")),
            KeyBinding::new(redo, RedoOffice, Some("SkafOffice && !Input")),
        ]);
        cx.set_global(OfficeBindings);
    }
    let bounds = Bounds::centered(None, size(px(1080.), px(760.)), cx);
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        window_min_size: Some(size(px(560.), px(440.))),
        titlebar: Some(TitlebarOptions {
            title: Some(format!("{} — Skaf", source.title()).into()),
            ..Default::default()
        }),
        ..Default::default()
    };
    let task = cx.open_window(options, move |window, cx| {
        let view = cx.new(|cx| OfficeView::new(source, window, cx));
        let weak = view.downgrade();
        window.on_window_should_close(cx, move |window, cx| {
            weak.update(cx, |view, cx| view.may_close(window, cx))
                .unwrap_or(true)
        });
        cx.new(|cx| Root::new(view, window, cx))
    });
    cx.spawn(async move |cx| match task.await {
        Ok(handle) => {
            let _ = handle.update(cx, |_, window, _| window.activate_window());
        }
        Err(error) => eprintln!("Could not open the Office editor. {error}"),
    })
    .detach();
}

struct OfficeView {
    source: Source,
    opened: Option<Opened>,
    history: History<Edits>,
    recovery: recovery::Recovery,
    focus: FocusHandle,
    index: usize,
    origin: (u32, u32),
    paragraph_page: usize,
    selected_shape: Option<u32>,
    show_navigation: bool,
    show_inspector: bool,
    show_all_tools: bool,
    selection: Option<Target>,
    input: Entity<TextareaState>,
    go_to: Entity<InputState>,
    baseline: GridCell,
    cell_kind: CellKind,
    busy: bool,
    closing: bool,
    status: Option<(bool, String)>,
    output: Option<PathBuf>,
}

impl OfficeView {
    fn new(source: Source, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let input = cx.new(|cx| TextareaState::new(window, cx).placeholder("Enter a value"));
        let go_to = cx.new(|cx| InputState::new(window, cx).placeholder("Cell, e.g. D24"));
        cx.observe(&input, |_, _, cx| cx.notify()).detach();
        let mut view = Self {
            source: source.clone(),
            opened: None,
            history: History::default(),
            recovery: recovery::Recovery::default(),
            focus: cx.focus_handle(),
            index: 0,
            origin: (0, 0),
            paragraph_page: 0,
            selected_shape: None,
            show_navigation: true,
            show_inspector: true,
            show_all_tools: false,
            selection: None,
            input,
            go_to,
            baseline: GridCell::default(),
            cell_kind: CellKind::default(),
            busy: false,
            closing: false,
            status: None,
            output: None,
        };
        view.run(
            window,
            cx,
            move || source.load(),
            |view, loaded, window, cx| view.opened(loaded, window, cx),
        );
        view.start_recovery(window, cx);
        cx.observe_global_in::<recovery::Config>(window, Self::start_recovery)
            .detach();
        window.focus(&view.focus, cx);
        view
    }

    fn opened(&mut self, loaded: Loaded, window: &mut Window, cx: &mut Context<Self>) {
        self.source = loaded.source;
        if self.source.path.is_none() {
            self.history.mark_unsaved();
        }
        let mut first_cell =
            matches!(&loaded.opened.contents, Contents::Workbook { grid, .. } if !grid.is_empty())
                .then_some(Target::Cell(0, 0, 0));
        let mut draft = None;
        let recovered = loaded.view.is_some();
        if let Some(restored) = loaded.view {
            self.index = restored.index;
            self.origin = restored.origin;
            if let Some(Target::Paragraph(_, paragraph)) = restored.selection {
                self.paragraph_page = paragraph / render::PARAGRAPHS;
            }
            first_cell = restored.selection;
            draft = restored.draft;
        }
        self.opened = Some(loaded.opened);
        if let Some(target) = first_cell {
            self.select(target, window, cx);
            if let Some((draft, kind)) = draft {
                self.cell_kind = kind.into();
                self.input
                    .update(cx, |input, cx| input.set_value(draft, window, cx));
            }
        }
        window.set_window_title(&format!("{} — Skaf", self.source.title()));
        if recovered {
            self.status = Some((
                false,
                "Recovered edits. Save a copy to keep them.".to_owned(),
            ));
        }
    }

    fn start_recovery(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.recovery.timer = None;
        let Some(config) = cx.try_global::<recovery::Config>().cloned() else {
            return;
        };
        let Some(folder) = config.folder.filter(|_| config.minutes != 0) else {
            self.recovery.last = None;
            return;
        };
        let interval = Duration::from_secs(60 * u64::from(config.minutes));
        self.recovery.timer = Some(cx.spawn_in(window, async move |view, cx| {
            loop {
                cx.background_executor().timer(interval).await;
                let Ok(job) = view.update(cx, |view, cx| {
                    let stamp = view.recovery_stamp(cx)?;
                    if view.recovery.last.as_ref().is_some_and(|(last, path)| {
                        *last == stamp && path.parent() == Some(folder.as_path())
                    }) {
                        return None;
                    }
                    let opened = view.opened.as_ref()?;
                    Some((
                        stamp,
                        opened.bytes.clone(),
                        opened.edits.clone(),
                        view.source.clone(),
                    ))
                }) else {
                    break;
                };
                let Some((stamp, bytes, edits, source)) = job else {
                    continue;
                };
                let target = folder.clone();
                let state = stamp.view.clone();
                let result = cx
                    .background_spawn(async move {
                        let manifest = recovery::Manifest {
                            kind: source.kind,
                            extension: source.extension.to_owned(),
                            view: state,
                            edits: edits.draft(),
                        };
                        recovery::Pending::write(&target, &bytes, &manifest)
                    })
                    .await;
                let _ = view.update(cx, |view, cx| {
                    if view
                        .recovery_stamp(cx)
                        .is_some_and(|now| now.revision == stamp.revision)
                    {
                        match result.and_then(recovery::Pending::publish) {
                            Ok(path) => view.recovery.last = Some((stamp, path)),
                            Err(error) => {
                                view.status = Some((
                                    true,
                                    format!("Could not write the Office recovery file. {error}"),
                                ));
                                cx.notify();
                            }
                        }
                    }
                });
            }
        }));
    }

    fn recovery_stamp(&self, cx: &App) -> Option<recovery::Stamp> {
        let draft = self.draft_changed(cx).then(|| {
            (
                self.input.read(cx).value().to_string(),
                self.cell_kind.into(),
            )
        });
        if !self.history.dirty() && draft.is_none() {
            return None;
        }
        Some(recovery::Stamp {
            revision: self.history.revision(),
            view: recovery::ViewState {
                index: self.index,
                origin: self.origin,
                selection: self.selection,
                draft,
            },
        })
    }

    fn may_close(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.busy && self.opened.is_some() {
            return false;
        }
        if !self.history.dirty() && !self.draft_changed(cx) {
            self.recovery.last = None;
            return true;
        }
        if self.closing {
            return false;
        }
        self.closing = true;
        let prompt = window.prompt(
            PromptLevel::Warning,
            "Discard unsaved changes?",
            Some("Save a copy to keep the changes made in this window."),
            &[
                PromptButton::Cancel("Keep Editing".into()),
                PromptButton::Ok("Discard Changes".into()),
            ],
            cx,
        );
        cx.spawn_in(window, async move |weak, cx| {
            let discard = prompt
                .await
                .is_ok_and(|choice| choice == 1 || (cfg!(target_os = "macos") && choice == 1001));
            let _ = cx.update(|window, cx| {
                weak.update(cx, |view, cx| {
                    view.closing = false;
                    if discard {
                        view.recovery = recovery::Recovery::default();
                        window.remove_window();
                    }
                    cx.notify();
                })
            });
        })
        .detach();
        false
    }

    fn run<T: Send + 'static>(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
        work: impl FnOnce() -> Result<T> + Send + 'static,
        on_success: impl FnOnce(&mut Self, T, &mut Window, &mut Context<Self>) + 'static,
    ) {
        self.busy = true;
        self.status = None;
        cx.notify();
        let work = cx.background_spawn(async move { work() });
        cx.spawn_in(window, async move |weak, cx| {
            let outcome = work.await;
            let _ = cx.update(|window, cx| {
                weak.update(cx, |view, cx| {
                    view.busy = false;
                    match outcome {
                        Ok(value) => on_success(view, value, window, cx),
                        Err(error) => view.status = Some((true, error.to_string())),
                    }
                    cx.notify();
                })
            });
        })
        .detach();
    }

    fn draft_changed(&self, cx: &App) -> bool {
        self.cell_kind != self.baseline.kind
            || self.input.read(cx).value().as_str() != self.baseline.text
    }

    fn allow_navigation(&mut self, cx: &mut Context<Self>) -> bool {
        if self.busy {
            return false;
        }
        if self.draft_changed(cx) {
            self.status = Some((true, "Apply or revert the current change first.".to_owned()));
            cx.notify();
            return false;
        }
        true
    }

    fn tab_count(&self) -> usize {
        match self.opened.as_ref().map(|opened| &opened.contents) {
            Some(Contents::Workbook { names, .. }) => names.len(),
            Some(Contents::Slides { .. }) => self
                .opened
                .as_ref()
                .and_then(|opened| opened.edits.presentation())
                .map_or(0, |deck| deck.slides().len()),
            None => 0,
        }
    }

    fn select(&mut self, target: Target, window: &mut Window, cx: &mut Context<Self>) {
        if !self.allow_navigation(cx) {
            return;
        }
        self.selected_shape = None;
        self.selection = Some(target);
        self.baseline = self.value(target).unwrap_or_default();
        self.revert_draft(window, cx);
    }

    fn revert_draft(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.cell_kind = self.baseline.kind;
        self.input.update(cx, |input, cx| {
            input.set_value(self.baseline.text.clone(), window, cx)
        });
        self.status = None;
        if !self.history.dirty() {
            self.recovery.last = None;
        }
        cx.notify();
    }

    fn value(&self, target: Target) -> Option<GridCell> {
        let changes = self.opened.as_ref()?.edits.changes();
        if let Some(edit) = changes.and_then(|changes| changes.get(target)) {
            let text = match edit {
                DraftValue::Text(text) | DraftValue::TextBox { text, .. } => text.clone(),
                _ => return None,
            };
            return Some(GridCell {
                text,
                ..GridCell::default()
            });
        }
        let opened = self.opened.as_ref()?;
        let contents = &opened.contents;
        match (contents, target) {
            (Contents::Workbook { grid, .. }, Target::Cell(tab, row, column))
                if tab == self.index =>
            {
                grid.get(row.checked_sub(self.origin.0)? as usize)?
                    .get(column.checked_sub(self.origin.1)? as usize)?
                    .clone()
            }
            (Contents::Slides { .. }, Target::Paragraph(slide, paragraph)) => {
                let text = opened
                    .edits
                    .presentation()?
                    .slides()
                    .get(slide)?
                    .paragraphs
                    .get(paragraph)?
                    .clone();
                Some(GridCell {
                    text,
                    kind: CellKind::Text,
                })
            }
            _ => None,
        }
    }

    fn select_tab(&mut self, tab: usize, window: &mut Window, cx: &mut Context<Self>) {
        if tab >= self.tab_count() || !self.allow_navigation(cx) {
            return;
        }
        self.load_projection(tab, (0, 0), window, cx);
    }

    fn load_grid(
        &mut self,
        tab: usize,
        origin: (u32, u32),
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.load_projection(tab, origin, window, cx);
    }

    fn load_projection(
        &mut self,
        tab: usize,
        origin: (u32, u32),
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.allow_navigation(cx) {
            return;
        }
        let Some(opened) = &self.opened else {
            return;
        };
        let edits = opened.edits.clone();
        self.run(
            window,
            cx,
            move || edits.project(tab, origin),
            move |view, projection, window, cx| {
                let first_cell = matches!(&projection, Projection::Grid(grid) if !grid.is_empty());
                view.set_projection(projection);
                view.index = tab;
                view.origin = origin;
                view.paragraph_page = 0;
                view.selected_shape = None;
                if first_cell {
                    view.select(Target::Cell(tab, origin.0, origin.1), window, cx);
                } else {
                    view.clear_selection(window, cx);
                }
            },
        );
    }

    fn set_projection(&mut self, projection: Projection) {
        if let Some(opened) = &mut self.opened {
            match (&mut opened.contents, projection) {
                (Contents::Workbook { grid, .. }, Projection::Grid(replacement)) => {
                    *grid = replacement
                }
                (Contents::Slides { layout, .. }, Projection::Slide(replacement)) => {
                    *layout = replacement
                }
                _ => {}
            }
        }
    }

    fn clear_selection(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.selection = None;
        self.baseline = GridCell::default();
        self.cell_kind = CellKind::default();
        self.input
            .update(cx, |field, cx| field.set_value("", window, cx));
    }

    fn go_to(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let input = self.go_to.read(cx).value();
        let Some((row, column)) = document::address(&input) else {
            self.status = Some((true, "Enter a cell between A1 and XFD1048576.".to_owned()));
            cx.notify();
            return;
        };
        self.load_grid(self.index, (row, column), window, cx);
    }

    fn apply_input(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.draft_changed(cx) {
            return;
        }
        let Some(target) = self.selection else {
            return;
        };
        let text = self.input.read(cx).value().to_string();
        let value = match target {
            Target::Cell(..) => match DraftValue::parse(text, self.cell_kind) {
                Ok(value) => value,
                Err(error) => {
                    self.status = Some((true, error.to_string()));
                    cx.notify();
                    return;
                }
            },
            Target::Paragraph(..) => DraftValue::Text(text),
            Target::TextBox(..) => match self.slide_change(target) {
                Some(DraftValue::TextBox { bounds, .. }) => DraftValue::TextBox {
                    bounds: *bounds,
                    text,
                },
                _ => return,
            },
            Target::Hidden(_) | Target::Shape(..) => return,
        };
        self.stage(target, value, window, cx);
    }

    fn stage(
        &mut self,
        target: Target,
        value: DraftValue,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.busy {
            return;
        }
        let Some(opened) = self.opened.as_ref() else {
            return;
        };
        let mut edits = opened.edits.clone();
        let (index, origin) = (self.index, self.origin);
        self.run(
            window,
            cx,
            move || {
                edits.stage(target, value)?;
                let projection = edits.project(index, origin)?;
                Ok((edits, projection))
            },
            move |view, (edits, projection), window, cx| {
                if let Some(opened) = &mut view.opened {
                    let previous = std::mem::replace(&mut opened.edits, edits);
                    let weight = previous.snapshot_weight();
                    view.history.apply(previous, weight);
                    view.set_projection(projection);
                    if matches!(target, Target::TextBox(..)) {
                        view.selection = Some(target);
                    }
                    view.refresh_input(window, cx);
                    view.status = Some((false, "Change applied.".to_owned()));
                }
            },
        );
    }

    fn step_history(&mut self, redo: bool, window: &mut Window, cx: &mut Context<Self>) {
        if !self.allow_navigation(cx) {
            return;
        }
        let Some(edits) = self.history.peek(redo) else {
            return;
        };
        let (index, origin) = (self.index, self.origin);
        self.run(
            window,
            cx,
            move || {
                let projection = edits.project(index, origin)?;
                Ok((edits, projection))
            },
            move |view, (edits, projection), window, cx| {
                if let Some(opened) = &mut view.opened {
                    let previous = std::mem::replace(&mut opened.edits, edits);
                    let weight = previous.snapshot_weight();
                    view.history.step(previous, weight, redo);
                    view.set_projection(projection);
                    view.refresh_input(window, cx);
                    if !view.history.dirty() {
                        view.recovery.last = None;
                    }
                    view.status = Some((
                        false,
                        if redo {
                            "Change redone."
                        } else {
                            "Change undone."
                        }
                        .to_owned(),
                    ));
                }
            },
        );
    }

    fn refresh_input(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(target) = self.selection {
            let current = self.value(target);
            if current.is_none() && matches!(target, Target::TextBox(..)) {
                self.clear_selection(window, cx);
            } else {
                self.baseline = current.unwrap_or_default();
                self.revert_draft(window, cx);
            }
        }
    }

    fn slide_change(&self, target: Target) -> Option<&DraftValue> {
        self.opened.as_ref()?.edits.changes()?.get(target)
    }

    fn add_text_box(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.allow_navigation(cx) {
            return;
        }
        let Some(Opened {
            contents:
                Contents::Slides {
                    layout: Some(layout),
                    ..
                },
            edits,
            ..
        }) = &self.opened
        else {
            return;
        };
        let id = edits
            .changes()
            .and_then(|changes| changes.text_boxes(self.index).last())
            .map_or(0, |(id, _)| id.saturating_add(1));
        let bounds = slide_canvas::default_text_box(layout).into();
        self.stage(
            Target::TextBox(self.index, id),
            DraftValue::TextBox {
                bounds,
                text: "Text box".to_owned(),
            },
            window,
            cx,
        );
    }

    fn change_shape(
        &mut self,
        id: u32,
        change: impl FnOnce(document::Geometry) -> document::Geometry,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.allow_navigation(cx) {
            return;
        }
        let Some(Opened {
            contents:
                Contents::Slides {
                    layout: Some(layout),
                    ..
                },
            ..
        }) = &self.opened
        else {
            return;
        };
        let Some(shape) = layout
            .shapes
            .iter()
            .find(|shape| shape.id == id && shape.editable)
        else {
            return;
        };
        let bounds = change(shape.bounds.into());
        self.stage(
            Target::Shape(self.index, id),
            DraftValue::Geometry(bounds),
            window,
            cx,
        );
    }

    fn formula(&self, target: Target) -> Option<skaf_sheets_engine::CellInfo> {
        let (Target::Cell(sheet, row, column), Edits::Workbook(workbook)) =
            (target, &self.opened.as_ref()?.edits)
        else {
            return None;
        };
        let info = workbook.cell(sheet, row, column).ok()?;
        info.formula.is_some().then_some(info)
    }

    fn focused_input(&self, window: &Window, cx: &App) -> bool {
        self.input.read(cx).focus_handle(cx).is_focused(window)
            || self.go_to.read(cx).focus_handle(cx).is_focused(window)
    }

    fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.allow_navigation(cx) {
            return;
        }
        let Some(opened) = &self.opened else {
            return;
        };
        let source = self.source.clone();
        let changes = opened.edits.clone();
        let directory = self
            .output
            .as_deref()
            .or(source.path.as_deref())
            .and_then(Path::parent)
            .unwrap_or(Path::new("."));
        let dialog = desktop_shell::file_picker::save(window, cx, directory, &source.save_name());
        self.busy = true;
        self.status = None;
        cx.notify();
        cx.spawn_in(window, async move |weak, cx| {
            let selected = dialog.await;
            let _ = cx.update(|window, cx| {
                weak.update(cx, |view, cx| {
                    view.busy = false;
                    match selected {
                        Ok(Some(path)) => view.run(
                            window,
                            cx,
                            move || document::save_copy(path, &source, &changes),
                            |view, output, _, _| {
                                view.history.mark_saved();
                                view.recovery.last = None;
                                view.status = Some((false, format!("Saved {}", output.display())));
                                view.output = Some(output);
                            },
                        ),
                        Ok(None) => {}
                        Err(error) => view.status = Some((true, error.to_string())),
                    }
                    cx.notify();
                })
            });
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use super::{
        CellKind, Edits, Kind, OfficeView, RECOVERY_EXTENSION, RedoOffice, Root, Source, Target,
        UndoOffice, configure_recovery,
    };
    use gpui::{AppContext as _, TestAppContext, VisualTestContext, px, size};
    use skaf_sheets_engine::{CellValue, WorkbookEditor};

    #[gpui::test]
    fn office_document_tab_stays_between_the_docks(cx: &mut TestAppContext) {
        cx.update(ui::init);
        let directory = tempfile::tempdir().unwrap();
        for (name, bytes) in [
            ("sheets.xlsx", skaf_sheets_engine::new_workbook().unwrap()),
            (
                "slides.pptx",
                skaf_slides_engine::new_presentation().unwrap(),
            ),
        ] {
            let path = directory.path().join(name);
            std::fs::write(&path, bytes).unwrap();
            let window = cx.open_window(size(px(560.), px(440.)), |window, cx| {
                let view =
                    cx.new(|cx| OfficeView::new(Source::from_path(path).unwrap(), window, cx));
                Root::new(view, window, cx)
            });
            let mut visual = VisualTestContext::from_window(window.into(), cx);
            visual.run_until_parked();
            visual.update(|window, cx| window.draw(cx).clear(cx));
            let tabs = visual.debug_bounds("office-document-tab-strip").unwrap();
            let navigation = visual.debug_bounds("office-navigation-panel").unwrap();
            let inspector = visual.debug_bounds("office-properties-panel").unwrap();
            assert_eq!(tabs.top(), navigation.top(), "{name}");
            assert_eq!(tabs.top(), inspector.top(), "{name}");
            assert_eq!(tabs.left(), navigation.right(), "{name}");
            assert_eq!(tabs.right(), inspector.left(), "{name}");
            for (toggle, panel) in [
                ("office-toggle-navigation", "office-navigation-panel"),
                ("office-toggle-inspector", "office-properties-panel"),
            ] {
                let button = visual.debug_bounds(toggle).unwrap();
                visual.simulate_click(button.center(), gpui::Modifiers::default());
                visual.update(|window, cx| window.draw(cx).clear(cx));
                assert!(visual.debug_bounds(panel).is_none(), "{name}: {panel}");
            }
            let expanded = visual.debug_bounds("office-document-tab-strip").unwrap();
            assert_eq!(expanded.left(), navigation.left(), "{name}");
            assert_eq!(expanded.right(), inspector.right(), "{name}");
        }
    }

    #[gpui::test]
    fn reopened_cells_keep_types_and_guard_type_only_changes(cx: &mut TestAppContext) {
        let source = skaf_sheets_engine::new_workbook().unwrap();
        let mut book = WorkbookEditor::open(&source).unwrap();
        book.set_cell(0, 0, 0, CellValue::Number(42.0)).unwrap();
        book.set_cell(0, 0, 1, CellValue::Boolean(true)).unwrap();
        book.set_cell(0, 0, 2, CellValue::Text("42")).unwrap();
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("values.xlsx");
        std::fs::write(&path, book.save_bytes().unwrap()).unwrap();
        cx.update(ui::init);
        let mut editor = None;
        let window = cx.open_window(size(px(1040.), px(740.)), |window, cx| {
            let view = cx.new(|cx| OfficeView::new(Source::from_path(path).unwrap(), window, cx));
            editor = Some(view.clone());
            Root::new(view, window, cx)
        });
        let editor = editor.unwrap();
        let mut visual = VisualTestContext::from_window(window.into(), cx);
        visual.run_until_parked();
        visual.update(|window, cx| {
            editor.update(cx, |view, cx| {
                assert_eq!(view.cell_kind, CellKind::Number);
                assert!(!view.draft_changed(cx));
                view.apply_input(window, cx);
                assert!(!view.busy && !view.history.dirty());
                view.cell_kind = CellKind::Text;
                assert!(view.draft_changed(cx));
                view.select(Target::Cell(0, 0, 1), window, cx);
                assert_eq!(view.selection, Some(Target::Cell(0, 0, 0)));
                view.revert_draft(window, cx);
                assert_eq!(view.cell_kind, CellKind::Number);
                view.select(Target::Cell(0, 0, 1), window, cx);
                assert_eq!(view.cell_kind, CellKind::Boolean);
                view.select(Target::Cell(0, 0, 2), window, cx);
                assert_eq!(view.cell_kind, CellKind::Text);
                view.cell_kind = CellKind::Number;
                view.apply_input(window, cx);
            })
        });
        visual.run_until_parked();
        visual.update(|_, cx| {
            editor.update(cx, |view, cx| {
                assert!(view.history.dirty() && !view.draft_changed(cx));
                assert_eq!(
                    view.value(Target::Cell(0, 0, 2)).unwrap().kind,
                    CellKind::Number
                );
            })
        });
        visual.update(|w, cx| w.draw(cx).clear(cx));
        visual.dispatch_action(UndoOffice);
        visual.run_until_parked();
        visual.update(|_, cx| {
            let view = editor.read(cx);
            assert!(!view.history.dirty());
            assert_eq!(
                view.value(Target::Cell(0, 0, 2)).unwrap().kind,
                CellKind::Text
            );
        });
        visual.dispatch_action(RedoOffice);
        visual.run_until_parked();
        visual.update(|_, cx| {
            let view = editor.read(cx);
            assert!(view.history.dirty());
            assert_eq!(
                view.value(Target::Cell(0, 0, 2)).unwrap().kind,
                CellKind::Number
            );
        });
    }

    #[gpui::test]
    fn timed_recovery_restores_workbook_edits_and_pending_input(cx: &mut TestAppContext) {
        let folder = tempfile::tempdir().unwrap();
        let source = Source {
            kind: Kind::Workbook,
            path: None,
            extension: "xlsx",
        };
        cx.update(|app| {
            ui::init(app);
            configure_recovery(1, Some(folder.path().into()), app);
        });
        let mut editor = None;
        let window = cx.open_window(size(px(1040.), px(740.)), |w, cx| {
            let view = cx.new(|cx| OfficeView::new(source, w, cx));
            editor = Some(view.clone());
            Root::new(view, w, cx)
        });
        let editor = editor.unwrap();
        let mut view = VisualTestContext::from_window(window.into(), cx);
        view.run_until_parked();
        view.update(|w, cx| {
            editor.update(cx, |view, cx| {
                view.cell_kind = CellKind::Number;
                view.input
                    .update(cx, |input, cx| input.set_value("17", w, cx));
                view.apply_input(w, cx);
            })
        });
        view.run_until_parked();
        view.update(|w, cx| {
            editor.update(cx, |view, cx| {
                view.select(Target::Cell(0, 0, 1), w, cx);
                view.input
                    .update(cx, |input, cx| input.set_value("pending", w, cx));
            })
        });
        cx.executor()
            .advance_clock(std::time::Duration::from_secs(60));
        view.run_until_parked();
        let journal = view.update(|_, cx| {
            editor
                .read(cx)
                .recovery
                .last
                .as_ref()
                .unwrap()
                .1
                .to_path_buf()
        });
        let restored = Source {
            kind: Kind::Workbook,
            path: Some(journal.clone()),
            extension: RECOVERY_EXTENSION,
        }
        .load()
        .unwrap();
        let restored_value = match &restored.opened.edits {
            Edits::Workbook(session) => session.cell(0, 0, 0).unwrap().value,
            Edits::Slides(_) => None,
        };
        assert_eq!(restored_value.unwrap().text, "17");
        let recovered = restored.view.unwrap();
        assert_eq!(recovered.selection, Some(Target::Cell(0, 0, 1)));
        assert_eq!(recovered.draft.unwrap().0, "pending");
        view.update(|_, cx| configure_recovery(0, Some(folder.path().into()), cx));
        view.run_until_parked();
        assert!(!journal.exists());
    }

    #[gpui::test]
    fn slides_undo_redo_and_restore_text_box_changes(cx: &mut TestAppContext) {
        let folder = tempfile::tempdir().unwrap();
        let source_path = folder.path().join("source.pptx");
        let original = skaf_slides_engine::new_presentation().unwrap();
        std::fs::write(&source_path, &original).unwrap();
        let source = Source::from_path(source_path.clone()).unwrap();
        cx.update(|app| {
            ui::init(app);
            configure_recovery(1, Some(folder.path().into()), app);
        });
        let mut editor = None;
        let window = cx.open_window(size(px(1040.), px(740.)), |w, cx| {
            let view = cx.new(|cx| OfficeView::new(source, w, cx));
            editor = Some(view.clone());
            Root::new(view, w, cx)
        });
        let editor = editor.unwrap();
        let mut visual = VisualTestContext::from_window(window.into(), cx);
        visual.run_until_parked();
        visual.update(|w, cx| editor.update(cx, |view, cx| view.add_text_box(w, cx)));
        visual.run_until_parked();
        let target = Target::TextBox(0, 0);
        visual.update(|w, cx| {
            editor.update(cx, |view, cx| {
                assert_eq!(view.selection, Some(target));
                assert_eq!(view.value(target).unwrap().text, "Text box");
                view.input
                    .update(cx, |input, cx| input.set_value("Launch plan", w, cx));
                view.apply_input(w, cx);
            })
        });
        visual.run_until_parked();
        visual.update(|w, cx| {
            editor.update(cx, |view, cx| {
                assert_eq!(view.value(target).unwrap().text, "Launch plan");
                view.step_history(false, w, cx);
            })
        });
        visual.run_until_parked();
        visual.update(|w, cx| {
            editor.update(cx, |view, cx| {
                assert_eq!(view.value(target).unwrap().text, "Text box");
                view.step_history(true, w, cx);
            })
        });
        visual.run_until_parked();
        cx.executor()
            .advance_clock(std::time::Duration::from_secs(60));
        visual.run_until_parked();
        let journal = visual.update(|_, cx| {
            editor
                .read(cx)
                .recovery
                .last
                .as_ref()
                .unwrap()
                .1
                .to_path_buf()
        });
        let loaded = Source {
            kind: Kind::Workbook,
            path: Some(journal),
            extension: RECOVERY_EXTENSION,
        }
        .load()
        .unwrap();
        assert!(matches!(loaded.opened.edits, Edits::Slides(_)));
        let saved = super::document::save_copy(
            folder.path().join("Restored"),
            &loaded.source,
            &loaded.opened.edits,
        )
        .unwrap();
        let data = std::fs::read(saved).unwrap();
        let deck = skaf_slides_engine::Presentation::open(&data).unwrap();
        assert!(
            deck.slides()[0]
                .paragraphs
                .iter()
                .any(|text| text == "Launch plan")
        );
        assert_eq!(std::fs::read(source_path).unwrap(), original);
    }

    #[gpui::test]
    fn workspace_toolbar_follows_toolbar_alignment(cx: &mut TestAppContext) {
        use ui::chrome::ToolbarAlignment;

        let folder = tempfile::tempdir().unwrap();
        let source_path = folder.path().join("deck.pptx");
        let original = skaf_slides_engine::new_presentation().unwrap();
        std::fs::write(&source_path, &original).unwrap();
        let source = Source::from_path(source_path).unwrap();
        cx.update(ui::init);
        let window = cx.open_window(size(px(1040.), px(740.)), |w, cx| {
            let view = cx.new(|cx| OfficeView::new(source, w, cx));
            Root::new(view, w, cx)
        });
        let mut visual = VisualTestContext::from_window(window.into(), cx);
        visual.run_until_parked();
        let mut centers = Vec::new();
        for alignment in ToolbarAlignment::ALL {
            visual.update(|w, cx| {
                ui::chrome::set_toolbar_alignment(alignment, cx);
                w.draw(cx).clear(cx);
            });
            let tool = visual.debug_bounds("office-add-text-box").unwrap();
            let save = visual.debug_bounds("save-office-copy").unwrap();
            assert!(tool.right() <= save.left());
            if alignment == ToolbarAlignment::Center {
                assert!((tool.center().x - px(520.)).abs() <= px(2.));
            }
            centers.push(tool.center().x);
        }
        assert!(centers[0] < centers[1] && centers[1] < centers[2]);
    }
}
