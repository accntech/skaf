//! Window frames and document tabs. The host supplies the controls and their actions.
use super::*;

pub const TITLEBAR_HEIGHT: f32 = 35.;
pub const TITLEBAR_TAB_HEIGHT: f32 = 30.;
pub const TOOLBAR_HEIGHT: f32 = 52.;

/// Extra space occupied by the native window controls beyond the normal padding.
pub fn titlebar_inset(compact: bool, window: &Window) -> Pixels {
    if cfg!(target_os = "macos") && !window.is_fullscreen() {
        px(84.) - titlebar_padding(compact)
    } else {
        px(0.)
    }
}

fn titlebar_padding(compact: bool) -> Pixels {
    px(if compact { 8. } else { 14. })
}

pub fn titlebar(compact: bool, window: &Window, c: Colors) -> Div {
    let padding = titlebar_padding(compact);
    row()
        .h(px(TITLEBAR_HEIGHT))
        .w_full()
        .flex_none()
        .bg(c.soft)
        .pl(padding + titlebar_inset(compact, window))
        .pr(padding)
        .gap(px(if compact { 4. } else { 8. }))
        .border_b_1()
        .border_color(c.line)
}

pub fn toolbar(compact: bool, c: Colors) -> Div {
    row()
        .h(px(TOOLBAR_HEIGHT))
        .w_full()
        .flex_none()
        .bg(c.bg)
        .px(px(if compact { 8. } else { 14. }))
        .gap(px(4.))
        .border_b_1()
        .border_color(c.line)
}

/// The empty area of the title bar moves the window and zooms on double click.
pub fn drag_region(compact: bool) -> Div {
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
        })
}

pub fn tab_strip(compact: bool) -> Stateful<Div> {
    row()
        .id("tabs")
        .min_w_0()
        .when(compact, |s| s.flex_1())
        .overflow_x_scroll()
        .gap(px(4.))
}

pub struct DocumentTab {
    pub name: SharedString,
    pub symbol: &'static str,
    pub active: bool,
    pub dirty: bool,
}

impl DocumentTab {
    pub fn render(self, select: Control, action: Button, compact: bool, c: Colors) -> Control {
        select
            .without_pressed_fill()
            .h(px(TITLEBAR_TAB_HEIGHT))
            .min_w(px(if compact { 112. } else { 95. }))
            .max_w(px(225.))
            .flex_shrink(1.)
            .gap(px(8.))
            .pl(px(10.))
            .pr(px(4.))
            .text_color(if self.active { c.fg } else { c.muted })
            .when(self.active, |s| {
                s.debug_selector(|| "active-tab".into())
                    .surface(c.bg, Some(c.line))
            })
            .child(icon(self.symbol, 15.).text_color(if self.active {
                c.file_icon
            } else {
                c.muted
            }))
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .font_weight(FontWeight::MEDIUM)
                    .child(self.name),
            )
            .when(self.dirty, |s| {
                s.child(div().size(px(6.)).rounded_full().bg(c.accent))
            })
            .child(
                action
                    .size(px(21.))
                    .when(compact, |b| b.w(px(36.)).h_full())
                    .justify_center()
                    .text_color(c.muted),
            )
    }
}
