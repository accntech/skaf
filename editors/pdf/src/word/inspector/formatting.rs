//! Paragraph formatting and section settings.
use super::*;
use gpui_component::{
    Side,
    menu::{DropdownMenu as _, PopupMenu, PopupMenuItem},
};

pub(super) fn word_choice_button(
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
        .child(ui::icon("chevron-down", 13.))
}

impl Editor {
    pub(super) fn word_format_controls(
        &self,
        tab: &WordTab,
        layout: &skaf_docs::layout::DocLayout,
        compact: bool,
        c: ui::Colors,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let session = &tab.session;
        let para = layout
            .para_props_at(&session.sel.focus, session.page_hint)
            .cloned()
            .unwrap_or_else(|| session.doc.styles.resolve_para(&Default::default()));
        let chr = session
            .doc
            .styles
            .resolve_char(Some(&para.style), &session.caret_props());
        let toggle = |label, id, value: bool| {
            self.word_tool(label, id, json!({"value": !value}), cx)
                .selected(value)
        };
        let font = section("Font", c)
            .when(compact, |font| {
                let face = self.word_choice(
                    "word-format-font",
                    "Font family",
                    chr.font.clone(),
                    "format.font",
                    [
                        "Aptos",
                        "Arial",
                        "Calibri",
                        "Georgia",
                        "Helvetica",
                        "Times New Roman",
                        "Verdana",
                    ]
                    .into_iter()
                    .map(|font| (font.into(), json!({"name":font}), font == chr.font))
                    .collect(),
                    cx,
                );
                let size = self.word_choice(
                    "word-format-size",
                    "Font size",
                    format!("{} pt", chr.size),
                    "format.size",
                    [8, 9, 10, 11, 12, 14, 16, 18, 20, 24, 28, 32, 36, 48, 72]
                        .into_iter()
                        .map(|pt| {
                            (
                                format!("{pt} pt"),
                                json!({"size":pt}),
                                (pt as f32 - chr.size).abs() < 0.05,
                            )
                        })
                        .collect(),
                    cx,
                );
                font.child(face).child(size)
            })
            .when_some(self.words.active, |font, id| {
                font.child(toolbar::font_actions(id, tab, true, cx))
            })
            .when(compact, |font| {
                font.child(
                    tool_row()
                        .child(toggle("Bold", "format.bold", chr.bold))
                        .child(toggle("Italic", "format.italic", chr.italic))
                        .when_some(self.words.active, |tools, id| {
                            tools.child(toolbar::underline_button(id, tab, chr.underline, true, cx))
                        }),
                )
            });

        let alignment =
            toolbar::alignment_buttons(para.align.visual(para.bidi), |label, id, align| {
                action_button(
                    (ElementId::from("word-format"), id),
                    label,
                    cx.listener(move |this, _, w, cx| {
                        cx.stop_propagation();
                        this.run_word("para.align", json!({"value":align}), w, cx);
                    }),
                )
                .enabled(self.word_command_enabled("para.align"))
            });
        let direction = self.word_choice(
            "word-format-direction",
            "Text direction",
            if para.bidi {
                "Right to left"
            } else {
                "Left to right"
            }
            .into(),
            "para.rtl",
            vec![
                ("Left to right".into(), json!({"value": false}), !para.bidi),
                ("Right to left".into(), json!({"value": true}), para.bidi),
            ],
            cx,
        );
        let paragraph = section("Paragraph", c)
            .gap(px(8.))
            .child(
                row()
                    .gap(px(4.))
                    .children(alignment.map(|button| button.flex_1()))
                    .when_some(self.words.active, |tools, id| {
                        let paragraph = skaf_docs::selection_para(session);
                        let palette = font_color::Palette::new(id, tab, &chr, &paragraph, c, cx);
                        tools.children(toolbar::paragraph_buttons(palette, &paragraph, true))
                    }),
            )
            .child(
                row()
                    .justify_between()
                    .gap(px(8.))
                    .child("Text direction")
                    .child(direction),
            )
            .when_some(tab.paragraph_inputs.as_ref(), |panel, inputs| {
                panel.child(inputs.rows(self, &para, w, cx))
            });

        let pagination = section("Pagination", c).gap_0().children(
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
                ui::Checkbox::new(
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
        col().child(font).child(paragraph).child(pagination)
    }

    pub(super) fn word_layout_controls(
        &self,
        tab: &WordTab,
        layout: &skaf_docs::layout::DocLayout,
        c: ui::Colors,
        cx: &Context<Self>,
    ) -> Div {
        let Some(sec) = word_section(tab, layout) else {
            return div();
        };
        let (page_w, page_h) = (sec.page_w.min(sec.page_h), sec.page_w.max(sec.page_h));
        let presets = [
            ("Letter", 612., 792.),
            ("Legal", 612., 1008.),
            ("A4", 595.28, 841.89),
        ];
        let match_size = |w: f32, h: f32| (page_w - w).abs() < 1. && (page_h - h).abs() < 1.;
        let size = presets
            .into_iter()
            .find(|&(_, w, h)| match_size(w, h))
            .map(|(n, _, _)| n);
        let preset_is = |v: f32| {
            [
                sec.margin_top,
                sec.margin_bottom,
                sec.margin_left,
                sec.margin_right,
            ]
            .into_iter()
            .all(|p| (p - v).abs() < 0.1)
        };
        let margin_values = &[0., 18., 36., 54., 72., 90., 108., 144.];
        col()
            .child(
                section("Paper size", c).child(
                    self.word_choice(
                        "word-layout-size",
                        "Paper size",
                        size.unwrap_or("Custom").into(),
                        "layout.size",
                        presets
                            .into_iter()
                            .map(|(name, w, h)| {
                                (name.into(), json!({"name":name}), match_size(w, h))
                            })
                            .collect(),
                        cx,
                    ),
                ),
            )
            .child(
                section("Orientation", c).child(
                    tool_row()
                        .child(
                            self.word_tool(
                                "Portrait",
                                "layout.orientation",
                                json!({"value":"portrait"}),
                                cx,
                            )
                            .selected(!sec.landscape),
                        )
                        .child(
                            self.word_tool(
                                "Landscape",
                                "layout.orientation",
                                json!({"value":"landscape"}),
                                cx,
                            )
                            .selected(sec.landscape),
                        ),
                ),
            )
            .child(
                section("Margins", c)
                    .child(
                        tool_row()
                            .child(
                                self.word_tool(
                                    "Normal",
                                    "layout.margins",
                                    json!({"preset":"normal"}),
                                    cx,
                                )
                                .selected(preset_is(72.)),
                            )
                            .child(
                                self.word_tool(
                                    "Narrow",
                                    "layout.margins",
                                    json!({"preset":"narrow"}),
                                    cx,
                                )
                                .selected(preset_is(36.)),
                            ),
                    )
                    .children(
                        [
                            ("word-layout-margin-top", "Top", "top", sec.margin_top),
                            (
                                "word-layout-margin-bottom",
                                "Bottom",
                                "bottom",
                                sec.margin_bottom,
                            ),
                            ("word-layout-margin-left", "Left", "left", sec.margin_left),
                            (
                                "word-layout-margin-right",
                                "Right",
                                "right",
                                sec.margin_right,
                            ),
                        ]
                        .into_iter()
                        .map(|(id, label, key, value)| {
                            row().gap(px(8.)).child(div().flex_1().child(label)).child(
                                self.word_number(
                                    (id, label),
                                    ("layout.margins", key),
                                    value,
                                    margin_values,
                                    "in",
                                    cx,
                                ),
                            )
                        }),
                    ),
            )
    }

    pub(super) fn word_properties(
        &self,
        tab: &WordTab,
        layout: &skaf_docs::layout::DocLayout,
        c: ui::Colors,
    ) -> Div {
        let name = tab.name.clone();
        let page_count = layout.pages.len();
        section("Document", c)
            .child(div().font_weight(FontWeight::MEDIUM).child(name))
            .child(div().text_color(c.muted).child(format!(
                "{page_count} {}",
                if page_count == 1 { "page" } else { "pages" }
            )))
            .when_some(word_section(tab, layout), |s, sec| {
                s.child(div().text_color(c.muted).child(format!(
                    "{:.2} × {:.2} in · {}",
                    sec.page_w / 72.,
                    sec.page_h / 72.,
                    if sec.landscape {
                        "Landscape"
                    } else {
                        "Portrait"
                    },
                )))
            })
    }

    fn word_number(
        &self,
        (id, label): (&'static str, &'static str),
        (command, key): (&'static str, &'static str),
        value: f32,
        options: &[f32],
        unit: &'static str,
        cx: &Context<Self>,
    ) -> impl IntoElement {
        let display = |v: f32| {
            if unit == "in" {
                format!("{:.2} in", v / 72.)
            } else {
                format!("{v} pt")
            }
        };
        self.word_choice(
            id,
            label,
            display(value),
            command,
            options
                .iter()
                .map(|&v| (display(v), json!({(key):v}), (v - value).abs() < 0.1))
                .collect(),
            cx,
        )
    }

    pub(super) fn word_choice(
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
            (label, Side::Left),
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

    pub(super) fn word_choice_menu(
        &self,
        trigger: Button,
        (label, check_side): (&'static str, Side),
        command: &'static str,
        items: impl Fn(&mut Window, &mut Context<PopupMenu>) -> Vec<(PopupMenuItem, Value)> + 'static,
        cx: &Context<Self>,
    ) -> impl IntoElement {
        let weak = cx.weak_entity();
        let tab_id = self.words.active;
        trigger
            .enabled(self.word_command_enabled(command))
            .dropdown_menu(move |menu, window, cx| {
                let items = items(window, cx);
                let mut menu = menu
                    .accessibility_label(label)
                    .check_side(check_side)
                    .max_h(px(300.))
                    .scrollable(items.len() > 1);
                for (item, params) in items {
                    let weak = weak.clone();
                    menu = menu.item(item.on_click(move |_, w, cx| {
                        _ = weak.update(cx, |this, cx| {
                            if this.words.active == tab_id {
                                this.run_word(command, params.clone(), w, cx);
                            }
                        });
                    }));
                }
                menu
            })
    }
}

fn word_section<'a>(
    tab: &'a WordTab,
    layout: &skaf_docs::layout::DocLayout,
) -> Option<&'a skaf_docs::doc::SectionProps> {
    let session = &tab.session;
    let index = layout
        .caret_on(&session.sel.focus, session.page_hint)
        .and_then(|caret| layout.pages.get(caret.page))
        .or_else(|| layout.pages.get(tab.view.page))?
        .section;
    session
        .doc
        .sections()
        .get(index)
        .map(|&(_, section)| section)
}
