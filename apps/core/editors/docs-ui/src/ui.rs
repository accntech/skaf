//! Bind reusable window controls to Docs actions.
use super::*;
pub(crate) use ::ui::{digits_only, icon, rule, spacer};
pub(crate) use desktop_shell::controls::*;
impl<Editor: Host> WindowCommand<Editor> for Command {
    fn invoke(self, editor: &mut Editor, w: &mut Window, cx: &mut Context<Editor>) {
        editor.dispatch(self, w, cx)
    }
}
