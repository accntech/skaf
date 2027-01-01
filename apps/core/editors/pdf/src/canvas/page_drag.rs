use super::*;

const SETTLE: Duration = Duration::from_millis(180);

#[derive(Clone, Copy)]
pub(crate) struct DragPage {
    doc: DocId,
    revision: u64,
    pub source: usize,
}

impl DragPage {
    pub fn new(doc: &Document, source: usize) -> Self {
        Self {
            doc: doc.id,
            revision: doc.edit_generation(),
            source,
        }
    }

    fn can_drop_on(self, target: Self) -> bool {
        self.doc == target.doc && self.revision == target.revision && self.source != target.source
    }
}

pub(super) fn drop_marker(target: DragPage, colors: Colors) -> Div {
    div()
        // The marker needs its own hitbox for GPUI to evaluate drag styling.
        .group("page-drop-marker")
        .absolute()
        .bottom(px(6.))
        .w(px(26.))
        .h(px(2.))
        .rounded_full()
        .can_drop(move |data, _, _| {
            data.downcast_ref::<DragPage>()
                .is_some_and(|drag| drag.can_drop_on(target))
        })
        .group_drag_over::<DragPage>(::ui::surface::GROUP, |s| s.bg(colors.accent))
}

pub(crate) struct Preview {
    size: Size<Pixels>,
    center: Point<Pixels>,
    grab: Point<Pixels>,
    image: Option<Arc<RenderImage>>,
    count: usize,
    colors: Colors,
}

impl Preview {
    pub fn new(
        size: Size<Pixels>,
        center: Point<Pixels>,
        grab: Point<Pixels>,
        image: Option<Arc<RenderImage>>,
        count: usize,
        colors: Colors,
    ) -> Self {
        Self {
            size,
            center,
            grab,
            image,
            count,
            colors,
        }
    }
}

impl Render for Preview {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let Self {
            size,
            center,
            grab,
            ref image,
            count,
            colors,
        } = *self;
        let image = image.clone();
        div()
            .size(px(1.))
            .with_animation("page-pickup", motion::enter(130), move |root, t| {
                let scale = 1. - 0.27 * t;
                // GPUI positions the overlay at the source cell's origin. Keep
                // the spot that was picked up under the pointer as the paper shrinks.
                let half = point(size.width / 2., size.height / 2.);
                let origin = grab + (center - half - grab) * scale;
                root.child(
                    thumbnail_paper(
                        gpui::size(size.width * scale, size.height * scale),
                        image.clone(),
                    )
                    .absolute()
                    .left(origin.x)
                    .top(origin.y)
                    .shadow_md()
                    .when(count > 1, |s| {
                        s.child(
                            div()
                                .absolute()
                                .right(px(-7.))
                                .bottom(px(-7.))
                                .px(px(6.))
                                .py(px(2.))
                                .squircle(px(6.), colors.accent)
                                .text_color(colors.bg)
                                .text_size(px(11.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .child(count.to_string()),
                        )
                    }),
                )
            })
    }
}

pub(crate) struct ReorderMotion(Instant);

impl ReorderMotion {
    pub fn new(cx: &App) -> Self {
        Self(cx.background_executor().now())
    }

    pub fn progress(&self, window: &Window, cx: &App) -> Option<f32> {
        let elapsed = self.active_elapsed(cx)?;
        window.request_animation_frame();
        Some(motion::ease_out(
            elapsed.as_secs_f32() / SETTLE.as_secs_f32(),
        ))
    }

    fn active_elapsed(&self, cx: &App) -> Option<Duration> {
        let elapsed = cx
            .background_executor()
            .now()
            .saturating_duration_since(self.0);
        (!cx.reduce_motion() && elapsed < SETTLE).then_some(elapsed)
    }

    pub fn tile(
        old: usize,
        new: usize,
        moved: bool,
        adjacent_pitch: Option<Point<Pixels>>,
        t: f32,
    ) -> Option<(Point<Pixels>, f32)> {
        if old == new {
            return None;
        }
        let remaining = 1. - t;
        if !moved
            && old.abs_diff(new) == 1
            && let Some(pitch) = adjacent_pitch
        {
            let direction = if old < new { -1. } else { 1. };
            Some((pitch * (direction * remaining), 1.))
        } else {
            // Let a moved tile or row wrap settle locally at its destination.
            Some((point(px(0.), px(8. * remaining)), 0.75 + 0.25 * t))
        }
    }
}

pub(crate) struct GridReorder {
    doc: DocId,
    revision: u64,
    motion: ReorderMotion,
    order: Vec<usize>,
    moved: Range<usize>,
}

impl GridReorder {
    fn applies_to(&self, doc: &Document) -> bool {
        self.doc == doc.id && self.revision == doc.edit_generation()
    }

    pub fn progress(&self, doc: &Document, window: &Window, cx: &App) -> Option<f32> {
        if !self.applies_to(doc) {
            return None;
        }
        self.motion.progress(window, cx)
    }

    pub fn thumbnail(&self, page: usize, cols: usize, t: f32) -> Option<(Point<Pixels>, f32)> {
        let old = *self.order.get(page)?;
        let pitch = (old / cols == page / cols).then_some(point(px(GRID_COL), px(0.)));
        ReorderMotion::tile(old, page, self.moved.contains(&page), pitch, t)
    }
}

#[derive(Default)]
pub(crate) enum PageReorder {
    #[default]
    Idle,
    Dragging(DragPage),
    Settling(GridReorder),
}

impl PageReorder {
    pub(super) fn dragging(&self) -> Option<DragPage> {
        match self {
            Self::Dragging(page) => Some(*page),
            _ => None,
        }
    }

    pub(super) fn settling(&self) -> Option<&GridReorder> {
        match self {
            Self::Settling(reorder) => Some(reorder),
            _ => None,
        }
    }

    pub(super) fn refresh(&mut self, doc: Option<&Document>, cx: &App) {
        let active = match self {
            Self::Idle => true,
            Self::Dragging(drag) => {
                cx.has_active_drag()
                    && doc.is_some_and(|doc| {
                        doc.id == drag.doc && doc.edit_generation() == drag.revision
                    })
            }
            Self::Settling(reorder) => {
                doc.is_some_and(|doc| reorder.applies_to(doc))
                    && reorder.motion.active_elapsed(cx).is_some()
            }
        };
        if !active {
            *self = Self::Idle;
        }
    }
}

impl Editor {
    pub(super) fn drop_page(
        &mut self,
        drag: DragPage,
        target: usize,
        grid: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(doc) = self.doc() else { return };
        if !drag.can_drop_on(DragPage::new(doc, target))
            || self.content.is_editing()
            || self.dialog.is_some()
        {
            return;
        }
        let pages = if self.selection.contains(&drag.source) {
            self.selection.iter().copied().collect::<Vec<_>>()
        } else {
            vec![drag.source]
        };
        let len = pages.len();
        let to = target.min(self.count() - len);
        self.page_reorder = PageReorder::Idle;
        match self.move_pages(pages, to, cx) {
            Ok(order) if grid && !cx.reduce_motion() => {
                if let Some(doc) = self.doc() {
                    self.page_reorder = PageReorder::Settling(GridReorder {
                        doc: doc.id,
                        revision: doc.edit_generation(),
                        motion: ReorderMotion::new(cx),
                        order,
                        moved: to..to + len,
                    });
                }
            }
            Ok(_) => {}
            Err(err) => self.notice_error(err, cx),
        }
        if grid {
            self.sync_organizer_range(window, cx);
        }
    }
}
