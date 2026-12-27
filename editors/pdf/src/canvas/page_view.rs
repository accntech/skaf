use super::*;
use gpui_component::{
    Side,
    menu::{DropdownMenu as _, PopupMenuItem},
    popover::Popover,
};

impl Editor {
    // Accumulate quick clicks against the requested zoom, not an intermediate frame.
    pub(crate) fn zoom_target(&self) -> f32 {
        if let Some(tab) = self.word() {
            return tab.zoom_target();
        }
        match self
            .active
            .and_then(|id| self.tabs.get(&id))
            .map(|view| view.zoom)
        {
            Some(Zoom::Scale(scale)) => scale,
            _ => self.scale,
        }
    }

    fn view_continuous(&self) -> bool {
        self.word()
            .map_or_else(|| self.continuous(), |tab| tab.view.continuous)
    }

    pub(crate) fn page_view_button(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let trigger =
            ::ui::action_button("page-view", "Page view", |_, _, cx| cx.stop_propagation())
                .tool_icon("continuous-scroll", "Page view")
                .selected(self.view_continuous());
        self.page_view_menu(trigger, cx)
    }

    fn page_view_menu(
        &self,
        trigger: ::ui::Button,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        let editor = cx.weak_entity();
        let continuous = self.view_continuous();
        let pdf = self.word().is_none();
        let focus = self.focus_mode.is_some();
        let auto_hide = self.prefs.reading.auto_hide_page_toolbar;
        trigger
            .dropdown_menu_with_anchor(Anchor::BottomRight, move |menu, _, _| {
                let item = |symbol, label: &'static str, command: Command| {
                    let editor = editor.clone();
                    PopupMenuItem::new(label)
                        .icon(icon(symbol, 16.))
                        .on_click(move |_, w, cx| {
                            _ = editor
                                .update(cx, |editor, cx| editor.dispatch(command.clone(), w, cx));
                        })
                };
                let zoom_editor = editor.clone();
                menu.accessibility_label("Page view")
                    .min_w(px(214.))
                    .check_side(Side::Right)
                    .item(item("fit-page", "Fit page", Command::Fit))
                    .item(item("move-horizontal", "Fit width", Command::Width))
                    .separator()
                    .item(item("minus", "Zoom out", Command::Zoom(1. / 1.2)))
                    .item(item("plus", "Zoom in", Command::Zoom(1.2)))
                    .item(item("actual-size", "Actual size", Command::Actual))
                    .item(
                        PopupMenuItem::new("Set zoom…")
                            .icon(icon("percent", 16.))
                            .on_click(move |_, w, cx| {
                                _ = zoom_editor
                                    .update(cx, |editor, cx| editor.open_zoom_input(w, cx));
                            }),
                    )
                    .separator()
                    .item(
                        item(
                            "continuous-scroll",
                            "Continuous scrolling",
                            Command::ToggleContinuous,
                        )
                        .checked(continuous),
                    )
                    .when(pdf, |menu| {
                        menu.item(
                            item("focus", "Focus mode", Command::ToggleFocusMode).checked(focus),
                        )
                    })
                    .when(!focus, |mut menu| {
                        menu = menu.separator().label("Page toolbar");
                        for (value, label) in [(false, "Normal"), (true, "Auto-hide")] {
                            let editor = editor.clone();
                            menu = menu.item(
                                PopupMenuItem::new(label)
                                    .checked(auto_hide == value)
                                    .on_click(move |_, w, cx| {
                                        _ = editor.update(cx, |editor, cx| {
                                            editor.set_page_toolbar_auto_hide(value, w, cx);
                                        });
                                    }),
                            );
                        }
                        menu
                    })
            })
            .on_open_change(cx.listener(Self::page_toolbar_menu_changed))
    }

    pub(crate) fn page_toolbar_visibility_button(
        &self,
        target: Pixels,
        cx: &Context<Self>,
    ) -> ::ui::Button {
        let auto_hide = self.prefs.reading.auto_hide_page_toolbar;
        let (symbol, tip) = if auto_hide {
            ("pin-off", "Pin page toolbar to keep it visible")
        } else {
            ("pin", "Unpin page toolbar to auto-hide")
        };
        ::ui::action_button(
            "page-toolbar-auto-hide",
            "Auto-hide page toolbar",
            cx.listener(move |editor, _, w, cx| {
                cx.stop_propagation();
                editor.set_page_toolbar_auto_hide(!auto_hide, w, cx);
            }),
        )
        .tool_icon(symbol, tip)
        .size(target)
        .selected(auto_hide)
    }

    fn set_page_toolbar_auto_hide(&mut self, value: bool, _w: &mut Window, cx: &mut Context<Self>) {
        if self.prefs.reading.auto_hide_page_toolbar == value {
            return;
        }
        let mut prefs = self.prefs.clone();
        prefs.reading.auto_hide_page_toolbar = value;
        if let Err(error) = prefs.persist() {
            self.notice_error(error, cx);
            return;
        }
        self.prefs = prefs;
        cx.notify();
    }

    fn open_zoom_input(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let value = format!("{:.0}", self.zoom_target() * 100.);
        let input = cx.new(|cx| {
            InputState::new(w, cx)
                .default_value(value)
                .validate(|text, _| crate::ui::digits_only(text))
        });
        input.update(cx, |field, cx| {
            field.focus(w, cx);
            field.select_all(w, cx);
        });
        cx.subscribe_in(&input, w, |editor, _, event, w, cx| match event {
            InputEvent::PressEnter { .. } => editor.apply_zoom_input(w, cx),
            InputEvent::Change => cx.notify(),
            _ => {}
        })
        .detach();
        self.page_toolbar.zoom_input = Some(input);
        cx.notify();
    }

    fn zoom_percent(&self, cx: &App) -> Option<u16> {
        self.page_toolbar
            .zoom_input
            .as_ref()?
            .read(cx)
            .value()
            .parse()
            .ok()
            .filter(|v| (12..=600).contains(v))
    }

    fn apply_zoom_input(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if let Some(percent) = self.zoom_percent(cx) {
            self.page_toolbar.zoom_input = None;
            self.dispatch(Command::ZoomTo(f32::from(percent) / 100.), w, cx);
        } else if let Some(input) = &self.page_toolbar.zoom_input {
            input.update(cx, |field, cx| field.select_all(w, cx));
        }
    }

    pub(crate) fn zoom_button(&self, compact: bool, cx: &Context<Self>) -> AnyElement {
        let percent = self
            .word()
            .map_or(self.scale * 100., |tab| tab.zoom_percent());
        let label = if compact { "Page view" } else { "Set zoom" };
        let trigger = ::ui::action_button(
            "zoom",
            format!("{label}, {percent:.0} percent"),
            |_, _, cx| cx.stop_propagation(),
        )
        .tip(label)
        .h(px(if compact { 44. } else { 28. }))
        .w(px(if compact { 62. } else { 52. }))
        .gap(px(3.))
        .justify_center()
        .font_weight(FontWeight::MEDIUM)
        .child(format!("{percent:.0}%"))
        .when(compact, |s| s.child(icon("chevron-down", 12.)));
        let input = self.page_toolbar.zoom_input.as_ref();
        if compact && input.is_none() {
            return self.page_view_menu(trigger, cx).into_any_element();
        }
        Popover::new("zoom-popover")
            .anchor(Anchor::BottomCenter)
            .offset(px(8.))
            .trigger(trigger)
            .open(input.is_some())
            .on_open_change(cx.listener(|editor, open: &bool, w, cx| {
                if *open {
                    editor.open_zoom_input(w, cx);
                } else {
                    // The menu that opened the input may already have disappeared.
                    if let Some(input) = editor.page_toolbar.zoom_input.take()
                        && input.focus_handle(cx).is_focused(w)
                    {
                        w.focus(&editor.focus, cx);
                    }
                    cx.notify();
                }
            }))
            .when_some(input, |popup, input| {
                let valid = self.zoom_percent(cx).is_some();
                let c = self.colors();
                popup.track_focus(&input.focus_handle(cx)).child(
                    col()
                        .id("zoom-input")
                        .debug_selector(|| "zoom-input".into())
                        .gap(px(4.))
                        .text_color(c.fg)
                        .child(
                            row()
                                .gap(px(8.))
                                .child("Zoom")
                                .child(
                                    ::ui::NumberControl::new(input, "Zoom", "%")
                                        .digits_only()
                                        .range(12., 600., 1.)
                                        .fallback(f64::from(percent.round()))
                                        .invalid(!valid)
                                        .height(px(30.))
                                        .build()
                                        .w(px(108.))
                                        .mx(px(-4.)),
                                )
                                .child(
                                    ::ui::action_button(
                                        "apply-zoom",
                                        "Apply zoom",
                                        cx.listener(|editor, _, w, cx| {
                                            editor.apply_zoom_input(w, cx)
                                        }),
                                    )
                                    .enabled(valid)
                                    .primary()
                                    .h(px(30.))
                                    .px(px(10.))
                                    .child("Apply"),
                                ),
                        )
                        .child(
                            div()
                                .text_size(px(12.))
                                .text_color(if valid { c.muted } else { c.danger })
                                .child("Enter a whole number from 12 to 600."),
                        ),
                )
            })
            .into_any_element()
    }
}
