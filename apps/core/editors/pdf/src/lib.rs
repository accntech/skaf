//! Skaf's PDF editor, including review of imported PDF copies.
#![forbid(unsafe_code)]
#![cfg_attr(test, recursion_limit = "256")]

mod alignment;
mod autocorrect;
mod canvas;
mod combine;
mod commands;
mod content;
mod cursor;
mod desktop_control_host;
mod dialogs;
mod document;
mod editing;
mod file_picker;
mod forms;
mod geometry;
mod icons;
mod markup;
mod menus;
use desktop_shell::motion;
mod docs_chrome;
mod docs_files;
mod docs_host;
mod navigation;
mod notices;
mod outputs;
mod panels;
mod preferences;
mod preview;
mod qr_code;
mod reading;
mod review;
mod saving;
mod settings;
mod sidebar;
mod stamps;
mod ui;
mod underline;
use desktop_shell::workspace::{Tabs, View, Zoom};
use skaf_docs_ui::{extensions::*, word};

use ::ui::{Colors, col, icon, row};
use ::ui::{color, home::Format as FileFormat};
use anyhow::{Context as _, Result, anyhow, ensure};
use commands::{ClosePlan, Command, Pick};
use dialogs::{Dialog, Form, SettingsSection};
use gpui::{prelude::*, *};
use gpui_component::{
    Root,
    input::{Input, InputEvent, InputState},
    slider::SliderState,
};
use navigation::OpenDocument;
mod office_tabs;
use panels::Panel;
use preferences::{Preferences, theme::ThemeMode};
use preview::Preview;
use skaf_pdf_engine::build_info::APP_NAME;
use skaf_pdf_engine::render::PageText;
use skaf_pdf_engine::{DocId, Document, Edit, Session};
use std::{
    cell::Cell,
    collections::{BTreeMap, BTreeSet, HashMap},
    ops::Range,
    path::PathBuf,
    rc::Rc,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
enum Tool {
    #[default]
    Select,
    Move,
    Pan,
    Text,
    Highlight,
    Underline,
    Pen,
    Note,
    QrCode,
    Box,
    Sign,
    EditText,
    EditImage,
}

struct Gesture {
    start: [f32; 2],
    last: Point<Pixels>,
    points: Vec<[f32; 2]>,
}

struct SearchState {
    no_text: bool,
    search: Entity<InputState>,
    search_scroll: ScrollHandle,
    query: String,
    search_version: Arc<AtomicU64>,
    searching: bool,
    fuzzy_search: bool,
    results: Vec<(usize, Range<usize>, ui::FindExcerpt)>,
    result: usize,
}

struct Notices {
    last_output: Option<PathBuf>,
    notice_action: Option<Command>,
    toast: Option<(u64, String)>,
    ticket: u64,
}

struct OpenFiles {
    missing_recents: BTreeSet<PathBuf>,
    recent_check: Option<Task<()>>,
    queued: Vec<PathBuf>,
    opening: bool,
}

struct PdfDocuments {
    session: Session,
    tabs: Tabs<DocId>,
}

struct Editor {
    combine: Option<combine::Workspace>,
    workspace: desktop_shell::workspace::Workspace<OpenDocument, PdfDocuments, word::Words>,
    office_tabs: BTreeMap<usize, office_tabs::OfficeTab>,
    next_office: usize,
    exit_slideshow_fullscreen: bool,
    prefs: Preferences,
    docs_dictionary_path: Option<PathBuf>,
    reading_history_save: Option<Task<()>>,
    pub(crate) recovery: crate::settings::Recovery,
    system_reduce_motion: bool,
    colors: Colors,
    left: bool,
    bookmarks: bool,
    panel: Option<Panel>,
    last_panel: Panel,
    metadata_input: Option<panels::MetadataInput>,
    compact_navigation_open: bool,
    compact_inspector_open: bool,
    grid: bool,
    focus_mode: Option<canvas::FocusMode>,
    focus_toolbar_position: Option<Point<Pixels>>,
    toolbar_fullscreen: bool,
    toolbar_fullscreen_started: Option<Instant>,
    focus_toolbar_grab: Point<Pixels>,
    split_setup: Option<outputs::SplitSetup>,
    selection: BTreeSet<usize>,
    organizer: outputs::extract::Organizer,
    tool: Tool,
    content: content::Content,
    review: review::Review,
    markup: markup::Markup,
    gesture: Option<Gesture>,
    selected_text: Option<Range<usize>>,
    preview: Preview,
    tab_previews: preview::TabPreviews,
    canvas_scroll: ScrollHandle,
    page_stack: canvas::PageStack,
    zoom_input: Option<Entity<InputState>>,
    zoom_slider: Entity<SliderState>,
    zoom_slider_target: Cell<Option<f32>>,
    nav_scroll: ScrollHandle,
    bookmark_scroll: ScrollHandle,
    grid_scroll: ScrollHandle,
    tools_scroll: ScrollHandle,
    dragging_page: Option<canvas::DragPage>,
    grid_reorder: Option<canvas::GridReorder>,
    page_bounds: Rc<Cell<Bounds<Pixels>>>,
    painted_page: Rc<Cell<Option<canvas::PaintedPage>>>,
    #[cfg(target_os = "macos")]
    paper_cursor: cursor::PaperCursor,
    scale: f32,
    animate_zoom: bool,
    focus: FocusHandle,
    page_input: Entity<InputState>,
    studio: forms::studio::Studio,
    studio_drafts: HashMap<(DocId, usize), forms::studio::Studio>,
    inline_field: Option<forms::ActiveField>,
    comment: Option<review::CommentDraft>,
    dialog: Option<Dialog>,
    closing: Option<Dialog>,
    wheel: canvas::Wheel,
    recognizing: Option<Task<()>>,
    find_ui: SearchState,
    notices: Notices,
    files: OpenFiles,
}

impl Editor {
    fn new(
        paths: Vec<PathBuf>,
        mut prefs: Preferences,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        if prefs.font_family != ::ui::theme::DEFAULT_FONT_FAMILY
            && !::ui::theme::system_font_names(cx).contains(&prefs.font_family)
        {
            prefs.font_family = ::ui::theme::DEFAULT_FONT_FAMILY.into();
        }
        let system_reduce_motion = cx.reduce_motion();
        cx.set_reduce_motion(prefs.reduce_motion || system_reduce_motion);
        let left = prefs.reading.show_sidebar;
        let panel = prefs.reading.show_tools.then_some(Panel::Tools);
        let markup = markup::Markup::from_preferences(&prefs.editing);
        let colors = crate::ui::appearance::apply(&mut prefs, window, cx);
        ::ui::chrome::set_toolbar_alignment(prefs.toolbar_alignment, cx);
        cx.observe_window_appearance(window, |editor, window, cx| {
            if editor.prefs.follow_system {
                editor.colors = crate::ui::appearance::sync_system(&mut editor.prefs, window, cx);
                cx.notify();
            }
        })
        .detach();
        Self::install_input_keys(window, cx);
        let focus = cx.focus_handle();
        window.focus(&focus, cx);
        let page_input = cx
            .new(|cx| InputState::new(window, cx).validate(|text, _| crate::ui::digits_only(text)));
        cx.subscribe_in(&page_input, window, Self::page_input_event)
            .detach();
        let zoom_slider = Self::new_zoom_slider(window, cx);
        let search = cx.new(|cx| InputState::new(window, cx).placeholder("Find in document"));
        cx.subscribe_in(&search, window, |this, field, ev, _, cx| {
            if matches!(ev, InputEvent::Change) {
                this.find(field.read(cx).value().to_string(), true, cx);
            }
        })
        .detach();
        cx.observe_window_activation(window, |editor, w, cx| {
            if w.is_window_active() && editor.pdf_active().is_none() {
                editor.refresh_recents(cx);
            }
            #[cfg(target_os = "macos")]
            if !w.is_window_active() {
                editor.paper_cursor.release();
                editor.markup.cancel_move(cx);
            }
            cx.notify();
        })
        .detach();
        let mut editor = Self {
            combine: None,
            office_tabs: BTreeMap::new(),
            next_office: 0,
            exit_slideshow_fullscreen: false,
            workspace: desktop_shell::workspace::Workspace::new(
                PdfDocuments {
                    session: document::session(),
                    tabs: Tabs::default(),
                },
                word::Words::default(),
            ),
            prefs,
            docs_dictionary_path: Preferences::load_custom_dictionary(),
            reading_history_save: None,
            recovery: Default::default(),
            system_reduce_motion,
            colors,
            left,
            bookmarks: false,
            panel,
            last_panel: Panel::Tools,
            metadata_input: None,
            compact_navigation_open: false,
            compact_inspector_open: false,
            grid: false,
            focus_mode: None,
            focus_toolbar_position: None,
            toolbar_fullscreen: window.is_fullscreen(),
            toolbar_fullscreen_started: None,
            focus_toolbar_grab: Point::default(),
            split_setup: None,
            selection: BTreeSet::new(),
            organizer: outputs::extract::Organizer::new(window, cx),
            tool: Tool::Select,
            content: Default::default(),
            review: Default::default(),
            markup,
            gesture: None,
            selected_text: None,
            preview: Preview::default(),
            tab_previews: Default::default(),
            canvas_scroll: ScrollHandle::new(),
            page_stack: Default::default(),
            zoom_input: None,
            zoom_slider,
            zoom_slider_target: Cell::new(None),
            nav_scroll: ScrollHandle::new(),
            bookmark_scroll: ScrollHandle::new(),
            grid_scroll: ScrollHandle::new(),
            tools_scroll: ScrollHandle::new(),
            dragging_page: None,
            grid_reorder: None,
            page_bounds: Rc::default(),
            painted_page: Rc::default(),
            #[cfg(target_os = "macos")]
            paper_cursor: Default::default(),
            scale: 1.,
            animate_zoom: false,
            focus,
            page_input,
            studio: Default::default(),
            studio_drafts: HashMap::new(),
            inline_field: None,
            comment: None,
            dialog: None,
            closing: None,
            wheel: Default::default(),
            recognizing: None,
            find_ui: SearchState {
                no_text: false,
                search,
                search_scroll: ScrollHandle::new(),
                query: String::new(),
                search_version: Arc::default(),
                searching: false,
                fuzzy_search: false,
                results: vec![],
                result: 0,
            },
            notices: Notices {
                last_output: None,
                notice_action: None,
                toast: None,
                ticket: 0,
            },
            files: OpenFiles {
                missing_recents: BTreeSet::new(),
                recent_check: None,
                queued: vec![],
                opening: false,
            },
        };
        editor.start_recovery(cx);
        editor.refresh_recents(cx);
        if !paths.is_empty() {
            editor.enqueue(paths, window, cx);
        } else {
            use crate::preferences::Startup;
            match editor.prefs.startup {
                Startup::New => editor.dispatch(Command::New(FileFormat::Pdf), window, cx),
                Startup::NewDocument => editor.dispatch(Command::New(FileFormat::Docs), window, cx),
                Startup::NewSheet => editor.dispatch(Command::New(FileFormat::Sheets), window, cx),
                Startup::NewSlide => editor.dispatch(Command::New(FileFormat::Slides), window, cx),
                Startup::Restore if editor.prefs.remember_recent => {
                    let paths = editor
                        .prefs
                        .open_tabs
                        .iter()
                        .filter(|p| p.is_file())
                        .cloned()
                        .collect();
                    editor.enqueue(paths, window, cx);
                }
                Startup::Home | Startup::Restore => {}
            }
        }
        editor
    }

    fn doc(&self) -> Option<&Document> {
        self.workspace.primary.session.get(self.pdf_active()?)
    }
    fn id(&self) -> Result<DocId> {
        self.pdf_active().context("Open a PDF first.")
    }
    fn page(&self) -> usize {
        self.workspace.primary.tabs.page(self.pdf_active())
    }
    fn count(&self) -> usize {
        self.doc().map_or(0, |d| d.info.pages.len())
    }
    fn dirty(&self) -> bool {
        self.workspace
            .primary
            .session
            .docs()
            .iter()
            .any(|doc| doc.dirty)
            || self.workspace.secondary.first_unsaved().is_some()
            || self.office_tabs.values().any(|tab| tab.dirty)
    }
    fn colors(&self) -> Colors {
        self.colors
    }

    fn changed(&mut self, page: usize, cx: &mut Context<Self>) {
        self.content.clear();
        self.preview.clear(cx);
        self.goto(page, cx);
        self.refresh_after_change(cx);
    }

    fn refresh_after_change(&mut self, cx: &mut Context<Self>) {
        self.clear_notice();
        if self.panel == Some(Panel::Search) && !self.find_ui.query.is_empty() {
            // Rebuild the matches without navigating away from the edited page.
            self.find(self.find_ui.query.clone(), false, cx);
        } else {
            self.reset_search();
        }
    }

    fn edit(&mut self, edit: Edit, cx: &mut Context<Self>) -> Result<()> {
        let page = self.page();
        let id = self.id()?;
        let filling_form = matches!(edit, Edit::SetFieldValue { .. } | Edit::ResetForm { .. });
        self.workspace.primary.session.apply(id, edit)?;
        // An XFA answer can reflow the document. Only reuse the visible pages
        // when the engine confirms the completed edit kept their layout.
        if filling_form && self.doc().is_some_and(Document::undo_preserves_pages) {
            self.preview.refresh_preserving_marks();
            self.reset_page_selection(page, cx);
            self.refresh_after_change(cx);
            cx.notify();
        } else {
            self.changed(page, cx);
        }
        Ok(())
    }

    fn apply_canvas_deletion(
        &mut self,
        edit: Edit,
        message: &'static str,
        cx: &mut Context<Self>,
    ) -> Result<()> {
        let page = self.page();
        let id = self.id()?;
        self.workspace.primary.session.apply(id, edit)?;
        self.preview.invalidate();
        self.reset_page_selection(page, cx);
        self.refresh_after_change(cx);
        self.message_with_undo(message, cx);
        Ok(())
    }
}

#[cfg(test)]
impl Editor {
    fn with_test_document(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let mut prefs = Preferences::default();
        prefs.reading.show_sidebar = true;
        prefs.reading.show_tools = true;
        Self::with_test_document_and_preferences(prefs, window, cx)
    }

    fn with_test_document_and_preferences(
        prefs: Preferences,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut editor = Self::new(vec![], prefs, window, cx);
        let pdf = editor
            .workspace
            .primary
            .session
            .create_blank(612., 792., 6)
            .unwrap();
        let id = editor
            .workspace
            .primary
            .session
            .open("Test document.pdf", None, pdf, None)
            .unwrap();
        editor.switch(Some(id), cx);
        editor
    }
}

use desktop_shell::actions::*;

actions!(
    skaf,
    [
        Quit,
        About,
        OpenSettings,
        HideApp,
        HideOthers,
        ShowAllApps,
        OpenFile,
        CombineFiles,
        RecentFiles,
        ShowRecoveryFolder,
        ExportOfficeDocx,
        ExportOfficePptx,
        CheckAccessibility,
        CheckPdfa2b,
        CheckPdfa3b,
        ComparePdf,
        SaveSignatureReport,
        SignPdfCopy,
        RecognizePage,
        RedactSelection,
        CreateRedactedCopy,
        SaveRedactionAudit,
        DocumentInfo,
        ExportImages,
        ExportText,
        SaveFlattenedCopy,
        NewFile,
        NewPdfFile,
        NewDocument,
        NewSheet,
        NewSlide,
        FindNext,
        FindPrevious,
        Palette,
        Organize,
        ToggleTheme,
        UseSystemTheme,
        TogglePageSnap,
        ToggleFullscreen,
        FirstPage,
        LastPage,
        MinimizeWindow,
        ZoomWindow,
        PreviousTab,
        NextTab
    ]
);

pub use ::ui::SolarIcons;

/// Open the editor after the launcher has called [`::ui::init`].
/// Continue accepting files from the desktop after startup.
pub fn open_window(
    cx: &mut App,
    paths: Vec<PathBuf>,
    receive: async_channel::Receiver<Vec<PathBuf>>,
    options: WindowOptions,
) -> Task<Result<WindowHandle<Root>>> {
    open_controlled_window(cx, paths, receive, None, options)
}

pub fn open_controlled_window(
    cx: &mut App,
    paths: Vec<PathBuf>,
    receive: async_channel::Receiver<Vec<PathBuf>>,
    bridge: Option<desktop_control::Receiver>,
    options: WindowOptions,
) -> Task<Result<WindowHandle<Root>>> {
    let prefs = Preferences::load();
    menus::install(cx, prefs.alignment);
    cx.open_window(options, move |window, cx| {
        let view = cx.new(|cx| {
            let mut paths = paths;
            while let Ok(mut more) = receive.try_recv() {
                paths.append(&mut more);
            }
            // Suppress restore and new-file dialogs without persisting a preference change.
            let startup = prefs.startup;
            let mut prefs = prefs;
            if bridge.is_some() {
                prefs.startup = preferences::Startup::Home;
            }
            let mut editor = Editor::new(paths, prefs, window, cx);
            editor.prefs.startup = startup;
            if let Some(bridge) = bridge {
                desktop_control_host::connect(bridge, window, cx);
            }
            cx.spawn_in(window, async move |this, cx| {
                while let Ok(paths) = receive.recv().await {
                    let _ = cx.update(|window, cx| {
                        this.update(cx, |this, cx| {
                            window.activate_window();
                            this.open_paths(paths, window, cx);
                            cx.notify();
                        })
                    });
                }
            })
            .detach();
            editor
        });
        let weak = view.downgrade();
        window.on_window_should_close(cx, move |window, cx| {
            weak.update(cx, |editor, cx| {
                if editor.office_tabs.values().any(|tab| tab.busy)
                    || editor.dirty()
                    || editor.content.is_editing()
                    || editor.comment.is_some()
                    || editor.inline_field.is_some()
                    || editor.markup.draft_changed(cx)
                    || editor.markup.input_focused(window, cx)
                {
                    editor.dispatch(Command::Quit, window, cx);
                    false
                } else {
                    editor.flush_reading_history();
                    editor.remember_open_tabs();
                    true
                }
            })
            .unwrap_or(true)
        });
        cx.new(|cx| Root::new(view, window, cx))
    })
}
