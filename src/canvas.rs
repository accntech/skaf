use super::*;
use baya_pdf_engine::{Markup, Shape, Style};
use gpui_base::{Positioner, Scrollbar, ScrollbarMode};
use ui::surface::SurfaceExt as _;
use ui::{btn, button, control, rule};

mod focus;
pub(super) use focus::FocusMode;
mod notes;
mod page_drag;
mod reading;
pub(super) use page_drag::{
    DRAG_SOURCE_OPACITY, DragPage, GridReorder, Preview as PageDragPreview, ReorderMotion,
};
pub(crate) use reading::{PageList, PageStack};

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

fn page_gutter(width: Pixels) -> Pixels {
    if width < px(480.) {
        px(10.)
    } else {
        PAGE_GUTTER.width
    }
}

fn page_scale(
    zoom: Zoom,
    viewport: Size<Pixels>,
    clearance: Pixels,
    [width, height]: [f32; 2],
) -> f32 {
    let margin = page_gutter(viewport.width) * 2. + PAGE_TOOLBAR_EDGE;
    let fit = f32::from(viewport.width - margin).max(60.) / width.max(1.);
    match zoom {
        Zoom::Width => fit,
        Zoom::Fit => fit.min(
            f32::from(viewport.height - clearance - PAGE_GUTTER.height * 2.).max(60.)
                / height.max(1.),
        ),
        Zoom::Scale(scale) => scale,
    }
}

pub(super) fn page_stage(
    viewport: Size<Pixels>,
    paper: Size<Pixels>,
    clearance: Pixels,
) -> Size<Pixels> {
    size(
        viewport
            .width
            .max(paper.width + page_gutter(viewport.width) * 2.),
        (viewport.height - clearance).max(paper.height + PAGE_GUTTER.height * 2.),
    )
}

#[derive(Clone, Copy)]
pub(super) struct PaintedPage {
    number: usize,
    bounds: Bounds<Pixels>,
}

#[derive(Default)]
pub(super) struct PageToolbar {
    position: Option<Point<Pixels>>,
    grab: Point<Pixels>,
    clearance: Option<Pixels>,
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
    Text(Tool, Rc<[[f32; 4]]>, Style),
}

fn mark_color([r, g, b]: [f64; 3], opacity: f64) -> Rgba {
    Rgba {
        r: r as f32,
        g: g as f32,
        b: b as f32,
        a: opacity as f32,
    }
}

impl Mark {
    fn drawing(tool: Tool, points: &[[f32; 2]], markup: &markup::Markup) -> Self {
        let style = markup.style(tool);
        if tool != Tool::Box {
            return Self::Path(points.into(), style);
        }
        let [x, y] = points[0].map(f64::from);
        let [r, b] = points[points.len() - 1].map(f64::from);
        let half = style.width.min((r - x).abs()).min((b - y).abs()) / 2.;
        let shape = content::handles::BoxFrame::from_rect([
            x.min(r) + half,
            y.min(b) + half,
            x.max(r) - half,
            y.max(b) - half,
        ]);
        Self::Rectangle(shape, markup.rectangle_corners(), style)
    }

    pub(super) fn text(tool: Tool, rects: Rc<[[f32; 4]]>, style: Style) -> Self {
        Self::Text(tool, rects, style)
    }

    pub(super) fn style(&self) -> &Style {
        match self {
            Self::Path(_, style) | Self::Text(_, _, style) | Self::Rectangle(_, _, style) => style,
        }
    }

    pub(super) fn highlight_style(&self) -> Option<&Style> {
        match self {
            Self::Text(Tool::Highlight, _, style) => Some(style),
            _ => None,
        }
    }

    pub(crate) fn paint(
        &self,
        paper: Bounds<Pixels>,
        z: f32,
        highlight: Option<&Arc<RenderImage>>,
        window: &mut Window,
    ) {
        let origin = paper.origin;
        let pos = |[x, y]: [f32; 2]| origin + point(px(x * z), px(y * z));
        let style = self.style();
        let color = mark_color(style.color, style.opacity);
        match self {
            Self::Text(tool, rects, _) => {
                let color = if *tool == Tool::Select {
                    rgba(0x3985fc60)
                } else if *tool == Tool::Highlight {
                    if style.color == [1.; 3] {
                        return;
                    }
                    mark_color(style.color, style.fill_opacity.unwrap_or(style.opacity))
                } else {
                    color
                };
                if color.a <= 0. {
                    return;
                }
                for &[x, y, r, b] in rects.iter() {
                    let (top, height) = if *tool == Tool::Underline {
                        // Match the PDF appearance stream's centerline and stroke width.
                        let h = b - y;
                        let thickness = style.width as f32 * z;
                        ((b - 0.08 * h) * z - thickness / 2., thickness)
                    } else {
                        (y * z, (b - y) * z)
                    };
                    let bounds = Bounds::new(
                        origin + point(px(x * z), px(top)),
                        size(px((r - x) * z), px(height)),
                    );
                    if let Some(image) = highlight {
                        // Clip the original page mapping. Rescaling a cropped
                        // texture can shift glyphs at fractional zoom levels.
                        let painted = window.with_content_mask(Some(ContentMask { bounds }), |w| {
                            w.paint_image(paper, paper, Corners::default(), image.clone(), 0, false)
                        });
                        if painted.is_ok() {
                            continue;
                        }
                    }
                    // Keep text legible if the Multiply texture is still loading.
                    let fallback = if *tool == Tool::Highlight {
                        color.opacity(0.4)
                    } else {
                        color
                    };
                    window.paint_quad(fill(bounds, fallback));
                }
            }
            Self::Rectangle(shape, corners, _) => corners.paint(*shape, style, origin, z, window),
            Self::Path(points, _) if points.len() > 1 && style.width > 0. && color.a > 0. => {
                let mut path =
                    PathBuilder::default().with_style(PathStyle::Stroke(StrokeOptions {
                        line_width: style.width as f32 * z,
                        line_cap: LineCap::Round,
                        line_join: LineJoin::Round,
                        ..Default::default()
                    }));
                path.move_to(pos(points[0]));
                // Match the smooth ink appearance written to the PDF.
                let pts: Vec<_> = points
                    .iter()
                    .map(|&[x, y]| (f64::from(x), f64::from(y)))
                    .collect();
                let point = |(x, y): (f64, f64)| pos([x as f32, y as f32]);
                for [a, b, end] in baya_pdf_engine::annot_text::smooth_segments(&pts) {
                    path.cubic_bezier_to(point(end), point(a), point(b));
                }
                if let Ok(path) = path.build() {
                    window.paint_path(path, color);
                }
            }
            _ => {}
        }
    }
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
        (width, target_width): (f32, f32),
        height: f32,
        left: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !cx.has_active_drag() {
            self.dragging_page = None;
        }
        let stacked = self.continuous() && !self.grid;
        if stacked {
            self.update_page_stack(size(px(width), px(height)), window, cx);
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
        // Reuse one target raster throughout a panel slide instead of
        // scheduling a different PDF render for each animation frame.
        let zoom = self.tabs.get(&id).map(|v| v.zoom).unwrap_or_default();
        let clearance = self.page_toolbar_clearance();
        let viewport_at = |width: f32| size(px(width), px(height));
        let scale =
            |width: f32| page_scale(zoom, viewport_at(width), clearance, [p.width, p.height]);
        let old_clearance = self.page_toolbar.clearance.replace(clearance);
        if !stacked
            && !self.grid
            && let Some(old_clearance) = old_clearance.filter(|old| *old != clearance)
        {
            let paper = size(px(p.width), px(p.height));
            self.anchor_single_page(
                paper,
                viewport_at(width),
                scale(width),
                old_clearance,
                clearance,
            );
        }
        let range = if self.grid || left && !self.bookmarks {
            self.visible_thumbs(target_width, height, self.grid)
        } else {
            0..0
        };
        let backing = if self.grid {
            0.
        } else {
            window.scale_factor().max(1.5)
        };
        let (scale, view, neighbors) =
            if let Some(stacked) = stacked.then(|| self.stacked_view(page, backing)).flatten() {
                (stacked.scale, stacked.page, stacked.neighbors)
            } else {
                (
                    scale(width),
                    preview::PageView::new(
                        page,
                        [p.width, p.height],
                        [target_width, height],
                        self.canvas_scroll.offset(),
                        scale(target_width),
                        backing,
                        clearance,
                    ),
                    Vec::new(),
                )
            };
        self.scale = scale;
        self.preview.update(
            doc,
            view,
            self.markup.corner_draft(doc, page),
            preview::RenderScope {
                thumbs: range,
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

    pub(super) fn page_thumbnail(
        &self,
        n: usize,
        grid: bool,
        settle: Option<(Point<Pixels>, f32)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let c = self.colors();
        let on = self.selection.contains(&n);
        let (max_w, max_h) = if grid { (143., 175.) } else { (108., 132.) };
        let doc = self.doc();
        let aspect = doc
            .and_then(|d| d.info.pages.get(n))
            .map_or(0.77, |p| p.width / p.height.max(1.));
        let h = (max_w / aspect).min(max_h);
        let paper_size = size(px(h * aspect), px(h));
        let preview = self.preview.image(n, false);
        let id = if grid { "grid-page" } else { "nav-page" };
        let cell_height = px(if grid { GRID_ROW } else { THUMB });
        let drag_page = doc.map(|doc| DragPage::new(doc, n));
        let moving = cx.has_active_drag()
            && self.dragging_page.is_some_and(|drag| {
                drag.source == n || (on && self.selection.contains(&drag.source))
            });
        let (focus, hover, opacity) = window.with_element_namespace((id, n), |w| {
            let focus = ui::surface::focus_handle("focus".into(), w, cx).tab_stop(true);
            let hover = w.use_state(cx, |_, _| false);
            let target = if *hover.read(cx) && !cx.has_active_drag() {
                1.
            } else {
                0.
            };
            let opacity = motion::tween("hover", target, 150, w, cx);
            (focus, hover, opacity)
        });
        let focused = focus.is_focused(window) && window.last_input_was_keyboard();
        if focused {
            // Only reveal on keyboard entry, so scrolling away remains possible.
            window.use_keyed_state((id, n), cx, |_, _| {
                if grid {
                    self.reveal_grid_page(n);
                } else {
                    self.reveal_page(n);
                }
            });
        }
        // The frame's two-pixel layout border holds the selection stroke.
        // Hover and focus extend another four pixels around the actual paper.
        let inset = px(-6.);
        let frame = div()
            .border_2()
            .p(px(2.))
            .child(
                ui::surface::face(c.tint.opacity(opacity).into(), transparent_black())
                    .inset(inset)
                    .group_active(ui::surface::GROUP, |s| s.text_color(c.muted.opacity(0.4))),
            )
            .when(focused, |s| {
                s.child(ui::surface::outline(ui::surface::CONTROL, px(2.), c.muted).inset(inset))
            })
            .when(on, |s| {
                s.child(ui::surface::outline(px(5.), px(2.), c.accent))
            })
            .child(page_drag::paper(paper_size, preview.clone()).shadow_sm());
        col()
            .id((id, n))
            .debug_selector(move || format!("{id}-{n}"))
            .group(ui::surface::GROUP)
            .role(Role::Button)
            .aria_label(format!("Page {}", n + 1))
            .track_focus(&focus)
            .cursor_pointer()
            .flex_none()
            .items_center()
            .justify_center()
            .hover_listener_mode(HoverListenerMode::InputModalityIndependent)
            .on_hover(move |over, _, cx| {
                hover.update(cx, |hover, cx| {
                    *hover = *over;
                    cx.notify();
                });
            })
            .aria_selected(on)
            .h(cell_height)
            .when(grid, |s| s.w(px(GRID_COL)))
            .when(!grid, |s| s.w_full())
            .child(
                col()
                    .items_center()
                    .gap(THUMB_LABEL_GAP)
                    .when_some(settle, |s, (offset, opacity)| {
                        s.relative().left(offset.x).top(offset.y).opacity(opacity)
                    })
                    .when(moving, |s| s.opacity(DRAG_SOURCE_OPACITY))
                    .child(
                        row()
                            .w(px(max_w + 10.))
                            .h(px(max_h + 10.))
                            .justify_center()
                            .child(frame),
                    )
                    .child(
                        div()
                            .text_size(px(12.))
                            .line_height(THUMB_LABEL_HEIGHT)
                            .font_weight(if on {
                                FontWeight::SEMIBOLD
                            } else {
                                FontWeight::MEDIUM
                            })
                            .text_color(if on { c.accent } else { c.muted })
                            .child((n + 1).to_string()),
                    ),
            )
            .on_click(cx.listener(move |this, e: &ClickEvent, window, cx| {
                if this.organizer.busy() {
                    return;
                }
                if !grid {
                    this.dispatch(Command::ScrollToPage(n), window, cx);
                    return;
                }
                if e.click_count() > 1 {
                    this.dispatch(Command::Jump(n), window, cx);
                    return;
                }
                if grid && e.modifiers().shift {
                    this.selection = (this.page().min(n)..=this.page().max(n)).collect();
                } else if grid && e.modifiers().secondary(cx) {
                    if !this.selection.insert(n) && this.selection.len() > 1 {
                        this.selection.remove(&n);
                        if n == this.page()
                            && let Some(id) = this.active
                            && let Some(&first) = this.selection.first()
                        {
                            this.tabs.entry(id).or_default().page = first;
                        }
                    }
                } else {
                    this.goto(n, cx);
                }
                if grid {
                    this.sync_organizer_range(window, cx);
                }
                cx.notify();
            }))
            .when_some(
                drag_page.filter(|_| {
                    self.dialog.is_none() && !self.content.is_editing() && !self.organizer.busy()
                }),
                |s, page| {
                    let cell_width = if grid {
                        px(GRID_COL)
                    } else {
                        self.nav_scroll.bounds().size.width
                    };
                    let paper_center = point(
                        cell_width / 2.,
                        (cell_height - THUMB_LABEL_GAP - THUMB_LABEL_HEIGHT) / 2.,
                    );
                    let editor = cx.weak_entity();
                    let count = if on { self.selection.len() } else { 1 };
                    s.child(page_drag::drop_marker(page, c))
                        .on_drag(page, move |drag, grab, _, cx| {
                            if let Some(editor) = editor.upgrade() {
                                editor.update(cx, |editor, cx| {
                                    editor.dragging_page = Some(*drag);
                                    editor.grid_reorder = None;
                                    cx.notify();
                                });
                            }
                            cx.new(|_| {
                                page_drag::Preview::new(
                                    paper_size,
                                    paper_center,
                                    grab,
                                    preview.clone(),
                                    count,
                                    c,
                                )
                            })
                        })
                        .on_drop(cx.listener(move |this, drag: &DragPage, window, cx| {
                            this.drop_page(*drag, n, grid, window, cx);
                        }))
                },
            )
    }

    fn split_page(
        &self,
        page: usize,
        manual: bool,
        marks: &BTreeSet<usize>,
        cx: &Context<Self>,
    ) -> Div {
        let c = self.colors();
        let after = page + 1;
        let marked = marks.contains(&after);
        let color = if self.prefs.dark {
            rgb(0x60a5fa)
        } else {
            rgb(0x2563eb)
        };
        let aspect = self
            .doc()
            .and_then(|doc| doc.info.pages.get(page))
            .map_or(0.77, |info| info.width / info.height.max(1.));
        let height = (126. / aspect).min(175.);
        let paper = page_drag::paper(
            size(px(height * aspect), px(height)),
            self.preview.image(page, false),
        );
        let divider = || {
            col()
                .items_center()
                .justify_center()
                .size_full()
                .gap(px(4.))
                .when(marked, |s| s.child(div().w(px(2.)).h(px(112.)).bg(color)))
                .when(!marked, |s| {
                    s.children((0..17).map(|_| div().w(px(2.)).h(px(3.)).bg(c.muted)))
                })
        };
        col()
            .relative()
            .w(px(GRID_COL))
            .h(px(GRID_ROW))
            .items_center()
            .justify_center()
            .gap(THUMB_LABEL_GAP)
            .child(row().h(px(185.)).justify_center().child(paper.shadow_sm()))
            .child(
                div()
                    .text_size(px(12.))
                    .line_height(THUMB_LABEL_HEIGHT)
                    .text_color(c.muted)
                    .child(after.to_string()),
            )
            .when(after < self.count() && (manual || marked), |s| {
                let label = format!("Split after page {after}");
                s.child(
                    col()
                        .absolute()
                        .right_0()
                        .top(px(19.))
                        .h(px(152.))
                        .w(px(26.))
                        .child(if manual {
                            let toggle = cx.listener(move |this, _: &ClickEvent, w, cx| {
                                this.toggle_split_mark(after, w, cx);
                            });
                            control(("split-divider", after), label.clone(), c)
                                .debug_selector(move || format!("split-divider-{after}"))
                                .size_full()
                                .aria_selected(marked)
                                .tooltip(move |_, cx| ui::tooltip(label.clone(), cx))
                                .child(divider())
                                .on_click(toggle)
                                .on_key_down(cx.listener(
                                    move |this, event: &KeyDownEvent, w, cx| {
                                        if matches!(event.keystroke.key.as_str(), "enter" | "space")
                                        {
                                            w.prevent_default();
                                            cx.stop_propagation();
                                            this.toggle_split_mark(after, w, cx);
                                        }
                                    },
                                ))
                                .into_any_element()
                        } else {
                            divider().into_any_element()
                        }),
                )
            })
    }

    pub fn organizer(
        &self,
        width: f32,
        height: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let c = self.colors();
        let split = self.split_setup.as_ref().map(|_| self.split_marks(cx));
        let cols = ((width - 28.) / GRID_COL).floor().max(1.) as usize;
        let range = self.visible_thumbs(width, height, true);
        let before = (range.start / cols) as f32 * GRID_ROW;
        let after = (self.count().saturating_sub(range.end).div_ceil(cols)) as f32 * GRID_ROW;
        let reorder = self.grid_reorder.as_ref().and_then(|reorder| {
            reorder
                .progress(self.doc()?, window, cx)
                .map(|t| (reorder, t))
        });
        let content = col()
            .py(px(16.))
            .items_center()
            .child(div().flex_none().h(px(before)))
            .child(
                row()
                    .flex_wrap()
                    .flex_none()
                    .w(px(GRID_COL * cols as f32))
                    .children(range.map(|n| {
                        if let Some((manual, marks)) = &split {
                            return self.split_page(n, *manual, marks, cx).into_any_element();
                        }
                        let settle = reorder.and_then(|(reorder, t)| reorder.thumbnail(n, cols, t));
                        self.page_thumbnail(n, true, settle, window, cx)
                            .into_any_element()
                    })),
            )
            .child(div().flex_none().h(px(after)));
        col()
            .flex_1()
            .min_w_0()
            .bg(c.canvas)
            .child(self.page_list(PageList::Grid, content, cx))
    }

    fn page_target(&self, cx: &App) -> Option<usize> {
        self.page_input
            .read(cx)
            .value()
            .parse::<usize>()
            .ok()
            .filter(|n| (1..=self.count()).contains(n))
            .map(|n| n - 1)
    }

    pub(super) fn focus_page_input(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.reveal_focus_toolbar(cx);
        self.page_input.update(cx, |field, cx| {
            field.focus(w, cx);
            field.select_all(w, cx);
        });
    }

    pub(super) fn page_input_event(
        &mut self,
        input: &Entity<InputState>,
        event: &InputEvent,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            InputEvent::Focus if w.last_input_was_keyboard() => {
                if self.content.is_editing()
                    || self.inline_field.is_some()
                    || self.comment.is_some()
                {
                    self.dispatch(Command::GoToPage, w, cx);
                } else {
                    self.focus_page_input(w, cx);
                }
            }
            InputEvent::PressEnter { .. } => {
                if let Some(page) = self.page_target(cx) {
                    self.dispatch(Command::ScrollToPage(page), w, cx);
                } else {
                    input.update(cx, |field, cx| field.select_all(w, cx));
                }
            }
            _ => {}
        }
        cx.notify();
    }

    fn page_toolbar_clearance(&self) -> Pixels {
        if self.focus_mode.is_some() {
            px(0.)
        } else {
            PAGE_TOOLBAR_CLEARANCE
        }
    }

    fn anchor_single_page(
        &self,
        page: Size<Pixels>,
        viewport: Size<Pixels>,
        scale: f32,
        old_clearance: Pixels,
        clearance: Pixels,
    ) {
        let scroll = &self.canvas_scroll;
        let offset = scroll.offset();
        if offset.y >= px(0.) {
            return;
        }
        let paper_at = |zoom| size(page.width * zoom, page.height * zoom);
        let old_paper = paper_at(self.scale);
        let old_stage = page_stage(scroll.bounds().size, old_paper, old_clearance);
        let new_paper = paper_at(scale);
        let new_stage = page_stage(viewport, new_paper, clearance);
        let new_max = (new_stage.height + clearance - viewport.height).max(px(0.));
        let top = if -offset.y >= scroll.max_offset().y - px(0.5) {
            new_max
        } else {
            let old_margin = (old_stage.height - old_paper.height) / 2.;
            let new_margin = (new_stage.height - new_paper.height) / 2.;
            (new_margin + (-offset.y - old_margin) * (scale / self.scale)).clamp(px(0.), new_max)
        };
        scroll.set_offset(point(offset.x, -top));
    }

    pub(super) fn page_number_field(&self, compact: bool, cx: &Context<Self>) -> Stateful<Div> {
        let count = self.count();
        let digits = count.to_string().len().max(2);
        ui::field(&self.page_input, self.page_target(cx).is_none(), |input| {
            ui::input_height(
                ui::numeric_input(input),
                px(if compact { 38. } else { 26. }),
            )
            .aria_label(format!("Page number, 1 to {count}"))
            .text_center()
            .text_size(px(13.))
            .font_weight(FontWeight::MEDIUM)
            .line_height(px(19.))
            .py_0()
            .px(px(4.))
        })
        .id("jump")
        .debug_selector(|| "jump".into())
        .w(px(14. + 8. * digits as f32 + 2. * ui::FIELD_GUTTER))
        .mx(px(-2.))
        // Select on the first press, before the text editor places its caret.
        .capture_any_mouse_down(cx.listener(|s, ev: &MouseDownEvent, w, cx| {
            if ev.button == MouseButton::Left && !s.page_input.focus_handle(cx).is_focused(w) {
                s.dispatch(Command::GoToPage, w, cx);
                w.prevent_default();
                cx.stop_propagation();
            }
        }))
        .on_action(|_: &gpui_component::input::Enter, _, cx| cx.stop_propagation())
        .tooltip(|_, cx| ui::tooltip("Go to page", cx))
    }

    fn page_controls(
        &self,
        viewport: Bounds<Pixels>,
        opacity: f32,
        cx: &Context<Self>,
    ) -> Positioner {
        let c = self.colors();
        let focus = self.focus_mode.is_some();
        let boundary = viewport.inset(PAGE_TOOLBAR_EDGE);
        let bottom = if focus { px(40.) } else { PAGE_TOOLBAR_EDGE };
        let centered = viewport.bottom_center() - point(px(0.), bottom);
        let p = self.page();
        let count = self.count();
        let digits = count.to_string().len().max(2);
        // Each extra digit needs space in both the page field and the total.
        let extra_width = px(16. * (digits - 2) as f32);
        let compact = viewport.size.width < px(if focus { 500. } else { 504. }) + extra_width;
        let show_fit = viewport.size.width >= px(400.) + extra_width;
        let fit = self
            .active
            .and_then(|id| self.tabs.get(&id))
            .map(|v| v.zoom);
        let position = match &self.focus_mode {
            Some(mode) => mode.position,
            None => self.page_toolbar.position.filter(|_| !compact),
        };
        let anchor = position.map_or(centered, |position| viewport.origin + position);
        let anchor = anchor + point(px(0.), px(8.) * (1. - opacity));
        let focus_bounds = self.focus_mode.as_ref().map(|mode| mode.bounds.clone());
        let target = if compact && focus {
            px(36.)
        } else if compact {
            px(44.)
        } else {
            px(32.)
        };
        let toolbar_anchor = Rc::new(Cell::new(anchor));
        let grip = row()
            .id("page-toolbar-grip")
            .debug_selector(|| "page-toolbar-grip".into())
            .size(px(28.))
            .flex_none()
            .justify_center()
            .rounded(ui::surface::CONTROL)
            .text_color(c.muted)
            .hover(|s| s.bg(c.hover))
            .cursor(CursorStyle::OpenHand)
            .tooltip(|_, cx| ui::tooltip("Move page toolbar", cx))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener({
                    let toolbar_anchor = toolbar_anchor.clone();
                    move |this, event: &MouseDownEvent, window, _| {
                        this.page_toolbar.grab = event.position - toolbar_anchor.get();
                        window.prevent_default();
                    }
                }),
            )
            .on_drag(PageToolbarDrag, |_, _, _, cx| cx.new(|_| PageToolbarDrag))
            .on_drag_move(
                cx.listener(|this, event: &DragMoveEvent<PageToolbarDrag>, _, cx| {
                    let origin = this.canvas_scroll.bounds().origin;
                    let position = event.event.position - this.page_toolbar.grab - origin;
                    if let Some(mode) = &mut this.focus_mode {
                        mode.position = Some(position);
                        this.reveal_focus_toolbar(cx);
                    } else {
                        this.page_toolbar.position = Some(position);
                    }
                    cx.notify();
                }),
            )
            .child(icon("grip-vertical", 16.));
        Positioner::corner(Anchor::BottomCenter, anchor)
            .boundary(boundary)
            .on_position(move |position| {
                toolbar_anchor.set(position.bounds.bottom_center());
                if let Some(bounds) = &focus_bounds {
                    bounds.set(position.bounds);
                }
            })
            .child(
                row()
                    .id("page-toolbar")
                    .debug_selector(|| "page-toolbar".into())
                    .max_w(boundary.size.width)
                    .h(px(if compact {
                        52.
                    } else if focus {
                        46.
                    } else {
                        42.
                    }))
                    .opacity(opacity)
                    .text_color(c.fg)
                    .when_some(self.focus_mode.as_ref(), |s, mode| {
                        s.track_focus(&mode.controls)
                            .hover_listener_mode(HoverListenerMode::InputModalityIndependent)
                            .on_hover(cx.listener(Self::hover_focus_toolbar))
                    })
                    .px(px(5.))
                    .gap(px(2.))
                    .squircle_frame(px(11.), c.bg, c.line)
                    .shadow_sm()
                    .when(focus, |s| s.block_mouse_except_scroll())
                    .when(!focus, |s| s.occlude())
                    .cursor(CursorStyle::Arrow)
                    .when(focus || !compact, |s| s.child(grip))
                    .when(!compact, |s| s.child(rule(c)))
                    .child(
                        btn(
                            "prev",
                            "chevron-left",
                            "Previous page",
                            Command::Next(-1),
                            cx,
                        )
                        .size(target)
                        .enabled(p > 0),
                    )
                    .child(self.page_number_field(compact, cx))
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .when(!compact, |s| s.mx(px(4.)))
                            .text_color(c.muted)
                            .child(format!("/  {count}")),
                    )
                    .child(
                        btn("next", "chevron-right", "Next page", Command::Next(1), cx)
                            .size(target)
                            .enabled(p + 1 < count),
                    )
                    .when(!compact, |s| {
                        s.child(rule(c)).child(btn(
                            "out",
                            "minus",
                            "Zoom out",
                            Command::Zoom(1. / 1.2),
                            cx,
                        ))
                    })
                    .child(
                        button(
                            "zoom",
                            format!("Zoom, {:.0} percent", self.scale * 100.),
                            Command::Ask(if compact { Form::PageView } else { Form::Zoom }),
                            cx,
                        )
                        .h(px(if compact { 44. } else { 28. }))
                        .w(px(if compact { 62. } else { 52. }))
                        .gap(px(3.))
                        .justify_center()
                        .font_weight(FontWeight::MEDIUM)
                        .child(format!("{:.0}%", self.scale * 100.))
                        .when(compact, |s| {
                            s.tip("Page view").child(icon("chevron-down", 12.))
                        }),
                    )
                    .when(!compact, |s| {
                        s.child(btn("in", "plus", "Zoom in", Command::Zoom(1.2), cx))
                            .child(rule(c))
                    })
                    .when(show_fit, |s| {
                        s.child(
                            btn("fit", "scan", "Fit page  ⌘0", Command::Fit, cx)
                                .size(target)
                                .selected(!focus && fit == Some(Zoom::Fit)),
                        )
                    })
                    .when(!compact && !focus, |s| {
                        s.child(
                            btn("width", "move-horizontal", "Fit width", Command::Width, cx)
                                .selected(fit == Some(Zoom::Width)),
                        )
                    })
                    .when(!compact && !focus, |s| {
                        s.child(rule(c)).child(
                            btn(
                                "page-view",
                                "list-ordered",
                                "Page view",
                                Command::Ask(Form::PageView),
                                cx,
                            )
                            .selected(self.continuous()),
                        )
                    })
                    .when(!focus, |s| s.child(self.alignment_button(target, cx)))
                    .when(focus, |s| {
                        s.when(!compact, |s| s.child(rule(c))).child(
                            button(
                                "exit-focus",
                                "Exit focus mode  Esc",
                                Command::ToggleFocusMode,
                                cx,
                            )
                            .tip("Exit focus mode  Esc")
                            .h(target)
                            .min_w(target)
                            .px(px(5.))
                            .gap(px(8.))
                            .justify_center()
                            .child(icon("minimize-2", 17.))
                            .when(!compact, |s| {
                                s.child(
                                    div()
                                        .rounded(px(4.))
                                        .border_1()
                                        .border_color(c.muted.opacity(0.55))
                                        .px(px(4.))
                                        .text_size(px(12.))
                                        .line_height(px(18.))
                                        .child("Esc"),
                                )
                            }),
                        )
                    }),
            )
    }

    fn scrollbar_backdrop(&self, image: Option<Arc<RenderImage>>, c: Colors) -> Canvas<()> {
        let scroll = self.canvas_scroll.clone();
        let paper = self.page_bounds.clone();
        let shadow =
            BoxShadow::new(px(0.), px(0.), Hsla::from(c.fg).opacity(0.12)).blur_radius(px(3.));
        gpui::canvas(
            |_, _, _| (),
            move |_, _, window, _| {
                let viewport = scroll.bounds();
                let overflow = scroll.max_offset();
                let width = Scrollbar::width();
                let right = viewport.right() - width;
                let bottom = viewport.bottom() - width;
                let horizontal_width = if overflow.y > px(0.) {
                    viewport.size.width - width
                } else {
                    viewport.size.width
                };
                let horizontal = Bounds::new(
                    point(viewport.left(), bottom),
                    size(horizontal_width, width),
                );
                let vertical = Bounds::new(
                    point(right, viewport.top()),
                    size(width, viewport.size.height),
                );
                window.with_content_mask(Some(ContentMask { bounds: viewport }), |window| {
                    for (overflow, track) in [(overflow.x, horizontal), (overflow.y, vertical)] {
                        if overflow <= px(0.) {
                            continue;
                        }
                        window.paint_drop_shadows(
                            track,
                            Corners::default(),
                            std::slice::from_ref(&shadow),
                        );
                        if let Some(image) = &image {
                            let _ = window.paint_image(
                                track,
                                paper.get(),
                                Corners::default(),
                                image.clone(),
                                0,
                                false,
                            );
                        }
                    }
                });
            },
        )
        .absolute()
        .inset_0()
    }

    fn active_paper(
        &self,
        n: usize,
        viewport: Bounds<Pixels>,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let c = self.colors();
        let info = &self.doc().expect("active document").info.pages[n];
        let z = self.scale;
        let (pw, ph) = (info.width * z, info.height * z);
        let alignment = self.prefs.alignment;
        let moving = if alignment.snap_page {
            self.markup
                .moving_bounds()
                .or_else(|| self.moving_qr_bounds())
                .or_else(|| self.moving_content_bounds())
                .or_else(|| self.moving_component_bounds())
        } else {
            None
        };
        let bounds = self.page_bounds.clone();
        let painted = self.painted_page.clone();
        let remember_paper = !self.continuous() && self.preview.main_ready(n);
        let text_drag = self.text_drag_mode();
        let custom = cursor::tracks(self.tool)
            && self.dialog.is_none()
            && self.comment.is_none()
            && !text_drag
            && !self.content.is_editing();
        let (picture_background, pictures) = self.picture_drag_layers(n).unzip();
        let moved_background = self.markup.move_background().or(picture_background);
        let moving_layers = moved_background.is_some();
        let mut paper = div()
            .id("paper")
            .relative()
            .flex_none()
            .w(px(pw))
            .h(px(ph))
            .bg(white())
            .shadow_md()
            .overflow_hidden()
            .cursor(if custom || self.comment.is_some() {
                CursorStyle::Arrow
            } else if self.tool == Tool::Select {
                self.markup.move_cursor()
            } else if self.tool == Tool::Move {
                self.component_cursor()
            } else {
                self.text_cursor().unwrap_or_else(|| {
                    if text_drag {
                        CursorStyle::Arrow
                    } else {
                        cursor::system(self.tool)
                    }
                })
            })
            .when_some(
                moved_background.or_else(|| self.preview.image(n, true)),
                |s, image| s.child(img(image).size_full()),
            )
            .when(!moving_layers, |s| {
                s.children(self.preview.detail_layers(n, z))
            })
            .when_some(self.preview.error().map(str::to_owned), |s, msg| {
                s.child(
                    div()
                        .absolute()
                        .top_0()
                        .left_0()
                        .right_0()
                        .bg(white())
                        .text_color(c.danger)
                        .p(px(16.))
                        .child(msg),
                )
            })
            .on_mouse_down(MouseButton::Left, cx.listener(Self::mouse_down))
            .on_mouse_move(cx.listener(Self::mouse_move))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::mouse_up))
            .on_mouse_up_out(MouseButton::Left, cx.listener(Self::mouse_up));
        let mut marks: Vec<_> = if moving_layers {
            Vec::new()
        } else {
            self.preview.pending(n).to_vec()
        };
        if let Some(range) = self.selected_text.clone()
            && let Some(text) = self.preview.text(n)
        {
            let tool = if self.gesture.is_some() {
                self.tool
            } else {
                Tool::Select
            };
            marks.push(Mark::text(
                tool,
                text.line_rects(range).into(),
                self.markup.style(tool),
            ));
        }
        if let Some(g) = &self.gesture
            && g.points.len() > 1
        {
            marks.push(Mark::drawing(self.tool, &g.points, &self.markup));
        }
        // Lay the tinted page below other pending ink so it cannot cover it.
        marks.sort_by_key(|mark| mark.highlight_style().is_none());
        let marks: Vec<_> = marks
            .into_iter()
            .map(|mark| {
                let highlight = mark
                    .highlight_style()
                    .and_then(|style| self.preview.highlight(n, style));
                (mark, highlight)
            })
            .collect();
        #[cfg(target_os = "macos")]
        let tool = self.tool;
        #[cfg(target_os = "macos")]
        let paper_cursor = {
            self.paper_cursor
                .note_glyph(markup::note_glyph(self.markup.note_icon()));
            self.paper_cursor.clone()
        };
        paper = paper.child(
            gpui::canvas(
                move |b, window, _| {
                    bounds.set(b);
                    custom.then(|| window.insert_hitbox(b, HitboxBehavior::Normal))
                },
                move |b, target, window, _cx| {
                    if remember_paper {
                        painted.set(Some(PaintedPage {
                            number: n,
                            bounds: Bounds::new(b.origin - viewport.origin, b.size),
                        }));
                    }
                    #[cfg(target_os = "macos")]
                    paper_cursor.track(tool, target, window, _cx);
                    #[cfg(not(target_os = "macos"))]
                    let _ = target;
                    for (mark, highlight) in &marks {
                        mark.paint(b, z, highlight.as_ref(), window);
                    }
                },
            )
            .absolute()
            .inset_0()
            .size_full(),
        );
        // Search matches stay above both the pending and rendered annotations.
        if let Some(text) = self.preview.text(n) {
            let matches = self
                .results
                .iter()
                .enumerate()
                .filter(|(_, hit)| hit.0 == n && self.panel == Some(Panel::Search))
                .map(|(i, hit)| {
                    (
                        hit.1.clone(),
                        if i == self.result {
                            rgba(0xff8c0077)
                        } else {
                            rgba(0xffd60061)
                        },
                    )
                });
            for (range, color) in matches {
                for [x, y, r, b] in text.line_rects(range) {
                    paper = paper.child(
                        div()
                            .absolute()
                            .left(px(x * z))
                            .top(px(y * z))
                            .w(px((r - x) * z))
                            .h(px((b - y) * z))
                            .bg(color),
                    );
                }
            }
        }
        paper = paper
            .children(self.note_tooltips(n, cx))
            .children(self.markup.move_overlay(
                z,
                [info.width.into(), info.height.into()],
                self.doc(),
                n,
            ))
            .when(self.tool == Tool::Box, |p| {
                if let Some(g) = &self.gesture
                    && g.points.len() > 1
                    && let Some(&[x, y]) = g.points.last()
                {
                    let [l, t] = g.start;
                    let bounds = [l.min(x), t.min(y), l.max(x), t.max(y)].map(f64::from);
                    p.child(markup::measurement(
                        bounds,
                        z,
                        [info.width.into(), info.height.into()],
                    ))
                } else {
                    p
                }
            })
            .children(pictures)
            .children(self.content_overlay(n, cx))
            .when(
                (alignment.grid && self.focus_mode.is_none()) || moving.is_some(),
                |p| {
                    p.child(
                        gpui::canvas(
                            |_, _, _| (),
                            move |bounds, _, window, _| {
                                alignment::paint(alignment, bounds, viewport, z, moving, window);
                            },
                        )
                        .absolute()
                        .inset_0()
                        .size_full(),
                    )
                },
            )
            .children(self.form_overlay(n, cx))
            .children(self.note_preview())
            .children(self.qr_overlay())
            .children(self.selection_toolbar(n, cx));
        paper
    }

    pub fn paper(&self, n: usize, viewport: Bounds<Pixels>, cx: &Context<Self>) -> Div {
        let Some(info) = self.doc().and_then(|d| d.info.pages.get(n)) else {
            return div().flex_1().child("No pages to display");
        };
        if self.continuous() {
            return self.continuous_paper(viewport, cx);
        }
        let c = self.colors();
        let paper = self.active_paper(n, viewport, cx);
        let backdrop = self
            .preview
            .previous_page(n)
            .zip(self.painted_page.get())
            .and_then(|((page, image), painted)| {
                (page == painted.number).then_some((painted.bounds, image))
            });
        let paper_size = size(px(info.width * self.scale), px(info.height * self.scale));
        let clearance = self.page_toolbar_clearance();
        let stage = page_stage(viewport.size, paper_size, clearance);
        let paper_bounds = Bounds::new(Point::from(stage - paper_size) / 2., paper_size);
        // Let the bottom of the page scroll clear of the toolbar's default position.
        let stage_height = stage.height + clearance;
        // With one axis fitted, the page gutter keeps it clear of the other track.
        let track_image = if backdrop.is_none()
            && stage.width > viewport.size.width
            && stage_height > viewport.size.height
        {
            self.preview.scrollbar_backdrop(n)
        } else {
            None
        };
        col()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .relative()
            .bg(c.canvas)
            .child(
                self.scroll_viewport(cx)
                    .when(stage_height <= viewport.size.height + px(0.5), |s| {
                        s.on_scroll(cx.listener(|this, e: &ScrollEvent, w, cx| {
                            let step = this.wheel.turn(e);
                            if step != 0
                                && this.gesture.is_none()
                                && !this.markup.moving()
                                && !this.component_dragging()
                                && this.comment.is_none()
                            {
                                this.dispatch(Command::Next(step), w, cx);
                            }
                        }))
                    })
                    .child(
                        col().w(stage.width).h(stage_height).child(
                            row()
                                .relative()
                                .flex_none()
                                .h(stage.height)
                                .justify_center()
                                .child(paper)
                                .children(self.comment_editor(
                                    viewport.size,
                                    stage.height,
                                    paper_bounds,
                                    cx,
                                )),
                        ),
                    ),
            )
            .when_some(backdrop, |canvas, (bounds, image)| {
                // Keep the previous sheet in place until the new page raster arrives.
                canvas.child(
                    div()
                        .id("page-backdrop")
                        .absolute()
                        .inset_0()
                        .overflow_hidden()
                        .bg(c.canvas)
                        .cursor(CursorStyle::Arrow)
                        .block_mouse_except_scroll()
                        .child(
                            div()
                                .debug_selector(|| "page-backdrop".into())
                                .absolute()
                                .left(bounds.origin.x)
                                .top(bounds.origin.y)
                                .w(bounds.size.width)
                                .h(bounds.size.height)
                                .bg(white())
                                .shadow_md()
                                .child(img(image).size_full()),
                        ),
                )
            })
            .child(self.scrollbar_backdrop(track_image, c))
            .child(self.canvas_scrollbar(c))
            .when(self.focus_mode.is_none(), |s| {
                s.child(self.page_controls(viewport, 1., cx))
            })
    }

    fn scroll_viewport(&self, cx: &Context<Self>) -> Stateful<Div> {
        div()
            .id("viewport")
            .flex_1()
            .min_h_0()
            .overflow_scroll()
            .track_scroll(&self.canvas_scroll)
            .on_pinch(cx.listener(|s, e: &PinchEvent, w, cx| {
                s.dispatch(Command::Zoom((1. + e.delta).max(0.5)), w, cx)
            }))
    }

    fn canvas_scrollbar(&self, c: Colors) -> Scrollbar {
        Scrollbar::new(&self.canvas_scroll)
            .mode(if self.focus_mode.is_some() {
                ScrollbarMode::Scrolling
            } else {
                ScrollbarMode::Always
            })
            .styles(|s| {
                s.track(|track| {
                    track
                        .width(Scrollbar::width())
                        .bg(Hsla::from(c.tint).opacity(0.75))
                })
                .thumb(|thumb| thumb.bg(c.muted))
            })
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
                        && let baya_pdf_engine::render::LinkTarget::Page(target, _) = l.target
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
                    Mark::text(self.tool, rects.into(), style),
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
            self.error(e, w, cx);
        }
        cx.notify();
    }
}
