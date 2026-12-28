use super::*;
use crate::ui::{btn, button, control, rule};
use ::ui::surface::SurfaceExt as _;
use gpui_base::{Positioner, Scrollbar, ScrollbarMode};
use skaf_pdf_engine::{Markup, Shape, Style};

mod focus;
mod organizer;
mod page_controls;
mod page_view;
mod paint;
mod paper;
pub(super) use focus::FocusMode;
pub(super) use paper::page_stage;
use paper::{page_gutter, page_scale};
mod notes;
mod page_drag;
mod reading;
mod thumbnail;
mod toolbar_visibility;
pub(crate) use page_drag::paper as thumbnail_paper;
pub(super) use page_drag::{
    DRAG_SOURCE_OPACITY, DragPage, GridReorder, Preview as PageDragPreview, ReorderMotion,
};
pub(crate) use reading::{PageList, PageStack};
pub(crate) use thumbnail::Thumbnail;

pub const THUMB: f32 = 174.;
const GRID_ROW: f32 = 225.;
const GRID_COL: f32 = 178.;
const THUMB_LABEL_GAP: Pixels = px(6.);
const THUMB_LABEL_HEIGHT: Pixels = px(16.);
pub(super) const PAGE_TOOLBAR_CLEARANCE: Pixels = px(64.);
const PAGE_TOOLBAR_EDGE: Pixels = Scrollbar::width();
const PAGE_GUTTER: Size<Pixels> = Size {
    width: px(22.),
    height: px(15.),
};

#[derive(Clone, Copy)]
pub(super) struct PaintedPage {
    number: usize,
    bounds: Bounds<Pixels>,
}

pub(super) struct CanvasLayout {
    pub viewport: Size<Pixels>,
    pub target: Size<Pixels>,
    pub chrome: f32,
}

#[derive(Default)]
pub(super) struct PageToolbar {
    auto_hide: Option<toolbar_visibility::AutoHide>,
    focus_position: Option<Point<Pixels>>,
    pub(crate) position: Option<Point<Pixels>>,
    grab: Point<Pixels>,
    clearance: Option<Pixels>,
    pub(super) zoom_input: Option<Entity<InputState>>,
}

struct PageToolbarDrag;

impl Render for PageToolbarDrag {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
    }
}

#[derive(Default)]
pub struct Wheel {
    last: Option<Instant>,
    distance: f32,
    turned: bool,
}

impl Wheel {
    fn turn(&mut self, event: &ScrollEvent) -> i32 {
        let delta = event.delta.pixel_delta(px(48.));
        if delta.y.abs() <= delta.x.abs() {
            return 0;
        }
        if self
            .last
            .is_none_or(|last| last.elapsed() > Duration::from_millis(170))
            || event.touch_phase == TouchPhase::Started
            || self.distance.signum() != f32::from(delta.y).signum()
        {
            self.distance = 0.;
            self.turned = false;
        }
        self.last = Some(Instant::now());
        self.distance += f32::from(delta.y);
        if !self.turned && self.distance.abs() >= 38. {
            self.turned = true;
            return if self.distance < 0. { 1 } else { -1 };
        }
        0
    }
}

/// Transient marks are in PDF view coordinates so they stay aligned during zoom.
/// The same painter is used while dragging and while a committed edit is rendering.
#[derive(Clone)]
pub(super) enum Mark {
    Path(Rc<[[f32; 2]]>, Style),
    Rectangle(content::handles::BoxFrame, markup::Corners, Style),
    Text(Tool, Rc<[[f32; 4]]>, Style, skaf_pdf_engine::UnderlineStyle),
}

impl Editor {
    pub(crate) fn reveal_grid_page(&self, page: usize) {
        let bounds = self.grid_scroll.bounds();
        let cols = ((f32::from(bounds.size.width) - 28.) / GRID_COL)
            .floor()
            .max(1.) as usize;
        let height = f32::from(bounds.size.height).max(GRID_ROW);
        let top = (page / cols) as f32 * GRID_ROW + 16.;
        let offset = -f32::from(self.grid_scroll.offset().y);
        let scroll = offset.clamp((top + GRID_ROW - height).max(0.), top);
        self.grid_scroll.set_offset(point(px(0.), px(-scroll)));
    }

    pub fn visible_thumbs(&self, width: f32, height: f32, grid: bool) -> Range<usize> {
        let (scroll, step, cols) = if grid {
            (
                &self.grid_scroll,
                GRID_ROW,
                ((width - 28.) / GRID_COL).floor().max(1.) as usize,
            )
        } else {
            (&self.nav_scroll, THUMB, 1)
        };
        let top = (-f32::from(scroll.offset().y) / step).floor().max(0.) as usize;
        let first = top.saturating_sub(2) * cols;
        let end = (top + (height / step).ceil() as usize + 2) * cols;
        first.min(self.count())..end.min(self.count())
    }

    pub fn update_canvas(
        &mut self,
        id: DocId,
        layout: CanvasLayout,
        left: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !cx.has_active_drag() {
            self.dragging_page = None;
        }
        let CanvasLayout {
            viewport,
            target,
            chrome,
        } = layout;
        let clearance = PAGE_TOOLBAR_CLEARANCE * chrome;
        let old_clearance = self.page_toolbar.clearance.replace(clearance);
        let stacked = self.continuous() && !self.grid;
        let zoom = self.tabs.get(&id).map(|v| v.zoom).unwrap_or_default();
        // Animate layout only. The preview worker always renders at the destination scale.
        let Some(p) = self
            .session
            .get(id)
            .and_then(|doc| doc.info.pages.get(self.page()))
        else {
            return;
        };
        let destination = page_scale(zoom, viewport, clearance, [p.width, p.height]);
        let scale = motion::page_zoom(
            "pdf-page-zoom",
            destination,
            self.animate_zoom && !self.grid,
            window,
            cx,
        );
        let frame_zoom = if scale == destination {
            zoom
        } else {
            Zoom::Scale(scale)
        };
        if stacked {
            self.update_page_stack(viewport, frame_zoom, window, cx);
        }
        // Preview requests and rendered tiles must use this frame's scroll position.
        self.update_page_list_scroll(left, window, cx);
        if self.grid {
            self.painted_page.set(None);
        }
        self.prepare_content_targets(cx);
        let page = self.page();
        // Leave a partial number alone while typing. On blur, follow the document again.
        let input = self.page_input.read(cx);
        if !input.has_selection_focus(window, cx) {
            let number = (page + 1).to_string();
            if input.value().as_str() != number {
                self.page_input
                    .update(cx, |field, cx| field.set_value(number, window, cx));
            }
        }
        let Some(doc) = self.session.get(id) else {
            return;
        };
        let Some(p) = doc.info.pages.get(page) else {
            return;
        };
        let target_clearance = if self.focus_mode.is_some() {
            px(0.)
        } else {
            PAGE_TOOLBAR_CLEARANCE
        };
        let target_scale = |n: usize| {
            let page = &doc.info.pages[n];
            page_scale(zoom, target, target_clearance, [page.width, page.height])
        };
        if !stacked
            && !self.grid
            && let Some(old_clearance) = old_clearance
                .filter(|old| *old != clearance || (self.animate_zoom && self.scale != scale))
        {
            let paper = size(px(p.width), px(p.height));
            self.anchor_single_page(paper, viewport, scale, old_clearance, clearance);
        }
        let range = if self.grid || left && !self.bookmarks {
            self.visible_thumbs(target.width.into(), viewport.height.into(), self.grid)
        } else {
            0..0
        };
        let backing = if self.grid {
            0.
        } else {
            window.scale_factor().max(1.5)
        };
        let (scale, view, neighbors) = if let Some(stacked) = stacked
            .then(|| self.stacked_view(page, backing, target_scale))
            .flatten()
        {
            (stacked.scale, stacked.page, stacked.neighbors)
        } else {
            (
                scale,
                preview::PageView::new(
                    page,
                    [p.width, p.height],
                    [target.width.into(), target.height.into()],
                    self.canvas_scroll.offset(),
                    target_scale(page),
                    backing,
                    target_clearance,
                ),
                Vec::new(),
            )
        };
        self.scale = scale;
        let export_thumbs = self.export_thumbnail_pages(id, cx);
        self.preview.update(
            doc,
            view,
            self.markup.corner_draft(doc, page),
            preview::RenderScope {
                thumbs: range,
                export_thumbs,
                neighbors,
            },
            window,
            cx,
        );
        self.expire_picture_drag(cx);
        if self.preview.main_ready(page) || self.preview.error().is_some() {
            self.markup.clear_move_preview(cx);
        }
        self.preview
            .retain_highlights(page, &self.markup.style(Tool::Highlight), cx);
    }

    pub(crate) fn reveal_page_rect(&self, rect: [f64; 4], gutter: Pixels) {
        let [left, top, right, bottom] = rect.map(|value| px(value as f32 * self.scale));
        let page = self.page_bounds.get();
        let scroll = &self.canvas_scroll;
        let bounds = scroll.bounds();
        let x = (bounds.origin.x + gutter - page.origin.x - left).max(px(0.))
            + (bounds.right() - gutter - page.origin.x - right).min(px(0.));
        let y = (bounds.origin.y + gutter - page.origin.y - top).max(px(0.))
            + (bounds.bottom() - gutter - page.origin.y - bottom).min(px(0.));
        if x != px(0.) || y != px(0.) {
            scroll.set_offset(scroll.offset() + point(x, y));
        }
    }

    pub(super) fn position(&self, p: Point<Pixels>) -> [f32; 2] {
        let b = self.page_bounds.get();
        let local = p - b.origin;
        [
            f32::from(local.x).clamp(0., f32::from(b.size.width)) / self.scale,
            f32::from(local.y).clamp(0., f32::from(b.size.height)) / self.scale,
        ]
    }

    fn rectangle_point(&self, at: [f32; 2]) -> [f32; 2] {
        let Some(info) = self.doc().and_then(|doc| doc.info.pages.get(self.page())) else {
            return at;
        };
        self.prefs
            .alignment
            .snap([info.width.into(), info.height.into()], self.scale)
            .point(at.map(f64::from))
            .map(|value| value as f32)
    }

    fn mouse_down(&mut self, ev: &MouseDownEvent, w: &mut Window, cx: &mut Context<Self>) {
        if self.comment.is_some() {
            return;
        }
        if self.in_studio() {
            self.studio_down(ev, w, cx);
            return;
        }
        if !self.finish_inline_field(w, cx)
            || self.component_mouse_down(ev, w, cx)
            || self.content_mouse_down(ev, w, cx)
        {
            return;
        }
        w.prevent_default();
        self.finish_pending_markup(w, cx);
        w.focus(&self.focus, cx);
        self.selected_text = None;
        if self.tool == Tool::Select && self.begin_move(ev, w, cx) {
            return;
        }
        let start = self.position(ev.position);
        let page = self.page();
        let Some(doc) = self.doc() else { return };
        let user = doc.info.pages[page].view_to_user(start[0], start[1]);
        match self.tool {
            Tool::Highlight | Tool::Underline
                if self
                    .preview
                    .text(page)
                    .is_some_and(|text| text.glyphs.is_empty()) =>
            {
                self.message(
                    "No selectable text here. Use Draw for scans, or run OCR on a copy.",
                    cx,
                );
                return;
            }
            Tool::QrCode => {
                self.start_qr(start, w, cx);
                return;
            }
            Tool::Note => {
                self.start_note(start, w, cx);
                return;
            }
            Tool::Select => {
                if ev.click_count == 2
                    && !ev.modifiers.alt
                    && let Some(target) = self.text_comment_at(user)
                {
                    self.dispatch(Command::EditComment(target), w, cx);
                    return;
                }
                if let Some(target) = doc.info.links.iter().find_map(|l| {
                    if l.page == page
                        && l.contains(user[0], user[1])
                        && let skaf_pdf_engine::render::LinkTarget::Page(target, _) = l.target
                    {
                        Some(target)
                    } else {
                        None
                    }
                }) {
                    self.goto(target, cx);
                    return;
                }
                if let Some(idx) = self.form_hit(page, user.map(f64::from)) {
                    self.activate_page_field(idx, user.map(f64::from), w, cx);
                    return;
                }
                if ev.click_count >= 2
                    && let Some(text) = self.preview.text(page)
                    && let Some(g) = text.nearest(start[0], start[1])
                    && let Some((a, b)) = text.word_at(g)
                {
                    self.selected_text = Some(a..b);
                    cx.notify();
                    return;
                }
            }
            _ => (),
        }
        if matches!(
            self.tool,
            Tool::Pen | Tool::Box | Tool::Sign | Tool::Highlight | Tool::Underline
        ) {
            self.clear_notice();
        }
        let start = if self.tool == Tool::Box {
            self.rectangle_point(start)
        } else {
            start
        };
        self.gesture = Some(Gesture {
            start,
            last: ev.position,
            points: vec![start],
        });
        cx.notify();
    }

    fn mouse_move(&mut self, ev: &MouseMoveEvent, w: &mut Window, cx: &mut Context<Self>) {
        if self.in_studio() {
            self.studio_move(ev.position, cx);
            return;
        }
        if self.update_qr_drag(ev.position, ev.modifiers.shift, false, w, cx)
            || self.component_mouse_move(ev, cx)
            || self.track_move(ev, cx)
            || self.content_mouse_move(ev, w, cx)
        {
            return;
        }
        let Some(gesture) = self.gesture.as_ref() else {
            return;
        };
        let (start, last) = (gesture.start, gesture.last);
        let at = self.position(ev.position);
        match self.tool {
            Tool::Select | Tool::Highlight | Tool::Underline => {
                if let Some(text) = self.preview.text(self.page())
                    && let Some(i) = text.nearest(start[0], start[1])
                    && let Some(j) = text.nearest(at[0], at[1])
                {
                    self.selected_text = Some(i.min(j)..i.max(j) + 1);
                }
            }
            Tool::Pen | Tool::Box | Tool::Sign => {
                let at = if self.tool == Tool::Box {
                    self.rectangle_point(at)
                } else {
                    at
                };
                if let Some(g) = self.gesture.as_mut() {
                    g.points.push(at);
                }
            }
            Tool::Pan => {
                self.canvas_scroll
                    .set_offset(self.canvas_scroll.offset() + ev.position - last);
                if let Some(g) = self.gesture.as_mut() {
                    g.last = ev.position;
                }
            }
            _ => (),
        }
        cx.notify();
    }

    fn mouse_up(&mut self, ev: &MouseUpEvent, w: &mut Window, cx: &mut Context<Self>) {
        if self.in_studio() {
            self.studio_up(ev, w, cx);
            return;
        }
        if self.update_qr_drag(ev.position, ev.modifiers.shift, true, w, cx)
            || self.component_mouse_up(ev, w, cx)
            || self.finish_move(ev, w, cx)
            || self.content_mouse_up(ev, w, cx)
        {
            return;
        }
        let Some(mut g) = self.gesture.take() else {
            return;
        };
        if self.continuous() {
            cx.notify();
        }
        let page = self.page();
        let Some(info) = self.doc().and_then(|d| d.info.pages.get(page)) else {
            return;
        };
        let user = |[x, y]: [f32; 2]| info.view_to_user(x, y).map(f64::from);
        let style = self.markup.style(self.tool);
        let (shape, mark) = match self.tool {
            Tool::Pen | Tool::Sign if g.points.len() > 1 => {
                let strokes = vec![g.points.iter().copied().map(user).collect()];
                let shape = if self.tool == Tool::Sign {
                    Shape::Signature { strokes }
                } else {
                    Shape::Ink { strokes }
                };
                (shape, Mark::Path(g.points.into(), style))
            }
            Tool::Box if g.points.len() > 1 => {
                if self.prefs.alignment.snap_grid || self.prefs.alignment.snap_page {
                    let end = self.rectangle_point(self.position(ev.position));
                    if end[0] == g.start[0] || end[1] == g.start[1] {
                        cx.notify();
                        return;
                    }
                    if let Some(last) = g.points.last_mut() {
                        *last = end;
                    }
                }
                let [x, y] = user(g.start);
                let [a, b] = user(g.points[g.points.len() - 1]);
                (
                    Shape::Rectangle {
                        rect: [x.min(a), y.min(b), x.max(a), y.max(b)],
                    },
                    Mark::drawing(self.tool, &g.points, &self.markup),
                )
            }
            Tool::Highlight | Tool::Underline => {
                let Some(text) = self.preview.text(page) else {
                    return;
                };
                let Some(range) = self.selected_text.clone() else {
                    return;
                };
                let rects = text.line_rects(range);
                let quads = rects
                    .iter()
                    .copied()
                    .map(|[x, y, r, b]| {
                        let [x1, y1] = user([x, y]);
                        let [x2, y2] = user([r, y]);
                        let [x3, y3] = user([x, b]);
                        let [x4, y4] = user([r, b]);
                        [x1, y1, x2, y2, x3, y3, x4, y4]
                    })
                    .collect();
                (
                    Shape::TextMarkup {
                        kind: if self.tool == Tool::Highlight {
                            Markup::Highlight
                        } else {
                            Markup::Underline
                        },
                        quads,
                    },
                    Mark::text(self.tool, rects.into(), &self.markup),
                )
            }
            _ => return,
        };
        let contents = if self.tool == Tool::Sign {
            "Drawn signature (editable ink)".into()
        } else {
            String::new()
        };
        if let Err(e) = self.annotate(shape, contents, Some(mark), cx) {
            self.notice_error(e, cx);
        }
        cx.notify();
    }
}
