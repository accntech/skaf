//! Host-independent titlebar layout. The host binds actions and supplies
//! the navigation button, optional workspace tabs and the theme control.
use gpui::{prelude::*, *};
use ui::{Button, Colors, TOUCH_TARGET, chrome, icon, row, rule};

pub enum Action {
    Print,
    Save,
    Commands,
    ToggleFocusMode,
    Settings,
    Documents,
}

pub struct Titlebar {
    pub width: f32,
    pub compact: bool,
    pub colors: Colors,
    pub title: Option<String>,
    pub pdf: bool,
    pub presentation: bool,
    pub save_copy: bool,
    pub navigation: Option<Button>,
    pub workspace: Option<Div>,
    pub protection: Option<&'static str>,
    pub theme: Button,
}

pub const TITLEBAR_ICON_SIZE: f32 = 14.;

pub fn titlebar_icon(button: Button, symbol: &str, tip: SharedString, compact: bool) -> Button {
    if compact { button.tool_icon(symbol, tip) } else { button.size(px(24.)).child(icon(symbol, TITLEBAR_ICON_SIZE)).tip(tip) }
}

impl Titlebar {
    pub fn render(self, bar: Div, window: &Window, button: impl Fn(&'static str, SharedString, Action) -> Button) -> Div {
        let Self { width, compact, colors: c, title, pdf, presentation, save_copy, navigation, workspace, protection, theme } = self;
        let action = |id, symbol, tip: &'static str, command| titlebar_icon(button(id, tip.into(), command), symbol, tip.into(), compact);
        let phone = width < 520.;
        let combine = workspace.is_some();
        let gap = if phone && title.is_some() {
            0.
        } else if compact {
            4.
        } else {
            8.
        };
        let side = || row().h_full().flex_1().gap(px(gap));
        let left = side()
            .children(navigation)
            .when(title.is_some(), |bar| {
                let (print_id, save_id) = if pdf { ("print", "save") } else { ("word-print", "word-save") };
                bar.when(!presentation, |bar| bar.child(action(print_id, "printer", "Print", Action::Print))).child(action(
                    save_id,
                    "save",
                    if save_copy { "Save a Copy" } else { "Save" },
                    Action::Save,
                ))
            })
            .when(combine && !compact, |s| s.child(rule(c)))
            .children(workspace)
            .child(chrome::drag_region(compact && combine).min_w(px(8.)));
        let right = side()
            .when(phone || title.is_none(), |s| s.flex_none())
            .when(!phone && title.is_some(), |s| {
                // Balance the native controls so the title lines up with the picker.
                s.flex_basis(chrome::titlebar_inset(compact, window)).child(chrome::drag_region(false).min_w(px(8.)))
            })
            .when_some(protection.filter(|_| !compact), |s, text| s.child(div().flex_none().text_size(px(12.)).text_color(c.accent).child(text)))
            .when(!compact, |s| {
                s.child(
                    button("commands", "Commands".into(), Action::Commands)
                        .h(px(24.))
                        .gap(px(10.))
                        .px(px(8.))
                        .outline()
                        .text_color(c.muted)
                        .text_size(px(12.))
                        .child(icon("search", 14.))
                        .child("Find a tool")
                        .child(div().ml(px(24.)).child(if cfg!(target_os = "macos") { "⌘K" } else { "Ctrl+K" })),
                )
            })
            .when(compact, |s| {
                s.child(action("commands", "command", "Find a tool", Action::Commands).when(!phone || title.is_none(), |b| b.w(px(TOUCH_TARGET))))
            })
            .when(!phone && title.is_some() && !presentation, |s| {
                s.child(action(
                    "titlebar-focus",
                    "focus",
                    if cfg!(target_os = "macos") { "Focus mode  ⇧⌘F" } else { "Focus mode  Ctrl+Shift+F" },
                    Action::ToggleFocusMode,
                ))
            })
            .when(!phone, |s| s.child(theme).child(action("titlebar-settings", "settings", "Settings", Action::Settings)));
        bar.child(left)
            .when_some(title, |bar, name| {
                let tip = format!("{name} — Search documents");
                bar.child(
                    button("titlebar-document", tip.clone().into(), Action::Documents)
                        .tip(tip)
                        .h(px(if compact { 32. } else { 28. }))
                        .max_w(px(420.))
                        .min_w_0()
                        .flex_shrink(1.)
                        .px(px(8.))
                        .gap(px(7.))
                        .text_size(px(13.))
                        .font_weight(FontWeight::MEDIUM)
                        .child(icon("search", 14.).text_color(c.muted))
                        .child(div().min_w_0().truncate().text_ellipsis_middle().child(name)),
                )
            })
            .child(right)
    }
}
