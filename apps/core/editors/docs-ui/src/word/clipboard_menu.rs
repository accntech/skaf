use super::*;
use gpui::{ClipboardEntry, ClipboardItem, ImageFormat};
use gpui_component::menu::{PopupMenu, PopupMenuItem};
use serde_json::{Value, json};
use skaf_docs::{Selection, base64_encode, paste};

pub(super) struct PasteClipboard {
    params: Value,
    picture: Option<Vec<u8>>,
}

impl PasteClipboard {
    pub(super) fn read(item: Option<ClipboardItem>, special: bool, cx: &App) -> Self {
        let mut clipboard = Self::new(item, special);
        // The test platform has its own clipboard. Never mix in the user's pasteboard.
        if !cx.is_test() {
            clipboard.read_native_formats(special);
        }
        clipboard
    }

    fn new(item: Option<ClipboardItem>, special: bool) -> Self {
        let internal = item.as_ref().and_then(input::word_clipboard_data);
        let mut params = json!({"privateClipboard": internal.is_some()});
        for name in ["text", "html", "rtf"] {
            if let Some(value) = internal
                .as_ref()
                .and_then(|data| data[name].as_str())
                .filter(|value| !special || value.len() <= paste::MAX_PASTE_BYTES)
            {
                params[name] = json!(value);
            }
        }
        if params["text"].is_null()
            && let Some(text) = item.as_ref().and_then(ClipboardItem::text)
            && (!special || text.len() <= paste::MAX_PASTE_BYTES)
        {
            params["text"] = Value::String(text);
        }
        if params["text"].is_null() {
            params["text"] = json!("");
        }
        let picture = item.filter(|_| special).and_then(|item| {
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

    fn can_paste(&self) -> bool {
        ["text", "html", "rtf"].iter().any(|&name| {
            self.params[name]
                .as_str()
                .is_some_and(|value| !value.is_empty())
        })
    }

    pub(super) fn into_paste_parameters(self) -> Option<Value> {
        self.can_paste().then_some(self.params)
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

    #[cfg(target_os = "macos")]
    fn read_native_formats(&mut self, include_picture: bool) {
        self.read_macos_formats(
            &objc2_app_kit::NSPasteboard::generalPasteboard(),
            include_picture,
        );
    }

    #[cfg(target_os = "macos")]
    fn read_macos_formats(&mut self, board: &objc2_app_kit::NSPasteboard, include_picture: bool) {
        use objc2_foundation::NSString;

        for (key, flavor) in [("html", "public.html"), ("rtf", "public.rtf")] {
            if self.params[key].is_null()
                && let Some(data) = board.dataForType(&NSString::from_str(flavor))
                && data.len() <= paste::MAX_PASTE_BYTES
                && let Ok(text) = String::from_utf8(data.to_vec())
            {
                self.params[key] = Value::String(text);
            }
        }
        if include_picture && self.picture.is_none() {
            self.picture = ["public.png", "public.tiff"]
                .into_iter()
                .find_map(|flavor| {
                    let data = board.dataForType(&NSString::from_str(flavor))?;
                    picture_fits(data.len()).then(|| data.to_vec())
                });
        }
    }

    #[cfg(not(target_os = "macos"))]
    fn read_native_formats(&mut self, _include_picture: bool) {}
}

fn picture_fits(bytes: usize) -> bool {
    bytes > 0 && bytes <= paste::MAX_PICTURE_BYTES / 4 * 3
}

pub(super) struct Target {
    id: WordId,
    revision: u64,
    selection: Selection,
    cells: Option<skaf_docs::CellRange>,
    caret: Option<skaf_docs::doc::Pos>,
    clicked: Option<Pos>,
    page: usize,
}

impl Target {
    pub(super) fn id(&self) -> WordId {
        self.id
    }

    pub(super) fn position(&self) -> &Pos {
        self.caret.as_ref().unwrap_or(&self.selection.drag.end)
    }

    pub(super) fn clicked_position(&self) -> &Pos {
        self.clicked.as_ref().unwrap_or_else(|| self.position())
    }

    pub(super) fn keeps_selection(&self) -> bool {
        self.caret.is_none()
    }

    fn is_current<Editor: crate::Host>(&self, editor: &Editor) -> bool {
        editor.active_word() == Some(self.id)
            && !editor.has_dialog()
            && editor.word().is_some_and(|tab| {
                tab.session.rev() == self.revision
                    && tab.session.sel == self.selection
                    && tab.session.cell_range() == self.cells.as_ref()
            })
    }

    pub(super) fn activate<Editor: crate::Host>(
        &self,
        editor: &mut Editor,
        w: &mut Window,
        cx: &mut Context<Editor>,
    ) -> bool {
        self.is_current(editor)
            && self
                .caret
                .as_ref()
                .is_none_or(|pos| self.place_at(pos, editor, w, cx))
    }

    fn place_at<Editor: crate::Host>(
        &self,
        pos: &Pos,
        editor: &mut Editor,
        w: &mut Window,
        cx: &mut Context<Editor>,
    ) -> bool {
        if let Some(tab) = editor.word_mut() {
            tab.session.set_page_hint(self.page);
            tab.selected_list_marker = None;
        }
        editor.run_word("caret.set", json!({"pos": pos}), w, cx);
        editor
            .word()
            .is_some_and(|tab| tab.session.sel.is_collapsed() && tab.session.sel.drag.end == *pos)
    }
}

pub(super) fn build<Editor: crate::Host>(
    mut menu: PopupMenu,
    editor: &WeakEntity<Editor>,
    id: WordId,
    page: usize,
    clicked: Option<Point<Pixels>>,
    w: &mut Window,
    cx: &mut Context<PopupMenu>,
) -> PopupMenu {
    let Some((target, in_table, has_selection, writable, can_paste, clipboard, formats)) = editor
        .update(cx, |state, cx| {
            if state.active_word() != Some(id) || state.has_dialog() {
                return None;
            }
            let tab = state.word_mut()?;
            if tab.crop_active() || tab.picture.drag.is_some() || tab.transforming_table() {
                return None;
            }
            let (caret, clicked, in_table) = if let Some(clicked) = clicked {
                let point =
                    (clicked - tab.bounds.get().origin - tab.viewport.stack.sheet(page).origin)
                        / tab.viewport.stack.scale;
                let (x, y) = (f32::from(point.x), f32::from(point.y));
                let layout = tab.session.layout();
                let story = layout
                    .pages
                    .get(page)
                    .and_then(|sheet| notes::story_at(&tab.session.doc, sheet, x, y))
                    .or_else(|| layout.story_at(page, x, y))
                    .unwrap_or_else(|| tab.session.story());
                let pos = layout.hit(page, x, y, story)?;
                let hit_cell = layout.cell_at(page, x, y);
                let (start, end) = tab.session.sel.ordered_refs();
                let in_selection = pos.story == start.story && start <= &pos && &pos <= end;
                let in_cells = tab.session.cell_range().is_some_and(|cells| {
                    hit_cell.as_ref().is_some_and(|(story, table, row, col)| {
                        *story == cells.story
                            && *table == cells.table
                            && (cells.rows.0..=cells.rows.1).contains(row)
                            && (cells.cols.0..=cells.cols.1).contains(col)
                    })
                });
                let move_caret = !(in_selection || in_cells)
                    || !tab.session.also_selected.is_empty()
                    || tab.selected_list_marker.is_some();
                (
                    move_caret.then(|| pos.clone()),
                    Some(pos),
                    hit_cell.is_some(),
                )
            } else {
                if tab.session.page_hint != page {
                    return None;
                }
                (None, None, tab.session.sel.drag.end.path.cell().is_some())
            };
            let session = &tab.session;
            let target = Rc::new(Target {
                id,
                revision: session.rev(),
                selection: session.sel.clone(),
                cells: session.cell_range().cloned(),
                caret,
                clicked,
                page,
            });
            let has_selection = target.caret.is_none()
                && (!target.selection.is_collapsed() || target.cells.is_some());
            let writable = !tab.storage.read_only();
            let clipboard = if writable {
                PasteClipboard::read(cx.read_from_clipboard(), true, cx)
            } else {
                PasteClipboard::new(None, true)
            };
            let can_paste = clipboard.can_paste();
            let formats = clipboard.formats(session);
            Some((
                target,
                in_table,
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
    if in_table {
        menu = table_menu::build(menu, editor, &target, w, cx).separator();
    }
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
    let clipboard = Rc::new(clipboard);
    if formats.contains(&"text") {
        let editor = editor.clone();
        let target = target.clone();
        let clipboard = clipboard.clone();
        menu = menu.item(
            PopupMenuItem::new("Paste as Plain Text")
                .icon(icon("file-text", 15.))
                .on_click(move |_, w, cx| {
                    let _ = editor.update(cx, |editor, cx| {
                        if target.activate(editor, w, cx) {
                            editor.run_word(
                                "edit.pasteSpecial",
                                clipboard.parameters("text"),
                                w,
                                cx,
                            );
                        }
                    });
                }),
        );
    }
    if writable && !formats.is_empty() {
        let editor = editor.clone();
        let target = target.clone();
        menu = menu.submenu_with_icon(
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
        );
    }
    let Some(view) = editor.upgrade() else {
        return menu;
    };
    let mut can_format_columns = false;
    if let Some(tab) = view.read(cx).word() {
        menu = reference_menu::items(menu, editor, tab, &target);
        menu = review_actions(menu, editor, tab, &target);
        can_format_columns = target.keeps_selection()
            && target.cells.is_none()
            && tab.session.also_selected.is_empty()
            && tab.selected_list_marker.is_none()
            && skaf_docs::selection_sectionable(&tab.session)
            && tab.session.column_segments().is_none()
            && tab.command_enabled("layout.columns");
    }

    if writable {
        text_actions(
            menu,
            editor,
            &target,
            has_selection,
            can_format_columns,
            w,
            cx,
        )
    } else {
        menu
    }
}

fn review_actions<Editor: crate::Host>(
    mut menu: PopupMenu,
    editor: &WeakEntity<Editor>,
    tab: &WordTab,
    target: &Rc<Target>,
) -> PopupMenu {
    if tab.storage.read_only() {
        return menu;
    }
    let at = target.clicked_position();
    if tab.session.view.show_markup && skaf_docs::inline_change_at(&tab.session, at) {
        menu = menu.separator();
        for (label, symbol, command) in [
            ("Accept Change", "check", "review.accept"),
            ("Reject Change", "x", "review.reject"),
        ] {
            let editor = editor.clone();
            let target = target.clone();
            menu = menu.item(PopupMenuItem::new(label).icon(icon(symbol, 15.)).on_click(
                move |_, w, cx| {
                    let _ = editor.update(cx, |editor, cx| {
                        if target.is_current(editor)
                            && target.place_at(target.clicked_position(), editor, w, cx)
                        {
                            editor.run_word(command, json!({}), w, cx);
                        }
                    });
                },
            ));
        }
    }
    if !tab.session.view.proofing {
        return menu;
    }
    let Some(finding) = skaf_docs::proofing::suggestions_at(&tab.session, at, None)
        .filter(|value| value["kind"] == "spelling")
    else {
        return menu;
    };
    let Some(suggestions) = finding["suggestions"]
        .as_array()
        .filter(|items| !items.is_empty())
    else {
        return menu;
    };
    suggestions
        .iter()
        .filter_map(Value::as_str)
        .fold(menu.separator(), |menu, suggestion| {
            let editor = editor.clone();
            let target = target.clone();
            let params = json!({"text": suggestion});
            menu.item(
                PopupMenuItem::new(suggestion.to_owned())
                    .icon(icon("type", 15.))
                    .on_click(move |_, w, cx| {
                        let _ = editor.update(cx, |editor, cx| {
                            if target.is_current(editor)
                                && target.place_at(target.clicked_position(), editor, w, cx)
                            {
                                editor.run_word("review.applySuggestion", params.clone(), w, cx);
                            }
                        });
                    }),
            )
        })
}

fn text_actions<Editor: crate::Host>(
    mut menu: PopupMenu,
    editor: &WeakEntity<Editor>,
    target: &Rc<Target>,
    has_selection: bool,
    can_format_columns: bool,
    w: &mut Window,
    cx: &mut Context<PopupMenu>,
) -> PopupMenu {
    menu = menu.separator();
    for (label, symbol, panel, section) in [
        (
            "Font…",
            "font-size",
            DocsPanel::Format,
            Some("word-format-character"),
        ),
        (
            "Paragraph…",
            "pilcrow",
            DocsPanel::Format,
            Some("word-format-paragraph"),
        ),
        ("Insert Link…", "link-2", DocsPanel::Link, None),
        (
            "Add Comment",
            "message-square",
            DocsPanel::Review,
            Some("word-review-comments"),
        ),
    ] {
        if matches!(panel, DocsPanel::Link | DocsPanel::Review) && !has_selection {
            continue;
        }
        if panel == DocsPanel::Link {
            if can_format_columns {
                menu = column_menu(menu, editor, target, w, cx);
            }
            menu = menu.separator();
        }
        let editor = editor.clone();
        let target = target.clone();
        menu = menu.item(PopupMenuItem::new(label).icon(icon(symbol, 15.)).on_click(
            move |_, w, cx| {
                let _ = editor.update(cx, |editor, cx| {
                    if !target.activate(editor, w, cx) {
                        return;
                    }
                    editor.dispatch(Command::Word(Action::Panel(panel)), w, cx);
                    if let Some(tab) = editor.word_mut() {
                        match (panel, section) {
                            (DocsPanel::Format, Some(section)) => {
                                if let Some(inputs) = tab.fields.paragraph_inputs.as_mut() {
                                    inputs.collapsed.remove(section);
                                    if section == "word-format-paragraph" {
                                        inputs.focus_spacing(w, cx);
                                    }
                                }
                            }
                            (DocsPanel::Review, Some(section)) => {
                                tab.collapsed_groups.remove(section);
                                w.focus(
                                    &tab.review_ui.inspector_comment.read(cx).focus_handle(cx),
                                    cx,
                                );
                            }
                            _ => {}
                        }
                    }
                    cx.notify();
                });
            },
        ));
    }
    menu
}

fn column_menu<Editor: crate::Host>(
    menu: PopupMenu,
    editor: &WeakEntity<Editor>,
    target: &Rc<Target>,
    w: &mut Window,
    cx: &mut Context<PopupMenu>,
) -> PopupMenu {
    let editor = editor.clone();
    let target = target.clone();
    menu.submenu_with_icon(
        Some(icon("columns-3", 15.)),
        "Columns",
        w,
        cx,
        move |mut menu, _, _| {
            for (_, label, mut params) in column_presets() {
                params["apply"] = json!("selection");
                let editor = editor.clone();
                let target = target.clone();
                menu = menu.item(PopupMenuItem::new(label).on_click(move |_, w, cx| {
                    let _ = editor.update(cx, |editor, cx| {
                        if target.activate(editor, w, cx)
                            && editor.word_command_enabled("layout.columns")
                        {
                            editor.run_word("layout.columns", params.clone(), w, cx);
                        }
                    });
                }));
            }
            menu
        },
    )
}

#[cfg(test)]
mod tests {
    use super::{PasteClipboard, WordDocument, WordSession};
    use gpui::{ClipboardItem, Image, ImageFormat};
    use serde_json::json;

    #[cfg(target_os = "macos")]
    #[test]
    fn word_paste_imports_a_formatted_excel_table_from_the_native_clipboard() {
        use objc2_app_kit::NSPasteboard;
        use objc2_foundation::NSString;
        use skaf_docs::doc::Rgb;
        use skaf_docs::doc::props::BorderStyle;

        let board = NSPasteboard::pasteboardWithUniqueName();
        let html = r##"<html xmlns:x="urn:schemas-microsoft-com:office:excel">
            <head><style>
                .xl65 {background:#ffee88;font-weight:bold}
                .xl66 {border-top:solid windowtext .5pt;border-bottom:double windowtext 2.0pt}
            </style></head>
            <body><table><tr><td class="xl65">Item</td><td>Price</td></tr>
            <tr><td>Pen</td><td class="xl66" x:num="2.5">$2.50</td></tr></table></body></html>"##;
        assert!(board.setString_forType(
            &NSString::from_str(html),
            &NSString::from_str("public.html")
        ));

        let text = ClipboardItem::new_string("Item\tPrice\nPen\t$2.50".into());
        for item in [Some(text), None] {
            let mut clipboard = PasteClipboard::new(item, false);
            clipboard.read_macos_formats(&board, false);
            let mut session = WordSession::new(WordDocument::from_text(""));
            let params = clipboard.into_paste_parameters().unwrap();
            assert_eq!(params["privateClipboard"], false);
            session.run("edit.paste", &params).unwrap();

            let grid = session
                .doc
                .body
                .iter()
                .find_map(|block| block.as_table())
                .unwrap();
            assert_eq!(grid.rows.len(), 2);
            assert!(grid.rows.iter().all(|row| row.cells.len() == 2));
            let header = &grid.rows[0].cells[0];
            assert_eq!(header.props.shading, Some(Rgb(255, 238, 136)));
            assert_eq!(
                header.blocks[0].as_para().unwrap().props_of_char(0).bold,
                Some(true)
            );
            assert_eq!(
                grid.rows[1].cells[1].blocks[0].as_para().unwrap().text,
                "$2.50"
            );
            let edges = grid.rows[1].cells[1].props.borders.as_ref().unwrap();
            assert_eq!(edges.outer[0].unwrap().metrics.width, 0.5);
            let bottom = edges.outer[2].unwrap();
            assert_eq!(bottom.style, BorderStyle::Double);
            assert!((bottom.metrics.width * 2.4 - 2.0).abs() < 0.001);
        }
        board.clearContents();
    }

    #[test]
    fn word_paste_special_offers_no_stale_text_for_an_image_or_empty_clipboard() {
        let mut session = WordSession::new(WordDocument::from_text("old copy"));
        session.run("select.all", &json!({})).unwrap();
        session.run("edit.copy", &json!({})).unwrap();
        assert!(PasteClipboard::new(None, true).formats(&session).is_empty());

        let image = Image::from_bytes(ImageFormat::Png, vec![1, 2, 3]);
        let clipboard = PasteClipboard::new(Some(ClipboardItem::new_image(&image)), true);
        assert_eq!(clipboard.formats(&session), ["picture"]);
        assert_eq!(clipboard.parameters("picture")["picture"], "AQID");

        let text = ClipboardItem::new_string("old copy".into());
        let clipboard = PasteClipboard::new(Some(text), true);
        assert_eq!(clipboard.formats(&session), ["text"]);
    }
}
