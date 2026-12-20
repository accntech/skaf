//! Layout and data controls for the active table.
use super::*;
use gpui_component::menu::PopupMenuItem;
use skaf_docs::doc::props::{Align, TextDirection, VAlign, VMerge};

#[derive(Clone, Copy)]
struct Measure {
    label: &'static str,
    command: &'static str,
    key: &'static str,
    bounds: (f32, f32),
}

const MEASURES: [Measure; 10] = [
    Measure {
        label: "Row height",
        command: "table.rowHeight",
        key: "height",
        bounds: (1., 1584.),
    },
    Measure {
        label: "Column width",
        command: "table.columnWidth",
        key: "width",
        bounds: (6., 1584.),
    },
    Measure {
        label: "Table width",
        command: "table.properties",
        key: "width",
        bounds: (6., 1584.),
    },
    Measure {
        label: "Table indent",
        command: "table.properties",
        key: "indent",
        bounds: (-1584., 1584.),
    },
    Measure {
        label: "Top margin",
        command: "table.cellMargins",
        key: "top",
        bounds: (0., 144.),
    },
    Measure {
        label: "Left margin",
        command: "table.cellMargins",
        key: "left",
        bounds: (0., 144.),
    },
    Measure {
        label: "Bottom margin",
        command: "table.cellMargins",
        key: "bottom",
        bounds: (0., 144.),
    },
    Measure {
        label: "Right margin",
        command: "table.cellMargins",
        key: "right",
        bounds: (0., 144.),
    },
    Measure {
        label: "Left margin",
        command: "table.cellMargin",
        key: "left",
        bounds: (0., 144.),
    },
    Measure {
        label: "Right margin",
        command: "table.cellMargin",
        key: "right",
        bounds: (0., 144.),
    },
];

pub(in crate::word) struct Fields {
    measures: [Entity<InputState>; MEASURES.len()],
    formula: Entity<InputState>,
    split: [Entity<InputState>; 2],
    values: [String; MEASURES.len()],
    target: (u64, skaf_docs::Selection),
}

impl Fields {
    fn new(target: (u64, skaf_docs::Selection), w: &mut Window, cx: &mut Context<Editor>) -> Self {
        let measures = std::array::from_fn(|index| {
            let measure = MEASURES[index];
            let fallback = if matches!(measure.label, "Row height" | "Table width") {
                "Auto"
            } else {
                "—"
            };
            let field = cx.new(|cx| InputState::new(w, cx).placeholder(fallback));
            cx.subscribe_in(
                &field,
                w,
                move |editor, field, event: &InputEvent, w, cx| {
                    let enter = matches!(event, InputEvent::PressEnter { .. });
                    if (enter || matches!(event, InputEvent::Blur))
                        && let Some(tab) = editor.word()
                        && let Some(fields) = &tab.table_fields
                        && fields.measures[index] == *field
                        && fields.target == (tab.session.rev(), tab.session.sel.clone())
                        && tab.command_enabled(measure.command)
                    {
                        let value = field.read(cx).value();
                        if value.trim() != fields.values[index]
                            && let Some((command, params)) =
                                measure.params(value.as_str(), &tab.session)
                        {
                            editor.apply_word(command, params, enter, w, cx);
                        }
                    }
                    cx.notify();
                },
            )
            .detach();
            field
        });
        let formula = cx.new(|cx| InputState::new(w, cx).default_value("=SUM(ABOVE)"));
        cx.subscribe_in(&formula, w, |editor, field, event: &InputEvent, w, cx| {
            if matches!(event, InputEvent::PressEnter { .. }) {
                editor.apply_table_formula(field, w, cx);
            }
        })
        .detach();
        let split = ["2", "1"].map(|value| {
            let field = cx.new(|cx| {
                InputState::new(w, cx)
                    .default_value(value)
                    .validate(|text, _| ui::digits_only(text))
            });
            cx.subscribe_in(&field, w, |editor, field, event: &InputEvent, w, cx| {
                if matches!(event, InputEvent::PressEnter { .. })
                    && editor
                        .word()
                        .and_then(|tab| tab.table_fields.as_ref())
                        .is_some_and(|fields| fields.split.contains(field))
                {
                    editor.split_table_cells(w, cx);
                }
                cx.notify();
            })
            .detach();
            field
        });
        Self {
            measures,
            formula,
            split,
            values: Default::default(),
            target,
        }
    }

    fn split_size(&self, cx: &App) -> Option<[u32; 2]> {
        let [columns, rows] = self.split.each_ref().map(|field| {
            field
                .read(cx)
                .value()
                .parse::<u32>()
                .ok()
                .filter(|n| (1..=63).contains(n))
        });
        Some([columns?, rows?])
    }
}

impl Measure {
    fn params(self, text: &str, session: &WordSession) -> Option<(&'static str, Value)> {
        if text.trim().is_empty() && matches!(self.label, "Row height" | "Table width") {
            let key = if self.label == "Row height" {
                "rowHeight"
            } else {
                "width"
            };
            return Some(("table.properties", json!({(key):null})));
        }
        let input = text.trim();
        let (number, factor) = [
            ("pt", 1.),
            ("cm", 72. / 2.54),
            ("mm", 72. / 25.4),
            ("in", 72.),
            ("\"", 72.),
        ]
        .into_iter()
        .find_map(|(suffix, factor)| input.strip_suffix(suffix).map(|n| (n, factor)))
        .unwrap_or((input, session.units().pt_per_unit()));
        let pt = number.trim().replace(',', ".").parse::<f32>().ok()? * factor;
        (self.bounds.0..=self.bounds.1)
            .contains(&pt)
            .then(|| (self.command, json!({(self.key):pt})))
    }
}

impl Editor {
    pub(in crate::word) fn sync_table_layout_fields(
        &mut self,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(tab) = self.word_mut() else { return };
        if tab.panel != TableFormat || !tab.inspector || !tab.table.layout {
            tab.table_fields = None;
            return;
        }
        let session = &tab.session;
        let focus = &session.sel.focus;
        let Some((path, r, c)) = focus.path.cell() else {
            return;
        };
        let Some(table) = session.doc.table(focus.story, &path) else {
            return;
        };
        let margins = table
            .props
            .cell_margins
            .or_else(|| {
                session
                    .doc
                    .styles
                    .table_style(table.props.style.as_deref()?)?
                    .parts
                    .cell_margins
            })
            .unwrap_or([0., 5.4, 0., 5.4]);
        let cell = skaf_docs::layout::cell_margins(&session.doc, table, r, c);
        let values = [
            table.rows.get(r).and_then(|row| row.props.height),
            table.grid.get(table.grid_col(r, c)).copied(),
            table.props.width,
            table.props.indent.or(Some(0.)),
            Some(margins[0]),
            Some(margins[1]),
            Some(margins[2]),
            Some(margins[3]),
            Some(cell[1]),
            Some(cell[3]),
        ];
        let target = (session.rev(), session.sel.clone());
        let fields = tab
            .table_fields
            .get_or_insert_with(|| Fields::new(target.clone(), w, cx));
        let changed = fields.target != target;
        fields.target = target;
        // Compare the displayed values so simply blurring a rounded measurement
        // never changes the document's underlying precision.
        fields.values =
            values.map(|v| v.map_or_else(String::new, |pt| session.units().number(pt, '.')));
        for (input, next) in fields.measures.iter().zip(&fields.values) {
            if (changed || !input.read(cx).has_selection_focus(w, cx))
                && input.read(cx).value().as_str() != next
            {
                input.update(cx, |state, cx| state.set_value(next.clone(), w, cx));
            }
        }
    }

    fn split_table_cells(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if let Some(tab) = self.word()
            && let Some(fields) = &tab.table_fields
            && fields.target == (tab.session.rev(), tab.session.sel.clone())
            && tab.command_enabled("table.split")
            && let Some([columns, rows]) = fields.split_size(cx)
        {
            self.run_word(
                "table.split",
                json!({"columns":columns, "rows":rows}),
                w,
                cx,
            );
        }
    }

    fn apply_table_formula(
        &mut self,
        field: &Entity<InputState>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(tab) = self.word()
            && let Some(fields) = &tab.table_fields
            && fields.formula == *field
            && fields.target == (tab.session.rev(), tab.session.sel.clone())
            && tab.command_enabled("table.formula")
        {
            let formula = field.read(cx).value();
            if !formula.trim().is_empty() {
                self.run_word("table.formula", json!({"formula":formula.as_str()}), w, cx);
            }
        }
    }

    pub(in crate::word) fn table_layout_controls(
        &self,
        tab: &WordTab,
        c: Colors,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let session = &tab.session;
        let focus = &session.sel.focus;
        let Some((path, r, index)) = focus.path.cell() else {
            return div();
        };
        let Some(table) = session.doc.table(focus.story, &path) else {
            return div();
        };
        let Some(cell) = table.rows.get(r).and_then(|row| row.cells.get(index)) else {
            return div();
        };
        let Some(fields) = &tab.table_fields else {
            return div();
        };
        let button =
            |id: &'static str, label: &'static str, command: &'static str, params: Value| {
                action_button(
                    (ElementId::from("word-table-layout"), id),
                    label,
                    cx.listener(move |editor, _, w, cx| {
                        cx.stop_propagation();
                        if editor.word_command_enabled(command) {
                            editor.run_word(command, params.clone(), w, cx);
                        }
                    }),
                )
                .debug_selector(move || format!("word-table-{id}"))
                .enabled(tab.command_enabled(command))
                .reveal_on_focus(&tab.inspector_scroll)
                .outline()
                .h(px(32.))
                .px(px(8.))
                .text_size(px(12.))
            };
        let tool = |label, command| button(command, label, command, json!({})).child(label);
        let insert = |label, symbol, command| {
            button(command, label, command, json!({}))
                .flex_1()
                .gap(px(3.))
                .child(icon(symbol, 14.))
                .child(label)
        };
        let menu = |id, label, entries: &[(&'static str, &'static str)]| {
            let weak = cx.weak_entity();
            let tab_id = self.words.active;
            let choices: Vec<_> = entries
                .iter()
                .copied()
                .filter(|(_, cmd)| tab.command_enabled(cmd))
                .collect();
            Button::new(id, label)
                .outline()
                .enabled(!choices.is_empty())
                .h(px(32.))
                .px(px(8.))
                .gap(px(5.))
                .child(label)
                .child(icon("chevron-down", 13.))
                .dropdown_menu(move |menu, _, _| {
                    let mut menu = menu.accessibility_label(label);
                    for &(name, command) in &choices {
                        let weak = weak.clone();
                        menu = menu.item(PopupMenuItem::new(name).on_click(move |_, w, cx| {
                            _ = weak.update(cx, |editor, cx| {
                                if editor.words.active == tab_id
                                    && editor.word_command_enabled(command)
                                {
                                    editor.run_word(command, json!({}), w, cx);
                                }
                            });
                        }));
                    }
                    menu
                })
        };
        let unit = match session.units().suffix().trim() {
            "\"" => "in",
            suffix => suffix,
        };
        let measure = |index: usize| {
            let setting = MEASURES[index];
            let state = &fields.measures[index];
            let invalid = state.read(cx).has_selection_focus(w, cx)
                && setting
                    .params(state.read(cx).value().as_str(), session)
                    .is_none();
            col()
                .flex_1()
                .min_w_0()
                .child(
                    div()
                        .px(px(6.))
                        .text_size(px(12.))
                        .text_color(c.muted)
                        .child(setting.label),
                )
                .debug_selector(move || format!("word-table-measure-{index}"))
                .child(field(state, invalid, |input| {
                    input_height(input, px(32.))
                        .aria_label(setting.label)
                        .disabled(!tab.command_enabled(setting.command))
                        .suffix(div().text_size(px(11.)).text_color(c.muted).child(unit))
                }))
        };
        let group = || row().gap(px(4.));
        let command_row = || group().flex_wrap();
        let cell_range =
            if let Some(range) = session.cell_range().filter(|range| range.table == path) {
                range.cells(table).len() > 1
            } else {
                session
                    .sel
                    .anchor
                    .path
                    .cell()
                    .is_some_and(|(anchor, row, col)| {
                        focus.story == session.sel.anchor.story
                            && anchor == path
                            && (row, col) != (r, index)
                    })
            };
        let align = skaf_docs::selection_para(session).align;
        let valign = cell
            .props
            .valign
            .or_else(|| {
                let style = session
                    .doc
                    .styles
                    .table_style(table.props.style.as_deref()?)?;
                let parts = skaf_docs::doc::styles::PartSet::of_cell(
                    &table.props.look,
                    (
                        style.parts.band_size.unwrap_or(0),
                        style.parts.col_band_size.unwrap_or(0),
                    ),
                    (r, table.rows.len()),
                    (table.grid_col(r, index), cell.span(), table.cols()),
                );
                parts
                    .iter()
                    .filter_map(|part| style.part(part).v_align)
                    .last()
            })
            .unwrap_or_default();
        let alignment = [
            [
                ("Top", "Top left", "topLeft"),
                ("TopCenter", "Top center", "topCenter"),
                ("TopRight", "Top right", "topRight"),
            ],
            [
                ("Middle", "Middle left", "centerLeft"),
                ("MiddleCenter", "Middle center", "center"),
                ("MiddleRight", "Middle right", "centerRight"),
            ],
            [
                ("Bottom", "Bottom left", "bottomLeft"),
                ("BottomCenter", "Bottom center", "bottomCenter"),
                ("BottomRight", "Bottom right", "bottomRight"),
            ],
        ];
        let horizontal = [Align::Left, Align::Center, Align::Right];
        let vertical = [VAlign::Top, VAlign::Center, VAlign::Bottom];
        let matrix =
            col()
                .gap(px(3.))
                .children(alignment.into_iter().enumerate().map(|(y, options)| {
                    group().children(options.into_iter().enumerate().map(
                        |(x, (id, label, value))| {
                            let sample = col()
                                .w(px(18.))
                                .h(px(18.))
                                .gap(px(2.))
                                .when(y == 1, |s| s.justify_center())
                                .when(y == 2, |s| s.justify_end())
                                .when(x == 1, |s| s.items_center())
                                .when(x == 2, |s| s.items_end())
                                .children(
                                    [11., 7., 11.]
                                        .map(|width| div().w(px(width)).h(px(1.)).bg(c.fg)),
                                );
                            button(id, label, "table.cellAlign", json!({"value":value}))
                                .tip(label)
                                .flex_1()
                                .justify_center()
                                .selected(align == horizontal[x] && valign == vertical[y])
                                .child(sample)
                        },
                    ))
                }));
        let choice = |id, label, command, key: &str, options: &[(&str, &str)], selected: &str| {
            self.word_choice(
                id,
                label,
                label.to_owned(),
                command,
                options
                    .iter()
                    .map(|(title, value)| {
                        (title.to_string(), json!({(key):value}), *value == selected)
                    })
                    .collect(),
                cx,
            )
        };
        let sort = self.word_choice(
            "word-table-sort",
            "Sort",
            format!("Sort column {}", index + 1),
            "table.sort",
            [("Ascending", false), ("Descending", true)]
                .into_iter()
                .map(|(label, descending)| {
                    (
                        label.into(),
                        json!({"column":index,"descending":descending}),
                        false,
                    )
                })
                .collect(),
            cx,
        );
        let can_sort = table.rows.len() > 1
            && table
                .rows
                .iter()
                .flat_map(|row| &row.cells)
                .all(|cell| cell.props.vmerge == VMerge::None);
        let formula = fields.formula.clone();
        let insert_formula = action_button(
            "word-table-formula-insert",
            "Insert formula",
            cx.listener(move |editor, _, w, cx| editor.apply_table_formula(&formula, w, cx)),
        )
        .enabled(tab.command_enabled("table.formula"))
        .outline()
        .h(px(32.))
        .px(px(8.))
        .child("Insert");
        col()
            .debug_selector(|| "word-table-layout".into())
            .child(
                section("Position & size", c)
                    .child(
                        group()
                            .child(menu(
                                "word-table-select",
                                "Select",
                                &[
                                    ("Cell", "table.selectCell"),
                                    ("Row", "table.selectRow"),
                                    ("Column", "table.selectColumn"),
                                    ("Table", "table.selectTable"),
                                ],
                            ))
                            .child(choice(
                                "word-table-position",
                                "Position",
                                "table.properties",
                                "align",
                                &[("Left", "left"), ("Center", "center"), ("Right", "right")],
                                match table.props.align {
                                    Some(Align::Center) => "center",
                                    Some(Align::Right) => "right",
                                    _ => "left",
                                },
                            )),
                    )
                    .child(group().child(measure(2)).child(measure(3)))
                    .child(
                        command_row()
                            .when(
                                path.0.len() == 1 && focus.story == skaf_docs::doc::StoryRef::Body,
                                |bar| {
                                    bar.child(choice(
                                        "word-table-wrap",
                                        "Text wrap",
                                        "table.properties",
                                        "wrapping",
                                        &[("Inline", "none"), ("Around table", "around")],
                                        if table.props.float.is_some() {
                                            "around"
                                        } else {
                                            "none"
                                        },
                                    ))
                                },
                            )
                            .child(
                                button("rtl", "Right-to-left table", "table.rtl", json!({}))
                                    .selected(table.props.bidi_visual)
                                    .child("Right to left"),
                            ),
                    ),
            )
            .child(
                section("Rows & columns", c)
                    .child(
                        group()
                            .child(insert("Row above", "arrow-up", "table.insertRowAbove"))
                            .child(insert("Row below", "arrow-down", "table.insertRowBelow")),
                    )
                    .child(
                        group()
                            .child(insert(
                                "Column left",
                                "arrow-left",
                                "table.insertColumnLeft",
                            ))
                            .child(insert(
                                "Column right",
                                "arrow-right",
                                "table.insertColumnRight",
                            )),
                    )
                    .child(menu(
                        "word-table-delete",
                        "Delete",
                        &[
                            ("Cell", "table.deleteCells"),
                            ("Row", "table.deleteRow"),
                            ("Column", "table.deleteColumn"),
                            ("Table", "table.deleteTable"),
                        ],
                    )),
            )
            .child(
                section("Merge & split", c)
                    .child(
                        command_row()
                            .child(
                                tool("Merge cells", "table.merge")
                                    .enabled(tab.command_enabled("table.merge") && cell_range),
                            )
                            .child(
                                tool("Split table", "table.splitTable")
                                    .enabled(tab.command_enabled("table.splitTable") && r > 0),
                            ),
                    )
                    .child(
                        group()
                            .items_end()
                            .children(fields.split.iter().zip(["Columns", "Rows"]).map(
                                |(state, label)| {
                                    col()
                                        .flex_1()
                                        .min_w_0()
                                        .child(
                                            div()
                                                .px(px(6.))
                                                .text_size(px(12.))
                                                .text_color(c.muted)
                                                .child(label),
                                        )
                                        .child(field(state, false, |input| {
                                            input_height(ui::numeric_input(input), px(32.))
                                                .aria_label(label)
                                                .disabled(!tab.command_enabled("table.split"))
                                        }))
                                },
                            ))
                            .child(
                                action_button(
                                    "word-table-split-cells",
                                    "Split cells",
                                    cx.listener(|editor, _, w, cx| editor.split_table_cells(w, cx)),
                                )
                                .enabled(
                                    tab.command_enabled("table.split")
                                        && fields.split_size(cx).is_some(),
                                )
                                .outline()
                                .h(px(32.))
                                .px(px(8.))
                                .mb(px(6.))
                                .child("Split cells"),
                            ),
                    ),
            )
            .child(
                section("Cell size", c)
                    .child(group().child(measure(0)).child(measure(1)))
                    .child(choice(
                        "word-table-autofit",
                        "AutoFit",
                        "table.autofit",
                        "mode",
                        &[
                            ("Fit to contents", "contents"),
                            ("Fit to page", "window"),
                            ("Fixed widths", "fixed"),
                        ],
                        "",
                    ))
                    .child(
                        command_row()
                            .child(tool("Distribute rows", "table.distributeRows"))
                            .child(tool("Distribute columns", "table.distributeColumns")),
                    ),
            )
            .child(section("Cell alignment", c).child(matrix).child(choice(
                "word-table-direction",
                "Text direction",
                "table.textDirection",
                "value",
                &[("Horizontal", "horizontal"), ("Down", "down"), ("Up", "up")],
                match cell.props.text_direction {
                    TextDirection::Horizontal => "horizontal",
                    TextDirection::Down => "down",
                    TextDirection::Up => "up",
                },
            )))
            .child(
                section("Active cell margins", c)
                    .child(group().child(measure(8)).child(measure(9))),
            )
            .child(
                section("Default cell margins", c)
                    .child(group().child(measure(4)).child(measure(5)))
                    .child(group().child(measure(6)).child(measure(7))),
            )
            .child(
                section("Data", c)
                    .child(
                        command_row().when(can_sort, |bar| bar.child(sort)).child(
                            button(
                                "table.repeatHeader",
                                "Repeat header rows",
                                "table.properties",
                                json!({"headerRow": !table.rows[r].props.header}),
                            )
                            .selected(table.rows[r].props.header)
                            .child("Repeat header rows"),
                        ),
                    )
                    .child(choice(
                        "word-table-convert",
                        "Convert to text",
                        "table.toText",
                        "separator",
                        &[
                            ("Tabs", "tab"),
                            ("Commas", "comma"),
                            ("Paragraphs", "paragraph"),
                        ],
                        "",
                    ))
                    .child(
                        div()
                            .pl(px(6.))
                            .text_size(px(12.))
                            .text_color(c.muted)
                            .child("Formula"),
                    )
                    .child(
                        group()
                            .items_center()
                            .child(div().flex_1().min_w_0().child(field(
                                &fields.formula,
                                false,
                                |input| {
                                    input_height(input, px(32.))
                                        .aria_label("Formula")
                                        .disabled(!tab.command_enabled("table.formula"))
                                },
                            )))
                            .child(insert_formula),
                    ),
            )
    }
}
