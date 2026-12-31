mod history;
mod marks;
mod navigation;
mod search;

use super::{
    Arc, Command, Context, Duration, Editor, Entity, HashMap, Instant, PageText, Preview, Raster,
    Rc, RenderImage, RenderRequest, Root, Style, Tool, canvas, highlight_factor,
};
use gpui::{
    AppContext as _, Modifiers, MouseButton, TestAppContext, VisualTestContext, point, px, size,
};
use std::collections::BTreeSet;

fn pixels() -> Raster {
    Raster::new(Arc::new(RenderImage::new([image::Frame::new(
        image::RgbaImage::new(2, 2),
    )])))
}

fn stroke() -> canvas::Mark {
    canvas::Mark::Path(Rc::from([[12., 24.], [30., 40.]]), Style::default())
}

fn add_stroke(editor: &mut Editor, cx: &mut Context<Editor>) {
    editor
        .annotate(
            skaf_pdf_engine::Shape::Ink {
                strokes: vec![vec![[12., 24.], [30., 40.]]],
            },
            String::new(),
            Some(stroke()),
            cx,
        )
        .unwrap();
}

fn open_editor(cx: &mut TestAppContext) -> (Entity<Editor>, VisualTestContext) {
    cx.update(|cx| {
        gpui_component::init(cx);
        cx.set_reduce_motion(true);
    });
    let mut editor = None;
    let window = cx.open_window(size(px(1000.), px(800.)), |w, cx| {
        // Preview tests start on a single sheet before switching to stacked pages in focus mode.
        let mut prefs = crate::Preferences::default();
        prefs.reading.continuous = false;
        prefs.reading.show_sidebar = true;
        prefs.reading.show_tools = true;
        let view = cx.new(|cx| Editor::with_test_document_and_preferences(prefs, w, cx));
        editor = Some(view.clone());
        Root::new(view, w, cx)
    });
    (
        editor.unwrap(),
        VisualTestContext::from_window(window.into(), cx),
    )
}
