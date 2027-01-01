use super::*;

impl Workspace {
    pub(super) fn new(focus: FocusHandle, overlay_focus: FocusHandle, options: Options) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        Self {
            id: NEXT.fetch_add(1, Ordering::Relaxed),
            focus,
            overlay_focus,
            sources: HashMap::new(),
            next_source: 0,
            items: Vec::new(),
            selected: None,
            mode: ViewMode::Grid,
            scroll: UniformListScrollHandle::new(),
            drag: CombineDrag::Idle,
            overlay_state: OverlayState::Closed,
            open_selection: Default::default(),
            options,
            phase: CombinePhase::Editing,
            cancelled: Arc::default(),
            error: None,
            images: HashMap::new(),
            preview_batch: PreviewBatch::Idle,
            presented_preview: None,
        }
    }

    pub(super) fn has_open_doc(&self, doc: &Document) -> bool {
        self.sources.values().any(|source| {
            source.doc == Some(doc.id)
                || doc
                    .path
                    .as_deref()
                    .map(Path::new)
                    .is_some_and(|path| source.path.as_deref() == Some(path))
        })
    }

    pub(super) fn toggle_reduce_size(&mut self) {
        self.options.reduce_size = !self.options.reduce_size;
    }

    pub(super) fn toggle_skip_unavailable(&mut self) {
        self.options.skip_unavailable = !self.options.skip_unavailable;
    }

    pub(super) fn toggle_open_document(&mut self, id: DocId) {
        if !self.open_selection.remove(&id) {
            self.open_selection.insert(id);
        }
    }

    pub(super) fn choosing(&self) -> bool {
        matches!(self.phase, CombinePhase::ChoosingFiles)
    }

    pub(super) fn merging(&self) -> bool {
        matches!(self.phase, CombinePhase::Combining)
    }

    pub(super) fn preview_busy(&self) -> bool {
        matches!(self.preview_batch, PreviewBatch::Rendering)
    }

    pub(super) fn can_combine(&self) -> bool {
        !self.merging()
            && !self.choosing()
            && self.items.iter().any(|item| {
                !item.pages.included().is_empty()
                    || self.sources.get(&item.source).is_some_and(|source| {
                        matches!(source.status, SourceStatus::QueuedOffice(_))
                    })
            })
            && self.sources.values().all(|source| match source.status {
                SourceStatus::Loading => false,
                SourceStatus::Failed(_) => self.options.skip_unavailable,
                SourceStatus::Ready(_) | SourceStatus::QueuedOffice(_) => true,
            })
    }

    pub(super) fn add(&mut self, name: String, path: Option<PathBuf>, doc: Option<DocId>) -> usize {
        let source = self.next_source;
        self.next_source += 1;
        self.sources.insert(
            source,
            Source {
                name,
                path,
                doc,
                status: SourceStatus::Loading,
            },
        );
        self.items.push(Item {
            source,
            pages: Pages::File(Vec::new()),
        });
        source
    }

    pub(super) fn install(&mut self, source: usize, result: Result<SourceStatus>) {
        let Some(entry) = self.sources.get_mut(&source) else {
            return;
        };
        entry.status = match result {
            Ok(status) => {
                if let SourceStatus::Ready(ready) = &status
                    && let Some(item) = self.items.iter_mut().find(|item| item.source == source)
                {
                    item.pages = Pages::File((0..ready.render.sizes.len()).collect());
                }
                status
            }
            Err(error) => SourceStatus::Failed(SourceFailure {
                message: format!("{error:#}"),
                unsupported_extension: None,
            }),
        };
    }

    pub(super) fn drag_source(&self) -> Option<usize> {
        match self.drag {
            CombineDrag::Dragging { source, .. } => Some(source),
            CombineDrag::Idle | CombineDrag::Settling(_) => None,
        }
    }

    pub(super) fn drop_target(&self) -> Option<DropPosition> {
        match self.drag {
            CombineDrag::Dragging { target, .. } => target,
            CombineDrag::Idle | CombineDrag::Settling(_) => None,
        }
    }

    pub(super) fn set_drop_target(&mut self, drop: Option<DropPosition>) {
        if let CombineDrag::Dragging { target, .. } = &mut self.drag {
            *target = drop;
        }
    }

    pub(super) fn reset_drag(&mut self) {
        self.drag = CombineDrag::Idle;
    }

    pub(super) fn reorder(&self) -> Option<&CombineReorder> {
        match &self.drag {
            CombineDrag::Settling(reorder) => Some(reorder),
            CombineDrag::Idle | CombineDrag::Dragging { .. } => None,
        }
    }

    pub(super) fn clear_drag(&mut self) -> bool {
        if matches!(self.drag, CombineDrag::Dragging { .. }) {
            self.drag = CombineDrag::Idle;
            true
        } else {
            false
        }
    }

    pub(super) fn overlay(&self) -> Option<Overlay> {
        match &self.overlay_state {
            OverlayState::Closed => None,
            OverlayState::Open { kind, .. } => Some(*kind),
        }
    }

    pub(super) fn show_overlay(&mut self, kind: Overlay, focus: Option<FocusHandle>) {
        match &mut self.overlay_state {
            OverlayState::Closed => {
                self.overlay_state = OverlayState::Open {
                    kind,
                    return_focus: focus,
                }
            }
            OverlayState::Open { kind: current, .. } => *current = kind,
        }
    }

    pub(super) fn take_overlay(&mut self) -> Option<(Overlay, Option<FocusHandle>)> {
        match std::mem::replace(&mut self.overlay_state, OverlayState::Closed) {
            OverlayState::Closed => None,
            OverlayState::Open { kind, return_focus } => Some((kind, return_focus)),
        }
    }

    pub(super) fn move_item(&mut self, from: usize, boundary: usize) -> Option<usize> {
        self.clear_drag();
        if from >= self.items.len() || boundary > self.items.len() {
            return None;
        }
        self.drag = CombineDrag::Idle;
        let to = boundary - usize::from(boundary > from);
        if from != to {
            let item = self.items.remove(from);
            self.items.insert(to, item);
        }
        self.selected = Some(to);
        self.error = None;
        (from != to).then_some(to)
    }

    pub(super) fn toggle_pages(&mut self, index: usize) {
        if let Some(selected) = sources::toggle_pages(&mut self.items, index) {
            self.clear_drag();
            self.drag = CombineDrag::Idle;
            self.selected = Some(selected);
        }
    }

    pub(super) fn can_toggle(&self, index: usize) -> bool {
        sources::can_toggle(&self.items, index)
    }

    pub(super) fn remove(&mut self, index: usize, cx: &mut App) {
        if index >= self.items.len() {
            return;
        }
        self.clear_drag();
        self.drag = CombineDrag::Idle;
        let source = self.items.remove(index).source;
        if !self.items.iter().any(|item| item.source == source) {
            self.sources.remove(&source);
            self.retain_images(|key| key.source != source, cx);
        }
        self.selected = self.items.len().checked_sub(1).map(|last| index.min(last));
        self.error = None;
    }

    pub(super) fn retain_images(
        &mut self,
        mut predicate: impl FnMut(&PreviewKey) -> bool,
        cx: &mut App,
    ) {
        for (_, image) in self.images.extract_if(|key, _| !predicate(key)) {
            if let Some(image) = image {
                cx.drop_image(image, None);
            }
        }
    }

    pub(super) fn refresh_presented_preview(&mut self) {
        let Some(Overlay::Preview(requested)) = self.overlay() else {
            self.presented_preview = None;
            return;
        };
        if self.images.contains_key(&requested) {
            self.presented_preview = Some(requested);
        } else if self
            .presented_preview
            .is_none_or(|shown| shown.source != requested.source)
        {
            let thumbnail = PreviewKey {
                size: PreviewSize::Thumbnail,
                ..requested
            };
            self.presented_preview = self
                .images
                .get(&thumbnail)
                .is_some_and(Option::is_some)
                .then_some(thumbnail);
        }
    }

    pub(super) fn detail_preview_keys(&self) -> Vec<PreviewKey> {
        let Some(Overlay::Preview(requested)) = self.overlay() else {
            return Vec::new();
        };
        let Some(SourceStatus::Ready(ready)) = self
            .sources
            .get(&requested.source)
            .map(|source| &source.status)
        else {
            return Vec::new();
        };
        let (previous, next) = requested.neighbors(ready.render.sizes.len());
        let mut keys = vec![requested];
        keys.extend([next, previous].into_iter().flatten());
        keys
    }

    pub(super) fn merge_plan(&self) -> Result<MergePlan> {
        MergePlan::build(&self.sources, &self.items, self.options)
    }
}
