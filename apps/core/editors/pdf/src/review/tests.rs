use super::{CommentTarget, toolbar_origin};
use crate::{Command, Edit, Editor, Form, Preferences, Root};
use gpui::{AppContext as _, TestAppContext, VisualTestContext, point, px, size};
use skaf_pdf_engine::Shape;
use skaf_pdf_engine::render::{PageRenderer, RenderRequest, RequestKind};

#[test]
fn selection_toolbar_stays_on_the_page_near_top_and_side_edges() {
    let page = size(px(400.), px(600.));
    assert_eq!(
        toolbar_origin([365., 6., 397., 24.], 1., page, 150., 42.),
        point(px(250.), px(30.)),
    );
    assert_eq!(
        toolbar_origin([5., 50., 15., 75.], 2., page, 150., 42.),
        point(px(0.), px(52.)),
    );
}

#[cfg(debug_assertions)]
#[gpui::test]
fn sidebar_filter_stays_on_page_and_edit_reveals_the_note(cx: &mut TestAppContext) {
    cx.update(|cx| {
        gpui_component::init(cx);
        cx.set_reduce_motion(true);
    });
    let mut entity = None;
    let window = cx.open_window(size(px(780.), px(530.)), |w, cx| {
        let editor = cx.new(|cx| Editor::new(vec![], Preferences::default(), w, cx));
        entity = Some(editor.clone());
        Root::new(editor, w, cx)
    });
    let editor = entity.unwrap();
    let mut view = VisualTestContext::from_window(window.into(), cx);
    view.update(|w, cx| {
        editor.update(cx, |s, cx| {
            let bytes = s
                .workspace
                .primary
                .session
                .create_blank(612., 792., 2)
                .unwrap();
            let id = s
                .workspace
                .primary
                .session
                .open_new("Review.pdf", bytes)
                .unwrap();
            s.switch(Some(id), cx);
            s.goto(1, cx);
            s.annotate(
                Shape::Note {
                    at: [80., 300.],
                    icon: Default::default(),
                },
                "Check the date".into(),
                None,
                cx,
            )
            .unwrap();
            s.goto(0, cx);
            s.dispatch(Command::TogglePanel(crate::Panel::Comments), w, cx);
        });
    });
    view.run_until_parked();
    let click = |view: &mut VisualTestContext, id| {
        let bounds = view
            .debug_bounds(id)
            .unwrap_or_else(|| panic!("missing {id}"));
        view.simulate_click(bounds.center(), Default::default());
        view.run_until_parked();
    };
    click(&mut view, "comment-filter");
    view.simulate_keystrokes("down down enter");
    view.update(|_, cx| {
        let s = editor.read(cx);
        assert_eq!(s.review.kind, 1);
        assert_eq!(s.page(), 0);
    });
    click(&mut view, "clear-comment-type");
    click(&mut view, "comment-actions");
    view.simulate_keystrokes("down enter");
    view.run_until_parked();
    view.update(|w, cx| {
        let s = editor.read(cx);
        assert_eq!(s.page(), 1);
        assert_eq!(s.review.kind, 0);
        assert!(s.dialog.is_none());
        let field = &s.comment.as_ref().unwrap().input;
        assert_eq!(field.read(cx).value().as_str(), "Check the date");
        assert!(field.read(cx).has_selection_focus(w, cx));
    });
    view.simulate_keystrokes("n e w enter");
    view.update(|_, cx| {
        let s = editor.read(cx);
        assert!(s.comment.is_none());
        assert_eq!(
            s.doc().unwrap().info.annotations[0].contents.as_deref(),
            Some("new")
        );
    });
}

#[gpui::test]
fn selected_text_comment_has_quads_author_and_unloaded_page_excerpt(cx: &mut TestAppContext) {
    cx.update(|cx| {
        gpui_component::init(cx);
        cx.set_reduce_motion(true);
    });
    let mut entity = None;
    let window = cx.open_window(size(px(1000.), px(730.)), |w, cx| {
        let editor = cx.new(|cx| Editor::new(vec![], Preferences::default(), w, cx));
        entity = Some(editor.clone());
        Root::new(editor, w, cx)
    });
    let entity = entity.unwrap();
    let mut view = VisualTestContext::from_window(window.into(), cx);
    view.update(|w, cx| {
        entity.update(cx, |editor, cx| {
            let bytes = editor
                .workspace
                .primary
                .session
                .create_blank(612., 792., 2)
                .unwrap();
            let id = editor
                .workspace
                .primary
                .session
                .open_new("Comments.pdf", bytes)
                .unwrap();
            editor.switch(Some(id), cx);
            editor
                .edit(
                    Edit::AddText {
                        page: 1,
                        text: skaf_pdf_engine::AddedText {
                            rect: [72., 72., 156., 90.],
                            text: "Read this".into(),
                            size: 14.,
                            ..Default::default()
                        },
                    },
                    cx,
                )
                .unwrap();
            editor.goto(1, cx);
            let doc = editor.doc().unwrap();
            let mut renderer = PageRenderer::new(
                doc.display.clone(),
                editor.workspace.primary.session.render_config(id).unwrap(),
            );
            let text = renderer
                .render(RenderRequest {
                    page: 1,
                    kind: RequestKind::Text,
                    ..Default::default()
                })
                .text
                .unwrap();
            assert_eq!(text.text_of(0..text.glyphs.len()), "Read this");
            editor.selected_text = Some(0..text.glyphs.len());
            editor.preview.text = Some((1, text));
            assert!(editor.selection_toolbar(1, cx).is_some());
            editor.prefs.comment_author = "Jordan Rivera".into();
            editor.dispatch(Command::CommentSelection, w, cx);
            assert!(editor.dialog.is_none());
            assert!(editor.selection_toolbar(1, cx).is_none());
            let input = editor.comment.as_ref().unwrap().input.clone();
            input.update(cx, |s, cx| s.set_value("Check this wording", w, cx));
            editor.dispatch(Command::Accept, w, cx);
            let a = &editor.doc().unwrap().info.annotations[0];
            assert_eq!(a.page, 1);
            assert_eq!(a.quads.len(), 1);
            assert_eq!(a.contents.as_deref(), Some("Check this wording"));
            assert_eq!(a.author.as_deref(), Some("Jordan Rivera"));
            let a_index = a.index;
            editor.dispatch(Command::Ask(Form::Reply(1, a_index)), w, cx);
            let input = editor.dialog.as_ref().unwrap().input.clone().unwrap();
            input.update(cx, |s, cx| s.set_value("Confirmed", w, cx));
            editor.dispatch(Command::Accept, w, cx);
            assert!(editor.doc().unwrap().info.annotations.iter().any(|a| {
                a.parent == Some((1, a_index)) && a.author.as_deref() == Some("Jordan Rivera")
            }));
            editor.goto(0, cx);
            editor.preview.text = None;
            assert!(editor.preview.text(1).is_none());
            editor.prepare_review_excerpts(cx);
        });
    });
    view.run_until_parked();
    view.update(|_, cx| {
        let editor = entity.read(cx);
        assert!(editor.preview.text(1).is_none());
        let a = &editor.doc().unwrap().info.annotations[0];
        assert_eq!(editor.excerpt(a).as_deref(), Some("“Read this”"));
    });
    view.update(|_, cx| {
        entity.update(cx, |editor, cx| {
            let id = editor.id().unwrap();
            editor
                .edit(
                    Edit::Protect(skaf_pdf_engine::Protection {
                        open_password: Some("fixture-reader".into()),
                        permissions_password: Some("fixture-owner".into()),
                        copy: false,
                        ..Default::default()
                    }),
                    cx,
                )
                .unwrap();
            let bytes = editor.workspace.primary.session.save_bytes(id).unwrap();
            let restricted = editor
                .workspace
                .primary
                .session
                .open("Restricted.pdf", None, bytes, Some("fixture-reader"))
                .unwrap();
            editor.switch(Some(restricted), cx);
            editor.panel = Some(crate::Panel::Comments);
            editor.prepare_review_excerpts(cx);
            assert!(editor.review.excerpts.is_none());
            let doc = editor.doc().unwrap();
            assert!(!doc.allows_copying());
            assert!(editor.excerpt(&doc.info.annotations[0]).is_none());
        });
    });
}

#[gpui::test]
fn comment_deletion_is_immediate_and_undoable_with_or_without_replies(cx: &mut TestAppContext) {
    cx.update(|cx| {
        gpui_component::init(cx);
        cx.set_reduce_motion(true);
    });
    let mut entity = None;
    let window = cx.open_window(size(px(1000.), px(730.)), |w, cx| {
        let editor = cx.new(|cx| Editor::new(vec![], Preferences::default(), w, cx));
        entity = Some(editor.clone());
        Root::new(editor, w, cx)
    });
    let mut view = VisualTestContext::from_window(window.into(), cx);
    view.update(|w, cx| {
        entity.unwrap().update(cx, |editor, cx| {
            let bytes = editor
                .workspace
                .primary
                .session
                .create_blank(612., 792., 1)
                .unwrap();
            let id = editor
                .workspace
                .primary
                .session
                .open_new("Comments.pdf", bytes)
                .unwrap();
            editor.switch(Some(id), cx);
            editor
                .annotate(
                    Shape::Note {
                        at: [80., 300.],
                        icon: Default::default(),
                    },
                    "Question".into(),
                    None,
                    cx,
                )
                .unwrap();
            let delete_and_undo =
                |editor: &mut Editor, w: &mut gpui::Window, cx: &mut gpui::Context<Editor>| {
                    let doc = editor.doc().unwrap();
                    let target = CommentTarget::for_row(doc, &doc.info.annotations[0]);
                    editor.dispatch(Command::RemoveNote(target), w, cx);
                    assert!(editor.dialog.is_none());
                    assert!(editor.doc().unwrap().info.annotations.is_empty());
                    assert!(matches!(editor.notices.notice_action(), Some(Command::Undo)));
                    editor.dispatch(Command::Undo, w, cx);
                    assert_eq!(
                        editor.doc().unwrap().info.annotations[0]
                            .contents
                            .as_deref(),
                        Some("Question")
                    );
                    assert!(
                        editor.notices.toast().is_none() && editor.notices.notice_action().is_none()
                    );
                };
            delete_and_undo(editor, w, cx);
            let index = editor.doc().unwrap().info.annotations[0].index;
            for reply in ["First", "Second"] {
                editor
                    .edit(
                        Edit::ReplyToAnnotation {
                            page: 0,
                            index,
                            text: reply.into(),
                            author: "User".into(),
                        },
                        cx,
                    )
                    .unwrap();
            }
            delete_and_undo(editor, w, cx);
            assert_eq!(
                editor
                    .doc()
                    .unwrap()
                    .info
                    .annotations
                    .iter()
                    .filter(|a| a.parent.is_some())
                    .count(),
                2
            );
        })
    });
}
