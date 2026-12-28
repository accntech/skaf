//! Word tabs share the desktop shell with PDFs, never the PDF editing session.
use super::*;
use skaf_docs::{SaveReplacement, Session as WordSession, Storage, doc::Document as WordDocument};
use std::{collections::BTreeMap, path::Path};

mod background;
mod charts;
pub(crate) use charts::data::DataEditor as ChartWorksheet;
mod check_boxes;
mod clipboard_menu;
mod comments;
mod crop;
mod drop_cap;
mod equation;
mod exam_choices;
pub(crate) use exam_choices::ExamChoices;
mod font_color;
mod font_size;
mod fonts;
mod input;
mod inspector;
mod links;
mod list_marker;
mod live;
mod look;
mod navigation;
mod notes;
mod page;
mod picture;
mod printer_paper;
mod proofing;
mod raster;
mod reference_menu;
mod rulers;
mod shapes;
mod stack;
mod style_dialog;
pub(crate) use style_dialog::StyleDraft;
mod table;
mod table_menu;
mod toolbar;
mod watermark;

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

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum DocsPanel {
    Tools,
    Format,
    Picture,
    Shapes,
    Chart,
    TextBox,
    DropCap,
    Equation,
    Layout,
    Watermark,
    PageColor,
    PageBorders,
    Review,
    Proof,
    Mail,
    Live,
    Find,
    Properties,
    Table,
    TableFormat,
    Link,
    Notes,
    Header,
    Numbers,
    Styles,
}

#[derive(Clone, Copy, Eq, PartialEq, Ord, PartialOrd, Debug, Hash)]
pub(crate) struct WordId(pub usize);

#[derive(Clone)]
pub(crate) enum Action {
    Switch(WordId),
    Close(WordId),
    TogglePanel(DocsPanel),
    Panel(DocsPanel),
    ClosePanel,
    Rulers,
    Outline(bool),
    Heading(Pos),
    Pages,
    InsertEquation,
    EditEquation,
    InsertQrCode,
    EditQrCode,
    InsertCheckBox,
    FormatExamChoices,
    Protect,
    RemovePassword,
    #[cfg(test)]
    Export,
    Page(usize),
    Clipboard(&'static str),
    Run(&'static str),
    StartSectionOnPage(usize),
    EditSection(usize),
    RemoveSection(usize),
}

#[derive(Default)]
pub(crate) struct Words {
    pub tabs: BTreeMap<WordId, WordTab>,
    pub active: Option<WordId>,
    next: usize,
    pub restored: Vec<PathBuf>,
    proof: proofing::Panel,
    navigation_width: Option<f32>,
    inspector_width: Option<f32>,
}

struct WordPreview {
    doc: WordDocument,
    selection: skaf_docs::Selection,
    layout: Arc<skaf_docs::layout::DocLayout>,
}

pub(crate) struct WordTab {
    pub session: WordSession,
    pub storage: Storage,
    save_notice_dismissed: bool,
    live: Option<live::Live>,
    pub name: String,
    pub(super) print_range: Option<String>,
    pub(super) view: View,
    stack: stack::PageStack,
    animate_zoom: bool,
    word_count: Option<(u64, usize)>,
    panel: DocsPanel,
    picture: picture::State,
    charts: charts::ChartState,
    shapes: shapes::State,
    drop_cap: drop_cap::State,
    watermark: watermark::State,
    background: background::State,
    rulers: bool,
    ruler_drag: Option<rulers::RulerDrag>,
    underline_style: skaf_pdf_engine::UnderlineStyle,
    last_case: Option<&'static str>,
    last_border: toolbar::BorderChoice,
    tab_kind: skaf_docs::doc::props::TabAlign,
    outline: bool,
    headings: Option<(u64, Vec<navigation::Heading>)>,
    suggested_headings: Option<(u64, Vec<(skaf_docs::outline::SuggestedHeading, bool)>)>,
    suggested_none_rev: Option<u64>,
    font_picker: Option<fonts::Picker>,
    font_size: font_size::State,
    font_color: font_color::State,
    lists: toolbar::ListState,
    pub(super) selected_list_marker:
        Option<(skaf_docs::doc::StoryRef, skaf_docs::doc::props::NumRef)>,
    pub(super) page_input: Entity<InputState>,
    inspector: bool,
    pages: bool,
    page_setup: inspector::PageSetup,
    paragraph_inputs: Option<inspector::ParagraphInputs>,
    author_input: Option<Entity<InputState>>,
    link_inputs: Option<inspector::LinkInputs>,
    table: table::Picker,
    table_fields: Option<inspector::TableFields>,
    border_pen: inspector::BorderPen,
    previous_table_panel: Option<(DocsPanel, bool, ScrollHandle)>,
    inspector_find: Entity<InputState>,
    pending_inspector_find: Option<Task<()>>,
    find_results_scroll: gpui::UniformListScrollHandle,
    inspector_comment: Entity<gpui_component::input::TextareaState>,
    visible_comments: usize,
    comment_preview: comments::State,
    requested_comment: Option<(u32, FocusHandle)>,
    review_filter: inspector::CommentFilter,
    reply_drafts: BTreeMap<(u32, u32), Entity<InputState>>,
    edit_drafts: BTreeMap<(u32, u32), Entity<InputState>>,
    expanded_comments: std::collections::HashSet<u32>,
    confirm_bulk_changes: Option<bool>,
    equation: Option<equation::EquationEditor>,
    equation_drag: Option<equation::EquationDrag>,
    drop_cap_drag: Option<drop_cap::DropCapDrag>,
    note_origin: Option<notes::Origin>,
    note_settings: inspector::NoteSettings,
    inspector_scroll: ScrollHandle,
    styles: inspector::Styles,
    collapsed_groups: std::collections::HashSet<&'static str>,
    page_numbers: inspector::PageNumbers,
    autofill: inspector::Autofill,
    autofill_preview: Option<(u64, Rc<WordPreview>)>,
    autofill_pages: Option<bool>,
    pub(crate) scroll: ScrollHandle,
    bounds: Rc<Cell<Bounds<Pixels>>>,
    caret_in_stack: Option<Bounds<Pixels>>,
    input_epoch: u64,
    preedit: String,
    composition: Option<input::WordComposition>,
    rasters: raster::Rasters,
    pub(super) nav_scroll: ScrollHandle,
    thumbnails: BTreeMap<usize, page::CachedPage>,
    reveal: Option<stack::Reveal>,
}

impl WordTab {
    pub(crate) fn check_can_manage_password(&self) -> Result<()> {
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

    pub(super) fn command_enabled(&self, id: &str) -> bool {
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

    pub(super) fn zoom_percent(&self) -> f32 {
        self.stack.scale * 75.
    }

    pub(super) fn zoom_target(&self) -> f32 {
        match self.view.zoom {
            Zoom::Scale(ratio) => ratio,
            Zoom::Fit | Zoom::Width => self.stack.scale * 0.75,
        }
    }

    pub(super) fn set_zoom(&mut self, zoom: Zoom) {
        self.animate_zoom = matches!(zoom, Zoom::Scale(_));
        self.view.zoom = zoom;
    }

    #[cfg(test)]
    pub(crate) fn caret_window_point(&mut self, pos: &Pos) -> Option<Point<Pixels>> {
        let caret = self.session.layout().caret_on(pos, 0)?;
        let origin = self.bounds.get().origin + self.stack.sheet(caret.page).origin;
        Some(
            origin
                + point(
                    px(caret.x * self.stack.scale),
                    px((caret.top + caret.height * 0.5) * self.stack.scale),
                ),
        )
    }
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

impl Editor {
    pub(crate) fn word(&self) -> Option<&WordTab> {
        self.words.tabs.get(&self.words.active?)
    }
    pub(super) fn word_mut(&mut self) -> Option<&mut WordTab> {
        self.words.tabs.get_mut(&self.words.active?)
    }

    fn word_command_enabled(&self, id: &str) -> bool {
        self.word().is_some_and(|tab| tab.command_enabled(id))
    }

    pub(crate) fn add_word(
        &mut self,
        storage: Storage,
        doc: WordDocument,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.words.next += 1;
        let id = WordId(self.words.next);
        let mut session = skaf_docs::editor_session(doc);
        let repaired_name = storage.repaired_copy_name();
        session.dirty = repaired_name.is_some();
        session.default_user_dict_path = self.docs_dictionary_path.clone();
        session.user_dict_path = self.docs_dictionary_path.clone();
        self.prefs.editing.apply_autocorrect(&mut session);
        session.author = self.prefs.annotation_author().to_owned();
        let view = self
            .prefs
            .reading_view_for_path(storage.path(), session.layout().pages.len());
        if view.page > 0 {
            select_page(&mut session, view.page);
        }
        let reveal = (view.page > 0).then_some(stack::Reveal::Page(motion::PageJump::Instant));
        let wide = !crate::ui::compact_workspace(f32::from(w.viewport_size().width));
        let name = storage
            .path()
            .map(document::name)
            .or(repaired_name)
            .unwrap_or_else(|| format!("Document {}.docx", id.0));
        let inspector_find = cx.new(|cx| InputState::new(w, cx).placeholder("Find in document"));
        cx.subscribe_in(&inspector_find, w, move |this, field, event, w, cx| {
            let Some(tab) = this.word_mut().filter(|tab| &tab.inspector_find == field) else {
                return;
            };
            if !matches!(event, InputEvent::Change | InputEvent::PressEnter { .. }) {
                return;
            }
            tab.pending_inspector_find = None;
            let text = field.read(cx).value();
            let params = serde_json::json!({"text":text.as_str(),"special":false});
            if text.is_empty() || matches!(event, InputEvent::PressEnter { .. }) {
                this.apply_word("edit.find", params, false, w, cx);
                return;
            }

            let delay = cx
                .background_executor()
                .timer(std::time::Duration::from_millis(130));
            tab.pending_inspector_find = Some(cx.spawn_in(w, async move |editor, cx| {
                delay.await;
                let _ = cx.update(|w, cx| {
                    let _ = editor.update(cx, |editor, cx| {
                        let Some(tab) = editor.words.tabs.get_mut(&id) else {
                            return;
                        };
                        tab.pending_inspector_find = None;
                        if editor.words.active == Some(id)
                            && tab.inspector
                            && tab.panel == DocsPanel::Find
                        {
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
            if this.words.active == Some(id) && matches!(event, InputEvent::PressEnter { .. }) {
                if let Ok(n) = field.read(cx).value().trim().parse::<usize>() {
                    this.dispatch(Command::Word(Action::Page(n.saturating_sub(1))), w, cx);
                }
                w.focus(&this.focus, cx);
                cx.notify();
            }
        })
        .detach();
        let inspector_comment = cx.new(|cx| {
            gpui_component::input::TextareaState::new(w, cx)
                .rows(2)
                .placeholder("Add a comment…")
        });
        crate::autocorrect::attach(&inspector_comment, w, cx);
        cx.subscribe_in(&inspector_comment, w, move |this, _field, event, w, cx| {
            if this.words.active == Some(id) {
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
        self.words.tabs.insert(
            id,
            WordTab {
                name,
                print_range: None,
                live: None,
                session,
                storage,
                save_notice_dismissed: false,
                view,
                stack: Default::default(),
                animate_zoom: false,
                word_count: None,
                panel: DocsPanel::Tools,
                picture: Default::default(),
                charts: Default::default(),
                shapes: Default::default(),
                drop_cap: Default::default(),
                watermark: Default::default(),
                background: Default::default(),
                rulers: true,
                ruler_drag: None,
                underline_style: Default::default(),
                last_case: None,
                last_border: toolbar::BorderChoice::BOTTOM,
                tab_kind: Default::default(),
                outline: false,
                headings: None,
                suggested_headings: None,
                suggested_none_rev: None,
                font_picker: None,
                font_size,
                font_color: Default::default(),
                lists: Default::default(),
                selected_list_marker: None,
                page_input,
                inspector: wide && self.prefs.reading.show_tools,
                pages: wide && self.prefs.reading.show_sidebar,
                page_setup: Default::default(),
                paragraph_inputs: None,
                author_input: None,
                link_inputs: None,
                table: table::Picker::new(cx),
                table_fields: None,
                border_pen: Default::default(),
                previous_table_panel: None,
                inspector_find,
                pending_inspector_find: None,
                find_results_scroll: gpui::UniformListScrollHandle::new(),
                inspector_comment,
                visible_comments: 30,
                comment_preview: Default::default(),
                requested_comment: None,
                review_filter: inspector::CommentFilter::Open,
                reply_drafts: BTreeMap::new(),
                edit_drafts: BTreeMap::new(),
                expanded_comments: std::collections::HashSet::new(),
                confirm_bulk_changes: None,
                equation: None,
                equation_drag: None,
                drop_cap_drag: None,
                note_origin: None,
                note_settings: Default::default(),
                inspector_scroll: Default::default(),
                styles: Default::default(),
                collapsed_groups: Default::default(),
                autofill,
                autofill_preview: None,
                autofill_pages: None,
                page_numbers: Default::default(),
                scroll: Default::default(),
                bounds: Default::default(),
                caret_in_stack: Default::default(),
                input_epoch: 0,
                preedit: String::new(),
                composition: None,
                rasters: Default::default(),
                nav_scroll: Default::default(),
                thumbnails: Default::default(),
                reveal,
            },
        );
        self.restore_tab_pin(OpenDocument::Word(id));
        self.switch_word(id, cx);
        w.focus(&self.focus, cx);
    }

    pub(crate) fn end_word_input(&mut self) {
        if let Some(t) = self.word_mut() {
            t.font_picker = None;
            t.font_size.dismiss();
            t.font_color.dismiss();
            t.lists.dismiss();
            t.selected_list_marker = None;
            t.ruler_drag = None;
            t.picture.drag = None;
            t.equation_drag = None;
            t.cancel_crop();
            t.table.reset();
            t.shapes.cancel();
            t.comment_preview.dismiss();
            t.confirm_bulk_changes = None;
            if let Some(inputs) = &mut t.paragraph_inputs {
                inputs.cancel_edit();
            }
            t.input_epoch = t.input_epoch.wrapping_add(1);
            t.composition = None;
            t.preedit.clear();
        }
    }

    pub(crate) fn switch_word(&mut self, id: WordId, cx: &mut Context<Self>) {
        if self.words.active != Some(id) && self.words.tabs.contains_key(&id) {
            self.switch(None, cx);
            self.words.active = Some(id);
            cx.notify();
        }
    }

    pub(crate) fn close_word(&mut self, id: WordId, quit: bool, cx: &mut Context<Self>) {
        if self.words.active == Some(id) {
            self.leave_focus_mode();
            self.close_word_proof();
        }
        self.remove_tab_pin(OpenDocument::Word(id), quit, cx);
        if let Some(mut tab) = self.words.tabs.remove(&id) {
            tab.rasters.retain(0..0, cx);
            tab.clear_thumbnails(cx);
            if quit && let Some(path) = tab.storage.path() {
                self.words.restored.push(path.into());
            }
        }
        if self.words.active == Some(id) {
            self.page_toolbar.zoom_input = None;
            self.words.active = self.words.tabs.keys().next_back().copied();
            if self.words.active.is_none() {
                self.switch(self.session.docs().last().map(|d| d.id), cx);
            }
        }
        cx.notify();
    }

    pub(super) fn run_word(
        &mut self,
        id: &str,
        params: serde_json::Value,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.apply_word(id, params, true, w, cx);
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
        let original = self.words.proof.detail.as_ref().and_then(|detail| {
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
        if self.word().is_some_and(|t| t.composition.is_some()) {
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
                    && let Some(dialog) = self.dialog.as_mut()
                    && dialog.exam_choices.is_some()
                {
                    dialog.error = Some(e.to_string());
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
            t.confirm_bulk_changes = None;
            let comments = &t.session.doc.comments;
            t.reply_drafts.retain(|(id, part), _| {
                comments
                    .get(id)
                    .is_some_and(|c| c.part == *part && !c.resolved)
            });
            t.edit_drafts
                .retain(|(id, part), _| comments.get(id).is_some_and(|c| c.part == *part));
            t.expanded_comments.retain(|id| comments.contains_key(id));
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
        if !matches!(id, "insert.drawingAt" | "file.properties")
            && !(sidebar_action && matches!(id, "review.ignoreAll" | "review.addToDictionary"))
            && !formats_viewed_page
            && !toggle_at
            && let Some(caret) = layout.caret_on(&t.session.sel.drag.end, t.session.page_hint)
        {
            t.view.page = caret.page;
            t.session.page_hint = caret.page;
            t.reveal = Some(stack::Reveal::Caret);
        }
        t.view.page = t.view.page.min(layout.pages.len().saturating_sub(1));
        let find = (id.starts_with("edit.find") && t.inspector && t.panel == DocsPanel::Find)
            .then(|| t.inspector_find.focus_handle(cx));
        if find.is_some() && !t.session.find.results.is_empty() {
            t.find_results_scroll
                .scroll_to_item(t.session.find.current, gpui::ScrollStrategy::Nearest);
        }
        let open_print = t
            .session
            .ui_requests
            .drain(..)
            .any(|req| req.get("open").and_then(|v| v.as_str()) == Some("print"));
        if t.session.rev() != rev {
            w.notify_text_input_changed(&self.focus);
        } else {
            w.notify_text_selection_changed(&self.focus);
        }
        if focus_document {
            w.focus(find.as_ref().unwrap_or(&self.focus), cx);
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
        if let Some((as_new, export, close)) = save_after
            && let Err(error) = self.save_word(as_new, export, close, w, cx)
        {
            self.error(error, w, cx);
        }
        cx.notify();
    }

    pub(crate) fn word_escape(&mut self, w: &mut Window, cx: &mut Context<Self>) -> bool {
        if let Some(tab) = self.word_mut()
            && tab.comment_preview.dismiss()
        {
            cx.notify();
            return true;
        }
        if let Some(tab) = self.word()
            && tab.inspector
            && tab.panel == DocsPanel::Properties
            && let Some(input) = &tab.author_input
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
            && (tab.confirm_bulk_changes.take().is_some()
                || !tab.reply_drafts.is_empty()
                || !tab.edit_drafts.is_empty())
        {
            tab.reply_drafts.clear();
            tab.edit_drafts.clear();
            w.focus(&self.focus, cx);
            cx.notify();
            return true;
        }
        if let Some(tab) = self.word_mut()
            && (tab.shapes.cancel()
                || tab.cancel_crop()
                || tab.picture.drag.take().is_some()
                || tab.equation_drag.take().is_some()
                || tab.table.cancel())
        {
            w.focus(&self.focus, cx);
            cx.notify();
            return true;
        }
        if self
            .word_mut()
            .and_then(|tab| tab.paragraph_inputs.as_mut())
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
        if t.composition.is_some() {
            return false;
        }
        let narrow = crate::ui::compact_workspace(f32::from(w.viewport_size().width));
        if t.session.in_header_footer() && self.focus.is_focused(w) {
            self.run_word("insert.closeHeader", serde_json::json!({}), w, cx);
        } else if self.focus_mode.is_some() {
            self.dispatch(Command::ToggleFocusMode, w, cx);
        } else if t.inspector && (narrow || t.panel == DocsPanel::Find) {
            self.dispatch(Command::Word(Action::ClosePanel), w, cx);
        } else if narrow && t.pages {
            self.dispatch(Command::Word(Action::Pages), w, cx);
        } else if !self.focus.is_focused(w) {
            w.focus(&self.focus, cx);
        } else {
            return false;
        }
        true
    }

    pub(crate) fn word_command(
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
            Word(Action::Close(id)) => self.close_tabs(vec![OpenDocument::Word(*id)], w, cx),
            _ if self.word().is_none() => return Ok(false),
            ToggleFocusMode => {
                if self.focus_mode.is_none() {
                    self.end_word_input();
                }
                self.toggle_focus_mode(w)?;
            }
            ToggleContinuous if self.focus_mode.is_some() => {
                if let Some(mode) = &mut self.focus_mode {
                    mode.continuous = !mode.continuous;
                }
            }
            GoToPage => self.focus_page_input(w, cx),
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
                let id = self.words.active.context("No Word document")?;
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
                    tab.page_setup.target_section();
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
            #[cfg(test)]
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
                Action::TogglePanel(_)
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
                    Search | Word(Action::Pages | Action::Panel(_) | Action::TogglePanel(_))
                ) {
                    self.leave_focus_mode();
                }
                let narrow = crate::ui::compact_workspace(f32::from(w.viewport_size().width));
                let focus = self.focus.clone();
                let focused = self.focus_mode.is_some();
                let continuous = self.view_continuous();
                let Some(t) = self.word_mut() else {
                    return Ok(true);
                };
                match cmd {
                    Search
                    | Word(Action::Panel(_) | Action::TogglePanel(_) | Action::ClosePanel) => {
                        let open_panel = t.inspector.then_some(t.panel);
                        t.restore_picture_panel();
                        t.restore_table_panel();
                        let panel = match cmd {
                            Search => DocsPanel::Find,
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
                            t.page_setup.dismiss();
                        }
                        if !t.inspector || panel != DocsPanel::Review {
                            t.confirm_bulk_changes = None;
                            t.requested_comment = None;
                        }
                        if !t.inspector || panel != DocsPanel::Properties {
                            t.author_input = None;
                        }
                        t.lists.dismiss();
                        t.table.reset();
                        t.shapes.cancel();
                        t.link_inputs = (t.inspector && panel == DocsPanel::Link).then(|| {
                            // The newly focused field must be visible, including when editing an existing link.
                            t.collapsed_groups.remove(inspector::LinkInputs::SECTION);
                            inspector::LinkInputs::new(&t.session, w, cx)
                        });
                        if t.panel != panel {
                            t.inspector_scroll = Default::default();
                            t.paragraph_inputs = (panel == DocsPanel::Format)
                                .then(|| inspector::ParagraphInputs::new(w, cx));
                            t.panel = panel;
                        }
                        if narrow && t.inspector {
                            t.pages = false;
                        }
                        if t.inspector && panel == DocsPanel::Find {
                            w.focus(&t.inspector_find.focus_handle(cx), cx);
                        } else if let Some(link) = &t.link_inputs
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
                        t.ruler_drag = None;
                        t.rulers = !t.rulers;
                    }
                    Word(Action::Outline(outline)) => {
                        if t.outline != *outline {
                            t.outline = *outline;
                            t.nav_scroll = Default::default();
                            t.stack.thumbnail = None;
                            t.stack.thumbnail_scroll = None;
                        }
                    }
                    Word(Action::Heading(pos)) => {
                        if let Some(caret) = t.session.layout().caret_on(pos, 0) {
                            t.session
                                .set_selection(skaf_docs::Selection::caret(pos.clone()));
                            t.session.page_hint = caret.page;
                            t.view.page = caret.page;
                            t.reveal = Some(stack::Reveal::Caret);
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
                            if narrow {
                                t.inspector = false;
                                t.table.reset();
                            }
                        }
                    }
                    Word(Action::Page(_)) | Next(_) => {
                        let page = match cmd {
                            Word(Action::Page(p)) => *p,
                            Next(d) => t.view.page.saturating_add_signed(*d as isize),
                            _ => t.view.page,
                        };
                        t.input_epoch = t.input_epoch.wrapping_add(1);
                        t.composition = None;
                        t.preedit.clear();
                        if let Some(frame) = t.autofill_frame() {
                            t.view.page = page.min(frame.layout.pages.len().saturating_sub(1));
                            if narrow && !focused {
                                t.autofill_pages = Some(false);
                            }
                        } else {
                            t.view.page =
                                page.min(t.session.layout().pages.len().saturating_sub(1));
                            select_page(&mut t.session, t.view.page);
                            if narrow && !focused {
                                t.pages = false;
                            }
                        }
                        t.reveal_page(continuous, cx);
                        w.focus(&focus, cx);
                    }
                    ToggleContinuous => t.view.continuous = !t.view.continuous,
                    _ => unreachable!("matched Word view command"),
                }
            }
            _ => return Ok(false),
        }
        self.sync_word_proof(cx);
        Ok(true)
    }

    pub(crate) fn save_word(
        &mut self,
        as_new: bool,
        export: bool,
        close: Option<ClosePlan>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<()> {
        let id = self.words.active.context("No Word document")?;
        if !self.commit_word_equation(w, cx) {
            return Ok(());
        }
        self.save_word_tab(id, as_new, export, close, w, cx)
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
            .words
            .tabs
            .get_mut(&id)
            .and_then(|t| t.picture.look.as_mut())
        {
            pending.save = Some((as_new, export, close));
            return Ok(());
        }
        let tab = &self.words.tabs[&id];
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
        let dir = tab.save_directory();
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
        let chosen = crate::file_picker::save(w, cx, &dir, &name);
        cx.spawn_in(w, async move |this, cx| {
            let answer = chosen.await;
            let _ = cx.update(|w, cx| {
                this.update(cx, |this, cx| {
                    let result = answer.and_then(|path| {
                        let Some(mut path) = path else {
                            this.quit_tabs = None;
                            this.words.restored.clear();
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
                                    || (!this.words.tabs[&id].storage.is_encrypted()
                                        && ext.eq_ignore_ascii_case("dotx"))
                            }
                        });
                        let replacement =
                            if supported_format && !this.words.tabs[&id].storage.is_source(&path) {
                                SaveReplacement::prepare(&path)?
                            } else {
                                None
                            };
                        let target = WordSaveTarget { path, replacement };
                        if target.replacement.is_none() {
                            return this.finish_word_save(id, target, export, close, w, cx);
                        }
                        let answer = crate::file_picker::confirm_replace(w, cx, &target.path);
                        cx.spawn_in(w, async move |this, cx| {
                            let replace = answer.await;
                            let _ = cx.update(|w, cx| {
                                this.update(cx, |this, cx| {
                                    if !replace {
                                        this.quit_tabs = None;
                                        this.words.restored.clear();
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

    fn report_word_save_picker_error(
        &mut self,
        error: anyhow::Error,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.quit_tabs = None;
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
            self.words
                .tabs
                .get(&id)
                .is_some_and(|t| (t.session.rev(), t.session.password_rev()) == revision),
            WordSavePreflight("This document changed. Save it again.")
        );
        Ok(())
    }

    fn check_word_save_target(&self, id: WordId, path: &Path) -> Result<()> {
        let canonical_target = path.canonicalize().ok();
        let matches_target = |open: &Path| {
            open == path
                || canonical_target
                    .as_ref()
                    .is_some_and(|target| open.canonicalize().as_ref().ok() == Some(target))
        };
        ensure!(
            !self
                .words
                .tabs
                .iter()
                .any(|(other, t)| *other != id && t.storage.path().is_some_and(matches_target))
                && !self.session.docs().iter().any(|d| d
                    .path
                    .as_deref()
                    .map(Path::new)
                    .is_some_and(matches_target)),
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
            .words
            .tabs
            .get_mut(&id)
            .context("Document was closed")?;
        if export {
            tab.storage
                .export_pdf_selected(&path, &tab.session.doc, replacement)?;
            self.message(format!("Exported {}", document::name(&path)), cx);
        } else {
            let previous = tab.storage.path().map(PathBuf::from);
            tab.storage
                .save_selected(&path, &tab.session.doc, tab.session.dirty, replacement)?;
            tab.live = None;
            tab.name = document::name(&path);
            tab.session.dirty = false;
            tab.session.close_typing();
            self.remember_saved_tab(OpenDocument::Word(id), previous, &path);
            self.message(format!("Saved {}", document::name(&path)), cx);
            if let Some(plan) = close {
                self.close_word(id, matches!(plan, ClosePlan::Quit), cx);
                self.continue_close(plan, w, cx);
            }
        }
        Ok(())
    }
}
