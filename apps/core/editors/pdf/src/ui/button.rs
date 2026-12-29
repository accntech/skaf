//! Bind shared controls to PDF commands.
use super::*;

impl desktop_shell::controls::WindowCommand<Editor> for Command {
    fn invoke(self, editor: &mut Editor, w: &mut Window, cx: &mut Context<Editor>) {
        editor.dispatch(self, w, cx);
    }
}

pub(crate) fn overlap_action(
    id: &'static str,
    listener: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Button {
    ::ui::action_button(id, "Apply with overlap", listener)
        .primary()
        .tip("Apply even if nearby content is covered")
        .w_full()
        .h(px(32.))
        .px(px(10.))
        .text_size(px(12.))
        .font_weight(FontWeight::MEDIUM)
        .gap(px(5.))
        .child(::ui::icon("check", 15.))
        .child("Apply with overlap")
}

#[cfg(all(test, debug_assertions))]
#[allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    reason = "GPUI's test attribute does not mark its function body as a Rust test for Clippy"
)]
mod tests;
