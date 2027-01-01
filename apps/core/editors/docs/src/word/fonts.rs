//! Connect the Docs font picker to the current desktop tab.
use super::*;
pub(super) use crate::fonts::Picker;
use gpui_component::popover::Popover;

pub(super) fn new_picker(current: String, panel: bool, w: &mut Window, cx: &mut App) -> Picker {
    let layout = crate::fonts::PickerLayout {
        width: toolbar::MORE_WIDTH,
        header_height: toolbar::BACK_HEIGHT,
        height: toolbar::more_height,
    };
    crate::fonts::new_picker(current, panel, layout, w, cx)
}
trait WordFontsExt: crate::Host {
    fn show_word_fonts(
        &mut self,
        current: String,
        panel: bool,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(tab) = self.word_mut() else { return };
        if tab.storage.read_only() {
            return;
        }
        let picker = new_picker(current, panel, w, cx);
        picker.focus_handle(cx).focus(w, cx);
        cx.subscribe_in(&picker, w, |editor, list, name: &SharedString, w, cx| {
            let Some(tab) = editor.word_mut() else { return };
            if tab.font_picker.as_ref() == Some(list) {
                tab.font_picker = None;
                editor.run_word(
                    "format.font",
                    serde_json::json!({"name": name.as_str()}),
                    w,
                    cx,
                );
            }
        })
        .detach();
        tab.font_picker = Some(picker);
        cx.notify();
    }
}
impl<T: crate::Host> WordFontsExt for T {}

pub(super) use desktop_shell::controls::font_family::popover as picker_popover;

pub(super) fn panel_picker<Editor: crate::Host, Form: 'static>(
    popup: Popover,
    form: fn(&mut Editor) -> Option<&mut Form>,
    picker_slot: fn(&mut Form) -> &mut Option<Picker>,
    current: impl Fn(&Form, &App) -> String + 'static,
    select: impl Fn(&mut Editor, &SharedString, &mut Window, &mut Context<Editor>) + 'static,
    cx: &Context<Editor>,
) -> Popover {
    let select = std::rc::Rc::new(select);
    popup.on_open_change(cx.listener(move |editor, open: &bool, w, cx| {
        let Some(state) = form(editor) else { return };
        if *open {
            let picker = new_picker(current(state, cx), true, w, cx);
            picker.focus_handle(cx).focus(w, cx);
            let select = select.clone();
            cx.subscribe_in(
                &picker,
                w,
                move |editor, list, name: &SharedString, w, cx| {
                    if let Some(slot) = form(editor).map(picker_slot)
                        && slot.as_ref() == Some(list)
                    {
                        *slot = None;
                        select(editor, name, w, cx);
                        w.focus(editor.focus(), cx);
                        cx.notify();
                    }
                },
            )
            .detach();
            *picker_slot(state) = Some(picker);
        } else {
            *picker_slot(state) = None;
        }
        cx.notify();
    }))
}

// The toolbar and inspector can both be visible. Only the opener owns the popup.
pub(super) fn picker_for<'a>(tab: &'a WordTab, panel: bool, cx: &App) -> Option<&'a Picker> {
    tab.font_picker
        .as_ref()
        .filter(|picker| picker.read(cx).in_panel() == panel)
}

pub(super) fn popover<Editor: crate::Host>(
    trigger: ::ui::Button,
    tab: &WordTab,
    current: String,
    in_panel: bool,
    cx: &Context<Editor>,
) -> Popover {
    let picker = picker_for(tab, in_panel, cx);
    picker_popover(
        if in_panel {
            "word-format-font-picker"
        } else {
            "word-font-picker"
        },
        trigger,
        picker,
        cx,
    )
    .on_open_change(cx.listener(move |editor, open: &bool, w, cx| {
        if *open {
            editor.show_word_fonts(current.clone(), in_panel, w, cx);
        } else if let Some(tab) = editor.word_mut()
            && picker_for(tab, in_panel, cx).is_some()
            && let Some(picker) = tab.font_picker.take()
        {
            if picker.focus_handle(cx).is_focused(w) {
                w.focus(editor.focus(), cx);
            }
            cx.notify();
        }
    }))
}
