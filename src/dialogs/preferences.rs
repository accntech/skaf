//! Apply valid preferences independently. Incomplete text stays local to the field.
use super::*;
use crate::{
    document::Startup,
    editing::Paper,
    reading::DefaultZoom,
    saving::{Destination, ImageKind},
    settings::Recovery,
};
use gpui_component::{
    menu::{DropdownMenu as _, PopupMenuItem},
    switch::Switch,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Section {
    General,
    Appearance,
    Reading,
    Editing,
    Saving,
    Privacy,
    Accessibility,
    About,
}

use Section::{About, Accessibility, Appearance, Editing, General, Privacy, Reading, Saving};

const SECTIONS: [(Section, &str, &str); 8] = [
    (General, "General", "settings"),
    (Appearance, "Appearance", "palette"),
    (Reading, "Reading", "book-open"),
    (Editing, "Editing", "pencil"),
    (Saving, "Saving", "save"),
    (Privacy, "Privacy", "shield"),
    (Accessibility, "Accessibility", "accessibility"),
    (About, "About", "info"),
];

pub(super) struct Setup {
    section: Section,
    draft: Preferences,
    pub(super) appearance: appearance::Setup,
    author: Entity<InputState>,
    limit: Entity<InputState>,
    dpi: Entity<InputState>,
    quality: Entity<InputState>,
    canvas: Entity<InputState>,
    reset_styles: bool,
    confirm: Option<&'static str>,
    nav_focus: FocusHandle,
    pending: Option<Task<()>>,
    scroll: ScrollHandle,
}

impl Setup {
    pub(super) fn new(
        prefs: &Preferences,
        section: Section,
        w: &mut Window,
        cx: &mut Context<Editor>,
    ) -> Self {
        let nav_focus = cx.focus_handle().tab_stop(true);
        w.focus(&nav_focus, cx);
        let mut input = |value: String, hint: &'static str, number: bool| {
            let input = cx.new(|cx| {
                let input = InputState::new(w, cx)
                    .default_value(value)
                    .placeholder(hint);
                if number {
                    input.validate(|s, _| digits_only(s))
                } else {
                    input
                }
            });
            cx.subscribe_in(&input, w, |e, field, event, w, cx| {
                let Some(setup) = e.dialog.as_ref().and_then(|d| d.settings.as_ref()) else {
                    return;
                };
                match event {
                    InputEvent::PressEnter { .. } | InputEvent::Blur => e.save_settings(w, cx),
                    // A partial number can permanently prune history. Wait for Enter or blur.
                    InputEvent::Change if field == &setup.limit => cx.notify(),
                    InputEvent::Change => e.schedule_settings(w, cx),
                    _ => cx.notify(),
                }
            })
            .detach();
            input
        };
        Self {
            draft: prefs.clone(),
            section,
            author: input(prefs.comment_author.clone(), "User", false),
            limit: input(prefs.recent_limit.to_string(), "12", true),
            dpi: input(prefs.saving.dpi.to_string(), "144", true),
            quality: input(prefs.saving.jpeg_quality.to_string(), "90", true),
            canvas: input(
                prefs
                    .canvas_color
                    .map(|v| format!("#{v:06X}"))
                    .unwrap_or_default(),
                "Theme default",
                false,
            ),
            appearance: appearance::Setup::new(prefs, w, cx),
            reset_styles: false,
            confirm: None,
            nav_focus,
            pending: None,
            scroll: ScrollHandle::new(),
        }
    }

    fn number(
        input: &Entity<InputState>,
        range: std::ops::RangeInclusive<u32>,
        cx: &App,
    ) -> Option<u32> {
        input
            .read(cx)
            .value()
            .parse()
            .ok()
            .filter(|n| range.contains(n))
    }

    fn values(&self, cx: &App) -> Preferences {
        let mut prefs = self.draft.clone();
        self.appearance.update(&mut prefs, cx);
        if prefs.remember_recent
            && let Some(n) = Self::number(&self.limit, 1..=100, cx)
        {
            prefs.recent_limit = n as usize;
        }
        if let Some(n) = Self::number(&self.dpi, crate::saving::IMAGE_DPI, cx) {
            prefs.saving.dpi = n;
        }
        if prefs.saving.image_format == ImageKind::Jpeg
            && let Some(n) = Self::number(&self.quality, 1..=100, cx)
        {
            prefs.saving.jpeg_quality = n as u8;
        }
        if let Ok(name) = Preferences::validate_author(&self.author.read(cx).value()) {
            prefs.comment_author = name.into();
        }
        let canvas = self.canvas.read(cx).value();
        if canvas.trim().is_empty() {
            prefs.canvas_color = None;
        } else if let Some(color) = ui::color::hex_color(&canvas) {
            prefs.canvas_color = Some(ui::color::color_number(color));
        }
        if prefs.startup != Startup::Restore {
            prefs.open_tabs.clear();
        }
        if prefs.saving.destination != Destination::LastUsed {
            prefs.saving.last_folder = None;
        }
        prefs.prune_history();
        prefs
    }

    fn validation(&self, field: &Entity<InputState>, cx: &App) -> Option<&'static str> {
        if field == &self.author && Preferences::validate_author(&field.read(cx).value()).is_err() {
            Some("Use up to 100 characters on one line.")
        } else if field == &self.limit && Self::number(field, 1..=100, cx).is_none() {
            Some("Enter a limit from 1 to 100.")
        } else if field == &self.dpi && Self::number(field, crate::saving::IMAGE_DPI, cx).is_none()
        {
            Some("Enter 18 to 1,200 DPI.")
        } else if field == &self.quality && Self::number(field, 1..=100, cx).is_none() {
            Some("Enter a quality from 1 to 100%.")
        } else if field == &self.canvas
            && !field.read(cx).value().trim().is_empty()
            && ui::color::hex_color(&field.read(cx).value()).is_none()
        {
            Some("Use a hex color such as #EEEEEE or leave blank.")
        } else {
            None
        }
    }

    fn reset(&mut self, w: &mut Window, cx: &mut Context<Editor>) {
        let defaults = Preferences::default();
        let p = &mut self.draft;
        let mut set = |field: &Entity<InputState>, value: &'static str| {
            field.update(cx, |i, cx| i.set_value(value, w, cx))
        };
        match self.section {
            General => {
                p.startup = defaults.startup;
                p.editing.paper = defaults.editing.paper;
                p.editing.landscape = false;
                p.reading.show_sidebar = true;
                p.reading.show_tools = true;
            }
            Appearance => {
                self.appearance = appearance::Setup::new(
                    &Preferences {
                        follow_system: true,
                        ..defaults
                    },
                    w,
                    cx,
                )
            }
            Reading => {
                p.reading.zoom = defaults.reading.zoom;
                p.reading.continuous = false;
                p.reading.remember_page = false;
                p.reading.remember_zoom = false;
                p.reading.always_show_focus_toolbar = false;
                set(&self.canvas, "");
            }
            Editing => {
                p.alignment = defaults.alignment;
                p.editing.remember_markup_styles = defaults.editing.remember_markup_styles;
                self.reset_styles = true;
                set(&self.author, "");
            }
            Saving => {
                p.saving = defaults.saving;
                p.recovery_minutes = 0;
                set(&self.dpi, "144");
                set(&self.quality, "90");
            }
            Privacy => {
                p.remember_recent = true;
                set(&self.limit, "12");
            }
            Accessibility => {
                p.increase_contrast = false;
                p.reduce_motion = false;
                p.crosshair = None;
            }
            About => {}
        }
    }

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
                ui::action_button(
                    "reset-section",
                    label,
                    cx.listener(move |e, _, w, cx| {
                        if confirming {
                            if let Some(setup) = e.dialog.as_mut().and_then(|d| d.settings.as_mut())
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
                .when(width >= 500., |b| b.child(icon("rotate-ccw", 15.)))
                .child(label)
                .tip("Restore defaults for this section"),
            )
            .child(close)
    }

    pub(super) fn view(&self, c: Colors, width: f32, cx: &Context<Editor>) -> Stateful<Div> {
        let compact = width < 700.;
        let title = SECTIONS.iter().find(|s| s.0 == self.section).unwrap().1;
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
            row()
                .px(px(16.))
                .py(px(12.))
                .justify_between()
                .border_b_1()
                .border_color(c.line)
                .child(
                    ui::Button::new("settings-sections", format!("Settings section, {title}"))
                        .track_focus(&self.nav_focus)
                        .outline()
                        .h(px(36.))
                        .w(px(if width < 350. { 136. } else { 156. }))
                        .px(px(10.))
                        .child(
                            row()
                                .w_full()
                                .justify_between()
                                .child(title)
                                .child(icon("chevrons-up-down", 15.)),
                        )
                        .dropdown_menu_with_anchor(Anchor::TopLeft, move |mut menu, _, _| {
                            menu = menu.accessibility_label("Settings section").min_w(px(172.));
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
            col()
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
                        .child(ui::brand_icon(24.))
                        .text_size(px(16.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .child("Settings"),
                )
                .children(SECTIONS.map(|(section, label, symbol)| {
                    ui::action_button(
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
                })
                .into_any_element()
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
            Appearance => self.appearance.view(c, available, &self.draft, cx),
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
                                .child(gpui_component::scroll::Scrollbar::bind_scroll_parent(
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

fn change(
    e: &mut Editor,
    w: &mut Window,
    cx: &mut Context<Editor>,
    f: impl FnOnce(&mut Setup, &mut Context<Editor>),
) {
    if let Some(dialog) = &mut e.dialog
        && let Some(setup) = &mut dialog.settings
    {
        dialog.error = None;
        setup.confirm = None;
        f(setup, cx);
        e.save_settings(w, cx);
    }
}

impl Editor {
    pub(crate) fn select_settings_section(
        &mut self,
        section: Section,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(dialog) = &mut self.dialog
            && let Some(setup) = &mut dialog.settings
        {
            dialog.error = None;
            setup.confirm = None;
            setup.section = section;
            setup.scroll.set_offset(Point::default());
            w.focus(&setup.nav_focus, cx);
            cx.notify();
        }
    }

    fn arm_settings_action(&mut self, id: &'static str, cx: &mut Context<Self>) {
        if let Some(s) = self.dialog.as_mut().and_then(|d| d.settings.as_mut()) {
            s.confirm = Some(id);
            cx.notify();
        }
    }

    pub(super) fn schedule_settings(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if let Some(s) = self.dialog.as_mut().and_then(|d| d.settings.as_mut()) {
            s.confirm = None;
            s.pending = Some(cx.spawn_in(w, async move |editor, cx| {
                cx.background_executor()
                    .timer(Duration::from_millis(350))
                    .await;
                let _ = cx.update(|w, cx| editor.update(cx, |e, cx| e.save_settings(w, cx)));
            }));
            cx.notify();
        }
    }

    pub(super) fn save_settings(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if let Err(error) = self.apply_settings(w, cx) {
            self.error(error, w, cx);
        }
        cx.notify();
    }

    pub(super) fn apply_settings(&mut self, w: &mut Window, cx: &mut Context<Self>) -> Result<()> {
        let Some(dialog) = self.dialog.as_mut() else {
            return Ok(());
        };
        let Some(setup) = dialog.settings.as_mut() else {
            return Ok(());
        };
        setup.pending = None;
        let mut prefs = setup.values(cx);
        let reset_styles = setup.reset_styles;
        if reset_styles {
            prefs.editing.clear_markup_styles();
        } else if self.prefs.editing.remember_markup_styles != prefs.editing.remember_markup_styles
        {
            self.markup.save_preferences(&mut prefs.editing);
        }
        if !reset_styles && serde_json::to_vec(&prefs)? == serde_json::to_vec(&self.prefs)? {
            return Ok(());
        }
        let recovery_changed = prefs.recovery_minutes != self.prefs.recovery_minutes;
        let alignment_changed = prefs.alignment != self.prefs.alignment;
        let recents_changed = prefs.recent != self.prefs.recent;
        let theme_changed = prefs.follow_system != self.prefs.follow_system
            || prefs.dark != self.prefs.dark
            || prefs.themes != self.prefs.themes
            || prefs.increase_contrast != self.prefs.increase_contrast
            || prefs.canvas_color != self.prefs.canvas_color;
        prefs.persist()?;
        if theme_changed {
            self.colors = ui::appearance::apply(&mut prefs, w, cx);
        }
        setup.draft = prefs.clone();
        setup.reset_styles = false;
        dialog.error = None;
        self.prefs = prefs;
        if reset_styles {
            self.markup.reload_preferences(&self.prefs.editing, w, cx);
        }
        if recovery_changed {
            self.start_recovery(cx);
        }
        cx.set_reduce_motion(self.system_reduce_motion || self.prefs.reduce_motion);
        if alignment_changed {
            menus::set(cx, self.prefs.alignment);
        }
        if recents_changed {
            self.refresh_recents(cx);
        }
        Ok(())
    }
}

struct PanelView<'a> {
    setup: &'a Setup,
    c: Colors,
    cx: &'a Context<'a, Editor>,
    narrow: bool,
}

impl PanelView<'_> {
    fn group(&self, label: &'static str, rows: impl IntoIterator<Item = Div>) -> Div {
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

    fn line(&self, label: &'static str, control: impl IntoElement) -> Div {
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

    fn hint(&self, text: impl Into<SharedString>) -> Div {
        div()
            .mt(px(7.))
            .text_size(px(12.))
            .line_height(px(17.))
            .text_color(self.c.muted)
            .child(text.into())
    }

    fn toggle(&self, label: &'static str, checked: bool, set: fn(&mut Preferences, bool)) -> Div {
        self.line(
            label,
            Switch::new(label)
                .accessibility_label(label)
                .checked(checked)
                .on_change(self.cx.listener(move |e, checked: &bool, w, cx| {
                    change(e, w, cx, |s, _| set(&mut s.draft, *checked))
                })),
        )
    }

    fn choices<T: Copy + PartialEq + 'static>(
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
        self.line(
            label,
            ui::Button::new(label, format!("{label}, {current}"))
                .outline()
                .w(px(if self.narrow { 156. } else { 186. }))
                .h(px(32.))
                .px(px(10.))
                .child(
                    row()
                        .w_full()
                        .justify_between()
                        .child(current)
                        .child(icon("chevrons-up-down", 14.)),
                )
                .dropdown_menu_with_anchor(Anchor::TopRight, move |mut menu, _, _| {
                    menu = menu.accessibility_label(label).min_w(px(180.));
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

    fn field(&self, label: &'static str, input: &Entity<InputState>, number: bool) -> Div {
        let error = self.setup.validation(input, self.cx);
        self.line(
            label,
            ui::field(input, error.is_some(), |i| {
                let i = i.aria_label(label);
                if number { ui::numeric_input(i) } else { i }
            })
            .w(px(if number {
                100.
            } else if self.narrow {
                168.
            } else {
                198.
            }))
            .m(px(-6.)),
        )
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

    fn action(&self, id: &'static str, name: &'static str, action: fn(&mut Setup)) -> ui::Button {
        let confirmed = self.setup.confirm == Some(id);
        let label = if confirmed {
            format!("{name}?")
        } else {
            name.to_owned()
        };
        ui::action_button(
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
    fn general(&self) -> Div {
        let p = &self.setup.draft;
        let mut startup = vec![
            (Startup::Sample, "Automatic"),
            (Startup::Home, "Home"),
            (Startup::New, "New PDF"),
        ];
        if p.remember_recent {
            startup.push((Startup::Restore, "Restore tabs"));
        }
        col()
            .flex_none()
            .child(self.group(
                "Startup",
                [self.choices("On launch", p.startup, startup, |p, v| p.startup = v)],
            ))
            .child(self.hint(match p.startup {
                Startup::Sample if p.remember_recent => {
                    "Show Home, or open the sample PDF when the recent list is empty."
                }
                Startup::Restore => {
                    "Reopen files from the last session that are still in your recent list."
                }
                Startup::New => "Open the New PDF dialog when you launch without a file.",
                _ if !p.remember_recent => {
                    "Enable recent files in Privacy to restore tabs on launch."
                }
                _ => "Start on Home when you launch without a file.",
            }))
            .child(self.group(
                "New documents",
                [
                    self.choices(
                        "Paper size",
                        p.editing.paper,
                        Paper::ALL.map(|size| (size, size.label())),
                        |p, v| p.editing.paper = v,
                    ),
                    self.choices(
                        "Orientation",
                        p.editing.landscape,
                        [(false, "Portrait"), (true, "Landscape")],
                        |p, v| p.editing.landscape = v,
                    ),
                ],
            ))
            .child(self.group(
                "Workspace at launch",
                [
                    self.toggle(
                        "Show navigation sidebar",
                        self.setup.draft.reading.show_sidebar,
                        |p, v| p.reading.show_sidebar = v,
                    ),
                    self.toggle(
                        "Show tools panel",
                        self.setup.draft.reading.show_tools,
                        |p, v| p.reading.show_tools = v,
                    ),
                ],
            ))
    }

    fn reading(&self) -> Div {
        let p = &self.setup.draft;
        col()
            .flex_none()
            .child(self.group(
                "Opening PDFs",
                [
                    self.choices(
                        "Page layout",
                        p.reading.continuous,
                        [(false, "Single page"), (true, "Continuous")],
                        |p, v| p.reading.continuous = v,
                    ),
                    self.choices(
                        "Default zoom",
                        p.reading.zoom,
                        [
                            (DefaultZoom::FitPage, "Fit page"),
                            (DefaultZoom::FitWidth, "Fit width"),
                            (DefaultZoom::ActualSize, "Actual size"),
                        ],
                        |p, v| p.reading.zoom = v,
                    ),
                ],
            ))
            .when(p.remember_recent, |s| {
                s.child(self.group(
                    "Reading history",
                    [
                        self.toggle(
                            "Remember last page",
                            self.setup.draft.reading.remember_page,
                            |p, v| p.reading.remember_page = v,
                        ),
                        self.toggle(
                            "Remember zoom per PDF",
                            self.setup.draft.reading.remember_zoom,
                            |p, v| p.reading.remember_zoom = v,
                        ),
                    ],
                ))
            })
            .when(!p.remember_recent, |s| {
                s.child(
                    self.hint("Enable recent files in Privacy to remember the last page and zoom."),
                )
            })
            .child(self.group(
                "Canvas",
                [
                    self.field("Background color", &self.setup.canvas, false),
                    self.toggle(
                        "Keep Focus Mode toolbar visible",
                        self.setup.draft.reading.always_show_focus_toolbar,
                        |p, v| p.reading.always_show_focus_toolbar = v,
                    ),
                ],
            ))
            .child(self.hint(
                "Enter a hex color for the area around the page. Leave blank to follow the theme.",
            ))
    }

    fn editing(&self) -> Div {
        let p = &self.setup.draft;
        col()
            .flex_none()
            .child(self.group(
                "Annotations",
                [
                    self.field("Comment author", &self.setup.author, false),
                    self.toggle(
                        "Remember tool styles",
                        self.setup.draft.editing.remember_markup_styles,
                        |p, v| p.editing.remember_markup_styles = v,
                    ),
                    self.line(
                        "Annotation styles",
                        self.action("clear-styles", "Reset styles", |s| s.reset_styles = true),
                    ),
                ],
            ))
            .child(self.hint("The author name appears in new comments. Leave blank to use “User”."))
            .child(self.group(
                "Canvas alignment",
                [
                    self.toggle("Show grid", self.setup.draft.alignment.grid, |p, v| {
                        p.alignment.grid = v
                    }),
                    self.choices(
                        "Grid spacing",
                        p.alignment.spacing,
                        alignment::Spacing::ALL,
                        |p, v| p.alignment.spacing = v,
                    ),
                    self.toggle(
                        "Snap to grid",
                        self.setup.draft.alignment.snap_grid,
                        |p, v| p.alignment.snap_grid = v,
                    ),
                    self.toggle(
                        "Snap to page",
                        self.setup.draft.alignment.snap_page,
                        |p, v| p.alignment.snap_page = v,
                    ),
                ],
            ))
    }

    fn saving(&self) -> Div {
        let p = &self.setup.draft;
        let reveal = if cfg!(target_os = "macos") {
            "Show exports in Finder"
        } else {
            "Show exports in folder"
        };
        let open = ui::action_button(
            "show-recovery",
            "Open recovery folder",
            self.cx.listener(|e, _, w, cx| match Recovery::folder() {
                Ok(path) => cx.reveal_path(&path),
                Err(err) => e.error(err, w, cx),
            }),
        )
        .outline()
        .h(px(32.))
        .px(px(10.))
        .child("Show folder");
        let intervals = [
            (0, "Off"),
            (1, "Every minute"),
            (5, "Every 5 minutes"),
            (10, "Every 10 minutes"),
            (15, "Every 15 minutes"),
        ];
        let folders = [
            (Destination::Ask, "Ask each time"),
            (Destination::DocumentFolder, "Document folder"),
            (Destination::LastUsed, "Last used"),
        ];
        let formats = [
            (ImageKind::Png, "PNG"),
            (ImageKind::Jpeg, "JPEG"),
            (ImageKind::Tiff, "TIFF"),
        ];
        let mut image_rows = vec![
            self.choices("Format", p.saving.image_format, formats, |p, v| {
                p.saving.image_format = v
            }),
            self.field("Resolution (DPI)", &self.setup.dpi, true),
        ];
        if p.saving.image_format == ImageKind::Jpeg {
            image_rows.push(self.field("JPEG quality (%)", &self.setup.quality, true));
        }
        image_rows.push(self.toggle(
            "Remember last export options",
            p.saving.remember_export_options,
            |p, v| p.saving.remember_export_options = v,
        ));
        let recovery_hint = "After a crash, open a recovery PDF from this folder and save a copy. Originals stay unchanged.";
        col()
            .flex_none()
            .child(self.group(
                "Crash recovery",
                [
                    self.choices("Save copies", p.recovery_minutes, intervals, |p, v| {
                        p.recovery_minutes = v
                    }),
                    self.line("Recovery files", open),
                ],
            ))
            .child(self.hint(recovery_hint))
            .child(self.group(
                "Save and export",
                [
                    self.choices("Default folder", p.saving.destination, folders, |p, v| {
                        p.saving.destination = v
                    }),
                    self.toggle(reveal, p.saving.reveal_export, |p, v| {
                        p.saving.reveal_export = v
                    }),
                ],
            ))
            .child(self.group("Image exports", image_rows))
    }

    fn privacy(&self) -> Div {
        let p = &self.setup.draft;
        let history = Switch::new("remember-recent")
            .accessibility_label("Remember recent files")
            .checked(p.remember_recent)
            .on_change(self.cx.listener(|e, value: &bool, w, cx| {
                change(e, w, cx, |s, _| {
                    s.draft.remember_recent = *value;
                    if !value && s.draft.startup == Startup::Restore {
                        s.draft.startup = Startup::Home;
                    }
                })
            }));
        let mut rows = vec![self.line("Remember recent files", history)];
        if p.remember_recent {
            rows.push(self.field("Recent file limit", &self.setup.limit, true));
        }
        rows.push(
            self.line(
                "Files and reading positions",
                self.action("clear-history", "Clear history", |s| {
                    s.draft.clear_history()
                })
                .enabled(!p.recent.is_empty()),
            ),
        );
        let hint = if p.remember_recent {
            "Turning off history clears recent files, saved positions and the list of tabs to restore. Files stay on disk."
        } else {
            "File history and saved reading positions are off."
        };
        col()
            .flex_none()
            .child(self.group("Local history", rows))
            .child(self.hint(hint))
            .child(
                self.group(
                    "Saved preferences",
                    [
                        self.line(
                            "Last export folder",
                            self.action("forget-folder", "Forget folder", |s| {
                                s.draft.saving.last_folder = None
                            })
                            .enabled(p.saving.last_folder.is_some()),
                        ),
                        self.line(
                            "Printer presets",
                            self.action("forget-printers", "Clear presets", |s| {
                                s.draft.printing.clear();
                                s.draft.last_printer = None;
                            })
                            .enabled(!p.printing.is_empty()),
                        ),
                    ],
                ),
            )
            .child(
                self.group(
                    "Document security",
                    [self.line(
                        "Embedded JavaScript",
                        row()
                            .gap(px(6.))
                            .text_color(self.c.muted)
                            .child(icon("lock-keyhole", 15.))
                            .child("Disabled"),
                    )],
                ),
            )
    }

    fn about(&self) -> Div {
        col()
            .flex_none()
            .items_center()
            .text_center()
            .min_h(relative(1.))
            .justify_center()
            .py(px(24.))
            .gap(px(6.))
            .child(ui::brand_icon(88.))
            .child(
                div()
                    .mt(px(12.))
                    .text_size(px(24.))
                    .line_height(px(32.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(APP_NAME),
            )
            .child(div().text_color(self.c.muted).child(format!(
                "Version {}",
                baya_pdf_engine::build_info::version()
            )))
            .child(
                div()
                    .mt(px(18.))
                    .child("Read, edit and annotate PDFs on your device."),
            )
            .child(self.hint("© 2026 Baya PDF contributors · MIT License"))
    }

    fn accessibility(&self) -> Div {
        let mut display = vec![
            self.toggle("Reduce motion", self.setup.draft.reduce_motion, |p, v| {
                p.reduce_motion = v
            }),
            self.toggle(
                "Increase interface contrast",
                self.setup.draft.increase_contrast,
                |p, v| p.increase_contrast = v,
            ),
        ];
        #[cfg(target_os = "macos")]
        display.push(self.choices(
            "Markup crosshair",
            self.setup.draft.crosshair,
            [
                (None, "Use Caps Lock"),
                (Some(true), "Always"),
                (Some(false), "Never"),
            ],
            |p, v| p.crosshair = v,
        ));
        let key = if cfg!(target_os = "macos") {
            "⌘"
        } else {
            "Ctrl+"
        };
        let hint = "The system’s Reduce Motion preference is always respected. Contrast affects the interface only.";
        col()
            .flex_none()
            .child(self.group("Display and interaction", display))
            .child(self.hint(hint))
            .child(
                self.group(
                    "Keyboard shortcuts",
                    [
                        ("Settings", ","),
                        ("Find a command", "K"),
                        ("Find in document", "F"),
                        ("Go to page", "L"),
                        ("Fit page", "0"),
                    ]
                    .map(|(label, letter)| {
                        self.line(
                            label,
                            div()
                                .text_color(self.c.muted)
                                .child(format!("{key}{letter}")),
                        )
                    }),
                ),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::{Editor, Form, Preferences, Root};
    use gpui::{AppContext as _, Entity, VisualTestContext, px, size};
    use std::{sync::Arc, time::Duration};

    fn workspace(cx: &mut gpui::TestAppContext) -> (Entity<Editor>, VisualTestContext) {
        cx.update(|cx| {
            gpui_component::init(cx);
            crate::menus::install(cx, Default::default());
            cx.set_reduce_motion(true);
        });
        let mut editor = None;
        let window = cx.open_window(size(px(1040.), px(740.)), |w, cx| {
            let view = cx.new(|cx| Editor::new(vec![], Preferences::default(), w, cx));
            editor = Some(view.clone());
            Root::new(view, w, cx)
        });
        let editor = editor.unwrap();
        let mut view = VisualTestContext::from_window(window.into(), cx);
        view.update(|w, cx| w.draw(cx).clear(cx));
        (editor, view)
    }

    fn click(view: &mut VisualTestContext, id: &'static str) {
        view.update(|w, cx| w.draw(cx).clear(cx));
        let center = view.debug_bounds(id).unwrap().center();
        view.simulate_click(center, Default::default());
    }

    #[gpui::test]
    fn about_opens_settings_and_reuses_the_current_draft(cx: &mut gpui::TestAppContext) {
        let (editor, mut view) = workspace(cx);
        let assert_about = |view: &mut VisualTestContext| {
            view.update(|w, cx| {
                w.draw(cx).clear(cx);
                let dialog = editor.read(cx).dialog.as_ref().unwrap();
                let setup = dialog.settings.as_ref().unwrap();
                assert_eq!(setup.section, super::About);
                assert!(setup.nav_focus.is_focused(w));
            });
            assert!(view.debug_bounds("reset-section").is_none());
            assert!(view.debug_bounds("close-settings").is_some());
        };

        view.dispatch_action(crate::About);
        assert_about(&mut view);
        view.simulate_keystrokes("escape");
        view.update(|w, cx| {
            w.draw(cx).clear(cx);
            assert!(editor.read(cx).dialog.is_none());
        });
        view.dispatch_action(crate::OpenSettings);
        click(&mut view, "section-About");
        assert_about(&mut view);
        click(&mut view, "section-Saving");
        view.update(|w, cx| {
            w.draw(cx).clear(cx);
            let dialog = editor.read(cx).dialog.as_ref().unwrap();
            let dpi = dialog.settings.as_ref().unwrap().dpi.clone();
            dpi.update(cx, |input, cx| {
                input.set_value("0", w, cx);
                input.focus(w, cx);
            });
            w.draw(cx).clear(cx);
            assert!(w.is_action_available(&crate::About, cx));
        });
        view.dispatch_action(crate::About);
        assert_about(&mut view);
        click(&mut view, "section-Saving");
        view.update(|_, cx| {
            let dialog = editor.read(cx).dialog.as_ref().unwrap();
            assert_eq!(dialog.settings.as_ref().unwrap().dpi.read(cx).value(), "0");
        });
    }

    #[gpui::test]
    fn settings_controls_use_contours_and_save_valid_changes(cx: &mut gpui::TestAppContext) {
        let (editor, mut view) = workspace(cx);
        view.dispatch_action(crate::OpenSettings);
        view.update(|w, cx| w.draw(cx).clear(cx));
        let button = view.debug_bounds("Paper size").unwrap();
        view.update(|w, _| {
            let expected = button.scale(w.scale_factor());
            assert!(
                crate::ui::surface::painted(w)
                    .any(|(paint, curves)| paint.bounds == expected && curves.len() >= 32),
                "paper menu must use the shared continuous contour"
            );
        });
        click(&mut view, "Paper size");
        view.simulate_keystrokes("down");
        crate::ui::surface::assert_menu_contours(&mut view);
        view.simulate_keystrokes("down enter");
        assert_eq!(Preferences::load().editing.paper, super::Paper::LongBond);
        click(&mut view, "section-Saving");
        let (dpi, canvas) = view.update(|_, cx| {
            let setup = editor
                .read(cx)
                .dialog
                .as_ref()
                .unwrap()
                .settings
                .as_ref()
                .unwrap();
            (setup.dpi.clone(), setup.canvas.clone())
        });
        view.update(|w, cx| {
            canvas.update(cx, |s, cx| s.set_value("#oops", w, cx));
            dpi.update(cx, |s, cx| {
                s.focus(w, cx);
                s.select_all(w, cx);
            });
            w.draw(cx).clear(cx);
        });
        view.simulate_input("300");
        view.run_until_parked();
        view.executor().advance_clock(Duration::from_millis(450));
        view.run_until_parked();
        let saved = Preferences::load();
        assert_eq!(saved.saving.dpi, 300);
        assert_eq!(saved.canvas_color, None);
        view.update(|w, cx| dpi.update(cx, |s, cx| s.set_value("0", w, cx)));
        view.simulate_resize(size(px(360.), px(640.)));
        click(&mut view, "settings-sections");
        view.simulate_keystrokes("down");
        crate::ui::surface::assert_menu_contours(&mut view);
        view.simulate_keystrokes("down enter");
        view.update(|_, cx| {
            let setup = editor
                .read(cx)
                .dialog
                .as_ref()
                .unwrap()
                .settings
                .as_ref()
                .unwrap();
            assert_eq!(setup.section, super::Appearance);
        });
        click(&mut view, "close-settings");
        assert_eq!(Preferences::load().saving.dpi, 300);
    }

    #[test]
    fn capture_settings() -> anyhow::Result<()> {
        let Some(dir) = std::env::var_os("BAYA_SETTINGS_SCREENSHOTS") else {
            return Ok(());
        };
        for &(section, label, _) in &super::SECTIONS {
            for (name, width, height, dark) in [
                ("desktop", 1040., 740., false),
                ("compact", 360., 720., true),
            ] {
                let mut cx = gpui::HeadlessAppContext::with_platform(
                    gpui_platform::current_text_system(),
                    Arc::new(gpui_kit_assets::AllAssets),
                    gpui_platform::current_headless_renderer,
                );
                cx.update(|cx| {
                    gpui_component::init(cx);
                    cx.set_reduce_motion(true);
                });
                let window = cx.open_window(size(px(width), px(height)), |w, cx| {
                    let view = cx.new(|cx| {
                        let mut prefs = Preferences {
                            dark,
                            ..Default::default()
                        };
                        prefs.themes.light.accent = 0x0285ff;
                        prefs.themes.light.contrast = 45;
                        prefs.themes.light.foreground = 0x0d0d0d;
                        prefs.themes.dark.foreground = 0xffffff;
                        prefs.themes.dark.accent = 0x339cff;
                        prefs.themes.dark.background = 0x181818;
                        prefs.themes.dark.contrast = 60;
                        let mut editor = Editor::new(vec![], prefs, w, cx);
                        editor.show(Form::Settings(section), w, cx);
                        editor
                    });
                    cx.new(|cx| Root::new(view, w, cx))
                })?;
                cx.run_until_parked();
                cx.advance_clock(Duration::from_millis(250));
                cx.run_until_parked();
                cx.update_window(window.into(), |_, w, cx| w.draw(cx).clear(cx))?;
                cx.capture_screenshot(window.into())?
                    .save(std::path::Path::new(&dir).join(format!("{label}-{name}.png")))?;
                if section == super::General {
                    // Open Paper size on desktop and the section picker at compact width.
                    let (x, y) = if dark { (110., 85.) } else { (835., 321.) };
                    let position = gpui::point(px(x), px(y));
                    cx.update_window(window.into(), |_, w, cx| {
                        w.dispatch_event(
                            gpui::PlatformInput::MouseDown(gpui::MouseDownEvent {
                                position,
                                button: gpui::MouseButton::Left,
                                click_count: 1,
                                modifiers: Default::default(),
                                first_mouse: false,
                            }),
                            cx,
                        );
                        w.dispatch_event(
                            gpui::PlatformInput::MouseUp(gpui::MouseUpEvent {
                                position,
                                button: gpui::MouseButton::Left,
                                click_count: 1,
                                modifiers: Default::default(),
                            }),
                            cx,
                        );
                    })?;
                    cx.run_until_parked();
                    cx.update_window(window.into(), |_, w, cx| {
                        w.draw(cx).clear(cx);
                        w.dispatch_action(Box::new(gpui_base::actions::SelectDown), cx);
                    })?;
                    cx.run_until_parked();
                    cx.update_window(window.into(), |_, w, cx| w.draw(cx).clear(cx))?;
                    cx.capture_screenshot(window.into())?
                        .save(std::path::Path::new(&dir).join(format!("Dropdown-{name}.png")))?;
                }
            }
        }
        Ok(())
    }
}
