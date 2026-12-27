use super::*;
use gpui_component::menu::{ContextMenuExt as _, PopupMenuItem};

#[derive(Clone)]
enum Action {
    Command(&'static str, Value),
    Copy,
    Crop,
    Replace,
}

pub(in crate::word) fn context_menu(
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
            let Some((revision, selection, actions)) = editor
                .update(cx, |editor, cx| {
                    if editor.words.active != Some(id) || editor.dialog.is_some() {
                        return None;
                    }
                    let tab = editor.word_mut()?;
                    if tab.crop_active() || tab.picture.drag.is_some() || tab.transforming_table() {
                        return None;
                    }
                    let layout = tab.session.layout();
                    let hit = if let Some(clicked) = clicked {
                        let point =
                            (clicked - tab.bounds.get().origin - tab.stack.sheet(page).origin)
                                / tab.stack.scale;
                        layout.object_at_in(
                            page,
                            f32::from(point.x),
                            f32::from(point.y),
                            3. / tab.stack.scale,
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
                    tab.view.page = page;
                    tab.reveal = None;
                    let selection = drawing::selection(&tab.session);
                    let single = selection.len() == 1;
                    let is_picture = single
                        && matches!(
                            skaf_docs::object_selection(&tab.session),
                            Some((_, InlineObject::Image { .. }))
                        );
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
                    let writable = !tab.storage.read_only();
                    let mut actions = vec![
                        Some((
                            "word-drawing-group",
                            "Group",
                            "group",
                            can_group,
                            Action::Command("arrange.group", json!({})),
                        )),
                        Some((
                            "word-drawing-ungroup",
                            "Ungroup",
                            "group",
                            single && tab.command_enabled("arrange.ungroup"),
                            Action::Command("arrange.ungroup", json!({})),
                        )),
                        None,
                        Some((
                            "word-drawing-lock",
                            "Lock Position",
                            "lock",
                            writable && locked < selection.len(),
                            Action::Command(drawing::LOCK_POSITION, json!({"locked":true})),
                        )),
                        Some((
                            "word-drawing-unlock",
                            "Unlock Position",
                            "lock-open",
                            writable && locked > 0,
                            Action::Command(drawing::LOCK_POSITION, json!({"locked":false})),
                        )),
                    ];
                    if single {
                        actions.push(None);
                        actions.push(Some((
                            "word-drawing-copy",
                            "Copy",
                            "copy",
                            true,
                            Action::Copy,
                        )));
                        if is_picture {
                            actions.push(Some((
                                "word-drawing-crop",
                                "Crop",
                                "crop",
                                tab.command_enabled("picture.crop"),
                                Action::Crop,
                            )));
                            actions.push(Some((
                                "word-drawing-replace",
                                "Replace Picture…",
                                "replace",
                                tab.command_enabled("picture.change"),
                                Action::Replace,
                            )));
                        }
                    }
                    actions.push(None);
                    actions.push(Some((
                        "word-drawing-delete",
                        "Delete",
                        "trash",
                        tab.command_enabled(drawing::DELETE_SELECTION),
                        Action::Command(drawing::DELETE_SELECTION, json!({})),
                    )));
                    let revision = tab.session.rev();
                    if replace_selection {
                        w.notify_text_selection_changed(&editor.focus);
                    }
                    cx.notify();
                    Some((revision, selection, actions))
                })
                .ok()
                .flatten()
            else {
                return crate::word::clipboard_menu::build(menu, &editor, id, page, clicked, w, cx);
            };
            let mut menu = menu.accessibility_label("Drawing actions").min_w(px(176.));
            for action in actions {
                let Some((selector, label, symbol, enabled, action)) = action else {
                    menu = menu.separator();
                    continue;
                };
                let editor = editor.clone();
                let selection = selection.clone();
                menu = menu.item(
                    PopupMenuItem::element(move |_, _| {
                        div().debug_selector(move || selector.into()).child(label)
                    })
                    .accessibility_label(label)
                    .icon(icon(symbol, 15.))
                    .disabled(!enabled)
                    .on_click(move |_, w, cx| {
                        _ = editor.update(cx, |editor, cx| {
                            if editor.words.active != Some(id)
                                || editor.word().is_none_or(|tab| {
                                    tab.session.rev() != revision
                                        || drawing::selection(&tab.session) != selection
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
                            }
                        });
                    }),
                );
            }
            menu
        })
        .occlude(true)
        .into_any_element()
}
