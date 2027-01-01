use super::*;

impl Editor {
    pub(super) fn combine_items(
        &self,
        ws: &Workspace,
        width: f32,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        let list = ws.mode == ViewMode::List;
        let columns = if list {
            1
        } else {
            ((width - 2. * INSET + GAP) / (CARD_WIDTH + GAP))
                .floor()
                .max(1.) as usize
        };
        let rows = ws.items.len().div_ceil(columns);
        let items = uniform_list(
            "combine-items",
            rows,
            cx.processor(
                move |editor, range: Range<usize>, w: &mut Window, cx: &mut Context<Editor>| {
                    let Some(ws) = editor.combine.as_ref() else {
                        return Vec::new();
                    };
                    let row_height = if list { LIST_HEIGHT } else { CARD_HEIGHT };
                    let first = range.start * columns;
                    let end = (range.end * columns).min(ws.items.len());
                    if first >= end {
                        return Vec::new();
                    }
                    let reorder = ws
                        .reorder()
                        .filter(|reorder| reorder.columns == columns)
                        .and_then(|reorder| reorder.motion.progress(w, cx).map(|t| (reorder, t)));
                    let previews = ws.items[first..end]
                        .iter()
                        .filter_map(Item::preview)
                        .collect();
                    let owner = cx.weak_entity();
                    let id = ws.id;
                    w.defer(cx, move |w, cx| {
                        let _ = owner.update(cx, |editor, cx| {
                            if editor.combine_workspace(id).is_some() {
                                editor.queue_combine_previews(previews, w, cx);
                            }
                        });
                    });
                    range
                        .map(|r| {
                            let start = r * columns;
                            let last = (start + columns).min(ws.items.len());
                            row()
                                .h(px(row_height))
                                .px(px(INSET))
                                .pt(px(8.))
                                .pb(px(8.))
                                .gap(px(GAP))
                                .items_stretch()
                                .children((start..last).filter_map(|i| {
                                    let settle =
                                        reorder.and_then(|(reorder, t)| reorder.tile(i, list, t));
                                    editor.combine_item(ws, i, columns, settle, cx)
                                }))
                        })
                        .collect::<Vec<_>>()
                },
            ),
        )
        .track_scroll(&ws.scroll)
        .flex_1()
        .min_h_0()
        .w_full()
        .py(px(12.));
        ::ui::smooth_scroll_with(items, &ws.scroll.0.borrow().base_handle)
    }

    fn combine_item(
        &self,
        ws: &Workspace,
        index: usize,
        columns: usize,
        settle: Option<(Point<Pixels>, f32)>,
        cx: &Context<Self>,
    ) -> Option<Stateful<Div>> {
        let c = self.colors();
        let item = ws.items.get(index)?;
        let source = ws.sources.get(&item.source)?;
        let list = ws.mode == ViewMode::List;
        let locked = ws.merging() || ws.overlay().is_some();
        let selected = ws.selected == Some(index);
        let focus_id = item.key();
        let moving = cx.has_active_drag() && ws.drag_source() == Some(index);
        let workspace = ws.id;
        let label = item_label(item, source);
        let description: SharedString = match &source.status {
            SourceStatus::Failed(error) => format!("{} — {}", source.name, error.message).into(),
            _ => label.clone().into(),
        };
        let art = item
            .preview()
            .and_then(|key| ws.images.get(&key))
            .and_then(Clone::clone);
        let preview_key = item.preview().map(|key| PreviewKey {
            size: PreviewSize::Detail,
            ..key
        });
        let display_name = source.name.clone();
        let pickup_image = art.clone();
        let preview_bounds = Rc::new(Cell::<Option<Bounds<Pixels>>>::default());
        let measured_bounds = preview_bounds.clone();
        let select = ::ui::control(format!("select-{focus_id}"), label.clone(), c)
            .on_click(cx.listener(move |editor, event: &ClickEvent, w, cx| {
                let Some(ws) = editor
                    .combine_workspace(workspace)
                    .filter(|ws| !ws.merging() && ws.overlay().is_none())
                else {
                    return;
                };
                ws.selected = Some(index);
                if event.click_count() > 1 && ws.can_toggle(index) {
                    ws.toggle_pages(index);
                } else if event.click_count() > 1
                    && let Some(key) = preview_key
                {
                    editor.show_combine_overlay(Overlay::Preview(key), w, cx);
                }
                cx.notify();
            }))
            .on_key_down(cx.listener(move |editor, event: &KeyDownEvent, w, cx| {
                let Some(ws) = editor
                    .combine_workspace(workspace)
                    .filter(|ws| !ws.merging() && ws.overlay().is_none())
                else {
                    return;
                };
                match event.keystroke.key.as_str() {
                    "space" => ws.selected = Some(index),
                    "enter" if ws.can_toggle(index) => ws.toggle_pages(index),
                    "enter" if let Some(key) = preview_key => {
                        editor.show_combine_overlay(Overlay::Preview(key), w, cx)
                    }
                    _ => return,
                }
                w.prevent_default();
                cx.stop_propagation();
                cx.notify();
            }));
        let card = tile::Tile {
            focus_id,
            display_name,
            description,
            status: &source.status,
            pages: &item.pages,
            list,
            selected,
            moving,
            settle,
            drop_after: ws
                .drop_target()
                .filter(|drop| drop.item == index && cx.has_active_drag())
                .map(|drop| drop.after),
            art,
            measured_bounds,
        }
        .render(
            c,
            select,
            (!locked).then(|| self.combine_item_actions(ws, index, item, preview_key, label, cx)),
        );
        if locked {
            return Some(card);
        }
        Some(self.attach_combine_drag(
            card,
            CombineItemDrag {
                workspace,
                index,
                columns,
                preview_bounds,
                pickup_image,
            },
            cx,
        ))
    }

    fn combine_item_actions(
        &self,
        ws: &Workspace,
        index: usize,
        item: &Item,
        preview_key: Option<PreviewKey>,
        preview_title: String,
        cx: &Context<Self>,
    ) -> Div {
        let workspace = ws.id;
        let expanding = matches!(item.pages, Pages::File(_));
        let list = ws.mode == ViewMode::List;
        let c = self.colors();
        tile::actions(list, c)
            .when(ws.can_toggle(index), |actions| {
                actions.child(item_action(
                    index,
                    "expand",
                    if expanding {
                        "Expand pages"
                    } else {
                        "Collapse pages"
                    },
                    if expanding {
                        "maximize-2"
                    } else {
                        "minimize-2"
                    },
                    cx,
                    move |editor, _, _| {
                        if let Some(ws) = editor.combine_workspace(workspace) {
                            ws.toggle_pages(index);
                        }
                    },
                ))
            })
            .when_some(preview_key, |actions, key| {
                actions.child(item_action(
                    index,
                    "preview",
                    format!("Preview {preview_title}"),
                    "zoom-in",
                    cx,
                    move |editor, w, cx| {
                        editor.show_combine_overlay(Overlay::Preview(key), w, cx);
                    },
                ))
            })
            .when(list, |actions| {
                actions
                    .child(
                        item_action(
                            index,
                            "move-up",
                            "Move up",
                            "arrow-up",
                            cx,
                            move |editor, _, _| {
                                if let Some(ws) = editor.combine_workspace(workspace) {
                                    ws.move_item(index, index.saturating_sub(1));
                                }
                            },
                        )
                        .enabled(index > 0),
                    )
                    .child(
                        item_action(
                            index,
                            "move-down",
                            "Move down",
                            "arrow-down",
                            cx,
                            move |editor, _, _| {
                                if let Some(ws) = editor.combine_workspace(workspace) {
                                    ws.move_item(index, index + 2);
                                }
                            },
                        )
                        .enabled(index + 1 < ws.items.len()),
                    )
            })
            .child(item_action(
                index,
                "remove",
                "Remove",
                "trash",
                cx,
                move |editor, _, cx| {
                    if let Some(ws) = editor.combine_workspace(workspace) {
                        ws.remove(index, cx);
                    }
                },
            ))
    }

    fn attach_combine_drag(
        &self,
        card: Stateful<Div>,
        drag: CombineItemDrag,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let CombineItemDrag {
            workspace,
            index,
            columns,
            preview_bounds,
            pickup_image,
        } = drag;
        let c = self.colors();
        let list = self
            .combine
            .as_ref()
            .is_some_and(|ws| ws.mode == ViewMode::List);
        let editor = cx.weak_entity();
        card.on_drag(DragItem { workspace, index }, move |drag, grab, w, cx| {
            let _ = editor.update(cx, |editor, cx| {
                if let Some(ws) = editor.combine_workspace(drag.workspace) {
                    ws.drag = CombineDrag::Dragging {
                        source: drag.index,
                        target: None,
                    };
                    cx.notify();
                }
            });
            let pointer = w.mouse_position();
            let frame = preview_bounds.get().unwrap_or_else(|| {
                Bounds::new(pointer - point(px(15.), px(20.)), size(px(30.), px(40.)))
            });
            let image_size = pickup_image.as_ref().map_or_else(
                || size(DevicePixels::from(3u32), DevicePixels::from(4u32)),
                |image| image.size(0),
            );
            let paper = ObjectFit::Contain.get_bounds(frame, image_size);
            let center = paper.center() - (pointer - grab);
            cx.new(|_| PageDragPreview::new(paper.size, center, grab, pickup_image.clone(), 1, c))
        })
        .on_drag_move(
            cx.listener(move |editor, drag: &DragMoveEvent<DragItem>, _, cx| {
                let from = *drag.drag(cx);
                if from.workspace != workspace {
                    return;
                }
                let Some(ws) = editor
                    .combine_workspace(workspace)
                    .filter(|ws| ws.drag_source() == Some(from.index))
                else {
                    return;
                };
                let point = drag.event.position;
                if drag.bounds.contains(&point) {
                    let center = drag.bounds.center();
                    let after = if list {
                        point.y > center.y
                    } else {
                        point.x > center.x
                    };
                    let next = (from.index != index).then_some(DropPosition { item: index, after });
                    if ws.drop_target() != next {
                        ws.set_drop_target(next);
                        cx.notify();
                    }
                } else if ws.drop_target().is_some_and(|target| target.item == index) {
                    ws.set_drop_target(None);
                    cx.notify();
                }
            }),
        )
        .on_drop(cx.listener(move |editor, drag: &DragItem, _, cx| {
            if drag.workspace != workspace {
                return;
            }
            if let Some(ws) = editor
                .combine_workspace(workspace)
                .filter(|ws| ws.drag_source() == Some(drag.index))
            {
                let after = ws
                    .drop_target()
                    .is_some_and(|target| target.item == index && target.after);
                if let Some(to) = ws.move_item(drag.index, index + usize::from(after))
                    && !cx.reduce_motion()
                {
                    ws.drag = CombineDrag::Settling(CombineReorder {
                        from: drag.index,
                        to,
                        columns,
                        motion: ReorderMotion::new(cx),
                    });
                }
                cx.notify();
            }
            cx.stop_propagation();
        }))
    }
}

pub(super) fn item_action(
    index: usize,
    id: &'static str,
    label: impl Into<SharedString>,
    glyph: &'static str,
    cx: &Context<Editor>,
    callback: impl Fn(&mut Editor, &mut Window, &mut Context<Editor>) + 'static,
) -> ::ui::Button {
    let label = label.into();
    let tip = label.clone();
    ::ui::action_button(
        (id, index),
        label,
        cx.listener(move |editor, _, w, cx| {
            cx.stop_propagation();
            callback(editor, w, cx);
            cx.notify();
        }),
    )
    .size(px(24.))
    .child(icon(glyph, 14.))
    .tip(tip)
}
