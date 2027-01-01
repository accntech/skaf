//! Crop controls share the canvas draft and stay out of the document history.
use super::*;
use crate::word::crop::{CropSession, RATIOS};
use gpui_component::menu::{DropdownMenu as _, PopupMenuItem};

pub(super) fn ratio<Editor: crate::Host>(
    editor: &Editor,
    draft: &CropSession,
    c: Colors,
    cx: &Context<Editor>,
) -> Div {
    let weak = cx.weak_entity();
    let tab_id = editor.active_word();
    let selected = draft.ratio;
    let choices = RATIOS.map(|(label, ratio)| (label, ratio, draft.supports(ratio)));
    let current = RATIOS
        .iter()
        .find(|(_, ratio)| *ratio == selected)
        .map_or("Freeform", |entry| entry.0);
    row()
        .px(px(6.))
        .py(px(8.))
        .gap(px(10.))
        .child(
            div()
                .text_size(px(12.))
                .text_color(c.muted)
                .child("Aspect ratio"),
        )
        .child(
            div().flex_1().min_w_0().child(
                Button::new(
                    "word-picture-crop-ratio",
                    format!("Aspect ratio, {current}"),
                )
                .debug_selector(|| "word-picture-crop-ratio".into())
                .outline()
                .w_full()
                .gap(px(8.))
                .h(px(32.))
                .px(px(8.))
                .justify_between()
                .child(current)
                .child(icon("chevron-down", 13.))
                .choice_menu(move |menu, _, _| {
                    let mut menu = menu.accessibility_label("Aspect ratio");
                    for (label, ratio, enabled) in choices {
                        let weak = weak.clone();
                        menu = menu.item(
                            PopupMenuItem::new(label)
                                .disabled(!enabled)
                                .checked(selected == ratio)
                                .on_click(move |_, w, cx| {
                                    _ = weak.update(cx, |editor, cx| {
                                        if editor.active_word() == tab_id
                                            && let Some(draft) = editor
                                                .word_mut()
                                                .and_then(|t| t.picture.crop.draft_mut())
                                        {
                                            draft.preset(ratio);
                                            w.focus(editor.focus(), cx);
                                            cx.notify();
                                        }
                                    });
                                }),
                        );
                    }
                    menu
                }),
            ),
        )
}

pub(in crate::word) trait WordInspectorPictureCroppingExt: crate::Host {
    fn crop_footer(&self, cx: &Context<Self>) -> Div {
        row()
            .flex_none()
            .gap(px(6.))
            .px(px(12.))
            .py(px(8.))
            .child(
                action_button(
                    "word-picture-crop-reset",
                    "Reset crop",
                    cx.listener(|editor, _, w, cx| {
                        if let Some(draft) = editor
                            .word_mut()
                            .and_then(|tab| tab.picture.crop.draft_mut())
                        {
                            draft.reset();
                            w.focus(editor.focus(), cx);
                            cx.notify();
                        }
                    }),
                )
                .debug_selector(|| "word-picture-crop-reset".into())
                .h(px(32.))
                .px(px(4.))
                .child("Reset crop"),
            )
            .child(::ui::spacer())
            .child(
                action_button(
                    "word-picture-crop-cancel",
                    "Cancel",
                    cx.listener(|editor, _, w, cx| {
                        editor.finish_crop(false, w, cx);
                    }),
                )
                .debug_selector(|| "word-picture-crop-cancel".into())
                .outline()
                .h(px(32.))
                .px(px(8.))
                .child("Cancel"),
            )
            .child(
                action_button(
                    "word-picture-crop-apply",
                    "Apply",
                    cx.listener(|editor, _, w, cx| {
                        editor.finish_crop(true, w, cx);
                    }),
                )
                .debug_selector(|| "word-picture-crop-apply".into())
                .primary()
                .h(px(32.))
                .px(px(10.))
                .child("Apply"),
            )
    }
}
impl<T: crate::Host> WordInspectorPictureCroppingExt for T {}
