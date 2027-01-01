use super::raster::PaintMode;
use super::*;
use crate::sidebar::Sidebar;
use skaf_docs::{
    Selection,
    doc::{StoryRef, props::Rgb},
    proofing::SpellingDisplayGeneration,
};

const MIN_CANVAS_WIDTH: f32 = 260.;
const MIN_NAV_WIDTH: f32 = 160.;
const MAX_NAV_WIDTH: f32 = 400.;
const MAX_TOOLS_WIDTH: f32 = 480.;

impl WordTab {
    pub(super) fn inspector_below_page(&self, w: &Window) -> bool {
        desktop_shell::sidebar::below_page(w)
            && (matches!(self.panel, DocsPanel::Tools | DocsPanel::Review)
                || self.panel == DocsPanel::Find && !self.find_ui.replacing())
    }
}

pub(super) struct CachedPage {
    pub(super) key: (u64, SpellingDisplayGeneration, bool, bool, Rgb),
    pub(super) image: Arc<RenderImage>,
}

impl WordTab {
    pub(super) fn autofill_frame(&self) -> Option<&Rc<WordPreview>> {
        if self.inspector && self.panel == DocsPanel::Mail {
            self.autofill.preview.frame(self.session.rev())
        } else {
            None
        }
    }

    pub(super) fn showing_autofill_preview(&self) -> bool {
        self.autofill_frame().is_some()
    }

    pub(super) fn autofill_page_rail(&self, compact: bool) -> Option<bool> {
        self.autofill_frame().map(|frame| {
            self.autofill
                .preview
                .rail_visible(!compact && frame.layout.pages.len() > 1)
        })
    }

    pub(super) fn autofill_field_at(
        &self,
        layout: &skaf_docs::layout::DocLayout,
        page: usize,
        x: f32,
        y: f32,
    ) -> Option<(String, Pos)> {
        if !self.session.view.autofill_fields {
            return None;
        }
        let story = layout
            .story_at(page, x, y)
            .or_else(|| {
                layout
                    .header_footer_zone(page, y)
                    .and_then(|(story, _)| story)
            })
            .unwrap_or(StoryRef::Body);
        layout.autofill_field_hit(&self.session.doc, page, x, y, story)
    }

    pub(super) fn set_autofill_preview(&mut self, document: WordDocument) -> bool {
        // Keep recipient values out of the template, its history and saved files.
        let frame = self.session.preview_layout_with(|draft| {
            draft.doc = document;
            draft.view.autofill_fields = false;
            Ok(serde_json::Value::Null)
        });
        let Some((doc, selection, layout)) = frame else {
            self.autofill.preview.show_template();
            return false;
        };
        self.autofill.preview.install(
            self.session.rev(),
            Rc::new(WordPreview {
                doc,
                selection,
                layout,
            }),
        );
        self.viewport.view.page = 0;
        self.viewport.reveal = Some(stack::Reveal::Page(motion::PageJump::Instant));
        true
    }
}

fn header_footer_guides(page: &skaf_docs::layout::Page, scale: f32) -> [Div; 2] {
    let rule = rgb(0x8fb5ff);
    let label_height = 18.;
    [
        ("Header", page.body.y, true),
        ("Footer", page.body.bottom(), false),
    ]
    .map(|(label, boundary, header)| {
        let y = boundary * scale;
        div()
            .absolute()
            .left_0()
            .top(px(y))
            .w(px(page.w * scale))
            .h(px(1.))
            .bg(rule)
            .child(
                div()
                    .absolute()
                    .left(px(6.))
                    .top(px(if header { 0. } else { 1. - label_height }))
                    .h(px(label_height))
                    .flex()
                    .items_center()
                    .px(px(6.))
                    .when(header, |d| d.rounded_b(px(3.)))
                    .when(!header, |d| d.rounded_t(px(3.)))
                    .border_1()
                    .border_color(rule)
                    .bg(rgb(0xd7e5f5))
                    .text_color(rgb(0x174585))
                    .text_size(px(11.))
                    .font_weight(FontWeight::MEDIUM)
                    .child(label),
            )
    })
}

trait WordCanvasBarExt: crate::Host {
    fn autofill_canvas_bar(id: WordId, compact: bool, c: Colors, cx: &Context<Self>) -> (f32, Div) {
        let height = if compact { 34. } else { 40. };
        let close_height = if compact { 26. } else { 28. };
        let bar = row()
            .debug_selector(|| "word-autofill-canvas-bar".into())
            .flex_none()
            .h(px(height))
            .gap(px(4.))
            .px(px(10.))
            .border_b_1()
            .border_color(c.line)
            .bg(c.soft)
            .child(
                row()
                    .flex_1()
                    .min_w_0()
                    .gap(px(7.))
                    .child(icon("autofill", 17.).text_color(c.muted))
                    .child(
                        div()
                            .debug_selector(|| "word-autofill-document-preview".into())
                            .min_w_0()
                            .truncate()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_size(px(13.))
                            .child("Autofill preview"),
                    ),
            )
            .child(
                ::ui::action_button(
                    "word-autofill-close-preview",
                    "Close preview",
                    cx.listener(move |editor, _, w, cx| {
                        if editor.active_word() == Some(id) {
                            editor.close_autofill_preview(w, cx);
                        }
                    }),
                )
                .outline()
                .h(px(close_height))
                .px(px(8.))
                .text_size(px(12.))
                .tip("Close preview")
                .child("Close"),
            );
        (height, bar)
    }
}
impl<T: crate::Host> WordCanvasBarExt for T {}

fn save_notice<Editor: crate::Host>(
    tab: &WordTab,
    id: WordId,
    width: f32,
    c: Colors,
    cx: &Context<Editor>,
) -> (f32, Option<Div>) {
    let read_only = tab.storage.read_only();
    let can_copy = tab.storage.editable_source().is_some();
    let (symbol, title, detail) = if can_copy {
        ("lock", "Read-only", "Copies omit macros and signatures.")
    } else if read_only {
        ("lock", "Read-only", "Only an unchanged copy can be saved.")
    } else if !tab.save_notice_dismissed
        && tab.storage.path().is_some()
        && !tab.storage.can_overwrite()
    {
        (
            "info",
            "Save creates a copy.",
            "Some Word features may change.",
        )
    } else {
        return (0., None);
    };

    // Reserve the same space for the notice in the page layout and the ruler hit targets.
    let stacked = width < if can_copy { 520. } else { 440. };
    let height = if stacked { 48. } else { 40. };
    let accent = FileFormat::Docs.color(c);
    let text = if stacked { col() } else { row().gap(px(6.)) };
    let notice = row()
        .debug_selector(|| "word-save-notice".into())
        .flex_none()
        .h(px(height))
        .pl(px(12.))
        .pr(px(4.))
        .gap(px(8.))
        .bg(c.bg.blend(accent.alpha(if c.dark { 0.12 } else { 0.07 })))
        .border_b_1()
        .border_color(c.bg.blend(accent.alpha(0.22)))
        .child(icon(symbol, 16.).text_color(accent))
        .child(
            text.flex_1()
                .min_w_0()
                .text_size(px(12.))
                .line_height(px(16.))
                .text_color(c.fg)
                .child(div().font_weight(FontWeight::SEMIBOLD).child(title))
                .child(div().child(detail)),
        )
        .when(can_copy, |bar| {
            let label = "Edit a copy";
            let button = ::ui::action_button(
                "word-edit-copy",
                label,
                cx.listener(move |editor, _, w, cx| {
                    cx.stop_propagation();
                    if editor.active_word() != Some(id) {
                        return;
                    }
                    let Some(doc) = editor
                        .word()
                        .and_then(|tab| tab.storage.editable_source())
                        .cloned()
                    else {
                        return;
                    };
                    editor.add_word(Storage::default(), doc, w, cx);
                }),
            )
            .tip("Open a new DOCX without macros or signatures");
            if width < 385. {
                bar.child(button.tool_icon("copy", label))
            } else {
                bar.child(
                    button
                        .px(px(10.))
                        .h(px(30.))
                        .text_size(px(12.))
                        .child(label),
                )
            }
        })
        .when(!read_only, |bar| {
            let label = "Dismiss save notification";
            bar.child(
                ::ui::action_button(
                    "word-dismiss-save-notice",
                    label,
                    cx.listener(move |editor, _, w, cx| {
                        cx.stop_propagation();
                        if editor.active_word() == Some(id)
                            && let Some(tab) = editor.word_mut()
                        {
                            tab.save_notice_dismissed = true;
                            w.focus(editor.focus(), cx);
                            cx.notify();
                        }
                    }),
                )
                .tool_icon("x", label),
            )
        });
    (height, Some(notice))
}

trait WordPageLocal: crate::Host {
    fn switch_word_region(
        &mut self,
        page: usize,
        x: f32,
        y: f32,
        command: &'static str,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.run_word(command, serde_json::json!({"page":page}), w, cx);
        let Some(tab) = self.word_mut() else { return };
        let opening = command != "insert.closeHeader";
        if tab.session.in_header_footer() != opening {
            return;
        }
        let story = tab.session.story();
        // Creation and pruning can reflow the page. Hit test against the new layout.
        if let Some(pos) = tab.session.layout().hit(page, x, y, story) {
            tab.session.set_selection(Selection::caret(pos));
            tab.session.set_page_hint(page);
            tab.viewport.view.page = page;
        }
        if opening && !crate::ui::compact_workspace(f32::from(w.viewport_size().width)) {
            tab.collapsed_groups.remove("word-header-edit");
            self.dispatch(Command::Word(Action::Panel(DocsPanel::Header)), w, cx);
        }
        w.notify_text_selection_changed(self.focus());
    }
}
impl<T: crate::Host> WordPageLocal for T {}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(in crate::word) enum PointerSelect {
    Drag,
    Single,
    Double,
    Multiple,
}

impl PointerSelect {
    pub(in crate::word) fn press(count: usize) -> Self {
        match count {
            0 => Self::Drag,
            1 => Self::Single,
            2 => Self::Double,
            _ => Self::Multiple,
        }
    }

    fn is_press(self) -> bool {
        self != Self::Drag
    }

    fn is_repeated(self) -> bool {
        matches!(self, Self::Double | Self::Multiple)
    }
}

pub(in crate::word) trait WordPageOps: crate::Host {
    fn word_pointer(
        &mut self,
        page: usize,
        point: Point<Pixels>,
        modifiers: Modifiers,
        gesture: PointerSelect,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(tab) = self.word() else { return };
        if tab.showing_autofill_preview()
            || tab.drags.equation_drag.is_some()
            || tab.drags.drop_cap_drag.is_some()
        {
            return;
        }
        let p = point - tab.bounds.get().origin - tab.viewport.stack.sheet(page).origin;
        let x = f32::from(p.x) / tab.viewport.stack.scale;
        let y = f32::from(p.y) / tab.viewport.stack.scale;
        let revision = tab.session.rev();
        let equation = tab.shown_equation();
        let equation = equation.as_ref();
        let replaced_selection = equation.is_some_and(equation::EquationPreview::inserts_equation)
            && !tab.session.sel.is_collapsed();
        if let Some(preview) = equation
            && preview.fraction_frame_contains(page, x, y, tab.viewport.stack.scale)
        {
            if matches!(gesture, PointerSelect::Single | PointerSelect::Double)
                && !modifiers.modified()
                && let Some(hit) = preview.fraction_hit(page, x, y)
            {
                self.select_word_fraction_slot(hit, gesture == PointerSelect::Double, w, cx);
            }
            return;
        }
        if gesture.is_press() && !self.commit_word_equation(w, cx) {
            return;
        }
        let shortcut = modifiers.secondary(cx);
        let extend = gesture == PointerSelect::Drag || modifiers.shift;
        let Some(tab) = self.word_mut() else { return };
        if gesture == PointerSelect::Drag && tab.selected_list_marker.is_some() {
            return;
        }
        tab.selected_list_marker = None;
        if tab.crop_active()
            || tab.drags.ruler_drag.active()
            || tab.picture.drag.active()
            || tab.transforming_table()
            || (gesture == PointerSelect::Drag
                && tab.picture.pointer_owner == picture::PointerOwner::Object)
        {
            return;
        }
        if replaced_selection && revision != tab.session.rev() {
            return;
        }
        let committed = tab.session.layout();
        if gesture == PointerSelect::Single && !modifiers.modified() && equation.is_none() {
            if let Some((name, start)) = tab.autofill_field_at(&committed, page, x, y) {
                let mut end = start.clone();
                end.off += skaf_docs::doc::para::OBJ.len_utf8();
                tab.session.also_selected.clear();
                tab.session
                    .set_selection(Selection::new(start.clone(), end));
                tab.session.set_page_hint(page);
                tab.session.close_typing();
                tab.viewport.view.page = page;
                tab.ime.reset();
                tab.picture.pointer_owner = picture::PointerOwner::Text;
                tab.autofill.select_field(Some((name, start)));
                if tab.inspector && tab.panel == DocsPanel::Mail {
                    tab.inspector_scroll.set_offset(gpui::point(px(0.), px(0.)));
                } else {
                    self.dispatch(Command::Word(Action::Panel(DocsPanel::Mail)), w, cx);
                }
                w.focus(self.focus(), cx);
                w.notify_text_selection_changed(self.focus());
                cx.notify();
                return;
            }
            tab.autofill.select_field(None);
        }
        if gesture.is_press()
            && !modifiers.modified()
            && tab.session.view.mode == skaf_docs::layout::ViewMode::Outline
            && let Some(block) = committed.outline_symbol_at(page, x, y)
        {
            let cmd = if gesture.is_repeated() {
                "outline.selectSubtree"
            } else {
                "outline.toggle"
            };
            self.run_word(cmd, serde_json::json!({"block": block}), w, cx);
            return;
        }
        let layout = equation.map_or(&committed, |preview| &preview.frame.layout);
        let unchanged = revision == tab.session.rev();
        let source_pos = |pos| match equation {
            Some(preview) if unchanged => preview.source_position(pos),
            _ => pos,
        };
        let text = equation.is_some()
            || gesture == PointerSelect::Drag
            || !tab.pick_picture(&committed, page, point, p, modifiers.shift, shortcut);
        tab.picture.pointer_owner = if text {
            picture::PointerOwner::Text
        } else {
            picture::PointerOwner::Object
        };
        if text {
            let doc = equation.map_or(&tab.session.doc, |preview| &preview.frame.doc);
            let current = tab.session.story();
            let host = tab.drawing_host(layout);
            if gesture == PointerSelect::Double
                && !modifiers.modified()
                && !tab.storage.read_only()
                && let Some(sheet) = layout.pages.get(page)
                && (0. ..=sheet.w).contains(&x)
                && (0. ..=sheet.h).contains(&y)
            {
                let command = match layout.header_footer_zone(page, y) {
                    Some((story, top))
                        if story != Some(host)
                            && !layout
                                .story_at(page, x, y)
                                .is_some_and(|s| shapes::is_box(doc, s)) =>
                    {
                        Some(if top {
                            "insert.editHeader"
                        } else {
                            "insert.editFooter"
                        })
                    }
                    None if tab.session.in_header_footer()
                        && layout.header_footer_text_box_at(page, x, y).is_none() =>
                    {
                        Some("insert.closeHeader")
                    }
                    _ => None,
                };
                if let Some(command) = command {
                    self.switch_word_region(page, x, y, command, w, cx);
                    return;
                }
            }
            // Crossing between the page and a note is a click, never a text drag.
            let story = if !extend
                && (host == StoryRef::Body
                    || notes::note_story(&tab.session.doc, current).is_some())
            {
                layout
                    .story_at(page, x, y)
                    .filter(|s| shapes::is_box(doc, *s))
                    .or_else(|| {
                        layout
                            .pages
                            .get(page)
                            .and_then(|sheet| notes::story_at(doc, sheet, x, y))
                    })
                    .unwrap_or(StoryRef::Body)
            } else if !extend
                && let StoryRef(Some(id)) = host
                && doc.parts.get(&id).is_some_and(|p| {
                    matches!(
                        p.kind,
                        skaf_docs::doc::PartKind::Header | skaf_docs::doc::PartKind::Footer
                    )
                })
            {
                layout
                    .header_footer_text_box_at(page, x, y)
                    .filter(|&part| layout.text_box_story(part, page) == Some(host))
                    .map_or(host, StoryRef::part)
            } else {
                current
            };
            if matches!(gesture, PointerSelect::Single | PointerSelect::Double)
                && !extend
                && !shortcut
                && !modifiers.alt
                && !tab.storage.read_only()
                && let Some((pos, hit)) = layout.equation_hit(page, x, y, story)
            {
                tab.session.page_hint = page;
                self.edit_word_equation(
                    source_pos(pos),
                    Some(hit),
                    gesture == PointerSelect::Double,
                    w,
                    cx,
                );
                return;
            }
            let marker = (gesture.is_press() && !modifiers.modified() && equation.is_none())
                .then(|| {
                    layout
                        .list_markers(page, story)
                        .find(|(_, rect, _)| {
                            (rect.x..=rect.x + rect.w).contains(&x)
                                && (rect.y..=rect.y + rect.h).contains(&y)
                        })
                        .map(|(pos, _, numbering)| (pos, numbering))
                })
                .flatten();
            let Some(pos) = marker
                .as_ref()
                .map(|(pos, _)| pos.clone())
                .or_else(|| layout.hit(page, x, y, story))
                .or_else(|| {
                    (story != current)
                        .then(|| layout.hit(page, x, y, current))
                        .flatten()
                })
            else {
                return;
            };
            let mut selection = Selection::caret(source_pos(pos));
            if extend && tab.session.sel.drag.start.story == selection.drag.end.story {
                selection.drag.start = tab.session.sel.drag.start.clone();
            }
            tab.session.also_selected.clear();
            if let Some((pos, numbering)) = marker {
                tab.session.set_selection(selection);
                tab.selected_list_marker = Some((pos.story, numbering));
            } else if selection.drag.end.path.cell().is_some()
                || tab.session.sel.drag.start.path.cell().is_some()
            {
                // The engine widens drags across cells to a rectangular cell selection
                // and clears even a single empty selected cell on the next click.
                let params = serde_json::json!({"pos":selection.drag.end, "extend":extend});
                if tab.session.run("caret.set", &params).is_err() {
                    return;
                }
            } else {
                tab.session.set_selection(selection);
            }
            if gesture.is_press() {
                if !tab.editing_shape_text() {
                    tab.restore_picture_panel();
                }
                // A click in the margin can resolve to the nearest cell's text.
                // Open the inspector only for a hit inside the actual cell.
                if layout
                    .cell_at(page, x, y)
                    .is_some_and(|(story, ..)| story == tab.session.story())
                    && tab.session.sel.drag.end.path.cell().is_some()
                {
                    tab.show_table_panel(crate::ui::compact_workspace(f32::from(
                        w.viewport_size().width,
                    )));
                } else {
                    tab.restore_table_panel();
                }
            }
        }
        let page = if equation.is_some() {
            committed
                .caret_on(&tab.session.sel.drag.end, page)
                .map_or(page, |caret| caret.page)
        } else {
            page
        };
        tab.viewport.reveal = equation.is_some().then_some(stack::Reveal::Caret);
        tab.viewport.view.page = page;
        tab.session.set_page_hint(page);
        tab.session.close_typing();
        tab.ime.reset();
        if text && gesture.is_repeated() && tab.selected_list_marker.is_none() {
            self.run_word(
                if gesture == PointerSelect::Double {
                    "select.word"
                } else {
                    "select.paragraph"
                },
                serde_json::json!({}),
                w,
                cx,
            );
        }
        w.focus(self.focus(), cx);
        w.notify_text_selection_changed(self.focus());
        cx.notify();
    }
}
impl<T: crate::Host> WordPageOps for T {}

pub trait WordPageExt: crate::Host {
    fn word_body(
        &mut self,
        transition: motion::FocusTransition,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        self.sync_word_proof(cx);
        let proof_count = self.word_proof_count();
        let c = self.colors();
        let alignment = self.alignment_settings();
        let mut viewport = w.viewport_size();
        let width = f32::from(viewport.width);
        let compact = crate::ui::compact_workspace(width);
        let focus_continuous = self.focus_continuous();
        let focused = focus_continuous.is_some();
        let chrome = transition.chrome;
        let navigation_width = self.panel_widths().0.unwrap_or(PAGES_WIDTH);
        let inspector_width = self.panel_widths().1;
        let focus = self.focus().clone();
        let accepting = !self.has_dialog() && focus.is_focused(w);
        let show_cursor = !self.has_dialog();
        #[cfg(target_os = "macos")]
        let paper_cursor = self.paper_cursor();
        let entity = cx.entity();
        let Some(id) = self.active_word() else {
            return div();
        };
        let chart_preview = self.chart_preview();
        let Some(tab) = self.word_mut() else {
            return div();
        };
        w.set_window_title(&format!("{} — Skaf", tab.name));
        tab.sync_picture(compact, w, cx);
        if tab.panel == DocsPanel::TableFormat && tab.session.sel.drag.end.path.cell().is_none() {
            tab.restore_table_panel();
        }
        let autofill_frame = tab.autofill_frame().cloned();
        let autofill_preview = autofill_frame.is_some();
        viewport.height -= px(transition.dock_height());
        let default_tools_width = if tab.panel == DocsPanel::Mail && !compact {
            (width * 0.34).clamp(326., 440.)
        } else if tab.panel == DocsPanel::Styles {
            if compact {
                (width - 32.).min(328.)
            } else {
                (width * 0.28).clamp(304., 358.)
            }
        } else if matches!(tab.panel, DocsPanel::Picture | DocsPanel::TableFormat) && !compact {
            (width * 0.25).clamp(276., 312.)
        } else {
            crate::ui::inspector_width(width)
        };
        let epoch = tab.ime.input_epoch;
        let tools = tab.inspector && !(compact && tab.panel == DocsPanel::Equation);
        let autofill_fields = !autofill_preview && !tab.session.view.field_codes;
        tab.session.view.autofill_fields = autofill_fields;
        let note_return = !autofill_preview
            && notes::active(tab).is_some()
            && !(tools && tab.panel == DocsPanel::Notes);
        // A closed inspector must not force Pages into a drawer after a resize.
        let below = !autofill_preview
            && !tab.crop_active()
            && if tab.inspector {
                tab.inspector_below_page(w)
            } else {
                desktop_shell::sidebar::below_page(w)
            };
        let pages = tab
            .autofill_page_rail(compact)
            .unwrap_or(tab.pages && !(compact && tools && !below));
        let bottom_autofill = compact && tools && tab.panel == DocsPanel::Mail && !focused;
        let left_target = if pages { 1. } else { 0. };
        let right_target = if tools && !bottom_autofill { 1. } else { 0. };
        // A preview-only rail must not trigger the template rail's closing animation.
        let pages_transition = if autofill_preview {
            "word-autofill-pages-rail"
        } else {
            "word-pages-rail"
        };
        let left_progress = motion::tween(pages_transition, left_target, 195, w, cx);
        let right_progress = motion::tween("word-tools-rail", right_target, 195, w, cx);
        let min_tools_width = match tab.panel {
            DocsPanel::Styles => 304.,
            DocsPanel::Picture | DocsPanel::TableFormat => 276.,
            _ => 224.,
        };
        let sidebar_space = width - MIN_CANVAS_WIDTH;
        let panels = below.then(|| {
            desktop_shell::sidebar::PanelRow::new(
                width,
                left_progress * chrome,
                right_progress * chrome,
            )
        });
        if let Some(row) = &panels {
            viewport.height -= px(row.height);
        }
        let (nav_width, tools_width) = if let Some(row) = &panels {
            (row.navigation, row.inspector)
        } else if compact {
            (226., default_tools_width)
        } else {
            let nav_width = navigation_width.min(sidebar_space - min_tools_width * right_progress);
            let tools_width = inspector_width
                .unwrap_or(default_tools_width)
                .max(min_tools_width)
                .min(sidebar_space - nav_width * left_progress);
            (nav_width, tools_width)
        };
        let left = nav_width * left_progress * chrome;
        let right = tools_width * right_progress * chrome;
        let cropping = tab.crop_active();
        let mut preview = if autofill_preview {
            autofill_frame
        } else if cropping {
            tab.crop_source_preview()
        } else {
            tab.picture_preview()
                .or(chart_preview)
                .or_else(|| tab.table_preview())
                .or_else(|| tab.drop_cap_preview())
                .or_else(|| tab.adjustment_preview())
                .or_else(|| tab.paragraph_preview(cx))
        };
        let canvas_width = if compact { width } else { width - left - right };
        let resizing = !compact
            && (left_progress != left_target
                || right_progress != right_target
                || cx.active_drag_cursor_style() == Some(CursorStyle::ResizeColumn));
        let (notice_height, notice) = save_notice(tab, id, canvas_width, c, cx);
        let (outline_bar_height, outline_bar) = navigation::outline_bar(tab, canvas_width, c, cx);
        let header_height = (::ui::chrome::TITLEBAR_HEIGHT + ::ui::chrome::TOOLBAR_HEIGHT) * chrome;
        let tabs_height = desktop_shell::controls::DOCUMENT_STRIP_HEIGHT * chrome;
        let banner_height = (notice_height + outline_bar_height) * chrome;
        let (autofill_bar_height, autofill_bar) = if autofill_preview {
            let (height, bar) = Self::autofill_canvas_bar(id, compact, c, cx);
            (height, Some(bar))
        } else {
            (0., None)
        };
        let body_top = header_height + tabs_height + banner_height + autofill_bar_height;
        // A modal drawer would cover the handles on a narrow canvas.
        let bottom_crop = compact && cropping;
        let crop_height = if bottom_crop {
            let expanded = tab.picture.toggled.contains("word-picture-offsets");
            ((viewport.height - px(body_top)) * 0.5).min(px(if expanded { 288. } else { 148. }))
        } else {
            px(0.)
        };
        let autofill_document = bottom_autofill && tab.autofill.compact_document();
        let autofill_document_bar =
            autofill_document.then(|| Self::autofill_compact_preview_control(tab, c, cx));
        let autofill_height = if autofill_document {
            px(34.)
        } else if bottom_autofill {
            let available = viewport.height - px(body_top);
            if tab.autofill.review_needs_scroll(viewport.height, true) {
                (available - px(15.)).clamp(px(0.), px(440.))
            } else {
                let share = if tab.autofill.reviewing_rows() {
                    0.72
                } else {
                    0.54
                };
                (available * share).clamp(px(0.), px(440.))
            }
        } else {
            px(0.)
        };
        let body_height = viewport.height - px(body_top) - crop_height - autofill_height;
        let rulers = tab.viewport.rulers && !focused && !autofill_preview;
        let ruler_height = if rulers { rulers::TOP } else { 0. };
        let canvas_height = (body_height - px(ruler_height)).max(px(1.));
        let canvas_size = size(px(canvas_width), canvas_height);
        let equation = preview
            .is_none()
            .then(|| tab.equation_preview(canvas_size, cx))
            .flatten();
        if let Some(equation) = &equation {
            preview = Some(equation.frame.clone());
        }
        let layout = match &preview {
            Some(frame) => frame.layout.clone(),
            None => tab.session.layout(),
        };
        let template_layout = autofill_preview.then(|| tab.session.layout());
        let inspector_layout = template_layout.as_ref().unwrap_or(&layout);
        let count = layout.pages.len();
        if count == 0 {
            return div().child("No page to display.");
        }
        let sel = preview
            .as_ref()
            .map_or(&tab.session.sel, |frame| &frame.selection);
        let cursor = tab.ime.composition().map(|state| state.origin());
        let caret = if autofill_preview {
            None
        } else if let Some(equation) = &equation {
            Some(equation.caret())
        } else {
            layout.caret_on(
                cursor.as_ref().unwrap_or(&sel.drag.end),
                tab.session.page_hint,
            )
        };
        let picture = if autofill_preview || equation.is_some() {
            None
        } else {
            tab.drag_outline(&layout)
                .or_else(|| tab.picture_hit(&layout, sel))
        };
        let multi_select = !autofill_preview && !tab.session.also_selected.is_empty();
        let crop_hit = picture.as_ref().filter(|_| cropping);
        tab.viewport.stack.set_crop(&layout, crop_hit);
        if cropping
            && let Some(hit) = &picture
            && tab.picture.crop.reveal_source()
        {
            // Expanding to the source image can move an inline picture to a new page.
            tab.viewport.view.page = hit.page;
            tab.viewport.reveal = Some(stack::Reveal::Zoom {
                page: hit.page,
                viewport_point: point(canvas_size.width / 2., canvas_size.height / 2.),
                page_point: point(
                    px(hit.rect.x + hit.rect.w / 2.),
                    px(hit.rect.y + hit.rect.h / 2.),
                ),
            });
        }
        tab.scroll_equation_drag(&layout, w, cx);
        let scrolling = tab.viewport.position_pages(
            id.0,
            &layout,
            canvas_size,
            (
                caret,
                focus_continuous,
                matches!(
                    tab.session.view.mode,
                    skaf_docs::layout::ViewMode::Reflow(_)
                ),
            ),
            w,
            cx,
        );
        tab.refresh_equation_drag(&layout);
        let resizing = resizing || tab.viewport.is_zooming() || (0. < chrome && chrome < 1.);
        let appearance_changed = tab.rasters.refreshing_appearance(tab.session.rev());
        let mode = if let Some(frame) = &preview {
            PaintMode::Preview(&frame.doc)
        } else if appearance_changed {
            PaintMode::AppearanceChanged
        } else if resizing {
            PaintMode::Resizing
        } else if scrolling {
            PaintMode::Scrolling
        } else {
            PaintMode::Normal
        };
        let active_autofill_field = tab
            .autofill
            .active_field()
            .filter(|_| autofill_fields && tools && tab.panel == DocsPanel::Mail && !focused)
            .map(skaf_docs::layout::display::autofill_field_key);
        tab.prepare_pages(
            id,
            &layout,
            w.scale_factor(),
            mode,
            (autofill_fields, active_autofill_field),
            cx,
        );
        let page = tab.viewport.view.page;
        let rev = tab.session.rev();
        let show_pages = chrome > 0. && (pages || left > 0.) && nav_width > 0.;
        let rows = if show_pages && (autofill_preview || !tab.outline) {
            tab.thumbnail_rows(
                count,
                panels.as_ref().map_or(
                    f32::from(viewport.height) - header_height - tabs_height,
                    |row| row.height,
                ),
                w,
                cx,
            )
        } else {
            tab.viewport.stack.thumbnail = None;
            tab.viewport.stack.thumbnail_motion = stack::ThumbnailMotion::Settled;
            0..0
        };
        if preview.is_none() || autofill_preview {
            tab.prepare_thumbnails(id, &layout, rows.clone(), autofill_preview, cx);
        }
        // Keep the typed page number intact until the user leaves the field.
        let number = (page + 1).to_string();
        let input = tab.page_input.read(cx);
        if !input.has_selection_focus(w, cx) && input.value().as_str() != number {
            tab.page_input
                .update(cx, |field, cx| field.set_value(number, w, cx));
        }
        let scale = tab.viewport.stack.scale;
        let visible = tab.viewport.stack.visible();
        let mut drawing_outlines = BTreeMap::<usize, Vec<AnyElement>>::new();
        if multi_select && !cropping {
            let moved = tab.moved_drawing_hits();
            let objects = moved.is_none().then(|| layout.object_index());
            let hits: Vec<_> =
                moved.as_ref().map_or_else(
                    || {
                        picture
                            .iter()
                            .chain(tab.session.also_selected.iter().filter_map(|pos| {
                                objects.as_ref()?.object(pos, tab.session.page_hint)
                            }))
                            .collect()
                    },
                    |hits| hits.iter().collect(),
                );
            for (index, hit) in hits
                .into_iter()
                .enumerate()
                .filter(|(_, hit)| visible.contains(&hit.page))
            {
                drawing_outlines
                    .entry(hit.page)
                    .or_default()
                    .push(tab.drawing_outline(hit, index));
            }
        }
        let crop_layer = crop_hit
            .filter(|hit| visible.contains(&hit.page))
            .map(|hit| {
                let overflow = tab.crop_overflow(hit, &layout, w.scale_factor());
                tab.crop_layer(hit, overflow, cx)
            });
        let (doc, sel) = match &preview {
            Some(frame) => (&frame.doc, &frame.selection),
            None => (&tab.session.doc, &tab.session.sel),
        };
        let mut highlights = BTreeMap::<usize, Vec<Div>>::new();
        if !cropping
            && preview.is_none()
            && let Some((story, numbering)) = tab.selected_list_marker
        {
            for page in visible.clone() {
                for (index, (_, parts, _)) in layout
                    .list_marker_highlights(page, story)
                    .enumerate()
                    .filter(|(_, (_, _, item))| *item == numbering)
                {
                    let [marker, gap] = parts.map(|rect| {
                        Bounds::new(
                            point(px(rect.x * scale), px(rect.y * scale)),
                            size(px(rect.w * scale), px(rect.h * scale)),
                        )
                    });
                    highlights
                        .entry(page)
                        .or_default()
                        .push(list_marker::selection_band(marker, gap, page, index, scale));
                }
            }
        }
        let cells = tab.session.cell_range();
        let chip_selection =
            active_autofill_field.is_some() && tab.autofill.has_field_selection(sel);
        if !autofill_preview
            && !cropping
            && !chip_selection
            && (!sel.is_collapsed() || cells.is_some() || tab.session.has_style_selection())
            && (picture.is_none() || tab.editing_shape_text())
            && !multi_select
        {
            let rects = if let Some(range) = cells {
                skaf_docs::table_mouse::cell_rects(&layout, doc, range)
            } else if let Some(segments) = tab
                .session
                .column_segments()
                .filter(|_| tab.session.has_style_selection())
            {
                segments
                    .iter()
                    .filter(|(start, _)| {
                        start.story != StoryRef::Body
                            || layout
                                .index
                                .get(&(start.story, start.path.clone()))
                                .is_some_and(|items| {
                                    items.iter().any(|(page, _)| visible.contains(page))
                                })
                    })
                    .flat_map(|(start, end)| {
                        skaf_docs::table_mouse::selection_rects(
                            &layout,
                            doc,
                            start,
                            end,
                            tab.session.page_hint,
                        )
                    })
                    .collect()
            } else {
                skaf_docs::table_mouse::selection_rects(
                    &layout,
                    doc,
                    &sel.drag.start,
                    &sel.drag.end,
                    tab.session.page_hint,
                )
            };
            for (i, r) in rects {
                if visible.contains(&i) {
                    highlights.entry(i).or_default().push(
                        div()
                            .absolute()
                            .left(px(r.x * scale))
                            .top(px(r.y * scale))
                            .w(px(r.w * scale))
                            .h(px(r.h * scale))
                            .bg(rgba(0x4094ff55)),
                    );
                }
            }
        }
        // Keep a single native text client even when the caret's sheet is scrolled out of view.
        let hook = tab.bounds.clone();
        let handle_input = accepting && !cropping && preview.is_none() && !tab.shapes.armed();
        let mut stack = div()
            .relative()
            .flex_none()
            .w(tab.viewport.stack.size.width)
            .h(tab.viewport.stack.size.height)
            .child(
                gpui::canvas(
                    move |bounds, _, _| hook.set(bounds),
                    move |bounds, _, win, cx| {
                        if handle_input {
                            win.handle_input(
                                &focus,
                                input::WordInput::new(bounds, entity.clone(), id, epoch),
                                cx,
                            );
                        }
                    },
                )
                .absolute()
                .size_full(),
            );
        let mut columns = Vec::new();
        let table_tool = if autofill_preview {
            None
        } else {
            tab.table_tool()
        };
        let show_header_footer = !autofill_preview && tab.session.in_header_footer() && !cropping;
        let comment_anchors = if show_cursor
            && preview.is_none()
            && !tab.shapes.armed()
            && table_tool.is_none()
            && !cropping
            && tab.session.view.show_markup
            && tab.session.prefs.markup.comments
        {
            tab.comment_preview
                .geometry
                .anchors(&tab.session, &layout, visible.clone(), scale)
        } else {
            Rc::default()
        };
        let comment_accent = raster::comment_accent(cx);
        for i in visible {
            let bounds = tab.viewport.stack.sheet(i);
            let bands = tab.rasters.bands(i);
            let fallback = (!autofill_preview && bands.is_empty())
                .then(|| {
                    tab.thumbnails
                        .get(&i)
                        .filter(|preview| {
                            preview.key
                                == (
                                    rev,
                                    skaf_docs::proofing::spelling_display_generation(&tab.session),
                                    tab.session.view.marks,
                                    tab.session.view.show_markup,
                                    comment_accent,
                                )
                        })
                        .map(|preview| &preview.image)
                })
                .flatten();
            let mut paper = div()
                .id(("word-paper", i))
                .debug_selector(|| {
                    if i == page {
                        "word-paper".into()
                    } else {
                        format!("word-paper-{i}")
                    }
                })
                .absolute()
                .left(bounds.left())
                .top(bounds.top())
                .w(bounds.size.width)
                .h(bounds.size.height)
                .bg(white())
                .shadow_md()
                .overflow_hidden()
                .children(bands.into_iter().map(|band| {
                    let top = px(band.top * scale);
                    let bottom = px(band.bottom * scale);
                    img(band.image.clone())
                        .absolute()
                        .left(px(0.))
                        .top(top)
                        .w(bounds.size.width)
                        .h(bottom - top)
                }))
                .when_some(fallback, |s, image| {
                    s.child(img(image.clone()).absolute().size_full())
                })
                .when(!autofill_preview && alignment.grid && !focused, |paper| {
                    paper.child(
                        gpui::canvas(
                            |_, _, _| (),
                            move |bounds, _, window, _| {
                                let viewport = window.content_mask().bounds;
                                alignment::paint(alignment, bounds, viewport, scale, None, window);
                            },
                        )
                        .absolute()
                        .inset_0()
                        .size_full(),
                    )
                })
                .when(!autofill_preview, |paper| {
                    paper.children(tab.gridlines(&layout.pages[i]))
                })
                .children(highlights.remove(&i).unwrap_or_default())
                .when(preview.is_none() && !cropping, |paper| {
                    paper.children(tab.page_style_guides(&layout.pages[i], scale))
                })
                .when(show_header_footer, |paper| {
                    paper.children(header_footer_guides(&layout.pages[i], scale))
                });
            if autofill_preview || cropping {
                stack = stack.child(paper);
                continue;
            }
            if tab.shapes.armed() {
                stack = stack.child(paper.child(tab.shape_overlay(i, &layout, alignment, cx)));
                continue;
            }
            match table_tool {
                Some(cursor::TableTool::Draw) => {
                    stack = stack.child(paper.child(tab.table_overlay(i, &layout, cx)));
                    continue;
                }
                Some(cursor::TableTool::Erase | cursor::TableTool::Paint) => {
                    stack = stack.child(paper.child(tab.table_pen_overlay(i, &layout, cx)));
                    continue;
                }
                Some(cursor::TableTool::FormatPainter) | None => {}
            }
            if equation.is_none() {
                paper = paper.child(picture::cursor_layer(id, i, layout.clone(), cx));
            }
            if preview.is_none() {
                paper = paper
                    .children(links::targets(&layout.pages[i], i, scale, id, rev, cx))
                    .children(notes::targets(&layout.pages[i], i, scale, id, tab, cx));
            }
            if preview.is_none() || equation.is_some() {
                paper = paper.children(check_boxes::targets(
                    &layout.pages[i],
                    i,
                    id,
                    tab,
                    equation.as_ref(),
                    w,
                    cx,
                ));
            }
            if picture.is_none() && !multi_select && (preview.is_none() || tab.transforming_table())
            {
                paper = paper.children(tab.table_grips(i, doc, &layout, &mut columns, cx));
            }
            if multi_select {
                paper = paper.children(drawing_outlines.remove(&i).unwrap_or_default());
            } else if let Some(hit) = picture.as_ref().filter(|hit| hit.page == i) {
                paper = paper.children(tab.picture_overlay(hit, &layout));
            }
            paper = if let Some(drag) = &tab.drags.equation_drag {
                paper.cursor(drag.cursor())
            } else if let Some(drag) = &tab.drags.drop_cap_drag {
                paper.cursor(drag.cursor())
            } else {
                paper.cursor_text()
            }
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |s, event: &MouseDownEvent, w, cx| {
                    w.prevent_default();
                    if let Some(tab) = s.word_mut()
                        && tab.comment_preview.dismiss()
                    {
                        cx.notify();
                    }
                    s.word_pointer(
                        i,
                        event.position,
                        event.modifiers,
                        PointerSelect::press(event.click_count),
                        w,
                        cx,
                    );
                }),
            )
            .on_mouse_move(cx.listener(move |s, event: &MouseMoveEvent, w, cx| {
                if event.pressed_button == Some(MouseButton::Left) && s.focus().is_focused(w) {
                    if let Some(tab) = s.word_mut()
                        && tab.comment_preview.dismiss()
                    {
                        cx.notify();
                    }
                    s.word_pointer(
                        i,
                        event.position,
                        event.modifiers,
                        PointerSelect::Drag,
                        w,
                        cx,
                    );
                }
            }));
            if caret.is_some_and(|k| k.page == i)
                && let Some(caret_bounds) = tab.viewport.caret_in_stack
            {
                let pos = caret_bounds.origin - bounds.origin;
                if accepting
                    && equation.is_none()
                    && sel.is_collapsed()
                    && tab.selected_list_marker.is_none()
                    && cells.is_none()
                    && !tab.transforming_table()
                {
                    paper = paper.child(
                        div()
                            .absolute()
                            .debug_selector(|| "word-caret".into())
                            .left(pos.x)
                            .top(pos.y)
                            .w(caret_bounds.size.width)
                            .h(caret_bounds.size.height)
                            .bg(rgb(0x1564d2)),
                    );
                }
                if let Some(composition) = tab.ime.composition()
                    && !composition.preedit.is_empty()
                {
                    paper = paper.child(
                        div()
                            .absolute()
                            .left(pos.x)
                            .top(pos.y)
                            .bg(white())
                            .text_color(black())
                            .underline()
                            .child(composition.preedit.clone()),
                    );
                }
            }
            if let Some(equation) = &equation
                && equation.caret().page == i
            {
                paper = paper.children(tab.equation_field(equation, w, cx));
            }
            paper = paper.children(tab.equation_grip(i, &layout, equation.as_ref(), w, cx));
            if equation.is_none() && picture.is_none() && !multi_select {
                paper = paper.children(tab.drop_cap_overlay(i, &layout, sel, cx));
            }
            paper = paper.children(comments::targets(
                &mut tab.comment_preview,
                &comment_anchors,
                i,
                id,
                w,
                cx,
            ));
            if equation.is_some() {
                stack = stack.child(paper);
            } else {
                stack = stack.child(picture::context_menu(paper, id, i, cx));
            }
        }
        if let Some(tool) = table_tool.filter(|_| show_cursor) {
            let sheets = tab
                .viewport
                .stack
                .visible()
                .map(|i| tab.viewport.stack.sheet(i))
                .collect();
            stack = stack.child(cursor::table_layer(
                tool,
                sheets,
                #[cfg(target_os = "macos")]
                paper_cursor,
            ));
        }
        // The crop and its hit targets may extend past any of the paper edges.
        stack = stack.children(crop_layer);
        let comment_note = comments::note(tab, &comment_anchors, id, c, w, cx);
        let viewport = div()
            .id(("word-canvas", id.0))
            .debug_selector(|| "word-canvas".into())
            .flex_1()
            .min_h_0()
            .overflow_scroll()
            .track_scroll(&tab.viewport.scroll)
            .on_pinch(cx.listener(move |editor, event: &PinchEvent, _, cx| {
                if event.delta != 0.
                    && editor.active_word() == Some(id)
                    && let Some(tab) = editor.word_mut()
                {
                    tab.viewport
                        .zoom_at(event.position, (1. + event.delta).max(0.5));
                    cx.stop_propagation();
                    cx.notify();
                }
            }))
            .child(stack);
        let body = col()
            .relative()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .bg(c.canvas)
            .overflow_hidden()
            .child(div().flex_none().h(px(ruler_height)))
            .child(
                ::ui::smooth_scroll_with(viewport, &tab.viewport.scroll).on_input(cx.listener(
                    move |editor, event: &ScrollEvent, w, cx| {
                        if editor.active_word() != Some(id) {
                            return;
                        }
                        let Some(tab) = editor.word_mut() else { return };
                        tab.viewport.interrupt_jump();
                        if event.source != ScrollSource::Pointer || !event.modifiers.secondary(cx) {
                            return;
                        }
                        // One toolbar step per notch, continuous scaling for precise wheels.
                        let steps = match event.delta {
                            ScrollDelta::Lines(delta) => delta.y.clamp(-1., 1.),
                            ScrollDelta::Pixels(delta) => f32::from(delta.y) / 100.,
                        };
                        if steps != 0. {
                            w.prevent_default();
                            tab.viewport.zoom_at(event.position, 1.2_f32.powf(steps));
                            cx.notify();
                        }
                    },
                )),
            )
            // Comment placement uses window coordinates, so host the note
            // beside the scroll viewport rather than inside the scrolled stack.
            .children(comment_note)
            // The scroll handle's bounds exclude the fixed ruler above the canvas.
            .when(!focused, |body| {
                body.child(
                    gpui_base::Scrollbar::new(&tab.viewport.scroll)
                        .mode(gpui_base::ScrollbarMode::Scrolling),
                )
            })
            .when(!autofill_preview && tab.shapes.armed(), |body| {
                body.child(tab.shape_prompt(ruler_height, c, cx))
            })
            .when(note_return && !cropping, |body| {
                body.child(
                    div()
                        .absolute()
                        .right(px(12.))
                        .top(px(ruler_height + 8.))
                        .occlude()
                        .child(
                            ::ui::action_button(
                                "word-canvas-note-back",
                                "Back to reference",
                                cx.listener(|editor, _, w, cx| {
                                    editor.back_to_word_reference(w, cx)
                                }),
                            )
                            .debug_selector(|| "word-canvas-note-back".into())
                            .outline()
                            .bg(c.bg)
                            .h(px(32.))
                            .px(px(8.))
                            .gap(px(8.))
                            .text_color(FileFormat::Docs.color(c))
                            .child(icon("arrow-left", 16.))
                            .child("Back to reference"),
                        ),
                )
            });
        let body = body.when(rulers, |s| {
            rulers::frame(s, tab, &layout, canvas_size, columns, c, cx)
        });
        let body = drop_cap::track(
            equation::track(
                table::track(picture::track(rulers::track(body, cx), cx), cx),
                cx,
            ),
            cx,
        );
        let mut nav = show_pages
            .then(|| navigation::rail((id, tab), &layout, rows, c, w, cx).w(px(nav_width)));
        let row_nav = if panels.is_some() { nav.take() } else { None };
        let toolbar = (chrome > 0.).then(|| toolbar::writing_bar(id, tab, width, pages, c, w, cx));
        let controls = navigation::page_controls(
            tab,
            count,
            proof_count,
            width,
            transition.focus_controls,
            c,
            cx,
        );
        let above = -tab.viewport.scroll.offset().y;
        let below = tab.viewport.stack.size.height - canvas_height - above;
        let body = body.when(chrome < 1., |body| {
            self.focus_masks(body, 1. - chrome, [above, below], w, cx)
        });
        let body = col()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .when(chrome > 0., |s| {
                s.child(
                    self.document_strip(px(canvas_width), cx)
                        .h(px(tabs_height))
                        .opacity(chrome)
                        .overflow_hidden(),
                )
            })
            .when(banner_height > 0., |s| {
                if chrome == 1. {
                    return s.children(notice).children(outline_bar);
                }
                s.child(
                    col()
                        .flex_none()
                        .h(px(banner_height))
                        .opacity(chrome)
                        .overflow_hidden()
                        .children(notice)
                        .children(outline_bar),
                )
            })
            .children(autofill_bar)
            .child(body)
            .when(bottom_crop || bottom_autofill, |column| {
                column.child(
                    col()
                        .flex_none()
                        .h(crop_height + autofill_height)
                        .border_t_1()
                        .border_color(c.line)
                        .map(|panel| {
                            if let Some(control) = autofill_document_bar {
                                panel.child(control)
                            } else {
                                panel.child(
                                    self.word_inspector(width, inspector_layout, w, cx).h_full(),
                                )
                            }
                        }),
                )
            });
        if !autofill_preview {
            self.record_reading_position(cx);
        }
        col()
            .flex_1()
            .min_h_0()
            .when_some(toolbar, |s, toolbar| {
                if chrome == 1. {
                    s.child(toolbar)
                } else {
                    s.child(
                        col()
                            .flex_none()
                            .h(px(::ui::chrome::TOOLBAR_HEIGHT * chrome))
                            .opacity(chrome)
                            .justify_end()
                            .overflow_hidden()
                            .child(toolbar),
                    )
                }
            })
            .child(
                row()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .items_stretch()
                    .when(!compact, |s| {
                        s.when_some(nav.take(), |s, panel| {
                            s.child(
                                row()
                                    .items_stretch()
                                    .flex_none()
                                    .justify_end()
                                    .overflow_hidden()
                                    .w(px(left))
                                    .opacity(chrome)
                                    .child(panel),
                            )
                        })
                    })
                    .child(body)
                    .when(
                        panels.is_none()
                            && compact
                            && !focused
                            && !bottom_crop
                            && (pages || !bottom_autofill && tools),
                        |s| {
                            s.child(
                                div()
                                    .absolute()
                                    .inset_0()
                                    .bg(black().opacity(0.24))
                                    .occlude()
                                    .on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener(move |this, _, w, cx| {
                                            let action = if pages {
                                                Action::Pages
                                            } else {
                                                Action::ClosePanel
                                            };
                                            this.dispatch(Command::Word(action), w, cx);
                                            cx.stop_propagation();
                                        }),
                                    ),
                            )
                        },
                    )
                    .when_some(nav, |s, panel| {
                        s.child(
                            Sidebar::Navigation
                                .drawer(panel, nav_width, left_progress * chrome)
                                .opacity(chrome),
                        )
                    })
                    .when(
                        panels.is_none()
                            && chrome > 0.
                            && !bottom_crop
                            && !bottom_autofill
                            && (tools || right > 0.),
                        |s| {
                            let panel = self.word_inspector(tools_width, inspector_layout, w, cx);
                            if compact {
                                s.child(
                                    Sidebar::Inspector
                                        .drawer(panel, tools_width, right_progress * chrome)
                                        .opacity(chrome),
                                )
                            } else {
                                s.child(
                                    row()
                                        .items_stretch()
                                        .flex_none()
                                        .overflow_hidden()
                                        .w(px(right))
                                        .opacity(chrome)
                                        .child(panel),
                                )
                            }
                        },
                    )
                    .when(
                        chrome == 1. && !compact && pages && left_progress == 1.,
                        |s| {
                            s.child(Sidebar::Navigation.divider(
                                "word-navigation-divider",
                                left,
                                MIN_NAV_WIDTH..=MAX_NAV_WIDTH.min(sidebar_space - right),
                                c,
                                cx,
                                |editor, width, cx| {
                                    editor.resize_panel(Sidebar::Navigation, width, cx)
                                },
                            ))
                        },
                    )
                    .when(
                        chrome == 1. && !compact && tools && right_progress == 1.,
                        |s| {
                            s.child(Sidebar::Inspector.divider(
                                "word-inspector-divider",
                                right,
                                min_tools_width..=MAX_TOOLS_WIDTH.min(sidebar_space - left),
                                c,
                                cx,
                                |editor, width, cx| {
                                    editor.resize_panel(Sidebar::Inspector, width, cx)
                                },
                            ))
                        },
                    ),
            )
            .when_some(panels.filter(|p| p.height > 0.), |s, row| {
                s.child(
                    row.render(c)
                        .children(row_nav)
                        .when(row.inspector > 0., |s| {
                            s.child(self.word_inspector(row.inspector, inspector_layout, w, cx))
                        }),
                )
            })
            .child(self.page_toolbar(controls, width, &transition, w, cx))
    }
}
impl<T: crate::Host> WordPageExt for T {}

#[cfg(feature = "test-support")]
#[expect(
    clippy::expect_used,
    reason = "The rendering tests require visible fixture elements"
)]
impl WordTab {
    pub fn test_cell_center(&mut self, row_index: usize, column: usize) -> Point<Pixels> {
        let layout = self.session.layout();
        let rect = layout.pages[0]
            .items
            .iter()
            .find_map(|item| match item {
                skaf_docs::layout::Placed::Cell {
                    rect, row, cell, ..
                } if (*row, *cell) == (row_index, column) => Some(rect),
                _ => None,
            })
            .expect("table cell on first page");
        self.bounds.get().origin
            + self.viewport.stack.sheet(0).origin
            + point(
                px((rect.x + rect.w * 0.5) * self.viewport.stack.scale),
                px((rect.y + rect.h * 0.5) * self.viewport.stack.scale),
            )
    }

    pub fn rendered_word_page(&self, page: usize) -> Arc<RenderImage> {
        self.rasters.image(page).expect("visible page").clone()
    }

    pub fn rendered_word_thumbnail(&self, page: usize) -> Arc<RenderImage> {
        self.thumbnail(page, self.showing_autofill_preview())
            .expect("visible page thumbnail")
            .image
            .clone()
    }
}
