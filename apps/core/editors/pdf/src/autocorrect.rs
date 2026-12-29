//! Enable Docs autocorrection in prose fields when configured in the desktop preferences.
use crate::Editor;
use gpui::{Context, Entity, Window};
use gpui_base::input::{InputBaseState, InputModeKind};

pub(super) fn attach<M: InputModeKind>(
    input: &Entity<InputBaseState<M>>,
    window: &Window,
    cx: &mut Context<Editor>,
) {
    desktop_shell::autocorrect::attach(
        input,
        window,
        cx,
        |editor| editor.prefs.editing.autocorrect,
        skaf_docs::plain_autocorrect,
    );
}
