//! Apply commands submitted from Word document prompts.
use super::{WordEditorExt, WordId, WordQrInput};
use crate::Host;
use anyhow::{Context as _, Result, ensure};
use gpui::{Context, Entity, Focusable as _, Window};
use gpui_component::input::InputState;
use skaf_docs::Password;

pub(crate) fn qr_command(editing: bool) -> &'static str {
    if editing {
        "qrCode.edit"
    } else {
        "insert.qrCode"
    }
}

pub trait WordPromptsExt: Host {
    fn accept_word_password(
        &mut self,
        id: WordId,
        protect: bool,
        input: Option<Entity<InputState>>,
        confirmation: Option<Entity<InputState>>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<()> {
        ensure!(
            self.active_word() == Some(id),
            "Switch back to this document to manage its password."
        );
        let password = if protect {
            let input = input.context("Enter the opening password.")?;
            let confirmation = confirmation.context("Confirm the opening password.")?;
            let password = Password::new(&input.read(cx).value());
            ensure!(!password.is_empty(), "Enter an opening password.");
            if password.as_str() != confirmation.read(cx).value().as_str() {
                confirmation.focus_handle(cx).focus(w, cx);
                anyhow::bail!("The passwords don't match.");
            }
            Some(password)
        } else {
            None
        };
        let tab = self
            .words_mut()
            .tabs
            .get_mut(&id)
            .context("The document was closed.")?;
        tab.check_can_manage_password()?;
        let message = if let Some(password) = password {
            let changing = tab.storage.is_encrypted();
            tab.storage.set_open_password(password)?;
            if changing {
                "Password changed. Save the document to apply it."
            } else {
                "Password set. Save the document to apply it."
            }
        } else {
            tab.storage.remove_open_password()?;
            "Password removed. Save the document to apply the change."
        };
        tab.session.note_password_change();
        self.remove_recovery(id);
        self.close_dialog(w, cx);
        self.message(message, cx);
        Ok(())
    }

    fn accept_word_qr(
        &mut self,
        field: &WordQrInput,
        editing: bool,
        preview_ready: bool,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<()> {
        let command = qr_command(editing);
        ensure!(
            self.active_word() == Some(field.tab)
                && self
                    .word()
                    .is_some_and(|tab| tab.session.rev() == field.revision
                        && tab.session.sel == field.selection
                        && tab.command_enabled(command)),
            "The document or selection changed. Reopen the QR code editor to continue."
        );
        ensure!(preview_ready, "Enter text or a URL that fits in a QR code.");
        let text = field.input.read(cx).value();
        self.close_dialog(w, cx);
        self.run_word(command, serde_json::json!({"text": text.as_str()}), w, cx);
        Ok(())
    }
}

impl<T: Host> WordPromptsExt for T {}
