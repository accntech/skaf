//! Keep the edit bound to the selection that opened the QR dialog.
use super::*;
use gpui_component::input::TextareaState;

#[derive(Clone)]
pub struct WordQrInput {
    pub input: Entity<TextareaState>,
    pub(super) tab: WordId,
    pub(super) revision: u64,
    pub(super) selection: skaf_docs::Selection,
}

impl WordQrInput {
    pub fn new<E: Host>(
        editor: &mut E,
        editing: bool,
        w: &mut Window,
        cx: &mut Context<E>,
    ) -> Option<(Self, String)> {
        let (Some(tab), Some(document)) = (editor.active_word(), editor.word()) else {
            return None;
        };
        let command = super::prompts::qr_command(editing);
        if !document.command_enabled(command) {
            if editing && skaf_docs::selected_qr_text(&document.session).is_none() {
                editor.message("Select a QR code to edit its text.", cx);
            }
            return None;
        }
        let revision = document.session.rev();
        let selection = document.session.sel.clone();
        let text = if editing {
            skaf_docs::selected_qr_text(&document.session)
                .unwrap_or_default()
                .to_owned()
        } else {
            String::new()
        };
        let input = cx.new(|cx| {
            TextareaState::new(w, cx)
                .auto_grow(1, 4)
                .placeholder("https://example.com")
                .default_value(text.clone())
        });

        Some((
            Self {
                input,
                tab,
                revision,
                selection,
            },
            text,
        ))
    }
}
