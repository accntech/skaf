mod comments;
pub(crate) use comments::ActiveSheetComment;
mod grid;
mod ranges;
mod references;
mod sheet_format;
mod sheets;
mod workspace;
mod workbooks;
mod workbook_links;
pub(crate) use grid::SheetResize;
pub(crate) use sheets::SheetsChrome;
pub use sheets::SheetTool;
pub(crate) fn sheet_auto_expand_table_rows(cx: &App) -> bool {
    sheets::document_properties::expand_table_rows(cx)
}
pub(crate) use references::FormulaReferences;

#[derive(Clone)]
pub(crate) struct SheetShift {
    sheets: Vec<usize>,
    range: ranges::CellRange,
    axis: ranges::InsertAxis,
    insert: bool,
}

#[derive(Clone)]
pub(crate) enum SheetMotion {
    Shift(SheetShift),
    Move(grid::SheetMove),
}

impl SheetMotion {
    pub(crate) fn prepare_animation(
        &self,
        view: &OfficeView,
        forward: bool,
        cx: &App,
    ) -> Option<PreparedSheetMotion> {
        match self {
            Self::Shift(edit) => edit.prepare_animation(view, forward, cx).map(PreparedSheetMotion::Shift),
            Self::Move(edit) => edit.prepare_animation(view, forward, cx).map(PreparedSheetMotion::Move),
        }
    }
}

pub(crate) enum PreparedSheetMotion {
    Shift(grid::SheetShiftAnimation),
    Move(grid::SheetMoveAnimation),
}

impl PreparedSheetMotion {
    pub(crate) fn play(self, view: &OfficeView, cx: &App) {
        match self {
            Self::Shift(animation) => animation.play(view, cx),
            Self::Move(animation) => animation.play(view, cx),
        }
    }
}

use gpui::{prelude::*, *};
use gpui_component::input::Textarea;
use ui::{Button, Colors, action_button, col, palette, row};

use crate::{
    CancelSlideEdit, CloseOffice, FindSlideTool, OfficeView, RedoOffice, SaveCopy, UndoOffice,
    document::{CellKind, Contents, Target, column_label},
};

use workspace::WorkspaceWidths;

// Keep the worksheet paper light in both themes so workbook colors render as stored.
const SHEET_BACKGROUND: u32 = 0xffffff;
const SHEET_FOREGROUND: u32 = 0x111111;

fn sheet_selection_colors(colors: Colors) -> (Rgba, Rgba) {
    if ui::theme::contrast_ratio(colors.accent, colors.tint) >= 4.5 {
        (colors.tint, colors.accent)
    } else {
        (colors.button_primary, colors.button_primary_fg)
    }
}

pub(crate) fn slide_document_width(width: Pixels, navigation: bool, inspector: bool) -> Pixels {
    let widths = WorkspaceWidths::new(width, navigation, inspector);
    width - widths.navigation - widths.inspector
}

#[derive(Clone)]
pub(crate) enum SheetRepeat {
    Tool(SheetTool),
    Format(sheet_format::Change),
    EnterCell {
        value: crate::document::DraftValue,
        from: (u32, u32),
    },
    DateTime(bool),
    Fill(ranges::FillDirection),
    FlashFill,
    Merge(Option<skaf_sheets_engine::MergeMode>),
    Shift(ranges::InsertAxis, bool),
    Paste(ClipboardItem, Option<ranges::PasteSettings>),
}

impl OfficeView {
    pub(crate) fn can_edit_cell_formula(&self) -> bool {
        self.can_edit_selected_cell()
            || !self.busy()
                && self.selected_range().is_some_and(|range| {
                    self.workbook_session().is_some_and(|book| {
                        book.can_replace_legacy_array(self.index, range.merge())
                    })
                })
    }

    pub(crate) fn record_sheet_repeat(&mut self, action: SheetRepeat) {
        self.capture_sheet_macro_step(&action, None);
        self.sheets.repeat_sheet_action = Some((self.history.revision(), action));
    }

    fn record_sheet_repeat_for_range(&mut self, action: SheetRepeat, range: ranges::CellRange) {
        self.capture_sheet_macro_step(&action, Some(range));
        self.sheets.repeat_sheet_action = Some((self.history.revision(), action));
    }
}

pub(crate) const PARAGRAPHS: usize = 24;

impl Render for OfficeView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.sync_sheet_input_wrap(window, cx);
        self.sync_sheet_tab_drag(window, cx);
        let colors = palette(cx);
        if self.workbook_session().is_some() {
            self.sync_formula_references(colors.dark, window, cx);
        }
        let source = self.source.title();
        let unsaved = self.tab_dirty(cx);
        let viewport = window.viewport_size();
        let playing = self.slides_playing();
        let sorting = self.slides_sorting();
        let widths = WorkspaceWidths::new(
            viewport.width,
            self.show_navigation && !playing && !sorting,
            self.show_inspector && !playing && !sorting,
        );
        let compact = viewport.width < px(810.);
        let contents = self.opened.as_ref().map(|opened| &opened.contents);
        let document_strip = self.document_strip.take();
        col()
            .track_focus(&self.focus)
            .capture_key_down(cx.listener(OfficeView::sheet_focus_key))
            .key_context(if self.embedded {
                "SkafWorkbookTab"
            } else {
                "SkafOffice"
            })
            .on_action(cx.listener(|view, _: &UndoOffice, window, cx| {
                if !view.focused_input(window, cx) {
                    view.step_history(false, window, cx);
                }
            }))
            .on_action(cx.listener(|view, _: &RedoOffice, window, cx| {
                if !view.focused_input(window, cx) {
                    view.step_history(true, window, cx);
                }
            }))
            .on_action(cx.listener(|view, _: &SaveCopy, window, cx| view.save(window, cx)))
            .on_action(cx.listener(|view, _: &CloseOffice, window, cx| {
                if !view.embedded && view.may_close(window, cx) {
                    window.remove_window();
                }
            }))
            .on_action(
                cx.listener(|view, _: &FindSlideTool, window, cx| view.find_slide_tool(window, cx)),
            )
            .on_action(cx.listener(|view, _: &CancelSlideEdit, window, cx| {
                view.cancel_slide_edit(window, cx)
            }))
            .on_key_down(cx.listener(OfficeView::slide_show_key))
            .size_full()
            .bg(colors.bg)
            .text_color(colors.fg)
            .text_sm()
            .when(
                !playing && matches!(self.source.kind, crate::document::Kind::Presentation),
                |outer| {
                    outer
                        .when(!self.embedded, |outer| {
                            outer.child(self.slide_titlebar(compact, colors, window, cx))
                        })
                        .child(self.workspace_toolbar(contents, compact, colors, cx))
                        .children(self.slide_find_panel(colors, cx))
                },
            )
            .map(|this| {
                let Some(contents) = contents else {
                    return this.children(document_strip);
                };
                if let Contents::Workbook { names } = contents {
                    return this.child(
                        self.sheets_workspace(
                            names,
                            document_strip
                                .unwrap_or_else(|| self.document_tab(source, unsaved, colors, cx)),
                            viewport,
                            colors,
                            window,
                            cx,
                        ),
                    );
                }
                let canvas_viewport = size(
                    viewport.width - widths.navigation - widths.inspector,
                    viewport.height,
                );
                this.child(
                    row()
                        .debug_selector(|| "office-workspace".into())
                        .items_stretch()
                        .flex_1()
                        .min_h_0()
                        .when(widths.navigation > px(0.), |workspace| {
                            workspace.child(self.slides_navigator(widths.navigation, colors, cx))
                        })
                        .child(
                            col()
                                .flex_1()
                                .min_w_0()
                                .min_h_0()
                                .overflow_hidden()
                                .children((!playing).then(|| {
                                    document_strip.unwrap_or_else(|| {
                                        self.document_tab(source, unsaved, colors, cx)
                                    })
                                }))
                                .child(self.render_slide_area(canvas_viewport, colors, cx)),
                        )
                        .when(widths.inspector > px(0.), |workspace| {
                            workspace.child(self.inspector(contents, widths.inspector, colors, cx))
                        }),
                )
                .child(self.slide_status_bar(
                    viewport.width < px(460.),
                    colors,
                    cx,
                ))
            })
            .when(self.opened.is_none(), |outer| {
                outer.child(
                    col()
                        .flex_1()
                        .justify_center()
                        .items_center()
                        .p_6()
                        .text_color(colors.muted)
                        .child(if self.busy() {
                            "Opening Office file…"
                        } else {
                            "The Office file could not be opened."
                        }),
                )
            })
            .when_some(
                self.status
                    .as_ref()
                    .filter(|_| !matches!(contents, Some(Contents::Workbook { .. }))),
                |view, (error, message)| {
                    view.child(
                        div()
                            .flex_none()
                            .px_4()
                            .py_2()
                            .border_t_1()
                            .border_color(colors.line)
                            .text_color(if *error { colors.danger } else { colors.muted })
                            .child(message.clone()),
                    )
                },
            )
            .when(
                self.busy() && matches!(contents, Some(Contents::Slides { .. })),
                |view| {
                    view.child(
                        div()
                            .flex_none()
                            .px_4()
                            .py_2()
                            .text_color(colors.muted)
                            .child("Working…"),
                    )
                },
            )
    }
}

impl OfficeView {
    fn history_button(&self, redo: bool, cx: &Context<Self>) -> Button {
        let (id, label, icon) = if redo {
            ("office-redo", "Redo", "redo-2")
        } else {
            ("office-undo", "Undo", "undo-2")
        };
        action_button(
            id,
            label,
            cx.listener(move |view, _, window, cx| view.step_history(redo, window, cx)),
        )
        .tool_icon(icon, label)
        .enabled(!self.busy() && !self.draft_changed(cx) && self.history.can_step(redo))
    }

    fn formula_bar(&self, info: skaf_sheets_engine::CellInfo, colors: Colors) -> Div {
        use skaf_sheets_engine::CellState;
        let status = match info.state {
            CellState::Calculated => "Calculated here",
            CellState::Cached => "Last saved value",
            CellState::Stale => "Saved value. Recalculation needed",
            CellState::Unavailable => "No calculated value",
            CellState::Error => "Formula error",
            CellState::Blank | CellState::Literal => "Value",
        };
        let result = info
            .value
            .as_ref()
            .map_or("—".to_owned(), |value| short_text(&value.text, 120));
        col()
            .flex_none()
            .px_4()
            .py_2()
            .gap_1()
            .child(
                div()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_xs()
                    .child("Formula"),
            )
            .child(
                div()
                    .text_sm()
                    .text_ellipsis()
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .child(short_text(info.formula.as_deref().unwrap_or_default(), 320)),
            )
            .child(
                div()
                    .text_xs()
                    .text_color(colors.muted)
                    .child(format!("{status} · {result}")),
            )
    }

    pub(crate) fn edit_bar(&self, colors: Colors, cx: &Context<Self>) -> Div {
        let Some(target) = self.selection else {
            return div()
                .flex_none()
                .px_4()
                .py_2()
                .text_color(colors.muted)
                .child("Select a cell or paragraph to edit its text.");
        };
        let cell = matches!(target, Target::Cell(..));
        if let Some(formula) = self.formula(target) {
            return self.formula_bar(formula, colors);
        }
        let label = match target {
            Target::Cell(_, row, column) => format!("Cell {}{}", column_label(column), row + 1),
            Target::Paragraph(_, paragraph) => format!("Paragraph {}", paragraph + 1),
            Target::TextBox(_, _) => "Text box".to_owned(),
            Target::Hidden(_) | Target::Shape(..) => String::new(),
        };
        col()
            .flex_none()
            .p_3()
            .gap_2()
            .child(
                row()
                    .gap_2()
                    .flex_wrap()
                    .child(
                        div()
                            .mr_2()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(label.clone()),
                    )
                    .when(cell, |row| {
                        row.children(
                            [CellKind::Text, CellKind::Number, CellKind::Boolean]
                                .into_iter()
                                .map(|kind| {
                                    let (id, label) = match kind {
                                        CellKind::Text => ("office-text", "Text"),
                                        CellKind::Number => ("office-number", "Number"),
                                        CellKind::Boolean => ("office-boolean", "Boolean"),
                                    };
                                    action_button(
                                        id,
                                        label,
                                        cx.listener(move |view, _, _, cx| {
                                            view.draft.kind = kind;
                                            cx.notify();
                                        }),
                                    )
                                    .labeled("", label)
                                    .selected(self.draft.kind == kind)
                                    .enabled(!self.busy())
                                }),
                        )
                    }),
            )
            .child(
                Textarea::new(&self.input)
                    .aria_label(label)
                    .h(px(82.))
                    .disabled(self.busy()),
            )
            .child(
                row()
                    .gap_2()
                    .child(
                        action_button(
                            "office-apply",
                            "Apply change",
                            cx.listener(|view, _, window, cx| view.apply_input(window, cx)),
                        )
                        .labeled("", "Apply")
                        .primary()
                        .enabled(!self.busy() && self.draft_changed(cx)),
                    )
                    .child(
                        action_button(
                            "office-revert",
                            "Revert draft",
                            cx.listener(|view, _, window, cx| {
                                view.revert_draft(window, cx);
                            }),
                        )
                        .labeled("", "Revert")
                        .outline()
                        .enabled(!self.busy() && self.draft_changed(cx)),
                    ),
            )
    }
}

pub(crate) fn short_text(value: &str, limit: usize) -> String {
    let mut text: String = value
        .chars()
        .take(limit)
        .map(|ch| if ch.is_control() { ' ' } else { ch })
        .collect();
    if value.chars().nth(limit).is_some() {
        text.push('…');
    }
    text
}
