mod drag;
mod inputs;
mod overlays;
mod preview;

use super::{
    CARD_WIDTH, FileLogo, GAP, LIST_HEIGHT, Overlay, Pages, PreviewKey, PreviewSize, SourceStatus,
    ViewMode,
};
use crate::{Command, Editor, Pick, Preferences, Root, document};
use baya_pdf_engine::{
    SourceKind,
    render::{PageRenderer, RenderRequest},
};
use gpui::{
    AppContext as _, ExternalPaths, FileDropEvent, Modifiers, MouseButton, TestAppContext,
    VisualTestContext, point, px, size,
};
use std::sync::atomic::AtomicBool;

fn draw(view: &mut VisualTestContext) {
    view.update(|window, cx| window.draw(cx).clear(cx));
}

fn click(view: &mut VisualTestContext, id: &'static str) {
    draw(view);
    let position = view
        .debug_bounds(id)
        .unwrap_or_else(|| panic!("Missing {id}"))
        .center();
    view.simulate_click(position, Modifiers::default());
    view.run_until_parked();
}

fn open_combine_workspace(cx: &mut TestAppContext) -> (gpui::Entity<Editor>, VisualTestContext) {
    combine_with_preferences(cx, Preferences::default())
}

fn combine_with_preferences(
    cx: &mut TestAppContext,
    prefs: Preferences,
) -> (gpui::Entity<Editor>, VisualTestContext) {
    cx.update(|cx| {
        gpui_component::init(cx);
        cx.set_reduce_motion(true);
    });
    let mut editor = None;
    let window = cx.open_window(size(px(900.), px(630.)), |w, cx| {
        let entity = cx.new(|cx| {
            let mut editor = Editor::new(vec![], prefs, w, cx);
            editor.dispatch(Command::Pick(Pick::Combine), w, cx);
            editor
        });
        editor = Some(entity.clone());
        Root::new(entity, w, cx)
    });
    let editor = editor.unwrap();
    (editor, VisualTestContext::from_window(window.into(), cx))
}
