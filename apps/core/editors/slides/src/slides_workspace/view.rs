use gpui::{prelude::*, *};
use gpui_component::{input::Textarea, popover::Popover};
use skaf_slides_engine::Geometry;
use ui::{Button, Colors, action_button, col, row, spacer};

use crate::{
    OfficeView,
    document::{DraftValue, Target},
    slide_canvas::{self, CanvasAction},
};

use super::{FullscreenOrigin, LayoutPicker, NotesVisibility, SlideCommand, SlideExport};

#[derive(Clone)]
struct SlideDrag(usize);

impl Render for SlideDrag {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .px_2()
            .py_1()
            .bg(rgb(0x22364d))
            .text_color(white())
            .child(format!("Slide {}", self.0 + 1))
    }
}

impl OfficeView {
    pub(crate) fn slide_titlebar(
        &self,
        compact: bool,
        colors: Colors,
        window: &Window,
        cx: &Context<Self>,
    ) -> Div {
        ui::chrome::titlebar(compact, window, colors)
            .child(self.slide_tool(
                "slides-save",
                "save",
                "Save a Copy",
                cx,
                |view, window, cx| view.save(window, cx),
            ))
            .child(ui::chrome::drag_region(false).flex_1())
            .child(
                action_button(
                    "slides-find",
                    "Find a tool",
                    cx.listener(|view, _, window, cx| view.find_slide_tool(window, cx)),
                )
                .labeled("search", "Find a tool")
                .outline()
                .h(px(26.))
                .enabled(self.opened.is_some())
                .panel_selected(self.slides.show_find),
            )
    }

    fn slide_tool(
        &self,
        id: impl Into<ElementId>,
        icon: &'static str,
        label: &'static str,
        cx: &Context<Self>,
        action: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    ) -> Button {
        action_button(
            id,
            label,
            cx.listener(move |view, _, window, cx| action(view, window, cx)),
        )
        .tool_icon(icon, label)
        .enabled(!self.busy() && self.opened.is_some())
    }

    pub(crate) fn slide_find_panel(&self, colors: Colors, cx: &Context<Self>) -> Option<Div> {
        if !self.slides.show_find {
            return None;
        }
        let query = self
            .slides
            .query
            .read(cx)
            .value()
            .trim()
            .to_ascii_lowercase();
        let mut tools = self.slide_group_tools(cx);
        tools.push((
            "New Slide",
            self.slide_tool(
                "slides-find-new",
                "plus",
                "New Slide",
                cx,
                |view, window, cx| {
                    view.slide_command(
                        SlideCommand::Add {
                            after: view.index,
                            layout: None,
                        },
                        window,
                        cx,
                    );
                },
            ),
        ));
        tools.push((
            "Slide Layout",
            self.slide_tool(
                "slides-find-layout",
                "layout-grid",
                "Slide Layout",
                cx,
                |view, _, cx| {
                    view.show_inspector = true;
                    view.show_all_tools = true;
                    view.slides.layout_picker = LayoutPicker::ChangeLayout;
                    cx.notify();
                },
            ),
        ));
        if self.slides.notes.visible() {
            tools.push((
                "Hide Notes",
                self.slide_tool(
                    "slides-find-notes-hide",
                    "sticky-note",
                    "Hide Notes",
                    cx,
                    |view, window, cx| view.toggle_slide_notes(window, cx),
                ),
            ));
        } else {
            tools.push((
                "Speaker Notes",
                self.slide_tool(
                    "slides-find-notes",
                    "sticky-note",
                    "Speaker Notes",
                    cx,
                    |view, window, cx| view.toggle_slide_notes(window, cx),
                ),
            ));
        }
        tools.push((
            "Slide Sorter",
            self.slide_tool(
                "slides-find-sorter",
                "grid-2x2",
                "Slide Sorter",
                cx,
                |view, window, cx| view.toggle_slide_sorter(window, cx),
            ),
        ));
        tools.push((
            "Save a Copy",
            self.slide_tool(
                "slides-find-save",
                "save",
                "Save a Copy",
                cx,
                |view, window, cx| view.save(window, cx),
            ),
        ));
        tools.retain(|(label, _)| label.to_ascii_lowercase().contains(&query));
        Some(
            col()
                .bg(colors.bg)
                .border_b_1()
                .border_color(colors.line)
                .p_2()
                .gap_1()
                .child(ui::compact_field(&self.slides.query, |field| {
                    field.aria_label("Find a tool")
                }))
                .child(
                    row()
                        .flex_wrap()
                        .gap_1()
                        .when(tools.is_empty(), |bar| {
                            bar.child(div().text_color(colors.muted).child("No matching tools"))
                        })
                        .children(
                            tools
                                .into_iter()
                                .map(|(label, button)| button.w_auto().labeled("", label)),
                        ),
                ),
        )
    }

    pub(crate) fn slides_navigator(
        &self,
        width: Pixels,
        colors: Colors,
        cx: &Context<Self>,
    ) -> Div {
        let total = self.tab_count();
        col()
            .debug_selector(|| "office-navigation-panel".into())
            .w(width)
            .flex_none()
            .bg(colors.bg)
            .border_r_1()
            .border_color(colors.line)
            .child(
                row()
                    .h(px(34.))
                    .px_3()
                    .border_b_1()
                    .border_color(colors.line)
                    .child(div().font_weight(FontWeight::SEMIBOLD).child("Slides"))
                    .child(spacer())
                    .child(self.slide_layout_picker(true, true, cx)),
            )
            .child(
                col()
                    .id("slides-thumbnails")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .p_2()
                    .gap_2()
                    .children((0..total).map(|index| {
                        self.slide_card(index, f32::from(width) - 42., false, colors, cx)
                    })),
            )
    }

    pub(crate) fn slides_sorting(&self) -> bool {
        self.slides.show_sorter
    }
    pub(crate) fn slides_playing(&self) -> bool {
        self.slides.playback.playing()
    }

    fn slide_card(
        &self,
        index: usize,
        width: f32,
        sorter: bool,
        colors: Colors,
        cx: &Context<Self>,
    ) -> impl IntoElement {
        let total = self.tab_count();
        let Some(slide) = self
            .opened
            .as_ref()
            .and_then(|opened| opened.edits.presentation())
            .and_then(|deck| deck.slides().get(index))
        else {
            return div().into_any_element();
        };
        let hidden = match self.slide_change(Target::Hidden(index)) {
            Some(DraftValue::Boolean(hidden)) => *hidden,
            _ => slide.hidden,
        };
        let thumb = self.slides.thumbnails.layout(index);
        let staged_title = thumb
            .and_then(|layout| layout.shapes.iter().find(|shape| shape.is_title))
            .and_then(|shape| shape.paragraphs.first())
            .map(|paragraph| {
                paragraph
                    .runs
                    .iter()
                    .map(|run| run.text.as_str())
                    .collect::<String>()
            });
        let title = staged_title
            .as_deref()
            .or(slide.title.as_deref())
            .filter(|title| !title.is_empty())
            .or(slide.name.as_deref())
            .unwrap_or("Untitled slide");
        let caption = crate::render::short_text(title, 90);
        let id = index as u64;
        let selected = self.index == index;
        let action = action_button(
            ("office-navigator-item", id),
            format!("Slide {}: {caption}", index + 1),
            cx.listener(move |view, event: &ClickEvent, window, cx| {
                if index != view.index {
                    view.select_tab(index, window, cx);
                }
                if sorter && matches!(event, ClickEvent::Mouse(event) if event.down.click_count > 1)
                {
                    view.slides.show_sorter = false;
                    cx.notify();
                }
            }),
        )
        .panel_selected(selected)
        .w_full()
        .h(px((width * 0.63 + 26.).max(44.)))
        .p_1()
        .justify_start()
        .child(
            col()
                .min_w_0()
                .w_full()
                .gap_1()
                .child(
                    row()
                        .items_start()
                        .gap_1()
                        .child(
                            div()
                                .w(px(16.))
                                .flex_none()
                                .text_xs()
                                .text_color(colors.muted)
                                .child((index + 1).to_string()),
                        )
                        .child(
                            div()
                                .min_w_0()
                                .border_1()
                                .border_color(if selected { colors.accent } else { colors.line })
                                .when(hidden, |preview| preview.opacity(0.48))
                                .child(thumb.map_or_else(
                                    || {
                                        div()
                                            .w(px(width.max(24.)))
                                            .h(px((width * 0.55).max(20.)))
                                            .bg(colors.soft)
                                    },
                                    |layout| {
                                        slide_canvas::thumbnail(
                                            layout,
                                            width.max(24.),
                                            (width * 0.63).max(20.),
                                            colors,
                                        )
                                    },
                                )),
                        ),
                )
                .child(
                    div()
                        .pl(px(20.))
                        .text_color(colors.muted)
                        .text_size(px(11.))
                        .truncate()
                        .child(caption),
                ),
        );
        let trigger = action_button(("slide-card-actions", id), "Slide actions", |_, _, _| {})
            .tool_icon("ellipsis", "Slide actions")
            .size(px(23.))
            .outline()
            .enabled(!self.busy());
        let entries = [
            (
                "Duplicate Slide",
                Some(SlideCommand::Duplicate { slide: index }),
                true,
            ),
            (
                "Move Up",
                Some(SlideCommand::Move {
                    from: index,
                    to: index.saturating_sub(1),
                }),
                index > 0,
            ),
            (
                "Move Down",
                Some(SlideCommand::Move {
                    from: index,
                    to: index + 1,
                }),
                index + 1 < total,
            ),
            (if hidden { "Show Slide" } else { "Hide Slide" }, None, true),
            (
                "Delete Slide",
                Some(SlideCommand::Delete { slide: index }),
                total > 1,
            ),
        ];
        let card = div()
            .id((
                if sorter {
                    "slides-sorter-item"
                } else {
                    "slides-rail-item"
                },
                id,
            ))
            .relative()
            .when(sorter, |card| card.w(px(width + 35.)))
            .child(action)
            .child(
                div().absolute().top(px(7.)).right(px(7.)).child(
                    Popover::new(("slide-card-menu", id))
                        .anchor(Anchor::TopRight)
                        .trigger(trigger)
                        .open(self.slides.menu_slide == Some(index))
                        .on_open_change(cx.listener(move |view, open: &bool, _, cx| {
                            view.slides.menu_slide = open.then_some(index);
                            cx.notify();
                        }))
                        .child(col().p_1().children(entries.into_iter().enumerate().map(
                            |(slot, (label, command, enabled))| {
                                action_button(
                                    ("slide-card-command", slot as u64),
                                    label,
                                    cx.listener(move |view, _, window, cx| {
                                        view.slides.menu_slide = None;
                                        if let Some(command) = command.clone() {
                                            view.slide_command(command, window, cx);
                                        } else if view.allow_navigation(cx) {
                                            view.stage(
                                                Target::Hidden(index),
                                                DraftValue::Boolean(!hidden),
                                                window,
                                                cx,
                                            );
                                        }
                                        cx.notify();
                                    }),
                                )
                                .enabled(enabled && !self.busy())
                                .labeled("", label)
                                .justify_start()
                            },
                        ))),
                ),
            )
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |view, _, _, cx| {
                    view.slides.menu_slide = Some(index);
                    cx.notify();
                    cx.stop_propagation();
                }),
            )
            .on_drag(SlideDrag(index), |drag, _, _, cx| cx.new(|_| drag.clone()))
            .on_drop(cx.listener(move |view, drag: &SlideDrag, window, cx| {
                if drag.0 != index {
                    view.slide_command(
                        SlideCommand::Move {
                            from: drag.0,
                            to: index,
                        },
                        window,
                        cx,
                    );
                }
            }));
        card.into_any_element()
    }

    fn slide_layout_picker(
        &self,
        add: bool,
        compact: bool,
        cx: &Context<Self>,
    ) -> impl IntoElement {
        let label = if add { "New Slide" } else { "Layout" };
        let icon = if add { "plus" } else { "layout-grid" };
        let trigger = action_button(
            ("slides-layout-trigger", u64::from(add)),
            label,
            |_, _, _| {},
        )
        .enabled(!self.busy());
        let trigger = if compact {
            trigger.tool_icon(icon, label)
        } else {
            trigger.labeled(icon, label).justify_start()
        };
        let size = self.slide_layout().map(|layout| layout.size);
        let (slide_width, slide_height) = size.map_or((16., 9.), |size| {
            (size.width_emu as f32, size.height_emu as f32)
        });
        let scale = (84. / slide_width).min(48. / slide_height);
        let choices = self
            .slides
            .layouts
            .iter()
            .cloned()
            .enumerate()
            .map(|(index, choice)| {
                let label = choice.name;
                let placeholders = choice.placeholders;
                let part = choice.part;
                action_button(
                    ("slides-layout-choice", index as u64),
                    label.clone(),
                    cx.listener(move |view, _, window, cx| {
                        view.slides.layout_picker = LayoutPicker::Closed;
                        let part = part.clone();
                        view.slide_command(
                            if add {
                                SlideCommand::Add {
                                    after: view.index,
                                    layout: Some(part),
                                }
                            } else {
                                SlideCommand::ApplyLayout {
                                    slide: view.index,
                                    layout: part,
                                }
                            },
                            window,
                            cx,
                        );
                        cx.notify();
                    }),
                )
                .outline()
                .w(px(136.))
                .h(px(78.))
                .child(
                    col()
                        .items_center()
                        .gap_1()
                        .child(
                            div()
                                .relative()
                                .overflow_hidden()
                                .w(px(slide_width * scale))
                                .h(px(slide_height * scale))
                                .border_1()
                                .border_color(rgb(0xc1cbd8))
                                .bg(white())
                                .children(placeholders.into_iter().map(|bounds| {
                                    div()
                                        .absolute()
                                        .left(px(bounds.x as f32 * scale))
                                        .top(px(bounds.y as f32 * scale))
                                        .w(px(bounds.width as f32 * scale))
                                        .h(px(bounds.height as f32 * scale))
                                        .bg(rgb(0xe0e9f3))
                                        .border_1()
                                        .border_color(rgb(0xa7b8ce))
                                })),
                        )
                        .child(div().max_w(px(120.)).truncate().text_xs().child(label)),
                )
            });
        let picker = if add {
            LayoutPicker::AddSlide
        } else {
            LayoutPicker::ChangeLayout
        };
        Popover::new(("slides-layout-menu", u64::from(add)))
            .trigger(trigger)
            .open(self.slides.layout_picker == picker)
            .on_open_change(cx.listener(move |view, open: &bool, _, cx| {
                view.slides.layout_picker.set_open(picker, *open);
                cx.notify();
            }))
            .child(
                col()
                    .gap_1()
                    .p_2()
                    .w(px(295.))
                    .when(add, |popup| {
                        popup.child(
                            self.slide_tool(
                                "slides-new-default",
                                "plus",
                                "Use current layout",
                                cx,
                                |view, window, cx| {
                                    view.slides.layout_picker = LayoutPicker::Closed;
                                    view.slide_command(
                                        SlideCommand::Add {
                                            after: view.index,
                                            layout: None,
                                        },
                                        window,
                                        cx,
                                    );
                                },
                            )
                            .labeled("", "Use current layout"),
                        )
                    })
                    .when(!add && self.slides.layouts.is_empty(), |popup| {
                        popup.child(
                            div()
                                .text_xs()
                                .child("This deck has no compatible layouts."),
                        )
                    })
                    .child(
                        row()
                            .id("slides-layout-gallery")
                            .flex_wrap()
                            .gap_1()
                            .max_h(px(300.))
                            .overflow_y_scroll()
                            .children(choices),
                    ),
            )
    }

    fn slide_group_tools(&self, cx: &Context<Self>) -> Vec<(&'static str, Button)> {
        vec![
            (
                "Insert Text Box",
                self.slide_tool(
                    "slides-insert-text",
                    "text-cursor-input",
                    "Insert Text Box",
                    cx,
                    |view, window, cx| {
                        view.show_all_tools = false;
                        view.add_text_box(window, cx);
                    },
                ),
            ),
            (
                "Insert Picture",
                self.slide_tool(
                    "slides-insert-picture",
                    "image",
                    "Insert Picture",
                    cx,
                    |view, window, cx| view.choose_slide_picture(window, cx),
                ),
            ),
            (
                "Insert Rectangle",
                self.slide_tool(
                    "slides-insert-rectangle",
                    "square",
                    "Insert Rectangle",
                    cx,
                    |view, window, cx| view.insert_slide_shape(Geometry::Rectangle, window, cx),
                ),
            ),
            (
                "Insert Ellipse",
                self.slide_tool(
                    "slides-insert-ellipse",
                    "circle",
                    "Insert Ellipse",
                    cx,
                    |view, window, cx| view.insert_slide_shape(Geometry::Ellipse, window, cx),
                ),
            ),
            (
                "Play from Start",
                self.slide_tool(
                    "slides-play-first",
                    "scan",
                    "Play from Start",
                    cx,
                    |view, window, cx| view.play_slides(0, window, cx),
                ),
            ),
            (
                "Play from Current Slide",
                self.slide_tool(
                    "slides-play-here",
                    "scan",
                    "Play from Current Slide",
                    cx,
                    |view, window, cx| view.play_slides(view.index, window, cx),
                ),
            ),
            (
                "Export Slide as PNG",
                self.slide_tool(
                    "slides-export-png",
                    "image",
                    "Export Slide as PNG",
                    cx,
                    |view, window, cx| {
                        view.export_slides(SlideExport::Png(view.index), window, cx);
                    },
                ),
            ),
            (
                "Export Presentation as PDF",
                self.slide_tool(
                    "slides-export-pdf",
                    "file-text",
                    "Export Presentation as PDF",
                    cx,
                    |view, window, cx| view.export_slides(SlideExport::Pdf, window, cx),
                ),
            ),
        ]
    }

    pub(crate) fn slide_tools(&self, colors: Colors, cx: &Context<Self>) -> Div {
        let mut tools = self
            .slide_group_tools(cx)
            .into_iter()
            .map(|(label, button)| button.w_auto().labeled("", label).justify_start());
        let heading = |label| {
            div()
                .pt_1()
                .text_color(colors.muted)
                .text_xs()
                .font_weight(FontWeight::SEMIBOLD)
                .child(label)
        };
        col()
            .gap_1()
            .p_3()
            .child(heading("Insert"))
            .children(tools.by_ref().take(4))
            .child(heading("Slide"))
            .child(self.slide_layout_picker(true, false, cx))
            .child(self.slide_layout_picker(false, false, cx))
            .child(
                self.slide_tool(
                    "slides-list-text",
                    "list",
                    "Slide text",
                    cx,
                    |view, _, cx| {
                        view.show_all_tools = false;
                        view.slides.show_text_list = !view.slides.show_text_list;
                        cx.notify();
                    },
                )
                .w_auto()
                .labeled("", "Slide text")
                .justify_start(),
            )
            .child(heading("Slide Show"))
            .children(tools.by_ref().take(2))
            .child(heading("File"))
            .children(tools)
    }

    pub(crate) fn slide_properties(&self, colors: Colors, cx: &Context<Self>) -> Div {
        let Some(layout) = self.slide_layout() else {
            return div();
        };
        let selected = self.selected_slide_shape();
        let current = selected.map(|shape| shape.id);
        let editable = selected.is_some_and(|shape| shape.editable) && !self.busy();
        let index = current.and_then(|id| layout.shapes.iter().position(|shape| shape.id == id));
        let layers = layout
            .shapes
            .iter()
            .rev()
            .enumerate()
            .map(|(index, shape)| {
                let id = shape.id;
                action_button(
                    ("slides-layer", index as u64),
                    shape.name.clone(),
                    cx.listener(move |view, _, window, cx| {
                        view.slide_canvas_action(CanvasAction::Select(id), window, cx)
                    }),
                )
                .panel_selected(current == Some(id))
                .justify_start()
                .w_full()
                .h(px(28.))
                .child(ui::icon(
                    if shape.picture.is_some() {
                        "image"
                    } else if shape.paragraphs.is_empty() {
                        "square"
                    } else {
                        "text-cursor-input"
                    },
                    14.,
                ))
                .child(
                    div()
                        .min_w_0()
                        .text_xs()
                        .truncate()
                        .child(shape.name.clone()),
                )
            });
        col()
            .p_3()
            .gap_2()
            .child(div().font_weight(FontWeight::SEMIBOLD).truncate().child(
                selected.map_or_else(|| "Select an object".to_owned(), |shape| shape.name.clone()),
            ))
            .child(
                row()
                    .child("Transform")
                    .child(spacer())
                    .child(div().text_xs().text_color(colors.muted).child("in")),
            )
            .children([[0usize, 1], [2, 3]].into_iter().map(|pair| {
                row().gap_2().children(pair.into_iter().map(|index| {
                    let label = ["X", "Y", "Width", "Height"][index];
                    col()
                        .flex_1()
                        .min_w_0()
                        .gap_1()
                        .child(
                            div()
                                .text_size(px(12.))
                                .text_color(colors.muted)
                                .child(label),
                        )
                        .child(ui::compact_field(&self.slides.bounds[index], |field| {
                            field.aria_label(label).disabled(!editable)
                        }))
                }))
            }))
            .child(
                row()
                    .pt_2()
                    .border_t_1()
                    .border_color(colors.line)
                    .child(div().font_weight(FontWeight::SEMIBOLD).child("Layers"))
                    .child(spacer())
                    .children([true, false].into_iter().map(|forward| {
                        let (id, icon, label) = if forward {
                            ("slides-layer-up", "chevron-up", "Bring Forward")
                        } else {
                            ("slides-layer-down", "chevron-down", "Send Backward")
                        };
                        self.slide_tool(id, icon, label, cx, move |view, window, cx| {
                            if let Some(shape) = view.selected_shape {
                                view.slide_command(
                                    SlideCommand::MoveLayer {
                                        slide: view.index,
                                        shape,
                                        forward,
                                    },
                                    window,
                                    cx,
                                );
                            }
                        })
                        .enabled(
                            index.is_some_and(|index| {
                                if forward {
                                    index + 1 < layout.shapes.len()
                                } else {
                                    index > 0
                                }
                            }) && !self.busy(),
                        )
                    })),
            )
            .children(layers)
            .when(self.slides.show_text_list, |panel| {
                panel.child(self.slide_text_list(colors, cx))
            })
    }

    fn slide_text_list(&self, colors: Colors, cx: &Context<Self>) -> Div {
        let paragraphs = self
            .opened
            .as_ref()
            .and_then(|opened| opened.edits.presentation())
            .and_then(|deck| deck.slides().get(self.index))
            .map(|slide| slide.paragraphs.as_slice())
            .unwrap_or_default();
        let start = self
            .paragraph_page
            .saturating_mul(crate::render::PARAGRAPHS);
        let total = paragraphs.len();
        col()
            .gap_1()
            .border_t_1()
            .border_color(colors.line)
            .pt_2()
            .child(div().font_weight(FontWeight::SEMIBOLD).child("Slide text"))
            .when(total > crate::render::PARAGRAPHS, |section| {
                section.child(
                    row()
                        .child(
                            self.slide_tool(
                                "slides-text-prev",
                                "chevron-left",
                                "Previous Text",
                                cx,
                                |view, _, cx| {
                                    view.paragraph_page = view.paragraph_page.saturating_sub(1);
                                    cx.notify();
                                },
                            )
                            .enabled(start > 0),
                        )
                        .child(
                            self.slide_tool(
                                "slides-text-next",
                                "chevron-right",
                                "More Text",
                                cx,
                                |view, _, cx| {
                                    view.paragraph_page += 1;
                                    cx.notify();
                                },
                            )
                            .enabled(start + crate::render::PARAGRAPHS < total),
                        ),
                )
            })
            .children(
                paragraphs
                    .iter()
                    .enumerate()
                    .skip(start)
                    .take(crate::render::PARAGRAPHS)
                    .map(|(index, text)| {
                        let target = Target::Paragraph(self.index, index);
                        let value = match self.slide_change(target) {
                            Some(DraftValue::Text(value)) => value,
                            _ => text,
                        };
                        action_button(
                            ("slides-edit-paragraph", index as u64),
                            "Edit paragraph",
                            cx.listener(move |view, _, window, cx| {
                                view.select(target, window, cx);
                                window.focus(&view.input.read(cx).focus_handle(cx), cx);
                            }),
                        )
                        .panel_selected(self.selection == Some(target))
                        .justify_start()
                        .child(
                            div()
                                .overflow_hidden()
                                .truncate()
                                .text_xs()
                                .child(crate::render::short_text(value, 90)),
                        )
                    }),
            )
            .when(
                self.slides.inline.is_none() && self.selection.is_some(),
                |panel| panel.child(self.edit_bar(colors, cx)),
            )
    }

    pub(crate) fn render_slide_area(
        &self,
        viewport: Size<Pixels>,
        colors: Colors,
        cx: &Context<Self>,
    ) -> Div {
        if self.slides.show_sorter {
            return div().flex_1().min_h_0().child(
                row()
                    .id("slides-sorter")
                    .size_full()
                    .overflow_y_scroll()
                    .p_3()
                    .gap_3()
                    .flex_wrap()
                    .items_start()
                    .bg(colors.canvas)
                    .children(
                        (0..self.tab_count())
                            .map(|index| self.slide_card(index, 164., true, colors, cx)),
                    ),
            );
        }
        let Some(layout) = self.slide_layout() else {
            return col().flex_1().p_4().child("There are no slides to edit.");
        };
        let show = self.slides.playback.playing();
        let width = (f32::from(viewport.width) - if show { 0. } else { 34. }) * self.slides.zoom;
        let height = (f32::from(viewport.height)
            - if show {
                34.
            } else if self.slides.notes.visible() {
                232.
            } else {
                145.
            })
        .max(90.)
            * self.slides.zoom;
        let weak = cx.weak_entity();
        let canvas = if show {
            self.slides
                .playback
                .image(self.index)
                .map_or_else(
                    || slide_canvas::thumbnail(layout, width, height, colors),
                    |image| {
                        let scale = (width / layout.size.width_emu as f32)
                            .min(height / layout.size.height_emu as f32);
                        div().flex_none().child(
                            img(image.clone())
                                .w(px(layout.size.width_emu as f32 * scale))
                                .h(px(layout.size.height_emu as f32 * scale))
                                .object_fit(ObjectFit::Contain),
                        )
                    },
                )
        } else {
            slide_canvas::canvas(
                layout,
                self.selected_shape,
                width,
                height,
                colors,
                self.slides.inline.map(|id| (id, self.input.clone())),
                move |action, window, cx| {
                    let _ =
                        weak.update(cx, |view, cx| view.slide_canvas_action(action, window, cx));
                },
            )
        };
        col()
            .flex_1()
            .min_h_0()
            .min_w_0()
            .bg(if show { black().into() } else { colors.canvas })
            .child(
                col()
                    .id("slides-stage")
                    .flex_1()
                    .min_h_0()
                    .overflow_scroll()
                    .items_center()
                    .justify_center()
                    .child(canvas),
            )
            .when(!show && self.slides.notes.visible(), |area| {
                area.child(
                    col()
                        .flex_none()
                        .p_2()
                        .gap_1()
                        .bg(colors.bg)
                        .border_t_1()
                        .border_color(colors.line)
                        .child(
                            row()
                                .child(
                                    div()
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .child("Speaker Notes"),
                                )
                                .child(spacer())
                                .child(
                                    self.slide_tool(
                                        "slides-apply-notes",
                                        "check",
                                        "Apply notes",
                                        cx,
                                        |view, window, cx| view.apply_slide_notes(window, cx),
                                    )
                                    .enabled(self.slide_notes_changed(cx) && !self.busy()),
                                )
                                .child(self.slide_tool(
                                    "slides-close-notes",
                                    "x",
                                    "Hide speaker notes",
                                    cx,
                                    |view, window, cx| view.toggle_slide_notes(window, cx),
                                )),
                        )
                        .child(
                            Textarea::new(&self.slides.notes.input)
                                .aria_label("Speaker Notes")
                                .h(px(64.))
                                .disabled(self.busy() || !self.slides.notes.ready()),
                        ),
                )
            })
    }

    fn toggle_slide_notes(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.slide_notes_changed(cx) {
            self.apply_slide_notes(window, cx);
            return;
        }
        self.slides.show_sorter = false;
        self.slides.notes.visibility = if self.slides.notes.visible() {
            NotesVisibility::Hidden
        } else {
            NotesVisibility::Visible
        };
        if self.slides.notes.visible() {
            self.clear_slide_notes(window, cx);
            self.refresh_slide_thumbnails(window, cx);
        }
        cx.notify();
    }

    fn toggle_slide_sorter(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        if self.allow_navigation(cx) {
            self.slides.show_sorter = !self.slides.show_sorter;
            cx.notify();
        }
    }

    fn play_slides(&mut self, start: usize, window: &mut Window, cx: &mut Context<Self>) {
        if !self.allow_navigation(cx) {
            return;
        }
        let Some(index) = self.visible_slide_at(start..) else {
            self.status = Some((false, "There are no visible slides from this point.".into()));
            cx.notify();
            return;
        };
        self.slides.playback.start();
        if !window.is_fullscreen() {
            self.slides.presentation_fullscreen = FullscreenOrigin::EnteredForPlayback;
            window.toggle_fullscreen();
        }
        self.slides.show_sorter = false;
        self.slides.inline = None;
        self.slides.zoom = 1.;
        if self.index != index {
            self.select_tab(index, window, cx);
        } else {
            self.render_deckcraft_slide(window, cx);
        }
        window.focus(&self.focus, cx);
        cx.notify();
    }

    fn visible_slide_at(&self, indices: impl Iterator<Item = usize>) -> Option<usize> {
        let deck = self.opened.as_ref()?.edits.presentation()?;
        indices
            .take_while(|index| *index < deck.slides().len())
            .find(|index| {
                let hidden = match self.slide_change(Target::Hidden(*index)) {
                    Some(DraftValue::Boolean(value)) => *value,
                    _ => deck.slides()[*index].hidden,
                };
                !hidden
            })
    }

    pub(crate) fn slide_show_key(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.embedded
            && event.keystroke.key == "escape"
            && (self.slides.playback.playing() || self.slides.inline.is_some() || self.slides.show_find)
        {
            self.cancel_slide_edit(window, cx);
            cx.stop_propagation();
            return;
        }
        if !self.slides.playback.playing() {
            return;
        }
        let next = match event.keystroke.key.as_str() {
            "right" | "space" | "pagedown" => self.visible_slide_at(self.index + 1..),
            "left" | "pageup" => self.visible_slide_at((0..self.index).rev()),
            _ => return,
        };
        if let Some(next) = next {
            self.select_tab(next, window, cx);
        }
        cx.stop_propagation();
    }

    pub(crate) fn slide_status_bar(
        &self,
        compact: bool,
        colors: Colors,
        cx: &Context<Self>,
    ) -> Div {
        let total = self.tab_count();
        let playing = self.slides.playback.playing();
        row()
            .h(px(35.))
            .flex_none()
            .px_2()
            .gap_1()
            .bg(colors.bg)
            .border_t_1()
            .border_color(colors.line)
            .child(
                self.slide_tool(
                    "office-prev-tab",
                    "chevron-left",
                    "Previous slide",
                    cx,
                    |view, window, cx| {
                        let previous = if view.slides.playback.playing() {
                            view.visible_slide_at((0..view.index).rev())
                        } else {
                            view.index.checked_sub(1)
                        };
                        if let Some(previous) = previous {
                            view.select_tab(previous, window, cx);
                        }
                    },
                )
                .enabled(!self.busy() && self.index > 0),
            )
            .child(
                div()
                    .text_size(px(12.))
                    .text_color(colors.muted)
                    .child(if total == 0 {
                        "No slides".to_owned()
                    } else {
                        format!("Slide {} of {total}", self.index + 1)
                    }),
            )
            .child(
                self.slide_tool(
                    "office-next-tab",
                    "chevron-right",
                    "Next slide",
                    cx,
                    |view, window, cx| {
                        let next = if view.slides.playback.playing() {
                            view.visible_slide_at(view.index + 1..)
                        } else {
                            Some(view.index + 1)
                        };
                        if let Some(next) = next {
                            view.select_tab(next, window, cx);
                        }
                    },
                )
                .enabled(!self.busy() && self.index + 1 < total),
            )
            .child(spacer())
            .when(playing, |bar| {
                bar.child(
                    self.slide_tool(
                        "slides-end-show",
                        "x",
                        "End Show",
                        cx,
                        |view, window, cx| view.cancel_slide_edit(window, cx),
                    )
                    .w_auto()
                    .labeled("", "End Show"),
                )
            })
            .when(!playing, |bar| {
                bar.child(
                    self.slide_tool("slides-notes", "notes", "Notes", cx, |view, window, cx| {
                        view.toggle_slide_notes(window, cx)
                    })
                    .when(!compact, |button| button.w_auto().labeled("", "Notes"))
                    .panel_selected(self.slides.notes.visible()),
                )
                .child(
                    self.slide_tool(
                        "slides-sort",
                        "grid-2x2",
                        "Slide Sorter",
                        cx,
                        |view, window, cx| view.toggle_slide_sorter(window, cx),
                    )
                    .panel_selected(self.slides.show_sorter),
                )
                .child(self.slide_tool(
                    "slides-play",
                    "scan",
                    "Play from Current Slide",
                    cx,
                    |view, window, cx| view.play_slides(view.index, window, cx),
                ))
                .when(!compact, |bar| {
                    bar.children(
                        [
                            (0.8, "slides-zoom-out", "minus", "Zoom Out"),
                            (1.25, "slides-zoom-in", "plus", "Zoom In"),
                        ]
                        .into_iter()
                        .map(|(factor, id, icon, label)| {
                            self.slide_tool(id, icon, label, cx, move |view, _, cx| {
                                view.slides.zoom = (view.slides.zoom * factor).clamp(0.25, 4.);
                                cx.notify();
                            })
                        }),
                    )
                })
                .child(
                    self.slide_tool("slides-fit", "maximize", "Fit Slide", cx, |view, _, cx| {
                        view.slides.zoom = 1.;
                        cx.notify();
                    })
                    .w_auto()
                    .labeled(
                        "",
                        if self.slides.zoom == 1. {
                            "Fit".to_owned()
                        } else {
                            format!("{:.0}%", self.slides.zoom * 100.)
                        },
                    ),
                )
            })
    }
}

impl OfficeView {
    pub(crate) fn slide_format_toolbar(
        &self,
        compact: bool,
        colors: Colors,
        cx: &Context<Self>,
    ) -> Div {
        use skaf_slides_engine::{Align, TextStyle};

        let paragraph = self
            .selected_slide_shape()
            .and_then(|shape| shape.paragraphs.first());
        let run = paragraph.and_then(|p| p.runs.first());
        let enabled = run.is_some() && !self.busy() && self.slides.inline.is_none();
        let font = run.and_then(|run| run.font.as_deref()).unwrap_or("Font");
        let size = run.map_or_else(
            || "Size".into(),
            |run| format!("{:.0}", f64::from(run.size) / 100.),
        );
        let bold = run.is_some_and(|run| run.bold);
        let italic = run.is_some_and(|run| run.italic);
        let underline = run.is_some_and(|run| run.underline);
        let bullets = paragraph.is_some_and(|p| p.bullets);
        let font_menu = self.slide_format_menu(
            "slide-font",
            font,
            "Font family",
            enabled,
            [
                "Aptos",
                "Calibri",
                "Arial",
                "Helvetica",
                "Georgia",
                "Verdana",
                "Times New Roman",
            ]
            .into_iter()
            .map(|value| (value.to_owned(), TextStyle::Font(value.to_owned())))
            .collect(),
            cx,
        );
        let size_menu = self.slide_format_menu(
            "slide-size",
            &size,
            "Font size",
            enabled,
            [10, 11, 12, 14, 18, 20, 24, 28, 32, 36, 40, 48, 56, 64, 72]
                .into_iter()
                .map(|value| (value.to_string(), TextStyle::Size(value * 100)))
                .collect(),
            cx,
        );
        let align_menu = self.slide_format_menu(
            "slide-align",
            "Align",
            "Text alignment",
            enabled,
            [
                ("Left", Align::Left),
                ("Center", Align::Center),
                ("Right", Align::Right),
            ]
            .into_iter()
            .map(|(label, value)| (label.to_owned(), TextStyle::Alignment(value)))
            .collect(),
            cx,
        );
        let color_menu = self.slide_format_menu(
            "slide-color",
            "Color",
            "Text color",
            enabled,
            [
                ("Black", 0x000000),
                ("White", 0xffffff),
                ("Gray", 0x666666),
                ("Blue", 0x2458a6),
                ("Red", 0xb4232a),
                ("Green", 0x236847),
                ("Orange", 0xb55212),
            ]
            .into_iter()
            .map(|(label, value)| (label.to_owned(), TextStyle::Color(value)))
            .collect(),
            cx,
        );
        let compact_menu = self.slide_format_menu(
            "slide-format-more",
            "More",
            "More text formatting",
            enabled,
            ["Aptos", "Calibri", "Arial", "Georgia", "Verdana"]
                .into_iter()
                .map(|name| (name.to_owned(), TextStyle::Font(name.to_owned())))
                .chain([
                    ("Align left".to_owned(), TextStyle::Alignment(Align::Left)),
                    ("Center".to_owned(), TextStyle::Alignment(Align::Center)),
                    ("Align right".to_owned(), TextStyle::Alignment(Align::Right)),
                    ("Black text".to_owned(), TextStyle::Color(0x000000)),
                    ("White text".to_owned(), TextStyle::Color(0xffffff)),
                    ("Blue text".to_owned(), TextStyle::Color(0x2458a6)),
                ])
                .collect(),
            cx,
        );
        row()
            .debug_selector(|| "slides-format-tools".into())
            .gap_1()
            .min_w_0()
            .when(!compact, |bar| bar.child(font_menu))
            .child(size_menu)
            .children(
                [
                    (
                        "slides-format-bold",
                        "bold",
                        "Bold",
                        TextStyle::Bold(!bold),
                        bold,
                    ),
                    (
                        "slides-format-italic",
                        "italic",
                        "Italic",
                        TextStyle::Italic(!italic),
                        italic,
                    ),
                    (
                        "slides-format-under",
                        "underline",
                        "Underline",
                        TextStyle::Underline(!underline),
                        underline,
                    ),
                ]
                .into_iter()
                .map(|(id, icon, label, style, on)| {
                    self.slide_tool(id, icon, label, cx, move |view, window, cx| {
                        view.change_slide_style(style.clone(), window, cx);
                    })
                    .enabled(enabled)
                    .panel_selected(on)
                }),
            )
            .when(!compact, |bar| {
                bar.child(div().w(px(1.)).h(px(18.)).bg(colors.line))
                    .child(color_menu)
                    .child(align_menu)
            })
            .when(compact, |bar| bar.child(compact_menu))
            .child(
                self.slide_tool(
                    "slides-format-bullets",
                    "list",
                    "Bullets",
                    cx,
                    move |view, window, cx| {
                        view.change_slide_style(TextStyle::Bullets(!bullets), window, cx);
                    },
                )
                .enabled(enabled)
                .panel_selected(bullets),
            )
    }

    fn slide_format_menu(
        &self,
        id: &'static str,
        label: &str,
        hint: &'static str,
        enabled: bool,
        choices: Vec<(String, skaf_slides_engine::TextStyle)>,
        cx: &Context<Self>,
    ) -> impl IntoElement {
        Popover::new(id)
            .trigger(
                action_button(id, hint, |_, _, _| {})
                    .outline()
                    .h(px(28.))
                    .px_2()
                    .gap_1()
                    .child(div().max_w(px(96.)).truncate().child(label.to_owned()))
                    .child(ui::icon("chevron-down", 12.))
                    .enabled(enabled),
            )
            .open(self.slides.format_menu == Some(id))
            .on_open_change(cx.listener(move |view, open: &bool, _, cx| {
                view.slides.format_menu = open.then_some(id);
                cx.notify();
            }))
            .child(
                col()
                    .id(id)
                    .max_h(px(268.))
                    .overflow_y_scroll()
                    .p_1()
                    .children(
                        choices
                            .into_iter()
                            .enumerate()
                            .map(|(index, (label, style))| {
                                action_button(
                                    ("slides-format-value", index as u64),
                                    label.clone(),
                                    cx.listener(move |view, _, window, cx| {
                                        view.slides.format_menu = None;
                                        view.change_slide_style(style.clone(), window, cx);
                                        cx.notify();
                                    }),
                                )
                                .labeled("", label)
                                .justify_start()
                            }),
                    ),
            )
    }

    fn change_slide_style(
        &mut self,
        style: skaf_slides_engine::TextStyle,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(shape) = self.selected_shape {
            self.slide_command(
                SlideCommand::SetTextStyle {
                    slide: self.index,
                    shape,
                    style,
                },
                window,
                cx,
            );
        }
    }
}
