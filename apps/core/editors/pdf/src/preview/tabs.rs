use super::*;

/// Keep only the last painted page and thumbnails for recent tabs. The renderer,
/// GPU textures, temporary overlays and in-flight work still go away on switch.
struct TabSnapshot {
    id: DocId,
    revision: u64,
    request: RenderRequest,
    image: Arc<RenderImage>,
    thumbs: HashMap<usize, Arc<RenderImage>>,
    bytes: usize,
}

#[derive(Default)]
pub(crate) struct TabPreviews {
    recent: std::collections::VecDeque<TabSnapshot>,
}

impl TabPreviews {
    pub(crate) fn remove(&mut self, id: DocId) {
        self.take(id);
    }

    fn take(&mut self, id: DocId) -> Option<TabSnapshot> {
        let index = self.recent.iter().position(|tab| tab.id == id)?;
        self.recent.remove(index)
    }

    fn save(&mut self, doc: &Document, page: usize, preview: &Preview) {
        let Some((request, raster)) = &preview.page else {
            return;
        };
        if request.page != page || !raster.is_current() {
            return;
        }
        let thumbs: HashMap<_, _> = preview
            .thumbs
            .iter()
            .filter(|(_, thumb)| thumb.is_current())
            .map(|(&page, thumb)| (page, thumb.image.clone()))
            .collect();
        let Some(bytes) = std::iter::once(&raster.image)
            .chain(thumbs.values())
            .try_fold(0usize, |bytes, image| {
                bytes.checked_add(image.as_bytes(0)?.len())
            })
        else {
            return;
        };
        const BUDGET: usize = 64 * 1024 * 1024;
        if bytes > BUDGET {
            return;
        }
        let mut total = bytes;
        self.recent.retain(|tab| {
            total += tab.bytes;
            total <= BUDGET
        });
        self.recent.push_front(TabSnapshot {
            id: doc.id,
            revision: doc.edit_generation(),
            request: *request,
            image: raster.image.clone(),
            thumbs,
            bytes,
        });
    }
}

impl Editor {
    pub(crate) fn switch_preview(&mut self, next: Option<DocId>, cx: &mut App) {
        // Take the destination first so a large outgoing page cannot evict it.
        let saved = next.and_then(|id| self.tab_previews.take(id));
        let page = self.page();
        if let Some(doc) = self
            .pdf_active()
            .and_then(|id| self.workspace.primary.session.get(id))
        {
            self.tab_previews.save(doc, page, &self.preview);
        }
        self.preview.clear(cx);
        if let Some(mut tab) = saved
            && let Some(doc) = self.workspace.primary.session.get(tab.id)
            && self.workspace.primary.tabs.can_restore_preview(
                tab.id,
                tab.request.page,
                tab.revision,
                doc.edit_generation(),
            )
        {
            tab.request.tag = self.preview.generation;
            self.preview.page = Some((tab.request, Raster::new(tab.image)));
            self.preview.thumbs = tab
                .thumbs
                .into_iter()
                .map(|(page, image)| (page, Raster::new(image)))
                .collect();
        }
    }
}
