//! The Word command bar shares the PDF workspace's navigation and file controls.
use super::*;
use gpui_component::{
    Side,
    menu::{DropdownMenu as _, PopupMenu, PopupMenuItem},
};
use serde_json::{Value, json};
use skaf_docs::doc::{
    props::{Align, Highlight, LineSpacing, Rgb, TextColor, Underline, VertAlign},
    resolve::{ResolvedChar, ResolvedPara},
    section::NumFormat,
};
use ui::{btn, button, icon, labeled, rule, spacer};

pub(super) const FULL_WIDTH: f32 = 1280.;
const ALIGNMENT: [(&str, &str, &str, Align); 4] = [
    (
        "Align left",
        "text-align-start",
        "para.alignLeft",
        Align::Left,
    ),
    (
        "Center",
        "text-align-center",
        "para.alignCenter",
        Align::Center,
    ),
    (
        "Align right",
        "text-align-end",
        "para.alignRight",
        Align::Right,
    ),
    ("Justify", "", "para.justify", Align::Justify),
];
const SIZES: &[f32] = &[
    8., 9., 10., 11., 12., 13., 14., 16., 18., 20., 24., 28., 32., 36., 48., 72.,
];
const COLORS: &[(&str, &str)] = &[
    ("Black", "000000"),
    ("Gray", "606060"),
    ("White", "FFFFFF"),
    ("Blue", "2459A6"),
    ("Red", "B42937"),
    ("Green", "22653F"),
    ("Purple", "623A91"),
    ("Orange", "B45113"),
];
#[derive(Clone)]
struct MenuTarget {
    editor: WeakEntity<Editor>,
    tab: WordId,
}

impl MenuTarget {
    fn command(&self, label: impl Into<SharedString>, command: Command) -> PopupMenuItem {
        let target = self.clone();
        PopupMenuItem::new(label).on_click(move |_, window, cx| {
            let _ = target.editor.update(cx, |editor, cx| {
                if editor.words.active == Some(target.tab) {
                    editor.dispatch(command.clone(), window, cx);
                }
            });
        })
    }

    fn format(
        &self,
        label: impl Into<SharedString>,
        id: &'static str,
        params: Value,
        checked: bool,
        enabled: bool,
    ) -> PopupMenuItem {
        let target = self.clone();
        PopupMenuItem::new(label)
            .checked(checked)
            .disabled(!enabled)
            .on_click(move |_, window, cx| {
                let _ = target.editor.update(cx, |editor, cx| {
                    if editor.words.active == Some(target.tab) {
                        editor.run_word(id, params.clone(), window, cx);
                    }
                });
            })
    }
}

fn dropdown_button(
    id: &'static str,
    label: &'static str,
    value: String,
    width: f32,
    enabled: bool,
) -> ui::Button {
    ui::Button::new(id, format!("{label}, {value}"))
        .tip(label)
        .outline()
        .enabled(enabled)
        .w(px(width))
        .h(px(32.))
        .px(px(8.))
        .gap(px(4.))
        .justify_between()
        .child(div().truncate().min_w_0().child(value))
        .child(icon("chevron-down", 13.).flex_none())
}

fn size_options(menu: PopupMenu, target: &MenuTarget, current: f32) -> PopupMenu {
    let mut sizes = SIZES.to_vec();
    if current.is_finite() && !sizes.contains(&current) {
        sizes.push(current);
        sizes.sort_unstable_by(f32::total_cmp);
    }
    sizes.into_iter().fold(menu.scrollable(true), |menu, size| {
        menu.item(target.format(
            format!("{size} pt"),
            "format.size",
            json!({"size": size}),
            current == size,
            true,
        ))
    })
}

fn color_options(
    menu: PopupMenu,
    target: &MenuTarget,
    command: &'static str,
    current: Option<Rgb>,
    enabled: bool,
) -> PopupMenu {
    if command == "format.highlight" {
        return Highlight::ALL
            .into_iter()
            .fold(menu.scrollable(true), |menu, color| {
                menu.item(target.format(
                    if color == Highlight::None {
                        "No highlight"
                    } else {
                        color.name()
                    },
                    command,
                    json!({"color": color.ooxml()}),
                    current == color.rgb(),
                    enabled,
                ))
            });
    }
    let menu = menu.item(target.format(
        "Automatic",
        command,
        json!({"color": "auto"}),
        current.is_none(),
        enabled,
    ));
    COLORS.iter().fold(menu, |menu, &(name, hex)| {
        menu.item(target.format(
            name,
            command,
            json!({"color": hex}),
            current == Rgb::parse(hex),
            enabled,
        ))
    })
}

fn color_button(
    target: MenuTarget,
    (label, id, symbol, command): (&'static str, &'static str, &'static str, &'static str),
    current: Option<Rgb>,
    enabled: bool,
    c: ui::Colors,
) -> impl IntoElement + use<> {
    let color = current.map(|Rgb(r, g, b)| rgb(u32::from_be_bytes([0, r, g, b])));
    ui::Button::new(id, label)
        .tip(label)
        .size(px(32.))
        .enabled(enabled)
        .child(
            div()
                .flex()
                .flex_col()
                .items_center()
                .gap(px(2.))
                .child(icon(symbol, 15.))
                .child(div().w(px(14.)).h(px(2.)).bg(color.unwrap_or(c.fg))),
        )
        .dropdown_menu(move |menu, _, _| {
            color_options(
                menu.accessibility_label(label),
                &target,
                command,
                current,
                enabled,
            )
        })
}

fn more_button() -> ui::Button {
    ui::Button::new("word-more", "More formatting").tool_icon("ellipsis", "More formatting")
}

fn more_menu(
    target: MenuTarget,
    state: FormatState,
    wide: bool,
    medium: bool,
) -> impl IntoElement + use<> {
    more_button().dropdown_menu(move |menu, window, cx| {
        let enabled = state.enabled;
        let run = |label, id, selected| target.format(label, id, json!({}), selected, enabled);
        let mut menu = menu
            .accessibility_label("More formatting")
            .check_side(Side::Right)
            .min_w(px(218.))
            .scrollable(true);
        if !wide && enabled {
            if !medium {
                let (font_target, font) = (target.clone(), state.character.font.clone());
                menu = menu.item(
                    PopupMenuItem::new("Font family…").on_click(move |_, w, cx| {
                        let _ = font_target.editor.update(cx, |editor, cx| {
                            if editor.words.active == Some(font_target.tab) {
                                editor.show_word_fonts(font.clone(), w, cx);
                            }
                        });
                    }),
                );
                let (size_target, size) = (target.clone(), state.character.size);
                menu = menu.submenu("Font size", window, cx, move |menu, _, _| {
                    size_options(menu, &size_target, size)
                });
            }
            menu = menu.item(run(
                "Strikethrough",
                "format.strikethrough",
                state.character.strike,
            ));
            for (label, command, current) in [
                ("Font color", "format.color", state.color()),
                (
                    "Highlight color",
                    "format.highlight",
                    state.character.highlight,
                ),
            ] {
                let target = target.clone();
                menu = menu.submenu(label, window, cx, move |menu, _, _| {
                    color_options(menu, &target, command, current, enabled)
                });
            }
            let (align_target, active) = (target.clone(), state.alignment());
            menu = menu.submenu("Alignment", window, cx, move |menu, _, _| {
                ALIGNMENT
                    .into_iter()
                    .fold(menu, |menu, (label, symbol, id, align)| {
                        menu.item(
                            align_target
                                .format(label, id, json!({}), active == align, true)
                                .when(!symbol.is_empty(), |item| item.icon(icon(symbol, 15.))),
                        )
                    })
            });
            menu = menu
                .item(run(
                    "Bulleted list",
                    "para.bullets",
                    state.bullets == Some(true),
                ))
                .item(run(
                    "Numbered list",
                    "para.numbering",
                    state.bullets == Some(false),
                ))
                .separator();
        }
        menu = menu
            .item(run(
                "Superscript",
                "format.superscript",
                state.character.vert_align == VertAlign::Superscript,
            ))
            .item(run(
                "Subscript",
                "format.subscript",
                state.character.vert_align == VertAlign::Subscript,
            ))
            .item(run("Clear formatting", "format.clear", false))
            .separator();
        if enabled {
            let (target, spacing) = (target.clone(), state.paragraph.line_spacing);
            menu = menu.submenu("Line spacing", window, cx, move |menu, _, _| {
                [("Single", 1.), ("1.15", 1.15), ("1.5", 1.5), ("Double", 2.)]
                    .into_iter()
                    .fold(menu, |menu, (label, value)| {
                        menu.item(target.format(
                            label,
                            "para.lineSpacing",
                            json!({"value": value}),
                            spacing == LineSpacing::Multiple(value),
                            true,
                        ))
                    })
            });
        } else {
            menu = menu.item(PopupMenuItem::new("Line spacing").disabled(true));
        }
        menu.item(run("Decrease indent", "para.outdent", false))
            .item(run("Increase indent", "para.indent", false))
            .item(target.command(
                "Paragraph settings…",
                Command::Word(Action::Panel(DocsPanel::Format)),
            ))
            .separator()
            .item(target.format(
                "Formatting marks",
                "view.marks",
                json!({}),
                state.marks,
                true,
            ))
            .item(
                target
                    .command("Show ruler", Command::Word(Action::Rulers))
                    .checked(state.rulers),
            )
    })
}

#[derive(Clone)]
struct FormatState {
    paragraph: ResolvedPara,
    character: ResolvedChar,
    bullets: Option<bool>,
    enabled: bool,
    marks: bool,
    rulers: bool,
}

impl FormatState {
    fn read(tab: &WordTab) -> Self {
        let session = &tab.session;
        let document = &session.doc;
        let styles = &document.styles;
        let paragraph = document
            .para_at(&session.sel.focus)
            .map(|p| styles.resolve_para(&p.props))
            .unwrap_or_else(|| styles.resolve_para(&Default::default()));
        let character = styles.resolve_char(Some(&paragraph.style), &session.caret_props());
        let bullets = paragraph
            .numbering
            .and_then(|numbering| document.numbering.level(numbering.num, numbering.level))
            .and_then(|level| match level.format {
                NumFormat::None => None,
                NumFormat::Bullet => Some(true),
                _ => Some(false),
            });
        Self {
            paragraph,
            character,
            bullets,
            enabled: !tab.storage.read_only(),
            marks: session.view.marks,
            rulers: tab.rulers,
        }
    }

    fn alignment(&self) -> Align {
        self.paragraph.align.visual(self.paragraph.bidi)
    }

    fn color(&self) -> Option<Rgb> {
        match self.character.color {
            TextColor::Rgb(color) => Some(color),
            TextColor::Auto => None,
        }
    }
}

pub(super) fn writing_bar(
    id: WordId,
    tab: &WordTab,
    width: f32,
    pages: bool,
    c: ui::Colors,
    cx: &Context<Editor>,
) -> Div {
    let state = FormatState::read(tab);
    // Each icon consumes a 32-point target plus toolbar spacing. Keep the
    // complete desktop groups together once the file and view controls fit.
    let wide = width >= FULL_WIDTH;
    let medium = width >= 860.;
    let tight = wide && width < 1380.;
    let labels = width >= 965. && !tight;
    let target = MenuTarget {
        editor: cx.weak_entity(),
        tab: id,
    };
    let action = |id, symbol, label, run, selected| {
        btn(id, symbol, label, Command::Word(Action::Run(run)), cx)
            .selected(selected)
            .enabled(state.enabled)
    };
    let mut bar = skaf_ui::chrome::toolbar(!medium, c)
        .when(tight, |s| s.gap(px(3.)))
        .child(
            btn(
                "word-pages",
                "panel-left",
                "Show or hide pages",
                Command::Word(Action::Pages),
                cx,
            )
            .selected(pages),
        )
        .when(width >= 540., |bar| {
            bar.child(rule(c))
                .child(
                    btn("word-undo", "undo-2", "Undo", Command::Undo, cx)
                        .enabled(state.enabled && tab.session.can_undo()),
                )
                .child(
                    btn("word-redo", "redo-2", "Redo", Command::Redo, cx)
                        .enabled(state.enabled && tab.session.can_redo()),
                )
        })
        .child(spacer());
    if medium {
        let font = state.character.font.clone();
        let trigger = dropdown_button(
            "word-font",
            "Font family",
            font.clone(),
            if width >= 980. { 126. } else { 96. },
            state.enabled,
        );
        bar = bar.child(if state.enabled {
            fonts::popover(trigger, tab, font, cx).into_any_element()
        } else {
            trigger.into_any_element()
        });
        let (size_target, size) = (target.clone(), state.character.size);
        bar = bar
            .child(
                dropdown_button(
                    "word-font-size",
                    "Font size",
                    format!("{size} pt"),
                    72.,
                    state.enabled,
                )
                .dropdown_menu(move |menu, _, _| {
                    size_options(
                        menu.accessibility_label("Font size").min_w(px(72.)),
                        &size_target,
                        size,
                    )
                }),
            )
            .child(rule(c));
    }
    for (label, text, id, selected) in [
        ("Bold", "B", "format.bold", state.character.bold),
        ("Italic", "I", "format.italic", state.character.italic),
        (
            "Underline",
            "U",
            "format.underline",
            state.character.underline != Underline::None,
        ),
    ] {
        bar = bar.child(
            button(id, label, Command::Word(Action::Run(id)), cx)
                .tip(label)
                .enabled(state.enabled)
                .selected(selected)
                .size(px(32.))
                .child(
                    div()
                        .when(text == "B", |s| s.font_weight(FontWeight::BOLD))
                        .when(text == "I", |s| s.italic())
                        .when(text == "U", |s| s.underline())
                        .child(text),
                ),
        );
    }
    if wide {
        bar = bar
            .child(action(
                "word-strike",
                "strikethrough",
                "Strikethrough",
                "format.strikethrough",
                state.character.strike,
            ))
            .child(color_button(
                target.clone(),
                ("Font color", "word-color", "type", "format.color"),
                state.color(),
                state.enabled,
                c,
            ))
            .child(color_button(
                target.clone(),
                (
                    "Highlight color",
                    "word-highlight",
                    "highlighter",
                    "format.highlight",
                ),
                state.character.highlight,
                state.enabled,
                c,
            ))
            .child(rule(c));
        for (label, symbol, id, alignment) in ALIGNMENT {
            let selected = alignment == state.alignment();
            bar = if symbol.is_empty() {
                bar.child(
                    button(id, label, Command::Word(Action::Run(id)), cx)
                        .tip(label)
                        .size(px(32.))
                        .selected(selected)
                        .enabled(state.enabled)
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .gap(px(2.5))
                                .children((0..4).map(|_| div().w(px(12.)).h(px(1.)).bg(c.fg))),
                        ),
                )
            } else {
                bar.child(action(id, symbol, label, id, selected))
            };
        }
        bar = bar
            .child(rule(c))
            .child(action(
                "word-bullets",
                "list",
                "Bulleted list",
                "para.bullets",
                state.bullets == Some(true),
            ))
            .child(action(
                "word-numbering",
                "list-ordered",
                "Numbered list",
                "para.numbering",
                state.bullets == Some(false),
            ));
    }
    let find = if labels {
        labeled("word-search", "search", "Find", Command::Search, cx).px(px(6.))
    } else {
        btn("word-search", "search", "Find", Command::Search, cx)
    };
    let save = if width >= 540. {
        labeled("word-save", "save", "Save", Command::Save(false), cx)
    } else {
        btn("word-save", "save", "Save", Command::Save(false), cx)
    };
    let open = |panel| tab.inspector && tab.panel == panel;
    let more = if !medium && tab.font_picker.is_some() {
        fonts::popover(more_button(), tab, state.character.font, cx).into_any_element()
    } else {
        more_menu(target, state, wide, medium).into_any_element()
    };
    bar.child(more)
        .child(spacer())
        .child(find.selected(open(DocsPanel::Find)))
        .when(width >= 540., |bar| {
            bar.child(
                btn(
                    "word-review",
                    "message-square",
                    "Review",
                    Command::Word(Action::Panel(DocsPanel::Review)),
                    cx,
                )
                .selected(open(DocsPanel::Review)),
            )
        })
        .child(
            btn(
                "word-inspector",
                "panel-right",
                "All tools",
                Command::Word(Action::Inspector),
                cx,
            )
            .selected(open(DocsPanel::Tools)),
        )
        .when(width >= 1060., |bar| {
            bar.child(
                ui::Button::new("word-print", "Print")
                    .tool_icon("printer", "Print")
                    .enabled(false),
            )
        })
        .when(width >= 540., |bar| bar.child(rule(c)))
        .child(save.primary())
}
