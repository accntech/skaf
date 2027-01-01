use super::*;
use crate::content::{InventoryState, PicturePreview};

#[cfg(debug_assertions)]
#[gpui::test]
fn continuous_scroll_keeps_edit_tools_in_place(cx: &mut TestAppContext) {
    cx.update(|cx| {
        gpui_component::init(cx);
        cx.set_reduce_motion(true);
    });
    let mut editor = None;
    let window = cx.open_window(size(px(1100.), px(780.)), |w, cx| {
        let view = cx.new(|cx| Editor::with_test_document(w, cx));
        editor = Some(view.clone());
        Root::new(view, w, cx)
    });
    let editor = editor.unwrap();
    let mut view = VisualTestContext::from_window(window.into(), cx);
    for tool in [Tool::EditText, Tool::EditImage, Tool::Move] {
        view.update(|w, cx| {
            editor.update(cx, |e, cx| e.dispatch(Command::Mode(tool), w, cx));
            w.draw(cx).clear(cx);
        });
        view.run_until_parked();
        let page = view.update(|w, cx| {
            w.draw(cx).clear(cx);
            let e = editor.read(cx);
            assert!(e.inventory().is_some());
            e.page()
        });
        let before = view.debug_bounds("edit-page-content").unwrap();
        view.update(|w, cx| {
            let scroll = &editor.read(cx).canvas_scroll;
            let y = if page == 0 {
                -scroll.max_offset().y
            } else {
                px(0.)
            };
            scroll.set_offset(point(px(0.), y));
            editor.update(cx, |_, cx| cx.notify());
            w.draw(cx).clear(cx);
            let e = editor.read(cx);
            assert_ne!(e.page(), page);
            assert!(e.inventory().is_none());
        });
        assert_eq!(view.debug_bounds("edit-page-content").unwrap(), before);
        view.run_until_parked();
        view.update(|w, cx| {
            w.draw(cx).clear(cx);
            assert!(editor.read(cx).inventory().is_some());
        });
        assert_eq!(view.debug_bounds("edit-page-content").unwrap(), before);
    }
}

#[gpui::test]
fn obsolete_inventory_cannot_publish_or_draw_after_switching_tools(cx: &mut TestAppContext) {
    let (editor, mut view) = picture_view(cx, false);
    let depth = view.update(|_, cx| {
        editor.update(cx, |e, cx| {
            let depth = e.doc().unwrap().undo_depth();
            assert!(!e.content_overlay(0, cx).is_empty());
            e.content.inventory = InventoryState::Empty;
            e.prepare_content_targets(cx);
            assert!(matches!(
                e.content.inventory,
                InventoryState::Scanning { .. }
            ));
            // Change tools in the same update, before the background result can land.
            e.tool = Tool::Pan;
            depth
        })
    });
    view.run_until_parked();
    view.update(|_, cx| {
        editor.update(cx, |e, cx| {
            assert!(matches!(e.content.inventory, InventoryState::Empty));
            assert!(e.content_overlay(0, cx).is_empty());
            assert_eq!(e.doc().unwrap().undo_depth(), depth);
            e.tool = Tool::EditImage;
            e.prepare_content_targets(cx);
        })
    });
    view.run_until_parked();
    view.update(|_, cx| {
        editor.update(cx, |e, cx| {
            assert!(e.inventory().is_some());
            assert!(!e.content_overlay(0, cx).is_empty());
            assert!(e.content_overlay(1, cx).is_empty());
            assert_eq!(e.doc().unwrap().undo_depth(), depth);
        })
    });
}

fn selected_image(cx: &mut TestAppContext) -> (Entity<Editor>, VisualTestContext) {
    let (editor, mut view) = picture_view(cx, false);
    let position = screen_at(&mut view, &editor, [110., 380.]);
    view.simulate_click(position, Default::default());
    view.update(|_, cx| editor.update(cx, |e, _| e.content.effects.clear()));
    (editor, view)
}

#[gpui::test]
fn reselecting_the_tool_cancels_the_waiting_panel_silently(cx: &mut TestAppContext) {
    let (editor, mut view) = selected_image(cx);
    let (id, depth) = view.update(|w, cx| {
        editor.update(cx, |e, cx| {
            let before = (e.id().unwrap(), e.doc().unwrap().undo_depth());
            let toast = e.notices.toast().cloned();
            assert!(e.nudge_image([15., 0.], w, cx));
            e.dispatch(Command::TogglePanel(Panel::Comments), w, cx);
            assert!(e.content.continuation.command().is_some());
            e.dispatch(Command::Mode(e.tool), w, cx);
            assert!(e.content.continuation.command().is_none());
            assert_eq!(e.notices.toast(), toast.as_ref());
            before
        })
    });
    view.run_until_parked();
    view.update(|_, cx| {
        let e = editor.read(cx);
        assert_eq!(e.pdf_active(), Some(id));
        assert_eq!(e.page(), 0);
        assert_eq!(e.doc().unwrap().undo_depth(), depth + 1);
        assert!(e.content.effects.is_empty() && e.content.continuation.command().is_none());
        assert_eq!(e.panel, Some(Panel::Edit));
        assert!(e.notices.toast().is_none());
    });
}

#[gpui::test]
fn rejected_picture_preview_drops_the_waiting_panel(cx: &mut TestAppContext) {
    let (editor, mut view) = selected_image(cx);
    let (id, depth) = view.update(|w, cx| {
        editor.update(cx, |e, cx| {
            let before = (e.id().unwrap(), e.doc().unwrap().undo_depth());
            let Some(Draft::Image(draft)) = &mut e.content.draft else {
                panic!("no image")
            };
            draft.source = ImageSource::New {
                name: "broken.png".into(),
                bytes: Arc::new(b"invalid PNG".to_vec()),
                shape: [40., 30.],
            };
            e.refresh_draft(w, cx);
            e.dispatch(Command::TogglePanel(Panel::Comments), w, cx);
            assert!(matches!(&e.content.draft, Some(Draft::Image(d)) if d.preview.checking()));
            assert!(e.content.continuation.command().is_some());
            before
        })
    });
    view.run_until_parked();
    view.update(|_, cx| {
        let e = editor.read(cx);
        let Some(Draft::Image(draft)) = &e.content.draft else {
            panic!("error draft missing")
        };
        assert!(matches!(draft.preview, PicturePreview::Failed { .. }));
        assert!(draft.preview.error().is_some_and(|msg| !msg.is_empty()));
        assert_eq!(e.pdf_active(), Some(id));
        assert_eq!(e.page(), 0);
        let doc = e.doc().unwrap();
        assert_eq!(doc.undo_depth(), depth);
        assert_eq!(doc.page_images(0).len(), 1);
        check_rect(doc.page_images(0)[0].rect, [60., 340., 160., 420.]);
        assert!(e.content.effects.is_empty() && e.content.continuation.command().is_none());
        assert_eq!(e.panel, Some(Panel::Edit));
    });
}

#[gpui::test]
fn deferred_comment_lock_follows_only_the_captured_picture_revision(cx: &mut TestAppContext) {
    use skaf_pdf_engine::{AddedText, NewAnnotation, Shape, Style};
    let (editor, mut view) = picture_view(cx, false);
    let (id, stale) = view.update(|_, cx| {
        editor.update(cx, |e, cx| {
            let shape = Shape::Note {
                at: [300., 450.],
                icon: Default::default(),
            };
            e.edit(
                Edit::AddAnnotation(NewAnnotation {
                    page: 0,
                    style: Style::default_for(&shape),
                    shape,
                    author: String::new(),
                    contents: "Keep".into(),
                }),
                cx,
            )
            .unwrap();
            let stale = e.note_target(0).unwrap();
            // Advance the revision without modifying the annotation.
            e.edit(
                Edit::AddText {
                    page: 0,
                    text: AddedText {
                        rect: [15., 500., 200., 550.],
                        text: "Other edit".into(),
                        ..Default::default()
                    },
                },
                cx,
            )
            .unwrap();
            (e.id().unwrap(), stale)
        })
    });
    for valid in [false, true] {
        view.update(|w, cx| {
            editor.update(cx, |e, cx| {
                e.dispatch(Command::Mode(Tool::EditImage), w, cx);
                e.prepare_content_targets(cx);
            });
        });
        view.run_until_parked();
        let at = screen_at(&mut view, &editor, [110., 380.]);
        view.simulate_click(at, Default::default());
        let depth = view.update(|w, cx| {
            editor.update(cx, |e, cx| {
                let target = if valid {
                    e.note_target(0).unwrap()
                } else {
                    stale
                };
                let depth = e.doc().unwrap().undo_depth();
                e.content.effects.clear();
                assert!(e.nudge_image([15., 0.], w, cx));
                e.dispatch(Command::SetCommentLock(target), w, cx);
                assert!(matches!(
                    e.content.continuation.command().map(|p| &p.command),
                    Some(Command::SetCommentLock(_))
                ));
                assert!(e.content.effects.is_empty() && e.dialog.is_none());
                depth
            })
        });
        view.run_until_parked();
        view.update(|w,cx| {
            editor.update(cx,|e,cx| {
                let doc=e.doc().unwrap();
                assert_eq!((doc.id,e.page()),(id,0));
                assert_eq!(doc.undo_depth(),depth + 1 + usize::from(valid));
                assert_eq!(doc.info.annotations[0].locked,valid);
                let x = if valid {90.} else {75.};
                check_rect(doc.page_images(0)[0].rect,[x,340.,x+100.,420.]);
                assert!(e.content.continuation.command().is_none());
                assert!(matches!(e.content.effects.as_slice(),[(Command::SetCommentLock(_),active,0,at)] if *active == id && *at == depth+1));
                if valid {
                    assert!(e.dialog.is_none());
                } else {
                    assert!(matches!(e.dialog.as_ref().map(|d| &d.form), Some(crate::Form::Error(msg)) if msg.contains("document changed")));
                    e.dispatch(Command::Dismiss,w,cx);
                }
            });
        });
    }
}

#[gpui::test]
fn only_the_last_waiting_panel_opens(cx: &mut TestAppContext) {
    let (editor, mut view) = selected_image(cx);
    let (id, depth) = view.update(|w, cx| {
        editor.update(cx, |e, cx| {
            let before = (e.id().unwrap(), e.doc().unwrap().undo_depth());
            assert!(e.nudge_image([15., 0.], w, cx));
            for panel in [Panel::Properties, Panel::Comments] {
                e.dispatch(Command::TogglePanel(panel), w, cx);
                let pending = e.content.continuation.command().unwrap();
                assert!(matches!(pending.command, Command::TogglePanel(p) if p == panel));
                assert_eq!(
                    pending.document,
                    (before.0, e.doc().unwrap().edit_generation())
                );
                assert_eq!(pending.page, 0);
                assert!(e.content.effects.is_empty());
                assert_eq!(e.panel, Some(Panel::Edit));
            }
            before
        })
    });
    view.run_until_parked();
    view.update(|_, cx| {
        let e = editor.read(cx);
        assert!(matches!(e.content.effects.as_slice(),
            [(Command::TogglePanel(Panel::Comments), target, 0, at)] if *target == id && *at == depth + 1));
        assert_eq!(e.panel, Some(Panel::Comments));
        assert_eq!(e.pdf_active(), Some(id));
        assert_eq!(e.page(), 0);
        assert_eq!(e.doc().unwrap().undo_depth(), depth + 1);
        assert!(e.content.continuation.command().is_none());
    });
}

#[gpui::test]
fn inspector_opens_after_pending_picture_adjustment(cx: &mut TestAppContext) {
    let (editor, mut view) = selected_image(cx);
    let (id, depth) = view.update(|_, cx| {
        let doc = editor.read(cx).doc().unwrap();
        (doc.id, doc.undo_depth())
    });
    view.update(|w, cx| {
        editor.update(cx, |e, cx| {
            assert!(e.nudge_image([15., 0.], w, cx));
            e.dispatch(Command::TogglePanel(crate::Panel::Comments), w, cx);
            assert_eq!(e.panel, Some(crate::Panel::Edit));
            assert!(e.content.continuation.command().is_some() && e.content.effects.is_empty());
            assert_eq!(e.doc().unwrap().undo_depth(), depth);
        });
    });
    view.run_until_parked();
    view.update(|_, cx| {
        let e = editor.read(cx);
        check_rect(
            e.doc().unwrap().page_images(0)[0].rect,
            [75., 340., 175., 420.],
        );
        assert_eq!(e.panel, Some(crate::Panel::Comments));
        assert!(!e.content.is_editing());
        assert_eq!(e.pdf_active(), Some(id));
        assert_eq!(e.page(), 0);
        assert_eq!(e.doc().unwrap().undo_depth(), depth + 1);
        assert!(e.content.continuation.command().is_none());
        assert!(matches!(e.content.effects.as_slice(),
            [(Command::TogglePanel(Panel::Comments), target, 0, at)] if *target == id && *at == depth + 1));
    });
}
