//! Contextual table tools. Opening the inspector must leave the cell caret intact.
use super::*;
use ::ui::surface::SurfaceExt as _;
use gpui_component::menu::{DropdownMenu as _, PopupMenuItem};
use skaf_docs::doc::{
    StyleKind,
    props::{BorderStyle, Rgb, TableLookOption},
};

pub(crate) mod layout;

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
            "style": self.fields.border_pen.line.ooxml(),
            "width": self.fields.border_pen.width,
            "color": self.fields.border_pen.color.hex(),
        })
    }

    pub(in crate::word) fn show_table_panel(&mut self, compact: bool) {
        if self.panel != TableFormat {
            self.fields.previous_table_panel = Some((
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
        if let Some((panel, open, scroll)) = self.fields.previous_table_panel.take() {
            self.panel = panel;
            self.inspector = open;
            self.inspector_scroll = scroll;
        }
    }
}

fn swatch(Rgb(r, g, b): Rgb) -> Rgba {
    rgb(u32::from_be_bytes([0, r, g, b]))
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub(in crate::word) enum Section {
    Style,
    Options,
    Fill,
    Borders,
    Transform,
    Size,
    Alignment,
    Actions,
    Advanced,
    Data,
}

impl Section {
    pub(in crate::word) fn initially_collapsed() -> std::collections::HashSet<Self> {
        [Self::Options, Self::Advanced, Self::Data].into()
    }

    fn title(self, tab: &WordTab) -> &'static str {
        match self {
            Self::Style => "Table style",
            Self::Options => "Style options",
            Self::Fill => "Cell fill",
            Self::Borders if tab.session.cell_range().is_some() => "Cell borders",
            Self::Borders => "Table borders",
            Self::Transform => "Transform",
            Self::Size => "Cell size",
            Self::Alignment => "Cell alignment",
            Self::Actions => "Quick actions",
            Self::Advanced => "Advanced",
            Self::Data => "Data",
        }
    }
}

fn section<Editor: crate::Host>(
    tab: &WordTab,
    kind: Section,
    summary: Option<String>,
    body: Div,
    c: Colors,
    cx: &Context<Editor>,
) -> Div {
    let expanded = !tab.table.collapsed.contains(&kind);
    let title = kind.title(tab);
    let toggle = action_button(
        ("word-table-section", kind as usize),
        summary.as_ref().map_or_else(
            || SharedString::from(title),
            |value| format!("{title}, {value}").into(),
        ),
        cx.listener(move |editor, _, _, cx| {
            if let Some(tab) = editor.word_mut() {
                if !tab.table.collapsed.remove(&kind) {
                    tab.table.collapsed.insert(kind);
                }
                cx.notify();
            }
        }),
    )
    .debug_selector(move || format!("word-table-section-{title}"))
    .reveal_on_focus(&tab.inspector_scroll)
    .expanded(expanded)
    .flex_1()
    .min_w_0()
    .h(px(32.))
    .gap(px(6.))
    .justify_start()
    .font_weight(FontWeight::SEMIBOLD)
    .child(icon(
        if expanded {
            "chevron-down"
        } else {
            "chevron-right"
        },
        13.,
    ))
    .child(title)
    .when_some(summary, |b, value| {
        b.child(
            div()
                .flex_1()
                .text_right()
                .truncate()
                .text_size(px(12.))
                .font_weight(FontWeight::NORMAL)
                .text_color(c.muted)
                .child(value),
        )
    });
    col()
        .flex_none()
        .child(row().child(toggle))
        .when(expanded, |s| s.child(body))
}

fn selection_outline(c: Colors) -> impl IntoElement {
    ::ui::surface::outline(::ui::surface::CONTROL, px(1.), c.fg)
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

pub(in crate::word) trait WordInspectorTableFormatExt: crate::Host {
    fn word_table_format(&self, tab: &WordTab, c: Colors, cx: &Context<Self>) -> Div {
        let focus = &tab.session.sel.drag.end;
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
                    .when(current == id, |b| b.child(selection_outline(c)))
                    .w(px(43.))
                    .h(px(34.))
                    .child(style_sample(sample.header_fill, sample.band_fill)),
            )
        })
        .collect::<Vec<_>>();
        let look = |key, label, checked| {
            ::ui::Checkbox::new(
                key,
                label,
                checked,
                cx.listener(move |editor, value: &bool, w, cx| {
                    editor.run_word("table.look", json!({(key):value}), w, cx);
                }),
            )
            .enabled(tab.command_enabled("table.look"))
            .h(px(32.))
            .text_size(px(12.))
        };
        let table_wide = tab.session.cell_range().is_none();
        let borders = props
            .borders
            .or_else(|| style.as_ref()?.parts.borders)
            .unwrap_or_default();
        let sides = [
            borders.outer[0],
            borders.outer[2],
            borders.outer[3],
            borders.outer[1],
        ];
        let inner = [borders.seams[0], borders.seams[1]];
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
                    let selected = table_wide
                        && sides
                            .iter()
                            .all(|b| b.is_some_and(|b| b.is_visible()) == outer)
                        && inner
                            .iter()
                            .all(|b| b.is_some_and(|b| b.is_visible()) == inside);
                    let scope = if table_wide { "table" } else { "cell" };
                    border_button(label, kind, format!("{label} {scope} borders").into())
                        .selected(selected)
                        .when(selected, |b| b.child(selection_outline(c)))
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
            ("Gray", Some(Rgb(226, 229, 233))),
            ("Blue", Some(Rgb(201, 225, 250))),
            ("Green", Some(Rgb(204, 235, 217))),
            ("Yellow", Some(Rgb(255, 235, 169))),
            ("Coral", Some(Rgb(251, 207, 188))),
            ("Purple", Some(Rgb(226, 214, 250))),
        ];
        let cells = skaf_docs::selected_cells(&tab.session);
        let mixed = cells
            .iter()
            .filter_map(|&(r, i)| table.rows.get(r)?.cells.get(i))
            .any(|other| other.props.shading != cell.props.shading);
        let fill_name = if mixed {
            "Mixed".to_owned()
        } else if let Some(color) = cell.props.shading {
            shades
                .iter()
                .find(|(_, value)| *value == Some(color))
                .map_or_else(
                    || format!("#{}", color.hex()),
                    |(name, _)| (*name).to_owned(),
                )
        } else {
            "No fill".to_owned()
        };
        let summary = if cells.len() > 1 {
            format!("{fill_name} · {} cells", cells.len())
        } else {
            fill_name
        };
        let shading = row()
            .debug_selector(move || {
                if mixed {
                    "word-table-fill-mixed".into()
                } else {
                    "word-table-fill".into()
                }
            })
            .justify_between()
            .children(shades.map(|(label, color)| {
                let selected = !mixed && cell.props.shading == color;
                let fill = color.map(Rgb::hex);
                button(label, label.into(), "table.shading", json!({"color":fill}))
                    .tip(label)
                    .size(px(32.))
                    .map(|button| match color {
                        Some(color) => button.color_option(swatch(color), px(22.), selected),
                        None => button
                            .selected(selected)
                            .child(icon("ban", 18.).text_color(c.muted)),
                    })
            }));
        let group = |kind, summary, body: Div| section(tab, kind, summary, body.px(px(6.)), c, cx);
        crate::ui::section_list()
            .debug_selector(|| "word-table-format".into())
            .text_size(px(13.))
            .when(!choices.is_empty(), |s| {
                let name = styles
                    .get(current)
                    .map_or_else(|| "Choose style".to_owned(), |s| s.name.clone());
                let style = col()
                    .gap(px(6.))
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
                    ));
                let options = row()
                    .gap(px(6.))
                    .child(
                        col()
                            .flex_1()
                            .child(look(
                                "headerRow",
                                "Header row",
                                props.look.includes(TableLookOption::HeaderRow),
                            ))
                            .child(look(
                                "totalRow",
                                "Total row",
                                props.look.includes(TableLookOption::TotalRow),
                            ))
                            .child(look(
                                "bandedRows",
                                "Banded rows",
                                props.look.includes(TableLookOption::BandedRows),
                            )),
                    )
                    .child(
                        col()
                            .flex_1()
                            .child(look(
                                "firstColumn",
                                "First column",
                                props.look.includes(TableLookOption::FirstColumn),
                            ))
                            .child(look(
                                "lastColumn",
                                "Last column",
                                props.look.includes(TableLookOption::LastColumn),
                            ))
                            .child(look(
                                "bandedColumns",
                                "Banded columns",
                                props.look.includes(TableLookOption::BandedColumns),
                            )),
                    );
                s.child(group(Section::Style, None, style)).child(group(
                    Section::Options,
                    None,
                    options,
                ))
            })
            .child(group(Section::Fill, Some(summary), shading))
            .child(group(
                Section::Borders,
                None,
                col()
                    .gap(px(6.))
                    .child(self.border_pen_controls(tab, c, cx))
                    .child(borders)
                    .child(edges),
            ))
    }
}
impl<T: crate::Host> WordInspectorTableFormatExt for T {}

trait WordInspectorTableFormatLocal: crate::Host {
    fn border_pen_controls(&self, tab: &WordTab, c: Colors, cx: &Context<Self>) -> Div {
        let pen = tab.fields.border_pen;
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
            .gap(px(6.))
            .child(
                self.border_pen_menu(
                    ("word-table-border-line", "Border style", "Style"),
                    tab,
                    line_label(pen.line, c.fg, line_name.into()),
                    line_styles
                        .into_iter()
                        .map(|(name, line)| (name.into(), PenOption::Line(line)))
                        .collect(),
                    cx,
                ),
            )
            .child(
                self.border_pen_menu(
                    ("word-table-pen-color", "Pen color", "Color"),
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
                    ("word-table-border-weight", "Border weight", "Weight"),
                    tab,
                    div().child(format!("{} pt", pen.width)),
                    [0.25, 0.5, 0.75, 1., 1.5, 2.25, 3., 4.5, 6.]
                        .map(|width| (format!("{width} pt").into(), PenOption::Weight(width)))
                        .to_vec(),
                    cx,
                ),
            )
    }

    fn border_pen_menu(
        &self,
        (id, label, caption): (&'static str, &'static str, &'static str),
        tab: &WordTab,
        face: Div,
        options: Vec<(SharedString, PenOption)>,
        cx: &Context<Self>,
    ) -> impl IntoElement {
        let entity = cx.weak_entity();
        let id_at_open = self.active_word();
        let pen = tab.fields.border_pen;
        let c = self.colors();
        row()
            .gap(px(6.))
            .child(
                div()
                    .w(px(60.))
                    .text_size(px(12.))
                    .text_color(c.muted)
                    .child(caption),
            )
            .child(
                div().flex_1().min_w_0().child(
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
                        .choice_menu(move |menu, _, _| {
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
                                                if editor.active_word() == id_at_open
                                                    && let Some(tab) = editor.word_mut()
                                                    && tab.command_enabled("table.applyBorders")
                                                {
                                                    option.apply(&mut tab.fields.border_pen);
                                                    cx.notify();
                                                }
                                            });
                                        }),
                                );
                            }
                            menu
                        }),
                ),
            )
    }
}
impl<T: crate::Host> WordInspectorTableFormatLocal for T {}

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
