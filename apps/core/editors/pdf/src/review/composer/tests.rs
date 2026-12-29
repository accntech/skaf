use crate::{Command, Edit, Editor, Panel, Preferences, Root, Tool};
use gpui::{
    AppContext as _, Entity, Focusable as _, Modifiers, MouseButton, MouseDownEvent,
    TestAppContext, VisualTestContext, point, px, size,
};
use skaf_pdf_engine::{Markup, Shape};

fn setup(cx: &mut TestAppContext) -> (Entity<Editor>, VisualTestContext) {
    cx.update(|cx| {
        gpui_component::init(cx);
        cx.set_reduce_motion(true);
    });
    let mut entity = None;
    let window = cx.open_window(size(px(1000.), px(800.)), |w, cx| {
        let editor = cx.new(|cx| Editor::new(vec![], Preferences::default(), w, cx));
        entity = Some(editor.clone());
        Root::new(editor, w, cx)
    });
    let editor = entity.unwrap();
    let mut view = VisualTestContext::from_window(window.into(), cx);
    view.update(|_, cx| {
        editor.update(cx, |e, cx| {
            let bytes = e
                .workspace
                .primary
                .session
                .create_blank(400., 500., 2)
                .unwrap();
            let id = e
                .workspace
                .primary
                .session
                .open_new("Notes.pdf", bytes)
                .unwrap();
            e.switch(Some(id), cx);
            e.prefs.comment_author = "Reviewer".into();
        });
    });
    view.run_until_parked();
    (editor, view)
}

#[gpui::test]
fn qr_inline_png_download_does_not_insert_an_image(cx: &mut TestAppContext) {
    let (editor, mut view) = setup(cx);
    view.simulate_keystrokes("q");
    let center = view.update(|w, cx| {
        w.draw(cx).clear(cx);
        editor.read(cx).page_bounds.get().center()
    });
    view.simulate_click(center, Modifiers::default());
    view.simulate_input("https://example.com");
    view.update(|w, cx| w.draw(cx).clear(cx));
    let save = view.debug_bounds("save-inline-qr").unwrap().center();
    view.simulate_click(save, Modifiers::default());
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("code.png");
    cx.simulate_new_path_selection(|_| Some(path.clone()));
    view.run_until_parked();
    assert!(image::open(path).is_ok());
    view.update(|_, cx| {
        let e = editor.read(cx);
        assert!(e.comment.is_none());
        assert!(e.doc().unwrap().page_images(0).is_empty());
    });
}

#[gpui::test]
fn qr_click_edits_in_place_and_survives_reopen(cx: &mut TestAppContext) {
    let (editor, mut view) = setup(cx);
    view.update(|w, cx| {
        editor.update(cx, |e, cx| {
            e.edit(
                Edit::AddText {
                    page: 0,
                    text: skaf_pdf_engine::AddedText {
                        rect: [15., 420., 150., 460.],
                        text: "Keep this label".into(),
                        ..Default::default()
                    },
                },
                cx,
            )
            .unwrap();
            e.dispatch(Command::Mode(Tool::QrCode), w, cx);
        });
    });
    let center = |view: &mut VisualTestContext| {
        view.update(|w, cx| {
            w.draw(cx).clear(cx);
            editor.read(cx).page_bounds.get().center()
        })
    };
    let at = center(&mut view);
    view.simulate_click(at, Modifiers::default());
    view.simulate_input("original");
    view.simulate_keystrokes("enter");
    view.run_until_parked();
    let (rect, depth) = view.update(|_, cx| {
        let e = editor.read(cx);
        assert_eq!(e.tool, Tool::QrCode);
        let doc = e.doc().unwrap();
        (doc.page_images(0)[0].rect, doc.undo_depth())
    });
    let hit = at + point(px(20.), px(20.));
    for cancel in [true, false] {
        // The original placement point is also a resize grip while selected.
        view.simulate_click(if cancel { at } else { hit }, Modifiers::default());
        view.run_until_parked();
        view.update(|_, cx| {
            let e = editor.read(cx);
            let draft = e.comment.as_ref().unwrap();
            assert_eq!(e.editing_qr_index(), Some(1));
            assert_eq!(draft.input.read(cx).value().to_string(), "original");
            assert_eq!(e.doc().unwrap().undo_depth(), depth);
        });
        view.simulate_input("Café • 東京");
        view.simulate_keystrokes(if cancel { "escape" } else { "enter" });
        view.run_until_parked();
    }
    view.update(|w, cx| {
        editor.update(cx, |e, cx| {
            let doc = e.doc().unwrap();
            assert_eq!(doc.undo_depth(), depth + 1);
            assert_eq!(doc.added().len(), 2);
            assert_eq!(doc.page_images(0).len(), 1);
            assert_eq!(doc.page_images(0)[0].rect, rect);
            assert_eq!(e.qr_at([220., 270.]).unwrap().2, "Café • 東京");
            let (_, png) = doc.added_image_file(0, 1).unwrap();
            let expected = crate::qr_code::Preview::new("Café • 東京")
                .unwrap()
                .png()
                .unwrap();
            assert_eq!(
                image::load_from_memory(&png).unwrap().into_luma8(),
                image::load_from_memory(&expected).unwrap().into_luma8()
            );
            e.dispatch(Command::Undo, w, cx);
            assert_eq!(e.qr_at([220., 270.]).unwrap().2, "original");
            e.dispatch(Command::Redo, w, cx);
            let bytes = e
                .workspace
                .primary
                .session
                .save_bytes(e.id().unwrap())
                .unwrap();
            let id = e
                .workspace
                .primary
                .session
                .open("reopened.pdf", None, bytes, None)
                .unwrap();
            e.switch(Some(id), cx);
            e.dispatch(Command::Mode(Tool::QrCode), w, cx);
        });
    });
    view.run_until_parked();
    let hit = center(&mut view) + point(px(20.), px(20.));
    view.simulate_click(hit, Modifiers::default());
    view.run_until_parked();
    view.update(|_, cx| {
        let e = editor.read(cx);
        let draft = e.comment.as_ref().unwrap();
        assert_eq!(draft.input.read(cx).value().to_string(), "Café • 東京");
        assert!(e.picture_drag_layers(0).is_some());
    });
    view.simulate_keystrokes("enter");
    view.run_until_parked();
    view.update(|_, cx| {
        let e = editor.read(cx);
        assert!(e.comment.is_none());
        assert_eq!(e.doc().unwrap().undo_depth(), 0);
    });
    view.update(|w, cx| {
        editor.update(cx, |e, cx| {
            e.dispatch(Command::Mode(Tool::EditImage), w, cx)
        });
    });
    view.run_until_parked();
    let hit = center(&mut view) + point(px(20.), px(20.));
    view.simulate_click(hit, Modifiers::default());
    view.update(|_, cx| {
        let e = editor.read(cx);
        assert!(!e.content.is_editing());
        assert!(e.comment.is_none());
    });
}

#[gpui::test]
fn placement_respects_annotation_and_modification_permissions(cx: &mut TestAppContext) {
    use skaf_pdf_engine::{Algorithm, Changes, Protection};
    let (editor, mut view) = setup(cx);
    view.update(|w, cx| {
        editor.update(cx, |e, cx| {
            for (changes, can_note) in [(Changes::None, false), (Changes::CommentFillSign, true)] {
                let blank = e
                    .workspace
                    .primary
                    .session
                    .create_blank(400., 500., 1)
                    .unwrap();
                let owner = e
                    .workspace
                    .primary
                    .session
                    .open_new("Owner.pdf", blank)
                    .unwrap();
                e.workspace
                    .primary
                    .session
                    .apply(
                        owner,
                        Edit::Protect(Protection {
                            permissions_password: Some("owner".into()),
                            algorithm: Algorithm::Aes128,
                            changes,
                            ..Default::default()
                        }),
                    )
                    .unwrap();
                let bytes = e.workspace.primary.session.save_bytes(owner).unwrap();
                let id = e
                    .workspace
                    .primary
                    .session
                    .open("Reader.pdf", None, bytes, None)
                    .unwrap();
                e.switch(Some(id), cx);
                let doc = e.doc().unwrap();
                assert_eq!(doc.allows_annotation(), can_note);
                assert!(!doc.allows_modification());
                let depth = doc.undo_depth();
                e.start_qr([30., 40.], w, cx);
                assert!(e.comment.is_none());
                assert_eq!(
                    e.notices.toast.as_ref().unwrap().1,
                    "This document is read-only."
                );
                e.start_note([30., 40.], w, cx);
                assert_eq!(e.comment.is_some(), can_note);
                if !can_note {
                    assert_eq!(
                        e.notices.toast.as_ref().unwrap().1,
                        "This PDF does not permit annotations."
                    );
                }
                let doc = e.doc().unwrap();
                assert_eq!(doc.undo_depth(), depth);
                assert!(doc.page_images(0).is_empty() && doc.info.annotations.is_empty());
            }
        });
    });
}

#[gpui::test]
fn qr_inline_drag_resize_cancel_and_click_away(cx: &mut TestAppContext) {
    let (editor, mut view) = setup(cx);
    let depth = view.update(|_, cx| editor.read(cx).doc().unwrap().undo_depth());
    view.simulate_keystrokes("q");
    let (page, zoom) = view.update(|w, cx| {
        w.draw(cx).clear(cx);
        let e = editor.read(cx);
        assert_eq!(e.tool, Tool::QrCode);
        assert!(e.dialog.is_none());
        (e.page_bounds.get(), e.scale)
    });
    let pos = |x, y| page.origin + point(px(x * zoom), px(y * zoom));
    view.simulate_click(pos(395., 495.), Modifiers::default());
    view.update(|_, cx| {
        assert_eq!(
            editor.read(cx).comment.as_ref().unwrap().anchor,
            [292., 392., 400., 500.]
        );
    });
    view.simulate_input("cancel");
    view.run_until_parked();
    let popup = view.debug_bounds("qr-editor").unwrap();
    assert_eq!(popup.intersect(&page), popup);
    view.simulate_keystrokes("escape");
    view.update(|w, cx| {
        let e = editor.read(cx);
        assert!(e.comment.is_none() && e.focus.is_focused(w));
        assert_eq!(e.doc().unwrap().undo_depth(), depth);
        assert!(e.doc().unwrap().page_images(0).is_empty());
    });

    view.simulate_click(pos(40., 40.), Modifiers::default());
    view.simulate_keystrokes("q r shift-enter c o d e");
    let drag = |v: &mut VisualTestContext, from, to, shift| {
        let modifiers = Modifiers {
            shift,
            ..Default::default()
        };
        v.simulate_mouse_down(from, MouseButton::Left, modifiers);
        v.simulate_mouse_move(to, MouseButton::Left, modifiers);
        v.simulate_mouse_up(to, MouseButton::Left, modifiers);
        v.run_until_parked();
    };
    drag(&mut view, pos(70., 70.), pos(90., 100.), false);
    // Grab just inside the bottom-right grip. Even Shift must keep the QR square.
    drag(&mut view, pos(166., 176.), pos(186., 185.), true);
    view.update(|w, cx| {
        let e = editor.read(cx);
        let draft = e.comment.as_ref().unwrap();
        assert!(draft.input.read(cx).focus_handle(cx).is_focused(w));
        assert_eq!(draft.input.read(cx).value().to_string(), "qr\ncode");
        for (v, expect) in draft.anchor.into_iter().zip([60., 70., 188., 198.]) {
            assert!((v - expect).abs() < 0.1, "{:?}", draft.anchor);
        }
        assert!(e.doc().unwrap().page_images(0).is_empty());
    });
    view.simulate_click(pos(360., 370.), Modifiers::default());
    view.run_until_parked();
    view.update(|_, cx| {
        let e = editor.read(cx);
        assert!(e.comment.is_none());
        assert_eq!(e.tool, Tool::QrCode);
        let doc = e.doc().unwrap();
        assert_eq!(doc.undo_depth(), depth + 1);
        assert_eq!(doc.page_images(0).len(), 1);
        for (actual, expected) in doc.page_images(0)[0]
            .rect
            .into_iter()
            .zip([60., 302., 188., 430.])
        {
            assert!((actual - expected).abs() < 0.1);
        }
        assert!(doc.info.annotations.is_empty());
    });
    drag(&mut view, pos(188., 198.), pos(215., 205.), true);
    view.update(|_, cx| {
        let doc = editor.read(cx).doc().unwrap();
        let [width, height] = crate::geometry::dimensions(doc.page_images(0)[0].rect);
        assert!((width - height).abs() < 0.01 && width > 145.);
        assert_eq!(doc.undo_depth(), depth + 2);
    });
    view.update(|w, cx| {
        editor.update(cx, |e, cx| {
            e.dispatch(Command::Undo, w, cx); // resize
            e.dispatch(Command::Undo, w, cx); // insertion
            let doc = e.doc().unwrap();
            assert_eq!(doc.undo_depth(), depth);
            assert!(doc.page_images(0).is_empty() && doc.added().is_empty());
        });
    });
}

#[gpui::test]
fn note_at_rotated_page_edge_cancels_then_saves_once_on_click_away(cx: &mut TestAppContext) {
    let (editor, mut view) = setup(cx);
    let page = view.update(|w, cx| {
        editor.update(cx, |e, cx| {
            e.dispatch(Command::Rotate(90), w, cx);
            e.dispatch(Command::Mode(Tool::Note), w, cx);
        });
        w.draw(cx).clear(cx);
        editor.read(cx).page_bounds.get()
    });
    let depth = view.update(|_, cx| editor.read(cx).doc().unwrap().undo_depth());
    let corner = page.bottom_right() - point(px(2.), px(2.));
    view.simulate_click(corner, Modifiers::default());
    view.run_until_parked();
    let popup = view.debug_bounds("comment-editor").unwrap();
    assert_eq!(popup.intersect(&page), popup);
    assert!(popup.bottom() < corner.y);
    view.update(|_, cx| {
        assert_eq!(
            editor.read(cx).comment.as_ref().unwrap().anchor,
            [480., 380., 500., 400.]
        );
    });
    view.simulate_keystrokes("n o escape");
    view.update(|w, cx| {
        let e = editor.read(cx);
        assert!(e.dialog.is_none() && e.comment.is_none() && e.focus.is_focused(w));
        assert_eq!(e.doc().unwrap().undo_depth(), depth);
        assert!(e.doc().unwrap().info.annotations.is_empty());
    });
    view.simulate_click(corner, Modifiers::default());
    view.simulate_keystrokes("space enter");
    view.simulate_click(page.center(), Default::default());
    view.update(|_, cx| {
        let e = editor.read(cx);
        assert!(e.comment.is_none() && e.doc().unwrap().info.annotations.is_empty());
    });
    view.simulate_click(corner, Modifiers::default());
    view.simulate_keystrokes("n e w shift-enter n o t e");
    view.run_until_parked();
    assert!(view.debug_bounds("comment-editor").unwrap().size.height > popup.size.height);
    view.simulate_click(page.center(), Default::default());
    view.update(|_, cx| {
        editor.update(cx, |e, _| {
            assert!(e.comment.is_none() && e.gesture.is_none());
            assert_eq!(e.tool, Tool::Select);
            assert_eq!(e.panel, Some(Panel::Comments));
            assert_eq!(e.doc().unwrap().undo_depth(), depth + 1);
            let saved = e
                .workspace
                .primary
                .session
                .save_bytes(e.id().unwrap())
                .unwrap();
            let id = e
                .workspace
                .primary
                .session
                .open("Reopened.pdf", None, saved, None)
                .unwrap();
            let doc = e.workspace.primary.session.get(id).unwrap();
            let [a] = doc.info.annotations.as_slice() else {
                panic!("expected one note")
            };
            assert_eq!(a.subtype, "Text");
            assert_eq!(a.author.as_deref(), Some("Reviewer"));
            assert_eq!(a.contents.as_deref(), Some("new\nnote"));
            let info = &doc.info.pages[0];
            let bounds =
                crate::geometry::user_to_view(info, a.shown(a.rect.map(f64::from), info.rotation));
            assert_eq!(bounds, [480., 380., 500., 400.]);
        });
    });
    view.update(|w, cx| {
        editor.update(cx, |e, cx| {
            e.dispatch(Command::Undo, w, cx);
            let doc = e.doc().unwrap();
            assert_eq!(doc.undo_depth(), depth);
            assert!(doc.info.annotations.is_empty());
            assert_eq!(doc.info.pages[0].rotation, 90);
        });
    });
}

#[gpui::test]
fn double_click_changes_only_the_highlight_comment_and_respects_locks(cx: &mut TestAppContext) {
    let (editor, mut view) = setup(cx);
    let quads = vec![
        [60., 400., 180., 400., 60., 380., 180., 380.],
        [60., 372., 120., 372., 60., 352., 120., 352.],
    ];
    let mark = view.update(|w, cx| {
        editor.update(cx, |e, cx| {
            e.annotate(
                Shape::TextMarkup {
                    kind: Markup::Highlight,
                    quads: quads.clone(),
                },
                "Original".into(),
                None,
                cx,
            )
            .unwrap();
            assert!(e.text_comment_at([150., 360.]).is_none());
        });
        w.draw(cx).clear(cx);
        let e = editor.read(cx);
        e.page_bounds.get().origin + point(px(100. * e.scale), px(110. * e.scale))
    });
    let double_click = |view: &mut VisualTestContext| {
        view.simulate_click(mark, Default::default());
        view.simulate_event(MouseDownEvent {
            position: mark,
            button: MouseButton::Left,
            click_count: 2,
            modifiers: Modifiers::default(),
            first_mouse: false,
        });
        view.simulate_mouse_up(mark, MouseButton::Left, Modifiers::default());
        view.run_until_parked();
    };
    double_click(&mut view);
    assert!(view.debug_bounds("comment-editor").unwrap().top() > mark.y);
    view.simulate_keystrokes("m y space e d i t");
    view.run_until_parked();
    let save = view.debug_bounds("submit-comment").unwrap().center();
    view.simulate_click(save, Default::default());
    view.update(|w, cx| {
        editor.update(cx, |e, cx| {
            assert!(e.dialog.is_none() && e.comment.is_none());
            let [a] = e.doc().unwrap().info.annotations.as_slice() else {
                panic!("expected one highlight")
            };
            assert_eq!(a.contents.as_deref(), Some("my edit"));
            assert_eq!(
                a.quads,
                quads
                    .iter()
                    .map(|q| q.map(|v| v as f32))
                    .collect::<Vec<_>>()
            );
            e.dispatch(Command::Undo, w, cx);
            assert_eq!(
                e.doc().unwrap().info.annotations[0].contents.as_deref(),
                Some("Original")
            );
            e.edit(
                Edit::LockAnnotation {
                    page: 0,
                    index: 0,
                    locked: true,
                },
                cx,
            )
            .unwrap();
        });
    });
    double_click(&mut view);
    assert!(view.debug_bounds("comment-editor").is_none());
}
