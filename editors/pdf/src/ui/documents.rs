//! The open documents sit against the top of the editing surface.
use super::*;
use crate::word::Action;
use gpui_component::menu::{DropdownMenu as _, PopupMenuItem};

pub(crate) const HEIGHT: f32 = 34.;
const MENU_WIDTH: f32 = 26.;
const FADE_WIDTH: f32 = 16.;

#[derive(Default)]
pub(crate) struct DocumentStrip {
    scroll: ScrollHandle,
    overflow: Rc<Cell<bool>>,
    last_layout: Option<(usize, Pixels, usize)>,
}

impl DocumentStrip {
    fn edges(&self, reserved: Pixels, color: Rgba) -> impl IntoElement + use<> {
        let scroll = self.scroll.clone();
        let overflow = self.overflow.clone();
        // Paint after the viewport so both fades track the current scroll position
        // without intercepting pointer events on the tabs beneath them.
        canvas(
            move |_, window, _| {
                let limit = scroll.max_offset().x;
                // Compare with the full strip so the button can't cause its own overflow.
                let needed = limit > reserved;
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
            .dropdown_menu_with_anchor(Anchor::TopRight, move |mut menu, window, cx| {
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
                for pdf in state.session.docs() {
                    menu = menu.item(item(
                        pdf.display_name(),
                        pdf.dirty,
                        state.active == Some(pdf.id),
                        Command::Switch(pdf.id),
                    ));
                }
                for (&id, tab) in &state.words.tabs {
                    menu = menu.item(item(
                        tab.name.clone(),
                        tab.session.dirty,
                        state.words.active == Some(id),
                        Command::Word(Action::Switch(id)),
                    ));
                }
                menu
            })
    }

    pub(crate) fn document_strip(&mut self, width: Pixels, cx: &Context<Self>) -> Div {
        let c = self.colors();
        let scroll = &self.document_strip.scroll;
        let show_menu = self.document_strip.overflow.get();
        let reserved = if show_menu { px(MENU_WIDTH) } else { px(0.) };
        let viewport = (width - reserved).max(px(0.));
        let pdfs = self.session.docs();
        let tab_count = pdfs.len() + self.words.tabs.len();
        let active = self
            .active
            .and_then(|id| pdfs.iter().position(|doc| doc.id == id))
            .or_else(|| {
                self.words
                    .tabs
                    .keys()
                    .position(|&id| Some(id) == self.words.active)
                    .map(|index| pdfs.len() + index)
            });
        let reveal = active.filter(|&index| {
            let layout = (index, viewport, tab_count);
            self.document_strip.last_layout.replace(layout) != Some(layout)
        });

        let render = |index: usize,
                      select: Control,
                      close: Button,
                      name: String,
                      dirty: bool,
                      zoom: Option<f32>,
                      selected: bool| {
            let suffix = match zoom {
                Some(percent) => format!(" @ {percent:.0}%"),
                None => String::new(),
            };
            let label = format!("{name}{}{suffix}", if dirty { "*" } else { "" });
            select
                .without_pressed_fill()
                .reveal_on_focus(scroll)
                .square()
                // The menu owns the final divider. Keep the tab width stable
                // so showing the menu doesn't change the overflow threshold.
                .map(|tab| {
                    if show_menu && index + 1 == tab_count {
                        tab.pr(px(14.))
                    } else {
                        tab.pr(px(13.)).border_r_1().border_color(c.line)
                    }
                })
                .h_full()
                .max_w(px(290.).min(viewport))
                .pl(px(3.))
                .gap(px(3.))
                .bg(if selected { c.bg } else { c.soft })
                .text_size(px(12.))
                .text_color(if selected { c.fg } else { c.muted })
                .when(selected, |d| {
                    d.debug_selector(|| "active-tab".into())
                        .font_weight(FontWeight::SEMIBOLD)
                })
                .tooltip(move |_, cx| tooltip(label.clone(), cx))
                .child(close.size(px(24.)).justify_center().child(icon("x", 12.)))
                .child(div().min_w_0().truncate().child(name))
                .when(dirty, |d| d.child(div().flex_none().child("*")))
                .when(!suffix.is_empty(), |d| {
                    d.child(div().flex_none().child(suffix))
                })
        };
        let strip = row()
            .id("document-strip")
            .capture_any_mouse_down(cx.listener(Self::keep_text_caret))
            .debug_selector(|| "document-strip".into())
            .flex_1()
            .min_w_0()
            .h_full()
            .overflow_x_scroll()
            .track_scroll(scroll)
            .children(pdfs.iter().enumerate().map(|(index, doc)| {
                let id = doc.id;
                let selected = self.active == Some(id);
                let name = doc.display_name();
                render(
                    index,
                    bind(
                        ("tab", id.0 as usize),
                        name.clone(),
                        Command::Switch(id),
                        cx,
                    )
                    .debug_selector(move || format!("pdf-document-{}", id.0)),
                    button(
                        ("close", id.0 as usize),
                        "Close PDF",
                        Command::Close(id),
                        cx,
                    )
                    .debug_selector(move || format!("pdf-document-close-{}", id.0)),
                    name,
                    doc.dirty,
                    selected.then_some(self.scale * 100.),
                    selected,
                )
            }))
            .children(
                self.words
                    .tabs
                    .iter()
                    .enumerate()
                    .map(|(index, (&id, tab))| {
                        let selected = self.words.active == Some(id);
                        render(
                            pdfs.len() + index,
                            bind(
                                ("word-tab", id.0),
                                tab.name.clone(),
                                Command::Word(Action::Switch(id)),
                                cx,
                            )
                            .debug_selector(move || format!("word-document-{}", id.0)),
                            button(
                                ("word-close", id.0),
                                "Close document",
                                Command::Word(Action::Close(id)),
                                cx,
                            )
                            .debug_selector(move || format!("word-document-close-{}", id.0)),
                            tab.name.clone(),
                            tab.session.dirty,
                            (tab.zoom_percent() > 0.).then_some(tab.zoom_percent()),
                            selected,
                        )
                    }),
            );
        let strip = skaf_ui::smooth_scroll_with(strip, scroll).when_some(reveal, |strip, index| {
            strip.reveal_horizontal_item(index, px(FADE_WIDTH))
        });
        row()
            .h(px(HEIGHT))
            .flex_none()
            .min_w_0()
            .bg(c.canvas)
            .border_b_1()
            .border_color(c.line)
            .child(strip)
            .child(self.document_strip.edges(reserved, c.soft))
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
