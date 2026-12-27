//! Apply the Docs replacement list to editable prose fields in the desktop shell.
use crate::Editor;
use gpui::{Context, Entity, Focusable, Window};
use gpui_base::input::{InputBaseState, InputEditsEvent, InputModeKind, RopeExt};

pub(super) fn attach<M: InputModeKind>(
    input: &Entity<InputBaseState<M>>,
    window: &Window,
    cx: &mut Context<Editor>,
) {
    cx.subscribe_in(
        input,
        window,
        |editor, input, event: &InputEditsEvent, w, cx| {
            let [(edit, text)] = event.edits() else {
                return;
            };
            let field = input.read(cx);
            let caret = edit.new_end_byte;
            if !editor.prefs.editing.autocorrect
                || edit.old_end_byte != edit.start_byte
                || caret != edit.start_byte + 1
                || !field.is_editable()
                || field.is_composing()
                || !field.focus_handle(cx).is_focused(w)
                || field.selected_range() != (caret..caret)
                || field.selections().len() != 1
                || field.text() != text
                || !matches!(
                    text.slice(edit.start_byte..caret).chars().next(),
                    Some(' ' | '.' | ',' | ';' | ':' | '!' | '?' | '\n')
                )
            {
                return;
            }

            let line = text.line_start_offset(edit.start_position.row);
            let prefix = text.slice(line..edit.start_byte).to_string();
            let Some((start, replacement)) = skaf_docs::plain_autocorrect(&prefix) else {
                return;
            };
            if prefix[start..] == replacement {
                return;
            }

            input.update(cx, |field, cx| {
                field.set_selected_range(line + start..edit.start_byte, cx);
                field.replace(&replacement, w, cx);
                let caret = field.cursor() + 1;
                field.set_selected_range(caret..caret, cx);
            });
        },
    )
    .detach();
}
