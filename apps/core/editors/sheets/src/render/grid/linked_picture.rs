use std::sync::Arc;

use gpui::{App, AppContext as _, Task, Window};
use skaf_sheets_engine::{CellMerge, WorkbookSession};

use crate::render::sheets::insert_picture::render_sheet_range_png;

#[derive(Clone)]
pub(super) struct Source {
    pub(super) book: WorkbookSession,
    pub(super) sheet: usize,
    pub(super) range: CellMerge,
}

#[derive(Default)]
struct Preview {
    source: Option<Source>,
    image: Option<Arc<Vec<u8>>>,
    pending: Option<Task<()>>,
}

pub(super) fn preview(
    source: Source,
    index: usize,
    fallback: &Arc<Vec<u8>>,
    window: &mut Window,
    cx: &mut App,
) -> Option<Arc<Vec<u8>>> {
    let key = Arc::as_ptr(fallback) as usize as u64;
    let state = window.with_element_namespace(("sheet-linked-picture", index), |window| {
        window.use_keyed_state(key, cx, |_, _| Preview::default())
    });
    if !state.read(cx).source.as_ref().is_some_and(|previous| {
        previous.sheet == source.sheet
            && previous.range == source.range
            && previous.book.shares_content_snapshot(&source.book)
    }) {
        state.update(cx, |preview, cx| {
            preview.source = Some(source.clone());
            let render = cx.background_spawn(async move {
                render_sheet_range_png(source.book, source.sheet, source.range)
            });
            preview.pending = Some(cx.spawn(async move |state, cx| {
                let result = render.await;
                let _ = state.update(cx, |preview, cx| {
                    preview.image = result.ok().map(Arc::new);
                    cx.notify();
                });
            }));
        });
    }
    state.read(cx).image.clone()
}
