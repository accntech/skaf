//! Paragraph formatting and section settings.
use super::*;
use gpui_component::menu::{DropdownMenu as _, PopupMenu, PopupMenuItem};
use skaf_docs::doc::StyleKind;

const EDIT_AUTHOR: &str = "file.properties";

impl WordTab {
    fn can_edit_author(&self) -> bool {
        self.command_enabled(EDIT_AUTHOR)
            && self.session.why_disabled(EDIT_AUTHOR).is_none()
            && !self.session.doc.settings.remove_personal_info
    }
}

pub(in crate::word) fn word_choice_button(
    id: &'static str,
    label: &str,
    current: impl Into<SharedString>,
) -> Button {
    let current = current.into();
    Button::new(id, format!("{label}, {current}"))
        .outline()
        .h(px(32.))
        .px(px(8.))
        .gap(px(8.))
        .justify_between()
        .child(div().min_w_0().truncate().child(current))
        .child(::ui::icon("chevron-down", 13.))
}

pub(in crate::word) use crate::ui::property_section;

fn picker_pair(pickers: [AnyElement; 2]) -> Div {
    row()
        .w_full()
        .flex_wrap()
        .gap(px(6.))
        .children(pickers.map(|picker| {
            // Reserve space for the swatch, label, and chevron before pairing controls.
            div().flex_1().flex_basis(px(116.)).min_w_0().child(picker)
        }))
}

pub(in crate::word) trait WordInspectorFormattingExt: crate::Host {
    fn word_format_controls(
        &self,
        tab: &WordTab,
        layout: &skaf_docs::layout::DocLayout,
        c: ::ui::Colors,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let session = &tab.session;
        let para = layout
            .para_props_at(&session.sel.drag.end, session.page_hint)
            .cloned()
            .unwrap_or_else(|| session.doc.styles.resolve_para(&Default::default()));
        let chr = tab.marker_character().unwrap_or_else(|| {
            session
                .doc
                .styles
                .resolve_char(Some(&para.style), &session.caret_props())
        });
        use font_color::ColorTool;
        use skaf_docs::doc::props::VertAlign;

        let Some(id) = self.active_word() else {
            return div();
        };
        tab.font_size.sync(true, chr.size, w, cx);
        let spacing_fields = tab
            .fields
            .paragraph_inputs
            .as_ref()
            .map(|inputs| inputs.rows(id, tab, self, &para, w, cx));
        let section =
            |key: &'static str, title: &'static str, summary: Option<String>, body: Div| {
                let expanded = !tab
                    .fields
                    .paragraph_inputs
                    .as_ref()
                    .is_some_and(|inputs| inputs.collapsed.contains(key));
                let header = action_button(
                    key,
                    summary.as_ref().map_or_else(
                        || SharedString::from(title),
                        |value| format!("{title}, {value}").into(),
                    ),
                    cx.listener(move |editor, _, _, cx| {
                        if let Some(inputs) = editor
                            .word_mut()
                            .and_then(|tab| tab.fields.paragraph_inputs.as_mut())
                        {
                            if !inputs.collapsed.remove(key) {
                                inputs.collapsed.insert(key);
                            }
                            cx.notify();
                        }
                    }),
                )
                .debug_selector(move || key.into())
                .reveal_on_focus(&tab.inspector_scroll);
                if let Some(value) = summary {
                    let toggle_id = header.element_id().clone();
                    let header = header.disclosure(expanded, title).child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_right()
                            .truncate()
                            .text_size(px(12.))
                            .font_weight(FontWeight::NORMAL)
                            .text_color(c.muted)
                            .child(value),
                    );
                    col()
                        .flex_none()
                        .child(row().child(header))
                        .child(::ui::collapsible(
                            toggle_id,
                            expanded,
                            div().pt(px(4.)).child(body.px(px(6.))),
                        ))
                } else {
                    property_section(header, title, expanded, body.px(px(6.)))
                }
            };
        let field_label =
            |name: &'static str| div().text_size(px(11.5)).text_color(c.muted).child(name);
        let selected_ring = || ::ui::surface::outline(::ui::surface::CONTROL, px(1.), c.fg);
        let style_name = session
            .doc
            .styles
            .get(&para.style)
            .map_or(para.style.as_str(), |style| style.name.as_str());
        let style_choices: Vec<(String, String, bool)> = session
            .doc
            .styles
            .styles
            .iter()
            .filter(|s| {
                s.kind == StyleKind::Paragraph && ((s.quick && !s.hidden) || s.id == para.style)
            })
            .map(|s| (s.name.clone(), s.id.clone(), s.id == para.style))
            .collect();
        let style_trigger =
            word_choice_button("word-format-open-styles", "Style", style_name.to_owned())
                .debug_selector(|| "word-format-open-styles".into())
                .enabled(tab.command_enabled("para.style"))
                .reveal_on_focus(&tab.inspector_scroll)
                .tip("Paragraph style")
                .w_full();
        let style_picker = if tab.command_enabled("para.style") {
            let weak = cx.weak_entity();
            let tab_id = Some(id);
            style_trigger
                .choice_menu(move |mut menu, _, _| {
                    menu = menu
                        .accessibility_label("Paragraph style")
                        .max_h(px(300.))
                        .scrollable(style_choices.len() > 1);
                    for (name, style_id, checked) in &style_choices {
                        let weak = weak.clone();
                        let style_id = style_id.clone();
                        menu =
                            menu.item(PopupMenuItem::new(name.clone()).checked(*checked).on_click(
                                move |_, w, cx| {
                                    _ = weak.update(cx, |this, cx| {
                                        if this.active_word() == tab_id {
                                            this.run_word(
                                                "para.style",
                                                json!({"style": style_id}),
                                                w,
                                                cx,
                                            );
                                        }
                                    });
                                },
                            ));
                    }
                    let weak = weak.clone();
                    menu.separator()
                        .item(PopupMenuItem::new("All styles…").on_click(move |_, w, cx| {
                            _ = weak.update(cx, |this, cx| {
                                if this.active_word() == tab_id {
                                    this.dispatch(
                                        Command::Word(Action::Panel(DocsPanel::Styles)),
                                        w,
                                        cx,
                                    );
                                }
                            });
                        }))
                })
                .into_any_element()
        } else {
            style_trigger.into_any_element()
        };
        let clear_button = crate::ui::button(
            "word-format-clear",
            "Clear formatting",
            Command::Word(Action::Run("format.clear")),
            cx,
        )
        .enabled(tab.command_enabled("format.clear"))
        .reveal_on_focus(&tab.inspector_scroll)
        .tip("Clear formatting")
        .outline()
        .flex_none()
        .h(px(32.))
        .px(px(8.))
        .gap(px(4.))
        .text_size(px(12.))
        .child(::ui::icon("clear-formatting", 15.))
        .child("Clear");
        let style_row = col()
            .px(px(6.))
            .gap(px(4.))
            .child(field_label("Style"))
            .child(
                row()
                    .w_full()
                    .gap(px(6.))
                    .child(div().flex_1().min_w_0().child(style_picker))
                    .child(clear_button),
            );

        let font = word_choice_button("word-format-font", "Font family", chr.font.clone())
            .enabled(tab.command_enabled("format.font"))
            .reveal_on_focus(&tab.inspector_scroll)
            .tip("Font family")
            .w_full();
        let font = if tab.command_enabled("format.font") {
            fonts::popover(font, tab, chr.font.clone(), true, cx).into_any_element()
        } else {
            font.into_any_element()
        };
        let size = font_size::control(
            id,
            tab,
            chr.size,
            true,
            tab.command_enabled("format.size"),
            w,
            cx,
        );
        let toggle_btn = |key: &'static str, label, symbol, command, selected| {
            crate::ui::button(key, label, Command::Word(Action::Run(command)), cx)
                .tip(label)
                .enabled(tab.command_enabled(command))
                .reveal_on_focus(&tab.inspector_scroll)
                .outline()
                .selected(selected)
                .flex_1()
                .min_w_0()
                .h(px(32.))
                .px_0()
                .when(selected, |b| b.child(selected_ring()))
                .child(::ui::icon(symbol, 16.))
        };
        let (selected_para, bullets) = toolbar::paragraph_state(tab);
        let palette = font_color::Palette::new(id, tab, &chr, &selected_para, c, cx);
        let character = col()
            .gap(px(8.))
            .child(font)
            .child(
                row()
                    .w_full()
                    .gap(px(6.))
                    .child(div().w(px(72.)).flex_none().child(size))
                    .child(toolbar::font_actions(id, tab, true, cx)),
            )
            .child(
                row()
                    .w_full()
                    .gap(px(4.))
                    .children(toolbar::emphasis_buttons(id, tab, &chr, true, cx))
                    .child(toggle_btn(
                        "word-format-strike",
                        "Strikethrough",
                        "strikethrough",
                        "format.strikethrough",
                        chr.strike,
                    ))
                    .child(toggle_btn(
                        "word-format-super",
                        "Superscript",
                        "superscript",
                        "format.superscript",
                        chr.vert_align == VertAlign::Superscript,
                    ))
                    .child(toggle_btn(
                        "word-format-sub",
                        "Subscript",
                        "subscript",
                        "format.subscript",
                        chr.vert_align == VertAlign::Subscript,
                    )),
            )
            .child(picker_pair([
                palette.panel_swatch(ColorTool::Font { panel: true }),
                palette.panel_swatch(ColorTool::Highlighter { panel: true }),
            ]));

        let active = para.align.visual(para.bidi);
        let alignment = toolbar::alignment_buttons(active, |label, id, align| {
            let selected = active == align;
            action_button(
                (ElementId::from("word-format"), id),
                label,
                cx.listener(move |this, _, w, cx| {
                    cx.stop_propagation();
                    this.run_word("para.align", json!({"value":align}), w, cx);
                }),
            )
            .reveal_on_focus(&tab.inspector_scroll)
            .enabled(tab.command_enabled("para.align"))
            .outline()
            .when(selected, |b| b.child(selected_ring()))
        });
        let indent_btn = |key: &'static str, label, symbol, command| {
            crate::ui::button(key, label, Command::Word(Action::Run(command)), cx)
                .tip(label)
                .enabled(tab.command_enabled(command))
                .reveal_on_focus(&tab.inspector_scroll)
                .outline()
                .flex_none()
                .w(px(28.))
                .h(px(32.))
                .px_0()
                .child(::ui::icon(symbol, 15.))
        };
        let direction_btn = |key: &'static str, label: &'static str, rtl: bool| {
            let selected = para.bidi == rtl;
            action_button(
                key,
                if rtl {
                    "Right to left"
                } else {
                    "Left to right"
                },
                cx.listener(move |this, _, w, cx| {
                    cx.stop_propagation();
                    this.run_word("para.rtl", json!({"value": rtl}), w, cx);
                }),
            )
            .enabled(tab.command_enabled("para.rtl"))
            .reveal_on_focus(&tab.inspector_scroll)
            .outline()
            .selected(selected)
            .flex_1()
            .min_w_0()
            .h(px(32.))
            .px_0()
            .text_size(px(12.))
            .when(selected, |b| b.child(selected_ring()))
            .child(label)
        };
        let paragraph = col()
            .gap(px(8.))
            .child(
                row()
                    .w_full()
                    .gap(px(6.))
                    .child(row().flex_1().min_w_0().gap(px(3.)).children(
                        alignment.map(|button| button.flex_1().min_w_0().h(px(32.)).px_0()),
                    ))
                    .child(
                        row()
                            .flex_none()
                            .gap(px(3.))
                            .child(indent_btn(
                                "word-format-outdent",
                                "Decrease indent",
                                "indent-decrease",
                                "para.outdent",
                            ))
                            .child(indent_btn(
                                "word-format-indent",
                                "Increase indent",
                                "indent-increase",
                                "para.indent",
                            )),
                    ),
            )
            .child(
                row()
                    .w_full()
                    .gap(px(6.))
                    .child(
                        col()
                            .flex_1()
                            .min_w_0()
                            .gap(px(4.))
                            .child(field_label("Lists"))
                            .child(
                                row()
                                    .w_full()
                                    .gap(px(4.))
                                    .child(toggle_btn(
                                        "word-format-bullets",
                                        "Bulleted list",
                                        "list",
                                        "para.bullets",
                                        bullets == Some(true),
                                    ))
                                    .child(toggle_btn(
                                        "word-format-numbering",
                                        "Numbered list",
                                        "list-ordered",
                                        "para.numbering",
                                        bullets == Some(false),
                                    )),
                            ),
                    )
                    .child(
                        col()
                            .flex_1()
                            .min_w_0()
                            .gap(px(4.))
                            .child(field_label("Direction"))
                            .child(
                                row()
                                    .w_full()
                                    .gap(px(4.))
                                    .debug_selector(|| "word-format-direction".into())
                                    .child(direction_btn("word-format-ltr", "LTR", false))
                                    .child(direction_btn("word-format-rtl", "RTL", true)),
                            ),
                    ),
            )
            .children(spacing_fields)
            .child(picker_pair([
                palette.panel_swatch(ColorTool::Shading { panel: true }),
                toolbar::panel_borders_button(id, tab, selected_para.borders, c, cx),
            ]));
        let pagination_custom = usize::from(para.keep_next)
            + usize::from(para.keep_lines)
            + usize::from(!para.widow_control)
            + usize::from(para.page_break_before);
        let pagination_summary = if pagination_custom == 0 {
            "Defaults".to_string()
        } else {
            format!("{pagination_custom} custom")
        };
        let pagination = col().children(
            [
                ("Keep with next", "para.keepNext", para.keep_next),
                ("Keep lines together", "para.keepLines", para.keep_lines),
                (
                    "Widow & orphan control",
                    "para.widowControl",
                    para.widow_control,
                ),
                (
                    "Page break before",
                    "para.pageBreakBefore",
                    para.page_break_before,
                ),
            ]
            .map(|(label, command, checked)| {
                ::ui::Checkbox::new(
                    command,
                    label,
                    checked,
                    cx.listener(move |this, value: &bool, w, cx| {
                        cx.stop_propagation();
                        this.run_word(command, json!({"value":value}), w, cx);
                    }),
                )
                .enabled(self.word_command_enabled(command))
                .h(px(32.))
                .w_full()
            }),
        );
        crate::ui::section_list()
            .text_size(px(13.))
            .child(style_row)
            .child(section(
                "word-format-character",
                "Character",
                None,
                character,
            ))
            .child(section(
                "word-format-paragraph",
                "Paragraph",
                None,
                paragraph,
            ))
            .child(section(
                "word-format-pagination",
                "Pagination",
                Some(pagination_summary),
                pagination,
            ))
    }

    fn word_properties(
        &self,
        tab: &WordTab,
        layout: &skaf_docs::layout::DocLayout,
        c: ::ui::Colors,
        w: &Window,
        cx: &Context<Self>,
    ) -> Div {
        let property = |label: &'static str, value: String| {
            row()
                .items_center()
                .justify_between()
                .gap(px(8.))
                .child(
                    div()
                        .flex_none()
                        .text_size(px(12.))
                        .text_color(c.muted)
                        .child(label),
                )
                .child(div().min_w_0().text_right().child(value))
        };
        let document = col()
            .gap(px(6.))
            .child(
                col()
                    .gap(px(2.))
                    .child(
                        div()
                            .text_size(px(12.))
                            .text_color(c.muted)
                            .child("File name"),
                    )
                    .child(
                        div()
                            .min_w_0()
                            .font_weight(FontWeight::MEDIUM)
                            .child(tab.name.clone()),
                    ),
            )
            .child(self.word_author_property(tab, c, w, cx))
            .child(property("Pages", layout.pages.len().to_string()));
        crate::ui::section_list()
            .text_size(px(13.))
            .child(tab.property_group("word-properties-document", "Document", document, cx))
            .when_some(
                word_section(&tab.session, tab.viewport.view.page, layout),
                |panel, section| {
                    let units = tab.session.units();
                    let unit = match units.suffix().trim() {
                        "\"" => "in",
                        suffix => suffix,
                    };
                    let dimensions = format!(
                        "{} × {} {unit}",
                        units.number(section.page_w, '.'),
                        units.number(section.page_h, '.'),
                    );
                    let orientation = if section.landscape {
                        "Landscape"
                    } else {
                        "Portrait"
                    };
                    let page = col()
                        .gap(px(6.))
                        .child(property("Dimensions", dimensions))
                        .child(property("Orientation", orientation.into()));
                    panel.child(tab.property_group(
                        "word-properties-page",
                        "Current page",
                        page,
                        cx,
                    ))
                },
            )
    }

    fn finish_word_author(&mut self, apply: bool, w: &mut Window, cx: &mut Context<Self>) {
        let Some(tab) = self
            .word_mut()
            .filter(|tab| tab.inspector && tab.panel == Properties)
        else {
            return;
        };
        let Some(input) = tab.fields.author_input.take() else {
            return;
        };
        let value = input.read(cx).value();
        let author = value.trim();
        if apply && tab.can_edit_author() && author != tab.session.doc.core.creator {
            self.run_word(EDIT_AUTHOR, json!({"author": author}), w, cx);
        } else {
            w.focus(self.focus(), cx);
            cx.notify();
        }
    }

    fn word_choice(
        &self,
        id: &'static str,
        label: &'static str,
        current: String,
        command: &'static str,
        choices: Vec<(String, Value, bool)>,
        cx: &Context<Self>,
    ) -> impl IntoElement {
        self.word_choice_menu(
            word_choice_button(id, label, current),
            label,
            command,
            move |_, _| {
                choices
                    .iter()
                    .map(|(label, params, checked)| {
                        (
                            PopupMenuItem::new(label.clone()).checked(*checked),
                            params.clone(),
                        )
                    })
                    .collect()
            },
            cx,
        )
    }

    fn word_choice_menu(
        &self,
        trigger: Button,
        label: &'static str,
        command: &'static str,
        items: impl Fn(&mut Window, &mut Context<PopupMenu>) -> Vec<(PopupMenuItem, Value)> + 'static,
        cx: &Context<Self>,
    ) -> impl IntoElement {
        self.word_choice_menu_at(trigger, (label, gpui::Anchor::TopRight), command, items, cx)
    }

    fn word_choice_menu_at(
        &self,
        trigger: Button,
        (label, anchor): (&'static str, gpui::Anchor),
        command: &'static str,
        items: impl Fn(&mut Window, &mut Context<PopupMenu>) -> Vec<(PopupMenuItem, Value)> + 'static,
        cx: &Context<Self>,
    ) -> impl IntoElement {
        let weak = cx.weak_entity();
        let tab_id = self.active_word();
        trigger
            .enabled(self.word_command_enabled(command))
            .choice_menu(move |menu, window, cx| {
                let items = items(window, cx);
                let mut menu = menu
                    .accessibility_label(label)
                    .max_h(px(300.))
                    .scrollable(items.len() > 1);
                for (item, params) in items {
                    let weak = weak.clone();
                    menu = menu.item(item.on_click(move |_, w, cx| {
                        _ = weak.update(cx, |this, cx| {
                            if this.active_word() == tab_id {
                                this.run_word(command, params.clone(), w, cx);
                            }
                        });
                    }));
                }
                menu
            })
            .anchor(anchor)
    }
}
impl<T: crate::Host> WordInspectorFormattingExt for T {}

trait WordInspectorFormattingLocal: crate::Host {
    fn word_author_property(
        &self,
        tab: &WordTab,
        c: ::ui::Colors,
        w: &Window,
        cx: &Context<Self>,
    ) -> Div {
        let id = self.active_word();
        let action_size = px(if w.last_input_was_touch() { 32. } else { 26. });
        let label = div().text_size(px(12.)).text_color(c.muted).child("Author");
        if let Some(input) = &tab.fields.author_input
            && tab.can_edit_author()
        {
            let button = |key, title, glyph, apply| {
                action_button(
                    key,
                    title,
                    cx.listener(move |editor, _, w, cx| {
                        if editor.active_word() == id {
                            editor.finish_word_author(apply, w, cx);
                        }
                    }),
                )
                .size(action_size)
                .tip(title)
                .reveal_on_focus(&tab.inspector_scroll)
                .child(::ui::icon(glyph, 14.))
            };
            return col().min_w_0().gap(px(4.)).child(label).child(
                row()
                    .items_center()
                    .gap(px(4.))
                    .child(
                        ::ui::compact_field(input, |i| {
                            input_height(i.aria_label("Author"), px(32.))
                        })
                        .flex_1()
                        .p_0()
                        .debug_selector(|| "word-properties-author-input".into()),
                    )
                    .child(button(
                        "word-properties-author-cancel",
                        "Cancel author edit",
                        "x",
                        false,
                    ))
                    .child(
                        button(
                            "word-properties-author-apply",
                            "Apply author",
                            "check",
                            true,
                        )
                        .outline(),
                    ),
            );
        }
        let author = &tab.session.doc.core.creator;
        let value = if author.is_empty() {
            "No author"
        } else {
            author
        };
        row()
            .items_center()
            .gap(px(8.))
            .child(label.flex_none())
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .text_right()
                    .when(author.is_empty(), |d| d.text_color(c.muted))
                    .child(value.to_owned()),
            )
            .when(tab.can_edit_author(), |row| {
                row.child(
                    action_button(
                        "word-properties-author-edit",
                        "Edit author",
                        cx.listener(move |editor, _, w, cx| {
                            if editor.active_word() == id {
                                editor.start_word_author(w, cx);
                            }
                        }),
                    )
                    .size(action_size)
                    .tip("Edit author")
                    .reveal_on_focus(&tab.inspector_scroll)
                    .child(::ui::icon("pencil", 13.)),
                )
            })
    }

    fn start_word_author(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let Some(tab) = self
            .word_mut()
            .filter(|tab| tab.inspector && tab.panel == Properties && tab.can_edit_author())
        else {
            return;
        };
        let author = tab.session.doc.core.creator.clone();
        let input = cx.new(|cx| {
            InputState::new(w, cx)
                .placeholder("Enter a name")
                .default_value(author)
        });
        cx.subscribe_in(&input, w, |editor, input, event, w, cx| {
            if matches!(event, InputEvent::PressEnter { .. })
                && editor
                    .word()
                    .and_then(|tab| tab.fields.author_input.as_ref())
                    == Some(input)
            {
                editor.finish_word_author(true, w, cx);
            }
        })
        .detach();
        w.focus(&input.focus_handle(cx), cx);
        input.update(cx, |state, cx| state.select_all(w, cx));
        tab.fields.author_input = Some(input);
        cx.notify();
    }
}
impl<T: crate::Host> WordInspectorFormattingLocal for T {}

pub(super) fn word_section<'a>(
    session: &'a WordSession,
    page: usize,
    layout: &skaf_docs::layout::DocLayout,
) -> Option<&'a skaf_docs::doc::SectionProps> {
    let index = layout
        .caret_on(&session.sel.drag.end, session.page_hint)
        .and_then(|caret| layout.pages.get(caret.page))
        .or_else(|| layout.pages.get(page))?
        .section;
    session
        .doc
        .sections()
        .get(index)
        .map(|&(_, section)| section)
}
