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

pub(super) fn panel(picker: &Picker, back: Option<::ui::Button>, cx: &App) -> Div {
    let header = row()
        .h(toolbar::BACK_HEIGHT)
        .gap(px(4.))
        .when(back.is_none(), |s| s.pl(px(5.)))
        .children(back)
        .text_size(px(15.))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(::ui::palette(cx).fg)
        .child("Font family");
    toolbar::picker_panel(
        col().child(header).child(picker.clone()),
        ::ui::choice::INSET,
        None,
        cx,
    )
}

pub(super) fn picker_popover(
    id: &'static str,
    trigger: ::ui::Button,
    picker: Option<&Picker>,
    cx: &App,
) -> Popover {
    Popover::new(id)
        .anchor(gpui::Anchor::TopRight)
        .trigger(trigger)
        .open(picker.is_some())
        .appearance(false)
        .when_some(picker, |popup, picker| {
            popup
                .track_focus(&picker.focus_handle(cx))
                .child(panel(picker, None, cx))
        })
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
