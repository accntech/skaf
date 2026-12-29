//! Editable font size combobox with a scrollable preset popup for the Word toolbar and inspector.
use super::*;
use ::ui::{choice, surface};
use gpui_base::Popup;
use gpui_component::{ActiveTheme as _, Sizable as _, menu::MenuSurfaces, scroll::Scrollbar};
use serde_json::json;

pub(super) const SIZES: &[f32] = &[
    5., 5.5, 6.5, 7.5, 8., 9., 10., 10.5, 11., 12., 14., 16., 18., 20., 22., 24., 26., 28., 36.,
    48., 72.,
];

const MIN_SIZE: f32 = 1.;
const MAX_SIZE: f32 = 1638.;
const ROW_HEIGHT: Pixels = px(28.);
const POPUP_WIDTH: Pixels = px(84.);

pub(super) fn format_size(size: f32) -> String {
    let rounded = (size * 100.).round() / 100.;
    rounded.to_string()
}

fn valid_draft(text: &str) -> bool {
    let (whole, fraction) = text.split_once('.').unwrap_or((text, ""));
    ::ui::digits_only(whole) && ::ui::digits_only(fraction)
}

fn parse_size(text: &str) -> Option<f32> {
    let trimmed = text.trim();
    let trimmed = trimmed
        .strip_suffix("pt")
        .or_else(|| trimmed.strip_suffix("PT"))
        .unwrap_or(trimmed)
        .trim();
    trimmed
        .parse::<f32>()
        .ok()
        .filter(|value| value.is_finite() && (MIN_SIZE..=MAX_SIZE).contains(value))
}

fn preset_index(size: f32) -> Option<usize> {
    SIZES
        .iter()
        .position(|preset| (*preset - size).abs() < 0.01)
}

fn current_size(tab: &WordTab) -> f32 {
    if let Some(marker) = tab.marker_character() {
        return marker.size;
    }
    let session = &tab.session;
    let paragraph = skaf_docs::selection_para(session);
    session
        .doc
        .styles
        .resolve_char(Some(&paragraph.style), &session.caret_props())
        .size
}

pub(super) struct State {
    inputs: [Entity<InputState>; 2],
    open: Option<bool>,
    editing: Option<bool>,
    original: f32,
    active: Option<usize>,
    scroll: UniformListScrollHandle,
    syncing: bool,
}

impl State {
    pub(super) fn new<Editor: crate::Host>(
        id: WordId,
        w: &mut Window,
        cx: &mut Context<Editor>,
    ) -> Self {
        let inputs = std::array::from_fn(|index| {
            let panel = index == 1;
            let field = cx.new(|cx| InputState::new(w, cx).validate(|text, _| valid_draft(text)));
            cx.subscribe_in(
                &field,
                w,
                move |editor, field, event: &InputEvent, w, cx| {
                    if editor.active_word() != Some(id) {
                        return;
                    }
                    let Some(tab) = editor.word_mut() else {
                        return;
                    };
                    if &tab.font_size.inputs[index] != field || tab.storage.read_only() {
                        return;
                    }
                    match event {
                        InputEvent::Focus => {
                            let size = current_size(tab);
                            if tab.font_size.editing != Some(panel) {
                                tab.font_size.editing = Some(panel);
                                tab.font_size.original = size;
                            }
                            field.update(cx, |input, cx| input.select_all(w, cx));
                            cx.notify();
                        }
                        InputEvent::Change => {
                            if tab.font_size.syncing {
                                return;
                            }
                            if tab.font_size.editing != Some(panel) {
                                if !field.focus_handle(cx).is_focused(w) {
                                    return;
                                }
                                tab.font_size.editing = Some(panel);
                                tab.font_size.original = current_size(tab);
                            }
                            let value = field.read(cx).value();
                            let matched = parse_size(&value).and_then(preset_index);
                            tab.font_size.active = matched;
                            if tab.font_size.open == Some(panel)
                                && let Some(row) = matched
                            {
                                tab.font_size
                                    .scroll
                                    .scroll_to_item(row, ScrollStrategy::Nearest);
                            }
                            cx.notify();
                        }
                        InputEvent::PressEnter { .. } => {
                            editor.commit_font_size(panel, true, w, cx);
                        }
                        InputEvent::Blur => {
                            if tab.font_size.editing == Some(panel) {
                                editor.commit_font_size(panel, false, w, cx);
                            }
                        }
                    }
                },
            )
            .detach();
            field
        });
        Self {
            inputs,
            open: None,
            editing: None,
            original: 12.,
            active: None,
            scroll: UniformListScrollHandle::new(),
            syncing: false,
        }
    }

    fn input(&self, panel: bool) -> &Entity<InputState> {
        &self.inputs[usize::from(panel)]
    }

    pub(super) fn sync(&self, panel: bool, current: f32, w: &mut Window, cx: &mut App) {
        let field = self.input(panel);
        if self.editing == Some(panel) || field.focus_handle(cx).is_focused(w) {
            return;
        }
        let expected = format_size(current);
        if field.read(cx).value().as_str() != expected {
            field.update(cx, |input, cx| input.set_value(expected, w, cx));
        }
    }

    pub(super) fn dismiss(&mut self) {
        self.open = None;
        self.editing = None;
        self.active = None;
    }

    fn set_value(&mut self, panel: bool, text: String, select: bool, w: &mut Window, cx: &mut App) {
        self.syncing = true;
        self.inputs[usize::from(panel)].update(cx, |input, cx| {
            input.set_value(text, w, cx);
            if select {
                input.select_all(w, cx);
            }
        });
        self.syncing = false;
    }
}

trait WordFontSizeExt: crate::Host {
    fn focus_font_size_input(
        &mut self,
        panel: bool,
        current: f32,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(tab) = self.word_mut() else { return };
        if tab.storage.read_only() {
            return;
        }
        tab.font_size.editing = Some(panel);
        tab.font_size.original = current;
        let text = format_size(current);
        tab.font_size.set_value(panel, text, true, w, cx);
        tab.font_size.input(panel).update(cx, |input, cx| {
            input.focus(w, cx);
            input.select_all(w, cx);
        });
        cx.notify();
    }

    fn toggle_font_size_popup(
        &mut self,
        panel: bool,
        current: f32,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(tab) = self.word_mut() else { return };
        if tab.storage.read_only() {
            return;
        }
        if tab.font_size.open == Some(panel) {
            self.commit_font_size(panel, true, w, cx);
            return;
        }
        tab.font_picker = None;
        tab.font_color.dismiss();
        tab.lists.dismiss();
        tab.font_size.open = Some(panel);
        tab.font_size.editing = Some(panel);
        tab.font_size.original = current;
        let active = preset_index(current);
        tab.font_size.active = active;
        let text = format_size(current);
        tab.font_size.set_value(panel, text, true, w, cx);
        tab.font_size.input(panel).update(cx, |input, cx| {
            input.focus(w, cx);
            input.select_all(w, cx);
        });
        tab.font_size
            .scroll
            .scroll_to_item_strict(active.unwrap_or(0), ScrollStrategy::Center);
        cx.notify();
    }

    fn choose_font_size(&mut self, panel: bool, size: f32, w: &mut Window, cx: &mut Context<Self>) {
        let Some(tab) = self.word_mut() else { return };
        if tab.storage.read_only() {
            return;
        }
        tab.font_size.dismiss();
        tab.font_size
            .set_value(panel, format_size(size), false, w, cx);
        self.run_word("format.size", json!({"size": size}), w, cx);
        w.focus(self.focus(), cx);
        cx.notify();
    }

    fn commit_font_size(
        &mut self,
        panel: bool,
        refocus: bool,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(tab) = self.word_mut() else { return };
        if tab.storage.read_only() {
            tab.font_size.dismiss();
            return;
        }
        let original = if tab.font_size.editing == Some(panel) {
            tab.font_size.original
        } else {
            current_size(tab)
        };
        let raw = tab.font_size.input(panel).read(cx).value().to_string();
        tab.font_size.dismiss();
        if let Some(size) = parse_size(&raw) {
            let snapped = (size * 2.).round() / 2.;
            tab.font_size
                .set_value(panel, format_size(snapped), false, w, cx);
            if (snapped - original).abs() > 0.01 {
                self.run_word("format.size", json!({"size": snapped}), w, cx);
            }
        } else {
            tab.font_size
                .set_value(panel, format_size(original), false, w, cx);
        }
        if refocus {
            w.focus(self.focus(), cx);
        }
        cx.notify();
    }

    fn cancel_font_size(&mut self, panel: bool, w: &mut Window, cx: &mut Context<Self>) {
        let Some(tab) = self.word_mut() else { return };
        let original = if tab.font_size.editing == Some(panel) {
            tab.font_size.original
        } else {
            current_size(tab)
        };
        tab.font_size.dismiss();
        tab.font_size
            .set_value(panel, format_size(original), false, w, cx);
        w.focus(self.focus(), cx);
        cx.notify();
    }

    fn step_font_size(
        &mut self,
        panel: bool,
        forward: bool,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(tab) = self.word_mut() else { return };
        if tab.storage.read_only() {
            return;
        }
        let count = SIZES.len();
        if tab.font_size.open != Some(panel) {
            let current = current_size(tab);
            let active = preset_index(current).or_else(|| {
                let pos = SIZES.partition_point(|s| *s < current);
                Some(pos.min(count - 1))
            });
            tab.font_size.open = Some(panel);
            tab.font_size.editing = Some(panel);
            tab.font_size.original = current;
            tab.font_size.active = active;
            tab.font_size
                .scroll
                .scroll_to_item_strict(active.unwrap_or(0), ScrollStrategy::Center);
            cx.notify();
            return;
        }
        let next = match tab.font_size.active {
            Some(index) => (index + if forward { 1 } else { count - 1 }) % count,
            None => {
                if forward {
                    0
                } else {
                    count - 1
                }
            }
        };
        tab.font_size.active = Some(next);
        tab.font_size
            .set_value(panel, format_size(SIZES[next]), true, w, cx);
        tab.font_size
            .scroll
            .scroll_to_item(next, ScrollStrategy::Nearest);
        cx.notify();
    }
}
impl<T: crate::Host> WordFontSizeExt for T {}

pub(super) fn control<Editor: crate::Host>(
    id: WordId,
    tab: &WordTab,
    current: f32,
    panel: bool,
    enabled: bool,
    w: &Window,
    cx: &Context<Editor>,
) -> impl IntoElement + use<Editor> {
    let c = ::ui::palette(cx);
    let field = tab.font_size.input(panel).clone();
    let is_open = enabled && tab.font_size.open == Some(panel);

    let focused = field.read(cx).has_selection_focus(w, cx) || is_open;
    let draft = field.read(cx).value();
    let invalid = focused && !draft.trim().is_empty() && parse_size(&draft).is_none();
    let edge = if invalid {
        c.danger
    } else if focused {
        c.ring
    } else {
        c.line
    };
    let stroke = if focused && !invalid { px(2.) } else { px(1.) };
    let radius = surface::CONTROL + stroke - px(1.);
    let ring = if invalid {
        cx.theme().danger.opacity(if c.dark { 0.4 } else { 0.2 })
    } else {
        cx.theme().ring.opacity(0.5)
    };

    let (control_id, toggle_id, popover_id) = if panel {
        (
            "word-format-size",
            "word-format-size-toggle",
            "word-format-size-popover",
        )
    } else {
        (
            "word-font-size",
            "word-font-size-toggle",
            "word-font-size-popover",
        )
    };

    let input = ::ui::input_height(
        Input::new(&field)
            .small()
            .appearance(false)
            .disabled(!enabled)
            .aria_label("Font size")
            .pl(choice::TRIGGER_PADDING)
            .pr(px(6.))
            .py_0()
            .text_size(px(13.))
            .on_paste(|item, _, _| item.text().is_some_and(|text| !valid_draft(text.trim()))),
        px(30.),
    );

    let toggle = row()
        .id((toggle_id, id.0))
        .group(toggle_id)
        .relative()
        .debug_selector(move || toggle_id.into())
        .role(Role::Button)
        .aria_label("Font size options")
        .aria_expanded(is_open)
        .aria_disabled(!enabled)
        .flex_none()
        .w(px(22.))
        .h_full()
        .justify_center()
        .text_color(if is_open { c.fg } else { c.fg.alpha(0.75) })
        .child(
            surface::segment_face(
                surface::SegmentEdge::Right,
                surface::CONTROL - px(1.),
                if is_open {
                    c.hover.into()
                } else {
                    transparent_black()
                },
                transparent_black(),
            )
            .when(enabled, |face| {
                face.group_hover(toggle_id, move |s| s.text_color(c.hover))
                    .group_active(toggle_id, move |s| s.text_color(c.tint))
            }),
        )
        .child(icon("chevron-down", 13.))
        .on_mouse_down(MouseButton::Left, |_, w, cx| {
            w.prevent_default();
            cx.stop_propagation();
        })
        .when(!enabled, |s| s.opacity(0.45))
        .when(enabled, |s| {
            s.cursor_pointer()
                .hover(move |s| s.text_color(c.fg))
                .on_click(cx.listener(move |editor, _, w, cx| {
                    cx.stop_propagation();
                    editor.toggle_font_size_popup(panel, current, w, cx);
                }))
        });

    let escape_field = field.clone();
    let focus_field = field.clone();
    let trigger = row()
        .id((control_id, id.0))
        .debug_selector(move || control_id.into())
        .role(Role::Group)
        .aria_label("Font size")
        .relative()
        .min_w_0()
        .when_else(
            panel,
            |s| s.w_full(),
            |s| {
                s.w(px(if f32::from(w.viewport_size().width) < 390. {
                    62.
                } else {
                    72.
                }))
            },
        )
        .h(px(32.))
        .rounded(surface::CONTROL)
        .border_1()
        .child(surface::fill(surface::CONTROL, cx.theme().input_background()).inset(px(-1.)))
        .when(!enabled, |s| s.opacity(0.5))
        .tooltip(|_, cx| ::ui::tooltip("Font size", cx))
        .capture_key_down(cx.listener(move |editor, event: &KeyDownEvent, w, cx| {
            if !escape_field.focus_handle(cx).is_focused(w) && !is_open {
                return;
            }
            let mods = event.keystroke.modifiers;
            if mods.control || mods.alt || mods.shift || mods.platform {
                return;
            }
            match event.keystroke.key.as_str() {
                "escape" => {
                    editor.cancel_font_size(panel, w, cx);
                    w.prevent_default();
                    cx.stop_propagation();
                }
                "enter" => {
                    editor.commit_font_size(panel, true, w, cx);
                    w.prevent_default();
                    cx.stop_propagation();
                }
                "up" => {
                    editor.step_font_size(panel, false, w, cx);
                    w.prevent_default();
                    cx.stop_propagation();
                }
                "down" => {
                    editor.step_font_size(panel, true, w, cx);
                    w.prevent_default();
                    cx.stop_propagation();
                }
                _ => {}
            }
        }))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .capture_any_mouse_down(cx.listener(
                    move |editor, event: &MouseDownEvent, w, cx| {
                        if enabled
                            && event.button == MouseButton::Left
                            && !focus_field.focus_handle(cx).is_focused(w)
                        {
                            editor.focus_font_size_input(panel, current, w, cx);
                            w.prevent_default();
                            cx.stop_propagation();
                        }
                    },
                ))
                .child(input),
        )
        .child(toggle)
        .child(surface::outline(radius, stroke, edge))
        .when(focused && cx.theme().focus_ring, |s| {
            s.child(surface::outline(radius + px(3.), px(3.), ring).inset(-stroke - px(3.)))
        });

    let active = tab.font_size.active;
    let scroll = tab.font_size.scroll.clone();
    let popup_content = is_open.then(|| {
        let available = (toolbar::more_height(w) - choice::INSET * 2.).max(ROW_HEIGHT * 3.);
        let height = (ROW_HEIGHT * SIZES.len() as f32).min(available);
        let items = uniform_list(
            ("word-font-size-options", usize::from(panel)),
            SIZES.len(),
            cx.processor(move |_, range: Range<usize>, _, cx| {
                let c = ::ui::palette(cx);
                range
                    .map(|ix| {
                        let size = SIZES[ix];
                        let is_current = (size - current).abs() < 0.01;
                        let is_active = active == Some(ix);
                        let label = format_size(size);
                        let fill = if is_active {
                            c.tint.into()
                        } else {
                            transparent_black()
                        };
                        let outline = if is_active && !is_current {
                            c.ring.into()
                        } else {
                            transparent_black()
                        };
                        div().h(ROW_HEIGHT).child(
                            row()
                                .id(("word-font-size-option", ix))
                                .debug_selector(move || format!("word-font-size-option-{ix}"))
                                .role(Role::ListBoxOption)
                                .aria_label(format!("{label} pt"))
                                .aria_selected(is_active)
                                .when(is_current, |s| s.aria_description("Current font size"))
                                .aria_position_in_set(ix + 1)
                                .aria_size_of_set(SIZES.len())
                                .cursor_pointer()
                                .relative()
                                .w_full()
                                .h(ROW_HEIGHT - choice::GAP)
                                .px(choice::TRIGGER_PADDING - choice::INSET)
                                .gap(px(6.))
                                .justify_start()
                                .text_size(px(13.))
                                .text_color(c.fg)
                                .on_mouse_down(MouseButton::Left, |_, w, cx| {
                                    w.prevent_default();
                                    cx.stop_propagation();
                                })
                                .on_click(cx.listener(move |editor, _, w, cx| {
                                    editor.choose_font_size(panel, size, w, cx);
                                }))
                                .child(
                                    surface::face(fill, outline)
                                        .inset_0()
                                        .when(is_active, |s| {
                                            s.debug_selector(|| "word-font-size-active".into())
                                        })
                                        .when(!is_current, |s| {
                                            s.hover(move |s| s.text_color(c.hover))
                                        })
                                        .active(move |s| s.text_color(c.tint)),
                                )
                                .when(is_current && !is_active, |s| {
                                    s.child((cx.global::<MenuSurfaces>().current)(cx))
                                })
                                .child(
                                    div()
                                        .flex_none()
                                        .when(is_current, |s| {
                                            s.debug_selector(|| "word-font-size-check".into())
                                        })
                                        .child(choice::check(is_current)),
                                )
                                .child(div().min_w_0().flex_1().child(label)),
                        )
                    })
                    .collect()
            }),
        )
        .track_scroll(&scroll)
        .size_full();
        let base_scroll = &scroll.0.borrow().base_handle;
        let scrollbar =
            (cx.global::<MenuSurfaces>().scrollbar)(Scrollbar::vertical(base_scroll), cx);
        choice::panel(cx)
            .id("word-font-size-list")
            .debug_selector(|| "word-font-size-list".into())
            .role(Role::ListBox)
            .aria_label("Font size")
            .occlude()
            .min_w(POPUP_WIDTH)
            .on_mouse_down_out(cx.listener(move |editor, _, w, cx| {
                if editor
                    .word()
                    .is_some_and(|tab| tab.font_size.open == Some(panel))
                {
                    editor.commit_font_size(panel, false, w, cx);
                }
            }))
            .child(
                col()
                    .relative()
                    .overflow_hidden()
                    .h(height)
                    .child(::ui::smooth_scroll_with(items, base_scroll))
                    .child(scrollbar),
            )
    });

    Popup::new((popover_id, id.0), trigger)
        .when(panel, |s| s.w_full())
        .anchor(Anchor::TopLeft)
        .offset(choice::OFFSET)
        .when_some(popup_content, |popup, content| popup.content(content))
}

#[cfg(test)]
mod tests {
    use super::{format_size, parse_size, valid_draft};

    #[test]
    fn font_size_parsing_and_formatting_accept_valid_numbers_only() {
        assert_eq!(format_size(12.0), "12");
        assert_eq!(format_size(10.5), "10.5");
        assert_eq!(format_size(7.5), "7.5");

        assert_eq!(parse_size("20"), Some(20.));
        assert_eq!(parse_size(" 10.5 "), Some(10.5));
        assert_eq!(parse_size("14 pt"), Some(14.));
        assert_eq!(parse_size("1"), Some(1.));
        assert_eq!(parse_size("1638"), Some(1638.));

        assert_eq!(parse_size(""), None);
        assert_eq!(parse_size("0"), None);
        assert_eq!(parse_size("0.5"), None);
        assert_eq!(parse_size("1639"), None);
        assert_eq!(parse_size("abc"), None);

        assert!(valid_draft(""));
        assert!(valid_draft("20"));
        assert!(valid_draft("10.5"));
        assert!(valid_draft("10."));
        assert!(!valid_draft("10.5.2"));
        assert!(!valid_draft("-5"));
        assert!(!valid_draft("12pt"));
    }
}
