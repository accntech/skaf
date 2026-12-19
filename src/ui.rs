use super::*;
mod home;
mod layout;
mod titlebar;
use std::sync::LazyLock;
pub(crate) mod appearance;
mod backdrop;
mod button;
mod checkbox;
mod control;
mod field;
pub(crate) mod inspector;
mod number;
mod raster;
pub(crate) use raster::raster;
pub mod surface;
#[cfg(all(test, debug_assertions))]
mod tests;
mod toolbar;
pub(crate) use backdrop::dialog_backdrop;
pub use button::{Button, action_button, btn, button, labeled, tooltip};
pub(crate) use checkbox::Checkbox;
pub(crate) use control::reveal_focused;
pub use control::{Control, control};
pub use field::{FIELD_GUTTER, digits_only, field, input_height, numeric_input};
pub(crate) use number::{NumberControl, NumberStyle};
use surface::SurfaceExt as _;

pub(crate) const TOOL_ICON_SIZE: f32 = 17.;
const TOUCH_TARGET: f32 = 44.;
const TITLEBAR_HEIGHT: f32 = 47.;
const TOOLBAR_HEIGHT: f32 = 52.;

fn overflow_tool(tool: Tool) -> bool {
    matches!(
        tool,
        Tool::Underline | Tool::Box | Tool::QrCode | Tool::Sign
    )
}

pub(super) fn compact_workspace(width: f32) -> bool {
    width < 760.
}

pub(super) fn compact_organizer(width: f32) -> bool {
    width < 640.
}

#[derive(Clone, Copy)]
pub struct Colors {
    dark: bool,
    button_fg: Rgba,
    pub(crate) button_primary: Rgba,
    pub(crate) button_primary_fg: Rgba,
    pub bg: Rgba,
    pub footer: Rgba,
    pub primary: Rgba,
    pub ring: Rgba,
    pub soft: Rgba,
    pub canvas: Rgba,
    pub line: Rgba,
    pub fg: Rgba,
    pub muted: Rgba,
    pub hover: Rgba,
    pub accent: Rgba,
    pub file_icon: Rgba,
    pub tint: Rgba,
    pub danger: Rgba,
}

impl Colors {
    pub fn new(dark: bool) -> Self {
        let base = crate::preferences::theme::ThemeValues::base(dark);
        let c = |day, night| rgb(if dark { night } else { day });
        Self {
            dark,
            // The live shadcn Base UI examples use black for light-mode buttons.
            button_fg: c(0x000000, 0xfafafa),
            button_primary: rgb(base.accent),
            button_primary_fg: c(0xfafafa, 0x171717),
            // shadcn neutral tokens. The document canvas is the background,
            // tool surfaces use card colors, and selected tools use accent.
            bg: rgb(base.background),
            footer: c(0xf5f5f5, 0x262626),
            primary: c(0x171717, 0xe5e5e5),
            ring: c(0xa1a1a1, 0x737373),
            soft: c(0xfafafa, 0x171717),
            canvas: c(0xf2f2f2, 0x0a0a0a),
            line: c(0xe5e5e5, 0x303030),
            fg: rgb(base.foreground),
            muted: c(0x737373, 0xa1a1a1),
            hover: c(0xf5f5f5, 0x262626),
            accent: c(0x171717, 0xfafafa),
            file_icon: rgb(0xe05243),
            tint: c(0xe5e5e5, 0x343434),
            danger: c(0xe7000b, 0xff6467),
        }
    }
}

impl Global for Colors {}

fn set_theme(c: Colors, window: &mut Window, cx: &mut App) {
    let dark = c.dark;
    cx.set_global(c);
    cx.set_global(gpui_component::menu::MenuSurfaces {
        panel: |cx| {
            let c = palette(cx);
            // The menu insets its rows by 4 px. Nest the two contours.
            div()
                .id("menu-panel")
                .debug_selector(|| "menu-panel".into())
                .absolute()
                .inset_0()
                .squircle_frame(surface::CONTROL + px(4.), c.bg, c.line)
                .shadow_md()
                .into_any_element()
        },
        highlight: |color, selected| {
            if selected {
                div()
                    .id("menu-highlight")
                    .debug_selector(|| "menu-highlight".into())
                    .absolute()
                    .inset_0()
                    .squircle(surface::CONTROL, color)
                    .into_any_element()
            } else {
                // Searchable selects track pointer hover separately from keyboard selection.
                surface::face(transparent_black(), transparent_black())
                    .inset_0()
                    .hover(move |s| s.text_color(color))
                    .into_any_element()
            }
        },
    });
    let appearance = if dark {
        WindowAppearance::Dark
    } else {
        WindowAppearance::Light
    };
    Theme::change(appearance, Some(window), cx);
    Theme::update(cx, |theme| {
        let t = &mut theme.colors;
        t.background = c.bg.into();
        t.foreground = c.fg.into();
        t.border = c.line.into();
        t.input = if dark { rgb(0x3a3a3a) } else { c.line }.into();
        t.primary = c.primary.into();
        t.primary_foreground = if c.primary == c.button_primary {
            c.button_primary_fg
        } else {
            c.bg
        }
        .into();
        t.popover = c.bg.into();
        t.popover_foreground = c.fg.into();
        t.ring = c.ring.into();
        t.danger = c.danger.into();
        t.muted = c.footer.into();
        t.muted_foreground = c.muted.into();
        t.accent = c.hover.into();
        t.accent_foreground = c.accent.into();
        theme.radius = surface::CONTROL;
    });
}

pub fn icon(name: &str, size: f32) -> gpui_component::Icon {
    let icon = gpui_component::Icon::default();
    let icon = if name == Tool::Box.icon() {
        icon.data(include_bytes!("../assets/rectangle-tool.svg"))
    } else {
        icon.path(format!("icons/{name}.svg"))
    };
    icon.size(px(size)).flex_none()
}
pub fn row() -> Div {
    div().flex().flex_row().items_center()
}
pub fn col() -> Div {
    div().flex().flex_col()
}
pub fn spacer() -> Div {
    div().flex_1()
}
pub(crate) fn brand_icon(size: f32) -> Img {
    static ICON: LazyLock<Arc<Image>> = LazyLock::new(|| {
        Arc::new(Image::from_bytes(
            ImageFormat::Png,
            include_bytes!("../assets/baya-pdf.png").to_vec(),
        ))
    });
    img(Arc::clone(&ICON)).size(px(size)).flex_none()
}
pub fn rule(c: Colors) -> Div {
    div().w(px(1.)).h(px(19.)).flex_none().mx(px(6.)).bg(c.line)
}
pub fn bind(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    cmd: Command,
    cx: &Context<Editor>,
) -> Control {
    control(id, label, palette(cx)).on_click(cx.listener(move |this, _, w, cx| {
        cx.stop_propagation();
        this.dispatch(cmd.clone(), w, cx)
    }))
}
fn palette(cx: &App) -> Colors {
    use gpui_component::ActiveTheme;
    cx.try_global::<Colors>()
        .copied()
        .unwrap_or_else(|| Colors::new(cx.theme().mode.is_dark()))
}
pub fn active(btn: Control, selected: bool, c: Colors) -> Control {
    btn.without_pressed_fill().when(selected, |b| {
        b.surface(c.tint, None)
            .text_color(c.accent)
            .aria_selected(true)
    })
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
        self.paper_cursor.set_precision(self.prefs.crosshair);
        #[cfg(target_os = "macos")]
        if !cursor::tracks(self.tool)
            || self.combine_open()
            || self.comment.is_some()
            || self.content.is_editing()
            || self.text_drag_mode()
            || self.dialog.is_some()
            || self.grid
            || self
                .doc()
                .and_then(|doc| doc.info.pages.get(self.page()))
                .is_none()
        {
            self.paper_cursor.clear();
        }
        let layout = self.workspace_layout(window, cx);
        let (focus, width) = (layout.focus, layout.width);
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
            .key_context("BayaPDF")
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
            .when(!focus, |s| s.child(self.titlebar(width, window, cx)));
        root = self.menu_actions(root, window, cx);
        window.set_window_edited(self.dirty());
        root = self.workspace_body(root, layout, window, cx);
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
        root.child(self.dialog_view(d, progress, window.viewport_size(), cx))
    }
}
