//! The open documents sit against the top of the editing surface.
mod menu;
use super::*;
use crate::{navigation::TabInfo, word::Action};
use gpui_component::menu::{DropdownMenu as _, PopupMenuItem};

pub(crate) const HEIGHT: f32 = 34.;
const MENU_WIDTH: f32 = 26.;
const FADE_WIDTH: f32 = 16.;

#[derive(Default)]
pub(crate) struct DocumentStrip {
    pub(crate) pinned: std::collections::HashSet<OpenDocument>,
    scroll: ScrollHandle,
    pin_scroll: ScrollHandle,
    overflow: Rc<Cell<bool>>,
    pub(crate) last_layout: Option<(usize, Pixels, usize)>,
}

impl DocumentStrip {
    fn edges(&self, reserved: Pixels, hidden_pins: bool, color: Rgba) -> impl IntoElement + use<> {
        let scroll = self.scroll.clone();
        let overflow = self.overflow.clone();
        // Paint after the viewport so both fades track the current scroll position
        // without intercepting pointer events on the tabs beneath them.
        canvas(
            move |_, window, _| {
                let limit = scroll.max_offset().x;
                // Compare with the full strip so the button can't cause its own overflow.
                let needed = hidden_pins || limit > reserved;
                if overflow.replace(needed) != needed {
                    window.request_animation_frame();
                }
                (scroll.bounds(), -scroll.offset().x, limit)
            },
            move |_, (bounds, left, limit), window, _| {
                let width = px(FADE_WIDTH).min(bounds.size.width * 0.5);
                for (distance, x, angle) in [
                    (left, bounds.left(), 90.),
                    (limit - left, bounds.right() - width, 270.),
                ] {
                    if distance > px(0.) && width > px(0.) {
                        let strength = (distance / width).min(1.);
                        let fade = linear_gradient(
                            angle,
                            linear_color_stop(color.opacity(strength), 0.),
                            linear_color_stop(color.opacity(0.), 1.),
                        );
                        let area =
                            Bounds::new(point(x, bounds.top()), size(width, bounds.size.height));
                        window.paint_quad(fill(area, fade));
                    }
                }
            },
        )
        .absolute()
        .inset_0()
    }
}

impl OpenDocument {
    pub(super) fn controls(
        self,
        name: &str,
        pinned: bool,
        cx: &Context<Editor>,
    ) -> (Control, Button) {
        let (kind, key, close_key, unpin_key, number, tip, close) = match self {
            Self::Pdf(id) => (
                "pdf",
                "tab",
                "close",
                "pdf-unpin",
                id.0 as usize,
                "Close PDF",
                Command::Close(id),
            ),
            Self::Word(id) => (
                "word",
                "word-tab",
                "word-close",
                "word-unpin",
                id.0,
                "Close document",
                Command::Word(Action::Close(id)),
            ),
        };
        let select = bind((key, number), name.to_owned(), self.switch_command(), cx)
            .debug_selector(move || format!("{kind}-document-{number}"));
        let action = if pinned {
            action_button(
                (unpin_key, number),
                "Unpin tab",
                cx.listener(move |editor, _, _, cx| {
                    cx.stop_propagation();
                    editor.set_tab_pinned(self, false, cx);
                }),
            )
            .tip("Unpin tab")
            .tab_action()
            .debug_selector(move || format!("{kind}-document-unpin-{number}"))
            .child(icon("pin", 15.))
        } else {
            button((close_key, number), tip, close, cx)
                .tab_action()
                .debug_selector(move || format!("{kind}-document-close-{number}"))
                .child(icon("x", 12.))
        };
        (select, action)
    }
}

impl Editor {
    fn document_menu(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let editor = cx.weak_entity();
        Button::new("document-overflow", "Show all tabs")
            .tip("Show all tabs")
            .square()
            .w(px(MENU_WIDTH - 1.))
            .h(px(HEIGHT - 1.))
            .text_color(self.colors().muted)
            .child(icon("grip-vertical", 15.))
            .choice_menu(move |mut menu, window, cx| {
                let Some(view) = editor.upgrade() else {
                    return menu;
                };
                let state = view.read(cx);
                let item = |mut name: String, dirty: bool, selected: bool, command: Command| {
                    if dirty {
                        name.push('*');
                    }
                    let editor = editor.clone();
                    PopupMenuItem::new(name)
                        .checked(selected)
                        .on_click(move |_, w, cx| {
                            _ = editor.update(cx, |editor, cx| {
                                // The current tab may have been scrolled out of view too.
                                editor.document_strip.last_layout = None;
                                editor.dispatch(command.clone(), w, cx);
                                cx.notify();
                            });
                        })
                };
                menu = menu
                    .accessibility_label("Open tabs")
                    .scrollable(true)
                    .min_w(px(200.))
                    .max_w(px(420.).min(window.viewport_size().width - px(24.)));
                for tab in state.ordered_tabs() {
                    let entry = item(
                        tab.name,
                        tab.dirty,
                        tab.id.active(state),
                        tab.id.switch_command(),
                    );
                    menu = menu.item(entry.when(tab.pinned, |entry| entry.icon(icon("pin", 15.))));
                }
                menu
            })
    }

    pub(crate) fn document_strip(&mut self, width: Pixels, cx: &Context<Self>) -> Div {
        let c = self.colors();
        let scroll = &self.document_strip.scroll;
        let show_menu = self.document_strip.overflow.get();
        let reserved = if show_menu { px(MENU_WIDTH) } else { px(0.) };
        let mut tabs = self.ordered_tabs();
        let tab_count = tabs.len();
        let pins = tabs.partition_point(|tab| tab.pinned);
        // Reserve space for normal tabs even when many documents are pinned.
        // Keep the pin allocation independent of the overflow button's visibility.
        let pin_limit =
            (width - px(MENU_WIDTH)).max(px(0.)) * if pins == tab_count { 1. } else { 0.45 };
        let slots = pins.min(((pin_limit.as_f32() / 104.).floor() as usize).max(1));
        let pin_width = px(148.).min(pin_limit / slots.max(1) as f32);
        let pinned_width = pin_width * slots as f32;
        let viewport = (width - reserved - pinned_width).max(px(0.));
        let active = tabs.iter().position(|tab| tab.id.active(self));
        let reveal = active.filter(|&index| {
            let layout = (index, viewport, tab_count);
            self.document_strip.last_layout.replace(layout) != Some(layout)
        });

        let render = |(index, info): (usize, TabInfo)| {
            let TabInfo {
                id: tab,
                name,
                dirty,
                zoom,
                pinned,
            } = info;
            let (select, action) = tab.controls(&name, pinned, cx);
            let selected = tab.active(self);
            let suffix = match zoom.filter(|_| !pinned) {
                Some(percent) => format!(" @ {percent:.0}%"),
                None => String::new(),
            };
            let label = format!("{name}{}{suffix}", if dirty { "*" } else { "" });
            // The context menu is a child of the control. Emphasize only the tab text.
            let text = || div().when(selected, |d| d.font_weight(FontWeight::SEMIBOLD));
            let select = select
                .without_pressed_fill()
                .reveal_on_focus(if pinned {
                    &self.document_strip.pin_scroll
                } else {
                    scroll
                })
                .square()
                // The menu owns the final divider. Keep the tab width stable
                // so showing the menu doesn't change the overflow threshold.
                .map(|tab| {
                    if show_menu && index + 1 == tab_count {
                        tab.pr(px(4.))
                    } else {
                        tab.pr(px(3.)).border_r_1().border_color(c.line)
                    }
                })
                .h_full()
                .when(pinned, |d| d.w(pin_width))
                .when(!pinned, |d| d.max_w(px(290.).min(viewport)))
                .pl(px(13.))
                .gap(px(3.))
                .bg(if selected { c.bg } else { c.soft })
                .text_size(px(12.))
                .text_color(if selected { c.fg } else { c.muted })
                .when(selected, |d| d.debug_selector(|| "active-tab".into()))
                .tooltip(move |_, cx| tooltip(label.clone(), cx))
                .child(text().min_w_0().truncate().child(name))
                .when(dirty, |d| d.child(text().flex_none().child("*")))
                .when(!suffix.is_empty(), |d| {
                    d.child(text().flex_none().child(suffix))
                })
                .child(
                    action
                        .size(px(24.))
                        .when(pinned, |b| b.ml_auto())
                        .justify_center(),
                );
            tab.with_menu(select, cx)
        };
        let regular = tabs.split_off(pins);
        let pinned_strip = (pins > 0).then(|| {
            let handle = &self.document_strip.pin_scroll;
            let lane = row()
                .id("pinned-tabs")
                .debug_selector(|| "pinned-tabs".into())
                .h_full()
                .flex_none()
                .w(pinned_width)
                .overflow_x_scroll()
                .track_scroll(handle)
                .children(tabs.into_iter().enumerate().map(render));
            ::ui::smooth_scroll_with(lane, handle)
                .when_some(reveal.filter(|i| *i < pins), |lane, i| {
                    lane.reveal_horizontal_item(i, px(0.))
                })
        });
        let strip = row()
            .id("document-strip")
            .debug_selector(|| "document-strip".into())
            .flex_1()
            .min_w_0()
            .h_full()
            .overflow_x_scroll()
            .track_scroll(scroll)
            .children((pins..).zip(regular).map(render));
        let strip = ::ui::smooth_scroll_with(strip, scroll)
            .when_some(reveal.and_then(|i| i.checked_sub(pins)), |strip, index| {
                strip.reveal_horizontal_item(index, px(FADE_WIDTH))
            });
        row()
            .h(px(HEIGHT))
            .flex_none()
            .min_w_0()
            .bg(c.canvas)
            .border_b_1()
            .border_color(c.line)
            .capture_any_mouse_down(cx.listener(Self::keep_text_caret))
            .children(pinned_strip)
            .child(strip)
            .child(self.document_strip.edges(reserved, pins > slots, c.soft))
            .when(show_menu, |strip| {
                strip.child(
                    row()
                        .flex_none()
                        .w(reserved)
                        .h_full()
                        .border_l_1()
                        .border_color(c.line)
                        .bg(c.soft)
                        .child(self.document_menu(cx)),
                )
            })
    }
}
