use super::clipboard_menu::PasteClipboard;
use super::*;
use serde_json::{Value, json};
use skaf_docs::Selection;
use std::{borrow::Cow, ops::Range};

const CLIPBOARD_FORMAT: &str = "skaf-word-clipboard-v1";

pub(super) fn word_clipboard_data(item: &ClipboardItem) -> Option<Value> {
    let mut metadata = serde_json::from_str::<Value>(item.metadata()?).ok()?;
    if metadata["format"] != CLIPBOARD_FORMAT {
        return None;
    }
    metadata.as_object_mut()?.remove("data")
}

/// A native text client belongs to the tab and input location it was created for.
pub(super) struct WordInput<Editor: crate::Host> {
    bounds: Bounds<Pixels>,
    editor: Entity<Editor>,
    id: WordId,
    epoch: u64,
}

impl<Editor: crate::Host> WordInput<Editor> {
    pub(super) fn new(
        bounds: Bounds<Pixels>,
        editor: Entity<Editor>,
        id: WordId,
        epoch: u64,
    ) -> Self {
        Self {
            bounds,
            editor,
            id,
            epoch,
        }
    }

    fn with_current<T>(
        &self,
        window: &mut Window,
        cx: &mut App,
        callback: impl FnOnce(&mut Editor, &mut Window, &mut Context<Editor>) -> T,
    ) -> Option<T> {
        self.editor.update(cx, |editor, cx| {
            if input_target_matches(
                self.id,
                self.epoch,
                editor.active_word(),
                editor.word().map(|tab| tab.ime.input_epoch),
            ) && editor.ime_accepts_text_input(window, cx)
            {
                Some(callback(editor, window, cx))
            } else {
                None
            }
        })
    }
}

#[cfg(feature = "test-support")]
pub trait WordInputTestExt: crate::Host {
    #[expect(
        clippy::unwrap_used,
        reason = "The input test requires an active Word tab"
    )]
    fn test_word_input(entity: Entity<Self>, w: &Window, cx: &App) -> PlatformInputHandler {
        let tab = entity.read(cx).word().unwrap();
        let id = entity.read(cx).active_word().unwrap();
        let input = WordInput::new(tab.bounds.get(), entity.clone(), id, tab.ime.input_epoch);
        PlatformInputHandler::new(w.to_async(cx), Box::new(input))
    }
}
#[cfg(feature = "test-support")]
impl<T: crate::Host> WordInputTestExt for T {}

fn input_target_matches(
    id: WordId,
    epoch: u64,
    active: Option<WordId>,
    active_epoch: Option<u64>,
) -> bool {
    active == Some(id) && active_epoch == Some(epoch)
}

impl<Editor: crate::Host> InputHandler for WordInput<Editor> {
    fn selected_text_range(
        &mut self,
        ignore_disabled_input: bool,
        window: &mut Window,
        cx: &mut App,
    ) -> Option<UTF16Selection> {
        self.with_current(window, cx, |editor, window, cx| {
            editor.ime_selected_text_range(ignore_disabled_input, window, cx)
        })
        .flatten()
    }

    fn marked_text_range(&mut self, window: &mut Window, cx: &mut App) -> Option<Range<usize>> {
        self.with_current(window, cx, |editor, window, cx| {
            editor.ime_marked_text_range(window, cx)
        })
        .flatten()
    }

    fn text_for_range(
        &mut self,
        range: Range<usize>,
        adjusted_range: &mut Option<Range<usize>>,
        window: &mut Window,
        cx: &mut App,
    ) -> Option<String> {
        self.with_current(window, cx, |editor, window, cx| {
            editor.ime_text_for_range(range, adjusted_range, window, cx)
        })
        .flatten()
    }

    fn replace_text_in_range(
        &mut self,
        range: Option<Range<usize>>,
        text: &str,
        window: &mut Window,
        cx: &mut App,
    ) {
        let _ = self.with_current(window, cx, |editor, window, cx| {
            editor.ime_replace_text_in_range(range, text, window, cx);
        });
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        range: Option<Range<usize>>,
        new_text: &str,
        new_selected_range: Option<Range<usize>>,
        window: &mut Window,
        cx: &mut App,
    ) {
        let _ = self.with_current(window, cx, |editor, window, cx| {
            editor.ime_replace_and_mark_text_in_range(
                range,
                new_text,
                new_selected_range,
                window,
                cx,
            );
        });
    }

    fn unmark_text(&mut self, window: &mut Window, cx: &mut App) {
        let _ = self.with_current(window, cx, |editor, window, cx| {
            editor.ime_unmark_text(window, cx)
        });
    }

    fn paste(&mut self, item: ClipboardItem, window: &mut Window, cx: &mut App) {
        let _ = self.with_current(window, cx, |editor, window, cx| {
            editor.ime_paste(item, window, cx)
        });
    }

    fn bounds_for_range(
        &mut self,
        range: Range<usize>,
        window: &mut Window,
        cx: &mut App,
    ) -> Option<Bounds<Pixels>> {
        self.with_current(window, cx, |editor, window, cx| {
            editor.ime_bounds_for_range(range, self.bounds, window, cx)
        })
        .flatten()
    }

    fn character_index_for_point(
        &mut self,
        point: Point<Pixels>,
        window: &mut Window,
        cx: &mut App,
    ) -> Option<usize> {
        self.with_current(window, cx, |editor, window, cx| {
            editor.ime_character_index_for_point(point, window, cx)
        })
        .flatten()
    }

    fn set_selected_text_range(&mut self, range: Range<usize>, window: &mut Window, cx: &mut App) {
        let _ = self.with_current(window, cx, |editor, window, cx| {
            editor.ime_set_selected_text_range(range, window, cx);
        });
    }

    fn element_bounds(&mut self, window: &mut Window, cx: &mut App) -> Option<Bounds<Pixels>> {
        self.with_current(window, cx, |_, _, _| self.bounds)
    }

    fn text_length_utf16(&mut self, window: &mut Window, cx: &mut App) -> Option<usize> {
        self.with_current(window, cx, |editor, window, cx| {
            editor.ime_text_length_utf16(window, cx)
        })
        .flatten()
    }

    fn accepts_text_input(&mut self, window: &mut Window, cx: &mut App) -> bool {
        self.with_current(window, cx, |_, _, _| ()).is_some()
    }

    fn prefers_ime_for_printable_keys(&mut self, window: &mut Window, cx: &mut App) -> bool {
        self.accepts_text_input(window, cx)
    }
}

use crate::state::WordComposition;

/// Positions in a native text service's UTF-16 range are measured in the current paragraph.
fn utf16_to_byte(text: &str, offset: usize) -> Option<usize> {
    let mut units = 0;
    for (byte, ch) in text.char_indices() {
        if units >= offset {
            return (units == offset).then_some(byte);
        }
        units += ch.len_utf16();
    }
    (units == offset).then_some(text.len())
}

fn byte_range(text: &str, range: Range<usize>) -> Option<Range<usize>> {
    let start = utf16_to_byte(text, range.start)?;
    let end = utf16_to_byte(text, range.end)?;
    (start <= end).then_some(start..end)
}

fn utf16_at(text: &str, offset: usize) -> Option<usize> {
    Some(text.get(..offset)?.encode_utf16().count())
}

fn replacement_selection(tab: &WordTab, range: Range<usize>) -> Option<Selection> {
    let position = &tab.session.sel.drag.end;
    let para = tab.session.doc.para(position.story, &position.path)?;
    let range = byte_range(&para.text, range)?;
    if para.text.get(range.clone())?.contains('\u{fffc}') {
        // Native IMEs may include the selected object marker in the replacement range.
        // Never allow the range to consume adjacent text or a different drawing.
        let (a, b) = tab.session.sel.ordered();
        return (tab.only_shape_selected() && range == (a.off..b.off))
            .then(|| tab.session.sel.clone());
    }
    let mut anchor = position.clone();
    anchor.off = range.start;
    let mut focus = position.clone();
    focus.off = range.end;
    Some(Selection::new(anchor, focus))
}

fn projected_paragraph(tab: &WordTab) -> Option<(Cow<'_, str>, Option<Range<usize>>)> {
    let focus = &tab.session.sel.drag.end;
    let para = tab.session.doc.para(focus.story, &focus.path)?;
    let Some(composition) = tab
        .ime
        .composition
        .as_ref()
        .filter(|state| state.is_current(&tab.session))
    else {
        return Some((Cow::Borrowed(&para.text), None));
    };
    let (start, end) = composition.replacement.ordered();
    if start.story != end.story || start.path != end.path {
        let length = tab.ime.preedit.encode_utf16().count();
        return Some((Cow::Borrowed(&tab.ime.preedit), Some(0..length)));
    }
    let before = para.text.get(..start.off)?;
    let after = para.text.get(end.off..)?;
    let start = before.encode_utf16().count();
    let end = start + tab.ime.preedit.encode_utf16().count();
    Some((
        Cow::Owned(format!("{before}{}{after}", tab.ime.preedit)),
        Some(start..end),
    ))
}

fn updated_preedit(tab: &WordTab, range: Option<Range<usize>>, text: &str) -> Option<String> {
    let Some(range) = range else {
        return Some(text.to_owned());
    };
    let (_, mark) = projected_paragraph(tab)?;
    let mark = mark?;
    if range.start < mark.start || range.end > mark.end {
        return None;
    }
    let bytes = byte_range(
        &tab.ime.preedit,
        range.start - mark.start..range.end - mark.start,
    )?;
    let mut updated = tab.ime.preedit.clone();
    updated.replace_range(bytes, text);
    Some(updated)
}

pub trait WordInputExt: crate::Host {
    fn word_key(&mut self, keystroke: &Keystroke, w: &mut Window, cx: &mut Context<Self>) {
        let Some(tab) = self.word() else { return };
        let key = keystroke.key.as_str();
        if tab.shapes.armed() {
            if key == "escape" {
                self.word_escape(w, cx);
            } else if key == "enter" {
                self.finish_shape(keystroke.modifiers.shift, w, cx);
            }
            w.prevent_default();
            cx.stop_propagation();
            return;
        }
        if tab.crop_active() {
            if key == "enter" {
                self.finish_crop(true, w, cx);
            }
            if key != "tab" {
                w.prevent_default();
                cx.stop_propagation();
            }
            return;
        }
        if tab.ime.composition.is_some() {
            if key == "escape" {
                self.ime_unmark_text(w, cx);
                w.prevent_default();
                cx.stop_propagation();
            }
            return;
        }

        let mods = keystroke.modifiers;
        let shortcut = mods.secondary(cx);
        let mac = cx.platform_info().is_mac();
        if shortcut && !mods.alt {
            match key {
                "c" | "x" | "v" if !mods.shift => {
                    self.word_clipboard(
                        match key {
                            "c" => "copy",
                            "x" => "cut",
                            _ => "paste",
                        },
                        w,
                        cx,
                    );
                    w.prevent_default();
                    cx.stop_propagation();
                    return;
                }
                "f" if !mods.shift => {
                    self.dispatch(Command::Search, w, cx);
                    w.prevent_default();
                    cx.stop_propagation();
                    return;
                }
                _ => {}
            }
        }
        let command = match key {
            "left" if shortcut && mac => "caret.home",
            "right" if shortcut && mac => "caret.end",
            "left" if shortcut || mods.alt => "caret.wordLeft",
            "right" if shortcut || mods.alt => "caret.wordRight",
            "up" if shortcut || mods.alt => "caret.paraUp",
            "down" if shortcut || mods.alt => "caret.paraDown",
            "left" => "caret.left",
            "right" => "caret.right",
            "up" => "caret.up",
            "down" => "caret.down",
            "home" if shortcut => "caret.docStart",
            "end" if shortcut => "caret.docEnd",
            "home" => "caret.home",
            "end" => "caret.end",
            "pageup" => "caret.pageUp",
            "pagedown" => "caret.pageDown",
            "backspace" | "delete" if tab.selected_list_marker.is_some() => {
                self.word_escape(w, cx);
                w.prevent_default();
                cx.stop_propagation();
                return;
            }
            "backspace" | "delete" if skaf_docs::drawing::whole_drawing_selected(&tab.session) => {
                skaf_docs::drawing::DELETE_SELECTION
            }
            "backspace" if shortcut && mods.shift => "text.deleteSentenceBack",
            "backspace" if shortcut || mods.alt => "text.deleteWordBack",
            "delete" if shortcut || mods.alt => "text.deleteWordForward",
            "backspace" => "text.backspace",
            "delete" => "text.delete",
            "enter" if shortcut && mods.shift => "text.columnBreak",
            "enter" if shortcut => "text.pageBreak",
            "enter" if mods.shift => "text.lineBreak",
            "enter" => "text.newParagraph",
            "tab" if mods.shift && !shortcut => "text.backTab",
            "tab" if !shortcut => "text.tab",
            "escape" if !tab.session.sel.is_collapsed() => "select.collapse",
            "a" if shortcut && !mods.shift && !mods.alt => "select.all",
            "s" if shortcut && mods.alt && mods.shift => "styles.pane",
            "b" if shortcut && !mods.shift && !mods.alt => "format.bold",
            "i" if shortcut && !mods.shift && !mods.alt => "format.italic",
            "u" if shortcut && !mods.shift && !mods.alt => "format.underline",
            "." | ">" if shortcut && mods.shift && !mods.alt => "format.growFont",
            "," | "<" if shortcut && mods.shift && !mods.alt => "format.shrinkFont",
            "f3" if mods.shift && !shortcut && !mods.alt => "format.changeCase",
            "z" if shortcut && mods.shift && !mods.alt => "edit.redo",
            "z" if shortcut && !mods.alt => "edit.undo",
            "y" if shortcut && !mods.shift && !mods.alt => "edit.redo",
            "g" if shortcut && mods.shift && !mods.alt => "edit.findPrevious",
            "g" if shortcut && !mods.alt => "edit.findNext",
            _ => return,
        };
        self.run_word(command, json!({"extend": mods.shift}), w, cx);
        w.prevent_default();
        cx.stop_propagation();
    }
}
impl<T: crate::Host> WordInputExt for T {}

pub(in crate::word) trait WordInputOps: crate::Host {
    fn word_clipboard(&mut self, action: &str, w: &mut Window, cx: &mut Context<Self>) {
        if matches!(action, "copy" | "cut")
            && self
                .word()
                .is_some_and(|tab| tab.selected_list_marker.is_some())
        {
            return;
        }
        match action {
            "copy" | "cut" => {
                let cmd = if action == "copy" {
                    "edit.copy"
                } else {
                    "edit.cut"
                };
                let Some(tab) = self.word_mut() else { return };
                // Skaf Docs changes these together on a successful operation. Keep the
                // system clipboard and the previous mirrors on refusal.
                let previous = (
                    std::mem::take(&mut tab.session.clipboard_text),
                    std::mem::take(&mut tab.session.clipboard_html),
                    std::mem::take(&mut tab.session.clipboard_rtf),
                );
                self.run_word(cmd, json!({}), w, cx);
                let Some(tab) = self.word_mut() else { return };
                let session = &mut tab.session;
                if session.clipboard_text.is_empty()
                    && session.clipboard_html.is_empty()
                    && session.clipboard_rtf.is_empty()
                {
                    (
                        session.clipboard_text,
                        session.clipboard_html,
                        session.clipboard_rtf,
                    ) = previous;
                    return;
                }
                cx.write_to_clipboard(ClipboardItem::new_string_with_json_metadata(
                    session.clipboard_text.clone(),
                    json!({"format": CLIPBOARD_FORMAT, "data": {
                        "text": session.clipboard_text,
                        "html": session.clipboard_html,
                        "rtf": session.clipboard_rtf,
                    }}),
                ));
            }
            "paste" => {
                self.paste_word_clipboard(cx.read_from_clipboard(), w, cx);
            }
            _ => {}
        }
    }
}
impl<T: crate::Host> WordInputOps for T {}

trait WordInputLocal: crate::Host {
    fn paste_word_clipboard(
        &mut self,
        item: Option<ClipboardItem>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(params) = PasteClipboard::read(item, false, cx).into_paste_parameters() {
            self.run_word("edit.paste", params, w, cx);
        }
    }

    fn word_replace_selection(
        &mut self,
        selection: Option<Selection>,
        text: &str,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(tab) = self.word() else { return };
        if let Some(selection) = selection
            && selection != tab.session.sel
        {
            self.run_word(
                "select.range",
                json!({"anchor": selection.drag.start, "focus": selection.drag.end}),
                w,
                cx,
            );
            if !self.word().is_some_and(|tab| tab.session.sel == selection) {
                return;
            }
        }
        if self.word().is_some_and(|tab| tab.only_shape_selected()) {
            // An empty IME replacement cancels text entry. Explicit Delete still
            // goes through the drawing command in word_key.
            if !text.is_empty() && self.word_command_enabled("shape.editText") {
                self.run_word("shape.editText", json!({"text":text}), w, cx);
            }
        } else if !text.is_empty() {
            self.run_word(
                "text.insert",
                json!({"text": text, "paragraphs": text.contains(['\n', '\r'])}),
                w,
                cx,
            );
        } else if self
            .word()
            .is_some_and(|tab| !tab.session.sel.is_collapsed())
        {
            self.run_word("text.delete", json!({}), w, cx);
        }
    }
}
impl<T: crate::Host> WordInputLocal for T {}

trait WordInputHandler: crate::Host {
    fn ime_text_for_range(
        &mut self,
        range: Range<usize>,
        adjusted_range: &mut Option<Range<usize>>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<String> {
        let (text, _) = projected_paragraph(self.word()?)?;
        let bytes = byte_range(&text, range.clone())?;
        *adjusted_range = Some(range);
        Some(text.get(bytes)?.to_owned())
    }

    fn ime_selected_text_range(
        &mut self,
        _: bool,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        let tab = self.word()?;
        let (text, mark) = projected_paragraph(tab)?;
        if let Some(mark) = mark {
            let selected = &tab.ime.composition.as_ref()?.selected;
            return Some(UTF16Selection {
                range: mark.start + selected.start..mark.start + selected.end,
                reversed: false,
            });
        }
        let sel = &tab.session.sel;
        let focus = utf16_at(&text, sel.drag.end.off)?;
        let anchor = if sel.drag.start.story == sel.drag.end.story
            && sel.drag.start.path == sel.drag.end.path
        {
            utf16_at(&text, sel.drag.start.off)?
        } else {
            focus
        };
        Some(UTF16Selection {
            range: anchor.min(focus)..anchor.max(focus),
            reversed: focus < anchor,
        })
    }

    fn ime_marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> {
        projected_paragraph(self.word()?)?.1
    }

    fn ime_unmark_text(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(tab) = self.word_mut() {
            tab.ime.composition = None;
            tab.ime.preedit.clear();
            cx.notify();
        }
    }

    fn ime_paste(&mut self, item: ClipboardItem, w: &mut Window, cx: &mut Context<Self>) {
        self.paste_word_clipboard(Some(item), w, cx);
    }

    fn ime_replace_text_in_range(
        &mut self,
        range: Option<Range<usize>>,
        text: &str,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(tab) = self.word() else { return };
        let edit = if let Some(composition) = &tab.ime.composition {
            composition
                .is_current(&tab.session)
                .then(|| {
                    updated_preedit(tab, range, text)
                        .map(|text| (Some(composition.replacement.clone()), text))
                })
                .flatten()
        } else if let Some(range) = range {
            replacement_selection(tab, range).map(|selection| (Some(selection), text.to_owned()))
        } else {
            Some((None, text.to_owned()))
        };
        self.ime_unmark_text(w, cx);
        if let Some((selection, text)) = edit {
            self.word_replace_selection(selection, &text, w, cx);
        }
    }

    fn ime_replace_and_mark_text_in_range(
        &mut self,
        range: Option<Range<usize>>,
        text: &str,
        selected: Option<Range<usize>>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if text.is_empty() {
            self.ime_unmark_text(w, cx);
            return;
        }
        let Some(tab) = self.word_mut() else { return };
        let (replacement, text) = if let Some(state) = &tab.ime.composition {
            if !state.is_current(&tab.session) {
                return;
            }
            let Some(text) = updated_preedit(tab, range, text) else {
                return;
            };
            (state.replacement.clone(), text)
        } else if let Some(range) = range {
            let Some(selection) = replacement_selection(tab, range) else {
                return;
            };
            (selection, text.to_owned())
        } else {
            (tab.session.sel.clone(), text.to_owned())
        };
        let length = text.encode_utf16().count();
        let selected = selected
            .filter(|selection| byte_range(&text, selection.clone()).is_some())
            .unwrap_or(length..length);
        tab.ime.composition = Some(WordComposition {
            source: tab.session.sel.clone(),
            replacement,
            revision: tab.session.rev(),
            selected,
        });
        tab.ime.preedit = text;
        cx.notify();
    }

    fn ime_bounds_for_range(
        &mut self,
        _: Range<usize>,
        bounds: Bounds<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        // The canvas receives its final origin after layout and scrolling.
        // Use this frame's origin when Cocoa places the candidate window.
        Some(self.word()?.viewport.caret_in_stack? + bounds.origin)
    }

    fn ime_character_index_for_point(
        &mut self,
        point: Point<Pixels>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<usize> {
        let tab = self.word()?;
        if !(tab.viewport.caret_in_stack? + tab.bounds.get().origin).contains(&point) {
            return None;
        }
        Some(self.ime_selected_text_range(false, w, cx)?.range.end)
    }

    fn ime_text_length_utf16(&mut self, _: &mut Window, _: &mut Context<Self>) -> Option<usize> {
        Some(projected_paragraph(self.word()?)?.0.encode_utf16().count())
    }

    fn ime_accepts_text_input(&self, w: &mut Window, _cx: &mut Context<Self>) -> bool {
        !self.has_dialog()
            && self.focus().is_focused(w)
            && self
                .word()
                .is_some_and(|tab| !tab.storage.read_only() && !tab.showing_autofill_preview())
    }

    fn ime_set_selected_text_range(
        &mut self,
        range: Range<usize>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(tab) = self.word_mut() else { return };
        if tab.ime.composition.is_some() {
            let Some((_, Some(mark))) = projected_paragraph(tab) else {
                return;
            };
            if range.start < mark.start || range.end > mark.end {
                return;
            }
            let selected = range.start - mark.start..range.end - mark.start;
            if byte_range(&tab.ime.preedit, selected.clone()).is_some()
                && let Some(composition) = &mut tab.ime.composition
            {
                composition.selected = selected;
                cx.notify();
            }
        } else if let Some(selection) = replacement_selection(tab, range) {
            self.run_word(
                "select.range",
                json!({"anchor": selection.drag.start, "focus": selection.drag.end}),
                w,
                cx,
            );
        }
    }
}
impl<T: crate::Host> WordInputHandler for T {}

#[cfg(test)]
mod tests {
    use super::{WordId, byte_range, input_target_matches, utf16_at};
    use std::ops::Range;

    #[test]
    fn stale_native_input_target_is_rejected_after_tab_or_caret_change() {
        let origin = WordId(10);
        let other = WordId(11);
        assert!(input_target_matches(origin, 3, Some(origin), Some(3)));
        assert!(!input_target_matches(origin, 3, Some(other), Some(3)));
        assert!(!input_target_matches(origin, 3, Some(origin), Some(4)));
        assert!(!input_target_matches(origin, 3, None, None));
    }

    #[test]
    fn native_ranges_reject_split_surrogates_and_reversed_ranges() {
        let text = "a😀é";
        assert_eq!(byte_range(text, 1..3), Some(1..5));
        assert_eq!(byte_range(text, 3..4), Some(5..7));
        assert_eq!(byte_range(text, 1..2), None);
        let reversed = Range { start: 4, end: 1 };
        assert_eq!(byte_range(text, reversed), None);
        assert_eq!(utf16_at(text, 6), None);
    }
}
