//! Word tabs share the desktop shell with PDFs, never the PDF editing session.
mod internal;
use super::*;
use internal::*;
use skaf_docs::{SaveReplacement, Session as WordSession, Storage, doc::Document as WordDocument};
use std::{collections::BTreeMap, path::Path};

pub(crate) mod background;
pub(crate) mod charts;
pub use charts::data::DataEditor as ChartWorksheet;
pub(crate) mod check_boxes;
pub(crate) mod clipboard_menu;
pub(crate) mod comments;
pub(crate) mod crop;
pub(crate) mod document_tools;
pub(crate) mod drop_cap;
pub(crate) mod equation;
pub(crate) mod exam_choices;
pub use exam_choices::ExamChoices;
pub(crate) mod font_color;
pub(crate) mod font_size;
pub(crate) mod fonts;
pub(crate) mod input;
pub(crate) mod inspector;
pub(crate) mod links;
pub(crate) mod list_marker;
pub(crate) mod live;
pub(crate) mod look;
pub(crate) mod menu;
pub(crate) mod navigation;
pub(crate) mod notes;
pub(crate) mod page;
pub(crate) mod picture;

pub mod printing;
pub(crate) mod prompts;
pub(crate) mod proofing;
mod qr_input;
pub use qr_input::WordQrInput;
pub mod raster;
pub(crate) mod reference_menu;
pub(crate) mod rulers;
pub(crate) mod shapes;
use crate::viewport as stack;
pub(crate) mod style_dialog;
pub use style_dialog::StyleDraft;
pub(crate) mod table;
pub(crate) mod table_menu;
pub(crate) mod toolbar;
pub(crate) mod watermark;

use crate::ui::PAGES_WIDTH;
use skaf_docs::doc::Pos;

fn column_presets() -> [(&'static str, &'static str, serde_json::Value); 5] {
    use serde_json::json;

    [
        ("one", "One", json!({"count": 1})),
        ("two", "Two", json!({"count": 2})),
        ("three", "Three", json!({"count": 3})),
        ("left", "Left (narrow left)", json!({"preset": "left"})),
        ("right", "Right (narrow right)", json!({"preset": "right"})),
    ]
}

struct WordSaveTarget {
    path: PathBuf,
    replacement: Option<SaveReplacement>,
}

#[derive(Debug)]
struct WordSavePreflight(&'static str);

impl std::fmt::Display for WordSavePreflight {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.0)
    }
}

impl std::error::Error for WordSavePreflight {}

pub use crate::actions::{Action, DocsPanel, WordId};

#[derive(Default)]
pub struct Words {
    tabs: BTreeMap<WordId, WordTab>,
    next: usize,
    proof: proofing::Panel,
}

impl Words {
    pub fn get(&self, id: WordId) -> Option<&WordTab> {
        self.tabs.get(&id)
    }

    pub fn ids(&self) -> impl DoubleEndedIterator<Item = WordId> + ExactSizeIterator + '_ {
        self.tabs.keys().copied()
    }

    pub fn iter(&self) -> impl Iterator<Item = (WordId, &WordTab)> + '_ {
        self.tabs.iter().map(|(&id, tab)| (id, tab))
    }

    pub fn len(&self) -> usize {
        self.tabs.len()
    }

    pub fn is_empty(&self) -> bool {
        self.tabs.is_empty()
    }

    pub fn find_by_path(&self, path: &Path) -> Option<WordId> {
        self.iter()
            .find_map(|(id, tab)| (tab.path() == Some(path)).then_some(id))
    }

    pub fn first_unsaved(&self) -> Option<WordId> {
        self.iter()
            .find_map(|(id, tab)| tab.needs_save().then_some(id))
    }

    pub fn set_annotation_author(&mut self, author: &str) {
        for tab in self.tabs.values_mut() {
            tab.session.author.clear();
            tab.session.author.push_str(author);
        }
    }

    pub fn set_autocorrect(&mut self, enabled: bool) {
        for tab in self.tabs.values_mut() {
            set_session_autocorrect(&mut tab.session, enabled);
        }
    }

    #[cfg(feature = "test-support")]
    pub fn test_tab_mut(&mut self, id: WordId) -> Option<&mut WordTab> {
        self.tabs.get_mut(&id)
    }

    #[cfg(feature = "test-support")]
    pub fn test_tabs_mut(&mut self) -> impl Iterator<Item = &mut WordTab> {
        self.tabs.values_mut()
    }
}

struct WordPreview {
    doc: WordDocument,
    selection: skaf_docs::Selection,
    layout: Arc<skaf_docs::layout::DocLayout>,
}

struct InspectorFields {
    page_setup: inspector::PageSetup,
    paragraph_inputs: Option<inspector::ParagraphInputs>,
    author_input: Option<Entity<InputState>>,
    link_inputs: Option<inspector::LinkInputs>,
    table_fields: Option<inspector::TableFields>,
    border_pen: inspector::BorderPen,
    previous_table_panel: Option<(DocsPanel, bool, ScrollHandle)>,
    note_settings: inspector::NoteSettings,
    styles: inspector::Styles,
    page_numbers: inspector::PageNumbers,
}

struct DragState {
    ruler_drag: Option<rulers::RulerDrag>,
    equation_drag: Option<equation::EquationDrag>,
    drop_cap_drag: Option<drop_cap::DropCapDrag>,
}

use crate::state::{FindState, ImeState, ReviewState};

pub struct WordTab {
    session: WordSession,
    storage: Storage,
    save_notice_dismissed: bool,
    live: Option<live::Live>,
    name: String,
    print_range: Option<String>,
    viewport: stack::Viewport,
    word_count: Option<(u64, usize)>,
    panel: DocsPanel,
    picture: picture::State,
    charts: charts::ChartState,
    shapes: shapes::State,
    drop_cap: drop_cap::State,
    watermark: watermark::State,
    background: background::State,
    underline_style: desktop_shell::underline::Style,
    last_case: Option<&'static str>,
    last_border: toolbar::BorderChoice,
    tab_kind: skaf_docs::doc::props::TabAlign,
    outline: bool,
    headings: crate::outline::Outline,
    suggested_headings: Option<(u64, Vec<(skaf_docs::outline::SuggestedHeading, bool)>)>,
    suggested_none_rev: Option<u64>,
    font_picker: Option<fonts::Picker>,
    font_size: font_size::State,
    font_color: font_color::State,
    lists: toolbar::ListState,
    selected_list_marker: Option<(skaf_docs::doc::StoryRef, skaf_docs::doc::props::NumRef)>,
    page_input: Entity<InputState>,
    inspector: bool,
    pages: bool,
    table: table::Picker,
    comment_preview: comments::State,
    equation: Option<equation::EquationEditor>,
    note_origin: Option<notes::Origin>,
    inspector_scroll: ScrollHandle,
    collapsed_groups: std::collections::HashSet<&'static str>,
    autofill: inspector::Autofill,
    autofill_preview: Option<(u64, Rc<WordPreview>)>,
    autofill_pages: Option<bool>,
    bounds: Rc<Cell<Bounds<Pixels>>>,
    rasters: raster::Rasters,
    nav_scroll: ScrollHandle,
    thumbnails: BTreeMap<usize, page::CachedPage>,
    review_ui: ReviewState,
    find_ui: FindState,
    ime: ImeState,
    fields: InspectorFields,
    drags: DragState,
}

impl WordTab {
    pub fn path(&self) -> Option<&Path> {
        self.storage.path()
    }

    pub fn display_name(&self) -> &str {
        &self.name
    }

    pub fn is_encrypted(&self) -> bool {
        self.storage.is_encrypted()
    }

    pub fn reading_view(&self) -> &View {
        &self.viewport.view
    }

    pub fn zoom_percent(&self) -> f32 {
        self.viewport.zoom_percent()
    }

    pub fn zoom_target(&self) -> f32 {
        self.viewport.zoom_target()
    }

    pub fn page_input(&self) -> &Entity<InputState> {
        &self.page_input
    }

    pub fn recovery_revision(&self) -> Option<(u64, u64)> {
        (self.session.dirty && !self.storage.read_only())
            .then(|| (self.session.rev(), self.session.password_rev()))
    }

    pub fn recovery_snapshot(&self) -> Option<skaf_docs::WordRecovery> {
        self.storage.recovery_snapshot(&self.session.doc)
    }

    pub fn has_pending_input(&self) -> bool {
        self.ime.composition.is_some()
            || self.equation.is_some()
            || !self.ime.preedit.is_empty()
            || self.showing_autofill_preview()
    }

    pub fn check_can_manage_password(&self) -> Result<()> {
        ensure!(
            self.live.is_none(),
            "Leave live editing before changing the opening password."
        );
        ensure!(!self.storage.read_only(), "This document is read-only.");
        Ok(())
    }

    fn save_directory(&self) -> PathBuf {
        self.storage
            .path()
            .and_then(Path::parent)
            .map(Path::to_owned)
            .or_else(dirs::document_dir)
            .unwrap_or_default()
    }

    fn proof_open(&self) -> bool {
        self.inspector && self.panel == DocsPanel::Proof
    }

    pub fn command_enabled(&self, id: &str) -> bool {
        if self.storage.read_only() && matches!(id, "insert.editHeader" | "insert.editFooter") {
            return false;
        }
        if id == "picture.crop" && !self.session.also_selected.is_empty() {
            return false;
        }
        self.session.registry.get(id).is_some_and(|spec| {
            (!spec.mutates || (!self.storage.read_only() && !self.showing_autofill_preview()))
                && (spec.enabled)(&self.session).is_none()
        })
    }

    #[cfg(feature = "test-support")]
    pub fn caret_window_point(&mut self, pos: &Pos) -> Option<Point<Pixels>> {
        let caret = self.session.layout().caret_on(pos, 0)?;
        let origin = self.bounds.get().origin + self.viewport.stack.sheet(caret.page).origin;
        Some(
            origin
                + point(
                    px(caret.x * self.viewport.stack.scale),
                    px((caret.top + caret.height * 0.5) * self.viewport.stack.scale),
                ),
        )
    }
}

#[cfg(feature = "test-support")]
impl WordTab {
    pub fn session(&self) -> &WordSession {
        &self.session
    }

    pub fn session_mut(&mut self) -> &mut WordSession {
        &mut self.session
    }

    pub fn storage(&self) -> &Storage {
        &self.storage
    }

    pub fn viewport(&self) -> &stack::Viewport {
        &self.viewport
    }

    pub fn viewport_mut(&mut self) -> &mut stack::Viewport {
        &mut self.viewport
    }

    pub fn nav_scroll(&self) -> &ScrollHandle {
        &self.nav_scroll
    }

    pub fn print_range(&self) -> Option<&str> {
        self.print_range.as_deref()
    }
}

fn set_session_autocorrect(session: &mut WordSession, enabled: bool) {
    let options = &mut session.prefs.autocorrect;
    options.replace_text = enabled;
    options.bullets = enabled;
    options.numbering = enabled;
}

fn select_page(session: &mut WordSession, page: usize) {
    if let Some(pos) = session
        .layout()
        .hit(page, 0., 0., skaf_docs::doc::StoryRef::Body)
    {
        session.set_selection(skaf_docs::Selection::caret(pos));
        session.page_hint = page;
    }
}

pub trait WordEditorExt: crate::Host {
    fn word(&self) -> Option<&WordTab> {
        self.words().tabs.get(&self.active_word()?)
    }

    /// Finish the active editing interaction before another editor takes over.
    fn deactivate_word(&mut self, cx: &mut Context<Self>) {
        self.end_word_input();
        self.close_word_proof();
        if let Some(id) = self.active_word() {
            self.words_mut().park_pages(id, cx);
        }
    }

    fn present_word(
        &mut self,
        doc: WordDocument,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<WordId> {
        self.add_word(Storage::default(), doc, w, cx);
        self.word_mut()?.name = "Presented copy.docx".into();
        self.active_word()
    }

    fn presented_word_status(&mut self, id: WordId) -> Option<(usize, usize, bool)> {
        if self.active_word() != Some(id) {
            return None;
        }
        let tab = self.word_mut()?;
        Some((
            tab.viewport.view.page + 1,
            tab.session.layout().pages.len(),
            tab.needs_save(),
        ))
    }

    #[cfg(feature = "test-support")]
    fn test_word_mut(&mut self) -> Option<&mut WordTab> {
        self.word_mut()
    }

    fn add_word(
        &mut self,
        storage: Storage,
        doc: WordDocument,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.words_mut().next += 1;
        let id = WordId(self.words().next);
        let mut session = skaf_docs::editor_session(doc);
        let repaired_name = storage.repaired_copy_name();
        session.dirty = repaired_name.is_some();
        session.default_user_dict_path = self.dictionary_path();
        session.user_dict_path = self.dictionary_path();
        set_session_autocorrect(&mut session, self.autocorrect());
        session.author = self.annotation_author().to_owned();
        let view = self.reading_view(storage.path(), session.layout().pages.len());
        if view.page > 0 {
            select_page(&mut session, view.page);
        }
        let reveal = (view.page > 0).then_some(stack::Reveal::Page(motion::PageJump::Instant));
        let wide = !crate::ui::compact_workspace(f32::from(w.viewport_size().width));
        let name = storage
            .path()
            .map(Self::name)
            .or(repaired_name)
            .unwrap_or_else(|| format!("Document {}.docx", id.0));
        let inspector_find = cx.new(|cx| InputState::new(w, cx).placeholder("Find in document"));
        cx.subscribe_in(&inspector_find, w, move |this, field, event, w, cx| {
            let Some(tab) = this
                .word_mut()
                .filter(|tab| &tab.find_ui.inspector_find == field)
            else {
                return;
            };
            if !matches!(event, InputEvent::Change | InputEvent::PressEnter { .. }) {
                return;
            }
            tab.find_ui.pending_inspector_find = None;
            let text = field.read(cx).value();
            let params = serde_json::json!({"text":text.as_str(),"special":false});
            if text.is_empty() || matches!(event, InputEvent::PressEnter { .. }) {
                this.apply_word("edit.find", params, false, w, cx);
                return;
            }

            let delay = cx
                .background_executor()
                .timer(std::time::Duration::from_millis(130));
            tab.find_ui.pending_inspector_find = Some(cx.spawn_in(w, async move |editor, cx| {
                delay.await;
                let _ = cx.update(|w, cx| {
                    let _ = editor.update(cx, |editor, cx| {
                        let active = editor.active_word() == Some(id);
                        let Some(tab) = editor.words_mut().tabs.get_mut(&id) else {
                            return;
                        };
                        tab.find_ui.pending_inspector_find = None;
                        if active && tab.inspector && tab.panel == DocsPanel::Find {
                            editor.apply_word("edit.find", params, false, w, cx);
                        }
                        cx.notify();
                    });
                });
            }));
            cx.notify();
        })
        .detach();
        let page_input = cx.new(|cx| InputState::new(w, cx));
        cx.subscribe_in(&page_input, w, move |this, field, event, w, cx| {
            if this.active_word() == Some(id) && matches!(event, InputEvent::PressEnter { .. }) {
                if let Ok(n) = field.read(cx).value().trim().parse::<usize>() {
                    this.dispatch(Command::Word(Action::Page(n.saturating_sub(1))), w, cx);
                }
                w.focus(this.focus(), cx);
                cx.notify();
            }
        })
        .detach();
        let inspector_comment = cx.new(|cx| {
            gpui_component::input::TextareaState::new(w, cx)
                .rows(2)
                .placeholder("Add a comment…")
        });
        desktop_shell::autocorrect::attach(
            &inspector_comment,
            w,
            cx,
            |editor| editor.autocorrect(),
            skaf_docs::plain_autocorrect,
        );
        cx.subscribe_in(&inspector_comment, w, move |this, _field, event, w, cx| {
            if this.active_word() == Some(id) {
                match event {
                    InputEvent::PressEnter {
                        secondary: true, ..
                    } => {
                        this.submit_word_comment(w, cx);
                    }
                    InputEvent::Change | InputEvent::Focus | InputEvent::Blur => {
                        cx.notify();
                    }
                    _ => {}
                }
            }
        })
        .detach();
        let font_size = font_size::State::new(id, w, cx);
        let autofill = inspector::Autofill::from_doc(&session.doc, storage.path());
        let inspector = wide && self.reading_tools();
        let pages = wide && self.reading_sidebar();
        let panel = if wide {
            DocsPanel::Format
        } else {
            DocsPanel::Tools
        };
        let paragraph_inputs =
            (panel == DocsPanel::Format).then(|| inspector::ParagraphInputs::new(w, cx));
        self.words_mut().tabs.insert(
            id,
            WordTab {
                name,
                print_range: None,
                live: None,
                session,
                storage,
                save_notice_dismissed: false,
                viewport: stack::Viewport {
                    view,
                    rulers: true,
                    reveal,
                    ..Default::default()
                },
                word_count: None,
                panel,
                picture: Default::default(),
                charts: Default::default(),
                shapes: Default::default(),
                drop_cap: Default::default(),
                watermark: Default::default(),
                background: Default::default(),
                underline_style: Default::default(),
                last_case: None,
                last_border: toolbar::BorderChoice::BOTTOM,
                tab_kind: Default::default(),
                outline: false,
                headings: Default::default(),
                suggested_headings: None,
                suggested_none_rev: None,
                font_picker: None,
                font_size,
                font_color: Default::default(),
                lists: Default::default(),
                selected_list_marker: None,
                page_input,
                inspector,
                pages,
                table: table::Picker::new(cx),
                comment_preview: Default::default(),
                equation: None,
                note_origin: None,
                inspector_scroll: Default::default(),
                collapsed_groups: Default::default(),
                autofill,
                autofill_preview: None,
                autofill_pages: None,
                bounds: Default::default(),
                rasters: Default::default(),
                nav_scroll: Default::default(),
                thumbnails: Default::default(),
                review_ui: ReviewState {
                    inspector_comment,
                    visible_comments: 30,
                    requested_comment: None,
                    review_filter: inspector::CommentFilter::Open,
                    reply_drafts: BTreeMap::new(),
                    edit_drafts: BTreeMap::new(),
                    expanded_comments: std::collections::HashSet::new(),
                    confirm_bulk_changes: None,
                },
                find_ui: FindState {
                    inspector_find,
                    replacement: cx.new(|cx| InputState::new(w, cx).placeholder("Replace with")),
                    fuzzy_before_replace: None,
                    pending_inspector_find: None,
                    find_results_scroll: gpui::UniformListScrollHandle::new(),
                },
                ime: ImeState {
                    input_epoch: 0,
                    preedit: String::new(),
                    composition: None,
                },
                fields: InspectorFields {
                    page_setup: Default::default(),
                    paragraph_inputs,
                    author_input: None,
                    link_inputs: None,
                    table_fields: None,
                    border_pen: Default::default(),
                    previous_table_panel: None,
                    note_settings: Default::default(),
                    styles: Default::default(),
                    page_numbers: Default::default(),
                },
                drags: DragState {
                    ruler_drag: None,
                    equation_drag: None,
                    drop_cap_drag: None,
                },
            },
        );
        self.restore_tab_pin(id);
        self.switch_word(id, cx);
        w.focus(self.focus(), cx);
    }

    fn switch_word(&mut self, id: WordId, cx: &mut Context<Self>) {
        if self.active_word() != Some(id) && self.words().tabs.contains_key(&id) {
            self.deactivate_document(cx);
            self.activate_word(id);
            cx.notify();
        }
    }

    fn close_word(&mut self, id: WordId, quit: bool, cx: &mut Context<Self>) {
        self.remove_recovery(id);
        if self.active_word() == Some(id) {
            self.leave_focus_mode();
            self.close_word_proof();
        }
        self.remove_tab_pin(id, quit, cx);
        if let Some(mut tab) = self.words_mut().tabs.remove(&id) {
            tab.rasters.retain(0..0, cx);
            tab.clear_thumbnails(cx);
            if quit {
                self.remember_closed_word(id, tab.storage.path().map(Path::to_owned));
            }
        }
        if self.active_word() == Some(id) {
            self.reset_zoom_input();
            let previous = self.words().ids().next_back();
            if let Some(previous) = previous {
                self.activate_word(previous);
            } else {
                self.resume_document(cx);
            }
        }
        cx.notify();
    }

    fn run_word(
        &mut self,
        id: &str,
        params: serde_json::Value,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.apply_word(id, params, true, w, cx);
    }

    fn word_escape(&mut self, w: &mut Window, cx: &mut Context<Self>) -> bool {
        if let Some(tab) = self.word_mut() {
            let focused = tab.comment_preview.has_focus(w, cx);
            if tab.comment_preview.dismiss() {
                if focused {
                    w.focus(self.focus(), cx);
                }
                cx.notify();
                return true;
            }
        }
        if let Some(tab) = self.word()
            && tab.inspector
            && tab.panel == DocsPanel::Properties
            && let Some(input) = &tab.fields.author_input
            && input.focus_handle(cx).is_focused(w)
        {
            self.finish_word_author(false, w, cx);
            return true;
        }
        if let Some(tab) = self.word_mut()
            && tab.selected_list_marker.take().is_some()
        {
            cx.notify();
            return true;
        }
        if self.dismiss_word_equation(w, cx) || self.finish_sampling(w, cx) {
            return true;
        }
        if let Some(tab) = self.word_mut()
            && tab.table.custom()
        {
            tab.table.cancel();
            w.focus(&tab.table.focus, cx);
            cx.notify();
            return true;
        }
        if let Some(tab) = self.word_mut()
            && tab.inspector
            && tab.panel == DocsPanel::Review
            && (tab.review_ui.confirm_bulk_changes.take().is_some()
                || !tab.review_ui.reply_drafts.is_empty()
                || !tab.review_ui.edit_drafts.is_empty())
        {
            tab.review_ui.reply_drafts.clear();
            tab.review_ui.edit_drafts.clear();
            w.focus(self.focus(), cx);
            cx.notify();
            return true;
        }
        if let Some(tab) = self.word_mut()
            && (tab.shapes.cancel()
                || tab.cancel_crop()
                || tab.picture.drag.take().is_some()
                || tab.drags.equation_drag.take().is_some()
                || tab.table.cancel())
        {
            w.focus(self.focus(), cx);
            cx.notify();
            return true;
        }
        if self
            .word_mut()
            .and_then(|tab| tab.fields.paragraph_inputs.as_mut())
            .is_some_and(inspector::ParagraphInputs::cancel_scrub)
        {
            cx.notify();
            return true;
        }
        if self.finish_shape_text(w, cx) {
            return true;
        }
        if self.cancel_word_ruler(cx) {
            return true;
        }
        let Some(t) = self.word() else {
            return false;
        };
        if t.ime.composition.is_some() {
            return false;
        }
        let narrow = crate::ui::compact_workspace(f32::from(w.viewport_size().width));
        if t.session.in_header_footer() && self.focus().is_focused(w) {
            self.run_word("insert.closeHeader", serde_json::json!({}), w, cx);
        } else if self.focus_continuous().is_some() {
            self.dispatch(Command::ToggleFocusMode, w, cx);
        } else if t.inspector && (narrow || t.panel == DocsPanel::Find) {
            self.dispatch(Command::Word(Action::ClosePanel), w, cx);
        } else if narrow && t.pages {
            self.dispatch(Command::Word(Action::Pages), w, cx);
        } else if !self.focus().is_focused(w) {
            w.focus(self.focus(), cx);
        } else {
            return false;
        }
        true
    }

    fn word_command(
        &mut self,
        cmd: &Command,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<bool> {
        use Command::*;
        if matches!(
            cmd,
            ToggleFocusMode
                | Search
                | Next(_)
                | Word(
                    Action::Heading(_)
                        | Action::Page(_)
                        | Action::EditSection(_)
                        | Action::Panel(_)
                        | Action::TogglePanel(_)
                        | Action::InsertQrCode
                        | Action::EditQrCode
                )
        ) && self.word().is_some()
            && !self.commit_word_equation(w, cx)
        {
            return Ok(true);
        }
        match cmd {
            Word(Action::Switch(id)) => self.switch_word(*id, cx),
            Word(Action::Close(id)) => self.request_close(*id, w, cx),
            _ if self.word().is_none() => return Ok(false),
            ToggleFocusMode => {
                if self.focus_continuous().is_none() {
                    self.end_word_input();
                }
                self.toggle_focus_mode(w)?;
            }
            ToggleContinuous if self.focus_continuous().is_some() => {
                self.toggle_focus_continuous();
            }
            GoToPage => self.focus_page_input(w, cx),
            Fit | Width | Zoom(_) | ZoomTo(_) | Actual => {
                use desktop_shell::workspace::Zoom as ViewZoom;
                let tab = self.word_mut().context("Open a Word document first.")?;
                let zoom = match cmd {
                    Fit => ViewZoom::Fit,
                    Width => ViewZoom::Width,
                    Zoom(factor) => {
                        ViewZoom::Scale((tab.viewport.zoom_target() * factor).clamp(0.12, 6.))
                    }
                    ZoomTo(scale) => ViewZoom::Scale(scale.clamp(0.12, 6.)),
                    _ => ViewZoom::Scale(1.),
                };
                tab.viewport.set_zoom(zoom);
            }
            Save(new) => self.save_word(*new, false, None, w, cx)?,
            Word(Action::InsertEquation) => self.open_word_equation(w, cx),
            Word(Action::EditEquation) => self.edit_word_equation_at_caret(w, cx),
            Word(Action::InsertQrCode | Action::EditQrCode) => {
                self.show(
                    Form::WordQrCode {
                        editing: matches!(cmd, Word(Action::EditQrCode)),
                    },
                    w,
                    cx,
                );
            }
            Word(Action::FormatExamChoices) => self.open_exam_choices(w, cx),
            Word(Action::Protect | Action::RemovePassword) => {
                let tab = self.word().context("Open a Word document first.")?;
                tab.check_can_manage_password()?;
                let id = self.active_word().context("No Word document")?;
                let form = if matches!(cmd, Word(Action::RemovePassword)) {
                    ensure!(
                        tab.storage.is_encrypted(),
                        "This document has no opening password."
                    );
                    Form::RemoveWordPassword(id)
                } else {
                    Form::ProtectWord(id)
                };
                self.show(form, w, cx);
            }
            Word(Action::StartSectionOnPage(page)) => self.run_word(
                "layout.break",
                serde_json::json!({"beforePage": page}),
                w,
                cx,
            ),
            Word(Action::EditSection(page)) => {
                let page = *page;
                self.word_command(&Word(Action::Page(page)), w, cx)?;
                if let Some(tab) = self.word_mut() {
                    tab.fields.page_setup.target_section();
                }
                self.word_command(&Word(Action::Panel(DocsPanel::Layout)), w, cx)?;
            }
            Word(Action::RemoveSection(section)) => self.run_word(
                "layout.removeSectionBreak",
                serde_json::json!({"section": section}),
                w,
                cx,
            ),
            Word(Action::InsertCheckBox) => self.run_word(
                "developer.checkBox",
                serde_json::json!({"checklist":true}),
                w,
                cx,
            ),
            Word(Action::Export) => self.save_word(true, true, None, w, cx)?,
            Undo | Redo if self.restore_word_fraction_history(matches!(cmd, Redo), w, cx) => {}
            Undo | Redo | SelectAll | Word(Action::Run(_)) => {
                let id = match cmd {
                    Undo => "edit.undo",
                    Redo => "edit.redo",
                    Word(Action::Run(id)) => *id,
                    _ => "select.all",
                };
                self.run_word(id, serde_json::json!({}), w, cx);
            }
            Word(Action::Clipboard(action)) => self.word_clipboard(action, w, cx),
            Copy => self.word_clipboard("copy", w, cx),
            Search
            | Word(
                Action::FindReplace
                | Action::TogglePanel(_)
                | Action::Panel(_)
                | Action::ClosePanel
                | Action::Rulers
                | Action::Outline(_)
                | Action::Heading(_)
                | Action::Pages
                | Action::Page(_),
            )
            | ToggleContinuous
            | Next(_) => {
                if matches!(
                    cmd,
                    Search
                        | Word(
                            Action::FindReplace
                                | Action::Pages
                                | Action::Panel(_)
                                | Action::TogglePanel(_)
                        )
                ) {
                    self.leave_focus_mode();
                }
                let narrow = crate::ui::compact_workspace(f32::from(w.viewport_size().width));
                let focus = self.focus().clone();
                let focused = self.focus_continuous().is_some();
                let continuous = self.view_continuous();
                let Some(t) = self.word_mut() else {
                    return Ok(true);
                };
                match cmd {
                    Search
                    | Word(Action::FindReplace)
                    | Word(Action::Panel(_) | Action::TogglePanel(_) | Action::ClosePanel) => {
                        let open_panel = t.inspector.then_some(t.panel);
                        t.restore_picture_panel();
                        t.restore_table_panel();
                        let panel = match cmd {
                            Search | Word(Action::FindReplace) => DocsPanel::Find,
                            Word(Action::Panel(panel) | Action::TogglePanel(panel)) => *panel,
                            _ => t.panel,
                        };
                        t.inspector = match cmd {
                            Word(Action::TogglePanel(_)) => open_panel != Some(panel),
                            Word(Action::ClosePanel) => false,
                            _ => true,
                        };
                        let restore_autofill = t.inspector && panel == DocsPanel::Mail;
                        if !restore_autofill {
                            t.autofill.leave_preview();
                            t.autofill_preview = None;
                        }
                        t.session.view.styles_pane = t.inspector && panel == DocsPanel::Styles;
                        if !t.inspector || panel != DocsPanel::Layout {
                            t.fields.page_setup.dismiss();
                        }
                        if !t.inspector || panel != DocsPanel::Review {
                            t.review_ui.confirm_bulk_changes = None;
                            t.review_ui.requested_comment = None;
                        }
                        if !t.inspector || panel != DocsPanel::Properties {
                            t.fields.author_input = None;
                        }
                        t.lists.dismiss();
                        t.table.reset();
                        t.shapes.cancel();
                        t.fields.link_inputs =
                            (t.inspector && panel == DocsPanel::Link).then(|| {
                                // The newly focused field must be visible, including when editing an existing link.
                                t.collapsed_groups.remove(inspector::LinkInputs::SECTION);
                                inspector::LinkInputs::new(&t.session, w, cx)
                            });
                        if t.panel != panel {
                            t.inspector_scroll = Default::default();
                            t.fields.paragraph_inputs = (panel == DocsPanel::Format)
                                .then(|| inspector::ParagraphInputs::new(w, cx));
                            t.panel = panel;
                        }
                        let was_fuzzy = t.session.find.fuzzy;
                        if t.inspector && panel == DocsPanel::Find {
                            if matches!(cmd, Word(Action::FindReplace)) {
                                t.find_ui
                                    .fuzzy_before_replace
                                    .get_or_insert(t.session.find.fuzzy);
                                t.session.find.fuzzy = false;
                            } else if let Some(fuzzy) = t.find_ui.fuzzy_before_replace.take() {
                                t.session.find.fuzzy = fuzzy;
                            }
                        }
                        if narrow && t.inspector && !t.inspector_below_page(w) {
                            t.pages = false;
                        }
                        if t.inspector && panel == DocsPanel::Find {
                            let query = t.find_ui.inspector_find.read(cx).value();
                            let refresh = !query.is_empty()
                                && (t.sidebar_find_matches(cx).is_none()
                                    || t.session.find.fuzzy != was_fuzzy);
                            w.focus(&t.find_ui.inspector_find.focus_handle(cx), cx);
                            if refresh {
                                t.find_ui.pending_inspector_find = None;
                                self.apply_word(
                                    "edit.find",
                                    serde_json::json!({"text":query.as_str(),"special":false}),
                                    false,
                                    w,
                                    cx,
                                );
                            }
                        } else if let Some(link) = &t.fields.link_inputs
                            && t.command_enabled("insert.link")
                        {
                            link.focus(w, cx);
                        } else if t.inspector
                            && panel == DocsPanel::Table
                            && t.command_enabled("insert.table")
                        {
                            w.focus(&t.table.focus, cx);
                        } else {
                            w.focus(&focus, cx);
                        }
                        if restore_autofill {
                            self.restore_autofill_source(w, cx);
                        }
                    }
                    Word(Action::Rulers) => {
                        t.drags.ruler_drag = None;
                        t.viewport.rulers = !t.viewport.rulers;
                    }
                    Word(Action::Outline(outline)) => {
                        if t.outline != *outline {
                            t.outline = *outline;
                            t.nav_scroll = Default::default();
                            t.viewport.stack.thumbnail = None;
                            t.viewport.stack.thumbnail_scroll = None;
                        }
                    }
                    Word(Action::Heading(pos)) => {
                        if let Some(caret) = t.session.layout().caret_on(pos, 0) {
                            t.session
                                .set_selection(skaf_docs::Selection::caret(pos.clone()));
                            t.session.page_hint = caret.page;
                            t.viewport.view.page = caret.page;
                            t.viewport.reveal = Some(stack::Reveal::Caret);
                            if narrow {
                                t.pages = false;
                            }
                            w.focus(&focus, cx);
                            w.notify_text_selection_changed(&focus);
                        }
                    }
                    Word(Action::Pages) => {
                        if let Some(visible) = t.autofill_page_rail(narrow) {
                            t.autofill_pages = Some(!visible);
                        } else {
                            t.pages = !t.pages;
                            if narrow && !t.inspector_below_page(w) {
                                t.inspector = false;
                                t.table.reset();
                            }
                        }
                    }
                    Word(Action::Page(_)) | Next(_) => {
                        let page = match cmd {
                            Word(Action::Page(p)) => *p,
                            Next(d) => t.viewport.view.page.saturating_add_signed(*d as isize),
                            _ => t.viewport.view.page,
                        };
                        t.ime.input_epoch = t.ime.input_epoch.wrapping_add(1);
                        t.ime.composition = None;
                        t.ime.preedit.clear();
                        if let Some(frame) = t.autofill_frame() {
                            t.viewport.view.page =
                                page.min(frame.layout.pages.len().saturating_sub(1));
                            if narrow && !focused {
                                t.autofill_pages = Some(false);
                            }
                        } else {
                            t.viewport.view.page =
                                page.min(t.session.layout().pages.len().saturating_sub(1));
                            select_page(&mut t.session, t.viewport.view.page);
                            if narrow && !focused {
                                t.pages = false;
                            }
                        }
                        t.viewport.reveal_page(continuous, cx);
                        w.focus(&focus, cx);
                    }
                    ToggleContinuous => t.viewport.view.continuous = !t.viewport.view.continuous,
                    _ => return Ok(false),
                }
            }
            _ => return Ok(false),
        }
        self.sync_word_proof(cx);
        Ok(true)
    }

    fn save_word(
        &mut self,
        as_new: bool,
        export: bool,
        close: Option<ClosePlan>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<()> {
        let id = self.active_word().context("No Word document")?;
        if !self.commit_word_equation(w, cx) {
            return Ok(());
        }
        self.save_word_tab(id, as_new, export, close, w, cx)
    }
}
impl<T: crate::Host> WordEditorExt for T {}

trait WordEditorOps: crate::Host {
    fn end_word_input(&mut self) {
        if let Some(t) = self.word_mut() {
            t.font_picker = None;
            t.font_size.dismiss();
            t.font_color.dismiss();
            t.lists.dismiss();
            t.selected_list_marker = None;
            t.drags.ruler_drag = None;
            t.picture.drag = None;
            t.drags.equation_drag = None;
            t.cancel_crop();
            t.table.reset();
            t.shapes.cancel();
            t.comment_preview.dismiss();
            t.review_ui.confirm_bulk_changes = None;
            if let Some(inputs) = &mut t.fields.paragraph_inputs {
                inputs.cancel_edit();
            }
            t.ime.input_epoch = t.ime.input_epoch.wrapping_add(1);
            t.ime.composition = None;
            t.ime.preedit.clear();
        }
    }

    fn word_mut(&mut self) -> Option<&mut WordTab> {
        let id = self.active_word()?;
        self.words_mut().tabs.get_mut(&id)
    }

    fn word_command_enabled(&self, id: &str) -> bool {
        self.word().is_some_and(|tab| tab.command_enabled(id))
    }

    fn apply_word(
        &mut self,
        id: &str,
        params: serde_json::Value,
        focus_document: bool,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.apply_word_operation((id, params), None, focus_document, w, cx);
    }

    fn apply_word_operation(
        &mut self,
        (id, params): (&str, serde_json::Value),
        proof_action: Option<proofing::CommandTarget>,
        focus_document: bool,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.word().is_some_and(|tab| {
            tab.showing_autofill_preview()
                && tab
                    .session
                    .registry
                    .get(id)
                    .is_some_and(|spec| spec.mutates)
        }) {
            self.message("Close the Autofill preview to edit the template.", cx);
            return;
        }
        let sidebar_action = proof_action.is_some();
        let original = self.words_mut().proof.detail.as_ref().and_then(|detail| {
            proof_action.as_ref()?;
            detail["text"].as_str().map(str::to_owned)
        });
        let track_proof_f7 = self.word().is_some_and(WordTab::proof_open);
        let toggle_at = id == "developer.toggleCheckBox" && params.get("at").is_some();
        if !toggle_at && !self.commit_word_equation(w, cx) {
            return;
        }
        let insert_note = notes::is_insert(id);
        let compact_note =
            insert_note && crate::ui::compact_workspace(f32::from(w.viewport_size().width));
        if self.word().is_some_and(|t| t.ime.composition.is_some()) {
            self.end_word_input();
        }
        let Some(t) = self.word_mut() else { return };
        let marker_format = t.list_marker_format(id, &params);
        let (id, params) = marker_format.map_or((id, params), |patch| ("list.formatLevel", patch));
        if t.storage.read_only()
            && (t.session.registry.get(id).is_some_and(|s| s.mutates)
                || matches!(id, "edit.undo" | "edit.redo"))
        {
            self.message(
                "This document is read-only. You can save an unchanged copy.",
                cx,
            );
            return;
        }
        if insert_note && t.session.story() != skaf_docs::doc::StoryRef::Body {
            self.message(
                "Place the cursor in the document body to insert a note.",
                cx,
            );
            return;
        }
        let pending = if matches!(id, "edit.undo" | "picture.reset" | "picture.change") {
            t.picture.look.take()
        } else {
            None
        };
        let keeps_marker = (id == "list.formatLevel" && params["format"].as_str() != Some("none"))
            || (id == "para.indents" && params.get("list").is_some());
        if !keeps_marker {
            t.selected_list_marker = None;
        }
        let cancelled_only = id == "edit.undo" && pending.as_ref().is_some_and(|p| p.current(t));
        let save_after = pending.and_then(|p| p.save);
        if cancelled_only {
            if let Some((as_new, export, close)) = save_after
                && let Err(error) = self.save_word(as_new, export, close, w, cx)
            {
                self.error(error, w, cx);
            }
            cx.notify();
            return;
        }
        if self.queue_picture_look(id, &params, focus_document, w, cx) {
            return;
        }
        let Some(t) = self.word_mut() else { return };
        t.shapes.cancel();
        if matches!(id, "styles.pane" | "view.stylesPane") {
            t.session.view.styles_pane = t.inspector && t.panel == DocsPanel::Styles;
        }
        let rev = t.session.rev();
        // A plain U or keyboard shortcut reuses this tab's last choice.
        let params = if id == "format.underline"
            && params.get("style").is_none()
            && params.get("value").is_none()
        {
            toolbar::underline_toggle(t)
        } else {
            params
        };
        let check_box_before = if toggle_at {
            params.get("at").and_then(|at| {
                let at = serde_json::from_value(at.clone()).ok()?;
                let end = t.session.doc.control_at(&at)?.end.off;
                Some((at, end))
            })
        } else {
            None
        };
        use proofing::CommandTarget;
        use skaf_docs::proofing as engine_proof;
        let mut f7 = None;
        let result = match proof_action {
            Some(CommandTarget::Replace(selected, replacement)) => {
                let Some(original) = original else { return };
                engine_proof::apply_suggestion(
                    &mut t.session,
                    selected.report.key,
                    &selected.issue,
                    &original,
                    &replacement,
                )
            }
            Some(CommandTarget::Dictionary(selected)) => {
                let Some(original) = original else { return };
                engine_proof::apply_dictionary(
                    &mut t.session,
                    selected.report.key,
                    &selected.issue,
                    &original,
                    true,
                )
            }
            Some(CommandTarget::Continue(selected)) => {
                if engine_proof::ProofKey::current(&t.session) == selected.report.key {
                    engine_proof::run_next(&mut t.session, &params, Some(&selected.issue)).map(
                        |(result, issue)| {
                            f7 = Some(issue);
                            result
                        },
                    )
                } else {
                    Ok(serde_json::json!({"stale": true}))
                }
            }
            None if id == "review.spelling" && track_proof_f7 => {
                engine_proof::run_next(&mut t.session, &params, None).map(|(result, issue)| {
                    f7 = Some(issue);
                    result
                })
            }
            None if id == "insert.chart" => charts::run_chart_insert(&mut t.session, &params),
            None => t.session.run(id, &params),
        };
        let result = match result {
            Ok(value) => value,
            Err(e) => {
                if id == "para.formatExamChoices"
                    && let Some(dialog) = self.dialog_mut()
                    && dialog.body.exam_choices().is_some()
                {
                    *dialog.error = Some(e.to_string());
                    cx.notify();
                    return;
                }
                self.word_error(e, cx);
                return;
            }
        };
        if matches!(id, "styles.pane" | "view.stylesPane" | "styles.apply")
            && (id != "styles.apply" || params.get("style").is_none())
        {
            let show = t.session.view.styles_pane;
            let showing = t.inspector && t.panel == DocsPanel::Styles;
            if show != showing {
                let action = if show {
                    Action::Panel(DocsPanel::Styles)
                } else {
                    Action::ClosePanel
                };
                self.dispatch(Command::Word(action), w, cx);
            }
            return;
        }
        if sidebar_action && result["stale"] == true {
            self.refresh_word_proof(cx);
            return;
        }
        if t.session.rev() != rev {
            t.review_ui.confirm_bulk_changes = None;
            let comments = &t.session.doc.comments;
            t.review_ui.reply_drafts.retain(|(id, part), _| {
                comments
                    .get(id)
                    .is_some_and(|c| c.part == *part && !c.resolved)
            });
            t.review_ui
                .edit_drafts
                .retain(|(id, part), _| comments.get(id).is_some_and(|c| c.part == *part));
            t.review_ui
                .expanded_comments
                .retain(|id| comments.contains_key(id));
        }
        if matches!(
            id,
            "chart.type"
                | "chart.legend"
                | "chart.title"
                | "chart.dataLabels"
                | "chart.colors"
                | "edit.undo"
                | "edit.redo"
        ) {
            t.retarget_chart_style(id, w, cx);
        }
        if matches!(
            id,
            "arrange.bounds" | "arrange.wrap" | skaf_docs::drawing::LOCK_POSITION
        ) {
            // Moving to another paragraph or adding a lock bookmark can change the
            // object's offset. Keep its aspect setting through this geometry edit.
            if let Some((pos, _)) = skaf_docs::object_selection(&t.session)
                && let Some(inputs) = &mut t.picture.inputs
                && t.picture.selected.as_ref() == Some(&inputs.pos)
            {
                inputs.pos = pos;
            }
            t.retarget_chart_inputs();
        }
        if let Some((at, old_end)) = check_box_before
            && let Some(control) = t.session.doc.control_at(&at)
        {
            t.sync_equation_after_checkbox(&at, old_end, control.end.off, rev);
        }
        if insert_note {
            t.note_origin = None;
            if compact_note && t.panel == DocsPanel::Notes {
                // On a narrow window the inspector is a drawer over the page.
                t.inspector = false;
            }
        }
        if matches!(
            id,
            skaf_docs::drawing::MOVE_SELECTION
                | skaf_docs::drawing::DISTRIBUTE_SELECTION
                | skaf_docs::drawing::ALIGN_TO_KEY
                | skaf_docs::drawing::MATCH_SIZE
                | skaf_docs::drawing::MATCH_POSITION
                | skaf_docs::drawing::MATCH_ROTATION
                | skaf_docs::drawing::MATCH_FLIP
                | skaf_docs::drawing::MATCH_STYLE
                | skaf_docs::drawing::LOCK_POSITION
                | "arrange.align"
        ) && let Some(extras) = result.get("alsoSelected")
        {
            t.session.also_selected = serde_json::from_value(extras.clone()).unwrap_or_default();
        }
        if matches!(
            id,
            skaf_docs::drawing::ALIGN_TO_KEY
                | skaf_docs::drawing::MATCH_SIZE
                | skaf_docs::drawing::MATCH_POSITION
                | skaf_docs::drawing::MATCH_ROTATION
                | skaf_docs::drawing::MATCH_FLIP
                | skaf_docs::drawing::MATCH_STYLE
        ) && let Some((pos, key_revision)) = &mut t.picture.key_object
            && *key_revision == rev
            && serde_json::to_value(pos).is_ok_and(|key| params["key"] == key)
        {
            *key_revision = t.session.rev();
        }
        if matches!(id, "para.bullets" | "para.defineBullet" | "list.use")
            && let Some(n) = toolbar::paragraph_state(t).0.numbering
            && let Some(level) = t.session.doc.numbering.level(n.num(), n.level())
            && level.format == skaf_docs::doc::section::NumFormat::Bullet
        {
            t.lists.remember(level, n.level());
        }
        if id == "insert.picture" || (id == "insert.qrCode" && result.get("canvasMember").is_none())
        {
            t.select_inserted_picture();
        }
        let link_warning = id == "insert.link" && result.get("warning").is_some();
        let formats_viewed_page =
            matches!(id, "layout.orientation" | "layout.size" | "layout.margins")
                && params["apply"] == "page";
        let layout = t.session.layout();
        let inline_comment = !focus_document
            && matches!(id, "review.reply" | "review.editComment" | "review.resolveComment");
        if !matches!(id, "insert.drawingAt" | "file.properties")
            && !inline_comment
            && !(sidebar_action && matches!(id, "review.ignoreAll" | "review.addToDictionary"))
            && !formats_viewed_page
            && !toggle_at
            && let Some(caret) = layout.caret_on(&t.session.sel.drag.end, t.session.page_hint)
        {
            t.viewport.view.page = caret.page;
            t.session.page_hint = caret.page;
            t.viewport.reveal = Some(stack::Reveal::Caret);
        }
        t.viewport.view.page = t
            .viewport
            .view
            .page
            .min(layout.pages.len().saturating_sub(1));
        let replacing = matches!(id, "edit.replace" | "edit.replaceAll");
        let find_open = t.inspector && t.panel == DocsPanel::Find;
        if find_open && (replacing || t.session.rev() != rev) {
            let selection = t.session.sel.ordered();
            if let Ok(index) = t.session.find_results().binary_search(&selection) {
                t.session.find.current = index;
            }
        }
        let find = ((id.starts_with("edit.find") || replacing) && find_open)
            .then(|| t.find_ui.inspector_find.focus_handle(cx));
        if find.is_some() && !t.session.find.results.is_empty() {
            t.find_ui
                .find_results_scroll
                .scroll_to_item(t.session.find.current, gpui::ScrollStrategy::Nearest);
        }
        let mut open_print = false;
        let mut open_find = None;
        for request in t.session.ui_requests.drain(..) {
            match request["open"].as_str() {
                Some("print") => open_print = true,
                Some("replace") => open_find = Some(Command::Word(Action::FindReplace)),
                Some("find") => open_find = Some(Command::Search),
                _ if request["focus"] == "navSearch" => open_find = Some(Command::Search),
                _ => {}
            }
        }
        if t.session.rev() != rev {
            w.notify_text_input_changed(self.focus());
        } else {
            w.notify_text_selection_changed(self.focus());
        }
        if focus_document {
            w.focus(find.as_ref().unwrap_or(self.focus()), cx);
        }
        if id == "edit.replaceAll"
            && let Some(count) = result["replaced"].as_u64()
        {
            let message = match count {
                0 => "No matches replaced.".to_owned(),
                1 => "Replaced 1 match.".to_owned(),
                _ => format!("Replaced {count} matches."),
            };
            self.message(message, cx);
        }
        if let Some(issue) = f7 {
            self.show_proof_f7(issue, result, cx);
        } else {
            self.sync_word_proof(cx);
        }
        if link_warning {
            self.message("Linked the selection using its original text.", cx);
        }
        if open_print {
            self.dispatch(Command::Ask(Form::Print), w, cx);
        }
        if let Some(command) = open_find {
            self.dispatch(command, w, cx);
        }
        if let Some((as_new, export, close)) = save_after
            && let Err(error) = self.save_word(as_new, export, close, w, cx)
        {
            self.error(error, w, cx);
        }
        cx.notify();
    }

    fn save_word_tab(
        &mut self,
        id: WordId,
        as_new: bool,
        export: bool,
        close: Option<ClosePlan>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<()> {
        if let Some(pending) = self
            .words_mut()
            .tabs
            .get_mut(&id)
            .and_then(|t| t.picture.look.as_mut())
        {
            pending.save = Some((as_new, export, close));
            return Ok(());
        }
        let tab = &self.words().tabs[&id];
        if !as_new
            && tab.storage.can_overwrite()
            && let Some(path) = tab.storage.path()
        {
            let target = WordSaveTarget {
                path: path.to_owned(),
                replacement: None,
            };
            return self.finish_word_save(id, target, false, close, w, cx);
        }
        let revision = (tab.session.rev(), tab.session.password_rev());
        let dir = self
            .save_folder(tab.storage.path())
            .unwrap_or_else(|| tab.save_directory());
        let name = if export {
            Path::new(&tab.name)
                .with_extension("pdf")
                .to_string_lossy()
                .into_owned()
        } else if tab.storage.path().is_none() {
            tab.name.clone()
        } else {
            tab.storage.suggested_name()
        };
        // An omitted suffix means the format proposed by the save sheet.
        // In particular, an unchanged DOCM/DOTM copy must retain its flavor.
        let suffix = Path::new(&name).extension().map(|ext| ext.to_os_string());
        let chosen = desktop_shell::file_picker::save(w, cx, &dir, &name);
        cx.spawn_in(w, async move |this, cx| {
            let answer = chosen.await;
            let _ = cx.update(|w, cx| {
                this.update(cx, |this, cx| {
                    let result = answer.and_then(|path| {
                        let Some(mut path) = path else {
                            this.cancel_quit();
                            return Ok(());
                        };
                        if path.extension().is_none()
                            && let Some(suffix) = suffix
                        {
                            path.set_extension(suffix);
                        }
                        this.check_word_save_revision(id, revision)?;
                        this.check_word_save_target(id, &path)?;
                        let extension = path.extension().and_then(|ext| ext.to_str());
                        let supported_format = extension.is_some_and(|ext| {
                            if export {
                                ext.eq_ignore_ascii_case("pdf")
                            } else {
                                ext.eq_ignore_ascii_case("docx")
                                    || (!this.words().tabs[&id].storage.is_encrypted()
                                        && ext.eq_ignore_ascii_case("dotx"))
                            }
                        });
                        let replacement = if supported_format
                            && !this.words().tabs[&id].storage.is_source(&path)
                        {
                            SaveReplacement::prepare(&path)?
                        } else {
                            None
                        };
                        let target = WordSaveTarget { path, replacement };
                        if target.replacement.is_none() {
                            return this.finish_word_save(id, target, export, close, w, cx);
                        }
                        let answer =
                            desktop_shell::file_picker::confirm_replace(w, cx, &target.path);
                        cx.spawn_in(w, async move |this, cx| {
                            let replace = answer.await;
                            let _ = cx.update(|w, cx| {
                                this.update(cx, |this, cx| {
                                    if !replace {
                                        this.cancel_quit();
                                        return;
                                    }
                                    let result = this
                                        .check_word_save_revision(id, revision)
                                        .and_then(|()| {
                                            this.finish_word_save(id, target, export, close, w, cx)
                                        });
                                    if let Err(error) = result {
                                        this.report_word_save_picker_error(error, w, cx);
                                    }
                                })
                            });
                        })
                        .detach();
                        Ok(())
                    });
                    if let Err(error) = result {
                        this.report_word_save_picker_error(error, w, cx);
                    }
                })
            });
        })
        .detach();
        Ok(())
    }
}
impl<T: crate::Host> WordEditorOps for T {}

trait WordEditorLocal: crate::Host {
    fn report_word_save_picker_error(
        &mut self,
        error: anyhow::Error,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.cancel_quit();
        if error.is::<skaf_docs::SaveAsRequired>() {
            self.message(error.to_string(), cx);
        } else if error.is::<WordSavePreflight>() || error.is::<skaf_docs::InvalidSaveExtension>() {
            self.notice_error(error, cx);
        } else {
            self.error(error, w, cx);
        }
    }

    fn check_word_save_revision(&self, id: WordId, revision: (u64, u64)) -> Result<()> {
        ensure!(
            self.words()
                .tabs
                .get(&id)
                .is_some_and(|t| (t.session.rev(), t.session.password_rev()) == revision),
            WordSavePreflight("This document changed. Save it again.")
        );
        Ok(())
    }

    fn check_word_save_target(&self, id: WordId, path: &Path) -> Result<()> {
        ensure!(
            !self.output_targets_open_tab(path, id),
            WordSavePreflight("Choose a different name from the open file.")
        );
        Ok(())
    }

    fn finish_word_save(
        &mut self,
        id: WordId,
        destination: WordSaveTarget,
        export: bool,
        close: Option<ClosePlan>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<()> {
        let WordSaveTarget { path, replacement } = destination;
        self.check_word_save_target(id, &path)?;
        let tab = self
            .words_mut()
            .tabs
            .get_mut(&id)
            .context("Document was closed")?;
        if export {
            tab.storage
                .export_pdf_selected(&path, &tab.session.doc, replacement)?;
            self.report_saved_output(&path, true, cx);
        } else {
            let previous = tab.storage.path().map(PathBuf::from);
            tab.storage
                .save_selected(&path, &tab.session.doc, tab.session.dirty, replacement)?;
            tab.live = None;
            tab.name = Self::name(&path);
            tab.session.dirty = false;
            tab.session.close_typing();
            self.remove_recovery(id);
            self.remember_saved_tab(id, previous, &path);
            self.report_saved_output(&path, false, cx);
            if let Some(plan) = close {
                self.close_word(id, matches!(plan, ClosePlan::Quit), cx);
                self.continue_close(plan, w, cx);
            }
        }
        Ok(())
    }
}
impl<T: crate::Host> WordEditorLocal for T {}
