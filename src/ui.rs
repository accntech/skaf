use super::*;
use std::sync::LazyLock;
pub(crate) mod appearance;
mod backdrop;
mod button;
mod checkbox;
pub(crate) mod color;
mod control;
mod field;
pub(crate) mod inspector;
mod number;
pub mod surface;
#[cfg(all(test, debug_assertions))]
mod tests;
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
        let c = |day, night| rgb(if dark { night } else { day });
        Self {
            dark,
            // The live shadcn Base UI examples use black for light-mode buttons.
            button_fg: c(0x000000, 0xfafafa),
            button_primary: c(0x000000, 0xe5e5e5),
            button_primary_fg: c(0xfafafa, 0x171717),
            // shadcn neutral tokens. The document canvas is the background,
            // tool surfaces use card colors, and selected tools use accent.
            bg: c(0xffffff, 0x171717),
            footer: c(0xf5f5f5, 0x262626),
            primary: c(0x171717, 0xe5e5e5),
            ring: c(0xa1a1a1, 0x737373),
            soft: c(0xfafafa, 0x171717),
            canvas: c(0xf2f2f2, 0x0a0a0a),
            line: c(0xe5e5e5, 0x303030),
            fg: c(0x0a0a0a, 0xfafafa),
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

    fn titlebar(&self, width: f32, window: &Window, cx: &Context<Self>) -> Div {
        let c = self.colors();
        let compact = compact_workspace(width);
        let phone = width < 520.;
        let document = self.doc().filter(|_| !self.combine_open());
        let tabs = self.session.docs().iter().map(|doc| {
            let on = self.active == Some(doc.id) && !self.combine_open();
            let id = doc.id;
            let name = doc.display_name();
            bind(
                ("tab", id.0 as usize),
                name.clone(),
                Command::Switch(id),
                cx,
            )
            .without_pressed_fill()
            .h(px(if compact { TOUCH_TARGET } else { 33. }))
            .min_w(px(if compact { 112. } else { 95. }))
            .max_w(px(225.))
            .flex_shrink(1.)
            .gap(px(8.))
            .pl(px(10.))
            .pr(px(4.))
            .text_color(if on { c.fg } else { c.muted })
            .font_weight(FontWeight::MEDIUM)
            .when(on, |s| {
                s.debug_selector(|| "active-tab".into())
                    .surface(c.bg, Some(c.line))
            })
            .child(icon("file-text", 15.).text_color(if on { c.file_icon } else { c.muted }))
            .child(div().min_w_0().truncate().child(name))
            .when(doc.dirty, |s| {
                s.child(div().size(px(6.)).rounded_full().bg(c.accent))
            })
            .child(
                button(
                    ("close", id.0 as usize),
                    "Close tab",
                    Command::Close(id),
                    cx,
                )
                .size(px(if compact { 36. } else { 21. }))
                .justify_center()
                .child(icon("x", 13.).text_color(c.muted)),
            )
        });
        row()
            .capture_any_mouse_down(cx.listener(Self::keep_text_caret))
            .h(px(TITLEBAR_HEIGHT))
            .w_full()
            .flex_none()
            .bg(c.soft)
            .px(px(if compact { 8. } else { 14. }))
            .gap(px(if compact { 4. } else { 8. }))
            .border_b_1()
            .border_color(c.line)
            .when(cfg!(target_os = "macos") && !window.is_fullscreen(), |s| {
                s.pl(px(84.))
            })
            .child(
                btn("home", "house", "Home", Command::Home, cx)
                    .when(compact, |b| b.size(px(TOUCH_TARGET))),
            )
            .when(!compact, |s| s.child(rule(c)))
            .child(
                row()
                    .id("tabs")
                    .min_w_0()
                    .when(compact, |s| s.flex_1())
                    .overflow_x_scroll()
                    .gap(px(4.))
                    .children(tabs)
                    .when(self.combine_open(), |strip| {
                        strip.child(
                            button(
                                "combine-workspace-tab",
                                "Combine files",
                                Command::Pick(Pick::Combine),
                                cx,
                            )
                            .h(px(if compact { TOUCH_TARGET } else { 33. }))
                            .px(px(10.))
                            .gap(px(7.))
                            .selected(true)
                            .child(icon("combine", 15.))
                            .child("Combine files"),
                        )
                    }),
            )
            .when(!phone, |s| {
                s.child(btn("new-tab", "plus", "New PDF  ⌘N", Command::New, cx))
            })
            .child(
                div()
                    .when(compact, |s| s.w(px(8.)).flex_none())
                    .when(!compact, |s| s.flex_1())
                    .h_full()
                    .on_mouse_down(MouseButton::Left, |ev, w, _| {
                        if ev.click_count == 2 {
                            w.zoom_window()
                        } else {
                            w.start_window_move()
                        }
                    }),
            )
            .when_some(
                document.filter(|doc| !compact && doc.security_pending()),
                |s, doc| {
                    s.child(
                        div()
                            .flex_none()
                            .text_size(px(12.))
                            .text_color(c.accent)
                            .child(if doc.security_summary().is_some() {
                                "Save to protect"
                            } else {
                                "Save to remove protection"
                            }),
                    )
                },
            )
            .when(!compact, |s| {
                s.child(
                    button("commands", "Commands", Command::Ask(Form::Commands), cx)
                        .h(px(28.))
                        .gap(px(10.))
                        .px(px(8.))
                        .outline()
                        .text_color(c.muted)
                        .text_size(px(12.))
                        .child(icon("search", 14.))
                        .child("Find a tool")
                        .child(div().ml(px(24.)).child("⌘K")),
                )
            })
            .when(compact, |s| {
                s.child(
                    btn(
                        "commands",
                        "command",
                        "Find a tool",
                        Command::Ask(Form::Commands),
                        cx,
                    )
                    .size(px(TOUCH_TARGET)),
                )
            })
            .when(!phone && document.is_some(), |s| {
                s.child(btn(
                    "titlebar-focus",
                    "focus",
                    if cfg!(target_os = "macos") {
                        "Focus mode  ⇧⌘F"
                    } else {
                        "Focus mode  Ctrl+Shift+F"
                    },
                    Command::ToggleFocusMode,
                    cx,
                ))
            })
            .when(!phone, |s| {
                s.child(btn(
                    "theme",
                    if self.prefs.dark { "sun" } else { "moon" },
                    "Switch theme",
                    Command::Theme,
                    cx,
                ))
                .child(btn(
                    "titlebar-settings",
                    "settings",
                    "Settings",
                    Command::Ask(Form::Settings(SettingsSection::General)),
                    cx,
                ))
            })
    }

    pub(super) fn add_image_button(id: &'static str, cx: &Context<Self>) -> Button {
        let (icon, label, command) = panels::add_image_tool();
        btn(id, icon, label, command, cx)
    }

    fn toolbar(&self, width: f32, cx: &Context<Self>) -> Div {
        if compact_workspace(width) {
            return self.compact_toolbar(width, cx);
        }
        let c = self.colors();
        let doc = self.doc();
        let compact = width < 970.;
        let icon_actions = width < 890.;
        let modes = [
            (Tool::Select, "Select text or move marks  V"),
            (
                Tool::Move,
                "Move · Drag selection or Shift-click to add or remove  G",
            ),
            (Tool::Pan, "Pan  H"),
            (Tool::Text, "Text · Add, edit or move  T"),
            (Tool::Highlight, "Highlight  M"),
            (Tool::Underline, "Underline  U"),
            (Tool::Pen, "Draw  P"),
            (Tool::Box, review::RECTANGLE_TOOLTIP),
            (Tool::Note, "Add note  N"),
            (Tool::QrCode, "Add or edit QR code  Q"),
            (Tool::Sign, "Draw signature · editable ink  S"),
        ];
        let tools = row().gap(px(3.)).children(
            modes
                .into_iter()
                .filter(|(mode, _)| {
                    !compact
                        || !matches!(
                            mode,
                            Tool::Underline | Tool::Box | Tool::QrCode | Tool::Sign
                        )
                })
                .enumerate()
                .map(|(i, (mode, tip))| {
                    let on = self.tool == mode && !self.grid && !self.in_studio();
                    row()
                        .when(i == 3, |s| s.child(rule(c)))
                        .child(btn(tip, mode.icon(), tip, Command::Mode(mode), cx).selected(on))
                        .when(mode == Tool::Text, |s| {
                            s.gap(px(3.)).child(Self::add_image_button("add-image", cx))
                        })
                }),
        );
        let can_undo = doc.is_some_and(|d| d.can_undo().is_some());
        let can_redo = doc.is_some_and(|d| d.can_redo().is_some());
        row()
            .capture_any_mouse_down(cx.listener(Self::keep_text_caret))
            .h(px(TOOLBAR_HEIGHT))
            .w_full()
            .flex_none()
            .bg(c.bg)
            .px(px(14.))
            .gap(px(4.))
            .border_b_1()
            .border_color(c.line)
            .child(
                btn(
                    "left",
                    "panel-left",
                    "Show or hide pages",
                    Command::ToggleLeft,
                    cx,
                )
                .selected(self.show_navigation(width)),
            )
            .child(
                if icon_actions {
                    btn("open", "folder-open", "Open", Command::Pick(Pick::Open), cx)
                } else {
                    labeled("open", "folder-open", "Open", Command::Pick(Pick::Open), cx)
                }
                .outline(),
            )
            .child(rule(c))
            .child(btn("undo", "undo-2", "Undo  ⌘Z", Command::Undo, cx).enabled(can_undo))
            .child(btn("redo", "redo-2", "Redo  ⇧⌘Z", Command::Redo, cx).enabled(can_redo))
            .child(spacer())
            .child(tools)
            .when(compact, |s| {
                s.child(
                    labeled("more-tools", "", "More", Command::Ask(Form::More), cx)
                        .selected(matches!(
                            self.tool,
                            Tool::Underline | Tool::Box | Tool::QrCode | Tool::Sign
                        ))
                        .px(px(6.))
                        .child(icon("chevron-down", 13.)),
                )
            })
            .child(spacer())
            .child(
                if icon_actions {
                    btn("search", "search", "Find", Command::Search, cx)
                } else {
                    labeled("search", "search", "Find", Command::Search, cx).px(px(6.))
                }
                .selected(self.panel == Some(Panel::Search)),
            )
            .child(
                btn(
                    "comments",
                    "message-square",
                    "Comments",
                    Command::TogglePanel(Panel::Comments),
                    cx,
                )
                .selected(
                    self.panel == Some(Panel::Comments)
                        && (!self.grid || self.organizer.inspector_open),
                ),
            )
            .child(
                btn(
                    "tools",
                    "panel-right",
                    "All tools",
                    Command::TogglePanel(Panel::Tools),
                    cx,
                )
                .selected(
                    self.panel == Some(Panel::Tools)
                        && (!self.grid || self.organizer.inspector_open),
                ),
            )
            .when(width >= 1040., |s| {
                s.child(btn(
                    "print",
                    "printer",
                    "Print",
                    Command::Ask(Form::Print),
                    cx,
                ))
            })
            .child(rule(c))
            .child(
                if icon_actions {
                    btn("save", "save", "Save", Command::Save(false), cx)
                } else {
                    labeled("save", "save", "Save", Command::Save(false), cx)
                }
                .primary(),
            )
    }

    fn compact_toolbar(&self, width: f32, cx: &Context<Self>) -> Div {
        let c = self.colors();
        let action =
            |id, glyph, label, command| btn(id, glyph, label, command, cx).size(px(TOUCH_TARGET));
        let inline_organizer = self.grid && !compact_organizer(width);
        let (navigation_icon, navigation_label, navigation_command) = if inline_organizer {
            ("arrow-left", "Return to reader", Command::Grid)
        } else if self.grid {
            ("layout-grid", "Page actions", Command::ToggleLeft)
        } else {
            ("panel-left", "Pages and bookmarks", Command::ToggleLeft)
        };
        row()
            .capture_any_mouse_down(cx.listener(Self::keep_text_caret))
            .h(px(TOOLBAR_HEIGHT))
            .w_full()
            .flex_none()
            .px(px(8.))
            .gap(px(4.))
            .bg(c.bg)
            .border_b_1()
            .border_color(c.line)
            .child(
                action(
                    "left",
                    navigation_icon,
                    navigation_label,
                    navigation_command,
                )
                .selected(self.compact_navigation_open && !inline_organizer),
            )
            .child(action(
                "open",
                "folder-open",
                "Open file",
                Command::Pick(Pick::Open),
            ))
            .child(
                action(
                    "more-tools",
                    if self.in_studio() {
                        panels::STUDIO_ICON
                    } else {
                        self.tool.icon()
                    },
                    "Choose tool",
                    Command::Ask(Form::CompactTools),
                )
                .w(px(54.))
                .gap(px(3.))
                .child(icon("chevron-down", 12.)),
            )
            .when(width >= 412., |s| {
                s.child(Self::add_image_button("add-image", cx).size(px(TOUCH_TARGET)))
            })
            .child(spacer())
            .child(
                action("search", "search", "Find", Command::Search)
                    .selected(self.compact_inspector_open && self.panel == Some(Panel::Search)),
            )
            .child(
                action_button(
                    "tools",
                    "Toggle inspector",
                    cx.listener(|this, _, w, cx| {
                        this.compact_navigation_open = false;
                        this.compact_inspector_open = !this.compact_inspector_open;
                        if this.compact_inspector_open && this.panel.is_none() {
                            this.panel = Some(Panel::Tools);
                        }
                        if !this.compact_inspector_open {
                            w.focus(&this.focus, cx);
                        }
                        cx.notify();
                    }),
                )
                .size(px(TOUCH_TARGET))
                .selected(self.compact_inspector_open && self.panel != Some(Panel::Search))
                .tip("Toggle inspector")
                .child(icon("panel-right", TOOL_ICON_SIZE)),
            )
            .child(action("save", "save", "Save", Command::Save(false)).primary())
    }

    fn home(&self, width: f32, cx: &Context<Self>) -> Stateful<Div> {
        let c = self.colors();
        col()
            .id("start")
            .flex_1()
            .items_center()
            .overflow_y_scroll()
            .px(px(16.))
            .py(px(if compact_workspace(width) { 32. } else { 60. }))
            .child(
                col()
                    .w_full()
                    .max_w(px(626.))
                    .gap(px(20.))
                    .child(
                        row().gap(px(10.)).child(brand_icon(34.)).child(
                            div()
                                .text_size(px(26.))
                                .font_weight(FontWeight::BOLD)
                                .child(APP_NAME),
                        ),
                    )
                    .child(
                        row()
                            .flex_wrap()
                            .gap(px(10.))
                            .child(
                                labeled(
                                    "open-file",
                                    "folder-open",
                                    "Open file",
                                    Command::Pick(Pick::Open),
                                    cx,
                                )
                                .primary(),
                            )
                            .child(
                                labeled("new", "file-plus", "New PDF", Command::New, cx).outline(),
                            )
                            .child(
                                labeled(
                                    "merge",
                                    "combine",
                                    "Combine files",
                                    Command::Pick(Pick::Combine),
                                    cx,
                                )
                                .outline(),
                            ),
                    )
                    .child(
                        row()
                            .mt(px(18.))
                            .border_b_1()
                            .border_color(c.line)
                            .pb(px(10.))
                            .child(
                                div()
                                    .text_size(px(16.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child("Recent documents"),
                            )
                            .child(spacer())
                            .when(!self.prefs.recent.is_empty(), |s| {
                                s.child(
                                    labeled("clear", "", "Clear list", Command::ClearRecent, cx)
                                        .text_color(c.muted),
                                )
                            }),
                    )
                    .child(if self.prefs.recent.is_empty() {
                        div()
                            .text_color(c.muted)
                            .child("Drop a file here or open a document to get started.")
                    } else {
                        col()
                            .gap(px(4.))
                            .children(self.prefs.recent.iter().enumerate().map(|(i, p)| {
                                let name = SharedString::from(document::name(p));
                                let missing = self.missing_recents.contains(p);
                                let muted = if missing {
                                    c.muted.opacity(0.6)
                                } else {
                                    c.muted
                                };
                                let label = if missing {
                                    format!("{name}, file not found").into()
                                } else {
                                    name.clone()
                                };
                                bind(("recent", i), label, Command::Recent(p.clone()), cx)
                                    .debug_selector(move || format!("recent-{i}"))
                                    .w_full()
                                    .h(px(40.))
                                    .pl(px(6.))
                                    .pr(px(7.))
                                    .gap(px(10.))
                                    .child(icon("file-text", 18.).text_color(if missing {
                                        muted
                                    } else {
                                        c.accent
                                    }))
                                    .child(
                                        div()
                                            .min_w_0()
                                            .truncate()
                                            .child(name.clone())
                                            .when(missing, |s| s.text_color(muted)),
                                    )
                                    .when(missing, |s| {
                                        s.child(
                                            div()
                                                .debug_selector(move || {
                                                    format!("missing-recent-{i}")
                                                })
                                                .flex_none()
                                                .text_color(c.muted)
                                                .child("Not found"),
                                        )
                                    })
                                    .child(spacer())
                                    .child(
                                        div()
                                            .min_w_0()
                                            .max_w(px(300.))
                                            .truncate()
                                            .text_color(muted)
                                            .child(
                                                p.parent().map(document::name).unwrap_or_default(),
                                            ),
                                    )
                                    .child(
                                        button(
                                            ("remove-recent", i),
                                            format!("Remove {name} from recent documents"),
                                            Command::RemoveRecent(p.clone()),
                                            cx,
                                        )
                                        .size(px(24.))
                                        .text_color(c.muted)
                                        .child(icon("x", 13.))
                                        .tip("Remove from recent documents"),
                                    )
                            }))
                    })
                    .child(
                        labeled(
                            "example",
                            "book-open",
                            if compact_workspace(width) {
                                "Open Alpine Field Notes"
                            } else {
                                "Open Alpine Field Notes  ·  Sample PDF"
                            },
                            Command::Example,
                            cx,
                        )
                        .text_color(c.accent)
                        .self_start(),
                    ),
            )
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

    fn compact_drawer(
        content: impl IntoElement,
        width: f32,
        right: bool,
        progress: f32,
    ) -> Stateful<Div> {
        let id = if right { "right-drawer" } else { "left-drawer" };
        let offset = px(-(width + 16.) * (1. - progress));
        row()
            .id(id)
            .debug_selector(move || id.into())
            .absolute()
            .top_0()
            .bottom_0()
            .when(right, |s| s.right(offset))
            .when(!right, |s| s.left(offset))
            .occlude()
            .items_stretch()
            .shadow_lg()
            .child(content)
    }
}

/// Measurements shared by the canvas and its animated side panels for one frame.
struct WorkspaceLayout {
    width: f32,
    focus: bool,
    inline_organizer: bool,
    show_left: bool,
    nav_width: f32,
    inspector_width: f32,
    left_space: f32,
    right_space: f32,
    final_width: f32,
    canvas_width: f32,
    drawer_open: bool,
    navigation_progress: Option<f32>,
    inspector_progress: Option<f32>,
    header_height: f32,
    body_height: f32,
}

impl Editor {
    fn workspace_layout(&mut self, window: &mut Window, cx: &mut Context<Self>) -> WorkspaceLayout {
        let size = window.viewport_size();
        let (width, height) = (f32::from(size.width), f32::from(size.height));
        let compact = compact_workspace(width);
        let focus = self.focus_mode.is_some() && self.active.is_some() && !self.combine_open();
        let inline_organizer = self.grid && !compact_organizer(width);
        let show_left = !focus && self.show_navigation(width);
        let nav_width = if self.bookmarks { 226. } else { 184. };
        let inspector_width = if compact {
            (width - 32.).min(288.)
        } else if width < 1000. {
            224.
        } else {
            248.
        };
        let left = if show_left && !compact { nav_width } else { 0. };
        let right = if !focus
            && !compact
            && self.panel.is_some()
            && (!self.grid || self.organizer.inspector_open)
        {
            inspector_width
        } else {
            0.
        };
        let left_space = motion::tween("page-rail", left, 195, window, cx);
        let right_space = motion::tween("inspector-rail", right, 195, window, cx);
        let (left_space, right_space) = if compact || focus {
            (0., 0.)
        } else {
            (left_space, right_space)
        };
        let organizer_width = if inline_organizer {
            outputs::extract::RAIL_WIDTH
        } else {
            0.
        };
        let final_width = width - left - right - organizer_width;
        let canvas_width = width - left_space - right_space - organizer_width;
        let navigation_open =
            !focus && compact && !inline_organizer && self.compact_navigation_open;
        let inspector_open =
            !focus && compact && self.compact_inspector_open && self.panel.is_some();
        if let Some(panel) = self.panel
            && (right > 0. || inspector_open)
        {
            self.last_panel = panel;
        }
        let navigation_drawer = motion::overlay(
            if self.grid {
                "compact-page-actions"
            } else {
                "compact-navigation"
            },
            navigation_open,
            window,
            cx,
        );
        let inspector_drawer = motion::overlay("compact-inspector", inspector_open, window, cx);
        let navigation_progress =
            (!focus && compact && !inline_organizer && navigation_drawer.should_render())
                .then_some(navigation_drawer.progress);
        let inspector_progress = (!focus && compact && inspector_drawer.should_render())
            .then_some(inspector_drawer.progress);
        let header_height = if focus {
            0.
        } else {
            TITLEBAR_HEIGHT + TOOLBAR_HEIGHT
        };
        let body_height = (height - header_height).max(1.);
        WorkspaceLayout {
            width,
            focus,
            inline_organizer,
            show_left,
            nav_width,
            inspector_width,
            left_space,
            right_space,
            final_width,
            canvas_width,
            drawer_open: navigation_open || inspector_open,
            navigation_progress,
            inspector_progress,
            header_height,
            body_height,
        }
    }

    fn workspace_body(
        &mut self,
        mut root: Stateful<Div>,
        layout: WorkspaceLayout,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let WorkspaceLayout {
            width,
            focus,
            inline_organizer,
            show_left,
            nav_width,
            inspector_width,
            left_space,
            right_space,
            final_width,
            canvas_width,
            drawer_open,
            navigation_progress,
            inspector_progress,
            header_height,
            body_height,
        } = layout;
        if self.combine_open() {
            window.set_window_title(&format!("Combine files — {APP_NAME}"));
            root = root.child(self.combine_view(width, window, cx));
        } else if let Some(id) = self.active {
            self.prepare_review_excerpts(cx);
            // Give the compact Studio controls their own strip so they never cover a field.
            let prompt = if !focus && compact_workspace(width) && !drawer_open && self.in_studio() {
                self.studio_compact_prompt(cx)
            } else {
                None
            };
            let studio_strip = prompt.is_some();
            let strip = if studio_strip { 48. } else { 0. };
            let body_height = (body_height - strip).max(1.);
            let header_height = header_height + strip;
            self.update_canvas(
                id,
                (canvas_width, final_width),
                body_height,
                show_left || left_space > 0.,
                window,
                cx,
            );
            let page = self.page();
            let title = self
                .doc()
                .map_or_else(String::new, |doc| doc.display_name());
            window.set_window_title(&format!("{title} — {APP_NAME}"));
            if !focus {
                root = root.child(self.toolbar(width, cx)).children(prompt);
            }
            root = root.child(
                row()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .items_stretch()
                    .when(inline_organizer, |row| {
                        row.child(if self.split_setup.is_some() {
                            self.split_controls(cx).into_any_element()
                        } else {
                            self.organizer_panel(cx).into_any_element()
                        })
                    })
                    .when(left_space > 0., |s| {
                        s.child(
                            row()
                                .items_stretch()
                                .flex_none()
                                .justify_end()
                                .overflow_hidden()
                                .w(px(left_space))
                                .child(self.navigation(nav_width, body_height, window, cx)),
                        )
                    })
                    .child(if self.grid {
                        self.organizer(final_width, body_height, window, cx)
                            .with_animation("organize-in", motion::enter(180), |grid, t| {
                                grid.relative().top(px(8. * (1. - t))).opacity(t)
                            })
                            .into_any_element()
                    } else {
                        let viewport = Bounds::new(
                            point(px(left_space), px(header_height)),
                            gpui::size(px(canvas_width), px(body_height)),
                        );
                        self.paper(page, viewport, studio_strip, cx)
                            .into_any_element()
                    })
                    .when(right_space > 0., |s| {
                        let panel = self.last_panel;
                        let w = inspector_width;
                        s.child(
                            row()
                                .items_stretch()
                                .flex_none()
                                .w(px(right_space))
                                // Find takes focus immediately. Keep its full width anchored
                                // to the window while the canvas gives up space underneath.
                                .when(panel == Panel::Search, |s| {
                                    s.justify_end().opacity((right_space / w).min(1.))
                                })
                                .when(panel != Panel::Search, |s| s.overflow_hidden())
                                .child(self.inspector(w, body_height, panel, cx).with_animation(
                                    ("inspector-in", panel as usize),
                                    motion::enter(165),
                                    move |p, t| {
                                        let direction =
                                            if panel == Panel::Tools { -1. } else { 1. };
                                        p.relative()
                                            .left(px(direction * 9. * (1. - t)))
                                            .opacity(0.3 + 0.7 * t)
                                    },
                                )),
                        )
                    })
                    .when(
                        navigation_progress.is_some() || inspector_progress.is_some(),
                        |s| {
                            let progress = (navigation_progress.unwrap_or(0.)
                                + inspector_progress.unwrap_or(0.))
                            .min(1.);
                            s.child(
                                div()
                                    .absolute()
                                    .inset_0()
                                    .bg(black().opacity(0.24 * progress))
                                    .when(drawer_open, |s| {
                                        s.occlude().on_mouse_down(
                                            MouseButton::Left,
                                            cx.listener(|this, _, w, cx| {
                                                this.close_compact_drawers(w, cx)
                                            }),
                                        )
                                    }),
                            )
                        },
                    )
                    .when_some(navigation_progress, |s, progress| {
                        let width = if self.grid {
                            outputs::extract::RAIL_WIDTH
                        } else {
                            226.
                        };
                        let content = if !self.grid {
                            self.navigation(width, body_height, window, cx)
                                .into_any_element()
                        } else if self.split_setup.is_some() {
                            self.split_controls(cx).into_any_element()
                        } else {
                            self.organizer_panel(cx).into_any_element()
                        };
                        s.child(Self::compact_drawer(content, width, false, progress))
                    })
                    .when_some(inspector_progress, |s, progress| {
                        s.child(Self::compact_drawer(
                            self.inspector(inspector_width, body_height, self.last_panel, cx),
                            inspector_width,
                            true,
                            progress,
                        ))
                    }),
            );
            if focus {
                root = self.focus_overlay(root, window, cx);
            }
        } else {
            window.set_window_title(APP_NAME);
            root = root.child(self.home(width, cx).with_animation(
                "home-in",
                motion::enter(180),
                |view, t| view.opacity(t).relative().top(px(7. * (1. - t))),
            ));
        }
        root
    }

    fn status_overlay(&self, mut root: Stateful<Div>, cx: &Context<Self>) -> Stateful<Div> {
        let c = self.colors();
        if self.opening || self.toast.is_some() {
            let message = if self.opening {
                "Opening document…".into()
            } else {
                self.toast.as_ref().map(|t| t.1.clone()).unwrap_or_default()
            };
            root = root.child(
                row()
                    .absolute()
                    .top(px(112.))
                    .left_0()
                    .right_0()
                    .justify_center()
                    .child(
                        row()
                            .gap(px(12.))
                            .max_w(relative(0.92))
                            .text_color(c.bg)
                            .squircle(px(9.), c.fg)
                            .px(px(16.))
                            .py(px(9.))
                            .shadow_md()
                            .child(div().min_w_0().child(message))
                            .when_some(
                                self.notice_action.clone().filter(|_| !self.opening),
                                |s, cmd| {
                                    let label = if matches!(cmd, Command::Undo) {
                                        "Undo"
                                    } else {
                                        "Show in Finder"
                                    };
                                    s.child(
                                        button("toast-action", label, cmd, cx)
                                            .text_color(c.bg)
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .underline()
                                            .child(label),
                                    )
                                },
                            )
                            .with_animation(
                                ("status-in", self.ticket as usize),
                                motion::enter(180),
                                |msg, t| msg.relative().top(px(-8. * (1. - t))).opacity(t),
                            ),
                    ),
            );
        }
        root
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
