//! PDF workspace layout and bindings for the shared Skaf controls.
use super::*;
pub(crate) mod appearance;
mod button;
pub(super) mod documents;
pub(super) mod flyout;
mod home;
mod layout;
#[cfg(test)]
pub(crate) mod test_support;
#[cfg(all(test, debug_assertions))]
mod tests;
mod titlebar;
mod toolbar;

pub(crate) use ::ui::{
    Button, Colors, Control, NumberControl, TOOL_ICON_SIZE, TOUCH_TARGET, action_button, active,
    col, control, digits_only, icon, inspector, palette, raster, row, rule, spacer, surface,
    tooltip,
};
pub(crate) use button::{bind, btn, button, labeled, overlap_action};
pub(crate) use home::recent_icon;
use surface::SurfaceExt as _;

pub(crate) fn vertical_scroll_fades(scroll: &ScrollHandle, bg: Rgba) -> gpui::Canvas<()> {
    use gpui::{linear_color_stop, linear_gradient};

    let scroll = scroll.clone();
    gpui::canvas(
        |_, _, _| (),
        move |bounds, _, window, _| {
            // Read the current scroll range after the viewport has been laid out.
            let above = -scroll.offset().y;
            let below = scroll.max_offset().y - above;
            let height = px(16.).min(bounds.size.height / 4.);
            for (distance, y, angle) in [
                (above, bounds.top(), 180.),
                (below, bounds.bottom() - height, 0.),
            ] {
                if distance <= px(0.) || height <= px(0.) {
                    continue;
                }
                let edge = bg.opacity((distance / height).min(1.));
                let gradient = linear_gradient(
                    angle,
                    linear_color_stop(edge, 0.),
                    linear_color_stop(bg.opacity(0.), 1.),
                );
                let strip = Bounds::new(point(bounds.left(), y), size(bounds.size.width, height));
                window.paint_quad(fill(strip, gradient));
            }
        },
    )
    .absolute()
    .inset_0()
}

fn overflow_tool(tool: Tool) -> bool {
    matches!(
        tool,
        Tool::Underline | Tool::Box | Tool::QrCode | Tool::Sign
    )
}

pub(super) const PAGES_WIDTH: f32 = 184.;

pub(super) fn inspector_width(width: f32) -> f32 {
    if compact_workspace(width) {
        (width - 32.).min(288.)
    } else if width < 1000. {
        224.
    } else {
        248.
    }
}

pub(super) fn compact_workspace(width: f32) -> bool {
    width < 760.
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
        if key != "tab" && self.page_toolbar.zoom_input.is_some() {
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
        if self.active.is_none()
            || self.search.read(cx).focus_handle(cx).is_focused(w)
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
        self.sync_studio_property_inputs(window, cx);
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
        self.sync_page_toolbar(cx);
        let layout = self.workspace_layout(window, cx);
        let width = layout.width;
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
            .when(self.active.is_none() || self.combine_open(), |s| {
                s.child(self.titlebar(width, window, cx))
            });
        root = self.menu_actions(root, window, cx);
        window.set_window_edited(self.dirty());
        if self.word().is_some() && !self.combine_open() {
            root = root.child(self.word_body(window, cx));
        } else {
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

pub(crate) const SECTION_GAP: f32 = 16.;

pub(crate) fn section_list() -> Div {
    col().flex_none().gap(px(SECTION_GAP))
}

pub(crate) fn property_section(
    header: Button,
    title: &'static str,
    expanded: bool,
    body: Div,
) -> Div {
    let header = header
        .expanded(expanded)
        .flex_1()
        .min_w_0()
        .h(px(32.))
        .gap(px(6.))
        .justify_start()
        .font_weight(FontWeight::SEMIBOLD)
        .child(icon(
            if expanded {
                "chevron-down"
            } else {
                "chevron-right"
            },
            13.,
        ))
        .child(title);
    col()
        .flex_none()
        .child(row().child(header))
        .when(expanded, |s| s.child(body))
}
