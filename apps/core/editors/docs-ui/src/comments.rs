//! Geometry for visible comment ranges, cached per document, page range and zoom.
use gpui::{Bounds, Pixels, point, px, size};
use skaf_docs::{
    Session as WordSession, comment_anchor_ranges, discussion_root,
    doc::{InlineObject, para::OBJ},
    layout::DocLayout,
};
use std::{collections::BTreeMap, rc::Rc, sync::Arc};

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Key {
    pub page: usize,
    pub index: usize,
    pub thread: u32,
    pub anchor: u32,
}

struct Geometry {
    layout: Arc<DocLayout>,
    revision: u64,
    visible: std::ops::Range<usize>,
    scale: f32,
    anchors: Rc<Anchors>,
}

#[derive(Default)]
pub struct AnchorCache {
    geometry: Option<Geometry>,
}

impl AnchorCache {
    pub fn anchors(
        &mut self,
        session: &WordSession,
        layout: &Arc<DocLayout>,
        visible: std::ops::Range<usize>,
        scale: f32,
    ) -> Rc<Anchors> {
        let revision = session.rev();
        if let Some(cache) = &self.geometry
            && Arc::ptr_eq(&cache.layout, layout)
            && cache.revision == revision
            && cache.visible == visible
            && cache.scale == scale
        {
            return cache.anchors.clone();
        }
        let anchors = Rc::new(anchors(session, layout, visible.clone(), scale));
        self.geometry = Some(Geometry {
            layout: layout.clone(),
            revision,
            visible,
            scale,
            anchors: anchors.clone(),
        });
        anchors
    }
}

#[derive(Default)]
pub struct Anchors {
    pub bounds: BTreeMap<Key, Bounds<Pixels>>,
    pub first: BTreeMap<u32, Key>,
}

fn anchors(
    session: &WordSession,
    layout: &DocLayout,
    visible: std::ops::Range<usize>,
    scale: f32,
) -> Anchors {
    let doc = &session.doc;
    let mut ranges: Vec<_> = comment_anchor_ranges(session).into_iter().collect();
    ranges.sort_unstable_by_key(|(id, _)| *id);
    let mut anchors = Anchors::default();
    for (id, (mut start, end)) in ranges {
        if matches!(
            doc.para(start.story, &start.path).and_then(|p| p.object_at(start.off)),
            Some(InlineObject::CommentStart { id: anchor }) if *anchor == id
        ) {
            start.off += OBJ.len_utf8();
        }
        let thread = discussion_root(doc, id);
        let rects = if start < end && start.story == end.story {
            layout.selection_rects(doc, &start, &end, 0)
        } else {
            Vec::new()
        };
        let mut insert = |index, page, x, y, width, height| {
            if visible.contains(&page) {
                let key = Key {
                    page,
                    index,
                    thread,
                    anchor: id,
                };
                anchors.first.entry(thread).or_insert(key);
                anchors.bounds.insert(
                    key,
                    Bounds::new(
                        point(px(x * scale), px(y * scale)),
                        size(
                            px(width * scale).max(px(3.)),
                            px(height * scale).max(px(8.)),
                        ),
                    ),
                );
            }
        };
        if rects.is_empty() {
            if let Some(caret) = layout.caret_on(&start, 0) {
                insert(
                    0,
                    caret.page,
                    caret.x,
                    caret.top,
                    caret.width.max(3.),
                    caret.height,
                );
            }
        } else {
            for (index, (page, rect)) in rects.into_iter().enumerate() {
                insert(index, page, rect.x, rect.y, rect.w, rect.h);
            }
        }
    }
    anchors
}
