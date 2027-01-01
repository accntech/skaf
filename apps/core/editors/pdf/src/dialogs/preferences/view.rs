use super::*;
use gpui_component::menu::DropdownMenu as _;

impl Setup {
    fn actions(&self, width: f32, cx: &Context<Editor>) -> Div {
        let close = btn(
            "close-settings",
            "x",
            "Close settings",
            Command::Dismiss,
            cx,
        );
        if self.section == About {
            return row().child(close);
        }
        let confirming = self.confirm == Some("reset-section");
        let label = if confirming {
            if width < 500. {
                "Reset?"
            } else {
                "Restore defaults"
            }
        } else if width < 500. {
            "Reset"
        } else {
            "Reset section"
        };
        row()
            .gap(px(5.))
            .child(
                ::ui::action_button(
                    "reset-section",
                    label,
                    cx.listener(move |e, _, w, cx| {
                        if confirming {
                            if let Some(setup) =
                                e.dialog.as_mut().and_then(|d| d.body.settings_mut())
                            {
                                setup.confirm = None;
                                setup.reset(w, cx);
                                e.save_settings(w, cx);
                            }
                        } else {
                            e.arm_settings_action("reset-section", cx);
                        }
                    }),
                )
                .h(px(32.))
                .px(px(7.))
                .gap(px(6.))
                .when(width >= 500., |b| b.child(icon("restart", 15.)))
                .child(label)
                .tip("Restore defaults for this section"),
            )
            .child(close)
    }

    pub(in crate::dialogs) fn view(
        &self,
        c: Colors,
        width: f32,
        w: &mut Window,
        cx: &mut Context<Editor>,
    ) -> Stateful<Div> {
        let compact = width < 700.;
        let title = SECTIONS
            .iter()
            .find(|s| s.0 == self.section)
            .map_or("Settings", |section| section.1);
        let autosave = || {
            div()
                .text_size(px(12.))
                .line_height(px(17.))
                .text_color(c.muted)
                .child("Changes save automatically")
        };
        let nav = if compact {
            let editor = cx.weak_entity();
            let selected = self.section;
            let trigger_width = px(if width < 350. { 136. } else { 156. });
            row()
                .px(px(16.))
                .py(px(12.))
                .justify_between()
                .child(
                    ::ui::Button::new("settings-sections", format!("Settings section, {title}"))
                        .track_focus(&self.nav_focus)
                        .outline()
                        .h(px(36.))
                        .w(trigger_width)
                        .flex_none()
                        .px(px(8.))
                        .child(
                            row()
                                .w_full()
                                .justify_between()
                                .child(title)
                                .child(icon("chevron-down", 15.)),
                        )
                        .choice_menu(move |mut menu, _, _| {
                            menu = menu
                                .accessibility_label("Settings section")
                                .min_w(trigger_width)
                                .max_w(trigger_width);
                            for (section, label, _) in SECTIONS {
                                let editor = editor.clone();
                                menu = menu.item(
                                    PopupMenuItem::new(label)
                                        .checked(section == selected)
                                        .on_click(move |_, w, cx| {
                                            _ = editor.update(cx, |e, cx| {
                                                e.select_settings_section(section, w, cx)
                                            });
                                        }),
                                );
                            }
                            menu
                        }),
                )
                .child(self.actions(width, cx))
                .flex_none()
                .into_any_element()
        } else {
            let sections = col()
                .id("settings-sections")
                .overflow_y_scroll()
                .min_h_0()
                .flex_none()
                .w(px(192.))
                .border_r_1()
                .border_color(c.line)
                .px(px(12.))
                .py(px(22.))
                .gap(px(3.))
                .child(
                    row()
                        .h(px(30.))
                        .flex_none()
                        .gap(px(9.))
                        .pl(px(8.))
                        .mb(px(18.))
                        .child(::ui::brand_icon(24.))
                        .text_size(px(16.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .child("Settings"),
                )
                .children(SECTIONS.map(|(section, label, symbol)| {
                    ::ui::action_button(
                        SharedString::from(format!("section-{label}")),
                        label,
                        cx.listener(move |e, _, w, cx| e.select_settings_section(section, w, cx)),
                    )
                    .when(section == self.section, |b| b.track_focus(&self.nav_focus))
                    .selected(section == self.section)
                    .h(px(36.))
                    .flex_none()
                    .gap(px(10.))
                    .px(px(10.))
                    .w_full()
                    .justify_start()
                    .child(icon(symbol, 17.))
                    .child(label)
                }))
                .child(spacer())
                .when(self.section != About, |s| {
                    s.child(autosave().pl(px(8.)).pt(px(12.)).flex_none())
                });
            ::ui::smooth_scroll(sections).into_any_element()
        };
        let available = width.min(916.) - if compact { 24. } else { 216. };
        let panel = PanelView {
            setup: self,
            c,
            cx,
            narrow: available < 470.,
        };
        let content = match self.section {
            General => panel.general(),
            Appearance => self.appearance.view(c, available, &self.draft, w, cx),
            Reading => panel.reading(),
            Editing => panel.editing(),
            Saving => panel.saving(),
            Privacy => panel.privacy(),
            Accessibility => panel.accessibility(),
            About => panel.about(),
        };
        let pad = px(if compact { 16. } else { 24. });
        col().id("dialog-body").min_h_0().flex_1().child(
            div()
                .flex()
                .flex_1()
                .min_h_0()
                .when(compact, |s| s.flex_col())
                .child(nav)
                .child(
                    col()
                        .flex_1()
                        .min_w_0()
                        .min_h_0()
                        .pb(px(10.))
                        .when(!compact, |s| {
                            s.child(
                                row()
                                    .px(pad)
                                    .pt(px(20.))
                                    .justify_between()
                                    .flex_none()
                                    .child(
                                        div()
                                            .text_size(px(20.))
                                            .line_height(px(28.))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .child(title),
                                    )
                                    .child(self.actions(width, cx)),
                            )
                        })
                        .child(
                            div()
                                .relative()
                                .min_h_0()
                                .flex_1()
                                .child(::ui::smooth_scroll_with(
                                    gpui_component::scroll::Scrollbar::bind_scroll_parent(
                                        col()
                                            .id(("settings-content", self.section as usize))
                                            .track_scroll(&self.scroll)
                                            .overflow_y_scroll()
                                            .size_full()
                                            .px(pad)
                                            .pb(pad)
                                            .child(content)
                                            .when(compact && self.section != About, |s| {
                                                s.child(autosave().mt(px(20.)).flex_none())
                                            }),
                                        Rc::new(self.scroll.clone()),
                                        gpui_component::scroll::ScrollbarAxis::Vertical,
                                    ),
                                    &self.scroll,
                                ))
                                .child(
                                    div().absolute().inset_0().child(
                                        gpui_component::scroll::Scrollbar::vertical(&self.scroll)
                                            .mode(gpui_component::scroll::ScrollbarMode::Always)
                                            .viewport_from_layout(),
                                    ),
                                ),
                        ),
                ),
        )
    }
}
