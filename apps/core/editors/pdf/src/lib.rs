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
mod dialogs;
mod document;
mod editing;
mod file_picker;
mod forms;
mod geometry;
mod icons;
mod markup;
mod menus;
mod motion;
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
mod word;
mod workspace;
use workspace::{Tabs, View, Zoom};

use ::ui::{Colors, col, icon, row};
use ::ui::{color, home::Format as FileFormat};
use anyhow::{Context as _, Result, anyhow, ensure};
use commands::{ClosePlan, Command, Pick};
use dialogs::{Dialog, Form, SettingsSection};
use gpui::{prelude::*, *};
use gpui_component::{
    Root,
    input::{Input, InputEvent, InputState},
};
use navigation::OpenDocument;
use panels::Panel;
use preferences::{Preferences, theme::ThemeMode};
use preview::Preview;
use skaf_pdf_engine::build_info::APP_NAME;
use skaf_pdf_engine::render::PageText;
use skaf_pdf_engine::{DocId, Document, Edit, Session};
use std::{
    cell::Cell,
    collections::{BTreeSet, HashMap},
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

struct Editor {
    session: Session,
    combine: Option<combine::Workspace>,
    active: Option<DocId>,
    words: word::Words,
    home_return: Option<navigation::OpenDocument>,
    tabs: Tabs,
    document_strip: crate::ui::documents::DocumentStrip,
    prefs: Preferences,
    docs_dictionary_path: Option<PathBuf>,
    reading_history_save: Option<Task<()>>,
    quit_tabs: Option<Vec<(DocId, Option<PathBuf>)>>,
    pub(crate) recovery: crate::settings::Recovery,
    system_reduce_motion: bool,
    colors: Colors,
    missing_recents: BTreeSet<PathBuf>,
    recent_check: Option<Task<()>>,
    left: bool,
    bookmarks: bool,
    panel: Option<Panel>,
    last_panel: Panel,
    metadata_input: Option<panels::MetadataInput>,
    pdf_navigation_width: Option<f32>,
    pdf_inspector_width: Option<f32>,
    compact_navigation_open: bool,
    compact_inspector_open: bool,
    grid: bool,
    focus_mode: Option<canvas::FocusMode>,
    split_setup: Option<outputs::SplitSetup>,
    selection: BTreeSet<usize>,
    organizer: outputs::extract::Organizer,
    tool: Tool,
    content: content::Content,
    review: review::Review,
    markup: markup::Markup,
    last_output: Option<PathBuf>,
    notice_action: Option<Command>,
    no_text: bool,
    gesture: Option<Gesture>,
    selected_text: Option<Range<usize>>,
    preview: Preview,
    tab_previews: preview::TabPreviews,
    canvas_scroll: ScrollHandle,
    page_stack: canvas::PageStack,
    page_toolbar: canvas::PageToolbar,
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
    search: Entity<InputState>,
    search_scroll: ScrollHandle,
    query: String,
    search_version: Arc<AtomicU64>,
    searching: bool,
    fuzzy_search: bool,
    wheel: canvas::Wheel,
    results: Vec<(usize, Range<usize>, ui::FindExcerpt)>,
    result: usize,
    toast: Option<(u64, String)>,
    ticket: u64,
    queued: Vec<PathBuf>,
    opening: bool,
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
        let search = cx.new(|cx| InputState::new(window, cx).placeholder("Find in document"));
        cx.subscribe_in(&search, window, |this, field, ev, _, cx| {
            if matches!(ev, InputEvent::Change) {
                this.find(field.read(cx).value().to_string(), true, cx);
            }
        })
        .detach();
        cx.observe_window_activation(window, |editor, w, cx| {
            if w.is_window_active() && editor.active.is_none() {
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
            session: document::session(),
            combine: None,
            active: None,
            words: Default::default(),
            home_return: None,
            tabs: Tabs::default(),
            document_strip: Default::default(),
            prefs,
            docs_dictionary_path: Preferences::load_custom_dictionary(),
            reading_history_save: None,
            quit_tabs: None,
            recovery: Default::default(),
            system_reduce_motion,
            colors,
            missing_recents: BTreeSet::new(),
            recent_check: None,
            left,
            bookmarks: false,
            panel,
            last_panel: Panel::Tools,
            metadata_input: None,
            pdf_navigation_width: None,
            pdf_inspector_width: None,
            compact_navigation_open: false,
            compact_inspector_open: false,
            grid: false,
            focus_mode: None,
            split_setup: None,
            selection: BTreeSet::new(),
            organizer: outputs::extract::Organizer::new(window, cx),
            tool: Tool::Select,
            content: Default::default(),
            review: Default::default(),
            markup,
            last_output: None,
            notice_action: None,
            no_text: false,
            gesture: None,
            selected_text: None,
            preview: Preview::default(),
            tab_previews: Default::default(),
            canvas_scroll: ScrollHandle::new(),
            page_stack: Default::default(),
            page_toolbar: Default::default(),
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
            search,
            search_scroll: ScrollHandle::new(),
            query: String::new(),
            search_version: Arc::default(),
            searching: false,
            fuzzy_search: false,
            wheel: Default::default(),
            results: vec![],
            result: 0,
            toast: None,
            ticket: 0,
            queued: vec![],
            opening: false,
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
        self.session.get(self.active?)
    }
    fn id(&self) -> Result<DocId> {
        self.active.context("Open a PDF first.")
    }
    fn page(&self) -> usize {
        self.tabs.page(self.active)
    }
    fn count(&self) -> usize {
        self.doc().map_or(0, |d| d.info.pages.len())
    }
    fn dirty(&self) -> bool {
        self.session.docs().iter().any(|doc| doc.dirty)
            || self.words.tabs.values().any(|t| t.needs_save())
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
        if self.panel == Some(Panel::Search) && !self.query.is_empty() {
            // Rebuild the matches without navigating away from the edited page.
            self.find(self.query.clone(), false, cx);
        } else {
            self.reset_search();
        }
    }

    fn edit(&mut self, edit: Edit, cx: &mut Context<Self>) -> Result<()> {
        let page = self.page();
        let id = self.id()?;
        let filling_form = matches!(edit, Edit::SetFieldValue { .. } | Edit::ResetForm { .. });
        self.session.apply(id, edit)?;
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
        self.session.apply(id, edit)?;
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
        Self::with_test_document_and_preferences(Preferences::default(), window, cx)
    }

    fn with_test_document_and_preferences(
        prefs: Preferences,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut editor = Self::new(vec![], prefs, window, cx);
        let pdf = editor.session.create_blank(612., 792., 6).unwrap();
        let id = editor
            .session
            .open("Test document.pdf", None, pdf, None)
            .unwrap();
        editor.switch(Some(id), cx);
        editor
    }
}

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
        DocumentInfo,
        ExportImages,
        ExportText,
        SaveFlattenedCopy,
        PrintFile,
        SaveFile,
        SaveAs,
        NewFile,
        NewPdfFile,
        NewDocument,
        NewSheet,
        NewSlide,
        CloseTab,
        Find,
        FindNext,
        FindPrevious,
        Palette,
        Organize,
        ToggleSidebar,
        ToggleContinuous,
        ToggleFocusMode,
        ToggleTheme,
        UseSystemTheme,
        ToggleCanvasGrid,
        ToggleGridSnap,
        TogglePageSnap,
        ZoomIn,
        ZoomOut,
        FitPage,
        FitWidth,
        ActualSize,
        ToggleFullscreen,
        FirstPage,
        PreviousPage,
        NextPage,
        LastPage,
        GoToPage,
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
    let prefs = Preferences::load();
    menus::install(cx, prefs.alignment);
    cx.open_window(options, move |window, cx| {
        let view = cx.new(|cx| {
            let mut paths = paths;
            while let Ok(mut more) = receive.try_recv() {
                paths.append(&mut more);
            }
            let editor = Editor::new(paths, prefs, window, cx);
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
                if editor.dirty()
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
