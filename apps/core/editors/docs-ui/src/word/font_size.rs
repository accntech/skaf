//! Editable font size combobox with a scrollable preset popup for the Word toolbar and inspector.
use super::*;
use desktop_shell::controls::font_size::{self as shared, valid_draft};
use serde_json::json;
pub(super) use shared::format_size;

pub(super) const SIZES: &[f32] = &[
    5., 5.5, 6.5, 7.5, 8., 9., 10., 10.5, 11., 12., 14., 16., 18., 20., 22., 24., 26., 28., 36.,
    48., 72.,
];

const MAX_SIZE: f32 = 1638.;

fn parse_size(text: &str) -> Option<f32> {
    shared::parse_size(text, MAX_SIZE)
}

fn preset_index(size: f32) -> Option<usize> {
    shared::preset_index(SIZES, size)
}

fn current_size(tab: &WordTab) -> f32 {
    if let Some(marker) = tab.marker_character() {
        return marker.size;
    }
    let session = &tab.session;
    let paragraph = skaf_docs::selection_para(session);
    session
        .doc
        .styles
        .resolve_char(Some(&paragraph.style), &session.caret_props())
        .size
}

pub(super) struct State {
    inputs: [Entity<InputState>; 2],
    open: Option<bool>,
    editing: Option<bool>,
    original: f32,
    presets: shared::Presets,
    syncing: bool,
}

impl State {
    pub(super) fn new<Editor: crate::Host>(
        id: WordId,
        w: &mut Window,
        cx: &mut Context<Editor>,
    ) -> Self {
        let inputs = std::array::from_fn(|index| {
            let panel = index == 1;
            let field = cx.new(|cx| InputState::new(w, cx).validate(|text, _| valid_draft(text)));
            cx.subscribe_in(
                &field,
                w,
                move |editor, field, event: &InputEvent, w, cx| {
                    if editor.active_word() != Some(id) {
                        return;
                    }
                    let Some(tab) = editor.word_mut() else {
                        return;
                    };
                    if &tab.font_size.inputs[index] != field || tab.storage.read_only() {
                        return;
                    }
                    match event {
                        InputEvent::Focus => {
                            let size = current_size(tab);
                            if tab.font_size.editing != Some(panel) {
                                tab.font_size.editing = Some(panel);
                                tab.font_size.original = size;
                            }
                            field.update(cx, |input, cx| input.select_all(w, cx));
                            cx.notify();
                        }
                        InputEvent::Change => {
                            if tab.font_size.syncing {
                                return;
                            }
                            if tab.font_size.editing != Some(panel) {
                                if !field.focus_handle(cx).is_focused(w) {
                                    return;
                                }
                                tab.font_size.editing = Some(panel);
                                tab.font_size.original = current_size(tab);
                            }
                            let value = field.read(cx).value();
                            let matched = parse_size(&value).and_then(preset_index);
                            if tab.font_size.open == Some(panel) {
                                tab.font_size.presets.highlight(matched);
                            }
                            cx.notify();
                        }
                        InputEvent::PressEnter { .. } => {
                            editor.commit_font_size(panel, true, w, cx);
                        }
                        InputEvent::Blur => {
                            if tab.font_size.editing == Some(panel) {
                                editor.commit_font_size(panel, false, w, cx);
                            }
                        }
                    }
                },
            )
            .detach();
            field
        });
        Self {
            inputs,
            open: None,
            editing: None,
            original: 12.,
            presets: shared::Presets::default(),
            syncing: false,
        }
    }

    fn input(&self, panel: bool) -> &Entity<InputState> {
        &self.inputs[usize::from(panel)]
    }

    pub(super) fn sync(&self, panel: bool, current: f32, w: &mut Window, cx: &mut App) {
        let field = self.input(panel);
        if self.editing == Some(panel) || field.focus_handle(cx).is_focused(w) {
            return;
        }
        let expected = format_size(current);
        if field.read(cx).value().as_str() != expected {
            field.update(cx, |input, cx| input.set_value(expected, w, cx));
        }
    }

    pub(super) fn dismiss(&mut self) {
        self.open = None;
        self.editing = None;
        self.presets.dismiss();
    }

    fn set_value(&mut self, panel: bool, text: String, select: bool, w: &mut Window, cx: &mut App) {
        self.syncing = true;
        self.inputs[usize::from(panel)].update(cx, |input, cx| {
            input.set_value(text, w, cx);
            if select {
                input.select_all(w, cx);
            }
        });
        self.syncing = false;
    }
}

trait WordFontSizeExt: crate::Host {
    fn focus_font_size_input(
        &mut self,
        panel: bool,
        current: f32,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(tab) = self.word_mut() else { return };
        if tab.storage.read_only() {
            return;
        }
        tab.font_size.editing = Some(panel);
        tab.font_size.original = current;
        let text = format_size(current);
        tab.font_size.set_value(panel, text, true, w, cx);
        tab.font_size.input(panel).update(cx, |input, cx| {
            input.focus(w, cx);
            input.select_all(w, cx);
        });
        cx.notify();
    }

    fn toggle_font_size_popup(
        &mut self,
        panel: bool,
        current: f32,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(tab) = self.word_mut() else { return };
        if tab.storage.read_only() {
            return;
        }
        if tab.font_size.open == Some(panel) {
            self.commit_font_size(panel, true, w, cx);
            return;
        }
        tab.font_picker = None;
        tab.font_color.dismiss();
        tab.lists.dismiss();
        tab.font_size.open = Some(panel);
        tab.font_size.editing = Some(panel);
        tab.font_size.original = current;
        let active = preset_index(current);
        tab.font_size.presets.show(active);
        let text = format_size(current);
        tab.font_size.set_value(panel, text, true, w, cx);
        tab.font_size.input(panel).update(cx, |input, cx| {
            input.focus(w, cx);
            input.select_all(w, cx);
        });
        cx.notify();
    }

    fn choose_font_size(&mut self, panel: bool, size: f32, w: &mut Window, cx: &mut Context<Self>) {
        let Some(tab) = self.word_mut() else { return };
        if tab.storage.read_only() {
            return;
        }
        tab.font_size.dismiss();
        tab.font_size
            .set_value(panel, format_size(size), false, w, cx);
        self.run_word("format.size", json!({"size": size}), w, cx);
        w.focus(self.focus(), cx);
        cx.notify();
    }

    fn commit_font_size(
        &mut self,
        panel: bool,
        refocus: bool,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(tab) = self.word_mut() else { return };
        if tab.storage.read_only() {
            tab.font_size.dismiss();
            return;
        }
        let original = if tab.font_size.editing == Some(panel) {
            tab.font_size.original
        } else {
            current_size(tab)
        };
        let raw = tab.font_size.input(panel).read(cx).value().to_string();
        tab.font_size.dismiss();
        if let Some(size) = parse_size(&raw) {
            let snapped = (size * 2.).round() / 2.;
            tab.font_size
                .set_value(panel, format_size(snapped), false, w, cx);
            if (snapped - original).abs() > 0.01 {
                self.run_word("format.size", json!({"size": snapped}), w, cx);
            }
        } else {
            tab.font_size
                .set_value(panel, format_size(original), false, w, cx);
        }
        if refocus {
            w.focus(self.focus(), cx);
        }
        cx.notify();
    }

    fn cancel_font_size(&mut self, panel: bool, w: &mut Window, cx: &mut Context<Self>) {
        let Some(tab) = self.word_mut() else { return };
        let original = if tab.font_size.editing == Some(panel) {
            tab.font_size.original
        } else {
            current_size(tab)
        };
        tab.font_size.dismiss();
        tab.font_size
            .set_value(panel, format_size(original), false, w, cx);
        w.focus(self.focus(), cx);
        cx.notify();
    }

    fn step_font_size(
        &mut self,
        panel: bool,
        forward: bool,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(tab) = self.word_mut() else { return };
        if tab.storage.read_only() {
            return;
        }
        let current = current_size(tab);
        if tab.font_size.open != Some(panel) {
            tab.font_size.open = Some(panel);
            tab.font_size.editing = Some(panel);
            tab.font_size.original = current;
            tab.font_size.presets.dismiss();
        }
        if let Some(size) = tab.font_size.presets.step(SIZES, Some(current), forward) {
            tab.font_size
                .set_value(panel, format_size(size), true, w, cx);
        }
        cx.notify();
    }
}
impl<T: crate::Host> WordFontSizeExt for T {}

pub(super) fn control<Editor: crate::Host>(
    id: WordId,
    tab: &WordTab,
    current: f32,
    panel: bool,
    enabled: bool,
    w: &Window,
    cx: &Context<Editor>,
) -> impl IntoElement + use<Editor> {
    let control_id = if panel {
        "word-format-size"
    } else {
        "word-font-size"
    };
    let width = (!panel).then(|| {
        px(if f32::from(w.viewport_size().width) < 390. {
            62.
        } else {
            72.
        })
    });
    let weak = cx.weak_entity();
    shared::Control {
        id: control_id.into(),
        toggle_suffix: "toggle",
        input: tab.font_size.input(panel),
        current: Some(current),
        width,
        enabled,
        is_open: tab.font_size.open == Some(panel),
        active: tab.font_size.presets.active,
        scroll: tab.font_size.presets.scroll.clone(),
        sizes: SIZES,
        max_size: MAX_SIZE,
    }
    .render(w, cx, move |action, w, cx| {
        let _ = weak.update(cx, |editor, cx| {
            if editor.active_word() != Some(id) {
                return;
            }
            match action {
                shared::Action::Focus => editor.focus_font_size_input(panel, current, w, cx),
                shared::Action::Toggle => editor.toggle_font_size_popup(panel, current, w, cx),
                shared::Action::Commit(refocus) => {
                    if refocus
                        || editor
                            .word()
                            .is_some_and(|tab| tab.font_size.open == Some(panel))
                    {
                        editor.commit_font_size(panel, refocus, w, cx);
                    }
                }
                shared::Action::Cancel => editor.cancel_font_size(panel, w, cx),
                shared::Action::Step(forward) => editor.step_font_size(panel, forward, w, cx),
                shared::Action::Choose(size) => editor.choose_font_size(panel, size, w, cx),
            }
        });
    })
}

#[cfg(test)]
mod tests {
    use super::{format_size, parse_size, valid_draft};

    #[test]
    fn font_size_parsing_and_formatting_accept_valid_numbers_only() {
        assert_eq!(format_size(12.0), "12");
        assert_eq!(format_size(10.5), "10.5");
        assert_eq!(format_size(7.5), "7.5");

        assert_eq!(parse_size("20"), Some(20.));
        assert_eq!(parse_size(" 10.5 "), Some(10.5));
        assert_eq!(parse_size("14 pt"), Some(14.));
        assert_eq!(parse_size("1"), Some(1.));
        assert_eq!(parse_size("1638"), Some(1638.));

        assert_eq!(parse_size(""), None);
        assert_eq!(parse_size("0"), None);
        assert_eq!(parse_size("0.5"), None);
        assert_eq!(parse_size("1639"), None);
        assert_eq!(parse_size("abc"), None);

        assert!(valid_draft(""));
        assert!(valid_draft("20"));
        assert!(valid_draft("10.5"));
        assert!(valid_draft("10."));
        assert!(!valid_draft("10.5.2"));
        assert!(!valid_draft("-5"));
        assert!(!valid_draft("12pt"));
    }
}
