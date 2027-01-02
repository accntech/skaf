//! Skaf Sheets editor and the shared Sheets and Slides workspace host.
#![forbid(unsafe_code)]
#![recursion_limit = "256"]

mod document;
mod history;
mod recovery;
mod render;
// Slide workspace methods extend the shared OfficeView used by both editors.
#[path = "../../slides/src/slides_workspace/mod.rs"]
mod slides_workspace;

use anyhow::{Result, anyhow};
use document::{
    CellKind as DraftCellKind, Contents, DraftValue, Edits, GridCell as DraftGridCell, Kind, Loaded,
    Opened, Projection, Source, Target,
};
use gpui::{prelude::*, *};
use gpui_component::{
    WindowExt as _,
    input::{InputEvent, TextareaState},
};
use history::{Entry, History};
use skaf_slides::slide_canvas;
use std::{
    cell::Cell,
    collections::BTreeMap,
    path::{Path, PathBuf},
    rc::Rc,
    time::Duration,
};
use ui::{InputState, Root};

actions!(
    skaf_office,
    [
        SaveCopy,
        CloseOffice,
        UndoOffice,
        RedoOffice,
        FindSlideTool,
        CancelSlideEdit
    ]
);

struct OfficeBindings;
impl Global for OfficeBindings {}

pub use office_formats::SHEETS as EXTENSIONS;
pub use recovery::{EXTENSION as RECOVERY_EXTENSION, configure as configure_recovery};
pub use render::SheetTool;
pub use skaf_sheets_engine::{
    BorderEdge, BorderStyle, CellAlignment, CellBorders, CellEdit, CellInfo, CellKind, CellMerge,
    CellState, CellStyle, CellValue, DEFAULT_COL_WIDTH_PX, DEFAULT_ROW_HEIGHT_PX, Error, FontStyle,
    FormattedCell, GridCell, HorizontalAlign, SheetLayout, VerticalAlign, Workbook, WorkbookEditor,
    WorkbookSession, Worksheet,
};

pub fn supports(path: &Path) -> bool {
    Source::recovery_path(path) || Source::from_path(path.to_owned()).is_some()
}

pub fn open(path: PathBuf, cx: &mut App) -> Result<()> {
    start(office_source(path)?, None, cx);
    Ok(())
}

fn office_source(path: PathBuf) -> Result<Source> {
    Ok(if Source::recovery_path(&path) {
        Source {
            kind: Kind::Workbook,
            path: Some(path),
            extension: RECOVERY_EXTENSION,
        }
    } else {
        Source::from_path(path)
            .ok_or_else(|| anyhow!("Choose an XLSX, XLSM, PPTX, or Skaf Office recovery file."))?
    })
}

pub struct PreparedOffice(Loaded);

impl PreparedOffice {
    pub fn open(path: PathBuf) -> Result<Self> {
        office_source(path)?.load().map(Self)
    }

    pub fn is_workbook(&self) -> bool {
        matches!(self.0.source.kind, Kind::Workbook)
    }

    fn unsaved_workbook(bytes: Vec<u8>) -> Result<Self> {
        let bytes: std::sync::Arc<[u8]> = bytes.into();
        let book = skaf_sheets_engine::WorkbookSession::open(bytes.clone())?;
        Ok(Self(Loaded {
            source: Source {
                kind: Kind::Workbook,
                path: None,
                extension: book.extension(),
            },
            opened: Opened {
                bytes,
                contents: Contents::Workbook {
                    names: book.sheet_names().to_vec(),
                },
                edits: Edits::Workbook(book),
            },
            view: None,
        }))
    }

    pub fn open_window(self, cx: &mut App) {
        start(self.0.source.clone(), Some(self.0), cx);
    }
}

pub fn new_presentation(cx: &mut App) -> Result<()> {
    start(
        Source {
            kind: Kind::Presentation,
            path: None,
            extension: "pptx",
        },
        None,
        cx,
    );
    Ok(())
}

fn start(source: Source, prepared: Option<Loaded>, cx: &mut App) {
    let task = open_office_window(source, prepared, cx);
    cx.spawn(async move |cx| match task.await {
        Ok(handle) => {
            let _ = handle.update(cx, |_, window, _| window.activate_window());
        }
        Err(error) => eprintln!("Could not open the Office editor. {error}"),
    })
    .detach();
}

fn open_office_window(
    source: Source,
    prepared: Option<Loaded>,
    cx: &mut App,
) -> Task<Result<WindowHandle<Root>>> {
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
            KeyBinding::new(
                if cfg!(target_os = "macos") {
                    "cmd-k"
                } else {
                    "ctrl-k"
                },
                FindSlideTool,
                Some("SkafOffice"),
            ),
            KeyBinding::new("escape", CancelSlideEdit, Some("SkafOffice")),
        ]);
        cx.set_global(OfficeBindings);
    }
    let bounds = Bounds::centered(None, size(px(1080.), px(760.)), cx);
    let presentation = matches!(source.kind, Kind::Presentation);
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        window_min_size: Some(size(px(560.), px(440.))),
        titlebar: Some(TitlebarOptions {
            title: Some(format!("{} — Skaf", source.title()).into()),
            appears_transparent: presentation && cfg!(target_os = "macos"),
            traffic_light_position: presentation.then(|| point(px(16.), px(10.))),
            ..Default::default()
        }),
        ..Default::default()
    };
    cx.open_window(options, move |window, cx| {
        let view = cx.new(|cx| OfficeView::build(source, prepared, false, window, cx));
        let weak = view.downgrade();
        window.on_window_should_close(cx, move |window, cx| {
            weak.update(cx, |view, cx| view.may_close(window, cx))
                .unwrap_or(true)
        });
        cx.new(|cx| Root::new(view, window, cx))
    })
}

type OpenWorkbookTab = Rc<dyn Fn(PreparedOffice, &mut Window, &mut App) -> Result<()>>;
type ActivateWorkbookTab = Rc<dyn Fn(&mut Window, &mut App)>;

pub struct OfficeView {
    source: Source,
    opened: Option<Opened>,
    history: History<Edits, render::SheetResize, render::SheetMotion>,
    recovery: recovery::Recovery,
    recalculate_after_edit: bool,
    focus: FocusHandle,
    index: usize,
    origin: (u32, u32),
    paragraph_page: usize,
    selected_shape: Option<u32>,
    show_navigation: bool,
    show_inspector: bool,
    show_all_tools: bool,
    sheets: render::SheetsChrome,
    sheet_comment: Option<render::ActiveSheetComment>,
    sheet_views: BTreeMap<usize, SheetViewState>,
    formula_references: render::FormulaReferences,
    slides: slides_workspace::SlidesChrome,
    selection: Option<Target>,
    input: Entity<TextareaState>,
    go_to: Entity<InputState>,
    draft: DraftEdit,
    activity: Activity,
    close_prompt: ClosePrompt,
    status: Option<(bool, String)>,
    output: Option<PathBuf>,
    embedded: bool,
    document_strip: Option<Div>,
    open_workbook_tab: Option<OpenWorkbookTab>,
    activate_workbook_tab: Option<ActivateWorkbookTab>,
}

#[derive(Clone, Copy, Default)]
pub(crate) enum EditSurface {
    #[default]
    Panel,
    Grid,
}

#[derive(Default)]
struct DraftEdit {
    baseline: DraftGridCell,
    kind: DraftCellKind,
    surface: Rc<Cell<EditSurface>>,
}

enum DraftStatus {
    Unchanged,
    Changed { value: SharedString, kind: DraftCellKind },
}

impl DraftEdit {
    fn status(&self, value: SharedString) -> DraftStatus {
        if self.kind == self.baseline.kind && value.as_str() == self.baseline.text {
            DraftStatus::Unchanged
        } else {
            DraftStatus::Changed {
                value,
                kind: self.kind,
            }
        }
    }
}

#[derive(Clone, Copy)]
enum Activity {
    Idle,
    Opening,
    Editing,
    ChoosingSavePath,
    Saving,
    ChoosingExportPath,
    ChoosingPicture,
    OpeningTransferDestination,
}

enum ClosePrompt {
    None,
    ConfirmingDiscard,
}

#[derive(Clone, Copy)]
struct SheetViewState {
    offset: (f64, f64),
    selection: Option<Target>,
    selection_end: Option<(u32, u32)>,
    gridlines: bool,
    show_formulas: bool,
    zoom: f32,
}

impl OfficeView {
    #[cfg(test)]
    fn new(source: Source, window: &mut Window, cx: &mut Context<Self>) -> Self {
        Self::build(source, None, false, window, cx)
    }

    pub fn workbook_tab(
        prepared: Option<PreparedOffice>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        Self::office_tab(Kind::Workbook, prepared, window, cx)
    }

    pub fn presentation_tab(
        prepared: Option<PreparedOffice>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        Self::office_tab(Kind::Presentation, prepared, window, cx)
    }

    fn office_tab(
        kind: Kind,
        prepared: Option<PreparedOffice>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let source = prepared.as_ref().map_or_else(
            || Source {
                kind,
                path: None,
                extension: match kind {
                    Kind::Workbook => "xlsx",
                    Kind::Presentation => "pptx",
                },
            },
            |prepared| prepared.0.source.clone(),
        );
        Self::build(
            source,
            prepared.map(|prepared| prepared.0),
            true,
            window,
            cx,
        )
    }

    pub fn tab_name(&self) -> String {
        self.tab_path().and_then(Path::file_name).map_or_else(
            || self.source.title(),
            |name| name.to_string_lossy().into_owned(),
        )
    }

    pub fn tab_path(&self) -> Option<&Path> {
        self.output.as_deref().or(self.source.path.as_deref())
    }

    fn busy(&self) -> bool {
        !matches!(self.activity, Activity::Idle)
    }

    pub fn tab_dirty(&self, cx: &App) -> bool {
        self.history.dirty() || self.draft_changed(cx) || self.slide_notes_changed(cx)
    }

    pub fn tab_busy(&self) -> bool {
        self.busy() && self.opened.is_some()
    }

    pub fn set_document_strip(&mut self, strip: Div) {
        self.document_strip = Some(strip);
    }

    pub fn on_open_workbook_tab(
        &mut self,
        open: impl Fn(PreparedOffice, &mut Window, &mut App) -> Result<()> + 'static,
    ) {
        self.open_workbook_tab = Some(Rc::new(open));
    }

    pub fn on_activate_workbook_tab(&mut self, activate: impl Fn(&mut Window, &mut App) + 'static) {
        self.activate_workbook_tab = Some(Rc::new(activate));
    }

    pub fn document_strip_width(&self, width: Pixels) -> Pixels {
        if self.source.kind == Kind::Presentation {
            return render::slide_document_width(
                width,
                !self.slides_sorting() && self.show_navigation,
                !self.slides_sorting() && self.show_inspector,
            );
        }
        self.sheet_document_width(width)
    }

    pub fn focus_tab(&self, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus, cx);
    }

    pub fn tab_presenting(&self) -> bool {
        self.slides_playing()
    }

    pub fn leave_tab(&mut self, cx: &mut Context<Self>) -> bool {
        if self.embedded && self.slides_playing() {
            self.clear_slide_show();
            cx.notify();
        }
        self.take_slide_show_fullscreen()
    }

    pub fn workspace_command(
        &mut self,
        command: OfficeCommand,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match command {
            OfficeCommand::History(redo) => {
                if !self.focused_input(w, cx) {
                    self.step_history(redo, w, cx);
                }
            }
            OfficeCommand::Find if self.source.kind == Kind::Presentation => {
                self.find_slide_tool(w, cx)
            }
            OfficeCommand::Find => self.find_sheet(w, cx),
            OfficeCommand::Zoom(factor) if self.source.kind == Kind::Presentation => {
                self.slides.zoom = (self.slides.zoom * factor).clamp(0.25, 4.);
                cx.notify();
            }
            OfficeCommand::ZoomTo(scale) if self.source.kind == Kind::Presentation => {
                self.slides.zoom = scale.clamp(0.25, 4.);
                cx.notify();
            }
            _ if self.source.kind == Kind::Presentation => {}
            OfficeCommand::Copy => self.copy_cells(w, cx),
            OfficeCommand::Paste => self.paste_cells(w, cx),
            OfficeCommand::ShiftCells(insert) => {
                if !self.focused_input(w, cx) {
                    self.show_cell_shift(insert, w, cx);
                }
            }
            OfficeCommand::Focus => self.toggle_sheet_focus(w, cx),
            OfficeCommand::Zoom(factor) => self.set_sheet_zoom(self.sheets.zoom * factor, w, cx),
            OfficeCommand::ZoomTo(scale) => self.set_sheet_zoom(scale * 100., w, cx),
        }
    }

    fn build(
        source: Source,
        prepared: Option<Loaded>,
        embedded: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        if source.kind == Kind::Workbook {
            Self::bind_header_menu_shortcuts(cx);
        }
        let input = cx.new(|cx| TextareaState::new(window, cx).submit_on_enter(true));
        cx.subscribe_in(&input, window, |view, _, event, window, cx| {
            if view.slides.inline.is_some() {
                match event {
                    InputEvent::PressEnter { shift: false, .. } => {
                        view.finish_slide_text(window, cx)
                    }
                    InputEvent::Blur if view.draft_changed(cx) => {
                        view.finish_slide_text(window, cx)
                    }
                    _ => {}
                }
            } else if view.source.kind == Kind::Workbook
                && matches!(event, InputEvent::Focus | InputEvent::Blur)
            {
                cx.notify();
            }
        })
        .detach();
        let go_to = cx.new(|cx| InputState::new(window, cx).placeholder("Cell, e.g. D24"));
        let draft = DraftEdit::default();
        let sheets = render::SheetsChrome::new(window, cx, draft.surface.clone());
        let slides = slides_workspace::SlidesChrome::new(window, cx);
        cx.subscribe_in(&go_to, window, |view, _, event, window, cx| {
            if matches!(event, InputEvent::PressEnter { .. }) {
                view.go_to(window, cx);
            }
        })
        .detach();
        cx.observe(&input, |_, _, cx| cx.notify()).detach();
        let mut view = Self {
            source: source.clone(),
            opened: None,
            history: History::default(),
            recovery: recovery::Recovery::default(),
            recalculate_after_edit: false,
            focus: cx.focus_handle(),
            index: 0,
            origin: (0, 0),
            paragraph_page: 0,
            selected_shape: None,
            show_navigation: false,
            show_inspector: source.kind == Kind::Workbook,
            show_all_tools: false,
            sheets,
            sheet_comment: None,
            sheet_views: BTreeMap::new(),
            formula_references: render::FormulaReferences::default(),
            slides,
            selection: None,
            input,
            go_to,
            draft,
            activity: Activity::Idle,
            close_prompt: ClosePrompt::None,
            status: None,
            output: None,
            embedded,
            document_strip: None,
            open_workbook_tab: None,
            activate_workbook_tab: None,
        };
        if let Some(prepared) = prepared {
            view.opened(prepared, window, cx);
        } else {
            view.run_with_result(
                Activity::Opening,
                window,
                cx,
                move || source.load(),
                |view, result, window, cx| match result {
                    Ok(loaded) => view.opened(loaded, window, cx),
                    Err(error) => view.status = Some((true, error.to_string())),
                },
            );
        }
        view.start_recovery(window, cx);
        cx.observe_global_in::<recovery::Config>(window, Self::start_recovery)
            .detach();
        if !embedded {
            window.focus(&view.focus, cx);
        }
        if view.source.kind == Kind::Workbook {
            view.register_open_workbook(window, cx);
        }
        view
    }

    fn opened(&mut self, loaded: Loaded, window: &mut Window, cx: &mut Context<Self>) {
        self.source = loaded.source;
        if self.source.path.is_none() {
            self.history.mark_unsaved();
        }
        let mut first_cell = match &loaded.opened.edits {
            Edits::Workbook(book) if book.has_cell_grid(0) => Some(Target::Cell(0, 0, 0)),
            _ => None,
        };
        let mut draft = None;
        let mut notes_draft = None;
        let mut inline_shape = None;
        let recovered = loaded.view.is_some();
        if let Some(restored) = loaded.view {
            self.index = restored.index;
            self.origin = restored.origin;
            if let Some(Target::Paragraph(_, paragraph)) = restored.selection {
                self.paragraph_page = paragraph / render::PARAGRAPHS;
            }
            first_cell = restored.selection;
            draft = restored.draft;
            notes_draft = restored.notes_draft;
            inline_shape = restored.inline_shape;
        }
        self.opened = Some(loaded.opened);
        if let Some(visible) = self.nearest_visible_worksheet(self.index)
            && visible != self.index
        {
            self.index = visible;
            self.origin = (0, 0);
            first_cell = self.workbook_session().filter(|book| book.has_cell_grid(visible))
                .map(|_| Target::Cell(visible, 0, 0));
            draft = None;
        }
        if let Some(book) = self.workbook_session() {
            let layout = book.sheet_layout(self.index);
            let frozen_origin = layout.and_then(|layout| layout.frozen_top_left);
            let zoom = layout.and_then(|l| l.zoom_percent).unwrap_or(100);
            self.sheets.grid.sync_sheet(self.index, layout);
            self.sheets.gridlines = layout.is_none_or(|l| l.show_gridlines);
            self.set_sheet_zoom(f32::from(zoom), window, cx);
            if !recovered && let Some(origin) = frozen_origin {
                self.origin = origin;
            }
        }
        self.sheets.grid.jump(self.origin);
        if let Some(target) = first_cell {
            self.select(target, window, cx);
            if let Some((draft, kind)) = draft {
                self.draft.kind = kind.into();
                self.input
                    .update(cx, |input, cx| input.set_value(draft, window, cx));
                self.restore_slide_input(target, inline_shape, window, cx);
            }
        }
        if !self.embedded {
            window.set_window_title(&format!("{} — Skaf", self.source.title()));
        }
        if recovered {
            self.status = Some((
                false,
                "Recovered edits. Save a copy to keep them.".to_owned(),
            ));
        }
        if let Some(notes) = notes_draft {
            self.restore_slide_notes(notes, window, cx);
        }
        self.refresh_slide_thumbnails(window, cx);
    }

    fn start_recovery(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.recovery.disable_worker();
        let Some(config) = cx.try_global::<recovery::Config>().cloned() else {
            return;
        };
        let Some(folder) = config.folder.filter(|_| config.minutes != 0) else {
            self.recovery.clear();
            return;
        };
        let interval = Duration::from_secs(60 * u64::from(config.minutes));
        let identity = Rc::new(());
        let running = identity.clone();
        let task = cx.spawn_in(window, async move |view, cx| {
            loop {
                cx.background_executor().timer(interval).await;
                let Ok((waiting, job)) = view.update(cx, |view, cx| {
                    if !view.recovery.waiting(&running) {
                        return (false, None);
                    }
                    let job = view.recovery_stamp(cx).and_then(|stamp| {
                        if view.recovery.has_copy(&stamp, &folder) {
                            return None;
                        }
                        let opened = view.opened.as_ref()?;
                        let snapshot = (
                            stamp.view.clone(),
                            opened.bytes.clone(),
                            opened.edits.clone(),
                            view.source.clone(),
                        );
                        view.recovery.begin_write(&running, stamp);
                        Some(snapshot)
                    });
                    (true, job)
                }) else {
                    break;
                };
                if !waiting {
                    break;
                }
                let Some((state, bytes, edits, source)) = job else {
                    continue;
                };
                let target = folder.clone();
                let result = cx
                    .background_spawn(async move {
                        let manifest = recovery::Manifest {
                            kind: source.kind,
                            extension: source.extension.to_owned(),
                            view: state,
                            edits: edits.draft(),
                        };
                        if let Edits::Workbook(book) = &edits
                            && book.has_layout_edits()
                        {
                            recovery::Pending::write(
                                &target,
                                &book.save_recovery_base()?,
                                &manifest,
                            )
                        } else {
                            recovery::Pending::write(
                                &target,
                                edits.recovery_base(&bytes),
                                &manifest,
                            )
                        }
                    })
                    .await;
                let _ = view.update(cx, |view, cx| {
                    let current = view.recovery_stamp(cx);
                    if let Err(error) = view.recovery.finish_write(&running, result, current) {
                        view.status = Some((
                            true,
                            format!("Could not write the Office recovery file. {error}"),
                        ));
                        cx.notify();
                    }
                });
            }
        });
        self.recovery.start_worker(identity, task);
    }

    fn recovery_stamp(&self, cx: &App) -> Option<recovery::Stamp> {
        let draft = match self.draft_status(cx) {
            DraftStatus::Unchanged => None,
            DraftStatus::Changed { value, kind } => Some((value.to_string(), kind.into())),
        };
        let notes_draft = self.pending_slide_notes(cx);
        if !self.history.dirty() && draft.is_none() && notes_draft.is_none() {
            return None;
        }
        Some(recovery::Stamp {
            revision: self.history.revision(),
            view: recovery::ViewState {
                index: self.index,
                origin: if self.workbook_session().is_some() && !self.browsing_formula_sheet() {
                    self.sheets.grid.origin()
                } else {
                    self.origin
                },
                selection: self.selection,
                draft,
                notes_draft,
                inline_shape: self.slides.inline,
            },
        })
    }

    fn may_close(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.busy() && self.opened.is_some() {
            return false;
        }
        if !self.tab_dirty(cx) {
            self.recovery.clear();
            return true;
        }
        if matches!(self.close_prompt, ClosePrompt::ConfirmingDiscard) {
            return false;
        }
        self.close_prompt = ClosePrompt::ConfirmingDiscard;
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
                    view.close_prompt = ClosePrompt::None;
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
        self.run_with_result(
            Activity::Editing,
            window,
            cx,
            work,
            |view, outcome, window, cx| match outcome {
                Ok(value) => on_success(view, value, window, cx),
                Err(error) => view.status = Some((true, error.to_string())),
            },
        );
    }

    fn run_with_result<T: Send + 'static>(
        &mut self,
        activity: Activity,
        window: &mut Window,
        cx: &mut Context<Self>,
        work: impl FnOnce() -> Result<T> + Send + 'static,
        finished: impl FnOnce(&mut Self, Result<T>, &mut Window, &mut Context<Self>) + 'static,
    ) {
        self.activity = activity;
        self.status = None;
        cx.notify();
        let work = cx.background_spawn(async move { work() });
        cx.spawn_in(window, async move |weak, cx| {
            let outcome = work.await;
            let _ = cx.update(|window, cx| {
                weak.update(cx, |view, cx| {
                    view.activity = Activity::Idle;
                    finished(view, outcome, window, cx);
                    if !view.busy() && std::mem::take(&mut view.recalculate_after_edit) {
                        view.recalculate_workbook(window, cx);
                    }
                    cx.notify();
                })
            });
        })
        .detach();
    }

    fn draft_status(&self, cx: &App) -> DraftStatus {
        self.draft.status(self.input.read(cx).value())
    }

    fn draft_changed(&self, cx: &App) -> bool {
        matches!(self.draft_status(cx), DraftStatus::Changed { .. })
    }

    fn allow_navigation(&mut self, cx: &mut Context<Self>) -> bool {
        if self.busy() {
            return false;
        }
        if self.draft_changed(cx) || self.browsing_formula_sheet() {
            self.status = Some((true, "Apply or revert the current change first.".to_owned()));
            cx.notify();
            return false;
        }
        if self.slide_notes_changed(cx) {
            self.status = Some((true, "Apply the speaker notes first.".into()));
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
        if self.status.as_ref().is_some_and(|(error, _)| *error) {
            self.status = None;
        }
        self.selected_shape = None;
        self.sheet_comment = None;
        self.sheets.grid.clear_drawing_selection();
        self.selection = Some(target);
        self.sheets.grid.set_selection_end(None);
        if let Target::Cell(_, row, column) = target {
            self.go_to.update(cx, |input, cx| {
                input.set_value(
                    format!("{}{}", document::column_label(column), row + 1),
                    window,
                    cx,
                )
            });
        }
        self.draft.baseline = self.edit_value(target).unwrap_or_default();
        self.revert_draft(window, cx);
    }

    fn revert_draft(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.finish_formula_references(window, cx);
        self.sheets.grid.finish_edit();
        self.sheets.formula_suggestion = None;
        self.draft.kind = self.draft.baseline.kind;
        self.input.update(cx, |input, cx| {
            input.set_value(self.draft.baseline.text.clone(), window, cx)
        });
        self.status = None;
        if !self.history.dirty() {
            self.recovery.clear();
        }
        cx.notify();
    }

    fn value(&self, target: Target) -> Option<DraftGridCell> {
        let changes = self.opened.as_ref()?.edits.changes();
        if let Some(edit) = changes.and_then(|changes| changes.get(target)) {
            let text = match edit {
                DraftValue::Text(text) | DraftValue::TextBox { text, .. } => text.clone(),
                _ => return None,
            };
            return Some(DraftGridCell {
                text,
                ..DraftGridCell::default()
            });
        }
        let opened = self.opened.as_ref()?;
        let contents = &opened.contents;
        match (contents, target) {
            (Contents::Workbook { .. }, Target::Cell(tab, row, column)) if tab == self.index => {
                self.workbook_session()?
                    .grid_cell(tab, row, column)
                    .ok()
                    .flatten()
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
                Some(DraftGridCell {
                    text,
                    kind: DraftCellKind::Text,
                })
            }
            _ => None,
        }
    }

    fn edit_value(&self, target: Target) -> Option<DraftGridCell> {
        if let Some(formula) = self.formula(target).and_then(|info| info.formula) {
            return Some(DraftGridCell {
                text: format!("={}", formula.trim_start_matches('=')),
                kind: DraftCellKind::Text,
            });
        }
        let mut value = self.value(target)?;
        if matches!(target, Target::Cell(..)) && value.text.starts_with(['=', '\'']) {
            value.text.insert(0, '\'');
        }
        Some(value)
    }

    fn can_edit_selected_cell(&self) -> bool {
        if self.has_selected_drawing() {
            return false;
        }
        let Some(Target::Cell(sheet, row, column)) = self.selection else {
            return false;
        };
        !self.busy()
            && self
                .workbook_session()
                .is_some_and(|book| book.can_edit_cell(sheet, row, column))
    }

    fn select_tab(&mut self, tab: usize, window: &mut Window, cx: &mut Context<Self>) {
        if tab >= self.tab_count() || !self.allow_navigation(cx) {
            return;
        }
        if self.workbook_session().is_some() {
            self.switch_sheet(tab, window, cx);
        } else if let Some(opened) = &self.opened {
            let edits = opened.edits.clone();
            self.run(
                window,
                cx,
                move || edits.project(tab),
                move |view, projection, window, cx| {
                    view.set_projection(projection);
                    view.index = tab;
                    view.origin = (0, 0);
                    view.paragraph_page = 0;
                    view.selected_shape = None;
                    view.clear_selection(window, cx);
                    view.clear_slide_notes(window, cx);
                    view.sync_slide_geometry(window, cx);
                    view.refresh_slide_thumbnails(window, cx);
                },
            );
        }
    }

    fn switch_sheet(&mut self, tab: usize, window: &mut Window, cx: &mut Context<Self>) {
        if tab == self.index || !self.worksheet_is_visible(tab) || !self.allow_navigation(cx) {
            return;
        }
        self.set_worksheet_grouped(false);
        self.remember_sheet_view();
        self.restore_sheet_view(tab, window, cx);
    }

    fn remap_sheet_views(&mut self, old_names: &[String], new_names: &[String]) -> usize {
        self.remember_sheet_view();
        let positions: BTreeMap<_, _> = new_names
            .iter()
            .enumerate()
            .map(|(index, name)| (name, index))
            .collect();
        let new_index = |old| positions.get(old_names.get(old)?).copied();
        self.sheets.grid.remap_sheet_sizes(new_index);
        self.sheet_views = std::mem::take(&mut self.sheet_views)
            .into_iter()
            .filter_map(|(old, mut state)| {
                let index = new_index(old)?;
                if let Some(Target::Cell(_, row, column)) = state.selection {
                    state.selection = Some(Target::Cell(index, row, column));
                }
                Some((index, state))
            })
            .collect();
        new_index(self.index).unwrap_or_else(|| self.index.min(new_names.len().saturating_sub(1)))
    }

    fn remember_sheet_view(&mut self) {
        self.sheet_views.insert(
            self.index,
            SheetViewState {
                offset: self.sheets.grid.offset(),
                selection: self.selection,
                selection_end: self.sheets.grid.selection_end(),
                gridlines: self.sheets.gridlines,
                show_formulas: self.sheets.show_formulas,
                zoom: self.sheets.zoom,
            },
        );
    }

    fn show_sheet_grid(
        &mut self,
        tab: usize,
        reveal: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<SheetViewState> {
        let book = self.workbook_session()?;
        let layout = book.sheet_layout(tab);
        let frozen_origin = layout.and_then(|layout| layout.frozen_top_left);
        let saved = self.sheet_views.get(&tab).copied();
        let state = saved.unwrap_or(SheetViewState {
            offset: (0., 0.),
            selection: Some(Target::Cell(tab, 0, 0)),
            selection_end: None,
            gridlines: layout.is_none_or(|l| l.show_gridlines),
            show_formulas: false,
            zoom: f32::from(layout.and_then(|l| l.zoom_percent).unwrap_or(100)),
        });
        self.sheets.grid.sync_sheet(tab, layout);
        self.sheets.gridlines = state.gridlines;
        self.sheets.show_formulas = state.show_formulas;
        self.set_sheet_zoom(state.zoom, window, cx);
        if let (None, Some(origin)) = (saved, frozen_origin) {
            self.sheets.grid.jump(origin);
        } else {
            self.sheets.grid.restore_offset(state.offset);
        }
        if reveal {
            self.reveal_worksheet_tab(tab);
        }
        Some(state)
    }

    fn restore_sheet_view(&mut self, tab: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.restore_sheet_view_at(tab, true, window, cx);
    }

    fn restore_sheet_view_at(
        &mut self,
        tab: usize,
        reveal: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(tab) = self.nearest_visible_worksheet(tab) else { return };
        let Some(state) = self.show_sheet_grid(tab, reveal, window, cx) else {
            return;
        };
        let has_cells = self.workbook_session().is_some_and(|book| book.has_cell_grid(tab));
        if self.index != tab {
            self.sheets.grid.clear_border_draw_mode();
        }
        self.index = tab;
        self.origin = self.sheets.grid.origin();
        if let Some(target) = state.selection.filter(|_| has_cells) {
            self.select(target, window, cx);
            self.sheets.grid.set_selection_end(state.selection_end);
        } else {
            self.clear_selection(window, cx);
            cx.notify();
        }
    }

    pub(crate) fn add_sheet(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.allow_navigation(cx) {
            return;
        }
        let Some(mut book) = self.workbook_session().cloned() else {
            return;
        };
        let new_index = match book.add_sheet() {
            Ok(idx) => idx,
            Err(error) => {
                self.status = Some((true, error.to_string()));
                cx.notify();
                return;
            }
        };
        let names = book.sheet_names().to_vec();
        if let Some(opened) = &mut self.opened {
            let previous = std::mem::replace(&mut opened.edits, Edits::Workbook(book));
            let weight = previous.snapshot_weight();
            self.history.apply(previous, weight);
            opened.contents = Contents::Workbook { names };
        }
        self.switch_sheet(new_index, window, cx);
        self.sheets.grid.focus(window, cx);
    }

    fn set_projection(&mut self, projection: Projection) {
        if let Some(opened) = &mut self.opened
            && let (Contents::Slides { layout, .. }, Projection::Slide(replacement)) =
                (&mut opened.contents, projection)
        {
            *layout = replacement;
        }
    }

    fn clear_selection(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.slides.inline = None;
        self.sheet_comment = None;
        self.selection = None;
        self.sheets.grid.clear_drawing_selection();
        self.sheets.grid.set_selection_end(None);
        self.draft.baseline = DraftGridCell::default();
        self.draft.kind = DraftCellKind::default();
        self.input
            .update(cx, |field, cx| field.set_value("", window, cx));
    }

    fn go_to(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let input = self.go_to.read(cx).value();
        let destination = self
            .named_range_target(input.trim())
            .or_else(|| self.address_target(&input));
        let Some((first, last)) = destination else {
            self.status = Some((
                true,
                "Enter a cell, range (A1:B2), or defined name.".to_owned(),
            ));
            cx.notify();
            return;
        };
        self.go_to_range(first, last, window, cx);
    }

    fn apply_input(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.apply_input_and_select(None, window, cx);
    }

    fn apply_input_and_select(
        &mut self,
        destination: Option<Target>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.finish_formula_references(window, cx);
        let DraftStatus::Changed { value, kind } = self.draft_status(cx) else {
            self.sheets.grid.finish_edit();
            cx.notify();
            return;
        };
        let Some(target) = self.selection else {
            return;
        };
        let text = value.to_string();
        let value = match target {
            Target::Cell(..) if !self.can_edit_selected_cell() => {
                if self.can_edit_cell_formula() {
                    self.status = Some((true, "Use Ctrl+Shift+Enter to replace the selected array formula.".into()));
                    cx.notify();
                }
                return;
            }
            Target::Cell(..) if self.selected_cell_uses_text_format() => {
                let text = text.strip_prefix('\'').unwrap_or(&text);
                if text.is_empty() { DraftValue::Blank } else { DraftValue::Text(text.to_owned()) }
            }
            Target::Cell(..) => match DraftValue::parse_cell_editor(text, kind) {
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
        if let Target::Cell(_, row, column) = target
            && let Ok(entry) = value.cell_value()
            && let Some(book) = self.workbook_session()
            && self.grouped_worksheet_targets().into_iter().any(|sheet| {
                !book.accepts_validated_entry(sheet, row, column, entry)
            })
        {
            self.status = Some((true, "Choose a value from the cell's validation list.".into()));
            cx.notify();
            return;
        }
        self.stage_and_select(target, value, destination, window, cx);
    }

    fn selected_cell_uses_text_format(&self) -> bool {
        let Some(Target::Cell(sheet, row, column)) = self.selection else {
            return false;
        };
        self.workbook_session()
            .and_then(|book| book.resolved_cell_style(sheet, row, column))
            .is_some_and(|style| style.number_format_code() == "@")
    }

    fn stage(
        &mut self,
        target: Target,
        value: DraftValue,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.stage_and_select(target, value, None, window, cx);
    }

    fn stage_and_select(
        &mut self,
        target: Target,
        value: DraftValue,
        destination: Option<Target>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.busy() {
            return;
        }
        let Some(opened) = self.opened.as_ref() else {
            return;
        };
        let mut edits = opened.edits.clone();
        let index = self.index;
        let grouped_sheets = if matches!(target, Target::Cell(sheet, ..) if sheet == index) {
            self.grouped_worksheet_targets()
        } else {
            Vec::new()
        };
        let sheet_repeat = match target {
            Target::Cell(_, row, column) => Some(render::SheetRepeat::EnterCell {
                value: value.clone(),
                from: (row, column),
            }),
            _ => None,
        };
        let editing_on_canvas = self.slides.inline.is_some();
        let editing_in_grid = self.sheets.grid.inline_active();
        let expand_table = !matches!(value, DraftValue::Blank) && render::sheet_auto_expand_table_rows(cx);
        let added = match target {
            Target::TextBox(slide, id) => edits.inserted_shape_id(slide, id).is_none(),
            _ => false,
        };
        self.run(
            window,
            cx,
            move || {
                if grouped_sheets.len() > 1
                    && let (Edits::Workbook(book), Target::Cell(_, row, column)) = (&mut edits, target)
                {
                    let value = value.cell_value()?;
                    let changes = grouped_sheets
                        .into_iter()
                        .map(|sheet| skaf_sheets_engine::CellEdit {
                            sheet,
                            row,
                            column,
                            value,
                        })
                        .collect::<Vec<_>>();
                    book.edit_cells(&changes)?;
                } else {
                    edits.stage(target, value)?;
                    if expand_table && let (Edits::Workbook(book), Target::Cell(sheet, row, col)) = (&mut edits, target) {
                        book.expand_table_at_row_entry(sheet, row, col);
                    }
                }
                let projection = edits.project(index)?;
                Ok((edits, projection))
            },
            move |view, (edits, projection), window, cx| {
                if let Some(opened) = &mut view.opened {
                    let previous = std::mem::replace(&mut opened.edits, edits);
                    let weight = previous.snapshot_weight();
                    view.history.apply(previous, weight);
                    if let Some(repeat) = sheet_repeat {
                        view.record_sheet_repeat(repeat);
                    }
                    view.set_projection(projection);
                    if matches!(target, Target::TextBox(..)) {
                        view.selection = Some(target);
                    }
                    view.refresh_input(window, cx);
                    if let Some(Target::Cell(sheet, row, column)) = destination {
                        view.go_to_range((sheet, row, column), (sheet, row, column), window, cx);
                    }
                    if added
                        && let Target::TextBox(slide, id) = target
                        && let Some(shape) = view
                            .opened
                            .as_ref()
                            .and_then(|opened| opened.edits.inserted_shape_id(slide, id))
                    {
                        view.open_slide_input(shape, target, window, cx);
                    } else if editing_on_canvas {
                        view.slides.inline = None;
                        window.focus(&view.focus, cx);
                    } else if editing_in_grid {
                        view.sheets.grid.focus(window, cx);
                    }
                    view.refresh_sheet_results(window, cx);
                    view.sync_slide_geometry(window, cx);
                    view.refresh_slide_thumbnails(window, cx);
                    view.status = Some((false, "Change applied.".to_owned()));
                }
            },
        );
    }

    fn step_history(&mut self, redo: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.sheets.grid.resizing() || !self.allow_navigation(cx) {
            return;
        }
        let Some(entry) = self.history.peek(redo) else {
            return;
        };
        let message = if redo {
            "Change redone."
        } else {
            "Change undone."
        };
        let edits = match entry {
            Entry::Document(edits) => {
                self.invalidate_sheet_macro_recording();
                edits
            }
            Entry::View(resize) => {
                self.sheets.grid.cancel_shift_motion();
                let previous = self.sheets.grid.swap_resize(resize);
                self.history.step_view(previous, redo);
                self.status = Some((false, message.to_owned()));
                cx.notify();
                return;
            }
        };
        let index = match &edits {
            Edits::Slides(_) => edits.presentation().map_or(self.index, |deck| {
                self.index.min(deck.slides().len().saturating_sub(1))
            }),
            Edits::Workbook(book) => self.index.min(book.sheet_names().len().saturating_sub(1)),
        };
        let motion = self.history.peek_metadata(redo).cloned();
        self.run(
            window,
            cx,
            move || {
                let projection = edits.project(index)?;
                Ok((edits, projection))
            },
            move |view, (edits, projection), window, cx| {
                let animation = motion.as_ref().and_then(|motion| motion.prepare_animation(view, redo, cx));
                if let (Edits::Workbook(next), Some(current), Some(group)) =
                    (&edits, view.workbook_session(), view.sheets.worksheet_group.as_ref())
                    && (!current.same_sheet_order(next)
                        || group.clone().any(|sheet| {
                            current.sheet_visibility(sheet) != next.sheet_visibility(sheet)
                        }))
                {
                    view.set_worksheet_grouped(false);
                }
                let (index, sheet_order_changed) = match (&edits, view.workbook_session()) {
                    (Edits::Workbook(next), Some(current))
                        if !current.same_sheet_order(next) =>
                    {
                        let old_names = current.sheet_names().to_vec();
                        (view.remap_sheet_views(&old_names, next.sheet_names()), true)
                    }
                    _ => (index, false),
                };
                if let Some(opened) = &mut view.opened {
                    if let Edits::Workbook(book) = &edits {
                        opened.contents = Contents::Workbook {
                            names: book.sheet_names().to_vec(),
                        };
                    }
                    let previous = std::mem::replace(&mut opened.edits, edits);
                    let weight = previous.snapshot_weight();
                    view.history.step(previous, weight, redo);
                    view.set_projection(projection);
                    if view.workbook_session().is_some() {
                        let count = view.tab_count();
                        view.sheet_views.retain(|sheet, _| *sheet < count);
                        if sheet_order_changed || view.index != index || !view.worksheet_is_visible(view.index) {
                            view.restore_sheet_view(index, window, cx);
                        } else if let Some(Target::Cell(sheet, row, column)) = view.selection {
                            let (anchor_row, anchor_column) = view.resolve_merge_anchor(row, column);
                            if (anchor_row, anchor_column) != (row, column) {
                                view.select(Target::Cell(sheet, anchor_row, anchor_column), window, cx);
                            }
                        }
                    } else if view.index != index {
                        view.index = index;
                        view.selected_shape = None;
                        view.clear_selection(window, cx);
                    }
                    view.clear_slide_notes(window, cx);
                    view.refresh_input(window, cx);
                    if let Some(animation) = animation {
                        animation.play(view, cx);
                    }
                    view.refresh_sheet_results(window, cx);
                    view.sync_slide_geometry(window, cx);
                    view.refresh_slide_thumbnails(window, cx);
                    if !view.history.dirty() {
                        view.recovery.clear();
                    }
                    view.status = Some((false, message.to_owned()));
                }
            },
        );
    }

    fn refresh_input(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(target) = self.selection {
            let current = self.edit_value(target);
            if current.is_none() && matches!(target, Target::TextBox(..)) {
                self.clear_selection(window, cx);
            } else {
                self.draft.baseline = current.unwrap_or_default();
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

    fn focused_input(&self, window: &mut Window, cx: &mut App) -> bool {
        window.has_focused_input(cx)
            || self.input.read(cx).focus_handle(cx).is_focused(window)
            || self.go_to.read(cx).focus_handle(cx).is_focused(window)
            || self.sheets.focused_input(window, cx)
            || self.slides.focused_input(window, cx)
    }

    fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.save_tab(window, cx, |_, _, _| {});
    }

    pub fn save_tab(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
        done: impl FnOnce(Option<PathBuf>, &mut Window, &mut App) + 'static,
    ) {
        if !self.allow_navigation(cx) {
            done(None, window, cx);
            return;
        }
        let Some(opened) = &self.opened else {
            done(None, window, cx);
            return;
        };
        let source = self.source.clone();
        let changes = opened.edits.clone();
        let embedded = self.embedded;
        let directory = self
            .output
            .as_deref()
            .or(source.path.as_deref())
            .and_then(Path::parent)
            .unwrap_or(Path::new("."));
        let dialog = desktop_shell::file_picker::save(window, cx, directory, &source.save_name());
        self.activity = Activity::ChoosingSavePath;
        self.status = None;
        cx.notify();
        cx.spawn_in(window, async move |weak, cx| {
            let selected = dialog.await;
            let _ = cx.update(|window, cx| {
                weak.update(cx, |view, cx| {
                    view.activity = Activity::Idle;
                    let path = match selected {
                        Ok(Some(path)) => path,
                        Ok(None) => {
                            done(None, window, cx);
                            cx.notify();
                            return;
                        }
                        Err(error) => {
                            view.status = Some((true, error.to_string()));
                            done(None, window, cx);
                            cx.notify();
                            return;
                        }
                    };
                    view.run_with_result(
                        Activity::Saving,
                        window,
                        cx,
                        move || {
                            let path = document::save_copy(path, &source, &changes)?;
                            Ok(if embedded {
                                path.canonicalize().unwrap_or(path)
                            } else {
                                path
                            })
                        },
                        |view, result, window, cx| match result {
                            Ok(output) => {
                                view.history.mark_saved();
                                view.recovery.clear();
                                view.status = Some((false, format!("Saved {}", output.display())));
                                view.output = Some(output.clone());
                                done(Some(output), window, cx);
                            }
                            Err(error) => {
                                view.status = Some((true, error.to_string()));
                                done(None, window, cx);
                            }
                        },
                    );
                    cx.notify();
                })
            });
        })
        .detach();
    }
}

pub enum OfficeCommand {
    History(bool),
    Find,
    Copy,
    Paste,
    ShiftCells(bool),
    Focus,
    Zoom(f32),
    ZoomTo(f32),
}

#[cfg(test)]
mod tests {
    use super::{
        DraftCellKind, Edits, Kind, OfficeView, RECOVERY_EXTENSION, RedoOffice, Root, Source, Target,
        UndoOffice, configure_recovery,
    };
    use gpui::{AppContext as _, TestAppContext, VisualTestContext, px, size};
    use skaf_sheets_engine::{CellValue, WorkbookEditor};

    #[gpui::test]
    fn office_document_tab_stays_between_the_docks(cx: &mut TestAppContext) {
        cx.update(|cx| {
            ui::init(cx);
            cx.set_reduce_motion(true);
        });
        let directory = tempfile::tempdir().unwrap();
        for (name, width, bytes) in [
            (
                "sheets.xlsx",
                760.,
                skaf_sheets_engine::new_workbook().unwrap(),
            ),
            (
                "slides.pptx",
                560.,
                skaf_slides_engine::new_presentation().unwrap(),
            ),
        ] {
            let path = directory.path().join(name);
            std::fs::write(&path, bytes).unwrap();
            let window = cx.open_window(size(px(width), px(440.)), |window, cx| {
                let view =
                    cx.new(|cx| OfficeView::new(Source::from_path(path).unwrap(), window, cx));
                Root::new(view, window, cx)
            });
            let mut visual = VisualTestContext::from_window(window.into(), cx);
            visual.run_until_parked();
            visual.update(|window, cx| window.draw(cx).clear(cx));
            let panels = [
                ("office-toggle-navigation", "office-navigation-panel"),
                ("office-toggle-inspector", "office-properties-panel"),
            ];
            for (toggle, panel) in panels {
                if name.ends_with("xlsx") && panel == "office-properties-panel" {
                    assert!(visual.debug_bounds(panel).is_some());
                    continue;
                }
                assert!(visual.debug_bounds(panel).is_none(), "{name}: {panel}");
                let button = visual.debug_bounds(toggle).unwrap();
                visual.simulate_click(button.center(), gpui::Modifiers::default());
                visual.update(|window, cx| window.draw(cx).clear(cx));
            }
            let tabs = visual.debug_bounds("office-document-tab-strip").unwrap();
            let navigation = visual.debug_bounds("office-navigation-panel").unwrap();
            let inspector = visual.debug_bounds("office-properties-panel").unwrap();
            assert_eq!(tabs.top(), navigation.top(), "{name}");
            assert_eq!(tabs.top(), inspector.top(), "{name}");
            assert_eq!(tabs.left(), navigation.right(), "{name}");
            assert_eq!(tabs.right(), inspector.left(), "{name}");
            if name.ends_with("xlsx") {
                let toolbar = visual.debug_bounds("sheets-toolbar").unwrap();
                let formula = visual.debug_bounds("sheets-formula-bar").unwrap();
                let strip = visual.debug_bounds("sheets-tab-strip").unwrap();
                let status = visual.debug_bounds("sheets-status-bar").unwrap();
                assert_eq!(toolbar.bottom(), tabs.top());
                assert_eq!(tabs.bottom(), formula.top());
                assert_eq!(navigation.bottom(), strip.bottom());
                assert_eq!(inspector.bottom(), strip.bottom());
                assert_eq!(strip.left(), navigation.right());
                assert_eq!(strip.right(), inspector.left());
                assert_eq!(strip.bottom(), status.top());
            }
            for (toggle, panel) in panels {
                let button = visual.debug_bounds(toggle).unwrap();
                visual.simulate_click(button.center(), gpui::Modifiers::default());
                visual.update(|window, cx| window.draw(cx).clear(cx));
                assert!(visual.debug_bounds(panel).is_none(), "{name}: {panel}");
            }
            let expanded = visual.debug_bounds("office-document-tab-strip").unwrap();
            assert_eq!(expanded.left(), navigation.left(), "{name}");
            assert_eq!(expanded.right(), inspector.right(), "{name}");
            if name.ends_with("xlsx") {
                let expanded_strip = visual.debug_bounds("sheets-tab-strip").unwrap();
                assert_eq!(expanded_strip.left(), navigation.left());
                assert_eq!(expanded_strip.right(), inspector.right());
            }
        }
    }

    #[gpui::test]
    fn sheets_sidebars_slide_in_and_out(cx: &mut TestAppContext) {
        use std::time::Duration;

        cx.update(|cx| {
            ui::init(cx);
            cx.set_reduce_motion(false);
        });
        let window = cx.open_window(size(px(1080.), px(680.)), |w, cx| {
            let book = cx.new(|cx| {
                let mut book = OfficeView::workbook_tab(None, w, cx);
                book.show_navigation = true;
                book.show_inspector = true;
                book
            });
            Root::new(book, w, cx)
        });
        let mut visual = VisualTestContext::from_window(window.into(), cx);
        visual.run_until_parked();
        let draw = |visual: &mut VisualTestContext| visual.update(|w, cx| w.draw(cx).clear(cx));
        let advance = |visual: &mut VisualTestContext, ms| {
            visual.executor().advance_clock(Duration::from_millis(ms));
            draw(visual);
        };
        let viewport_width = visual.update(|w, _| w.viewport_size().width);
        draw(&mut visual);

        for (left, toggle, panel) in [
            (true, "office-toggle-navigation", "office-navigation-panel"),
            (false, "office-toggle-inspector", "office-properties-panel"),
        ] {
            let occupied = |visual: &mut VisualTestContext| {
                let formula = visual.debug_bounds("sheets-formula-bar").unwrap();
                if left {
                    formula.left()
                } else {
                    viewport_width - formula.right()
                }
            };
            let click = |visual: &mut VisualTestContext| {
                let button = visual.debug_bounds(toggle).unwrap();
                visual.simulate_click(button.center(), gpui::Modifiers::default());
                draw(visual);
            };
            let full_width = occupied(&mut visual);
            click(&mut visual);
            advance(&mut visual, 45);
            let closing = occupied(&mut visual);
            assert!(closing > px(0.) && closing < full_width, "{panel}: {closing:?}");
            assert!(visual.debug_bounds(panel).is_some());
            advance(&mut visual, 195);
            assert_eq!(occupied(&mut visual), px(0.));
            assert!(visual.debug_bounds(panel).is_none());

            click(&mut visual);
            advance(&mut visual, 45);
            let opening = occupied(&mut visual);
            assert!(opening > px(0.) && opening < full_width, "{panel}: {opening:?}");
            assert!(visual.debug_bounds(panel).is_some());
            advance(&mut visual, 195);
            assert_eq!(occupied(&mut visual), full_width);

            click(&mut visual);
            advance(&mut visual, 45);
            let reversing = occupied(&mut visual);
            click(&mut visual);
            assert_eq!(occupied(&mut visual), reversing);
            advance(&mut visual, 195);
            assert_eq!(occupied(&mut visual), full_width);

            visual.update(|_, cx| cx.set_reduce_motion(true));
            click(&mut visual);
            assert_eq!(occupied(&mut visual), px(0.));
            assert!(visual.debug_bounds(panel).is_none());
            visual.update(|_, cx| cx.set_reduce_motion(false));
        }
    }

    #[gpui::test]
    fn sheets_compact_panels_and_status_controls(cx: &mut TestAppContext) {
        cx.update(|cx| {
            ui::init(cx);
            cx.set_reduce_motion(true);
        });
        let window = cx.open_window(size(px(560.), px(440.)), |window, cx| {
            let view = cx.new(|cx| {
                OfficeView::new(
                    Source {
                        kind: Kind::Workbook,
                        path: None,
                        extension: "xlsx",
                    },
                    window,
                    cx,
                )
            });
            Root::new(view, window, cx)
        });
        let mut visual = VisualTestContext::from_window(window.into(), cx);
        visual.run_until_parked();
        visual.update(|window, cx| window.draw(cx).clear(cx));
        let click = |visual: &mut VisualTestContext, selector| {
            let button = visual.debug_bounds(selector).unwrap();
            visual.simulate_click(button.center(), gpui::Modifiers::default());
            visual.update(|window, cx| window.draw(cx).clear(cx));
        };
        let toolbar = visual.debug_bounds("sheets-toolbar").unwrap();
        let tabs = visual.debug_bounds("office-document-tab-strip").unwrap();
        let formula = visual.debug_bounds("sheets-formula-bar").unwrap();
        let strip = visual.debug_bounds("sheets-tab-strip").unwrap();
        let status = visual.debug_bounds("sheets-status-bar").unwrap();
        assert!(visual.debug_bounds("office-properties-panel").is_none());
        assert_eq!(tabs.top(), toolbar.bottom());
        assert_eq!(formula.top(), tabs.bottom());
        assert_eq!(tabs.size.width, toolbar.size.width);
        assert_eq!(strip.size.width, toolbar.size.width);
        assert_eq!(strip.bottom(), status.top());

        click(&mut visual, "sheet-cell-A1");
        visual.simulate_keystrokes("f6");
        visual.update(|w, cx| w.draw(cx).clear(cx));
        assert!(visual.debug_bounds("office-properties-panel").is_some());
        click(&mut visual, "office-toggle-navigation");
        let nav = visual.debug_bounds("office-navigation-panel").unwrap();
        assert!(visual.debug_bounds("office-properties-panel").is_none());
        assert!(nav.top() >= visual.debug_bounds("sheets-tab-strip").unwrap().bottom());
        click(&mut visual, "sheets-find");
        assert!(visual.debug_bounds("office-navigation-panel").is_none());
        let tools = visual.debug_bounds("office-properties-panel").unwrap();
        assert!(tools.top() >= visual.debug_bounds("sheets-tab-strip").unwrap().bottom());
        click(&mut visual, "sheets-back-to-tools");
        assert!(visual.debug_bounds("sheets-tools-navigate").is_some());
        click(&mut visual, "sheets-zoom-percent");
        assert!(visual.debug_bounds("sheets-zoom-input").is_some());
        click(&mut visual, "sheets-reset-zoom");
        assert!(visual.debug_bounds("sheets-zoom-input").is_none());

        click(&mut visual, "sheets-focus");
        assert!(visual.debug_bounds("sheets-toolbar").is_none());
        assert!(visual.debug_bounds("office-navigation-panel").is_none());
        assert!(visual.debug_bounds("sheets-status-bar").is_some());
        click(&mut visual, "sheets-focus");
        assert!(visual.debug_bounds("sheets-toolbar").is_some());
        assert!(visual.debug_bounds("office-properties-panel").is_some());
    }

    #[gpui::test]
    fn worksheet_dragging_headers_selects_full_rows_and_columns(cx: &mut TestAppContext) {
        use super::document::{GRID_COLUMNS, GRID_ROWS};
        use gpui::{Modifiers, MouseButton, MouseMoveEvent, point};

        cx.update(ui::init);
        let mut editor = None;
        let window = cx.open_window(size(px(1080.), px(680.)), |w, cx| {
            let book = cx.new(|cx| OfficeView::workbook_tab(None, w, cx));
            editor = Some(book.clone());
            Root::new(book, w, cx)
        });
        let editor = editor.unwrap();
        let mut view = VisualTestContext::from_window(window.into(), cx);
        let draw = |view: &mut VisualTestContext| {
            view.run_until_parked();
            view.update(|w, cx| w.draw(cx).clear(cx));
        };
        let drag_to = |view: &mut VisualTestContext, position| {
            view.simulate_event(MouseMoveEvent {
                position,
                pressed_button: Some(MouseButton::Left),
                modifiers: Modifiers::default(),
            });
            draw(view);
        };
        let assert_range = |view: &mut VisualTestContext, first, last| {
            view.update(|_, cx| {
                let range = editor.read(cx).selected_range().unwrap();
                assert_eq!((range.first, range.last), (first, last));
            });
        };
        draw(&mut view);
        let column_y = view.debug_bounds("sheet-column-headers").unwrap().center().y;
        let row_x = view.debug_bounds("sheet-row-headers").unwrap().center().x;
        let a1 = view.debug_bounds("sheet-cell-A1").unwrap();
        let b1 = view.debug_bounds("sheet-cell-B1").unwrap();
        let d1 = view.debug_bounds("sheet-cell-D1").unwrap();
        let a2 = view.debug_bounds("sheet-cell-A2").unwrap();
        let a4 = view.debug_bounds("sheet-cell-A4").unwrap();
        let a5 = view.debug_bounds("sheet-cell-A5").unwrap();
        let outside_grid = view.debug_bounds("sheets-formula-bar").unwrap().center();
        let modifiers = Modifiers::default();

        view.simulate_mouse_down(point(b1.center().x, column_y), MouseButton::Left, modifiers);
        assert_range(&mut view, (0, 1), (GRID_ROWS - 1, 1));
        drag_to(&mut view, point(d1.left() + px(1.), column_y));
        assert_range(&mut view, (0, 1), (GRID_ROWS - 1, 3));
        drag_to(&mut view, point(a1.center().x, column_y));
        assert_range(&mut view, (0, 0), (GRID_ROWS - 1, 1));
        view.simulate_mouse_up(outside_grid, MouseButton::Left, modifiers);
        drag_to(&mut view, point(d1.center().x, column_y));
        assert_range(&mut view, (0, 0), (GRID_ROWS - 1, 1));

        view.simulate_mouse_down(point(row_x, a4.center().y), MouseButton::Left, modifiers);
        assert_range(&mut view, (3, 0), (3, GRID_COLUMNS - 1));
        drag_to(&mut view, a2.center());
        assert_range(&mut view, (1, 0), (3, GRID_COLUMNS - 1));
        let row_end = point(row_x, a5.center().y);
        drag_to(&mut view, row_end);
        view.simulate_mouse_up(row_end, MouseButton::Left, modifiers);
        assert_range(&mut view, (3, 0), (4, GRID_COLUMNS - 1));
        drag_to(&mut view, point(row_x, a2.center().y));
        assert_range(&mut view, (3, 0), (4, GRID_COLUMNS - 1));
    }

    #[gpui::test]
    fn worksheet_undoes_and_redoes_row_and_column_resizes_in_edit_order(cx: &mut TestAppContext) {
        use gpui::{Modifiers, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, point};

        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("resize.xlsx");
        std::fs::write(&path, skaf_sheets_engine::new_workbook().unwrap()).unwrap();
        let prepared = super::PreparedOffice::open(path).unwrap();
        cx.update(ui::init);
        let mut editor = None;
        let window = cx.open_window(size(px(1440.), px(800.)), |w, cx| {
            let book = cx.new(|cx| OfficeView::workbook_tab(Some(prepared), w, cx));
            editor = Some(book.clone());
            Root::new(book, w, cx)
        });
        let editor = editor.unwrap();
        let mut view = VisualTestContext::from_window(window.into(), cx);
        let draw = |view: &mut VisualTestContext| {
            view.run_until_parked();
            view.update(|w, cx| w.draw(cx).clear(cx));
        };
        let cell = |view: &mut VisualTestContext| view.debug_bounds("sheet-cell-A1").unwrap();
        let column_handle = |view: &mut VisualTestContext| {
            let header = view.debug_bounds("sheet-column-headers").unwrap();
            point(cell(view).right(), header.center().y)
        };
        let click = |view: &mut VisualTestContext, selector| {
            let position = view.debug_bounds(selector).unwrap().center();
            view.simulate_click(position, Modifiers::default());
            draw(view);
        };
        let drag_to = |view: &mut VisualTestContext, position| {
            view.simulate_event(MouseMoveEvent {
                position,
                pressed_button: Some(MouseButton::Left),
                modifiers: Modifiers::default(),
            });
            draw(view);
        };
        draw(&mut view);
        let original = cell(&mut view).size;

        let column = column_handle(&mut view);
        view.simulate_mouse_down(column, MouseButton::Left, Modifiers::default());
        drag_to(&mut view, column + point(px(24.), px(0.)));
        assert_eq!(cell(&mut view).size.width, original.width + px(24.));
        view.update(|_, cx| assert!(!editor.read(cx).history.can_step(false)));
        let column_end = column + point(px(48.), px(0.));
        drag_to(&mut view, column_end);
        view.simulate_mouse_up(column_end, MouseButton::Left, Modifiers::default());
        draw(&mut view);
        view.update(|_, cx| assert!(!editor.read(cx).tab_dirty(cx)));

        click(&mut view, "sheet-cell-A1");
        view.simulate_keystrokes("f2");
        draw(&mut view);
        view.simulate_input("Resize history sample");
        view.simulate_keystrokes("enter");
        draw(&mut view);
        let header = view.debug_bounds("sheet-row-headers").unwrap();
        let row = point(header.center().x, cell(&mut view).bottom());
        let row_end = row + point(px(0.), px(24.));
        view.simulate_mouse_down(row, MouseButton::Left, Modifiers::default());
        drag_to(&mut view, row_end);
        view.simulate_mouse_up(row_end, MouseButton::Left, Modifiers::default());
        draw(&mut view);
        let resized = size(original.width + px(48.), original.height + px(24.));
        assert_eq!(cell(&mut view).size, resized);

        click(&mut view, "office-undo");
        assert_eq!(cell(&mut view).size, size(resized.width, original.height));
        view.update(|_, cx| assert!(editor.read(cx).value(Target::Cell(0, 0, 0)).is_some()));
        click(&mut view, "office-undo");
        view.update(|_, cx| assert!(editor.read(cx).value(Target::Cell(0, 0, 0)).is_none()));
        assert_eq!(cell(&mut view).size.width, resized.width);
        click(&mut view, "office-undo");
        assert_eq!(cell(&mut view).size, original);
        view.update(|_, cx| assert!(!editor.read(cx).history.can_step(false)));

        let handle = column_handle(&mut view);
        view.simulate_click(handle, Modifiers::default());
        draw(&mut view);
        click(&mut view, "office-redo");
        assert_eq!(cell(&mut view).size.width, resized.width);
        click(&mut view, "office-redo");
        click(&mut view, "office-redo");
        assert_eq!(cell(&mut view).size, resized);
        view.update(|_, cx| assert!(editor.read(cx).value(Target::Cell(0, 0, 0)).is_some()));

        let position = column_handle(&mut view);
        view.simulate_event(MouseDownEvent {
            button: MouseButton::Left,
            position,
            click_count: 2,
            ..Default::default()
        });
        view.simulate_event(MouseUpEvent {
            button: MouseButton::Left,
            position,
            click_count: 2,
            ..Default::default()
        });
        draw(&mut view);
        let fitted = cell(&mut view).size;
        assert!(fitted.width > resized.width);
        click(&mut view, "office-undo");
        assert_eq!(cell(&mut view).size, resized);
        click(&mut view, "office-redo");
        assert_eq!(cell(&mut view).size, fitted);
    }

    #[gpui::test]
    fn worksheet_double_clicks_row_border_to_fit_wrapped_cells(cx: &mut TestAppContext) {
        use gpui::{Modifiers, MouseButton, MouseDownEvent, MouseUpEvent, point};
        use skaf_sheets_engine::WorkbookSession;

        let mut workbook =
            WorkbookSession::open(skaf_sheets_engine::new_workbook().unwrap().into()).unwrap();
        for column in [0, 100] {
            let text = if column == 0 {
                "This text needs more than one line."
            } else {
                "A cell outside the viewport can need more height than any visible cell."
            };
            workbook
                .edit_cell(0, 0, column, CellValue::Text(text))
                .unwrap();
            workbook
                .format_cells(0, (0, column), (0, column), |style| {
                    style.alignment.wrap_text = true;
                })
                .unwrap();
        }
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("row-autofit.xlsx");
        std::fs::write(&path, workbook.save_bytes().unwrap()).unwrap();
        let prepared = super::PreparedOffice::open(path).unwrap();

        cx.update(ui::init);
        let mut editor = None;
        let window = cx.open_window(size(px(1080.), px(680.)), |w, cx| {
            let view = cx.new(|cx| OfficeView::workbook_tab(Some(prepared), w, cx));
            editor = Some(view.clone());
            Root::new(view, w, cx)
        });
        let editor = editor.unwrap();
        let mut view = VisualTestContext::from_window(window.into(), cx);
        let draw = |view: &mut VisualTestContext| {
            view.run_until_parked();
            view.update(|w, cx| w.draw(cx).clear(cx));
        };
        let row_size = |view: &mut VisualTestContext, selector| {
            view.debug_bounds(selector).unwrap().size.height
        };
        draw(&mut view);
        let selected_cells = |view: &mut VisualTestContext| {
            view.update(|_, cx| editor.read(cx).selected_range().map(|range| (range.first, range.last)))
        };
        let selection = selected_cells(&mut view);
        let original = row_size(&mut view, "sheet-cell-A1");
        let neighbor = row_size(&mut view, "sheet-cell-A2");
        let header = view.debug_bounds("sheet-row-headers").unwrap();
        let position = point(
            header.center().x,
            view.debug_bounds("sheet-cell-A1").unwrap().bottom(),
        );
        view.simulate_click(position, Modifiers::default());
        draw(&mut view);
        assert_eq!(row_size(&mut view, "sheet-cell-A1"), original);

        view.simulate_event(MouseDownEvent {
            button: MouseButton::Left,
            position,
            click_count: 2,
            ..Default::default()
        });
        view.simulate_event(MouseUpEvent {
            button: MouseButton::Left,
            position,
            click_count: 2,
            ..Default::default()
        });
        draw(&mut view);
        let fitted = row_size(&mut view, "sheet-cell-A1");
        assert!(
            fitted > original * 4.,
            "the offscreen cell should set the row height"
        );
        assert_eq!(row_size(&mut view, "sheet-cell-A2"), neighbor);
        assert_eq!(selected_cells(&mut view), selection);

        view.dispatch_action(UndoOffice);
        draw(&mut view);
        assert_eq!(row_size(&mut view, "sheet-cell-A1"), original);
        view.dispatch_action(RedoOffice);
        draw(&mut view);
        assert_eq!(row_size(&mut view, "sheet-cell-A1"), fitted);
    }

    #[gpui::test]
    fn worksheet_scrolls_both_axes_without_discarding_an_inline_draft(cx: &mut TestAppContext) {
        use gpui::{Modifiers, ScrollDelta, ScrollEvent, point};

        cx.update(ui::init);
        let mut editor = None;
        let window = cx.open_window(size(px(1080.), px(680.)), |window, cx| {
            let view = cx.new(|cx| OfficeView::workbook_tab(None, window, cx));
            editor = Some(view.clone());
            Root::new(view, window, cx)
        });
        let editor = editor.unwrap();
        let mut view = VisualTestContext::from_window(window.into(), cx);
        let draw = |view: &mut VisualTestContext| {
            view.run_until_parked();
            view.update(|window, cx| window.draw(cx).clear(cx));
        };
        draw(&mut view);
        let grid = view.debug_bounds("office-grid-scroll").unwrap();
        let columns = view.debug_bounds("sheet-column-headers").unwrap();
        let rows = view.debug_bounds("sheet-row-headers").unwrap();
        let a1 = view.debug_bounds("sheet-cell-A1").unwrap();
        view.simulate_click(a1.center(), Modifiers::default());
        view.simulate_keystrokes("f2");
        draw(&mut view);
        assert_eq!(view.debug_bounds("sheet-inline-edit"), Some(a1));
        assert!(view.debug_bounds("sheet-fill-handle").is_none());
        view.simulate_input("This draft is wider than the cell");
        draw(&mut view);
        let expanded = view.debug_bounds("sheet-inline-edit").unwrap();
        let b1 = view.debug_bounds("sheet-cell-B1").unwrap();
        assert_eq!(expanded.origin, a1.origin);
        assert_eq!(expanded.size.height, a1.size.height);
        assert!(expanded.right() > b1.center().x);
        let corner = view.debug_bounds("sheet-inline-selection-corner").unwrap();
        assert_eq!(
            corner.center(),
            point(a1.right() - px(0.5), a1.bottom() - px(0.5)),
        );
        assert!(view.debug_bounds("sheet-fill-handle").is_none());
        view.simulate_click(b1.center(), Modifiers::default());
        draw(&mut view);
        view.update(|_, cx| {
            let book = editor.read(cx);
            assert_eq!(book.selection, Some(Target::Cell(0, 0, 0)));
            assert_eq!(book.input.read(cx).display_map().wrap_row_count(), 1);
        });
        view.simulate_keystrokes("escape f2");
        draw(&mut view);
        assert_eq!(view.debug_bounds("sheet-inline-edit"), Some(a1));
        view.simulate_input("June");
        view.simulate_keystrokes("alt-enter");
        view.simulate_input("2026");
        draw(&mut view);
        let multiline = view.debug_bounds("sheet-inline-edit").unwrap();
        assert_eq!(multiline.origin, a1.origin);
        assert_eq!(multiline.size.width, a1.size.width);
        assert!(multiline.size.height > a1.size.height);
        view.update(|_, cx| {
            let input = editor.read(cx).input.read(cx);
            assert!(input.input_bounds().size.height >= input.line_height().unwrap() * 2);
        });
        view.simulate_event(ScrollEvent {
            position: grid.center(),
            delta: ScrollDelta::Pixels(point(px(-1010.5), px(-601.5))),
            ..Default::default()
        });
        draw(&mut view);
        assert_eq!(view.debug_bounds("sheet-column-headers"), Some(columns));
        assert_eq!(view.debug_bounds("sheet-row-headers"), Some(rows));
        assert!(view.debug_bounds("sheet-cell-A1").is_none());
        assert!(view.debug_bounds("sheet-inline-edit").is_none());
        let next = view.debug_bounds("sheet-cell-Q32").unwrap();
        assert!((next.left() - a1.left() - px(13.5)).abs() <= px(1.));
        assert!((next.top() - a1.top() - px(18.5)).abs() <= px(1.));
        view.update(|window, cx| {
            editor.update(cx, |book, cx| {
                assert_eq!(book.selection, Some(Target::Cell(0, 0, 0)));
                assert_eq!(book.input.read(cx).value().as_str(), "June\n2026");
                assert!(book.draft_changed(cx));
                book.revert_draft(window, cx);
                book.go_to
                    .update(cx, |input, cx| input.set_value("XFD1048576", window, cx));
                book.go_to(window, cx);
            })
        });
        draw(&mut view);
        let end = view.debug_bounds("sheet-cell-XFD1048576").unwrap();
        assert!((end.right() - columns.right()).abs() <= px(1.));
        assert!((end.bottom() - rows.bottom()).abs() <= px(1.));
        view.update(|_, cx| {
            assert_eq!(
                editor.read(cx).selection,
                Some(Target::Cell(0, 1_048_575, 16_383))
            )
        });
        view.simulate_click(end.center(), Modifiers::default());
        view.simulate_keystrokes("f2");
        draw(&mut view);
        let last_value = "Long value at the right edge of the worksheet";
        view.simulate_input(last_value);
        draw(&mut view);
        assert_eq!(view.debug_bounds("sheet-inline-edit"), Some(end));
        view.update(|_, cx| {
            assert!(editor.read(cx).input.read(cx).scroll_offset().x < px(0.));
        });
        view.simulate_keystrokes("enter");
        draw(&mut view);
        view.update(|_, cx| {
            let view = editor.read(cx);
            assert_eq!(
                view.value(Target::Cell(0, 1_048_575, 16_383)).unwrap().text,
                last_value
            );
            assert!(!view.draft_changed(cx));
        });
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
                assert_eq!(view.draft.kind, DraftCellKind::Number);
                assert!(!view.draft_changed(cx));
                view.apply_input(window, cx);
                assert!(!view.busy() && !view.history.dirty());
                view.draft.kind = DraftCellKind::Text;
                assert!(view.draft_changed(cx));
                view.select(Target::Cell(0, 0, 1), window, cx);
                assert_eq!(view.selection, Some(Target::Cell(0, 0, 0)));
                view.revert_draft(window, cx);
                assert_eq!(view.draft.kind, DraftCellKind::Number);
                view.select(Target::Cell(0, 0, 1), window, cx);
                assert_eq!(view.draft.kind, DraftCellKind::Boolean);
                view.select(Target::Cell(0, 0, 2), window, cx);
                assert_eq!(view.draft.kind, DraftCellKind::Text);
                view.draft.kind = DraftCellKind::Number;
                view.apply_input(window, cx);
            })
        });
        visual.run_until_parked();
        visual.update(|_, cx| {
            editor.update(cx, |view, cx| {
                assert!(view.history.dirty() && !view.draft_changed(cx));
                assert_eq!(
                    view.value(Target::Cell(0, 0, 2)).unwrap().kind,
                    DraftCellKind::Number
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
                DraftCellKind::Text
            );
        });
        visual.dispatch_action(RedoOffice);
        visual.run_until_parked();
        visual.update(|_, cx| {
            let view = editor.read(cx);
            assert!(view.history.dirty());
            assert_eq!(
                view.value(Target::Cell(0, 0, 2)).unwrap().kind,
                DraftCellKind::Number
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
                view.draft.kind = DraftCellKind::Number;
                view.input
                    .update(cx, |input, cx| input.set_value("17", w, cx));
                view.apply_input(w, cx);
            })
        });
        view.run_until_parked();
        view.update(|w, cx| w.draw(cx).clear(cx));
        let bold = view.debug_bounds("sheets-bold").unwrap();
        view.simulate_click(bold.center(), gpui::Modifiers::default());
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
                .published_path()
                .unwrap()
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
            Edits::Workbook(session) => {
                assert!(session.cell_style(0, 0, 0).unwrap().font.bold);
                session.cell(0, 0, 0).unwrap().value
            }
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
                .published_path()
                .unwrap()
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
            let tool = visual.debug_bounds("slides-format-tools").unwrap();
            let inspector = visual.debug_bounds("office-toggle-inspector").unwrap();
            assert!(tool.right() <= inspector.left());
            if alignment == ToolbarAlignment::Center {
                assert!((tool.center().x - px(520.)).abs() <= px(2.));
            }
            centers.push(tool.center().x);
        }
        assert!(centers[0] < centers[1] && centers[1] < centers[2]);
    }

    #[gpui::test]
    fn excel_formula_bar_sheet_tabs_and_styled_grid_parity(cx: &mut TestAppContext) {
        use gpui::Modifiers;

        cx.update(ui::init);
        let mut editor = None;
        let window = cx.open_window(size(px(1080.), px(680.)), |w, cx| {
            let view = cx.new(|cx| OfficeView::workbook_tab(None, w, cx));
            editor = Some(view.clone());
            Root::new(view, w, cx)
        });
        let editor = editor.unwrap();
        let mut view = VisualTestContext::from_window(window.into(), cx);
        let draw = |view: &mut VisualTestContext| {
            view.run_until_parked();
            view.update(|w, cx| w.draw(cx).clear(cx));
        };
        draw(&mut view);

        // The compact formula bar expands from its trailing control.
        let bar_before = view.debug_bounds("sheets-formula-bar").unwrap();
        assert_eq!(bar_before.size.height, px(32.));
        assert!(view.debug_bounds("sheets-name-box-menu").is_some());
        assert!(view.debug_bounds("sheets-insert-function").is_some());
        assert!(view.debug_bounds("sheet-fill-handle").is_some());

        let expand = view.debug_bounds("sheets-formula-expand").unwrap();
        view.simulate_click(expand.center(), Modifiers::default());
        draw(&mut view);
        let bar_after = view.debug_bounds("sheets-formula-bar").unwrap();
        assert!(bar_after.size.height > bar_before.size.height);

        // Sheet tab strip '+' adds a new sheet and switches to it; undo removes it.
        let add = view.debug_bounds("sheets-add-tab").unwrap();
        view.simulate_click(add.center(), Modifiers::default());
        draw(&mut view);
        view.update(|_, cx| {
            let book = editor.read(cx);
            assert_eq!(book.index, 1);
            assert_eq!(book.tab_count(), 2);
        });
        view.update(|w, cx| editor.update(cx, |book, cx| book.step_history(false, w, cx)));
        draw(&mut view);
        view.update(|_, cx| {
            let book = editor.read(cx);
            assert_eq!(book.index, 0);
            assert_eq!(book.tab_count(), 1);
        });

        // Full-row and full-column header clicks select all 16,384 columns / 1,048,576 rows.
        let initial_gutter = view.debug_bounds("sheet-row-headers").unwrap().size.width;
        assert_eq!(initial_gutter, px(40.));
        let col_g = view.debug_bounds("sheet-column-headers").unwrap();
        view.simulate_click(
            gpui::point(col_g.left() + px(64. * 2. + 10.), col_g.center().y),
            Modifiers::default(),
        );
        draw(&mut view);
        view.update(|_, cx| {
            let range = editor.read(cx).selected_range().unwrap();
            assert_eq!(range.first, (0, 2));
            assert_eq!(range.last, (super::document::GRID_ROWS - 1, 2));
        });

        // Jumping to row 1,048,576 dynamically widens the row-number gutter to 64 px
        // and clicking a row header selects all the way past Z to XFD.
        view.update(|w, cx| {
            editor.update(cx, |book, cx| {
                book.go_to
                    .update(cx, |input, cx| input.set_value("H1048576", w, cx));
                book.go_to(w, cx);
            })
        });
        draw(&mut view);
        let wide_gutter = view.debug_bounds("sheet-row-headers").unwrap();
        assert_eq!(wide_gutter.size.width, px(64.));
        view.simulate_click(
            gpui::point(wide_gutter.center().x, wide_gutter.bottom() - px(10.)),
            Modifiers::default(),
        );
        draw(&mut view);
        view.update(|_, cx| {
            let range = editor.read(cx).selected_range().unwrap();
            assert_eq!(range.first.1, 0);
            assert_eq!(range.last.1, super::document::GRID_COLUMNS - 1);
        });

        // Pinch and Ctrl+scroll gestures zoom up to 400% and down to 10%.
        let grid = view.debug_bounds("office-grid-scroll").unwrap();
        view.simulate_event(gpui::PinchEvent {
            position: grid.center(),
            delta: 0.5,
            modifiers: Modifiers::default(),
            phase: gpui::TouchPhase::Moved,
        });
        draw(&mut view);
        view.update(|_, cx| {
            assert!((editor.read(cx).sheets.zoom - 150.).abs() < 1.);
        });
        view.update(|w, cx| {
            editor.update(cx, |book, cx| book.set_sheet_zoom(500., w, cx));
        });
        view.update(|_, cx| {
            assert_eq!(editor.read(cx).sheets.zoom, 400.);
        });
        view.simulate_event(gpui::ScrollEvent {
            position: grid.center(),
            delta: gpui::ScrollDelta::Pixels(gpui::point(px(0.), px(-50.))),
            modifiers: Modifiers {
                control: true,
                ..Modifiers::default()
            },
            ..Default::default()
        });
        draw(&mut view);
        view.update(|_, cx| {
            assert!(editor.read(cx).sheets.zoom < 400.);
        });
    }

    #[test]
    fn capture_sheets_excel_parity() -> anyhow::Result<()> {
        let (Some(out), Some(input)) = (
            std::env::var_os("SKAF_SHEETS_SCREENSHOT"),
            std::env::var_os("SKAF_SHEETS_INPUT"),
        ) else {
            return Ok(());
        };
        let prepared = super::PreparedOffice::open(std::path::PathBuf::from(input))?;
        let mut cx = gpui::HeadlessAppContext::with_platform(
            gpui_platform::current_text_system(),
            std::sync::Arc::new(ui::SolarIcons),
            gpui_platform::current_headless_renderer,
        );
        cx.update(|cx| {
            gpui_component::init(cx);
            ui::init(cx);
            cx.set_reduce_motion(true);
        });
        let mut editor = None;
        let format_toolbar = std::env::var_os("SKAF_SHEETS_FORMAT_SCREENSHOT").is_some();
        let merge_menu = std::env::var_os("SKAF_SHEETS_MERGE_MENU").is_some();
        let range = std::env::var_os("SKAF_SHEETS_RANGE_SCREENSHOT").is_some();
        let dark = std::env::var_os("SKAF_SHEETS_DARK").is_some();
        let colors = match std::env::var("SKAF_SHEETS_THEME") {
            Ok(theme) => ui::theme::ThemeValues::import(&theme, dark)?.colors(dark),
            Err(std::env::VarError::NotPresent) => ui::Colors::new(dark),
            Err(error) => return Err(error.into()),
        };
        let width = std::env::var("SKAF_SHEETS_SCREENSHOT_WIDTH")
            .ok()
            .and_then(|value| value.parse::<f32>().ok())
            .unwrap_or(1440.);
        let window = cx.open_window(size(px(width), px(820.)), |w, cx| {
            ui::theme::set_theme(
                colors,
                ui::theme::DEFAULT_FONT_FAMILY.into(),
                w,
                cx,
            );
            let view = cx.new(|cx| {
                let mut view = OfficeView::workbook_tab(Some(prepared), w, cx);
                view.show_navigation = false;
                view.show_inspector = format_toolbar;
                view
            });
            editor = Some(view.clone());
            cx.new(|cx| Root::new(view, w, cx))
        })?;
        cx.run_until_parked();
        cx.advance_clock(std::time::Duration::from_millis(250));
        cx.run_until_parked();
        if let Some(editor) = editor {
            let inline_edit = std::env::var_os("SKAF_SHEETS_INLINE_EDIT").is_some();
            cx.update_window(window.into(), |_, w, cx| {
                editor.update(cx, |view, cx| {
                    if inline_edit {
                        view.select(Target::Cell(0, 1, 1), w, cx);
                        view.sheets.grid.focus(w, cx);
                    } else if merge_menu {
                        view.select(Target::Cell(0, 1, 1), w, cx);
                        view.sheets.grid.set_selection_end(Some((3, 2)));
                        view.sheets.grid.focus(w, cx);
                    } else if format_toolbar {
                        view.select(Target::Cell(0, 0, 0), w, cx);
                        view.sheets.grid.focus(w, cx);
                    } else if range {
                        view.select(Target::Cell(0, 1, 1), w, cx);
                        view.sheets.grid.set_selection_end(Some((15, 6)));
                    } else if std::env::var_os("SKAF_SHEETS_ROW_SCREENSHOT").is_some() {
                        view.select(Target::Cell(view.index, 26, 0), w, cx);
                        view.sheets
                            .grid
                            .set_selection_end(Some((26, super::document::GRID_COLUMNS - 1)));
                    } else if dark {
                        // Select full column G so the proof screenshot verifies column border + light paper in dark mode.
                        view.select(Target::Cell(0, 0, 6), w, cx);
                        view.sheets
                            .grid
                            .set_selection_end(Some((super::document::GRID_ROWS - 1, 6)));
                    } else if std::env::var_os("SKAF_SHEETS_OVERFLOW_TABS").is_some() {
                        for _ in 0..16 {
                            view.add_sheet(w, cx);
                        }
                        view.select_tab(7, w, cx);
                    } else if std::env::var_os("SKAF_SHEETS_SELECT_A1").is_some() {
                        view.select(Target::Cell(0, 0, 0), w, cx);
                    } else {
                        view.select(Target::Cell(0, 13, 6), w, cx);
                    }
                });
                w.draw(cx).clear(cx);
                if inline_edit {
                    w.dispatch_keystroke(gpui::Keystroke::parse("f2").unwrap(), cx);
                }
            })?;
        }
        cx.run_until_parked();
        cx.update_window(window.into(), |_, w, cx| w.draw(cx).clear(cx))?;
        let out = std::path::PathBuf::from(out);
        if merge_menu {
            // This fixed-size toolbar fixture has the merge triangle beside Wrap Text.
            let click = |cx: &mut gpui::HeadlessAppContext, x, y| {
                cx.update_window(window.into(), |_, w, cx| {
                    let position = gpui::point(px(x), px(y));
                    w.dispatch_event(gpui::PlatformInput::MouseDown(gpui::MouseDownEvent {
                        position, button: gpui::MouseButton::Left, click_count: 1, ..Default::default()
                    }), cx);
                    w.dispatch_event(gpui::PlatformInput::MouseUp(gpui::MouseUpEvent {
                        position, button: gpui::MouseButton::Left, click_count: 1, ..Default::default()
                    }), cx);
                })?;
                cx.run_until_parked();
                cx.update_window(window.into(), |_, w, cx| w.draw(cx).clear(cx))?;
                Ok::<_, anyhow::Error>(())
            };
            cx.capture_screenshot(window.into())?.save(out.with_extension("before.png"))?;
            click(&mut cx, 1002., 34.)?;
            cx.capture_screenshot(window.into())?.save(&out)?;
            if let Ok(y) = std::env::var("SKAF_SHEETS_MERGE_PICK_Y") {
                click(&mut cx, 1060., y.parse()?)?;
                cx.capture_screenshot(window.into())?.save(out.with_extension("applied.png"))?;
            }
            return Ok(());
        }
        if let Ok(text) = std::env::var("SKAF_SHEETS_RECORD_EDIT_TEXT") {
            cx.capture_screenshot(window.into())?
                .save(out.with_extension("000.png"))?;
            for (index, character) in text.chars().enumerate() {
                cx.update_window(window.into(), |_, w, cx| {
                    let key = gpui::Keystroke {
                        key: if character == ' ' {
                            "space".into()
                        } else {
                            character.to_string()
                        },
                        key_char: Some(character.to_string()),
                        ..Default::default()
                    };
                    w.dispatch_keystroke(key, cx);
                })?;
                cx.run_until_parked();
                cx.update_window(window.into(), |_, w, cx| w.draw(cx).clear(cx))?;
                cx.capture_screenshot(window.into())?
                    .save(out.with_extension(format!("{:03}.png", index + 1)))?;
            }
        }
        cx.capture_screenshot(window.into())?.save(&out)?;
        if std::env::var_os("SKAF_SHEETS_FORMULA_HOVER_CAPTURE").is_some() {
            let mut selector_app = TestAppContext::single();
            selector_app.app = cx.app.clone();
            let mut selectors = VisualTestContext::from_window(window.into(), &selector_app);
            for (name, selector) in [
                ("cancel", "office-revert"),
                ("apply", "office-apply"),
                ("functions", "sheets-insert-function"),
            ] {
                let position = selectors
                    .debug_bounds(selector)
                    .ok_or_else(|| anyhow::anyhow!("Missing {selector}"))?
                    .center();
                cx.update_window(window.into(), |_, w, cx| {
                    w.dispatch_event(gpui::PlatformInput::MouseMove(gpui::MouseMoveEvent {
                        position,
                        modifiers: gpui::Modifiers::default(),
                        pressed_button: None,
                    }), cx);
                })?;
                cx.run_until_parked();
                cx.update_window(window.into(), |_, w, cx| w.draw(cx).clear(cx))?;
                cx.capture_screenshot(window.into())?.save(out.with_extension(format!("{name}.png")))?;
            }
        }
        Ok(())
    }
}
