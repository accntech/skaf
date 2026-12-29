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

pub(crate) const PARAGRAPHS: usize = 24;

impl Render for OfficeView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = palette(cx);
        let source = self.source.title();
        let unsaved = self.history.dirty() || self.draft_changed(cx);
        let viewport = window.viewport_size();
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
            .child(
                row()
                    .px_4()
                    .py_2()
                    .gap_3()
                    .flex_none()
                    .border_b_1()
                    .border_color(colors.line)
                    .child(
                        div()
                            .min_w_0()
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(source),
                    )
                    .child(spacer())
                    .child(self.history_button(false, cx))
                    .child(self.history_button(true, cx))
                    .when(unsaved, |row| {
                        row.child(
                            div()
                                .text_xs()
                                .text_color(colors.muted)
                                .child("Unsaved changes"),
                        )
                    })
                    .child(
                        action_button(
                            "save-office-copy",
                            "Save a Copy",
                            cx.listener(|view, _, window, cx| view.save(window, cx)),
                        )
                        .labeled("", "Save a Copy")
                        .primary()
                        .enabled(!self.busy && self.opened.is_some()),
                    ),
            )
            .when_some(self.opened.as_ref(), |this, opened| {
                this.child(self.tab_bar(&opened.contents, colors, cx))
                    .child(match &opened.contents {
                        Contents::Workbook { grid, .. } => self.workbook(grid, colors, cx),
                        Contents::Slides { layout } => {
                            opened.edits.presentation().map_or_else(div, |deck| {
                                self.slides(deck, layout.as_ref(), viewport, colors, cx)
                            })
                        }
                    })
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
        .outline()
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
            .border_t_1()
            .border_color(colors.line)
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
        row()
            .flex_none()
            .flex_wrap()
            .gap_1()
            .px_4()
            .py_1()
            .child(
                div()
                    .text_color(colors.muted)
                    .text_xs()
                    .child(short_text(&shape.name, 48)),
            )
            .children(actions.into_iter().map(|(id, label, change)| {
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
            }))
    }

    fn tab_bar(&self, contents: &Contents, colors: Colors, cx: &Context<Self>) -> Div {
        let total = self.tab_count();
        let caption = match contents {
            Contents::Workbook { names, .. } => names
                .get(self.index)
                .cloned()
                .unwrap_or_else(|| "No worksheets".to_owned()),
            Contents::Slides { .. } => self
                .opened
                .as_ref()
                .and_then(|opened| opened.edits.presentation())
                .and_then(|deck| deck.slides().get(self.index))
                .map_or_else(
                    || "No slides".to_owned(),
                    |slide| {
                        let name = slide
                            .title
                            .as_deref()
                            .or(slide.name.as_deref())
                            .unwrap_or("Untitled slide");
                        format!("{} · {}", self.index + 1, short_text(name, 67))
                    },
                ),
        };
        row()
            .px_4()
            .py_2()
            .gap_2()
            .flex_none()
            .border_b_1()
            .border_color(colors.line)
            .child(
                action_button(
                    "office-prev-tab",
                    "Previous page",
                    cx.listener(|view, _, window, cx| {
                        view.select_tab(view.index.saturating_sub(1), window, cx);
                    }),
                )
                .labeled("", "Previous")
                .outline()
                .enabled(!self.busy && self.index > 0),
            )
            .child(
                action_button(
                    "office-next-tab",
                    "Next page",
                    cx.listener(|view, _, window, cx| {
                        view.select_tab(view.index + 1, window, cx);
                    }),
                )
                .labeled("", "Next")
                .outline()
                .enabled(!self.busy && self.index + 1 < total),
            )
            .child(
                div()
                    .font_weight(FontWeight::SEMIBOLD)
                    .min_w_0()
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_ellipsis()
                    .child(caption),
            )
            .when(total > 0, |bar| {
                bar.child(
                    div()
                        .ml_2()
                        .flex_none()
                        .text_xs()
                        .text_color(colors.muted)
                        .child(format!("{} of {total}", self.index + 1)),
                )
            })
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
            .px_4()
            .py_2()
            .gap_2()
            .flex_wrap()
            .flex_none()
            .border_b_1()
            .border_color(colors.line)
            .child(
                div()
                    .w(px(138.))
                    .child(ui::field(&self.go_to, false, |input| {
                        input.aria_label("Cell reference").disabled(!editable)
                    })),
            )
            .child(
                action_button(
                    "office-go",
                    "Go to cell",
                    cx.listener(|view, _, window, cx| view.go_to(window, cx)),
                )
                .labeled("", "Go to Cell")
                .outline()
                .enabled(editable),
            )
            .child(self.grid_navigation(
                "office-rows-up",
                "Rows Up",
                first_row > 0,
                (first_row.saturating_sub(ROWS), first_column),
                cx,
            ))
            .child(self.grid_navigation(
                "office-rows-down",
                "Rows Down",
                first_row + ROWS < GRID_ROWS,
                (first_row + ROWS, first_column),
                cx,
            ))
            .child(self.grid_navigation(
                "office-cols-left",
                "Columns Left",
                first_column > 0,
                (first_row, first_column.saturating_sub(COLUMNS)),
                cx,
            ))
            .child(self.grid_navigation(
                "office-cols-right",
                "Columns Right",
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
        col()
            .flex_1()
            .min_h_0()
            .min_w_0()
            .child(controls)
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .min_w_0()
                    .id("office-grid-scroll")
                    .overflow_scroll()
                    .child(table),
            )
            .child(self.edit_bar(colors, cx))
    }

    fn grid_navigation(
        &self,
        id: &'static str,
        label: &'static str,
        enabled: bool,
        origin: (u32, u32),
        cx: &Context<Self>,
    ) -> Button {
        action_button(
            id,
            label,
            cx.listener(move |view, _, window, cx| view.load_grid(view.index, origin, window, cx)),
        )
        .labeled("", label)
        .outline()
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
            .gap_2()
            .px_4()
            .py_2()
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
            .when(layout.is_some(), |row| {
                row.child(
                    action_button(
                        "office-add-text-box",
                        "Insert text box",
                        cx.listener(|view, _, window, cx| view.add_text_box(window, cx)),
                    )
                    .labeled("", "Insert Text Box")
                    .outline()
                    .enabled(!self.busy),
                )
            })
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
            .p_4()
            .gap_2()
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
            .child(header)
            .when_some(layout, |view, layout| {
                let weak = cx.weak_entity();
                view.child(
                    slide_canvas::canvas(
                        layout,
                        self.selected_shape,
                        f32::from(viewport.width) - 48.,
                        (f32::from(viewport.height) * 0.37).clamp(120., 320.),
                        colors,
                        move |id, _, cx| {
                            let _ = weak.update(cx, |view, cx| {
                                if view.allow_navigation(cx) {
                                    view.selected_shape = Some(id);
                                    cx.notify();
                                }
                            });
                        },
                    )
                    .pt_2(),
                )
                .when_some(
                    self.selected_shape.and_then(|id| {
                        layout
                            .shapes
                            .iter()
                            .find(|shape| shape.id == id && shape.editable)
                    }),
                    |view, shape| view.child(self.geometry_controls(shape, colors, cx)),
                )
            })
            .child(list)
            .child(self.edit_bar(colors, cx))
    }

    fn paragraph_page_button(&self, forward: bool, enabled: bool, cx: &Context<Self>) -> Button {
        let (id, label) = if forward {
            ("office-more-paragraphs", "More Text")
        } else {
            ("office-previous-paragraphs", "Previous Text")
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
        .labeled("", label)
        .outline()
        .enabled(enabled && !self.busy)
    }

    fn edit_bar(&self, colors: Colors, cx: &Context<Self>) -> Div {
        let Some(target) = self.selection else {
            return div()
                .flex_none()
                .px_4()
                .py_2()
                .border_t_1()
                .border_color(colors.line)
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
            .border_t_1()
            .border_color(colors.line)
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
                row()
                    .gap_2()
                    .child(
                        div().min_w_0().flex_1().child(
                            Textarea::new(&self.input)
                                .aria_label(label)
                                .h(px(56.))
                                .disabled(self.busy),
                        ),
                    )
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
