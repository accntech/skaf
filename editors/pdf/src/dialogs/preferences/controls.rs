use super::*;
use gpui_component::menu::DropdownMenu as _;

impl PanelView<'_> {
    pub(super) fn group(&self, label: &'static str, rows: impl IntoIterator<Item = Div>) -> Div {
        col()
            .mt(px(18.))
            .gap(px(7.))
            .flex_none()
            .child(
                div()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_size(px(14.))
                    .child(label),
            )
            .child(
                col()
                    .flex_none()
                    .squircle_frame(px(10.), self.c.bg, self.c.line)
                    .children(rows.into_iter().enumerate().map(|(i, r)| {
                        r.when(i != 0, |r| r.border_t_1().border_color(self.c.line))
                    })),
            )
    }

    pub(super) fn line(&self, label: &'static str, control: impl IntoElement) -> Div {
        row()
            .justify_between()
            .flex_wrap()
            .px(px(13.))
            .py(px(7.))
            .min_h(px(48.))
            .gap(px(6.))
            .child(div().min_w_0().child(label))
            .child(control)
    }

    pub(super) fn hint(&self, text: impl Into<SharedString>) -> Div {
        div()
            .mt(px(7.))
            .text_size(px(12.))
            .line_height(px(17.))
            .text_color(self.c.muted)
            .child(text.into())
    }

    pub(super) fn toggle(
        &self,
        label: &'static str,
        checked: bool,
        set: fn(&mut Preferences, bool),
    ) -> Div {
        self.line(
            label,
            div()
                .when(cfg!(test), |d| d.debug_selector(|| label.into()))
                .child(
                    Switch::new(label)
                        .accessibility_label(label)
                        .checked(checked)
                        .on_change(self.cx.listener(move |e, checked: &bool, w, cx| {
                            change(e, w, cx, |s, _| set(&mut s.draft, *checked))
                        })),
                ),
        )
    }

    pub(super) fn choices<T: Copy + PartialEq + 'static>(
        &self,
        label: &'static str,
        value: T,
        choices: impl IntoIterator<Item = (T, &'static str)>,
        set: fn(&mut Preferences, T),
    ) -> Div {
        let choices = choices.into_iter().collect::<Vec<_>>();
        let current = choices
            .iter()
            .find(|(v, _)| *v == value)
            .map_or("Choose…", |v| v.1);
        let editor = self.cx.weak_entity();
        let width = px(if self.narrow { 156. } else { 186. });
        self.line(
            label,
            ::ui::Button::new(label, format!("{label}, {current}"))
                .outline()
                .w(width)
                .flex_none()
                .h(px(32.))
                .px(px(8.))
                .child(
                    row()
                        .w_full()
                        .justify_between()
                        .child(current)
                        .child(icon("chevron-down", 14.)),
                )
                .choice_menu(move |mut menu, _, _| {
                    menu = menu.accessibility_label(label).min_w(width).max_w(width);
                    for &(v, name) in &choices {
                        let editor = editor.clone();
                        menu = menu.item(PopupMenuItem::new(name).checked(v == value).on_click(
                            move |_, w, cx| {
                                _ = editor.update(cx, |e, cx| {
                                    change(e, w, cx, |s, _| set(&mut s.draft, v))
                                });
                            },
                        ));
                    }
                    menu
                }),
        )
    }

    pub(super) fn field(
        &self,
        label: &'static str,
        input: &Entity<InputState>,
        number: Option<Field>,
    ) -> Div {
        let error = self.setup.validation(input, self.cx);
        let invalid = error.is_some();
        let field = if let Some(number) = number {
            let (min, max, fallback, unit) = match number {
                Field::RecentLimit => (1., 100., self.setup.draft.recent_limit as f64, ""),
                Field::Dpi => (
                    f64::from(*crate::saving::IMAGE_DPI.start()),
                    f64::from(*crate::saving::IMAGE_DPI.end()),
                    f64::from(self.setup.draft.saving.dpi),
                    "dpi",
                ),
                Field::Quality => (
                    1.,
                    100.,
                    f64::from(self.setup.draft.saving.jpeg_quality),
                    "%",
                ),
            };
            ::ui::NumberControl::new(input, label, unit)
                .invalid(invalid)
                .range(min, max, 1.)
                .fallback(fallback)
                .digits_only()
                .build()
                .w(px(112.))
        } else {
            ::ui::field(input, invalid, |i| i.aria_label(label)).w(px(if self.narrow {
                168.
            } else {
                198.
            }))
        };
        self.line(label, field.m(px(-::ui::FIELD_GUTTER)))
            .when_some(error, |s, msg| {
                s.child(
                    div()
                        .w_full()
                        .text_color(self.c.danger)
                        .text_size(px(12.))
                        .child(msg),
                )
            })
    }

    pub(super) fn action(
        &self,
        id: &'static str,
        name: &'static str,
        action: fn(&mut Setup),
    ) -> ::ui::Button {
        let confirmed = self.setup.confirm == Some(id);
        let label = if confirmed {
            format!("{name}?")
        } else {
            name.to_owned()
        };
        ::ui::action_button(
            id,
            label.clone(),
            self.cx.listener(move |e, _, w, cx| {
                if confirmed {
                    change(e, w, cx, |s, _| action(s));
                } else {
                    e.arm_settings_action(id, cx);
                }
            }),
        )
        .outline()
        .h(px(32.))
        .px(px(10.))
        .child(label)
    }
}
