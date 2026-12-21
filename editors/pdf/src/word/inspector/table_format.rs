//! Contextual table tools. Opening the inspector must leave the cell caret intact.
use super::*;
use gpui_component::menu::{DropdownMenu as _, PopupMenuItem};
use skaf_docs::doc::{
    StyleKind,
    props::{BorderStyle, Rgb},
};
use ui::surface::SurfaceExt as _;

pub(in crate::word) mod layout;

#[derive(Clone, Copy, PartialEq)]
pub(in crate::word) struct BorderPen {
    pub(in crate::word) line: BorderStyle,
    pub(in crate::word) width: f32,
    pub(in crate::word) color: Rgb,
}

impl Default for BorderPen {
    fn default() -> Self {
        Self {
            line: BorderStyle::Single,
            width: 0.5,
            color: Rgb(0, 0, 0),
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
enum PenOption {
    Line(BorderStyle),
    Weight(f32),
    Color(Rgb),
}

impl PenOption {
    fn menu_item(self, name: SharedString, c: Colors) -> PopupMenuItem {
        let label = name.clone();
        let item = match self {
            Self::Line(style) => {
                PopupMenuItem::element(move |_, _| line_label(style, c.fg, name.clone()).flex_1())
            }
            Self::Color(color) => PopupMenuItem::element(move |_, _| {
                color_label(color, c.line, name.clone()).flex_1()
            }),
            Self::Weight(_) => return PopupMenuItem::new(name),
        };
        item.accessibility_label(label)
    }

    fn apply(self, pen: &mut BorderPen) {
        match self {
            Self::Line(line) => pen.line = line,
            Self::Weight(width) => pen.width = width,
            Self::Color(color) => pen.color = color,
        }
    }

    fn selected(self, pen: BorderPen) -> bool {
        let mut candidate = pen;
        self.apply(&mut candidate);
        candidate == pen
    }
}

impl WordTab {
    pub(in crate::word) fn border_params(&self) -> Value {
        json!({
            "style": self.border_pen.line.ooxml(),
            "width": self.border_pen.width,
            "color": self.border_pen.color.hex(),
        })
    }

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

fn appearance_section(label: &'static str) -> Div {
    col()
        .py(px(12.))
        .gap(px(8.))
        .text_size(px(13.))
        .child(div().font_weight(FontWeight::SEMIBOLD).child(label))
}

fn style_sample(header: Option<Rgb>, band: Option<Rgb>) -> Div {
    let edge = band.map_or(rgb(0x989898), swatch);
    col()
        .w(px(35.))
        .h(px(25.))
        .bg(edge)
        .p(px(1.))
        .gap(px(1.))
        .children([header, band, None, band].map(|fill| {
            row().flex_1().gap(px(1.)).children((0..3).map(|_| {
                row()
                    .flex_1()
                    .h_full()
                    .items_center()
                    .justify_center()
                    .bg(fill.map_or(rgb(0xffffff), swatch))
                    .child(div().w(px(5.)).h(px(1.)).bg(rgb(0x262626)))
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
                    .w(px(43.))
                    .h(px(34.))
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
            .h(px(26.))
            .text_size(px(12.))
        };
        let borders = props
            .borders
            .or_else(|| style.as_ref()?.parts.borders)
            .unwrap_or_default();
        let sides = [borders.top, borders.bottom, borders.left, borders.right];
        let inner = [borders.between, borders.inside_v];
        let border_button = |label: &'static str, kind, name: SharedString| {
            button(
                kind,
                name,
                "table.applyBorders",
                border_placement(tab, kind),
            )
            .outline()
            .flex_1()
            .min_w_0()
            .h(px(44.))
            .flex_col()
            .gap(px(2.))
            .child(toolbar::BorderChoice::preview(kind))
            .child(div().text_size(px(11.)).child(label))
        };
        let border_options = [
            ("All", "all", true, true),
            ("Outside", "outside", true, false),
            ("Inside", "inside", false, true),
            ("None", "none", false, false),
        ];
        let borders =
            row()
                .gap(px(4.))
                .children(border_options.map(|(label, kind, outer, inside)| {
                    let selected = sides
                        .iter()
                        .all(|b| b.is_some_and(|b| b.is_visible()) == outer)
                        && inner
                            .iter()
                            .all(|b| b.is_some_and(|b| b.is_visible()) == inside);
                    border_button(label, kind, format!("{label} table borders").into())
                        .selected(selected)
                }));
        let edges = row().gap(px(4.)).children(
            [
                ("Top", "top"),
                ("Bottom", "bottom"),
                ("Left", "left"),
                ("Right", "right"),
            ]
            .map(|(label, kind)| border_button(label, kind, format!("{label} border").into())),
        );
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
        col()
            .debug_selector(|| "word-table-format".into())
            .flex_none()
            .px(px(6.))
            .when(!choices.is_empty(), |s| {
                let name = styles
                    .get(current)
                    .map_or_else(|| "Choose style".to_owned(), |s| s.name.clone());
                s.child(
                    appearance_section("Table style")
                        .border_b_1()
                        .border_color(c.line)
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
                                .gap(px(6.))
                                .child(
                                    col()
                                        .flex_1()
                                        .child(look(
                                            "headerRow",
                                            "Header row",
                                            props.look.header_row,
                                        ))
                                        .child(look("totalRow", "Total row", props.look.total_row))
                                        .child(look(
                                            "bandedRows",
                                            "Banded rows",
                                            props.look.banded_rows,
                                        )),
                                )
                                .child(
                                    col()
                                        .flex_1()
                                        .child(look(
                                            "firstColumn",
                                            "First column",
                                            props.look.first_column,
                                        ))
                                        .child(look(
                                            "lastColumn",
                                            "Last column",
                                            props.look.last_column,
                                        ))
                                        .child(look(
                                            "bandedColumns",
                                            "Banded columns",
                                            props.look.banded_columns,
                                        )),
                                ),
                        ),
                )
            })
            .child(
                appearance_section("Cell shading")
                    .border_b_1()
                    .border_color(c.line)
                    .child(shading),
            )
            .child(
                appearance_section("Table borders")
                    .child(self.border_pen_controls(tab, c, cx))
                    .child(borders)
                    .child(edges),
            )
    }

    fn border_pen_controls(&self, tab: &WordTab, c: Colors, cx: &Context<Self>) -> Div {
        let pen = tab.border_pen;
        let line_styles = [
            ("Solid", BorderStyle::Single),
            ("Dashed", BorderStyle::Dashed),
            ("Dotted", BorderStyle::Dotted),
            ("Dash dot", BorderStyle::DotDash),
            ("Double", BorderStyle::Double),
            ("Triple", BorderStyle::Triple),
            ("Wave", BorderStyle::Wave),
        ];
        let line_name = line_styles
            .iter()
            .find(|(_, line)| *line == pen.line)
            .map_or("Solid", |(name, _)| *name);
        let colors = [
            ("Black", Rgb(0, 0, 0)),
            ("Gray", Rgb(107, 114, 128)),
            ("White", Rgb(255, 255, 255)),
            ("Blue", Rgb(37, 99, 206)),
            ("Green", Rgb(35, 125, 76)),
            ("Orange", Rgb(195, 85, 21)),
            ("Red", Rgb(185, 46, 46)),
            ("Purple", Rgb(106, 67, 173)),
        ];
        let color_name = colors
            .iter()
            .find(|(_, color)| *color == pen.color)
            .map_or_else(|| pen.color.hex(), |(name, _)| (*name).to_owned());
        col()
            .gap(px(8.))
            .child(
                row().child(
                    self.border_pen_menu(
                        ("word-table-border-line", "Border style"),
                        tab,
                        line_label(pen.line, c.fg, line_name.into()),
                        line_styles
                            .into_iter()
                            .map(|(name, line)| (name.into(), PenOption::Line(line)))
                            .collect(),
                        cx,
                    ),
                ),
            )
            .child(
                row()
                    .gap(px(8.))
                    .child(
                        self.border_pen_menu(
                            ("word-table-pen-color", "Pen color"),
                            tab,
                            color_label(pen.color, c.line, color_name.into()),
                            colors
                                .into_iter()
                                .map(|(name, color)| (name.into(), PenOption::Color(color)))
                                .collect(),
                            cx,
                        ),
                    )
                    .child(
                        self.border_pen_menu(
                            ("word-table-border-weight", "Border weight"),
                            tab,
                            div().child(format!("{} pt", pen.width)),
                            [0.25, 0.5, 0.75, 1., 1.5, 2.25, 3., 4.5, 6.]
                                .map(|width| {
                                    (format!("{width} pt").into(), PenOption::Weight(width))
                                })
                                .to_vec(),
                            cx,
                        ),
                    ),
            )
    }

    fn border_pen_menu(
        &self,
        (id, label): (&'static str, &'static str),
        tab: &WordTab,
        face: Div,
        options: Vec<(SharedString, PenOption)>,
        cx: &Context<Self>,
    ) -> impl IntoElement {
        let entity = cx.weak_entity();
        let id_at_open = self.words.active;
        let pen = tab.border_pen;
        let c = self.colors();
        col()
            .flex_1()
            .min_w_0()
            .gap(px(4.))
            .child(
                div()
                    .text_size(px(12.))
                    .font_weight(FontWeight::MEDIUM)
                    .child(label),
            )
            .child(
                Button::new(id, label)
                    .debug_selector(move || id.into())
                    .reveal_on_focus(&tab.inspector_scroll)
                    .outline()
                    .tip(label)
                    .enabled(tab.command_enabled("table.applyBorders"))
                    .w_full()
                    .h(px(32.))
                    .px(px(8.))
                    .gap(px(3.))
                    .justify_between()
                    .text_size(px(12.))
                    .child(face)
                    .child(icon("chevron-down", 11.))
                    .dropdown_menu(move |menu, _, _| {
                        let mut menu = menu.accessibility_label(label);
                        for (name, option) in &options {
                            let entity = entity.clone();
                            let option = *option;
                            menu = menu.item(
                                option
                                    .menu_item(name.clone(), c)
                                    .checked(option.selected(pen))
                                    .on_click(move |_, _, cx| {
                                        _ = entity.update(cx, |editor, cx| {
                                            if editor.words.active == id_at_open
                                                && let Some(tab) = editor.word_mut()
                                                && tab.command_enabled("table.applyBorders")
                                            {
                                                option.apply(&mut tab.border_pen);
                                                cx.notify();
                                            }
                                        });
                                    }),
                            );
                        }
                        menu
                    }),
            )
    }
}

fn border_placement(tab: &WordTab, kind: &str) -> Value {
    let mut params = tab.border_params();
    params["kind"] = json!(kind);
    params
}

fn line_label(style: BorderStyle, ink: Rgba, name: SharedString) -> Div {
    let rule = || div().h(px(1.)).w_full().bg(ink);
    let broken = |lengths: &[f32]| {
        row()
            .gap(px(2.))
            .children(lengths.iter().map(|n| div().w(px(*n)).h(px(1.)).bg(ink)))
    };
    let sample = col()
        .flex_none()
        .w(px(22.))
        .gap(px(1.))
        .items_center()
        .children(match style {
            BorderStyle::Double => vec![rule(), rule()],
            BorderStyle::Triple => vec![rule(), rule(), rule()],
            BorderStyle::Dotted => vec![broken(&[2., 2., 2., 2., 2.])],
            BorderStyle::Dashed => vec![broken(&[6., 6., 6.])],
            BorderStyle::DotDash => vec![broken(&[2., 6., 2., 6.])],
            BorderStyle::Wave => vec![div().line_height(px(8.)).child("∿∿")],
            _ => vec![rule()],
        });
    row().gap(px(5.)).items_center().child(sample).child(name)
}

fn color_label(color: Rgb, outline: Rgba, name: SharedString) -> Div {
    row()
        .gap(px(5.))
        .items_center()
        .child(
            div()
                .size(px(13.))
                .flex_none()
                .squircle_frame(px(3.), swatch(color), outline),
        )
        .child(name)
}
