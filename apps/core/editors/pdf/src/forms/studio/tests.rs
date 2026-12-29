mod placement;
mod properties;
mod suggestions;

use super::Action as StudioAction;
use super::{Kind, Property, widget_rect};
use crate::{Command, Editor, Panel, Preferences, Root};
use gpui::{
    AppContext as _, Entity, Modifiers, MouseButton, TestAppContext, VisualTestContext, point, px,
    size,
};
use skaf_pdf_engine::{FormFieldKind, field_flags};

pub(super) fn studio_window(
    cx: &mut TestAppContext,
    printed: bool,
) -> (VisualTestContext, Entity<Editor>) {
    cx.update(|cx| {
        gpui_component::init(cx);
        cx.set_reduce_motion(true);
    });
    let mut handle = None;
    let window = cx.open_window(size(px(1120.), px(820.)), |w, cx| {
        let editor = cx.new(|cx| Editor::new(vec![], Preferences::default(), w, cx));
        handle = Some(editor.clone());
        Root::new(editor, w, cx)
    });
    let editor = handle.unwrap();
    let mut view = VisualTestContext::from_window(window.into(), cx);
    view.update(|w, cx| {
        w.activate_window();
        editor.update(cx, |e, cx| {
            let bytes = if printed {
                e.workspace
                    .primary
                    .session
                    .create_from_text(
                        "Test",
                        "Name: ______________________\n\nEmail: ____________________",
                    )
                    .unwrap()
            } else {
                e.workspace
                    .primary
                    .session
                    .create_blank(420., 530., 2)
                    .unwrap()
            };
            let id = e
                .workspace
                .primary
                .session
                .open_new("Studio.pdf", bytes)
                .unwrap();
            e.switch(Some(id), cx);
            e.dispatch(Command::TogglePanel(Panel::Studio), w, cx);
            assert!(e.in_studio());
        });
        w.draw(cx).clear(cx);
    });
    (view, editor)
}

fn drag(view: &mut VisualTestContext, editor: &Entity<Editor>, from: [f32; 2], to: [f32; 2]) {
    let [start, end] = view.update(|w, cx| {
        w.draw(cx).clear(cx);
        let e = editor.read(cx);
        [from, to]
            .map(|[x, y]| e.page_bounds.get().origin + point(px(x * e.scale), px(y * e.scale)))
    });
    view.simulate_mouse_down(start, MouseButton::Left, Modifiers::default());
    view.simulate_mouse_move(end, MouseButton::Left, Modifiers::default());
    view.simulate_mouse_up(end, MouseButton::Left, Modifiers::default());
}
