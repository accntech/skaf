//! Sheet geometry in the scroll container's coordinate system.
use desktop_shell::{
    motion::{self, PageJump},
    workspace::{View, Zoom},
};
use gpui::{App, Bounds, Edges, Pixels, Point, ScrollHandle, Size, Window, point, px, size};
use skaf_docs::layout::{DocLayout, hit::Caret};
use std::sync::Weak;
use std::{ops::Range, sync::Arc};

pub const RULER_GUTTER: f32 = 20.;
const GAP: Pixels = px(18.);

pub enum Reveal {
    Page(PageJump),
    Caret,
    Zoom {
        page: usize,
        viewport_point: Point<Pixels>,
        page_point: Point<Pixels>,
    },
}

#[derive(Default)]
pub(crate) enum ThumbnailMotion {
    #[default]
    Settled,
    Jumping {
        jump: PageJump,
        last_offset: Point<Pixels>,
    },
}

#[derive(Default)]
enum ZoomMotion {
    #[default]
    Direct,
    Animating,
}

#[derive(Default)]
pub struct PageStack {
    layout: Weak<DocLayout>,
    viewport: Size<Pixels>,
    largest: Size<f32>,
    single: Option<usize>,
    pub size: Size<Pixels>,
    // Each row contains the paper plus any space the active crop needs outside it.
    sheets: Vec<Bounds<Pixels>>,
    crop: Option<(usize, Edges<f32>)>,
    pub scale: f32,
    rulers: bool,
    last_top: Pixels,
    pub thumbnail: Option<usize>,
    pub(crate) thumbnail_motion: ThumbnailMotion,
}

impl PageStack {
    pub fn set_crop(
        &mut self,
        layout: &DocLayout,
        hit: Option<&skaf_docs::layout::hit::ObjectHit>,
    ) {
        let crop = hit.and_then(|hit| {
            let page = &layout.pages[hit.page];
            let r = hit.bounds();
            let edges = Edges {
                left: (-r.x).max(0.),
                top: (-r.y).max(0.),
                right: (r.right() - page.w).max(0.),
                bottom: (r.bottom() - page.h).max(0.),
            };
            (edges != Edges::default()).then_some((hit.page, edges))
        });
        if self.crop != crop {
            self.crop = crop;
            // Starting or ending a crop need not change the document layout.
            self.layout = Weak::new();
        }
    }

    fn crop_edges(&self, page: usize) -> Edges<f32> {
        self.crop
            .filter(|(i, _)| *i == page)
            .map(|(_, edges)| edges)
            .unwrap_or_default()
    }

    fn row_size(&self, page: usize, sheet: &skaf_docs::layout::Page) -> Size<f32> {
        let edges = self.crop_edges(page);
        size(
            sheet.w + edges.left + edges.right,
            sheet.h + edges.top + edges.bottom,
        )
    }

    fn inset(rulers: bool) -> Pixels {
        if rulers { px(RULER_GUTTER + 8.) } else { GAP }
    }

    pub fn destination(
        &self,
        viewport: Size<Pixels>,
        zoom: Zoom,
        rulers: bool,
        continuous: bool,
    ) -> f32 {
        let fit = f32::from(viewport.width - Self::inset(rulers) * 2.) / self.largest.width;
        match zoom {
            Zoom::Fit if !continuous => {
                fit.min(f32::from(viewport.height - GAP * 2.) / self.largest.height)
            }
            Zoom::Fit | Zoom::Width => fit,
            Zoom::Scale(ratio) => ratio * 4. / 3.,
        }
        .clamp(0.08, 8.)
    }

    fn reflow(
        &mut self,
        pages: &[skaf_docs::layout::Page],
        viewport: Size<Pixels>,
        scale: f32,
        single: Option<usize>,
        rulers: bool,
    ) {
        self.rulers = rulers;
        self.scale = scale;
        self.viewport = viewport;
        self.single = single;
        self.size.width = viewport
            .width
            .max(px(self.largest.width * scale) + Self::inset(rulers) * 2.);
        let mut top = GAP;
        self.sheets.clear();
        for (i, sheet) in pages.iter().enumerate() {
            let row = self.row_size(i + single.unwrap_or(0), sheet);
            let row = size(px(row.width * scale), px(row.height * scale));
            let left = (self.size.width - row.width) / 2.;
            self.sheets.push(Bounds::new(point(left, top), row));
            top += row.height + GAP;
        }
        self.size.height = top.max(viewport.height);
        if top < viewport.height {
            for sheet in &mut self.sheets {
                sheet.origin.y += (viewport.height - top) / 2.;
            }
        }
    }

    pub fn sheet(&self, page: usize) -> Bounds<Pixels> {
        let row = self.sheets[page - self.single.unwrap_or(0)];
        let edges = self.crop_edges(page);
        row.extend(Edges {
            left: px(-edges.left * self.scale),
            top: px(-edges.top * self.scale),
            right: px(-edges.right * self.scale),
            bottom: px(-edges.bottom * self.scale),
        })
    }

    fn current(&self, top: Pixels) -> usize {
        if let Some(page) = self.single {
            return page;
        }
        if top <= px(0.) {
            return 0;
        }
        if top >= self.size.height - self.viewport.height - px(0.5) {
            return self.sheets.len() - 1;
        }
        self.page_at(top + self.viewport.height / 2.)
    }

    pub fn page_at(&self, y: Pixels) -> usize {
        if let Some(page) = self.single {
            return page;
        }
        self.sheets
            .partition_point(|paper| paper.bottom() + GAP / 2. <= y)
            .min(self.sheets.len() - 1)
    }

    pub fn visible(&self) -> Range<usize> {
        if let Some(page) = self.single {
            return page..page + 1;
        }
        // Keep the next sheet mounted before a wheel frame crosses the gap.
        let overscan = (self.viewport.height / 5.).max(GAP);
        let start = self
            .sheets
            .partition_point(|paper| paper.bottom() < self.last_top - overscan);
        let end = self.sheets.partition_point(|paper| {
            paper.top() <= self.last_top + self.viewport.height + overscan
        });
        start..end
    }

    /// Visible vertical span on `page` in page points (`0.0..=sheet_height`).
    pub fn visible_vertical(&self, page: usize, sheet_height: f32) -> Range<f32> {
        let sheet = self.sheet(page);
        let top = (f32::from(self.last_top - sheet.top()) / self.scale).clamp(0., sheet_height);
        let bottom = (f32::from(self.last_top + self.viewport.height - sheet.top()) / self.scale)
            .clamp(top, sheet_height);
        top..bottom
    }
}

/// All viewport state travels with the document, including in-flight jumps.
#[derive(Default)]
pub struct Viewport {
    pub view: View,
    pub stack: PageStack,
    zoom_motion: ZoomMotion,
    pub rulers: bool,
    pub scroll: ScrollHandle,
    pub caret_in_stack: Option<Bounds<Pixels>>,
    pub reveal: Option<Reveal>,
}

impl Viewport {
    pub(crate) fn new(view: View, reveal: Option<Reveal>) -> Self {
        Self {
            view,
            rulers: true,
            reveal,
            ..Self::default()
        }
    }

    pub fn zoom_percent(&self) -> f32 {
        self.stack.scale * 75.
    }

    pub fn zoom_target(&self) -> f32 {
        match self.view.zoom {
            Zoom::Scale(ratio) => ratio,
            Zoom::Fit | Zoom::Width => self.stack.scale * 0.75,
        }
    }

    pub fn is_zooming(&self) -> bool {
        matches!(self.zoom_motion, ZoomMotion::Animating)
    }

    pub fn set_zoom(&mut self, zoom: Zoom) {
        self.zoom_motion = if matches!(zoom, Zoom::Scale(_)) {
            ZoomMotion::Animating
        } else {
            ZoomMotion::Direct
        };
        self.view.zoom = zoom;
    }

    pub fn zoom_at(&mut self, position: Point<Pixels>, factor: f32) {
        self.interrupt_jump();
        // Direct manipulation follows the pointer immediately, even mid-animation.
        let ratio = if self.is_zooming() {
            self.stack.scale * 0.75
        } else {
            self.zoom_target()
        };
        self.zoom_motion = ZoomMotion::Direct;
        self.view.zoom = Zoom::Scale((ratio * factor).clamp(0.12, 6.));
        // Page gaps and centering margins don't scale with the paper.
        let viewport_point = position - self.scroll.bounds().origin;
        let content = viewport_point - self.scroll.offset();
        let page = self.stack.page_at(content.y);
        self.reveal = Some(Reveal::Zoom {
            page,
            viewport_point,
            page_point: (content - self.stack.sheet(page).origin) / self.stack.scale,
        });
    }

    pub fn reveal_page(&mut self, continuous: bool, cx: &App) {
        let from = self.scroll.offset();
        self.stack.last_top = -from.y;
        self.reveal = Some(Reveal::Page(if continuous {
            PageJump::animated(from, cx)
        } else {
            PageJump::Instant
        }));
    }

    pub fn interrupt_jump(&mut self) {
        if matches!(self.reveal, Some(Reveal::Page(PageJump::Animated { .. }))) {
            self.reveal = None;
            if !self.stack.sheets.is_empty() {
                self.view.page = self.stack.current(-self.scroll.offset().y);
            }
        }
    }

    /// Wheel scrolling changes the reading position, never the editing selection.
    pub fn position_pages(
        &mut self,
        id: usize,
        layout: &Arc<DocLayout>,
        viewport: Size<Pixels>,
        (caret, focus_continuous, continuous_sheet): (Option<Caret>, Option<bool>, bool),
        window: &mut Window,
        cx: &mut App,
    ) -> bool {
        let mut offset = self.scroll.offset();
        let manual = self.stack.last_top != -offset.y;
        if manual {
            self.interrupt_jump();
        }
        let animate_zoom = self.is_zooming();
        let stack = &mut self.stack;
        let scrolling = manual && self.reveal.is_none();
        if scrolling && !stack.sheets.is_empty() {
            self.view.page = stack.current(-offset.y);
        }
        self.view.page = self.view.page.min(layout.pages.len() - 1);
        let single = (!focus_continuous.unwrap_or(self.view.continuous)).then_some(self.view.page);
        let rulers = self.rulers && focus_continuous.is_none();
        let pages = match single {
            Some(i) => &layout.pages[i..=i],
            None => &layout.pages[..],
        };
        let changed = stack.layout.as_ptr() != Arc::as_ptr(layout) || single != stack.single;
        if changed {
            // Use the largest dimensions across sections, independent of which sheet is visible.
            stack.largest =
                pages
                    .iter()
                    .enumerate()
                    .fold(size(1_f32, 1_f32), |largest, (i, sheet)| {
                        let row = stack.row_size(i + single.unwrap_or(0), sheet);
                        size(largest.width.max(row.width), largest.height.max(row.height))
                    });
            stack.layout = Arc::downgrade(layout);
        }
        let destination = stack.destination(viewport, self.view.zoom, rulers, continuous_sheet);
        let scale = motion::page_zoom(
            (id, "word-page-zoom"),
            destination,
            animate_zoom,
            window,
            cx,
        );
        self.zoom_motion = if scale != destination {
            ZoomMotion::Animating
        } else {
            ZoomMotion::Direct
        };
        if changed || stack.viewport != viewport || stack.scale != scale || rulers != stack.rulers {
            let anchor = self
                .view
                .page
                .checked_sub(stack.single.unwrap_or(0))
                .and_then(|i| stack.sheets.get(i))
                .map(|paper| (paper.top() + offset.y, stack.scale));
            stack.reflow(pages, viewport, scale, single, rulers);
            if let Some((screen_y, old_scale)) = anchor {
                // Preserve the visible portion of the active page on resize and zoom.
                let screen_y = if screen_y < px(0.) {
                    screen_y * (stack.scale / old_scale)
                } else {
                    screen_y.min(viewport.height - GAP)
                };
                offset.y = screen_y - stack.sheets[self.view.page - single.unwrap_or(0)].top();
            }
        }
        self.caret_in_stack = caret
            .filter(|k| single.is_none_or(|page| k.page == page))
            .map(|k| {
                let scale = stack.scale;
                Bounds::new(
                    stack.sheet(k.page).origin + point(px(k.x * scale), px(k.top * scale)),
                    size(
                        px((k.width * scale).max(1.5)),
                        px((k.height * scale).max(1.5)),
                    ),
                )
            });
        let zooming = matches!(self.reveal, Some(Reveal::Zoom { .. }));
        match (self.reveal.take(), self.caret_in_stack) {
            (
                Some(Reveal::Zoom {
                    page,
                    viewport_point,
                    page_point,
                }),
                _,
            ) if page < layout.pages.len() && single.is_none_or(|i| i == page) => {
                offset = viewport_point - stack.sheet(page).origin - page_point * stack.scale;
            }
            (Some(Reveal::Page(jump)), _) => {
                let y = (GAP - stack.sheet(self.view.page).top())
                    .clamp(viewport.height - stack.size.height, px(0.));
                let target = point(px(0.), y);
                offset = jump.offset(target, window, cx);
                if offset != target {
                    self.reveal = Some(Reveal::Page(jump));
                }
            }
            (Some(Reveal::Caret), Some(bounds)) => {
                let edge = px(24.);
                offset.x = offset
                    .x
                    .min(viewport.width - bounds.right() - edge)
                    .max(edge - bounds.left());
                offset.y = offset
                    .y
                    .min(viewport.height - bounds.bottom() - edge)
                    .max(edge - bounds.top());
            }
            _ => {}
        }
        offset.x = offset.x.clamp(viewport.width - stack.size.width, px(0.));
        offset.y = offset.y.clamp(viewport.height - stack.size.height, px(0.));
        self.scroll.set_offset(offset);
        stack.last_top = -offset.y;
        if zooming {
            self.view.page = stack.current(stack.last_top);
        }
        scrolling || zooming || self.reveal.is_some()
    }
}
