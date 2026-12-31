//! PDF workspace layout and bindings for the shared Skaf controls.
use super::*;
pub(crate) mod appearance;
mod button;
pub(super) mod documents;
mod home;
mod layout;
#[cfg(test)]
pub(crate) mod test_support;
#[cfg(all(test, debug_assertions))]
#[allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    reason = "GPUI's test attribute does not mark its function body as a Rust test for Clippy"
)]
mod tests;
mod titlebar;
mod toolbar;

pub(crate) use ::ui::{
    Button, Colors, Control, NumberControl, TOOL_ICON_SIZE, TOUCH_TARGET, action_button, active,
    col, control, digits_only, icon, inspector, raster, row, rule, spacer, surface, tooltip,
};
pub(crate) use button::overlap_action;
pub(crate) use desktop_shell::controls::{bind, btn, button, labeled};
pub(crate) use home::recent_icon;
use surface::SurfaceExt as _;

pub(crate) use desktop_shell::controls::{
    FindExcerpt, PAGES_WIDTH, SECTION_GAP, compact_workspace, find_sidebar_controls,
    inspector_width, property_section, section_list, vertical_scroll_fades,
};

fn overflow_tool(tool: Tool) -> bool {
    matches!(
        tool,
        Tool::Underline | Tool::Box | Tool::QrCode | Tool::Sign
    )
}

pub(super) fn compact_organizer(width: f32) -> bool {
    width < 640.
}

impl Editor {
    fn keep_text_caret(&mut self, event: &MouseDownEvent, w: &mut Window, cx: &mut Context<Self>) {
        if event.button == MouseButton::Left && self.text_input_focused(w, cx) {
            w.prevent_default();
        }
    }

    pub(super) fn add_image_button(id: &'static str, cx: &Context<Self>) -> Button {
        let (icon, label, command) = panels::add_image_tool();
        btn(id, icon, label, command, cx)
    }

    fn key(&mut self, ev: &KeyDownEvent, w: &mut Window, cx: &mut Context<Self>) {
        if self.combine_open() && self.dialog.is_none() {
            self.combine_key(ev, w, cx);
            return;
        }
        let key = ev.keystroke.key.as_str();
        if key != "tab" && self.zoom_input.is_some() {
            return;
        }
        if self.dialog.is_none() && self.word().is_some() {
            if key == "escape" && self.word_escape(w, cx) {
                return;
            }
            if self.focus.is_focused(w) {
                self.word_key(&ev.keystroke, w, cx);
            }
            return;
        }
        if self.dialog.is_none() && self.active_office().is_some() {
            if key == "tab" && !w.default_prevented() {
                if ev.keystroke.modifiers.shift {
                    w.focus_prev(cx);
                } else {
                    w.focus_next(cx);
                }
            }
            return;
        }
        if self.dialog.is_none()
            && key != "tab"
            && self
                .metadata_input
                .as_ref()
                .is_some_and(|draft| draft.field.focus_handle(cx).is_focused(w))
        {
            if key == "escape" {
                self.finish_metadata_edit(false, w, cx);
            }
            return;
        }
        if self.dialog.is_none() && self.studio_property_input_focused(w, cx) {
            return;
        }
        if self.organizer.busy() {
            return;
        }
        if key != "tab"
            && self
                .split_setup
                .as_ref()
                .is_some_and(|setup| setup.input_focused(w, cx))
        {
            if key == "escape" {
                w.focus(&self.focus, cx);
            }
            return;
        }
        if self.grid && key != "tab" && self.organizer.range_focused(w, cx) {
            if key == "escape" {
                w.focus(&self.focus, cx);
            }
            return;
        }
        if key != "tab" && self.page_input.focus_handle(cx).is_focused(w) {
            if key == "escape" {
                w.focus(&self.focus, cx);
            }
            return;
        }
        if self.dialog.is_none() && self.in_studio() && self.studio_key(ev, w, cx) {
            return;
        }
        if self.dialog.is_none() && self.content_key(ev, w, cx) {
            return;
        }
        if self.inline_field.is_some() || self.comment.is_some() {
            return;
        }
        if key == "escape" {
            if self.cancel_markup_input(w, cx) {
                return;
            }
            if self.cancel_component_drag(cx) {
                return;
            }
            if self.clear_component_selection(cx) {
                w.focus(&self.focus, cx);
            } else if self.markup.moving() {
                self.markup.cancel_move(cx);
                cx.notify();
            } else if self.dialog.is_some() || self.split_setup.is_some() {
                self.dispatch(Command::Dismiss, w, cx);
            } else if self.focus_mode.is_some() {
                self.dispatch(Command::ToggleFocusMode, w, cx);
            } else if compact_workspace(f32::from(w.viewport_size().width))
                && (self.compact_navigation_open || self.compact_inspector_open)
            {
                self.close_compact_drawers(w, cx);
            } else if self.organizer.dismiss() {
                w.focus(&self.focus, cx);
                cx.notify();
            } else if self.grid {
                self.dispatch(Command::Grid, w, cx);
            } else if self.panel == Some(Panel::Search) {
                self.panel = Some(Panel::Tools);
                w.focus(&self.focus, cx);
                cx.notify();
            } else {
                self.dispatch(Command::Mode(Tool::Select), w, cx);
            }
            return;
        }
        if self.dialog.is_some() {
            if key == "enter" && self.focus.is_focused(w) {
                self.dispatch(Command::Accept, w, cx);
            }
            return;
        }
        if key == "tab" {
            if ev.keystroke.modifiers.shift {
                w.focus_prev(cx)
            } else {
                w.focus_next(cx)
            }
            return;
        }
        if self.pdf_active().is_none()
            || self.find_ui.search.read(cx).focus_handle(cx).is_focused(w)
            || self.markup.input_focused(w, cx)
            || self.text_format_input_focused(w, cx)
        {
            return;
        }
        if ev.keystroke.modifiers.secondary(cx) {
            return;
        }
        let direction = match key {
            "left" => Some([-1., 0.]),
            "right" => Some([1., 0.]),
            "up" => Some([0., -1.]),
            "down" => Some([0., 1.]),
            _ => None,
        };
        if self.focus.is_focused(w)
            && let Some(direction) = direction
            && self.nudge_component_selection(
                direction.map(|value| {
                    value
                        * if ev.keystroke.modifiers.shift {
                            10.
                        } else {
                            1.
                        }
                }),
                w,
                cx,
            )
        {
            w.prevent_default();
            cx.stop_propagation();
            return;
        }
        if matches!(key, "backspace" | "delete")
            && self.focus.is_focused(w)
            && self.delete_component_selection(w, cx)
        {
            w.prevent_default();
            cx.stop_propagation();
            return;
        }
        if self.scroll_reading_key(key, cx) {
            w.prevent_default();
            cx.stop_propagation();
            return;
        }
        let cmd = match key {
            "left" | "pageup" | "up" => Command::Next(-1),
            "right" | "pagedown" | "down" => Command::Next(1),
            "home" => Command::ScrollToPage(0),
            "end" => Command::ScrollToPage(self.count().saturating_sub(1)),
            "backspace" | "delete" if self.grid => Command::Delete,
            "backspace" | "delete" if self.tool == Tool::Select && self.focus.is_focused(w) => {
                let page = self.page();
                let Some(index) = self.markup.selected_component(self.doc(), page) else {
                    return;
                };
                w.prevent_default();
                cx.stop_propagation();
                Command::DeleteComponent(page, index)
            }
            "v" => Command::Mode(Tool::Select),
            "g" => Command::Mode(Tool::Move),
            "h" => Command::Mode(Tool::Pan),
            "t" => Command::Mode(Tool::Text),
            "m" => Command::Mode(Tool::Highlight),
            "u" => Command::Mode(Tool::Underline),
            "p" => Command::Mode(Tool::Pen),
            "r" => Command::Mode(Tool::Box),
            "n" => Command::Mode(Tool::Note),
            "q" => Command::Mode(Tool::QrCode),
            "s" => Command::Mode(Tool::Sign),
            _ => return,
        };
        self.dispatch(cmd, w, cx);
    }

    pub(crate) fn close_compact_drawers(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.compact_navigation_open = false;
        self.compact_inspector_open = false;
        w.focus(&self.focus, cx);
        cx.notify();
    }
}

impl Render for Editor {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if std::mem::take(&mut self.exit_slideshow_fullscreen) && window.is_fullscreen() {
            window.toggle_fullscreen();
        }
        self.sync_studio_property_inputs(window, cx);
        self.sync_focus_toolbar_visibility(window, cx);
        let c = self.colors();
        let precise = window.capslock().on;
        #[cfg(target_os = "macos")]
        {
            self.paper_cursor.set_precision(self.prefs.crosshair);
            let tracking = match self.word() {
                Some(tab) => tab.table_tool().is_some(),
                None => {
                    cursor::tracks(self.tool)
                        && self.comment.is_none()
                        && !self.content.is_editing()
                        && !self.text_drag_mode()
                        && !self.grid
                        && self
                            .doc()
                            .and_then(|doc| doc.info.pages.get(self.page()))
                            .is_some()
                }
            };
            if !tracking || self.combine_open() || self.dialog.is_some() {
                self.paper_cursor.clear();
            }
        }
        let width = f32::from(window.viewport_size().width);
        let docs_transition = (self.word().is_some() && !self.combine_open())
            .then(|| motion::focus_transition(self.focus_mode.is_some(), window, cx));
        let mut root = col()
            .id("editor")
            .size_full()
            .relative()
            .overflow_hidden()
            .bg(c.bg)
            .text_color(c.fg)
            .text_size(px(13.))
            .line_height(px(19.))
            .track_focus(&self.focus)
            .key_context("Skaf")
            .capture_key_down(cx.listener(|editor, event, w, cx| {
                if !editor.text_format_key(event, w, cx) {
                    editor.modal_key(event, w, cx);
                }
            }))
            .on_key_down(cx.listener(Self::key))
            .when(self.focus_mode.is_some(), |s| {
                s.on_mouse_move(cx.listener(Self::focus_toolbar_pointer_moved))
            })
            .on_modifiers_changed(cx.listener(move |s, ev: &ModifiersChangedEvent, _, cx| {
                if ev.capslock.on != precise && cursor::has_icon(s.tool) {
                    cx.notify();
                }
            }))
            .on_drop(cx.listener(|s, paths: &ExternalPaths, w, cx| {
                if !s.combine_open() {
                    s.open_paths(paths.paths().to_vec(), w, cx);
                }
            }))
            .when(
                self.combine_open()
                    || (self.pdf_active().is_none()
                        && self.word().is_none()
                        && !self.presenting(cx)),
                |s| s.child(self.titlebar(width, window, cx)),
            );
        root = self.menu_actions(root, window, cx);
        window.set_window_edited(self.dirty());
        if let Some(id) = self.active_office().filter(|_| !self.combine_open()) {
            if let Some(view) = self.office_body(id, px(width), window, cx) {
                if let Some(tab) = self.office_tabs.get(&id) {
                    window.set_window_title(&format!("{} — {APP_NAME}", tab.name));
                }
                root = root.child(col().flex_1().min_h_0().child(view));
            }
        } else if let Some(transition) = docs_transition {
            let chrome = transition.chrome;
            if chrome > 0. {
                let titlebar = self.titlebar(width, window, cx);
                root = if chrome == 1. {
                    root.child(titlebar)
                } else {
                    root.child(
                        col()
                            .flex_none()
                            .h(px(::ui::chrome::TITLEBAR_HEIGHT * chrome))
                            .justify_end()
                            .overflow_hidden()
                            .opacity(chrome)
                            .child(titlebar),
                    )
                };
            }
            root = root.child(self.word_body(transition, window, cx));
        } else {
            let layout = self.workspace_layout(window, cx);
            root = self.workspace_body(root, layout, window, cx);
        }
        root = self.status_overlay(root, cx);
        // Seed the transition at zero before opening a startup dialog.
        let open = self.dialog.is_some() && self.focus.is_rendered(window);
        let progress = motion::dialog(open, window, cx);
        if !open && self.dialog.is_some() {
            window.request_animation_frame();
            return root;
        }
        if !open && progress == 0. {
            self.closing = None;
        }
        let Some(d) = self.dialog.as_ref().or(self.closing.as_ref()) else {
            return root;
        };
        root.child(self.dialog_view(d, progress, window, cx))
    }
}
