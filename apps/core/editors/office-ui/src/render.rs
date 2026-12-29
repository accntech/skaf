mod workspace;

use gpui::{prelude::*, *};
use gpui_component::input::Textarea;
use ui::{Button, Colors, action_button, col, palette, row, spacer};

use crate::{
    CloseOffice, OfficeView, RedoOffice, SaveCopy, UndoOffice,
    document::{
        COLUMNS, CellKind, Contents, DraftValue, GRID_COLUMNS, GRID_ROWS, ROWS, Target,
        column_label,
    },
    slide_canvas,
};

use workspace::WorkspaceWidths;

pub(crate) const PARAGRAPHS: usize = 24;

impl Render for OfficeView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = palette(cx);
        let source = self.source.title();
        let unsaved = self.history.dirty() || self.draft_changed(cx);
        let viewport = window.viewport_size();
        let widths =
            WorkspaceWidths::new(viewport.width, self.show_navigation, self.show_inspector);
        let compact = viewport.width < px(810.);
        let contents = self.opened.as_ref().map(|opened| &opened.contents);
        col()
            .track_focus(&self.focus)
            .key_context("SkafOffice")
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
                if view.may_close(window, cx) {
                    window.remove_window();
                }
            }))
            .size_full()
            .bg(colors.bg)
            .text_color(colors.fg)
            .text_sm()
            .child(self.workspace_toolbar(contents, compact, colors, cx))
            .when_some(contents, |this, contents| {
                let canvas = match contents {
                    Contents::Workbook { grid, .. } => self.workbook(grid, colors, cx),
                    Contents::Slides { layout } => self
                        .opened
                        .as_ref()
                        .and_then(|opened| opened.edits.presentation())
                        .map_or_else(div, |deck| {
                            self.slides(
                                deck,
                                layout.as_ref(),
                                size(
                                    viewport.width - widths.navigation - widths.inspector,
                                    viewport.height,
                                ),
                                colors,
                                cx,
                            )
                        }),
                };
                this.child(
                    row()
                        .debug_selector(|| "office-workspace".into())
                        .items_stretch()
                        .flex_1()
                        .min_h_0()
                        .when(widths.navigation > px(0.), |workspace| {
                            workspace.child(self.navigator(contents, widths.navigation, colors, cx))
                        })
                        .child(
                            col()
                                .flex_1()
                                .min_w_0()
                                .min_h_0()
                                .overflow_hidden()
                                .child(self.document_tab(source, unsaved, colors, cx))
                                .child(canvas)
                                .child(self.page_navigation(contents, colors, cx)),
                        )
                        .when(widths.inspector > px(0.), |workspace| {
                            workspace.child(self.inspector(contents, widths.inspector, colors, cx))
                        }),
                )
            })
            .when(self.opened.is_none(), |outer| {
                outer.child(
                    col()
                        .flex_1()
                        .justify_center()
                        .items_center()
                        .p_6()
                        .text_color(colors.muted)
                        .child(if self.busy {
                            "Opening Office file…"
                        } else {
                            "The Office file could not be opened."
                        }),
                )
            })
            .when_some(self.status.as_ref(), |view, (error, message)| {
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
            })
            .when(self.busy && self.opened.is_some(), |view| {
                view.child(
                    div()
                        .flex_none()
                        .px_4()
                        .py_2()
                        .text_color(colors.muted)
                        .child("Working…"),
                )
            })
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
        .enabled(!self.busy && !self.draft_changed(cx) && self.history.can_step(redo))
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

    fn geometry_controls(
        &self,
        shape: &skaf_slides_engine::SlideShape,
        colors: Colors,
        cx: &Context<Self>,
    ) -> Div {
        use crate::document::Geometry;
        const STEP: i64 = 91_440;
        type GeometryAction = (&'static str, &'static str, fn(Geometry) -> Geometry);
        let actions: [GeometryAction; 8] = [
            ("office-shape-left", "Move Left", |g| Geometry {
                x: g.x.saturating_sub(STEP),
                ..g
            }),
            ("office-shape-right", "Move Right", |g| Geometry {
                x: g.x.saturating_add(STEP),
                ..g
            }),
            ("office-shape-up", "Move Up", |g| Geometry {
                y: g.y.saturating_sub(STEP),
                ..g
            }),
            ("office-shape-down", "Move Down", |g| Geometry {
                y: g.y.saturating_add(STEP),
                ..g
            }),
            ("office-shape-narrower", "Narrower", |g| Geometry {
                width: g.width.saturating_sub(STEP as u64).max(1),
                ..g
            }),
            ("office-shape-wider", "Wider", |g| Geometry {
                width: g.width.saturating_add(STEP as u64),
                ..g
            }),
            ("office-shape-shorter", "Shorter", |g| Geometry {
                height: g.height.saturating_sub(STEP as u64).max(1),
                ..g
            }),
            ("office-shape-taller", "Taller", |g| Geometry {
                height: g.height.saturating_add(STEP as u64),
                ..g
            }),
        ];
        let shape_id = shape.id;
        col()
            .flex_none()
            .gap_2()
            .p_3()
            .child(
                div()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child("Position and size"),
            )
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .text_color(colors.muted)
                    .text_xs()
                    .child(shape.name.clone()),
            )
            .child(row().flex_wrap().gap_1().children(actions.into_iter().map(
                |(id, label, change)| {
                    action_button(
                        id,
                        label,
                        cx.listener(move |view, _, w, cx| {
                            view.change_shape(shape_id, change, w, cx);
                        }),
                    )
                    .labeled("", label)
                    .outline()
                    .enabled(!self.busy)
                },
            )))
    }

    fn workbook(
        &self,
        grid: &[Vec<Option<crate::GridCell>>],
        colors: Colors,
        cx: &Context<Self>,
    ) -> Div {
        if grid.is_empty() {
            return col()
                .flex_1()
                .p_4()
                .text_color(colors.muted)
                .child("This tab has no editable cell grid.");
        }
        let (first_row, first_column) = self.origin;
        let editable = !self.busy && self.tab_count() > 0;
        let controls = row()
            .px_2()
            .h(px(33.))
            .gap_1()
            .flex_none()
            .border_b_1()
            .border_color(colors.line)
            .child(self.grid_navigation(
                "office-rows-up",
                "Rows Up",
                "arrow-up",
                first_row > 0,
                (first_row.saturating_sub(ROWS), first_column),
                cx,
            ))
            .child(self.grid_navigation(
                "office-rows-down",
                "Rows Down",
                "arrow-down",
                first_row + ROWS < GRID_ROWS,
                (first_row + ROWS, first_column),
                cx,
            ))
            .child(self.grid_navigation(
                "office-cols-left",
                "Columns Left",
                "arrow-left",
                first_column > 0,
                (first_row, first_column.saturating_sub(COLUMNS)),
                cx,
            ))
            .child(self.grid_navigation(
                "office-cols-right",
                "Columns Right",
                "arrow-right",
                first_column + COLUMNS < GRID_COLUMNS,
                (first_row, first_column + COLUMNS),
                cx,
            ));
        let grid_width = px(42. + 112. * COLUMNS as f32);
        let mut table = col().min_w(grid_width).flex_none().text_xs().child(
            row()
                .min_h(px(29.))
                .bg(colors.footer)
                .font_weight(FontWeight::MEDIUM)
                .child(div().w(px(42.)))
                .children(
                    (first_column..(first_column + COLUMNS).min(GRID_COLUMNS)).map(|column| {
                        div()
                            .flex_none()
                            .w(px(112.))
                            .px_2()
                            .child(column_label(column))
                    }),
                ),
        );
        for (row_index, line) in grid.iter().enumerate() {
            let row_index = row_index as u32;
            let absolute_row = first_row + row_index;
            if absolute_row >= GRID_ROWS {
                break;
            }
            table = table.child(
                row()
                    .flex_none()
                    .items_stretch()
                    .border_t_1()
                    .border_color(colors.line)
                    .child(
                        div()
                            .w(px(42.))
                            .flex_none()
                            .px_2()
                            .py_1()
                            .text_color(colors.muted)
                            .bg(colors.footer)
                            .child((absolute_row + 1).to_string()),
                    )
                    .children(line.iter().enumerate().map(|(column_index, cell)| {
                        let absolute_column = first_column + column_index as u32;
                        let target = Target::Cell(self.index, absolute_row, absolute_column);
                        let address =
                            format!("{}{}", column_label(absolute_column), absolute_row + 1);
                        let value = cell.as_ref().map(|cell| cell.text.clone());
                        let label = value.as_deref().map_or_else(
                            || address.clone(),
                            |value| format!("{address}, {}", short_text(value, 64)),
                        );
                        action_button(
                            (
                                "office-cell",
                                (row_index * COLUMNS + column_index as u32) as usize,
                            ),
                            label,
                            cx.listener(move |view, _, window, cx| view.select(target, window, cx)),
                        )
                        .selected(self.selection == Some(target))
                        .enabled(editable && absolute_column < GRID_COLUMNS)
                        .w(px(112.))
                        .h(px(28.))
                        .px_2()
                        .rounded_none()
                        .child(
                            div()
                                .w_full()
                                .whitespace_nowrap()
                                .overflow_hidden()
                                .text_ellipsis()
                                .child(
                                    value
                                        .as_deref()
                                        .map_or_else(String::new, |value| short_text(value, 64)),
                                ),
                        )
                    })),
            );
        }
        col().flex_1().min_h_0().min_w_0().child(controls).child(
            div()
                .flex_1()
                .min_h_0()
                .min_w_0()
                .id("office-grid-scroll")
                .overflow_scroll()
                .child(table),
        )
    }

    fn grid_navigation(
        &self,
        id: &'static str,
        label: &'static str,
        symbol: &'static str,
        enabled: bool,
        origin: (u32, u32),
        cx: &Context<Self>,
    ) -> Button {
        action_button(
            id,
            label,
            cx.listener(move |view, _, window, cx| view.load_grid(view.index, origin, window, cx)),
        )
        .tool_icon(symbol, label)
        .size(px(28.))
        .enabled(enabled && !self.busy && self.tab_count() > 0)
    }

    fn slides(
        &self,
        deck: &skaf_slides_engine::Presentation,
        layout: Option<&skaf_slides_engine::SlideLayout>,
        viewport: Size<Pixels>,
        colors: Colors,
        cx: &Context<Self>,
    ) -> Div {
        let Some(slide) = deck.slides().get(self.index) else {
            return col().flex_1().p_4().child("There are no slides to edit.");
        };
        let hidden_key = Target::Hidden(self.index);
        let hidden = match self.slide_change(hidden_key) {
            Some(DraftValue::Boolean(value)) => *value,
            _ => slide.hidden,
        };
        let label = if hidden { "Show Slide" } else { "Hide Slide" };
        let start = self.paragraph_page.saturating_mul(PARAGRAPHS);
        let changes = self
            .opened
            .as_ref()
            .and_then(|opened| opened.edits.changes());
        let paragraphs = slide
            .paragraphs
            .iter()
            .enumerate()
            .map(|(index, text)| {
                let target = Target::Paragraph(self.index, index);
                let text = match self.slide_change(target) {
                    Some(DraftValue::Text(text)) => text.as_str(),
                    _ => text,
                };
                (target, text)
            })
            .chain(
                changes
                    .into_iter()
                    .flat_map(|changes| changes.text_boxes(self.index))
                    .map(|(index, text)| (Target::TextBox(self.index, index), text)),
            )
            .collect::<Vec<_>>();
        let total = paragraphs.len();
        let start = start.min(total.saturating_sub(1) / PARAGRAPHS * PARAGRAPHS);
        let header = row()
            .gap_1()
            .px_2()
            .flex_wrap()
            .border_b_1()
            .border_color(colors.line)
            .flex_none()
            .child(
                action_button(
                    "office-hide-slide",
                    label,
                    cx.listener(move |view, _, window, cx| {
                        if view.allow_navigation(cx) {
                            view.stage(hidden_key, DraftValue::Boolean(!hidden), window, cx);
                        }
                    }),
                )
                .labeled("", label)
                .outline()
                .enabled(!self.busy),
            )
            .child(spacer())
            .when(total > PARAGRAPHS, |header| {
                header
                    .child(self.paragraph_page_button(false, self.paragraph_page > 0, cx))
                    .child(div().text_xs().text_color(colors.muted).child(format!(
                        "{}–{} of {total}",
                        start + 1,
                        (start + PARAGRAPHS).min(total)
                    )))
                    .child(self.paragraph_page_button(true, start + PARAGRAPHS < total, cx))
            });
        let list = col()
            .flex_1()
            .min_h_0()
            .id("office-slide-scroll")
            .overflow_y_scroll()
            .p_2()
            .gap_1()
            .when(total == 0, |list| {
                list.child(
                    div()
                        .text_color(colors.muted)
                        .child("This slide has no editable text."),
                )
            })
            .children(
                paragraphs
                    .into_iter()
                    .enumerate()
                    .skip(start)
                    .take(PARAGRAPHS)
                    .map(|(index, (target, text))| {
                        let text = if text.is_empty() {
                            "(Empty paragraph)"
                        } else {
                            text
                        };
                        let label = short_text(text, 160);
                        action_button(
                            ("office-paragraph", index),
                            label.clone(),
                            cx.listener(move |view, _, window, cx| view.select(target, window, cx)),
                        )
                        .outline()
                        .selected(self.selection == Some(target))
                        .enabled(!self.busy)
                        .justify_start()
                        .min_h(px(42.))
                        .px_3()
                        .child(
                            div()
                                .w_full()
                                .overflow_hidden()
                                .whitespace_nowrap()
                                .text_ellipsis()
                                .child(label),
                        )
                    }),
            );
        col()
            .flex_1()
            .min_h_0()
            .min_w_0()
            .bg(colors.canvas)
            .child(header.bg(colors.bg))
            .when_some(layout, |view, layout| {
                let weak = cx.weak_entity();
                view.child(
                    slide_canvas::canvas(
                        layout,
                        self.selected_shape,
                        f32::from(viewport.width) - 48.,
                        (f32::from(viewport.height) * 0.37).clamp(120., 320.),
                        colors,
                        move |id, window, cx| {
                            let _ = weak.update(cx, |view, cx| {
                                if view.allow_navigation(cx) {
                                    view.clear_selection(window, cx);
                                    view.selected_shape = Some(id);
                                    cx.notify();
                                }
                            });
                        },
                    )
                    .pt_2(),
                )
            })
            .child(list)
    }

    fn paragraph_page_button(&self, forward: bool, enabled: bool, cx: &Context<Self>) -> Button {
        let (id, label, symbol) = if forward {
            ("office-more-paragraphs", "More Text", "chevron-right")
        } else {
            (
                "office-previous-paragraphs",
                "Previous Text",
                "chevron-left",
            )
        };
        action_button(
            id,
            label,
            cx.listener(move |view, _, _, cx| {
                if view.allow_navigation(cx) {
                    view.paragraph_page = if forward {
                        view.paragraph_page + 1
                    } else {
                        view.paragraph_page.saturating_sub(1)
                    };
                    cx.notify();
                }
            }),
        )
        .tool_icon(symbol, label)
        .size(px(24.))
        .enabled(enabled && !self.busy)
    }

    fn edit_bar(&self, colors: Colors, cx: &Context<Self>) -> Div {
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
                                            view.cell_kind = kind;
                                            cx.notify();
                                        }),
                                    )
                                    .labeled("", label)
                                    .selected(self.cell_kind == kind)
                                    .enabled(!self.busy)
                                }),
                        )
                    }),
            )
            .child(
                Textarea::new(&self.input)
                    .aria_label(label)
                    .h(px(82.))
                    .disabled(self.busy),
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
                        .enabled(!self.busy && self.draft_changed(cx)),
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
                        .enabled(!self.busy && self.draft_changed(cx)),
                    ),
            )
    }
}

fn short_text(value: &str, limit: usize) -> String {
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
