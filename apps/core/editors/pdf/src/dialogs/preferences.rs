//! Apply valid preferences independently. Incomplete text stays local to the field.
use super::*;
mod controls;
mod sections;
mod view;
use crate::{
    editing::Paper,
    preferences::{Field, Fields, Startup, canvas_color},
    reading::DefaultZoom,
    saving::{Destination, ImageKind},
    settings::Recovery,
};
use gpui_component::{menu::PopupMenuItem, switch::Switch};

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

pub(crate) struct Setup {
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
    write: PreferenceWrite,
    scroll: ScrollHandle,
}

enum PreferenceWrite {
    Idle,
    Debouncing { _timer: Task<()> },
}

impl Setup {
    pub(super) fn new(
        prefs: &Preferences,
        theme_format: Option<FileFormat>,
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
                let Some(setup) = e.dialog.as_ref().and_then(|d| d.body.settings()) else {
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
            appearance: appearance::Setup::new(prefs, theme_format, w, cx),
            reset_styles: false,
            confirm: None,
            nav_focus,
            write: PreferenceWrite::Idle,
            scroll: ScrollHandle::new(),
        }
    }

    fn values(&self, cx: &App) -> Preferences {
        let mut prefs = self.draft.clone();
        self.appearance.update(&mut prefs, cx);
        prefs.apply_fields(Fields {
            limit: &self.limit.read(cx).value(),
            dpi: &self.dpi.read(cx).value(),
            quality: &self.quality.read(cx).value(),
            author: &self.author.read(cx).value(),
            canvas: &self.canvas.read(cx).value(),
        });
        prefs
    }

    fn validation(&self, field: &Entity<InputState>, cx: &App) -> Option<&'static str> {
        let value = field.read(cx).value();
        if field == &self.author {
            Preferences::validate_author(&value)
                .err()
                .map(|_| "Use up to 100 characters on one line.")
        } else if field == &self.limit {
            Field::RecentLimit.parse(&value).err()
        } else if field == &self.dpi {
            Field::Dpi.parse(&value).err()
        } else if field == &self.quality {
            Field::Quality.parse(&value).err()
        } else if field == &self.canvas {
            canvas_color(&value).err()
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
                p.reading.show_sidebar = defaults.reading.show_sidebar;
                p.reading.show_tools = defaults.reading.show_tools;
            }
            Appearance => self.appearance.reset(&defaults, w, cx),
            Reading => {
                p.reading.zoom = defaults.reading.zoom;
                p.reading.continuous = defaults.reading.continuous;
                p.reading.remember_page = false;
                p.reading.remember_zoom = false;
                set(&self.canvas, "");
            }
            Editing => {
                p.alignment = defaults.alignment;
                p.editing.autocorrect = defaults.editing.autocorrect;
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
}

fn change(
    e: &mut Editor,
    w: &mut Window,
    cx: &mut Context<Editor>,
    f: impl FnOnce(&mut Setup, &mut Context<Editor>),
) {
    if let Some(dialog) = e.dialog.as_mut()
        && let Some(setup) = dialog.body.settings_mut()
    {
        dialog.error = None;
        setup.confirm = None;
        f(setup, cx);
        e.save_settings(w, cx);
    }
}

impl Editor {
    pub(super) fn select_theme_editor(
        &mut self,
        format: Option<FileFormat>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Err(error) = self.apply_settings(w, cx) {
            self.error(error, w, cx);
            return;
        }
        if let Some(dialog) = self.dialog.as_mut()
            && let Some(setup) = dialog.body.settings_mut()
            && setup.appearance.format != format
        {
            setup.confirm = None;
            setup
                .appearance
                .load_palettes(format, self.prefs.palettes(format), w, cx);
            dialog.error = None;
            cx.notify();
        }
    }

    pub(crate) fn select_settings_section(
        &mut self,
        section: Section,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(dialog) = self.dialog.as_mut()
            && let Some(setup) = dialog.body.settings_mut()
        {
            dialog.error = None;
            setup.confirm = None;
            setup.appearance.dismiss_font_picker();
            setup.section = section;
            setup.scroll.set_offset(Point::default());
            w.focus(&setup.nav_focus, cx);
            cx.notify();
        }
    }

    fn arm_settings_action(&mut self, id: &'static str, cx: &mut Context<Self>) {
        if let Some(s) = self.dialog.as_mut().and_then(|d| d.body.settings_mut()) {
            s.confirm = Some(id);
            cx.notify();
        }
    }

    pub(super) fn schedule_settings(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if let Some(s) = self.dialog.as_mut().and_then(|d| d.body.settings_mut()) {
            s.confirm = None;
            let timer = cx.spawn_in(w, async move |editor, cx| {
                cx.background_executor()
                    .timer(Duration::from_millis(350))
                    .await;
                let _ = cx.update(|w, cx| editor.update(cx, |e, cx| e.save_settings(w, cx)));
            });
            s.write = PreferenceWrite::Debouncing { _timer: timer };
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
        let format = self.theme_format();
        let Some(dialog) = self.dialog.as_mut() else {
            return Ok(());
        };
        let Some(setup) = dialog.body.settings_mut() else {
            return Ok(());
        };
        setup.write = PreferenceWrite::Idle;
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
        let toolbar_alignment_changed = prefs.toolbar_alignment != self.prefs.toolbar_alignment;
        let autocorrect_changed = prefs.editing.autocorrect != self.prefs.editing.autocorrect;
        let recents_changed = prefs.recent != self.prefs.recent;
        let theme_changed = prefs.theme(format) != self.prefs.theme(format)
            || prefs.font_family != self.prefs.font_family
            || prefs.increase_contrast != self.prefs.increase_contrast
            || prefs.canvas_color != self.prefs.canvas_color;
        prefs.persist()?;
        if toolbar_alignment_changed {
            ::ui::chrome::set_toolbar_alignment(prefs.toolbar_alignment, cx);
        }
        setup.draft = prefs.clone();
        setup.reset_styles = false;
        dialog.error = None;
        self.prefs = prefs;
        if theme_changed {
            self.apply_appearance(w, cx);
        }
        if autocorrect_changed {
            self.workspace
                .secondary
                .set_autocorrect(self.prefs.editing.autocorrect);
        }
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

#[cfg(test)]
mod tests;
