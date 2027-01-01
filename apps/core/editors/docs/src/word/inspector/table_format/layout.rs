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
    splitting: bool,
    measures: [Entity<InputState>; MEASURES.len()],
    formula: Entity<InputState>,
    split: [Entity<InputState>; 2],
    values: [String; MEASURES.len()],
    target: (u64, skaf_docs::Selection),
}

impl Fields {
    fn new<Editor: crate::Host>(
        target: (u64, skaf_docs::Selection),
        w: &mut Window,
        cx: &mut Context<Editor>,
    ) -> Self {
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
                        && let Some(fields) = &tab.fields.table_fields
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
                    .validate(|text, _| crate::ui::digits_only(text))
            });
            cx.subscribe_in(&field, w, |editor, field, event: &InputEvent, w, cx| {
                if matches!(event, InputEvent::PressEnter { .. })
                    && editor
                        .word()
                        .and_then(|tab| tab.fields.table_fields.as_ref())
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
            splitting: false,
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

pub(in crate::word) trait WordInspectorTableFormatLayoutExt: crate::Host {
    fn begin_table_cell_split(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if !self.word_command_enabled("table.split") {
            return;
        }
        if let Some(tab) = self.word_mut() {
            tab.show_table_panel(crate::ui::compact_workspace(f32::from(
                w.viewport_size().width,
            )));
            tab.table.layout = true;
        }
        self.sync_table_layout_fields(w, cx);
        if let Some(fields) = self
            .word_mut()
            .and_then(|tab| tab.fields.table_fields.as_mut())
        {
            fields.splitting = true;
            cx.notify();
        }
    }

    fn sync_table_layout_fields(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let Some(tab) = self.word_mut() else { return };
        if tab.panel != TableFormat || !tab.inspector || !tab.table.layout {
            tab.fields.table_fields = None;
            return;
        }
        let session = &tab.session;
        let focus = &session.sel.drag.end;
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
            .fields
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

    fn table_layout_controls(
        &self,
        tab: &WordTab,
        c: Colors,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let session = &tab.session;
        let focus = &session.sel.drag.end;
        let Some((path, r, index)) = focus.path.cell() else {
            return div();
        };
        let Some(table) = session.doc.table(focus.story, &path) else {
            return div();
        };
        let Some(cell) = table.rows.get(r).and_then(|row| row.cells.get(index)) else {
            return div();
        };
        let Some(fields) = &tab.fields.table_fields else {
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
                .h(px(32.))
                .px(px(8.))
                .text_size(px(12.))
            };
        let caption =
            |label: &'static str| div().text_size(px(12.)).text_color(c.muted).child(label);
        let section = |kind, body| super::section(tab, kind, None, body, c, cx);
        let menu = |id: &'static str,
                    label: &'static str,
                    symbol: &'static str,
                    entries: Vec<(&'static str, &'static str, Value)>| {
            let weak = cx.weak_entity();
            let tab_id = self.active_word();
            let choices: Vec<_> = entries
                .into_iter()
                .filter(|(_, cmd, _)| {
                    tab.command_enabled(cmd) && (*cmd != "table.splitTable" || r > 0)
                })
                .collect();
            Button::new(id, label)
                .debug_selector(move || id.into())
                .reveal_on_focus(&tab.inspector_scroll)
                .enabled(!choices.is_empty())
                .gap(px(4.))
                .text_size(px(12.))
                .outline()
                .w_full()
                .h(px(32.))
                .px(px(7.))
                .child(icon(symbol, 16.))
                .child(label)
                .child(::ui::spacer())
                .child(icon("chevron-down", 12.))
                .dropdown_menu(move |menu, _, _| {
                    let mut menu = menu.accessibility_label(label);
                    for &(name, command, ref params) in &choices {
                        let weak = weak.clone();
                        let params = params.clone();
                        menu = menu.item(PopupMenuItem::new(name).on_click(move |_, w, cx| {
                            _ = weak.update(cx, |editor, cx| {
                                if editor.active_word() != tab_id
                                    || !editor.word_command_enabled(command)
                                {
                                    return;
                                }
                                if command == "table.split" {
                                    editor.begin_table_cell_split(w, cx);
                                } else {
                                    editor.run_word(command, params.clone(), w, cx);
                                }
                            });
                        }));
                    }
                    menu
                })
        };
        let pair = || row().items_start();
        let half = || {
            col()
                .flex_1()
                .min_w_0()
                .px(px(::ui::FIELD_GUTTER))
                .gap(px(5.))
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
                    caption(match index {
                        2 => "Width",
                        3 => "Indent",
                        _ => setting.label,
                    })
                    .px(px(::ui::FIELD_GUTTER))
                    .mb(px(-2.)),
                )
                .debug_selector(move || format!("word-table-measure-{index}"))
                .child({
                    let state_for_step = state.clone();
                    ::ui::NumberControl::new(state, setting.label, unit)
                        .invalid(invalid)
                        .enabled(tab.command_enabled(setting.command))
                        .height(px(32.))
                        .on_step(cx.listener(move |editor, direction: &f64, w, cx| {
                            editor.step_table_measurement(
                                index,
                                &state_for_step,
                                *direction,
                                w,
                                cx,
                            );
                        }))
                        .build()
                })
        };
        let count = skaf_docs::selected_cells(session).len();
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
        let horizontal = [
            (
                "Left",
                "Align left",
                "text-align-start",
                "left",
                Align::Left,
            ),
            (
                "Center",
                "Center horizontally",
                "text-align-center",
                "center",
                Align::Center,
            ),
            (
                "Right",
                "Align right",
                "text-align-end",
                "right",
                Align::Right,
            ),
        ]
        .map(|(id, label, symbol, value, pos)| {
            button(id, label, "table.horizontalAlign", json!({"value":value}))
                .tip(label)
                .flex_1()
                .min_w_0()
                .px_0()
                .justify_center()
                .selected(align == pos)
                .when(align == pos, |b| b.child(selection_outline(c)))
                .child(icon(symbol, 18.))
        });
        let vertical = [
            ("Top", "Align top", "top", VAlign::Top),
            ("Middle", "Align middle", "center", VAlign::Center),
            ("Bottom", "Align bottom", "bottom", VAlign::Bottom),
        ]
        .map(|(id, label, value, pos)| {
            button(id, label, "table.properties", json!({"valign":value}))
                .tip(label)
                .flex_1()
                .min_w_0()
                .px_0()
                .justify_center()
                .selected(valign == pos)
                .when(valign == pos, |b| b.child(selection_outline(c)))
                .child(vertical_icon(pos, c))
        });
        let choice = |id, label, command, key: &str, options: &[(&str, &str)], selected: &str| {
            self.word_choice(
                id,
                label,
                options
                    .iter()
                    .find(|(_, value)| *value == selected)
                    .map_or(label, |(name, _)| *name)
                    .to_owned(),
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
        .reveal_on_focus(&tab.inspector_scroll)
        .outline()
        .h(px(32.))
        .px(px(8.))
        .child("Insert");
        let position = choice(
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
        );
        let table_controls = col()
            .child(pair().child(measure(2)).child(measure(3)))
            .child(
                pair()
                    .child(half().child(caption("Position")).child(position))
                    .when(
                        path.0.len() == 1 && focus.story == skaf_docs::doc::StoryRef::Body,
                        |bar| {
                            bar.child(half().child(caption("Text wrap")).child(choice(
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
                            )))
                        },
                    ),
            );
        let size_controls = col()
            .child(pair().child(measure(0)).child(measure(1)))
            .child(
                pair()
                    .child(half().child(menu(
                        "word-table-autofit",
                        "AutoFit",
                        "move-horizontal",
                        vec![
                            (
                                "Fit to contents",
                                "table.autofit",
                                json!({"mode":"contents"}),
                            ),
                            ("Fit to page", "table.autofit", json!({"mode":"window"})),
                            ("Fixed widths", "table.autofit", json!({"mode":"fixed"})),
                        ],
                    )))
                    .child(half().child(menu(
                        "word-table-distribute",
                        "Distribute",
                        "columns-3",
                        vec![
                            ("Distribute rows", "table.distributeRows", json!({})),
                            ("Distribute columns", "table.distributeColumns", json!({})),
                        ],
                    ))),
            );
        let axes = pair()
            .child(
                half()
                    .child(caption("Horizontal"))
                    .child(alignment_group(c).children(horizontal)),
            )
            .child(
                half()
                    .child(caption("Vertical"))
                    .child(alignment_group(c).children(vertical)),
            );
        let select = menu(
            "word-table-select",
            "Select",
            "square-mouse-pointer",
            vec![
                ("Cell", "table.selectCell", json!({})),
                ("Row", "table.selectRow", json!({})),
                ("Column", "table.selectColumn", json!({})),
                ("Table", "table.selectTable", json!({})),
            ],
        );
        let selection = div()
            .text_size(px(12.))
            .text_color(c.muted)
            .child(if count > 1 {
                format!("{count} cells selected")
            } else {
                "1 cell selected".into()
            });
        let actions = col()
            .gap(px(6.))
            .child(
                row()
                    .child(half().child(select))
                    .child(half().child(selection)),
            )
            .child(
                pair()
                    .child(half().child(menu(
                        "word-table-insert",
                        "Insert",
                        "plus",
                        vec![
                            ("Row above", "table.insertRowAbove", json!({})),
                            ("Row below", "table.insertRowBelow", json!({})),
                            ("Column left", "table.insertColumnLeft", json!({})),
                            ("Column right", "table.insertColumnRight", json!({})),
                        ],
                    )))
                    .child(half().child(menu(
                        "word-table-delete",
                        "Delete",
                        "trash",
                        vec![
                            ("Cell", "table.deleteCells", json!({})),
                            ("Row", "table.deleteRow", json!({})),
                            ("Column", "table.deleteColumn", json!({})),
                            ("Table", "table.deleteTable", json!({})),
                        ],
                    ))),
            )
            .child(
                pair()
                    .child(
                        half().child(
                            button("table.merge", "Merge cells", "table.merge", json!({}))
                                .outline()
                                .w_full()
                                .justify_start()
                                .gap(px(5.))
                                .enabled(tab.command_enabled("table.merge") && count > 1)
                                .child(icon("merge", 16.))
                                .child("Merge cells"),
                        ),
                    )
                    .child(half().child(menu(
                        "word-table-split",
                        "Split",
                        "panel-left",
                        vec![
                            ("Split cells…", "table.split", json!({})),
                            ("Split table", "table.splitTable", json!({})),
                        ],
                    ))),
            )
            .when(fields.splitting, |s| {
                s.child(self.table_split_controls(tab, fields, c, cx))
            });
        let advanced = col()
            .child(
                caption("Active cell margins")
                    .px(px(6.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .pb(px(4.)),
            )
            .child(pair().child(measure(8)).child(measure(9)))
            .child(
                caption("Default cell margins")
                    .px(px(6.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .py(px(4.)),
            )
            .child(pair().child(measure(5)).child(measure(7)))
            .child(pair().child(measure(4)).child(measure(6)))
            .child(
                pair()
                    .child(half().child(caption("Text direction")).child(choice(
                        "word-table-direction",
                        "Text direction",
                        "table.textDirection",
                        "value",
                        &[
                            ("Horizontal", "horizontal"),
                            ("Down", "down"),
                            ("Down, left to right", "downLeftToRight"),
                            ("Up", "up"),
                        ],
                        match cell.props.text_direction {
                            TextDirection::Horizontal => "horizontal",
                            TextDirection::Down => "down",
                            TextDirection::DownLeftToRight => "downLeftToRight",
                            TextDirection::Up => "up",
                        },
                    )))
                    .child(
                        half().child(caption("Table direction")).child(
                            self.word_choice(
                                "word-table-rtl",
                                "Table direction",
                                if table.props.bidi_visual {
                                    "Right to left"
                                } else {
                                    "Left to right"
                                }
                                .to_owned(),
                                "table.rtl",
                                [("Left to right", false), ("Right to left", true)]
                                    .map(|(name, rtl)| {
                                        (
                                            name.into(),
                                            json!({"value":rtl}),
                                            table.props.bidi_visual == rtl,
                                        )
                                    })
                                    .into(),
                                cx,
                            ),
                        ),
                    ),
            );
        let data = col()
            .gap(px(5.))
            .px(px(6.))
            .when(can_sort, |bar| bar.child(sort))
            .child(
                button(
                    "table.repeatHeader",
                    "Repeat header rows",
                    "table.properties",
                    json!({"headerRow": !table.rows[r].props.header}),
                )
                .outline()
                .selected(table.rows[r].props.header)
                .child("Repeat header rows"),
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
            .child(caption("Formula"))
            .child(
                row()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .ml(px(-::ui::FIELD_GUTTER))
                            .child(field(&fields.formula, false, |input| {
                                input_height(input, px(32.))
                                    .aria_label("Formula")
                                    .disabled(!tab.command_enabled("table.formula"))
                            })),
                    )
                    .child(insert_formula),
            );
        crate::ui::section_list()
            .text_size(px(13.))
            .debug_selector(|| "word-table-layout".into())
            .child(section(Section::Transform, table_controls))
            .child(section(Section::Size, size_controls))
            .child(section(Section::Alignment, axes))
            .child(section(Section::Actions, actions))
            .child(section(Section::Advanced, advanced))
            .child(section(Section::Data, data))
    }
}
impl<T: crate::Host> WordInspectorTableFormatLayoutExt for T {}

trait WordInspectorTableFormatLayoutLocal: crate::Host {
    fn step_table_measurement(
        &mut self,
        index: usize,
        field: &Entity<InputState>,
        direction: f64,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(tab) = self.word() else { return };
        let Some(fields) = tab.fields.table_fields.as_ref() else {
            return;
        };
        let setting = MEASURES[index];
        if fields.measures[index] != *field
            || fields.target != (tab.session.rev(), tab.session.sel.clone())
            || !tab.command_enabled(setting.command)
        {
            return;
        }
        let current = field.read(cx).value();
        let points = |text| {
            let (_, params) = setting.params(text, &tab.session)?;
            params[setting.key].as_f64()
        };
        let min = f64::from(setting.bounds.0);
        let max = f64::from(setting.bounds.1);
        let start = points(current.as_str()).or_else(|| points(&fields.values[index]));
        let unit = f64::from(tab.session.units().pt_per_unit());
        let increment = if unit >= 12. { 0.1 } else { 1. };
        let next = start.map_or(min, |start| {
            let display = (start / unit * 100.).round() / 100.;
            ((display + direction * increment) * unit).clamp(min, max)
        });
        self.apply_word(setting.command, json!({(setting.key):next}), false, w, cx);
    }

    fn split_table_cells(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if let Some(tab) = self.word()
            && let Some(fields) = &tab.fields.table_fields
            && fields.target == (tab.session.rev(), tab.session.sel.clone())
            && tab.command_enabled("table.split")
            && let Some([columns, rows]) = fields.split_size(cx)
        {
            let rev = tab.session.rev();
            self.run_word(
                "table.split",
                json!({"columns":columns, "rows":rows}),
                w,
                cx,
            );
            if let Some(tab) = self.word_mut()
                && tab.session.rev() != rev
                && let Some(fields) = &mut tab.fields.table_fields
            {
                fields.splitting = false;
            }
        }
    }

    fn apply_table_formula(
        &mut self,
        field: &Entity<InputState>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(tab) = self.word()
            && let Some(fields) = &tab.fields.table_fields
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

    fn table_split_controls(
        &self,
        tab: &WordTab,
        fields: &Fields,
        c: Colors,
        cx: &Context<Self>,
    ) -> Div {
        let enabled = tab.command_enabled("table.split");
        let counts = fields
            .split
            .iter()
            .zip(["Columns", "Rows"])
            .map(|(state, label)| {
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
                    .child(
                        ::ui::NumberControl::new(state, label, "")
                            .enabled(enabled)
                            .height(px(32.))
                            .digits_only()
                            .range(1., 63., 1.)
                            .fallback(1.)
                            .build()
                            .debug_selector(move || {
                                format!("word-table-split-{}", label.to_lowercase())
                            }),
                    )
            });
        let cancel = action_button(
            "word-table-split-cancel",
            "Cancel split",
            cx.listener(|editor, _, w, cx| {
                if let Some(fields) = editor
                    .word_mut()
                    .and_then(|tab| tab.fields.table_fields.as_mut())
                {
                    fields.splitting = false;
                    w.focus(editor.focus(), cx);
                    cx.notify();
                }
            }),
        )
        .outline()
        .reveal_on_focus(&tab.inspector_scroll)
        .flex_1()
        .h(px(32.))
        .child("Cancel");
        let apply = action_button(
            "word-table-split-cells",
            "Split cells",
            cx.listener(|editor, _, w, cx| editor.split_table_cells(w, cx)),
        )
        .enabled(enabled && fields.split_size(cx).is_some())
        .reveal_on_focus(&tab.inspector_scroll)
        .outline()
        .flex_1()
        .h(px(32.))
        .child("Split cells");
        col()
            .debug_selector(|| "word-table-split-options".into())
            .child(row().children(counts))
            .child(row().px(px(6.)).gap(px(12.)).child(cancel).child(apply))
    }
}
impl<T: crate::Host> WordInspectorTableFormatLayoutLocal for T {}

fn alignment_group(c: Colors) -> Div {
    row()
        .p(px(2.))
        .gap(px(2.))
        .squircle(::ui::surface::CONTROL + px(2.), c.hover)
}

fn vertical_icon(position: VAlign, c: Colors) -> gpui_component::Icon {
    let symbol = match position {
        VAlign::Top => "align-top",
        VAlign::Center => "align-vertical-center",
        VAlign::Bottom => "align-bottom",
    };
    icon(symbol, 20.).text_color(c.fg)
}
