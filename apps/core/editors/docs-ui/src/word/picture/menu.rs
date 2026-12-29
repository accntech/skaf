use super::*;
use gpui_component::menu::{ContextMenuExt as _, PopupMenu, PopupMenuItem};
use skaf_docs::doc::para::Wrap;

#[derive(Clone)]
enum Action {
    Command(&'static str, Value),
    Copy,
    Crop,
    Replace,
    EditQrCode,
    EditChartData,
    Format { alt_text: bool },
}

type Item = (&'static str, &'static str, &'static str, bool, Action);

struct MenuTarget<Editor: crate::Host> {
    editor: WeakEntity<Editor>,
    id: WordId,
    revision: u64,
    selection: Rc<[Pos]>,
}
impl<Editor: crate::Host> Clone for MenuTarget<Editor> {
    fn clone(&self) -> Self {
        Self {
            editor: self.editor.clone(),
            id: self.id,
            revision: self.revision,
            selection: self.selection.clone(),
        }
    }
}

impl<Editor: crate::Host> MenuTarget<Editor> {
    fn item(&self, item: Item, checked: Option<bool>) -> PopupMenuItem {
        let (selector, label, symbol, enabled, action) = item;
        let Self {
            editor,
            id,
            revision,
            selection,
        } = self.clone();
        let item = PopupMenuItem::element(move |_, _| {
            div().debug_selector(move || selector.into()).child(label)
        })
        .accessibility_label(label)
        .icon(icon(symbol, 15.))
        .disabled(!enabled)
        .on_click(move |_, w, cx| {
            let _ = editor.update(cx, |editor, cx| {
                if editor.active_word() != Some(id)
                    || editor.has_dialog()
                    || editor.word().is_none_or(|tab| {
                        tab.session.rev() != revision
                            || drawing::selection(&tab.session).as_slice() != selection.as_ref()
                    })
                {
                    return;
                }
                match &action {
                    Action::Command(command, params) => {
                        editor.run_word(command, params.clone(), w, cx)
                    }
                    Action::Copy => editor.word_clipboard("copy", w, cx),
                    Action::Crop => editor.begin_crop(w, cx),
                    Action::Replace => editor.pick_word_picture(true, w, cx),
                    Action::EditQrCode => editor.show(Form::WordQrCode { editing: true }, w, cx),
                    Action::EditChartData => editor.open_chart_worksheet(w, cx),
                    Action::Format { alt_text } => {
                        editor.show_word_drawing_format(*alt_text, w, cx)
                    }
                }
            });
        });
        match checked {
            Some(checked) => item.checked(checked),
            None => item,
        }
    }
}

const WRAP_CHOICES: [(Wrap, &str, &str, &str); 5] = [
    (
        Wrap::Inline,
        "In Line with Text",
        "wrap-inline",
        "word-drawing-wrap-inline",
    ),
    (
        Wrap::Square,
        "Square",
        "wrap-square",
        "word-drawing-wrap-square",
    ),
    (
        Wrap::Tight,
        "Tight",
        "wrap-tight",
        "word-drawing-wrap-tight",
    ),
    (
        Wrap::BehindText,
        "Behind Text",
        "wrap-behind",
        "word-drawing-wrap-behind",
    ),
    (
        Wrap::InFrontOfText,
        "In Front of Text",
        "wrap-front",
        "word-drawing-wrap-front",
    ),
];

pub(in crate::word) fn context_menu<Editor: crate::Host>(
    paper: Stateful<Div>,
    id: WordId,
    page: usize,
    cx: &Context<Editor>,
) -> AnyElement {
    let editor = cx.weak_entity();
    let pointer = Rc::new(Cell::new(None));
    paper
        .on_mouse_down(MouseButton::Right, {
            let pointer = pointer.clone();
            move |event, _, _| pointer.set(Some(event.position))
        })
        .context_menu(move |menu, w, cx| {
            let clicked = pointer.take();
            if let Some(clicked) = clicked
                && let Some(target) =
                    crate::word::list_marker::context_target(&editor, id, page, clicked, w, cx)
            {
                return crate::word::list_marker::context_menu(menu, &editor, id, target);
            }
            let Some((revision, selection, actions, wrap, arrange, alt_text, can_delete)) = editor
                .update(cx, |editor, cx| {
                    if editor.active_word() != Some(id) || editor.has_dialog() {
                        return None;
                    }
                    let tab = editor.word_mut()?;
                    if tab.crop_active() || tab.picture.drag.is_some() || tab.transforming_table() {
                        return None;
                    }
                    let layout = tab.session.layout();
                    let hit = if let Some(clicked) = clicked {
                        let point = (clicked
                            - tab.bounds.get().origin
                            - tab.viewport.stack.sheet(page).origin)
                            / tab.viewport.stack.scale;
                        layout.object_at_in(
                            page,
                            f32::from(point.x),
                            f32::from(point.y),
                            3. / tab.viewport.stack.scale,
                            tab.drawing_host(&layout),
                        )?
                    } else {
                        tab.picture_hit(&layout, &tab.session.sel)
                            .filter(|hit| hit.page == page)?
                    };
                    let pos = hit.pos();
                    if !tab.is_drawing(&pos) {
                        return None;
                    }
                    let replace_selection = !drawing::contains(&tab.session, &pos);
                    if replace_selection {
                        editor.end_word_input();
                    }
                    let tab = editor.word_mut()?;
                    if replace_selection {
                        tab.select_drawing(pos, false);
                    }
                    tab.session.close_typing();
                    tab.session.page_hint = page;
                    tab.viewport.view.page = page;
                    tab.viewport.reveal = None;
                    let selection = drawing::selection(&tab.session);
                    let single = selection.len() == 1;
                    let object = skaf_docs::object_selection(&tab.session)
                        .filter(|_| single)
                        .map(|(_, object)| object);
                    let is_picture = matches!(object, Some(InlineObject::Image { .. }));
                    let is_chart = single && tab.selected_word_chart().is_some();
                    let shape = if let Some(InlineObject::Shape { story, .. }) = object {
                        Some(story.is_some())
                    } else {
                        None
                    };
                    let wrap = object
                        .filter(|_| is_picture || shape.is_some())
                        .and_then(InlineObject::frame)
                        .map(|(_, _, float)| (float.wrap, tab.command_enabled("arrange.wrap")));
                    let alt_text = (is_picture || is_chart || shape.is_some())
                        .then(|| tab.command_enabled("object.altText"));
                    let can_group = tab.command_enabled("arrange.group")
                        && selection.iter().all(|pos| {
                            pos.story == hit.story
                                && pos.path.depth() == 0
                                && tab
                                    .session
                                    .doc
                                    .para_at(pos)
                                    .and_then(|p| p.object_at(pos.off))
                                    .is_some_and(|o| {
                                        o.is_floating()
                                            && !o.is_canvas()
                                            && !matches!(o, InlineObject::Graphic { .. })
                                    })
                                && layout
                                    .object(pos, page)
                                    .is_some_and(|drawing| drawing.page == page)
                        });
                    let locked = selection
                        .iter()
                        .filter(|pos| drawing::is_locked(&tab.session, pos))
                        .count();
                    let can_lock = tab.command_enabled(drawing::LOCK_POSITION);
                    let lock = (
                        "word-drawing-lock",
                        "Lock Position",
                        "lock",
                        can_lock && locked < selection.len(),
                        Action::Command(drawing::LOCK_POSITION, json!({"locked":true})),
                    );
                    let unlock = (
                        "word-drawing-unlock",
                        "Unlock Position",
                        "lock-open",
                        can_lock && locked > 0,
                        Action::Command(drawing::LOCK_POSITION, json!({"locked":false})),
                    );
                    let mut actions: Vec<Item> = Vec::new();
                    if let Some(has_text) = shape {
                        let (label, command) = if has_text {
                            ("Edit Text", "select.shapeText")
                        } else {
                            ("Add Text", "shape.editText")
                        };
                        actions.push((
                            "word-drawing-edit-text",
                            label,
                            "text-cursor-input",
                            tab.command_enabled(command),
                            Action::Command(command, json!({})),
                        ));
                        actions.push((
                            "word-drawing-format-shape",
                            "Format Shape…",
                            "settings-2",
                            true,
                            Action::Format { alt_text: false },
                        ));
                    } else if is_chart {
                        actions.push((
                            "word-drawing-edit-data",
                            "Edit Data…",
                            "table",
                            tab.command_enabled("chart.editData"),
                            Action::EditChartData,
                        ));
                        actions.push((
                            "word-drawing-format-chart",
                            "Format Chart…",
                            "chart-column",
                            true,
                            Action::Format { alt_text: false },
                        ));
                    }
                    if single {
                        actions.push(("word-drawing-copy", "Copy", "copy", true, Action::Copy));
                    }
                    if skaf_docs::selected_qr_text(&tab.session).is_some() {
                        actions.push((
                            "word-drawing-edit-qr-code",
                            "Edit QR code…",
                            "qr-code",
                            tab.command_enabled("qrCode.edit"),
                            Action::EditQrCode,
                        ));
                    }
                    if is_picture {
                        actions.push((
                            "word-drawing-crop",
                            "Crop",
                            "crop",
                            tab.command_enabled("picture.crop"),
                            Action::Crop,
                        ));
                        actions.push((
                            "word-drawing-replace",
                            "Replace Picture…",
                            "replace",
                            tab.command_enabled("picture.change"),
                            Action::Replace,
                        ));
                    }
                    if !single {
                        actions.push((
                            "word-drawing-group",
                            "Group",
                            "group",
                            can_group,
                            Action::Command("arrange.group", json!({})),
                        ));
                        actions.push(lock.clone());
                        actions.push(unlock.clone());
                    }
                    if single && tab.command_enabled("arrange.ungroup") {
                        actions.push((
                            "word-drawing-ungroup",
                            "Ungroup",
                            "group",
                            true,
                            Action::Command("arrange.ungroup", json!({})),
                        ));
                    }
                    let arrange = if single {
                        let ordering = tab.command_enabled("picture.order");
                        vec![
                            (
                                "word-drawing-forward",
                                "Bring Forward",
                                "arrow-up",
                                ordering,
                                Action::Command("picture.order", json!({"direction":"forward"})),
                            ),
                            (
                                "word-drawing-backward",
                                "Send Backward",
                                "arrow-down",
                                ordering,
                                Action::Command("picture.order", json!({"direction":"backward"})),
                            ),
                            if locked > 0 { unlock } else { lock },
                        ]
                    } else {
                        Vec::new()
                    };
                    let can_delete = tab.command_enabled(drawing::DELETE_SELECTION);
                    let revision = tab.session.rev();
                    if replace_selection {
                        w.notify_text_selection_changed(editor.focus());
                    }
                    cx.notify();
                    Some((
                        revision, selection, actions, wrap, arrange, alt_text, can_delete,
                    ))
                })
                .ok()
                .flatten()
            else {
                return crate::word::clipboard_menu::build(menu, &editor, id, page, clicked, w, cx);
            };
            let target = MenuTarget {
                editor: editor.clone(),
                id,
                revision,
                selection: selection.into(),
            };
            let mut menu = menu.accessibility_label("Drawing actions").min_w(px(176.));
            for item in actions {
                menu = menu.item(target.item(item, None));
            }
            if wrap.is_some() || !arrange.is_empty() || alt_text.is_some() {
                menu = menu.separator();
            }
            if let Some((current, enabled)) = wrap {
                let target = target.clone();
                menu = menu.submenu_with_icon(
                    Some(icon("wrap-square", 15.)),
                    "Wrap Text",
                    w,
                    cx,
                    move |mut submenu: PopupMenu, _, _| {
                        for (mode, label, symbol, selector) in WRAP_CHOICES {
                            let item = (
                                selector,
                                label,
                                symbol,
                                enabled,
                                Action::Command("arrange.wrap", json!({"wrap":mode})),
                            );
                            submenu = submenu.item(target.item(item, Some(current == mode)));
                        }
                        submenu
                    },
                );
            }
            if !arrange.is_empty() {
                let target = target.clone();
                menu = menu.submenu_with_icon(
                    Some(icon("group", 15.)),
                    "Arrange",
                    w,
                    cx,
                    move |mut submenu, _, _| {
                        for item in &arrange {
                            submenu = submenu.item(target.item(item.clone(), None));
                        }
                        submenu
                    },
                );
            }
            if let Some(enabled) = alt_text {
                menu = menu.item(target.item(
                    (
                        "word-drawing-alt-text",
                        "Alt Text…",
                        "accessibility",
                        enabled,
                        Action::Format { alt_text: true },
                    ),
                    None,
                ));
            }
            menu.separator().item(target.item(
                (
                    "word-drawing-delete",
                    "Delete",
                    "trash",
                    can_delete,
                    Action::Command(drawing::DELETE_SELECTION, json!({})),
                ),
                None,
            ))
        })
        .occlude(true)
        .into_any_element()
}
