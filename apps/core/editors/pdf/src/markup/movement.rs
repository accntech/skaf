//! Select moves annotations in display coordinates. Only mouse-up edits the PDF.
mod hit;
mod overlay;
use super::resize::Grip;
use super::*;
use crate::geometry::dimensions;
use skaf_pdf_engine::render::PageInfo;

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
            None => crate::geometry::move_within(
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
}

fn user_delta(info: &PageInfo, offset: [f64; 2]) -> [f64; 2] {
    let [x, y] = info.view_to_user_f64(0., 0.);
    let [u, v] = info.view_to_user_f64(offset[0], offset[1]);
    [u - x, v - y]
}

impl Editor {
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
                    page: crate::ui::raster(bg.width, bg.height, bg.rgba.to_vec()).ok()?,
                    mark: crate::ui::raster(mark.width, mark.height, mark.rgba.to_vec()).ok()?,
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
                match edit.and_then(|e| {
                    self.workspace
                        .primary
                        .session
                        .apply(drag.doc, e)
                        .map_err(Into::into)
                }) {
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
                    Err(e) => self.notice_error(e, cx),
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
        let Some(doc) = self.workspace.primary.session.get(drag.doc) else {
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
                    self.notice_error(e, cx);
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
