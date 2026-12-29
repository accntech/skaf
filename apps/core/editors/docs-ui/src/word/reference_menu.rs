//! Reference actions use the position under the pointer, even with a selection elsewhere.
use super::*;
use gpui_component::menu::{PopupMenu, PopupMenuItem};
use serde_json::{Value, json};
use skaf_docs::doc::{
    PartKind,
    para::{InlineObject, OBJ},
};

enum Action {
    Command(&'static str, Value),
    BackToReference(u32),
}

fn field_at(doc: &WordDocument, at: &Pos) -> Option<(Pos, bool)> {
    let paragraph = doc.para_at(at)?;
    let offsets = [Some(at.off), at.off.checked_sub(OBJ.len_utf8())];
    offsets.into_iter().flatten().find_map(|off| {
        let InlineObject::Field { locked, .. } = paragraph.object_at(off)? else {
            return None;
        };
        Some((Pos::new(at.story, at.path.clone(), off), *locked))
    })
}

pub(super) fn items<Editor: crate::Host>(
    mut menu: PopupMenu,
    editor: &WeakEntity<Editor>,
    tab: &WordTab,
    target: &Rc<clipboard_menu::Target>,
) -> PopupMenu {
    let at = target.clicked_position();
    let doc = &tab.session.doc;
    let mut actions = Vec::new();
    if let Some((pos, locked)) = field_at(doc, at) {
        actions.extend([
            (
                "Update This Field",
                "refresh-cw",
                !locked && tab.command_enabled("references.updateFields"),
                Action::Command("references.updateFields", json!({ "at": pos })),
            ),
            (
                "Toggle Field Codes",
                "file-text",
                tab.command_enabled("fields.toggleCode"),
                Action::Command("fields.toggleCode", json!({ "at": pos })),
            ),
        ]);
    }
    if let Some(id) = notes::note_story(doc, at.story)
        && let Some(note) = doc.parts.get(&id)
    {
        let (label, to) = if note.kind == PartKind::Footnote {
            ("Convert This Note to Endnote", "endnote")
        } else {
            ("Convert This Note to Footnote", "footnote")
        };
        actions.extend([
            (
                "Back to Reference",
                "arrow-left",
                true,
                Action::BackToReference(id),
            ),
            (
                label,
                "replace",
                tab.command_enabled("references.convertNotes"),
                Action::Command("references.convertNotes", json!({ "to": to, "id": id })),
            ),
        ]);
    }
    if actions.is_empty() {
        return menu;
    }
    menu = menu.separator();
    let id = target.id();
    let revision = tab.session.rev();
    for (label, symbol, enabled, action) in actions {
        let editor = editor.clone();
        menu = menu.item(
            PopupMenuItem::new(label)
                .icon(icon(symbol, 15.))
                .disabled(!enabled)
                .on_click(move |_, w, cx| {
                    let _ = editor.update(cx, |editor, cx| {
                        if editor.active_word() != Some(id)
                            || editor.has_dialog()
                            || editor
                                .word()
                                .is_none_or(|tab| tab.session.rev() != revision)
                        {
                            return;
                        }
                        match &action {
                            Action::Command(command, params) => {
                                editor.run_word(command, params.clone(), w, cx);
                            }
                            Action::BackToReference(id) => {
                                editor.back_to_word_reference_for(*id, w, cx);
                            }
                        }
                    });
                }),
        );
    }
    menu
}
