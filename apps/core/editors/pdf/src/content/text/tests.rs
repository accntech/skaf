mod commands;
mod gestures;
mod typing;

use super::{CellBox, Draft, hit, word};
use crate::{Command, Editor, Preferences, Root, Tool};
use gpui::{
    AppContext as _, Keystroke, Modifiers, TestAppContext, VisualTestContext, point, px, size,
};

#[cfg(debug_assertions)]
fn text_toolbar_view(cx: &mut TestAppContext) -> (gpui::Entity<Editor>, VisualTestContext) {
    cx.update(|cx| {
        gpui_component::init(cx);
        crate::menus::install(cx, Default::default());
        cx.set_reduce_motion(true);
    });
    let mut entity = None;
    let window = cx.open_window(size(px(1100.), px(770.)), |w, cx| {
        let editor = cx.new(|cx| Editor::new(vec![], Preferences::default(), w, cx));
        entity = Some(editor.clone());
        Root::new(editor, w, cx)
    });
    let editor = entity.unwrap();
    let mut view = VisualTestContext::from_window(window.into(), cx);
    view.update(|w, cx| {
        w.activate_window();
        editor.update(cx, |e, cx| {
            let bytes = e
                .workspace
                .primary
                .session
                .create_blank(500., 620., 2)
                .unwrap();
            let id = e
                .workspace
                .primary
                .session
                .open_new("Page.pdf", bytes)
                .unwrap();
            e.switch(Some(id), cx);
            e.dispatch(Command::Mode(Tool::Text), w, cx);
            e.prepare_content_targets(cx);
        });
        w.draw(cx).clear(cx);
    });
    view.run_until_parked();
    (editor, view)
}
