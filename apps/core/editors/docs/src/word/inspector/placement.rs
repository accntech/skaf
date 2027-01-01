//! Header, footer and page-number properties.
use super::*;
use ::ui::{NumberControl, surface::SurfaceExt as _};
use skaf_docs::{
    doc::{Align, InlineObject, PartKind, StoryRef, section::NumFormat},
    layout::HfSlot,
};

const DEFAULT_CUSTOM_TEMPLATE: &str = "Page {page} / {total}";

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
enum PageNumberTemplate {
    #[default]
    Plain,
    Dashed,
    Page,
    NumberOfTotal,
    BoldPageOfTotal,
    Custom,
}

#[derive(Default)]
pub(in crate::word) struct PageNumbers {
    template: PageNumberTemplate,
    preset: PageNumberTemplate,
    custom_input: Option<Entity<InputState>>,
    start_input: Option<Entity<InputState>>,
    start_custom: bool,
    sync_target: Option<(u64, usize)>,
}

fn number_format_sample(format: NumFormat) -> String {
    let first = format.format(1);
    if first.is_empty() {
        return "1, 2, 3".into();
    }
    format!("{first}, {}, {}", format.format(2), format.format(3))
}

fn render_custom_sample(template: &str, page: &str, total: &str) -> String {
    let mut out = String::with_capacity(template.len());
    let mut rest = template;
    let mut scan = 0usize;
    while scan < rest.len() {
        let Some(offset) = rest[scan..].find('{') else {
            break;
        };
        let brace = scan + offset;
        let tail = &rest[brace..];
        let replacement = if tail.len() >= 6 && tail[..6].eq_ignore_ascii_case("{page}") {
            Some((6, page))
        } else if tail.len() >= 7 && tail[..7].eq_ignore_ascii_case("{total}") {
            Some((7, total))
        } else {
            None
        };
        if let Some((len, value)) = replacement {
            out.push_str(&rest[..brace]);
            out.push_str(value);
            rest = &rest[brace + len..];
            scan = 0;
        } else {
            scan = brace + 1;
        }
    }
    out.push_str(rest);
    out
}

fn is_page_field(object: &InlineObject) -> bool {
    match object {
        InlineObject::Field { instr, .. } | InlineObject::FieldStart { instr, .. } => instr
            .split_whitespace()
            .next()
            .is_some_and(|code| code.eq_ignore_ascii_case("PAGE")),
        _ => false,
    }
}

fn story_page_number_align(doc: &WordDocument, story_id: Option<u32>) -> Option<Option<Align>> {
    let blocks = doc.story(StoryRef::part(story_id?))?;
    for block in blocks {
        if let Some(para) = block.as_para()
            && para.objects.iter().any(is_page_field)
        {
            return Some(para.props.align);
        }
    }
    None
}

pub(in crate::word) trait WordInspectorPlacementExt: crate::Host {
    fn sync_page_numbers(
        &mut self,
        layout: &skaf_docs::layout::DocLayout,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(tab) = self.word_mut() else { return };
        if tab.panel != DocsPanel::Numbers || !tab.inspector {
            tab.fields.page_numbers.sync_target = None;
            return;
        }
        let rev = tab.session.rev();
        let page = tab
            .session
            .page_hint
            .min(layout.pages.len().saturating_sub(1));
        let section_index = layout.pages.get(page).map_or(0, |sheet| sheet.section);
        let section_start = tab
            .session
            .doc
            .sections()
            .get(section_index)
            .and_then(|&(_, sec)| sec.page_num_start);

        if tab.fields.page_numbers.custom_input.is_none() {
            let input = cx.new(|cx| {
                InputState::new(w, cx)
                    .default_value(DEFAULT_CUSTOM_TEMPLATE)
                    .placeholder(DEFAULT_CUSTOM_TEMPLATE)
            });
            cx.subscribe(&input, |_, _, event: &InputEvent, cx| {
                if matches!(event, InputEvent::Change) {
                    cx.notify();
                }
            })
            .detach();
            tab.fields.page_numbers.custom_input = Some(input);
        }

        if tab.fields.page_numbers.start_input.is_none() {
            let initial = section_start.unwrap_or(1).to_string();
            let input = cx.new(|cx| InputState::new(w, cx).default_value(initial));
            cx.subscribe_in(
                &input,
                w,
                |editor, field, event: &InputEvent, w, cx| match event {
                    InputEvent::PressEnter { .. } | InputEvent::Blur => {
                        let raw = field.read(cx).value().trim().to_owned();
                        if let Ok(n) = raw.parse::<u32>()
                            && n >= 1
                        {
                            editor.run_word(
                                "layout.pageNumberFormat",
                                json!({ "start": n }),
                                w,
                                cx,
                            );
                        }
                    }
                    InputEvent::Change => cx.notify(),
                    _ => {}
                },
            )
            .detach();
            tab.fields.page_numbers.start_input = Some(input);
        }

        let target = (rev, section_index);
        if tab.fields.page_numbers.sync_target != Some(target) {
            tab.fields.page_numbers.start_custom = section_start.is_some();
            if let Some(start_input) = &tab.fields.page_numbers.start_input
                && !start_input.read(cx).has_selection_focus(w, cx)
            {
                let displayed = section_start.unwrap_or(1).to_string();
                if start_input.read(cx).value().as_str() != displayed {
                    start_input.update(cx, |state, cx| state.set_value(displayed, w, cx));
                }
            }
            tab.fields.page_numbers.sync_target = Some(target);
        }
    }

    fn header_edit_bar(
        &self,
        tab: &WordTab,
        layout: &skaf_docs::layout::DocLayout,
        c: Colors,
        cx: &Context<Self>,
    ) -> Div {
        let kind = match tab.drawing_host(layout) {
            StoryRef(Some(id)) => tab.session.doc.parts.get(&id).map(|part| part.kind),
            StoryRef(None) => None,
        };
        let editing_header = kind == Some(PartKind::Header);
        let label = match kind {
            Some(PartKind::Header) => "Editing header",
            Some(PartKind::Footer) => "Editing footer",
            _ => "Editing header & footer",
        };
        let glyph = ::ui::icon("panel-bottom", 16.);
        let glyph = if editing_header {
            glyph.rotate(gpui::radians(std::f32::consts::PI))
        } else {
            glyph
        };
        row()
            .flex_none()
            .items_center()
            .mx(px(15.))
            .pb(px(8.))
            .mb(px(2.))
            .border_b_1()
            .border_color(c.line)
            .gap(px(7.))
            .text_size(px(13.))
            .child(glyph)
            .child(div().flex_1().min_w_0().truncate().child(label))
            .child(
                action_button(
                    (ElementId::from("word-tool"), "Close header and footer"),
                    "Close header and footer",
                    cx.listener(|editor, _, w, cx| {
                        editor.run_word("insert.closeHeader", json!({}), w, cx);
                    }),
                )
                .outline()
                .enabled(tab.command_enabled("insert.closeHeader"))
                .h(px(32.))
                .px(px(12.))
                .tip("Return to document body (Esc)")
                .text_color(c.fg)
                .child("Done"),
            )
    }

    fn header_panel(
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
        let c = self.colors();
        let region = |top: bool| {
            let (id, add_label, edit_label, command, remove, remove_command, story) = if top {
                (
                    "Edit header",
                    "Add header",
                    "Edit header",
                    "insert.editHeader",
                    "Remove header",
                    "insert.removeHeader",
                    sheet.header_story,
                )
            } else {
                (
                    "Edit footer",
                    "Add footer",
                    "Edit footer",
                    "insert.editFooter",
                    "Remove footer",
                    "insert.removeFooter",
                    sheet.footer_story,
                )
            };
            let selected = story.map(StoryRef::part) == Some(current);
            let can_remove = selected || sheet.has_header_footer_content(top);
            let label = if can_remove { edit_label } else { add_label };
            let glyph = ::ui::icon("panel-bottom", 16.);
            let glyph = if top {
                glyph.rotate(gpui::radians(std::f32::consts::PI))
            } else {
                glyph
            };
            let edit = action_button(
                (ElementId::from("word-tool"), id),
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
            .px(px(10.))
            .gap(px(7.))
            .justify_start()
            .child(glyph)
            .child(div().min_w_0().truncate().child(label));
            row().gap(px(6.)).child(edit).when(can_remove, |r| {
                r.child(
                    action_button(
                        (ElementId::from("word-tool"), remove),
                        remove,
                        cx.listener(move |editor, _, w, cx| {
                            editor.run_word(remove_command, json!({"page":page}), w, cx);
                        }),
                    )
                    .enabled(tab.command_enabled(remove_command))
                    .text_color(c.muted)
                    .outline()
                    .danger_on_hover()
                    .tool_icon("trash", remove),
                )
            })
        };
        let caption = |text: SharedString| div().text_size(px(12.)).text_color(c.muted).child(text);
        let edit = col()
            .gap(px(6.))
            .child(caption(
                format!("Section {} · {scope}", sheet.section + 1).into(),
            ))
            .child(region(true))
            .child(region(false))
            .child(
                caption(if session.in_header_footer() {
                    "Double-click the body or press Esc to finish.".into()
                } else {
                    "Double-click the top or bottom margin to edit.".into()
                })
                .pt(px(2.))
                .opacity(0.85),
            );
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

    fn page_numbers_panel(
        &self,
        tab: &WordTab,
        layout: &skaf_docs::layout::DocLayout,
        c: Colors,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let session = &tab.session;
        let page = session.page_hint.min(layout.pages.len().saturating_sub(1));
        let sheet = layout.pages.get(page);
        let sections = session.doc.sections();
        let section = sheet
            .and_then(|s| sections.get(s.section))
            .map(|&(_, sec)| sec)
            .unwrap_or(&session.doc.last_section);
        let section_index = sheet.map_or(0, |s| s.section);
        let inherited_story = |header: bool, slot: HfSlot| -> Option<u32> {
            let upto = sections.len().min(section_index.saturating_add(1));
            sections[..upto].iter().rev().find_map(|&(_, sec)| {
                let set = if header { &sec.headers } else { &sec.footers };
                match slot {
                    HfSlot::Default => set.default,
                    HfSlot::First => set.first,
                    HfSlot::Even => set.even,
                }
            })
        };
        let header_align = sheet
            .and_then(|s| story_page_number_align(&session.doc, s.header_story))
            .or_else(|| {
                [HfSlot::Default, HfSlot::First, HfSlot::Even]
                    .into_iter()
                    .find_map(|slot| {
                        story_page_number_align(&session.doc, inherited_story(true, slot))
                    })
            });
        let footer_align = sheet
            .and_then(|s| story_page_number_align(&session.doc, s.footer_story))
            .or_else(|| {
                [HfSlot::Default, HfSlot::First, HfSlot::Even]
                    .into_iter()
                    .find_map(|slot| {
                        story_page_number_align(&session.doc, inherited_story(false, slot))
                    })
            });
        let has_page_numbers = header_align.is_some() || footer_align.is_some();

        let state = &tab.fields.page_numbers;
        let active_tpl = state.template;
        let enabled = tab.command_enabled("insert.pageNumber");
        let num_fmt = section.page_num_format;
        let page_number = sheet.map_or(1, |page| page.number);
        let page_str = {
            let formatted = num_fmt.format(page_number);
            if formatted.is_empty() {
                page_number.to_string()
            } else {
                formatted
            }
        };
        let total_str = layout.pages.len().max(1).to_string();

        let custom_value = state
            .custom_input
            .as_ref()
            .map(|input| input.read(cx).value().to_string())
            .unwrap_or_else(|| DEFAULT_CUSTOM_TEMPLATE.into());
        let custom_invalid = active_tpl == PageNumberTemplate::Custom
            && (custom_value.trim().is_empty() || custom_value.len() > 200);
        let can_insert = enabled && !custom_invalid;

        let tpl_btn =
            |id: &'static str, kind: PageNumberTemplate, tip: &'static str, content: AnyElement| {
                let selected = active_tpl == kind;
                action_button(
                    id,
                    tip,
                    cx.listener(move |editor, _, w, cx| {
                        if let Some(tab) = editor.word_mut() {
                            tab.fields.page_numbers.template = kind;
                            if kind != PageNumberTemplate::Custom {
                                tab.fields.page_numbers.preset = kind;
                            }
                            if kind == PageNumberTemplate::Custom
                                && let Some(input) = &tab.fields.page_numbers.custom_input
                            {
                                w.focus(&input.focus_handle(cx), cx);
                            }
                            cx.notify();
                        }
                    }),
                )
                .debug_selector(move || id.into())
                .tip(tip)
                .selected(selected)
                .enabled(enabled)
                .flex_1()
                .min_w_0()
                .h(px(25.))
                .text_size(px(12.5))
                .child(content)
            };

        let bold_x_of_y = |page: &str, total: &str| {
            row()
                .items_center()
                .justify_center()
                .child("Page ")
                .child(div().font_weight(FontWeight::BOLD).child(page.to_owned()))
                .child(" of ")
                .child(div().font_weight(FontWeight::BOLD).child(total.to_owned()))
                .into_any_element()
        };

        let custom = active_tpl == PageNumberTemplate::Custom;
        let mode_triggers = [
            tpl_btn(
                "word-number-template-presets",
                state.preset,
                "Presets",
                div().child("Presets").into_any_element(),
            ),
            tpl_btn(
                "word-number-template-custom",
                PageNumberTemplate::Custom,
                "Custom template",
                div().child("Custom").into_any_element(),
            ),
        ];

        let paper = |top: bool, align: Align, selected: bool| {
            let align_marker = |line: Div| match align {
                Align::Center => line.justify_center(),
                Align::Right => line.justify_end(),
                _ => line.justify_start(),
            };
            let marker = || {
                align_marker(row().w_full().h(px(3.))).child(
                    div()
                        .w(px(4.))
                        .h(px(2.))
                        .bg(if selected { c.accent } else { c.muted }),
                )
            };
            col()
                .w(px(17.))
                .h(px(22.))
                .border_1()
                .border_color(c.line)
                .bg(c.bg)
                .px(px(2.))
                .py(px(1.))
                .justify_between()
                .child(if top { marker() } else { row().h(px(3.)) })
                .child(
                    col()
                        .gap(px(2.))
                        .children((0..3).map(|_| div().w_full().h(px(1.)).bg(c.fg.alpha(0.22)))),
                )
                .child(if top { row().h(px(3.)) } else { marker() })
        };

        let preset_tile = |id, kind, tip, sample: AnyElement| {
            let selected = active_tpl == kind;
            div().flex_1().min_w_0().child(
                tpl_btn(
                    id,
                    kind,
                    tip,
                    row()
                        .w_full()
                        .min_w_0()
                        .items_center()
                        .gap(px(3.))
                        .child(
                            col()
                                .flex_1()
                                .min_w_0()
                                .gap(px(2.))
                                .border_1()
                                .border_color(c.fg.alpha(0.12))
                                .bg(c.bg)
                                .px(px(3.))
                                .py(px(2.))
                                .child(col().w_full().px(px(5.)).gap(px(2.)).children(
                                    (0..2).map(|_| div().w_full().h(px(1.)).bg(c.fg.alpha(0.10))),
                                ))
                                .child(div().w_full().text_center().child(sample)),
                        )
                        .child(
                            col()
                                .w(px(11.))
                                .h_full()
                                .flex_shrink_0()
                                .when(selected, |slot| slot.child(::ui::icon("check", 11.))),
                        )
                        .into_any_element(),
                )
                .w_full()
                .flex_none()
                .px(px(5.))
                .h(px(38.))
                .text_size(px(11.))
                .outline()
                .selected(selected),
            )
        };
        let presets = div()
            .grid()
            .grid_cols(2)
            .w_full()
            .gap(px(6.))
            .child(preset_tile(
                "word-number-template-plain",
                PageNumberTemplate::Plain,
                "Plain number",
                div().child("1").into_any_element(),
            ))
            .child(preset_tile(
                "word-number-template-dashed",
                PageNumberTemplate::Dashed,
                "Dashed number",
                div().child("- 1 -").into_any_element(),
            ))
            .child(preset_tile(
                "word-number-template-page",
                PageNumberTemplate::Page,
                "Page label and number",
                div().child("Page 1").into_any_element(),
            ))
            .child(preset_tile(
                "word-number-template-1-of-n",
                PageNumberTemplate::NumberOfTotal,
                "Number and total",
                div().child("1 of 8").into_any_element(),
            ))
            .child(preset_tile(
                "word-number-template-x-of-y",
                PageNumberTemplate::BoldPageOfTotal,
                "Page number and total (bold numbers)",
                bold_x_of_y("1", "8"),
            ));

        let template_modes = ::ui::tabs::segmented(
            (
                "word-number-template-modes",
                self.active_word().map_or(0, |id| id.0),
            ),
            "Template mode",
            usize::from(custom),
            mode_triggers,
            c,
            window,
            cx,
        );

        let token_chip = |id: &'static str, label: &'static str, token: &'static str| {
            action_button(
                id,
                format!("Insert {token} token"),
                cx.listener(move |editor, _, w, cx| {
                    if let Some(input) = editor
                        .word()
                        .and_then(|t| t.fields.page_numbers.custom_input.clone())
                    {
                        input.update(cx, |state, cx| {
                            let mut next = state.value().to_string();
                            next.push_str(token);
                            state.set_value(next, w, cx);
                        });
                        w.focus(&input.focus_handle(cx), cx);
                        cx.notify();
                    }
                }),
            )
            .debug_selector(move || id.into())
            .outline()
            .enabled(enabled)
            .h(px(22.))
            .px(px(7.))
            .text_size(px(11.))
            .child(label)
        };

        let custom_sample = render_custom_sample(&custom_value, &page_str, &total_str);
        let template_body = col()
            .gap(px(6.))
            .child(template_modes)
            .when(!custom, |body| body.child(presets))
            .when(custom, |body| {
                body.when_some(state.custom_input.as_ref(), |body, input| {
                    body.child(
                        div()
                            .text_size(px(12.))
                            .text_color(c.muted)
                            .child("Template text"),
                    )
                    .child(
                        field(input, custom_invalid, |i| {
                            input_height(
                                i.aria_label("Custom template")
                                    .disabled(!enabled)
                                    .text_size(px(12.5)),
                                px(32.),
                            )
                        })
                        .mx(px(-::ui::FIELD_GUTTER))
                        .debug_selector(|| "word-number-custom-input".into()),
                    )
                    .child(
                        row()
                            .gap(px(5.))
                            .items_center()
                            .child(token_chip("word-number-token-page", "+ Page", "{page}"))
                            .child(token_chip("word-number-token-total", "+ Total", "{total}")),
                    )
                })
            });
        let preview_text = |text: String| div().min_w_0().truncate().child(text).into_any_element();
        let sample = match active_tpl {
            PageNumberTemplate::Plain => preview_text(page_str.clone()),
            PageNumberTemplate::Dashed => preview_text(format!("- {page_str} -")),
            PageNumberTemplate::Page => preview_text(format!("Page {page_str}")),
            PageNumberTemplate::NumberOfTotal => preview_text(format!("{page_str} of {total_str}")),
            PageNumberTemplate::BoldPageOfTotal => bold_x_of_y(&page_str, &total_str),
            PageNumberTemplate::Custom => preview_text(custom_sample),
        };
        let (preview_top, preview_align) = match (header_align, footer_align) {
            (_, Some(align)) => (false, align.unwrap_or(Align::Left)),
            (Some(align), None) => (true, align.unwrap_or(Align::Left)),
            (None, None) => (false, Align::Center),
        };
        let template_body = template_body.child(
            row()
                .items_center()
                .gap(px(8.))
                .px(px(8.))
                .py(px(5.))
                .text_size(px(12.))
                .squircle(::ui::surface::CONTROL, c.fg.alpha(0.06))
                .when(has_page_numbers, |line| {
                    line.child(paper(preview_top, preview_align, true))
                })
                .child(
                    div()
                        .text_color(c.muted)
                        .child(match (has_page_numbers, preview_top) {
                            (false, _) => "Preview",
                            (true, true) => "Header preview",
                            (true, false) => "Footer preview",
                        }),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .flex()
                        .justify_end()
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(sample),
                ),
        );

        let positions = |label: &'static str, position: &'static str, top: bool| {
            let active_band_align = if top { header_align } else { footer_align };
            row()
                .items_center()
                .justify_between()
                .gap(px(8.))
                .child(div().text_size(px(12.)).text_color(c.muted).child(label))
                .child(
                    row()
                        .flex_shrink_0()
                        .squircle_frame(
                            ::ui::surface::CONTROL,
                            c.controls.background,
                            c.controls.border,
                        )
                        .p(px(1.))
                        .children(
                            [
                                ("left", Align::Left),
                                ("center", Align::Center),
                                ("right", Align::Right),
                            ]
                            .map(|(align, expected_align)| {
                                let active = active_band_align
                                    .is_some_and(|a| a.unwrap_or(Align::Left) == expected_align);
                                let tip = format!("Insert at {label}, aligned {align}");
                                let id =
                                    SharedString::from(format!("word-number-{position}-{align}"));
                                let selector = id.clone();
                                let button = action_button(
                                    id,
                                    tip.clone(),
                                    cx.listener(move |editor, _, w, cx| {
                                        editor.apply_page_number_insert(
                                            position,
                                            Some(align),
                                            w,
                                            cx,
                                        );
                                    }),
                                )
                                .debug_selector(move || selector.to_string())
                                .enabled(can_insert)
                                .selected(active);
                                let radius = ::ui::surface::CONTROL - px(2.);
                                let button = match expected_align {
                                    Align::Left => {
                                        button.segment(::ui::surface::SegmentEdge::Left, radius)
                                    }
                                    Align::Right => {
                                        button.segment(::ui::surface::SegmentEdge::Right, radius)
                                    }
                                    _ => button.square_segment(),
                                };
                                let button = button
                                    .tip(tip)
                                    .w(px(32.))
                                    .h(px(32.))
                                    .px(px(0.))
                                    .child(paper(top, expected_align, active));
                                row()
                                    .when(expected_align != Align::Left, |cell| {
                                        cell.border_l_1().border_color(c.line)
                                    })
                                    .child(button)
                            }),
                        ),
                )
        };

        let insert_cursor = action_button(
            "word-number-insert-cursor",
            "Insert at cursor",
            cx.listener(|editor, _, w, cx| {
                editor.apply_page_number_insert("current", None, w, cx);
            }),
        )
        .debug_selector(|| "word-number-insert-cursor".into())
        .enabled(can_insert)
        .w_full()
        .h(px(32.))
        .px(px(8.))
        .gap(px(7.))
        .justify_start()
        .tip("Insert the selected page number template at the cursor")
        .child(::ui::icon("text-cursor-input", 16.))
        .child(div().min_w_0().truncate().child("Insert at cursor"));

        let placement = col()
            .gap(px(5.))
            .child(positions("Top of page", "top", true))
            .child(positions("Bottom of page", "bottom", false))
            .child(div().w_full().h(px(1.)).bg(c.line))
            .child(insert_cursor);

        let format_enabled = tab.command_enabled("layout.pageNumberFormat");
        let number_format_row = col()
            .gap(px(3.))
            .child(
                div()
                    .text_size(px(12.))
                    .text_color(c.muted)
                    .child("Number format"),
            )
            .child(
                self.word_choice(
                    "word-number-format-menu",
                    "Number format",
                    number_format_sample(num_fmt),
                    "layout.pageNumberFormat",
                    [
                        NumFormat::Decimal,
                        NumFormat::LowerRoman,
                        NumFormat::UpperRoman,
                        NumFormat::LowerLetter,
                        NumFormat::UpperLetter,
                    ]
                    .into_iter()
                    .map(|format| {
                        (
                            number_format_sample(format),
                            json!({ "format": format.ooxml() }),
                            format == num_fmt,
                        )
                    })
                    .collect(),
                    cx,
                ),
            );

        let start_custom = state.start_custom;
        let start_btn = |id: &'static str, label: &'static str, is_custom: bool| {
            let selected = start_custom == is_custom;
            action_button(
                id,
                label,
                cx.listener(move |editor, _, w, cx| {
                    let start_val = editor
                        .word()
                        .and_then(|t| t.fields.page_numbers.start_input.as_ref())
                        .and_then(|input| input.read(cx).value().trim().parse::<u32>().ok())
                        .filter(|&n| n >= 1)
                        .unwrap_or(1);
                    if let Some(tab) = editor.word_mut() {
                        tab.fields.page_numbers.start_custom = is_custom;
                    }
                    let params = if is_custom {
                        json!({ "start": start_val })
                    } else {
                        json!({ "start": Value::Null })
                    };
                    editor.run_word("layout.pageNumberFormat", params, w, cx);
                    if is_custom
                        && let Some(input) = editor
                            .word()
                            .and_then(|t| t.fields.page_numbers.start_input.clone())
                    {
                        w.focus(&input.focus_handle(cx), cx);
                    }
                    cx.notify();
                }),
            )
            .debug_selector(move || id.into())
            .outline()
            .selected(selected)
            .enabled(format_enabled)
            .when(selected, |b| {
                b.child(::ui::surface::outline(
                    ::ui::surface::CONTROL,
                    px(1.),
                    c.accent.alpha(0.45),
                ))
            })
            .flex_1()
            .min_w_0()
            .h(px(32.))
            .child(label)
        };

        let start_row = col()
            .gap(px(3.))
            .child(
                div()
                    .text_size(px(12.))
                    .text_color(c.muted)
                    .child("Start at"),
            )
            .child(
                row()
                    .gap(px(6.))
                    .child(start_btn("word-number-start-continue", "Continue", false))
                    .child(start_btn("word-number-start-custom", "Custom", true)),
            )
            .when(start_custom, |col| {
                col.when_some(state.start_input.as_ref(), |col, input| {
                    let weak = cx.weak_entity();
                    let input_handle = input.clone();
                    col.child(
                        NumberControl::new(input, "Starting page number", "")
                            .enabled(format_enabled)
                            .height(px(32.))
                            .range(1., 100_000., 1.)
                            .fallback(1.)
                            .digits_only()
                            .on_step(move |delta, w, cx| {
                                let current = input_handle
                                    .read(cx)
                                    .value()
                                    .trim()
                                    .parse::<i64>()
                                    .unwrap_or(1);
                                let next = (current + *delta as i64).clamp(1, 100_000) as u32;
                                input_handle
                                    .update(cx, |s, cx| s.set_value(next.to_string(), w, cx));
                                let _ = weak.update(cx, |editor, cx| {
                                    editor.run_word(
                                        "layout.pageNumberFormat",
                                        json!({ "start": next }),
                                        w,
                                        cx,
                                    );
                                });
                            })
                            .build()
                            .mx(px(-::ui::FIELD_GUTTER))
                            .debug_selector(|| "word-number-start-input".into()),
                    )
                })
            });

        let show_first = ::ui::Checkbox::new(
            "word-number-show-first",
            "Show on first page",
            !section.title_page,
            cx.listener(|editor, checked: &bool, w, cx| {
                editor.run_word(
                    "layout.differentFirstPage",
                    json!({ "value": !*checked }),
                    w,
                    cx,
                );
            }),
        )
        .enabled(tab.command_enabled("layout.differentFirstPage"))
        .h(px(32.))
        .text_size(px(13.));

        let remove = action_button(
            "word-number-remove",
            "Remove page numbers",
            cx.listener(move |editor, _, w, cx| {
                editor.run_word("insert.removePageNumber", json!({ "page": page }), w, cx);
            }),
        )
        .debug_selector(|| "word-number-remove".into())
        .outline()
        .danger_on_hover()
        .enabled(tab.command_enabled("insert.removePageNumber") && has_page_numbers)
        .text_color(c.muted)
        .w_full()
        .h(px(32.))
        .gap(px(6.))
        .child(::ui::icon("trash", 14.))
        .child("Remove page numbers");

        let numbering = col()
            .gap(px(8.))
            .child(number_format_row)
            .child(start_row)
            .child(show_first)
            .child(remove);

        crate::ui::section_list()
            .child(tab.property_group("word-number-style", "Template", template_body, cx))
            .child(tab.property_group(
                "word-number-position",
                if has_page_numbers {
                    "Apply page number"
                } else {
                    "Insert page number"
                },
                placement,
                cx,
            ))
            .child(tab.property_group("word-number-numbering", "Numbering", numbering, cx))
    }
}
impl<T: crate::Host> WordInspectorPlacementExt for T {}

trait WordInspectorPlacementLocal: crate::Host {
    fn apply_page_number_insert(
        &mut self,
        position: &'static str,
        align: Option<&'static str>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(tab) = self.word() else { return };
        let template = tab.fields.page_numbers.template;
        let custom = tab
            .fields
            .page_numbers
            .custom_input
            .as_ref()
            .map(|input| input.read(cx).value().to_string())
            .unwrap_or_else(|| DEFAULT_CUSTOM_TEMPLATE.into());
        let mut params = json!({ "position": position, "move": true });
        if let Some(align) = align {
            params["align"] = json!(align);
        }
        match template {
            PageNumberTemplate::Plain => params["format"] = json!("plain"),
            PageNumberTemplate::Dashed => params["format"] = json!("dashed"),
            PageNumberTemplate::Page => params["format"] = json!("page"),
            PageNumberTemplate::NumberOfTotal => params["format"] = json!("1 of n"),
            PageNumberTemplate::BoldPageOfTotal => params["format"] = json!("x of y"),
            PageNumberTemplate::Custom => {
                if custom.trim().is_empty() {
                    return;
                }
                params["template"] = json!(custom);
            }
        }
        self.run_word("insert.pageNumber", params, w, cx);
    }
}
impl<T: crate::Host> WordInspectorPlacementLocal for T {}
