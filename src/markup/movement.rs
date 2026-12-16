//! Select moves annotations in display coordinates. Only mouse-up edits the PDF.
use super::resize::Grip;
use super::*;
use crate::content::dimensions;
use baya_pdf_engine::render::PageInfo;

type Rect = [f64; 4];

#[derive(Clone, Copy)]
struct Hit {
    index: usize,
    bounds: Rect,
    locked: bool,
}

struct Layers {
    page: Arc<RenderImage>,
    mark: Arc<RenderImage>,
    art: Option<ResizeArt>,
    symbol: Option<(NoteIcon, Style)>,
}

// Raster transforms are correct for note icons and translations. Redraw ordinary
// strokes from their points so changing one dimension never scales their weight.
enum ResizeArt {
    Rectangle(Style),
    Ink(ink::Paths, Style),
}

impl ResizeArt {
    fn draw(&self, transform: Transform, scale: f32) -> impl IntoElement + use<> {
        use crate::canvas::Mark;
        let mut marks = Vec::new();
        match self {
            Self::Rectangle(style) => {
                let (frame, corners) =
                    if let (Some(rect), Some(frame)) = (transform.rectangle, transform.symbol) {
                        (rect.path(frame), rect.corners)
                    } else {
                        let mut frame = BoxFrame::from_rect(transform.to);
                        frame.size = frame.size.map(|v| (v - style.width).max(0.));
                        (frame, Corners::default())
                    };
                marks.push(Mark::Rectangle(frame, corners, style.clone()));
            }
            Self::Ink(paths, style) => {
                let target = transform
                    .symbol
                    .unwrap_or_else(|| BoxFrame::from_rect(transform.to));
                for points in paths.map(target, |p| p.map(|v| v as f32)) {
                    marks.push(Mark::Path(points, style.clone()));
                }
            }
        }
        gpui::canvas(
            |_, _, _| (),
            move |bounds, _, w, _| {
                for mark in marks {
                    mark.paint(bounds, scale, None, w);
                }
            },
        )
        .absolute()
        .inset_0()
        .size_full()
    }
}

impl Layers {
    fn release(self, cx: &mut App) {
        cx.defer(move |cx| {
            cx.drop_image(self.page, None);
            cx.drop_image(self.mark, None);
        });
    }
}

#[derive(Clone, Copy)]
struct Transform {
    from: Rect,
    to: Rect,
    symbol: Option<BoxFrame>,
    rectangle: Option<corners::Rectangle>,
}
impl Transform {
    fn draw(self, mark: Arc<RenderImage>, scale: f32, page: [f64; 2]) -> impl IntoElement {
        let [w, h] = dimensions(self.from);
        let [dw, dh] = dimensions(self.to);
        let sx = dw / w.max(0.0001);
        let sy = dh / h.max(0.0001);
        let coord = |v: f64| px(v as f32 * scale);
        img(mark)
            .absolute()
            .left(coord(self.to[0] - self.from[0] * sx))
            .top(coord(self.to[1] - self.from[1] * sy))
            .w(coord(page[0] * sx))
            .h(coord(page[1] * sy))
            .object_fit(ObjectFit::Fill)
    }
}

struct Drag {
    token: Rc<()>,
    doc: DocId,
    generation: u64,
    page: usize,
    hit: Hit,
    start: [f64; 2],
    bounds: Rect,
    resize: Option<(Frame, BoxControl)>,
    symbol: Option<BoxFrame>,
    rectangle: Option<corners::Rectangle>,
    moved: bool,
    layers: Option<Layers>,
}

impl Drag {
    fn update(
        &mut self,
        pointer: [f64; 2],
        scale: f32,
        size: [f64; 2],
        shift: bool,
        snap: alignment::Snap,
    ) {
        let delta = [pointer[0] - self.start[0], pointer[1] - self.start[1]];
        if !self.moved && delta[0].hypot(delta[1]) * f64::from(scale) < 3. {
            return;
        }
        self.moved = true;
        self.bounds = match self.resize {
            Some((frame, BoxControl::Radius(dir))) => {
                if let (Some(rect), Some(shape)) = (frame.rectangle, frame.symbol) {
                    self.rectangle = Some(corners::Rectangle {
                        corners: rect.drag(shape, dir, self.start, pointer),
                        ..rect
                    });
                }
                self.hit.bounds
            }
            Some((frame, control)) if frame.symbol.is_some() => {
                let at = frame.symbol.map_or(pointer, |shape| {
                    snap.frame_pointer(shape, control, self.start, pointer, shift)
                });
                self.symbol = frame.change_symbol(control, self.start, at, shift);
                self.symbol.map_or(self.hit.bounds, BoxFrame::bounds)
            }
            Some((frame, BoxControl::Resize(dir))) => {
                let grip = Grip(dir);
                let anchor = std::array::from_fn(|axis| match dir[axis] {
                    -1 => frame.bounds[axis],
                    1 => frame.bounds[axis + 2],
                    _ => (frame.bounds[axis] + frame.bounds[axis + 2]) / 2.,
                });
                let direction = (dir.contains(&0) || shift || frame.uniform).then(|| {
                    let [width, height] = dimensions(frame.bounds);
                    [width * f64::from(dir[0]), height * f64::from(dir[1])]
                });
                frame.resize(grip, snap.resize_delta(anchor, delta, direction), shift)
            }
            Some(_) => self.hit.bounds,
            None => content::move_within(
                self.hit.bounds,
                snap.movement(self.hit.bounds, delta, shift && snap.enabled()),
                size,
            ),
        };
    }
}

// Keep the two textures together, including while the committed PDF rerenders.
// This avoids flashing the old position or briefly drawing the mark twice.
#[derive(Default)]
pub(super) struct Movement {
    hover: bool,
    grip: Option<BoxControl>,
    pub(super) selected: Option<(usize, Frame)>,
    drag: Option<Drag>,
    pending: Option<(Layers, Transform)>,
}

impl Markup {
    pub(crate) fn corner_draft(
        &self,
        doc: &Document,
        page: usize,
    ) -> Option<(usize, [f64; 4], Corners)> {
        let i = self.inspector.as_ref()?;
        let t = i.target.as_ref()?;
        let (index, frame) = self.movement.selected?;
        let rect = frame.rectangle?;
        if index != t.index
            || t.page != page
            || !frame.current(doc, page)
            || t.doc != doc.id
            || t.generation != doc.edit_generation()
            || i.current.corners == t.original.corners
        {
            return None;
        }
        let mut corners = i.current.corners;
        corners.radius = corners.radius.min(rect.limit(frame.symbol?));
        Some((index, frame.bounds, corners))
    }

    fn selection_frame(&self, doc: &Document, page: usize) -> Option<(usize, Frame)> {
        let (index, mut frame) = self.movement.selected?;
        if !frame.current(doc, page) {
            return None;
        }
        if let Some(rect) = &mut frame.rectangle
            && let Some((_, _, corners)) = self.corner_draft(doc, page)
        {
            rect.corners = corners;
        }
        Some((index, frame))
    }

    pub(crate) fn moving(&self) -> bool {
        self.movement.drag.is_some()
    }

    pub(crate) fn moving_bounds(&self) -> Option<Rect> {
        let drag = self.movement.drag.as_ref()?;
        let moving = matches!(drag.resize, None | Some((_, BoxControl::Move)));
        (moving && drag.moved).then_some(drag.bounds)
    }

    pub(crate) fn move_cursor(&self) -> CursorStyle {
        if let Some(d) = &self.movement.drag {
            match d.resize {
                Some((frame, grip @ BoxControl::Resize(_))) => {
                    grip.cursor(frame.symbol.map_or(0., |s| s.angle))
                }
                _ => CursorStyle::ClosedHand,
            }
        } else if let Some(grip) = self.movement.grip {
            grip.cursor(
                self.movement
                    .selected
                    .and_then(|(_, f)| f.symbol)
                    .map_or(0., |s| s.angle),
            )
        } else if self.movement.hover {
            CursorStyle::OpenHand
        } else {
            CursorStyle::Arrow
        }
    }

    pub(crate) fn cancel_move(&mut self, cx: &mut App) {
        self.movement.hover = false;
        self.movement.grip = None;
        if let Some(layers) = self.movement.drag.take().and_then(|d| d.layers) {
            layers.release(cx);
        }
    }

    pub(crate) fn clear_move_preview(&mut self, cx: &mut App) {
        if let Some((layers, _)) = self.movement.pending.take() {
            layers.release(cx);
        }
    }

    fn visible_layers(&self) -> Option<(&Layers, Transform)> {
        if let Some(d) = &self.movement.drag
            && d.moved
            && let Some(layers) = &d.layers
        {
            return Some((
                layers,
                Transform {
                    from: d.hit.bounds,
                    to: d.bounds,
                    symbol: d.symbol,
                    rectangle: d.rectangle,
                },
            ));
        }
        self.movement.pending.as_ref().map(|(l, d)| (l, *d))
    }

    pub(crate) fn move_background(&self) -> Option<Arc<RenderImage>> {
        self.visible_layers().map(|(l, _)| l.page.clone())
    }

    // A successful save advances the revision without changing the selected mark.
    // Preserve drafts, but never revive a selection invalidated by an earlier edit.
    pub(crate) fn after_save(&mut self, doc: &Document, previous: u64) {
        let generation = doc.edit_generation();
        if let Some((_, frame)) = &mut self.movement.selected
            && frame.doc == doc.id
            && frame.generation == previous
        {
            frame.generation = generation;
        }
        if let Some(target) = self.inspector.as_mut().and_then(|i| i.target.as_mut())
            && target.doc == doc.id
            && target.generation == previous
        {
            target.generation = generation;
            if let Some(size) = &mut target.size {
                size.frame.generation = generation;
            }
        }
    }

    pub(crate) fn move_overlay(
        &self,
        scale: f32,
        page: [f64; 2],
        doc: Option<&Document>,
        n: usize,
    ) -> Option<Div> {
        let drag = self.movement.drag.as_ref().filter(|d| d.moved);
        let layers = self.visible_layers();
        let selection = doc.and_then(|d| self.selection_frame(d, n));
        if drag.is_none() && layers.is_none() && selection.is_none() {
            return None;
        }
        let mut overlay = div().absolute().inset_0().size_full().overflow_hidden();
        if let Some((images, transform)) = layers {
            overlay = if let (Some((icon, style)), Some(area)) = (&images.symbol, transform.symbol)
            {
                overlay.child(note::draw_symbol(*icon, style, area, scale))
            } else if let Some(art) = &images.art {
                overlay.child(art.draw(transform, scale))
            } else {
                overlay.child(transform.draw(images.mark.clone(), scale, page))
            };
        }
        if let Some(d) = drag {
            if let Some((mut frame, grip)) = d.resize {
                frame.bounds = d.bounds;
                frame.symbol = d.symbol;
                frame.rectangle = d.rectangle;
                overlay = overlay.child(frame.outline(scale, Some(grip)));
                if let (BoxControl::Radius(_), Some(rect)) = (grip, d.rectangle) {
                    overlay = overlay.child(resize::measure_label(
                        d.bounds,
                        scale,
                        page,
                        format!("R {:.1} pt", rect.corners.radius),
                    ));
                } else if let (BoxControl::Rotate, Some(shape)) = (grip, d.symbol) {
                    overlay = overlay.child(resize::measure_label(
                        d.bounds,
                        scale,
                        page,
                        format!("{:.1}°", shape.angle),
                    ));
                } else if matches!(grip, BoxControl::Resize(_)) {
                    overlay =
                        overlay.child(resize::measure_size(d.bounds, frame.size(), scale, page));
                }
            } else {
                let [l, t, r, b] = d.bounds.map(|v| v as f32 * scale);
                overlay = overlay.child(
                    div()
                        .absolute()
                        .left(px(l - 3.))
                        .top(px(t - 3.))
                        .w(px(r - l + 6.))
                        .h(px(b - t + 6.))
                        .border_1()
                        .border_color(resize::selection_accent())
                        .rounded(px(2.)),
                );
            }
        } else if let Some((_, frame)) = selection {
            overlay = overlay.child(frame.outline(scale, self.movement.grip));
        }
        Some(overlay)
    }
}

fn user_delta(info: &PageInfo, offset: [f64; 2]) -> [f64; 2] {
    let [x, y] = info.view_to_user_f64(0., 0.);
    let [u, v] = info.view_to_user_f64(offset[0], offset[1]);
    [u - x, v - y]
}

impl Editor {
    fn grip_at(&self, at: [f64; 2]) -> Option<(usize, Frame, BoxControl)> {
        let (index, frame) = self.markup.selection_frame(self.doc()?, self.page())?;
        if self.tool != Tool::Select
            || self.grid
            || self.dialog.is_some()
            || self.inline_field.is_some()
        {
            return None;
        }
        Some((index, frame, frame.pick(at, self.scale)?))
    }

    fn mark_at(&self, at: [f64; 2], depth: usize) -> Option<Hit> {
        if !matches!(self.tool, Tool::Select | Tool::Move)
            || self.grid
            || self.dialog.is_some()
            || self.inline_field.is_some()
        {
            return None;
        }
        let doc = self.doc()?;
        if !doc.allows_annotation() {
            return None;
        }
        let page = self.page();
        let info = doc.info.pages.get(page)?;
        let slop = 4. / f64::from(self.scale.max(0.1));
        let point = info.view_to_user_f64(at[0], at[1]);
        let hits = doc.info.annotations.iter().filter_map(|a| {
            if a.page != page
                || !a.is_comment()
                || !matches!(
                    mark_tool(a),
                    Some(Tool::Note | Tool::Pen | Tool::Sign | Tool::Box)
                )
            {
                return None;
            }
            let bounds = content::user_to_view(info, a.shown(a.rect.map(f64::from), info.rotation));
            let [l, t, r, b] = bounds;
            if at[0] < l - slop || at[0] > r + slop || at[1] < t - slop || at[1] > b + slop {
                return None;
            }
            doc.annotation_drag_hit(page, a.index, point, slop)
                .then_some(Hit {
                    index: a.index,
                    bounds,
                    locked: a.locked,
                })
        });
        // The comments list is in reading order. Paint order is /Annots order.
        // Option/Alt looks one mark deeper with each click in a multi-click.
        if depth == 0 {
            return hits.max_by_key(|h| h.index);
        }
        let mut stack: Vec<_> = hits.collect();
        stack.sort_unstable_by_key(|h| std::cmp::Reverse(h.index));
        stack.get(depth).copied()
    }

    pub(crate) fn annotation_component_at(&self, at: [f64; 2]) -> Option<(usize, Rect, bool)> {
        let hit = self.mark_at(at, 0)?;
        Some((hit.index, hit.bounds, hit.locked))
    }

    pub(crate) fn annotation_component_grip(&self, at: [f64; 2]) -> bool {
        self.grip_at(at).is_some()
    }

    pub(crate) fn begin_move(
        &mut self,
        ev: &MouseDownEvent,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let start = self.position(ev.position).map(f64::from);
        // Shift+Option bypasses the entire stack for fields, links and text.
        if ev.modifiers.alt && ev.modifiers.shift {
            return false;
        }
        let depth = if ev.modifiers.alt {
            ev.click_count.max(1)
        } else {
            0
        };
        let (hit, resize) = if !ev.modifiers.alt
            && let Some((index, frame, grip)) = self.grip_at(start)
        {
            if self.markup.size_fields().is_some_and(|s| s.changed(cx)) {
                self.message("Finish editing the size before dragging a handle.", cx);
                return true;
            }
            (
                Hit {
                    index,
                    bounds: frame.bounds,
                    locked: false,
                },
                Some((frame, grip)),
            )
        } else if let Some(hit) = self.mark_at(start, depth) {
            // A locked mark is still selectable, and shields any unlocked marks behind it.
            if hit.locked {
                self.panel = Some(Panel::Comments);
                self.dispatch(Command::SelectComment(self.page(), hit.index), w, cx);
                return true;
            }
            if ev.click_count == 2
                && !ev.modifiers.alt
                && let Some(target) = self.note_target(hit.index)
            {
                self.dispatch(Command::EditComment(target), w, cx);
                return true;
            }
            let selected = self
                .markup
                .movement
                .selected
                .filter(|(i, f)| {
                    *i == hit.index
                        && f.symbol.is_some()
                        && self.doc().is_some_and(|doc| f.current(doc, self.page()))
                })
                .map(|(_, f)| (f, BoxControl::Move));
            (hit, selected)
        } else {
            if !self.markup.draft_changed(cx) {
                self.markup.cancel_existing();
                cx.notify();
            }
            return false;
        };
        let Some(doc) = self.doc() else { return false };
        let page = self.page();
        let info = &doc.info.pages[page];
        let cap = (4050. / info.width.max(info.height))
            .min((12_000_000. / (info.width * info.height)).sqrt());
        let job = doc.annotation_drag_job(
            page,
            hit.index,
            (self.scale * w.scale_factor().max(1.5)).min(cap),
        );
        let shape = resize.and_then(|(f, _)| f.symbol);
        // A comment selected in the sidebar has no inspector. In either case
        // preview the committed PDF style, including during free rotation.
        let appearance = resize.and_then(|_| {
            let a = doc
                .info
                .annotations
                .iter()
                .find(|a| a.page == page && a.index == hit.index)?;
            Appearance::existing(doc, a).ok()
        });
        let (symbol, art) = match appearance {
            Some((Tool::Note, a)) if shape.is_some() => (Some((a.icon, a.style)), None),
            Some((Tool::Box, a)) => (None, Some(ResizeArt::Rectangle(a.style))),
            Some((Tool::Pen | Tool::Sign, a)) => {
                let from = shape.unwrap_or_else(|| BoxFrame::from_rect(hit.bounds));
                let art = ink::Paths::read(doc, page, hit.index, from)
                    .map(|paths| ResizeArt::Ink(paths, a.style));
                (None, art)
            }
            _ => (None, None),
        };
        let token = Rc::new(());
        self.markup.movement.drag = Some(Drag {
            doc: doc.id,
            generation: doc.edit_generation(),
            page,
            hit,
            start,
            bounds: hit.bounds,
            resize,
            symbol: shape,
            rectangle: resize.and_then(|(frame, _)| frame.rectangle),
            moved: false,
            token: token.clone(),
            layers: None,
        });
        self.gesture = None;
        self.clear_notice();
        if let Some(job) = job {
            let render = cx.background_spawn(async move {
                let (bg, mark) = job().ok()?;
                Some(Layers {
                    art,
                    symbol,
                    page: content::raster(bg.width, bg.height, bg.rgba.to_vec()).ok()?,
                    mark: content::raster(mark.width, mark.height, mark.rgba.to_vec()).ok()?,
                })
            });
            cx.spawn(async move |editor, cx| {
                if let Some(layers) = render.await {
                    let _ = editor.update(cx, |s, cx| {
                        if let Some(d) = s.markup.movement.drag.as_mut()
                            && Rc::ptr_eq(&d.token, &token)
                        {
                            d.layers = Some(layers);
                            cx.notify();
                        }
                    });
                }
            })
            .detach();
        }
        cx.notify();
        true
    }

    fn move_pointer(&mut self, at: [f64; 2], shift: bool) {
        let size = self
            .doc()
            .and_then(|d| d.info.pages.get(self.page()))
            .map(|p| [f64::from(p.width), f64::from(p.height)]);
        if let Some(d) = self.markup.movement.drag.as_mut()
            && let Some(size) = size
        {
            let snap = self.prefs.alignment.snap(size, self.scale);
            d.update(at, self.scale, size, shift, snap);
        }
    }

    pub(crate) fn track_move(&mut self, ev: &MouseMoveEvent, cx: &mut Context<Self>) -> bool {
        if self.tool != Tool::Select || self.gesture.is_some() {
            return false;
        }
        let at = self.position(ev.position).map(f64::from);
        if self.markup.moving() {
            self.move_pointer(at, ev.modifiers.shift);
            cx.notify();
            return true;
        }
        let grip = if ev.modifiers.alt {
            None
        } else {
            self.grip_at(at).map(|(_, _, g)| g)
        };
        let hover = grip.is_none()
            && !(ev.modifiers.alt && ev.modifiers.shift)
            && self
                .mark_at(at, usize::from(ev.modifiers.alt))
                .is_some_and(|hit| !hit.locked);
        if self.markup.movement.hover != hover || self.markup.movement.grip != grip {
            self.markup.movement.grip = grip;
            self.markup.movement.hover = hover;
            cx.notify();
        }
        false
    }

    pub(crate) fn finish_move(
        &mut self,
        ev: &MouseUpEvent,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if !self.markup.moving() {
            return false;
        }
        self.move_pointer(
            self.position(ev.position).map(f64::from),
            ev.modifiers.shift,
        );
        let Some(mut drag) = self.markup.movement.drag.take() else {
            return false;
        };
        let page = drag.page;
        let index = drag.hit.index;
        let current = self.doc().filter(|d| {
            d.id == drag.doc && d.edit_generation() == drag.generation && self.page() == page
        });
        if let Some(doc) = current {
            if !drag.moved {
                // Follow a click through the stack without discarding a pending change.
                let draft = self.markup.inspector.as_ref().and_then(|i| {
                    let target = i.target.as_ref()?;
                    Some((target, self.markup.draft_changed(cx)))
                });
                match draft {
                    Some((t, _))
                        if (t.doc, t.generation, t.page, t.index)
                            == (drag.doc, drag.generation, page, index) => {}
                    Some((_, true)) => self.message(
                        "Finish editing the size before formatting another mark.",
                        cx,
                    ),
                    _ => self.dispatch(Command::FormatMark(page, index), w, cx),
                }
            } else if drag.bounds != drag.hit.bounds
                || drag.symbol != drag.resize.and_then(|(f, _)| f.symbol)
                || drag.rectangle.map(|r| r.corners)
                    != drag
                        .resize
                        .and_then(|(f, _)| f.rectangle.map(|r| r.corners))
            {
                let edit = if let (Some((_, BoxControl::Radius(_))), Some(rect)) =
                    (drag.resize, drag.rectangle)
                {
                    Ok(Edit::SetRectangleRadius {
                        page,
                        index,
                        radius: rect.corners.radius,
                        squircle: rect.corners.squircle,
                    })
                } else if let Some((frame, control)) = drag.resize
                    && control != BoxControl::Move
                {
                    frame.edit(doc, index, drag.bounds, drag.symbol)
                } else {
                    let offset = [
                        drag.bounds[0] - drag.hit.bounds[0],
                        drag.bounds[1] - drag.hit.bounds[1],
                    ];
                    let [dx, dy] = user_delta(&doc.info.pages[page], offset);
                    Ok(Edit::MoveAnnotation {
                        page,
                        index,
                        dx,
                        dy,
                    })
                };
                match edit.and_then(|e| self.session.apply(drag.doc, e).map_err(Into::into)) {
                    Ok(()) => {
                        let transform = Transform {
                            from: drag.hit.bounds,
                            to: drag.bounds,
                            symbol: drag.symbol,
                            rectangle: drag.rectangle,
                        };
                        self.markup.clear_move_preview(cx);
                        self.markup.movement.pending = drag.layers.take().map(|l| (l, transform));
                        self.preview.annotated(page, None);
                        self.refresh_mark(&drag, w, cx);
                    }
                    Err(e) => self.error(e, w, cx),
                }
            }
        }
        if let Some(layers) = drag.layers {
            layers.release(cx);
        }
        cx.notify();
        true
    }

    fn refresh_mark(&mut self, drag: &Drag, w: &mut Window, cx: &mut Context<Self>) {
        let page = drag.page;
        let index = drag.hit.index;
        let Some(doc) = self.session.get(drag.doc) else {
            return;
        };
        let frame = doc
            .info
            .annotations
            .iter()
            .find(|a| a.page == page && a.index == index)
            .and_then(|a| Frame::for_mark(doc, page, a));
        self.markup.movement.grip = None;
        let changed = self.markup.draft_changed(cx);
        if let Some(target) = self
            .markup
            .inspector
            .as_mut()
            .and_then(|i| i.target.as_mut())
            && target.doc == drag.doc
            && target.generation == drag.generation
        {
            target.generation = doc.edit_generation();
            if target.index != index || target.page != page {
                if !changed && let Err(e) = self.format_existing(page, index, w, cx) {
                    self.error(e, w, cx);
                }
                return;
            }
            if let Some(size) = &mut target.size
                && let Some(new) = frame
            {
                let sync = !size.changed(cx);
                size.frame = new;
                if sync {
                    size.sync(w, cx);
                }
            }
        }
        if let Some(rect) = frame.and_then(|f| f.rectangle)
            && let Some(i) = self.markup.inspector.as_mut()
            && let Some(target) = i.target.as_mut()
            && target.index == index
            && target.page == page
            && target.doc == drag.doc
        {
            // Rebase the inspector on the geometry committed by this drag.
            if i.current.corners == target.original.corners
                || matches!(drag.resize, Some((_, BoxControl::Radius(_))))
            {
                i.current.corners = rect.corners;
                let value = Property::Radius.value(&i.current);
                i.fields[&Property::Radius].update(cx, |field, cx| field.set_value(value, w, cx));
            }
            target.original.corners = rect.corners;
        }
        self.markup.movement.selected = frame.map(|f| (index, f));
    }
}
