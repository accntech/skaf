//! Contextual table tools. Opening the inspector must leave the cell caret intact.
use super::*;
use skaf_docs::doc::{
    StyleKind,
    props::{Rgb, VAlign},
};
use ui::surface::SurfaceExt as _;

impl WordTab {
    pub(in crate::word) fn show_table_panel(&mut self, compact: bool) {
        if self.panel != TableFormat {
            self.previous_table_panel = Some((
                self.panel,
                self.inspector,
                std::mem::take(&mut self.inspector_scroll),
            ));
            self.panel = TableFormat;
        }
        self.inspector = true;
        if compact {
            self.pages = false;
        }
    }

    pub(in crate::word) fn restore_table_panel(&mut self) {
        if let Some((panel, open, scroll)) = self.previous_table_panel.take() {
            self.panel = panel;
            self.inspector = open;
            self.inspector_scroll = scroll;
        }
    }
}

fn swatch(Rgb(r, g, b): Rgb) -> Rgba {
    rgb(u32::from_be_bytes([0, r, g, b]))
}

fn style_sample(header: Option<Rgb>, band: Option<Rgb>) -> Div {
    let edge = band.map_or(rgb(0x989898), swatch);
    col()
        .w(px(30.))
        .h(px(23.))
        .bg(edge)
        .p(px(1.))
        .gap(px(1.))
        .children([header, band, None, band].map(|fill| {
            row().flex_1().gap(px(1.)).children((0..3).map(|_| {
                div()
                    .flex_1()
                    .h_full()
                    .bg(fill.map_or(rgb(0xffffff), swatch))
            }))
        }))
}

impl Editor {
    pub(super) fn word_table_format(&self, tab: &WordTab, c: Colors, cx: &Context<Self>) -> Div {
        let focus = &tab.session.sel.focus;
        let Some((path, r, col_index)) = focus.path.cell() else {
            return div();
        };
        let Some(table) = tab.session.doc.table(focus.story, &path) else {
            return div();
        };
        let Some(cell) = table.rows.get(r).and_then(|row| row.cells.get(col_index)) else {
            return div();
        };
        let props = &table.props;
        let styles = &tab.session.doc.styles;
        let current = props.style.as_deref().unwrap_or_default();
        let style = styles.table_style(current);
        let choices: Vec<_> = styles
            .styles
            .iter()
            .filter(|s| s.kind == StyleKind::Table && (!s.hidden || s.id == current))
            .map(|s| (s.name.clone(), json!({"style":s.id}), s.id == current))
            .collect();
        let button =
            |id: &'static str, label: SharedString, command: &'static str, params: Value| {
                action_button(
                    (ElementId::from("word-table-format"), id),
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
            };
        let samples = [
            "TableGrid",
            "GridTable4AccentBlue",
            "GridTable4AccentGreen",
            "GridTable4AccentOrange",
            "GridTable4AccentPurple",
        ]
        .into_iter()
        .filter_map(|id| {
            let sample = styles.table_style(id)?.parts;
            let label = styles.get(id)?.name.clone();
            Some(
                button(id, label.clone().into(), "table.style", json!({"style":id}))
                    .tip(label)
                    .selected(current == id)
                    .size(px(38.))
                    .child(style_sample(sample.header_fill, sample.band_fill)),
            )
        })
        .collect::<Vec<_>>();
        let look = |key, label, checked| {
            ui::Checkbox::new(
                key,
                label,
                checked,
                cx.listener(move |editor, value: &bool, w, cx| {
                    editor.run_word("table.look", json!({(key):value}), w, cx);
                }),
            )
            .enabled(tab.command_enabled("table.look"))
            .h(px(28.))
            .text_size(px(12.))
        };
        let borders = props
            .borders
            .or_else(|| style.as_ref()?.parts.borders)
            .unwrap_or_default();
        let sides = [borders.top, borders.bottom, borders.left, borders.right];
        let inner = [borders.between, borders.inside_v];
        let border_options = [
            ("All", "all", true, true),
            ("Outside", "outside", true, false),
            ("Inside", "inside", false, true),
            ("None", "none", false, false),
        ];
        let borders =
            row()
                .gap(px(2.))
                .children(border_options.map(|(label, kind, outer, inside)| {
                    let selected = sides
                        .iter()
                        .all(|b| b.is_some_and(|b| b.is_visible()) == outer)
                        && inner
                            .iter()
                            .all(|b| b.is_some_and(|b| b.is_visible()) == inside);
                    button(
                        kind,
                        format!("{label} table borders").into(),
                        "table.borders",
                        json!({"kind":kind}),
                    )
                    .selected(selected)
                    .flex_1()
                    .min_w_0()
                    .h(px(46.))
                    .flex_col()
                    .gap(px(2.))
                    .child(toolbar::BorderChoice::preview(kind))
                    .child(div().text_size(px(11.)).child(label))
                }));
        let shades = [
            ("No fill", None),
            ("Gray", Some(0xe2e5e9)),
            ("Blue", Some(0xc9e1fa)),
            ("Green", Some(0xccebd9)),
            ("Yellow", Some(0xffeba9)),
            ("Coral", Some(0xfbcfbc)),
            ("Purple", Some(0xe2d6fa)),
        ];
        let shading = row()
            .justify_between()
            .children(shades.map(|(label, color)| {
                let selected = cell.props.shading.map(swatch) == color.map(rgb);
                let fill = color.map(|value| format!("{value:06X}"));
                button(label, label.into(), "table.shading", json!({"color":fill}))
                    .tip(label)
                    .size(px(28.))
                    .selected(selected)
                    .child(
                        row()
                            .justify_center()
                            .size(px(20.))
                            .squircle_frame(px(4.), color.map_or(c.bg, rgb), c.fg.alpha(0.18))
                            .when(color.is_none(), |s| {
                                s.child(icon("x", 14.).text_color(c.muted))
                            })
                            .when(selected && color.is_some(), |s| {
                                s.child(icon("check", 14.).text_color(rgb(0x171717)))
                            }),
                    )
            }));
        let valign = cell
            .props
            .valign
            .or_else(|| {
                let style = style.as_ref()?;
                let parts = skaf_docs::doc::styles::PartSet::of_cell(
                    &props.look,
                    (
                        style.parts.band_size.unwrap_or(0),
                        style.parts.col_band_size.unwrap_or(0),
                    ),
                    (r, table.rows.len()),
                    (table.grid_col(r, col_index), cell.span(), table.cols()),
                );
                parts
                    .iter()
                    .filter_map(|part| style.part(part).v_align)
                    .last()
            })
            .unwrap_or_default();
        let alignment = row().gap(px(3.)).children(
            [
                ("Top", VAlign::Top),
                ("Middle", VAlign::Center),
                ("Bottom", VAlign::Bottom),
            ]
            .map(|(label, value)| {
                button(
                    label,
                    label.into(),
                    "table.properties",
                    json!({"valign":value}),
                )
                .outline()
                .selected(valign == value)
                .h(px(32.))
                .flex_1()
                .child(label)
            }),
        );
        let autofit = row().gap(px(3.)).children(
            [
                ("Contents", "contents", "Fit columns to contents"),
                ("Page", "window", "Fit table to page width"),
                ("Fixed", "fixed", "Keep current column widths"),
            ]
            .map(|(label, mode, tip)| {
                button(mode, tip.into(), "table.autofit", json!({"mode":mode}))
                    .tip(tip)
                    .outline()
                    .h(px(32.))
                    .flex_grow(1.)
                    .px(px(6.))
                    .child(label)
            }),
        );
        let insert = |label: &'static str, symbol, command| {
            button(command, label.into(), command, json!({}))
                .outline()
                .h(px(32.))
                .flex_1()
                .text_size(px(12.))
                .gap(px(3.))
                .child(icon(symbol, 14.))
                .child(label)
        };
        col()
            .debug_selector(|| "word-table-format".into())
            .flex_none()
            .px(px(4.))
            .when(!choices.is_empty(), |s| {
                let name = styles
                    .get(current)
                    .map_or_else(|| "Choose style".to_owned(), |s| s.name.clone());
                s.child(
                    section("Table style", c)
                        .when(!samples.is_empty(), |s| {
                            s.child(row().justify_between().children(samples))
                        })
                        .child(self.word_choice(
                            "word-table-style",
                            "Table style",
                            name,
                            "table.style",
                            choices,
                            cx,
                        ))
                        .child(
                            row()
                                .flex_wrap()
                                .justify_between()
                                .child(look("headerRow", "Header row", props.look.header_row))
                                .child(look("bandedRows", "Banded rows", props.look.banded_rows)),
                        ),
                )
            })
            .child(section("Table borders", c).child(borders))
            .child(section("Cell shading", c).child(shading))
            .child(section("Vertical alignment", c).child(alignment))
            .child(section("AutoFit", c).child(autofit))
            .child(
                section("Insert", c)
                    .child(
                        row()
                            .gap(px(4.))
                            .child(insert("Row above", "arrow-up", "table.insertRowAbove"))
                            .child(insert("Row below", "arrow-down", "table.insertRowBelow")),
                    )
                    .child(
                        row()
                            .gap(px(4.))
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
                    ),
            )
    }
}
