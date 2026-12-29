use super::*;
use ::ui::surface::{CONTROL, SurfaceExt as _};
use gpui_component::menu::{DropdownMenu as _, PopupMenuItem};
use skaf_docs::doc::{
    CharProps, Paragraph, StoryRef, Style, StyleKind,
    props::{ParaProps, Rgb, Underline},
};
use std::collections::HashSet;

#[derive(Clone, Copy, Default, Eq, PartialEq)]
enum Filter {
    #[default]
    Recommended,
    InUse,
    All,
}

impl Filter {
    const OPTIONS: [Self; 3] = [Self::Recommended, Self::InUse, Self::All];

    fn label(self) -> &'static str {
        match self {
            Self::Recommended => "Recommended",
            Self::InUse => "In use",
            Self::All => "All styles",
        }
    }
}

#[derive(Default)]
pub(in crate::word) struct Styles {
    filter: Filter,
    guides: bool,
    direct_guides: bool,
}

pub(in crate::word) fn paragraph_style(paragraph: &Paragraph) -> &str {
    paragraph.props.style.as_deref().unwrap_or("Normal")
}

fn direct_char(props: &CharProps) -> bool {
    CharProps {
        style: None,
        ..props.formatting().without_symbol()
    } != CharProps::default()
}

fn direct_para(paragraph: &Paragraph) -> bool {
    ParaProps {
        style: None,
        ..paragraph.props.formatting()
    } != ParaProps::default()
}

fn direct_label(props: &CharProps, paragraph: bool) -> String {
    let size = props.size.map(|size| format!("{size} pt"));
    let names = [
        props.font.as_deref(),
        size.as_deref(),
        props.bold.map(|on| if on { "Bold" } else { "Regular" }),
        props.italic.map(|on| if on { "Italic" } else { "Upright" }),
        props.underline.map(|value| {
            if value == Underline::None {
                "No underline"
            } else {
                "Underline"
            }
        }),
        props.color.map(|_| "Font color"),
        paragraph.then_some("Paragraph overrides"),
    ];
    let label = names.into_iter().flatten().collect::<Vec<_>>().join(", ");
    if label.is_empty() && direct_char(props) {
        "Direct formatting".into()
    } else {
        label
    }
}

fn style_name<'a>(doc: &'a WordDocument, id: &'a str) -> &'a str {
    doc.styles.get(id).map_or(id, |style| style.name.as_str())
}

fn used_styles(doc: &WordDocument) -> HashSet<&str> {
    let mut used = HashSet::new();
    let stories =
        std::iter::once(StoryRef::Body).chain(doc.parts.keys().copied().map(StoryRef::part));
    for story in stories {
        doc.visit_paragraphs(story, |_, paragraph| {
            let id = paragraph_style(paragraph);
            used.insert(
                doc.styles
                    .get(id)
                    .map_or("Normal", |style| style.id.as_str()),
            );
            for props in paragraph
                .run_ranges()
                .map(|(_, props)| props)
                .chain([&paragraph.mark])
            {
                if let Some(style) = props.style.as_deref().and_then(|id| doc.styles.get(id)) {
                    used.insert(style.id.as_str());
                    if let Some(link) = style.linked.as_deref() {
                        used.insert(link);
                    }
                }
            }
        });
    }
    used
}

pub(in crate::word) fn style_run(
    tab: &WordTab,
    style: &Style,
) -> skaf_docs::doc::resolve::ResolvedChar {
    let character = style.kind == StyleKind::Character;
    let props = CharProps {
        style: character.then(|| style.id.clone()),
        ..Default::default()
    };
    tab.session
        .doc
        .styles
        .resolve_char((!character).then_some(style.id.as_str()), &props)
}

fn style_preview(tab: &WordTab, style: &Style, c: Colors, background: Rgba) -> Div {
    let run = style_run(tab, style);
    let ink = |Rgb(r, g, b): Rgb| {
        let color = rgb(u32::from_be_bytes([0, r, g, b]));
        if c.dark {
            color.blend(rgba(0xffffffb8))
        } else {
            color
        }
    };
    let label = if run.caps || run.small_caps {
        style.name.to_uppercase()
    } else {
        style.name.clone()
    };
    let text_color = run
        .color
        .rgb()
        .map(ink)
        .filter(|color| ::ui::theme::contrast_ratio(*color, background) >= 4.5)
        .unwrap_or(c.fg);
    div()
        .flex_1()
        .min_w_0()
        .truncate()
        .font_family(run.font)
        .text_color(text_color)
        .text_size(px((run.size * 1.18).clamp(12., 23.)))
        .line_height(px(29.))
        .when(run.bold, |d| d.font_weight(FontWeight::BOLD))
        .when(run.italic, |d| d.italic())
        .when(run.underline != Underline::None, |d| d.underline())
        .child(label)
}

trait WordInspectorStylesLocal: crate::Host {
    fn edit_word_style(&mut self, id: &str, w: &mut Window, cx: &mut Context<Self>) {
        self.show(Form::WordStyle(Some(id.to_owned())), w, cx);
    }
}
impl<T: crate::Host> WordInspectorStylesLocal for T {}

pub(in crate::word) trait WordInspectorStylesExt: crate::Host {
    fn word_styles_panel(
        &self,
        tab: &WordTab,
        c: Colors,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let session = &tab.session;
        let doc = &session.doc;
        let paragraph = doc.para_at(session.sel.ordered_refs().0);
        let para_id = paragraph.map_or("Normal", paragraph_style);
        let run = session.typing_props();
        let id = run.style.as_deref().unwrap_or(para_id);
        let direct = direct_label(&run, paragraph.is_some_and(direct_para));
        let selected = doc
            .styles
            .get(id)
            .filter(|style| style.kind == StyleKind::Character)
            .and_then(|style| style.linked.as_deref())
            .filter(|link| {
                doc.styles
                    .get(link)
                    .is_some_and(|style| style.kind == StyleKind::Paragraph)
            })
            .unwrap_or(id);
        let current_style = doc.styles.get(id);
        let can_modify = tab.command_enabled("styles.modify");
        let can_select = current_style.is_some()
            && doc.any_paragraph(session.story(), |p| {
                if run.style.is_some() {
                    p.run_ranges()
                        .any(|(_, props)| props.style.as_deref() == Some(id))
                } else {
                    paragraph_style(p) == id && !p.is_empty()
                }
            });
        let current_id = id.to_owned();
        let select = action_button(
            "word-styles-select-all",
            "Select all text with this style",
            cx.listener(move |editor, _, w, cx| {
                editor.run_word("select.style", json!({"style": current_id}), w, cx);
            }),
        )
        .labeled("scan-line", "Select matching text")
        .h(px(28.))
        .enabled(can_select);
        let preview = current_style.map_or_else(
            || {
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_size(px(16.))
                    .font_weight(FontWeight::MEDIUM)
                    .child(id.to_owned())
            },
            |style| style_preview(tab, style, c, c.soft),
        );
        let kind = if run.style.is_some() {
            "Character style"
        } else {
            "Paragraph style"
        };
        let summary_label = if direct.is_empty() {
            kind
        } else {
            "Direct formatting"
        };
        let current_id = id.to_owned();
        let edit_current = action_button(
            "word-current-style-edit",
            format!("Edit {} style", style_name(doc, id)),
            cx.listener(move |editor, _, w, cx| editor.edit_word_style(&current_id, w, cx)),
        )
        .size(px(if w.last_input_was_touch() { 32. } else { 26. }))
        .tip("Edit Style…")
        .child(::ui::icon("pencil", 13.))
        .enabled(current_style.is_some() && can_modify);
        let header = col()
            .flex_none()
            .gap(px(8.))
            .child(
                div()
                    .text_size(px(11.))
                    .text_color(c.muted)
                    .child("Current style"),
            )
            .child(
                row()
                    .relative()
                    .squircle_frame(CONTROL, c.soft, c.line)
                    .gap(px(8.))
                    .pl(px(10.))
                    .pr(px(8.))
                    .py(px(6.))
                    .child(
                        col()
                            .debug_selector(|| "word-current-style".into())
                            .flex_1()
                            .min_w_0()
                            .child(preview)
                            .child(
                                div()
                                    .id("word-style-direct-summary")
                                    .text_size(px(11.))
                                    .text_color(c.muted)
                                    .truncate()
                                    .when(!direct.is_empty(), |summary| {
                                        summary
                                            .tooltip(move |_, cx| ::ui::tooltip(direct.clone(), cx))
                                    })
                                    .child(summary_label),
                            ),
                    )
                    .child(edit_current),
            )
            .child(select);

        let filter = tab.fields.styles.filter;
        let used = (filter == Filter::InUse).then(|| used_styles(doc));
        let mut entries: Vec<_> = doc
            .styles
            .styles
            .iter()
            .filter(|style| {
                let linked_copy = style.kind == StyleKind::Character
                    && style
                        .linked
                        .as_deref()
                        .and_then(|id| doc.styles.get(id))
                        .is_some_and(|base| {
                            base.kind == StyleKind::Paragraph
                                && base.linked.as_deref() == Some(&style.id)
                        });
                style.kind != StyleKind::Table
                    && !linked_copy
                    && match filter {
                        Filter::Recommended => {
                            !style.hidden
                                && (style.quick
                                    || style.priority.is_some_and(|p| p < 99)
                                    || style.id == selected)
                        }
                        Filter::InUse => used
                            .as_ref()
                            .is_some_and(|used| used.contains(style.id.as_str())),
                        Filter::All => true,
                    }
            })
            .collect();
        entries.sort_by_cached_key(|style| {
            (
                style.id != "Normal",
                style.priority.unwrap_or(99),
                style.name.to_lowercase(),
            )
        });
        let scroll = &tab.inspector_scroll;
        let clear = action_button(
            "word-styles-clear",
            "Clear Formatting",
            cx.listener(|editor, _, w, cx| {
                editor.run_word("format.clear", json!({}), w, cx);
            }),
        )
        .labeled("eraser", "Clear formatting")
        .enabled(tab.command_enabled("format.clear"));
        let list = col()
            .id("word-style-list")
            .debug_selector(|| "word-style-list".into())
            .size_full()
            .min_h_0()
            .pr(px(6.))
            .overflow_y_scroll()
            .track_scroll(scroll)
            .children(entries.into_iter().enumerate().map(|(index, style)| {
                let active = style.id == selected;
                let preview = style_preview(tab, style, c, if active { c.tint } else { c.bg });
                let kind_icon = if style.kind == StyleKind::Character {
                    "type"
                } else {
                    "pilcrow"
                };
                let apply_id = style.id.clone();
                let apply_key: ElementId =
                    SharedString::from(format!("word-style-{apply_id}")).into();
                let apply_focus = ::ui::surface::focus_handle(apply_key.clone(), w, cx);
                let apply_has_focus = w.last_input_was_keyboard() && apply_focus.is_focused(w);
                let selector = apply_key.clone();
                let can_apply = tab.command_enabled("para.style")
                    && !(doc.settings.protect_formatting && style.locked);
                let apply = gpui_base::Button::new(apply_key.clone())
                    .debug_selector(move || selector.to_string())
                    .accessibility_label(style.name.clone())
                    .aria_selected(active)
                    .track_focus(&apply_focus)
                    .disabled(!can_apply)
                    .when(can_apply, |button| button.cursor_pointer())
                    .when(!can_apply, |button| button.opacity(0.5))
                    .on_click(cx.listener(move |editor, _, w, cx| {
                        editor.run_word("para.style", json!({"style": apply_id}), w, cx);
                    }))
                    .flex_1()
                    .min_w_0()
                    .h(px(36.))
                    .px(px(8.))
                    .gap(px(8.))
                    .child(::ui::icon(kind_icon, 14.).text_color(c.muted))
                    .child(preview)
                    .when(active, |button| {
                        button.child(::ui::icon("check", 12.).text_color(c.accent))
                    });
                let apply = ::ui::reveal_focused(apply, apply_key, scroll, apply_focus);
                let edit_id = style.id.clone();
                let edit_key: ElementId =
                    SharedString::from(format!("word-style-edit-{edit_id}")).into();
                let edit_focus = ::ui::surface::focus_handle(edit_key.clone(), w, cx);
                let show_edit = w.last_input_was_touch()
                    || apply_has_focus
                    || (w.last_input_was_keyboard() && edit_focus.is_focused(w));
                let edit = action_button(
                    edit_key,
                    format!("Edit {} style", style.name),
                    cx.listener(move |editor, _, w, cx| editor.edit_word_style(&edit_id, w, cx)),
                )
                .size(px(if w.last_input_was_touch() { 32. } else { 26. }))
                .track_focus(&edit_focus)
                .row_action("Edit Style…", scroll, index)
                .enabled(can_modify)
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_center()
                        .when(!show_edit, |icon| {
                            icon.opacity(0.)
                                .group_hover("word-style-row", |icon| icon.opacity(1.))
                        })
                        .child(::ui::icon("pencil", 13.)),
                );
                row()
                    .id(("word-style-row", index))
                    .group("word-style-row")
                    .relative()
                    .h(px(36.))
                    .w_full()
                    .flex_none()
                    .child(
                        ::ui::surface::face(
                            if active {
                                c.tint.into()
                            } else {
                                transparent_black()
                            },
                            if apply_has_focus {
                                c.ring.into()
                            } else {
                                transparent_black()
                            },
                        )
                        .inset_0()
                        .when(!active, |face| {
                            face.group_hover("word-style-row", |s| s.text_color(c.hover))
                        }),
                    )
                    .child(apply)
                    .when(can_modify, |row| row.child(edit))
            }));
        let editor = cx.entity().downgrade();
        let tab_id = self.active_word();
        let filter_menu = Button::new("word-style-filter", "Show styles")
            .outline()
            .h(px(28.))
            .px(px(8.))
            .gap(px(7.))
            .child(filter.label())
            .child(::ui::icon("chevron-down", 12.))
            .dropdown_menu(move |mut menu, _, _| {
                for option in Filter::OPTIONS {
                    let editor = editor.clone();
                    menu = menu.item(
                        PopupMenuItem::new(option.label())
                            .checked(option == filter)
                            .on_click(move |_, _, cx| {
                                let _ = editor.update(cx, |editor, cx| {
                                    if editor.active_word() == tab_id
                                        && let Some(tab) = editor.word_mut()
                                    {
                                        tab.fields.styles.filter = option;
                                        tab.inspector_scroll.set_offset(point(px(0.), px(0.)));
                                        cx.notify();
                                    }
                                });
                            }),
                    );
                }
                menu
            });
        let add = action_button(
            "word-style-new",
            "New Style…",
            cx.listener(|editor, _, w, cx| editor.show(Form::WordStyle(None), w, cx)),
        )
        .tool_icon("plus", "New Style…")
        .size(px(28.))
        .enabled(tab.command_enabled("styles.create"));
        let check = |id, label, value, field: fn(&mut Styles) -> &mut bool| {
            ::ui::Checkbox::new(
                id,
                label,
                value,
                cx.listener(move |editor, checked: &bool, _, cx| {
                    if let Some(tab) = editor.word_mut() {
                        *field(&mut tab.fields.styles) = *checked;
                        cx.notify();
                    }
                }),
            )
            .h(px(26.))
        };
        col()
            .flex_1()
            .min_h_0()
            .text_size(px(13.))
            .child(
                col()
                    .flex_1()
                    .min_h_0()
                    .px(px(13.))
                    .pt(px(11.))
                    .pb(px(6.))
                    .child(header)
                    .child(
                        row()
                            .flex_none()
                            .mt(px(13.))
                            .gap(px(4.))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .font_weight(FontWeight::MEDIUM)
                                    .child("Apply"),
                            )
                            .child(add)
                            .child(filter_menu),
                    )
                    .child(
                        div()
                            .relative()
                            .flex_1()
                            .min_h_0()
                            .mt(px(4.))
                            .overflow_hidden()
                            .child(
                                div()
                                    .absolute()
                                    .inset_0()
                                    .child(::ui::smooth_scroll_with(list, scroll)),
                            )
                            .child(
                                Scrollbar::vertical(scroll)
                                    .viewport_from_layout()
                                    .mode(ScrollbarMode::Always),
                            ),
                    ),
            )
            .child(
                col()
                    .flex_none()
                    .px(px(13.))
                    .py(px(4.))
                    .border_t_1()
                    .border_color(c.line)
                    .bg(c.soft)
                    .child(row().child(clear.h(px(28.))))
                    .child(
                        row()
                            .flex_wrap()
                            .gap_x(px(12.))
                            .text_size(px(11.))
                            .child(check(
                                "word-style-guides",
                                "Style guides",
                                tab.fields.styles.guides,
                                |s| &mut s.guides,
                            ))
                            .child(check(
                                "word-direct-formatting-guides",
                                "Direct formatting guides",
                                tab.fields.styles.direct_guides,
                                |s| &mut s.direct_guides,
                            )),
                    ),
            )
    }
}
impl<T: crate::Host> WordInspectorStylesExt for T {}

impl WordTab {
    pub(in crate::word) fn page_style_guides(
        &self,
        page: &skaf_docs::layout::Page,
        scale: f32,
    ) -> Vec<Div> {
        let Styles {
            guides,
            direct_guides,
            ..
        } = self.fields.styles;
        if !guides && !direct_guides {
            return Vec::new();
        }
        let doc = &self.session.doc;
        use skaf_docs::layout::Placed;
        let stories = page
            .items
            .iter()
            .chain(&page.header)
            .chain(&page.footer)
            .filter_map(|item| {
                if let Placed::Lines { story, .. } = item {
                    Some(*story)
                } else {
                    None
                }
            });
        let mut seen = HashSet::new();
        let mut marks = Vec::new();
        for story in stories.filter(|story| seen.insert(*story)) {
            let mut named = HashSet::new();
            for hit in skaf_docs::layout::hit::page_lines(page, story) {
                let source = hit.source;
                let Some(paragraph) = doc.para(story, source.path) else {
                    continue;
                };
                let Some(line) = source.para.lines.get(source.li) else {
                    continue;
                };
                let y = px(hit.top * scale);
                let x = (hit.left * scale).max(0.);
                let label_width = (x - 10.).min(100.);
                if guides && named.insert(source.path) && label_width >= 14. {
                    let id = paragraph_style(paragraph);
                    marks.push(
                        div()
                            .debug_selector(|| "word-page-style-guide".into())
                            .absolute()
                            .left(px(x - label_width - 7.))
                            .top(y)
                            .w(px(label_width))
                            .pl(px(3.))
                            .truncate()
                            .rounded(px(3.))
                            .bg(rgb(0xe8effe))
                            .text_color(rgb(0x204781))
                            .text_size(px(10.))
                            .line_height(px(14.))
                            .child(style_name(doc, id).to_owned()),
                    );
                }
                if direct_guides
                    && (direct_para(paragraph)
                        || (paragraph.is_empty() && direct_char(&paragraph.mark)))
                {
                    marks.push(
                        div()
                            .debug_selector(|| "word-page-direct-formatting-guide".into())
                            .absolute()
                            .left(px((x - 5.).max(0.)))
                            .top(y)
                            .w(px(2.))
                            .h(px(((hit.bottom - hit.top) * scale).max(2.)))
                            .bg(rgb(0xba5922)),
                    );
                }
                for (range, props) in paragraph
                    .run_ranges()
                    .skip_while(|(range, _)| range.end <= line.start)
                    .take_while(|(range, _)| range.start < line.stop)
                {
                    let named = guides && props.style.is_some();
                    let direct = direct_guides && direct_char(props);
                    if !named && !direct {
                        continue;
                    }
                    let spans = source.para.x_spans(
                        source.li,
                        range.start.max(line.start),
                        range.end.min(line.stop),
                    );
                    for (left, right) in spans {
                        let guide = |id: &'static str, color, offset| {
                            div()
                                .debug_selector(move || id.into())
                                .absolute()
                                .left(px((hit.x + left.min(right)) * scale))
                                .top(px(hit.bottom * scale - offset))
                                .w(px(((right - left).abs() * scale).max(1.)))
                                .h(px(1.))
                                .bg(color)
                        };
                        if named {
                            marks.push(guide("word-page-character-style-guide", rgb(0x426ebe), 1.));
                        }
                        if direct {
                            marks.push(guide(
                                "word-page-direct-formatting-guide",
                                rgb(0xba5922),
                                if named { 3. } else { 1. },
                            ));
                        }
                    }
                }
            }
        }
        marks
    }
}
