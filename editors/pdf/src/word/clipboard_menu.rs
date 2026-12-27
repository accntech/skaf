use super::*;
use gpui::{ClipboardEntry, ClipboardItem, ImageFormat};
use gpui_component::menu::{PopupMenu, PopupMenuItem};
use serde_json::{Value, json};
use skaf_docs::{Selection, base64_encode, paste};

struct PasteClipboard {
    params: Value,
    picture: Option<Vec<u8>>,
}

impl PasteClipboard {
    fn new(item: Option<ClipboardItem>) -> Self {
        let internal = item.as_ref().and_then(input::word_clipboard_data);
        let mut params = json!({"privateClipboard": internal.is_some()});
        for name in ["text", "html", "rtf"] {
            if let Some(value) = internal
                .as_ref()
                .and_then(|data| data[name].as_str())
                .filter(|value| value.len() <= paste::MAX_PASTE_BYTES)
            {
                params[name] = json!(value);
            }
        }
        if params["text"].is_null()
            && let Some(text) = item.as_ref().and_then(ClipboardItem::text)
            && text.len() <= paste::MAX_PASTE_BYTES
        {
            params["text"] = Value::String(text);
        }
        if params["text"].is_null() {
            params["text"] = json!("");
        }
        let picture = item.and_then(|item| {
            item.into_entries().find_map(|entry| match entry {
                ClipboardEntry::Image(image)
                    if matches!(
                        image.format,
                        ImageFormat::Png
                            | ImageFormat::Jpeg
                            | ImageFormat::Webp
                            | ImageFormat::Gif
                            | ImageFormat::Bmp
                            | ImageFormat::Tiff
                    ) && picture_fits(image.bytes.len()) =>
                {
                    Some(image.bytes)
                }
                _ => None,
            })
        });
        Self { params, picture }
    }

    fn formats(&self, session: &WordSession) -> Vec<&'static str> {
        let mut formats = paste::available(session, &self.params);
        if self.picture.is_some() {
            formats.push("picture");
        }
        formats
    }

    fn parameters(&self, format: &str) -> Value {
        let mut params = self.params.clone();
        params["as"] = json!(format);
        if format == "picture"
            && let Some(bytes) = &self.picture
        {
            params["picture"] = Value::String(base64_encode(bytes));
        }
        params
    }

    #[cfg(all(target_os = "macos", not(test)))]
    fn read_native_formats(&mut self) {
        use objc2_app_kit::NSPasteboard;
        use objc2_foundation::NSString;

        let board = NSPasteboard::generalPasteboard();
        for (key, flavor) in [("html", "public.html"), ("rtf", "public.rtf")] {
            if self.params[key].is_null()
                && let Some(data) = board.dataForType(&NSString::from_str(flavor))
                && data.len() <= paste::MAX_PASTE_BYTES
                && let Ok(text) = String::from_utf8(data.to_vec())
            {
                self.params[key] = Value::String(text);
            }
        }
        if self.picture.is_none() {
            self.picture = ["public.png", "public.tiff"]
                .into_iter()
                .find_map(|flavor| {
                    let data = board.dataForType(&NSString::from_str(flavor))?;
                    picture_fits(data.len()).then(|| data.to_vec())
                });
        }
    }

    #[cfg(not(all(target_os = "macos", not(test))))]
    fn read_native_formats(&mut self) {}
}

fn picture_fits(bytes: usize) -> bool {
    bytes > 0 && bytes <= paste::MAX_PICTURE_BYTES / 4 * 3
}

#[cfg(test)]
mod tests {
    use super::{PasteClipboard, WordDocument, WordSession};
    use gpui::{ClipboardItem, Image, ImageFormat};
    use serde_json::json;

    #[test]
    fn word_paste_special_offers_no_stale_text_for_an_image_or_empty_clipboard() {
        let mut session = WordSession::new(WordDocument::from_text("old copy"));
        session.run("select.all", &json!({})).unwrap();
        session.run("edit.copy", &json!({})).unwrap();
        assert!(PasteClipboard::new(None).formats(&session).is_empty());

        let image = Image::from_bytes(ImageFormat::Png, vec![1, 2, 3]);
        let clipboard = PasteClipboard::new(Some(ClipboardItem::new_image(&image)));
        assert_eq!(clipboard.formats(&session), ["picture"]);
        assert_eq!(clipboard.parameters("picture")["picture"], "AQID");

        let text = ClipboardItem::new_string("old copy".into());
        let clipboard = PasteClipboard::new(Some(text));
        assert_eq!(clipboard.formats(&session), ["text"]);
    }
}

struct Target {
    id: WordId,
    revision: u64,
    selection: Selection,
    cells: Option<skaf_docs::CellRange>,
    caret: Option<skaf_docs::doc::Pos>,
    page: usize,
}

impl Target {
    fn activate(&self, editor: &mut Editor, w: &mut Window, cx: &mut Context<Editor>) -> bool {
        if editor.words.active != Some(self.id)
            || editor.dialog.is_some()
            || editor.word().is_none_or(|tab| {
                tab.session.rev() != self.revision
                    || tab.session.sel != self.selection
                    || tab.session.cell_range() != self.cells.as_ref()
            })
        {
            return false;
        }
        if let Some(pos) = &self.caret {
            if let Some(tab) = editor.word_mut() {
                tab.session.set_page_hint(self.page);
                tab.selected_list_marker = None;
            }
            editor.run_word("caret.set", json!({"pos": pos}), w, cx);
            return editor
                .word()
                .is_some_and(|tab| tab.session.sel.drag.end == *pos);
        }
        true
    }
}

pub(super) fn build(
    mut menu: PopupMenu,
    editor: &WeakEntity<Editor>,
    id: WordId,
    page: usize,
    clicked: Option<Point<Pixels>>,
    w: &mut Window,
    cx: &mut Context<PopupMenu>,
) -> PopupMenu {
    let Some((target, has_selection, writable, can_paste, clipboard, formats)) = editor
        .update(cx, |state, cx| {
            if state.words.active != Some(id) || state.dialog.is_some() {
                return None;
            }
            let tab = state.word_mut()?;
            if tab.crop_active() || tab.picture.drag.is_some() || tab.transforming_table() {
                return None;
            }
            let caret = if let Some(clicked) = clicked {
                let point = (clicked - tab.bounds.get().origin - tab.stack.sheet(page).origin)
                    / tab.stack.scale;
                let (x, y) = (f32::from(point.x), f32::from(point.y));
                let layout = tab.session.layout();
                let story = layout
                    .pages
                    .get(page)
                    .and_then(|sheet| notes::story_at(&tab.session.doc, sheet, x, y))
                    .or_else(|| layout.story_at(page, x, y))
                    .unwrap_or_else(|| tab.session.story());
                let pos = layout.hit(page, x, y, story)?;
                let (start, end) = tab.session.sel.ordered_refs();
                let in_selection = pos.story == start.story && start <= &pos && &pos <= end;
                let in_cells = tab.session.cell_range().is_some_and(|cells| {
                    layout
                        .cell_at(page, x, y)
                        .is_some_and(|(story, table, row, col)| {
                            story == cells.story
                                && table == cells.table
                                && (cells.rows.0..=cells.rows.1).contains(&row)
                                && (cells.cols.0..=cells.cols.1).contains(&col)
                        })
                });
                (!(in_selection || in_cells)
                    || !tab.session.also_selected.is_empty()
                    || tab.selected_list_marker.is_some())
                .then_some(pos)
            } else {
                if tab.session.page_hint != page {
                    return None;
                }
                None
            };
            let session = &tab.session;
            let target = Rc::new(Target {
                id,
                revision: session.rev(),
                selection: session.sel.clone(),
                cells: session.cell_range().cloned(),
                caret,
                page,
            });
            let has_selection = target.caret.is_none()
                && (!target.selection.is_collapsed() || target.cells.is_some());
            let writable = !tab.storage.read_only();
            let item = if writable {
                cx.read_from_clipboard()
            } else {
                None
            };
            let can_paste = item.as_ref().is_some_and(|item| item.text().is_some());
            let mut clipboard = PasteClipboard::new(item);
            if writable {
                clipboard.read_native_formats();
            }
            let formats = clipboard.formats(session);
            Some((
                target,
                has_selection,
                writable,
                can_paste,
                clipboard,
                formats,
            ))
        })
        .ok()
        .flatten()
    else {
        return menu;
    };

    menu = menu.accessibility_label("Text actions").min_w(px(176.));
    for (label, symbol, action, enabled) in [
        ("Cut", "scissors", "cut", writable && has_selection),
        ("Copy", "copy", "copy", has_selection),
        ("Paste", "clipboard", "paste", can_paste),
    ] {
        let editor = editor.clone();
        let target = target.clone();
        menu = menu.item(
            PopupMenuItem::new(label)
                .icon(icon(symbol, 15.))
                .disabled(!enabled)
                .on_click(move |_, w, cx| {
                    let _ = editor.update(cx, |editor, cx| {
                        if target.activate(editor, w, cx) {
                            editor.word_clipboard(action, w, cx);
                        }
                    });
                }),
        );
    }
    if !writable || formats.is_empty() {
        return menu;
    }
    let editor = editor.clone();
    let clipboard = Rc::new(clipboard);
    menu.submenu_with_icon(
        Some(icon("clipboard-list", 15.)),
        "Paste Special",
        w,
        cx,
        move |mut menu, _, _| {
            for (format, label) in paste::FORMATS {
                if !formats.contains(&format) {
                    continue;
                }
                let editor = editor.clone();
                let target = target.clone();
                let clipboard = clipboard.clone();
                let symbol = match format {
                    "formatted" => "type",
                    "picture" => "file-image",
                    _ => "file-text",
                };
                menu = menu.item(PopupMenuItem::new(label).icon(icon(symbol, 15.)).on_click(
                    move |_, w, cx| {
                        let _ = editor.update(cx, |editor, cx| {
                            if target.activate(editor, w, cx) {
                                editor.run_word(
                                    "edit.pasteSpecial",
                                    clipboard.parameters(format),
                                    w,
                                    cx,
                                );
                            }
                        });
                    },
                ));
            }
            menu
        },
    )
}
