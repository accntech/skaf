mod stack;
use super::*;
use crate::motion::PageJump;
use gpui_base::{Spring, spring};

const PAGE_GAP: Pixels = px(18.);
const THUMB_SCROLL: Spring = Spring::new(Duration::from_millis(185)).with_epsilon(0.25);

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum PageList {
    Pages,
    Bookmarks,
    Grid,
}

impl PageList {
    fn viewport(self, editor: &Editor) -> (&'static str, &ScrollHandle) {
        match self {
            Self::Pages => ("thumbs", &editor.nav_scroll),
            Self::Bookmarks => ("outline", &editor.bookmark_scroll),
            Self::Grid => ("grid", &editor.grid_scroll),
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
struct StackKey {
    document: DocId,
    generation: u64,
    viewport: Size<Pixels>,
    zoom: Zoom,
    focus: bool,
}

#[derive(Clone, Copy)]
struct Sheet {
    bounds: Bounds<Pixels>,
    scroll_top: Pixels,
    scale: f32,
}

pub(super) struct StackedView {
    pub scale: f32,
    pub page: preview::PageView,
    pub neighbors: Vec<(usize, f32)>,
}

#[derive(Default)]
enum ReadingMotion {
    #[default]
    Manual,
    Keyboard(::ui::ScrollMotion),
    Jump(PageJump),
}

#[derive(Default)]
enum ThumbnailScroll {
    #[default]
    Manual,
    Following {
        expected: Pixels,
    },
}

impl ThumbnailScroll {
    fn take_follow(&mut self, offset: Pixels) -> bool {
        matches!(std::mem::take(self), Self::Following { expected } if expected == offset)
    }
}

#[derive(Default)]
pub(crate) struct PageStack {
    key: Option<StackKey>,
    sheets: Vec<Sheet>,
    height: Pixels,
    width: Pixels,
    visible: Range<usize>,
    last_scroll: Pixels,
    motion: ReadingMotion,
    thumbnail_scroll: ThumbnailScroll,
}

impl Editor {
    pub(crate) fn continuous(&self) -> bool {
        if let Some(mode) = self.focus_mode() {
            return mode.continuous;
        }
        self.pdf_active()
            .and_then(|id| self.workspace.primary.tabs.get(&id))
            .is_some_and(|view| view.continuous)
    }

    fn can_follow_scroll(&self, cx: &App) -> bool {
        !self.studio.dragging()
            && self.gesture.is_none()
            && !self.markup.moving()
            && !self.component_dragging()
            && !self.content.is_editing()
            && !self.markup.draft_changed(cx)
            && self.inline_field.is_none()
            && self.comment.is_none()
    }

    fn activate_scrolled_page(&mut self, page: usize, cx: &mut Context<Self>) {
        if let Some(view) = self
            .pdf_active()
            .and_then(|id| self.workspace.primary.tabs.get_mut(&id))
            && view.select(page)
        {
            self.record_reading_position(cx);
            self.reset_page_selection(page, cx);
            self.page_stack.follow_thumbnail(self.nav_scroll.offset().y);
        }
    }

    pub(crate) fn page_list(
        &self,
        list: PageList,
        content: Div,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        let (id, handle) = list.viewport(self);
        let label = match list {
            PageList::Pages => Some("Pages"),
            PageList::Bookmarks => Some("Bookmarks"),
            PageList::Grid => None,
        };
        let content = content.w_full().flex_none();
        let content = if let Some(label) = label {
            let document = self.pdf_active().map_or(0, |id| id.0 as usize);
            ::ui::tabs::reveal((label, document), content).into_any_element()
        } else {
            content.into_any_element()
        };
        let viewport = col()
            .id(id)
            .when_some(label, |viewport, label| {
                viewport.role(Role::TabPanel).aria_label(label)
            })
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .track_scroll(handle)
            .child(content);
        ::ui::smooth_scroll_with(viewport, handle).on_input(cx.listener(|this, _, _, _| {
            this.page_stack.thumbnail_scroll = ThumbnailScroll::Manual;
        }))
    }

    pub(super) fn update_page_list_scroll(
        &mut self,
        sidebar_visible: bool,
        window: &mut Window,
        cx: &mut App,
    ) {
        let list = if self.grid() {
            PageList::Grid
        } else if self.bookmarks {
            PageList::Bookmarks
        } else {
            PageList::Pages
        };
        // Stop moving drop targets as soon as a drag starts.
        let visible = if self.grid() {
            !cx.has_active_drag()
        } else {
            sidebar_visible
        };
        let following = self
            .page_stack
            .thumbnail_scroll
            .take_follow(self.nav_scroll.offset().y);
        if following && list != PageList::Pages {
            self.reveal_page(self.page());
        }
        let (id, handle) = list.viewport(self);
        let offset = handle.offset().y;
        let follow = following && list == PageList::Pages;
        let target = if follow {
            self.thumbnail_offset(self.page())
        } else {
            offset
        };
        let y = spring(
            id,
            target,
            THUMB_SCROLL.with_travel(visible && follow),
            window,
            cx,
        );
        if y != offset {
            handle.set_offset(point(px(0.), y));
        }
        if y != target {
            self.page_stack.follow_thumbnail(y);
        }
    }

    pub(super) fn update_page_stack(
        &mut self,
        viewport: Size<Pixels>,
        zoom: Zoom,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(doc) = self
            .pdf_active()
            .and_then(|id| self.workspace.primary.session.get(id))
        else {
            return;
        };
        let Some(view) = self.workspace.primary.tabs.get(&doc.id) else {
            return;
        };
        let key = StackKey {
            document: doc.id,
            generation: doc.edit_generation(),
            viewport,
            zoom,
            focus: self.focus_mode().is_some(),
        };
        let page = view.page;
        let follow = self.can_follow_scroll(cx);
        let mut offset = self.canvas_scroll.offset();
        let stack = &mut self.page_stack;
        // Let the wheel, scrollbar or keyboard take over from an animated jump.
        let manual = -offset.y != stack.last_scroll;
        if stack.animating_jump() && manual {
            stack.cancel_jump();
        }
        let reflow = stack.key != Some(key);
        if reflow {
            offset.y = -stack.reflow(key, doc, -offset.y);
        }
        // Keep the selected thumbnail active even as other sheets pass through the viewport.
        let jump = matches!(stack.motion, ReadingMotion::Jump(_));
        offset = stack.jump_offset(page, window, cx).unwrap_or(offset);
        let limit = stack.max_scroll(viewport);
        if let ReadingMotion::Keyboard(scroll) = &mut stack.motion {
            if manual || reflow || !follow || cx.reduce_motion() {
                stack.motion = ReadingMotion::Manual;
            } else {
                offset.y = scroll.sample(offset.y, limit, cx.background_executor().now());
                if scroll.is_active() {
                    window.request_animation_frame();
                } else {
                    stack.motion = ReadingMotion::Manual;
                }
            }
        }
        let top = (-offset.y).clamp(px(0.), stack.max_scroll(viewport));
        let current = if !jump && !reflow && top != stack.last_scroll && follow {
            stack.current_page(top, viewport)
        } else {
            page
        };
        if jump || reflow || follow {
            stack.last_scroll = top;
        }
        let overscan = viewport.height / 3.;
        stack.visible = stack.visible_range(top - overscan, viewport.height + overscan * 2.);
        let on_screen = stack.visible_range(top, viewport.height);
        let gutter = page_gutter(viewport.width);
        stack.width = stack.sheets[on_screen]
            .iter()
            .map(|sheet| sheet.bounds.right() + gutter)
            .fold(viewport.width, Pixels::max);
        offset.x = offset.x.clamp(viewport.width - stack.width, px(0.));
        offset.y = -top;
        self.canvas_scroll.set_offset(offset);
        self.activate_scrolled_page(current, cx);
    }

    pub(super) fn stacked_view(
        &self,
        page: usize,
        backing: f32,
        target_scale: impl Fn(usize) -> f32,
    ) -> Option<StackedView> {
        let stack = &self.page_stack;
        let sheet = stack.sheets.get(page)?;
        let viewport = stack.key?.viewport;
        let mut view = preview::PageView::from_bounds(
            page,
            sheet.bounds,
            Bounds::new(-self.canvas_scroll.offset(), viewport),
            sheet.scale,
            backing,
        );
        // Keep the visible region in page points, but request the destination density.
        view.density = target_scale(page) * backing;
        let neighbors = stack
            .visible
            .clone()
            .filter(|n| *n != page)
            .map(|n| (n, target_scale(n) * backing))
            .collect();
        Some(StackedView {
            scale: sheet.scale,
            page: view,
            neighbors,
        })
    }

    pub(crate) fn scroll_reading_key(&mut self, key: &str, cx: &mut Context<Self>) -> bool {
        if !self.continuous() || self.grid() {
            return false;
        }
        let viewport = self.canvas_scroll.bounds().size;
        let step = (viewport.height - px(32.)).max(px(32.));
        let delta = match key {
            "up" => px(40.),
            "down" => px(-40.),
            "pageup" => step,
            "pagedown" => -step,
            _ => return false,
        };
        self.scroll_reading_step(delta, cx);
        true
    }

    fn scroll_reading_step(&mut self, delta: Pixels, cx: &mut Context<Self>) {
        let offset = self.canvas_scroll.offset();
        if !cx.reduce_motion() && self.can_follow_scroll(cx) {
            self.page_stack.key_step(
                offset.y,
                self.canvas_scroll.max_offset().y,
                delta,
                cx.background_executor().now(),
            );
        } else {
            self.page_stack.motion = ReadingMotion::Manual;
            self.canvas_scroll.set_offset(offset + point(px(0.), delta));
        }
        cx.notify();
    }

    pub(super) fn continuous_paper(
        &self,
        viewport: Bounds<Pixels>,
        studio_strip: bool,
        cx: &Context<Self>,
    ) -> Div {
        let c = self.colors();
        let active = self.page();
        let stack = &self.page_stack;
        let stage = div().relative().flex_none().w(stack.width).h(stack.height);
        let stage = stage
            .children(stack.visible.clone().map(|n| {
                let sheet = stack.sheets[n];
                let paper = if n == active {
                    self.active_paper(n, viewport, studio_strip, cx)
                } else {
                    div()
                        .id(("reading-paper", n))
                        .size_full()
                        .bg(white())
                        .shadow_md()
                        .when_some(self.preview.image(n, true), |s, image| {
                            s.child(img(image).size_full())
                        })
                        .children(self.studio_overlay(n, sheet.scale, false))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, event, w, cx| {
                                if !this.can_follow_scroll(cx) {
                                    return;
                                }
                                this.page_stack.cancel_jump();
                                this.activate_scrolled_page(n, cx);
                                this.scale = sheet.scale;
                                let origin = this.canvas_scroll.bounds().origin
                                    + this.canvas_scroll.offset();
                                this.page_bounds.set(Bounds::new(
                                    origin + sheet.bounds.origin,
                                    sheet.bounds.size,
                                ));
                                this.mouse_down(event, w, cx);
                            }),
                        )
                };
                div()
                    .absolute()
                    .left(sheet.bounds.left())
                    .top(sheet.bounds.top())
                    .w(sheet.bounds.size.width)
                    .h(sheet.bounds.size.height)
                    .child(paper)
            }))
            .when_some(stack.sheets.get(active), |s, sheet| {
                s.children(self.comment_editor(viewport.size, stack.height, sheet.bounds, cx))
            });
        col()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .relative()
            .bg(c.canvas)
            .child(
                ::ui::smooth_scroll_with(
                    self.scroll_viewport(cx).child(stage),
                    &self.canvas_scroll,
                )
                .on_input(cx.listener(|this, _, _, _| {
                    this.page_stack.motion = ReadingMotion::Manual;
                })),
            )
    }
}
