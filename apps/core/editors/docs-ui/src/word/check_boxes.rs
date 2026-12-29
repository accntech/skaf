//! Bind document controls only while the same tab and revision remain active.
use super::*;
use crate::check_boxes::{PageControls, targets as render_targets};
use skaf_docs::layout::Page;

pub(super) fn targets<Editor: crate::Host>(
    page: &Page,
    page_index: usize,
    id: WordId,
    tab: &WordTab,
    equation: Option<&equation::EquationPreview>,
    w: &mut Window,
    cx: &mut Context<Editor>,
) -> Vec<AnyElement> {
    let enabled = tab.command_enabled("developer.toggleCheckBox");
    let rev = tab.session.rev();
    let doc = equation.map_or(&tab.session.doc, |preview| &preview.frame.doc);
    render_targets(
        PageControls {
            page,
            page_index,
            id,
            doc,
            scale: tab.viewport.stack.scale,
            enabled,
        },
        |at| match equation {
            Some(preview) => preview.source_position(at),
            None => at,
        },
        move |editor: &mut Editor, at, w, cx| {
            if editor.active_word() != Some(id)
                || editor.has_dialog()
                || !editor.word().is_some_and(|tab| {
                    tab.session.rev() == rev && tab.command_enabled("developer.toggleCheckBox")
                })
            {
                return;
            }
            cx.stop_propagation();
            editor.apply_word(
                "developer.toggleCheckBox",
                serde_json::json!({ "at": at }),
                false,
                w,
                cx,
            );
        },
        w,
        cx,
    )
}
