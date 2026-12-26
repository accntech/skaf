//! Header, footer and page-number properties.
use super::*;
use skaf_docs::{doc::StoryRef, layout::HfSlot};

impl Editor {
    pub(super) fn header_panel(
        &self,
        tab: &WordTab,
        layout: &skaf_docs::layout::DocLayout,
        cx: &Context<Self>,
    ) -> Div {
        let session = &tab.session;
        let page = session.page_hint.min(layout.pages.len().saturating_sub(1));
        let Some(sheet) = layout.pages.get(page) else {
            return div();
        };
        let sections = session.doc.sections();
        let Some(&(_, section)) = sections.get(sheet.section) else {
            return div();
        };
        let scope = match sheet.hf_slot {
            HfSlot::First => "First page",
            HfSlot::Even => "Even pages",
            HfSlot::Default if session.doc.settings.even_odd_headers => "Odd pages",
            HfSlot::Default if section.title_page => "After first page",
            HfSlot::Default => "All pages",
        };
        let current = tab.drawing_host(layout);
        let region = |top: bool| {
            let (label, command, remove, remove_command, story) = if top {
                (
                    "Edit header",
                    "insert.editHeader",
                    "Remove header",
                    "insert.removeHeader",
                    sheet.header_story,
                )
            } else {
                (
                    "Edit footer",
                    "insert.editFooter",
                    "Remove footer",
                    "insert.removeFooter",
                    sheet.footer_story,
                )
            };
            let selected = story.map(StoryRef::part) == Some(current);
            let glyph = ::ui::icon("panel-bottom", 16.);
            let glyph = if top {
                glyph.rotate(gpui::radians(std::f32::consts::PI))
            } else {
                glyph
            };
            let edit = action_button(
                (ElementId::from("word-tool"), label),
                label,
                cx.listener(move |editor, _, w, cx| {
                    editor.run_word(command, json!({"page":page}), w, cx);
                }),
            )
            .outline()
            .enabled(tab.command_enabled(command))
            .flex_1()
            .min_w_0()
            .selected(selected)
            .h(px(32.))
            .gap(px(7.))
            .child(glyph)
            .child(label);
            let can_remove = selected || sheet.has_header_footer_content(top);
            row().gap(px(6.)).child(edit).child(
                action_button(
                    (ElementId::from("word-tool"), remove),
                    remove,
                    cx.listener(move |editor, _, w, cx| {
                        editor.run_word(remove_command, json!({"page":page}), w, cx);
                    }),
                )
                .enabled(can_remove && tab.command_enabled(remove_command))
                .danger_on_hover()
                .h(px(32.))
                .px(px(7.))
                .tip(remove)
                .child("Remove"),
            )
        };
        let caption = |text: SharedString| {
            div()
                .text_size(px(12.))
                .text_color(self.colors().muted)
                .child(text)
        };
        let edit = col()
            .gap(px(6.))
            .child(caption(
                format!("Section {} · {scope}", sheet.section + 1).into(),
            ))
            .child(region(true))
            .child(region(false))
            .child(caption(if session.in_header_footer() {
                "Double-click the body or press Esc to finish.".into()
            } else {
                "Double-click the top or bottom margin to edit.".into()
            }));
        let option = |id, label, command, checked| {
            ::ui::Checkbox::new(
                id,
                label,
                checked,
                cx.listener(move |editor, checked: &bool, w, cx| {
                    editor.run_word(command, json!({"value":*checked}), w, cx);
                }),
            )
            .enabled(tab.command_enabled(command))
            .h(px(32.))
            .text_size(px(13.))
        };
        let options = col()
            .child(option(
                "word-header-first",
                "Different first page",
                "layout.differentFirstPage",
                section.title_page,
            ))
            .child(option(
                "word-header-even",
                "Different odd & even pages",
                "layout.differentOddEven",
                session.doc.settings.even_odd_headers,
            ));
        crate::ui::section_list()
            .child(tab.property_group("word-header-edit", "Page regions", edit, cx))
            .child(tab.property_group("word-header-options", "Options", options, cx))
    }

    pub(super) fn page_numbers_panel(&self, tab: &WordTab, c: Colors, cx: &Context<Self>) -> Div {
        let totals = tab.page_totals;
        let enabled = tab.command_enabled("insert.pageNumber");
        let format = row().gap(px(6.)).children(
            [
                (false, "Number only", "1"),
                (true, "Page number and total", "Page 1 of 3"),
            ]
            .map(|(total, label, sample)| {
                action_button(
                    ("word-number-format", usize::from(total)),
                    label,
                    cx.listener(move |editor, _, _, cx| {
                        if let Some(tab) = editor.word_mut() {
                            tab.page_totals = total;
                            cx.notify();
                        }
                    }),
                )
                .tip(label)
                .outline()
                .selected(totals == total)
                .enabled(enabled)
                .when(totals == total, |b| {
                    b.child(::ui::surface::outline(::ui::surface::CONTROL, px(1.), c.fg))
                })
                .flex_1()
                .min_w_0()
                .h(px(32.))
                .child(sample)
            }),
        );
        let positions = |label: &'static str, position: &'static str| {
            col()
                .gap(px(5.))
                .child(div().text_size(px(12.)).text_color(c.muted).child(label))
                .child(
                    row().gap(px(6.)).children(
                        [
                            ("left", "text-align-start"),
                            ("center", "text-align-center"),
                            ("right", "text-align-end"),
                        ]
                        .map(|(align, symbol)| {
                            let tip = format!("Insert at {label}, aligned {align}");
                            action_button(
                                SharedString::from(format!("word-number-{position}-{align}")),
                                tip.clone(),
                                cx.listener(move |editor, _, w, cx| {
                                    let mut params = json!({"position":position,"align":align});
                                    if totals {
                                        params["format"] = json!("x of y");
                                    }
                                    editor.run_word("insert.pageNumber", params, w, cx);
                                }),
                            )
                            .enabled(enabled)
                            .outline()
                            .tip(tip)
                            .flex_1()
                            .min_w_0()
                            .h(px(32.))
                            .child(::ui::icon(symbol, 16.))
                        }),
                    ),
                )
        };
        let placement = col()
            .gap(px(10.))
            .child(positions("Top of page", "top"))
            .child(positions("Bottom of page", "bottom"));
        let quick = col().child(
            self.word_tool(
                "Insert at cursor",
                "insert.pageNumber",
                json!({"position":"current"}),
                cx,
            )
            .outline()
            .tip("Insert the page number at the cursor without a total"),
        );
        crate::ui::section_list()
            .child(tab.property_group("word-number-style", "Format", format, cx))
            .child(tab.property_group("word-number-position", "Insert page number", placement, cx))
            .child(tab.property_group("word-number-actions", "Quick actions", quick, cx))
    }
}
