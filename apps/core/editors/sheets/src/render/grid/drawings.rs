use desktop_shell::handles::{BoxFrame, Control, resize_handle};
use skaf_sheets_engine::{DrawingMarker, DrawingObject, WorksheetChart};

use super::super::sheets::drawing_artwork::{box_frame, coordinates, pixels, rotated_bounds};
use super::*;

const GRIPS: [[i8; 2]; 8] = [
    [-1, -1],
    [0, -1],
    [1, -1],
    [1, 0],
    [1, 1],
    [0, 1],
    [-1, 1],
    [-1, 0],
];
const MOVE_THRESHOLD: f64 = 4.;

#[derive(Clone, Copy)]
pub(super) struct DrawingDrag {
    sheet: usize,
    object: DrawingObject,
    revision: u64,
    edges: [f64; 4],
    direction: [i8; 2],
    origin: Point<Pixels>,
    pub(super) position: Point<Pixels>,
    scale: f64,
    angle: f32,
}

impl DrawingDrag {
    pub(super) fn cursor(self) -> CursorStyle {
        Control::Resize(self.direction).cursor(f64::from(self.angle))
    }

    fn edges_at(self, position: Point<Pixels>, limit: [f64; 2]) -> [f64; 4] {
        let delta = position - self.origin;
        let [dx, dy] = coordinates(delta);
        let (sin, cos) = f64::from(self.angle).to_radians().sin_cos();
        let delta = [dx * cos + dy * sin, dy * cos - dx * sin];
        let (min_size, max_size) = match self.object {
            DrawingObject::Chart(_) => (WorksheetChart::MIN_SIZE, WorksheetChart::MAX_SIZE),
            DrawingObject::Shape(_) => ((8., 8.), (1600., 1600.)),
            DrawingObject::Picture(_) | DrawingObject::Equation(_) => {
                ((8., 8.), (20_000., 20_000.))
            }
        };
        let (min_w, min_h) = min_size;
        let (max_w, max_h) = max_size;
        let min = [f64::from(min_w), f64::from(min_h)];
        let max = [f64::from(max_w), f64::from(max_h)];
        let mut edges = self.edges;
        for axis in 0..2 {
            let shift = delta[axis] / self.scale;
            if shift == 0. {
                continue;
            }
            let length = edges[axis + 2] - edges[axis];
            let min = min[axis].min(length);
            let max = max[axis].max(length);
            if self.direction[axis] < 0 {
                let opposite = edges[axis + 2];
                edges[axis] = (edges[axis] + shift).clamp((opposite - max).max(0.), opposite - min);
            } else if self.direction[axis] > 0 {
                let start = edges[axis];
                let limit = limit[axis].max(edges[axis + 2]);
                edges[axis + 2] =
                    (edges[axis + 2] + shift).clamp(start + min, (start + max).min(limit));
            }
        }
        if self.angle != 0. {
            let x = ((edges[0] - self.edges[0]) + (edges[2] - self.edges[2])) * 0.5;
            let y = ((edges[1] - self.edges[1]) + (edges[3] - self.edges[3])) * 0.5;
            let dx = (x * cos - y * sin - x).max(-edges[0]);
            let dy = (x * sin + y * cos - y).max(-edges[1]);
            edges = [edges[0] + dx, edges[1] + dy, edges[2] + dx, edges[3] + dy];
        }
        edges
    }
}

#[derive(Clone, Copy)]
pub(super) struct RotationDrag {
    sheet: usize,
    object: DrawingObject,
    revision: u64,
    frame: BoxFrame,
    origin: Point<Pixels>,
    position: Point<Pixels>,
    snap: bool,
}

impl RotationDrag {
    fn angle_at(self, position: Point<Pixels>, snap: bool) -> f32 {
        self.frame
            .drag(
                Control::Rotate,
                coordinates(self.origin),
                coordinates(position),
                snap,
                [0., 0.],
            )
            .angle as f32
    }
}

#[derive(Clone, Copy)]
pub(super) struct DrawingMove {
    sheet: usize,
    object: DrawingObject,
    revision: u64,
    edges: [f64; 4],
    origin: Point<Pixels>,
    position: Point<Pixels>,
    screen_anchor: Point<Pixels>,
    clipped_anchor: [bool; 2],
}

impl DrawingMove {
    pub(super) fn started(self) -> bool {
        self.crossed_threshold(self.position)
    }

    fn crossed_threshold(self, position: Point<Pixels>) -> bool {
        let [x, y] = coordinates(position - self.origin);
        x.hypot(y) >= MOVE_THRESHOLD
    }

    fn edges_at(self, position: Point<Pixels>, scroll: &GridScroll) -> [f64; 4] {
        if !self.crossed_threshold(position) {
            return self.edges;
        }
        let viewport = scroll.viewport_bounds();
        let pointer = position - viewport.origin;
        let anchor = self.screen_anchor + (position - self.origin) - viewport.origin;
        let columns = scroll.col_axis.borrow();
        let rows = scroll.row_axis.borrow();
        let width = self.edges[2] - self.edges[0];
        let height = self.edges[3] - self.edges[1];
        let left = moved_axis(
            scroll.pane(GridAxis::Column, &columns),
            anchor.x,
            pointer.x,
            self.clipped_anchor[0],
            width,
        );
        let top = moved_axis(
            scroll.pane(GridAxis::Row, &rows),
            anchor.y,
            pointer.y,
            self.clipped_anchor[1],
            height,
        );
        [left, top, left + width, top + height]
    }
}

fn moved_axis(
    pane: PaneAxis<'_>,
    anchor: Pixels,
    pointer: Pixels,
    clipped: bool,
    length: f64,
) -> f64 {
    let divider = pane.divider();
    let offset = if clipped && anchor < divider && pointer >= divider {
        // A drawing can start behind the frozen divider while its body is still visible.
        // Keep that hidden anchor in the scrolling pane until the grab point crosses it.
        let behind_divider = f64::from(f32::from(pointer - anchor)) / pane.scale;
        (pane.worksheet_offset_at(pointer) - behind_divider).max(pane.metrics.offset_of(pane.fixed))
    } else {
        pane.worksheet_offset_at(anchor)
    };
    offset.clamp(0., (pane.metrics.total_extent() - length).max(0.))
}

fn drawing_marker(x: f64, y: f64, columns: &AxisMetrics, rows: &AxisMetrics) -> DrawingMarker {
    let cell = (rows.index_at(y), columns.index_at(x));
    DrawingMarker {
        cell,
        offset: (
            (x - columns.offset_of(cell.1)) as f32,
            (y - rows.offset_of(cell.0)) as f32,
        ),
    }
}

pub(super) fn capture_drawing_motion(window: &mut Window, editor: WeakEntity<OfficeView>) {
    window.on_mouse_event(move |event: &MouseMoveEvent, phase, _, cx| {
        if phase != DispatchPhase::Capture || !event.dragging() {
            return;
        }
        let _ = editor.update(cx, |view, cx| {
            let pointer = &view.sheets.grid.scroll.pointer;
            let next = match pointer.get() {
                GridPointer::MoveDrawing(mut drag) if drag.position != event.position => {
                    drag.position = event.position;
                    GridPointer::MoveDrawing(drag)
                }
                GridPointer::ResizeDrawing(mut drag) if drag.position != event.position => {
                    drag.position = event.position;
                    GridPointer::ResizeDrawing(drag)
                }
                GridPointer::RotateDrawing(mut drag)
                    if drag.position != event.position || drag.snap != event.modifiers.shift =>
                {
                    drag.position = event.position;
                    drag.snap = event.modifiers.shift;
                    GridPointer::RotateDrawing(drag)
                }
                _ => return,
            };
            pointer.set(next);
            cx.notify();
        });
    });
}

impl SheetGrid {
    pub(crate) fn clear_drawing_selection(&self) -> bool {
        self.scroll.selected_drawing.take().is_some()
    }
}

impl OfficeView {
    pub(crate) fn has_selected_drawing(&self) -> bool {
        self.sheets
            .grid
            .scroll
            .selected_drawing
            .get()
            .is_some_and(|object| {
                self.workbook_session()
                    .is_some_and(|book| book.has_drawing(self.index, object))
            })
    }

    pub(super) fn finish_drawing_rotation(
        &mut self,
        drag: RotationDrag,
        event: &MouseUpEvent,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        cx.notify();
        if self.index == drag.sheet
            && self.history.revision() == drag.revision
            && self.allow_navigation(cx)
        {
            let angle = drag.angle_at(event.position, event.modifiers.shift);
            self.commit_sheet_format(w, cx, move |book, sheet| {
                book.rotate_drawing(sheet, drag.object, angle)
            });
        }
    }

    pub(super) fn finish_drawing_move(
        &mut self,
        drag: DrawingMove,
        position: Point<Pixels>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        cx.notify();
        if self.index != drag.sheet
            || self.history.revision() != drag.revision
            || !self.allow_navigation(cx)
        {
            return;
        }
        let scroll = &self.sheets.grid.scroll;
        let edges = drag.edges_at(position, scroll);
        if edges == drag.edges {
            return;
        }
        let (start, end) = {
            let columns = scroll.col_axis.borrow();
            let rows = scroll.row_axis.borrow();
            let [left, top, right, bottom] = edges;
            (
                drawing_marker(left, top, &columns, &rows),
                drawing_marker(right, bottom, &columns, &rows),
            )
        };
        self.commit_sheet_format(w, cx, move |book, sheet| {
            book.move_drawing(sheet, drag.object, start, end)
        });
    }

    pub(super) fn finish_drawing_resize(
        &mut self,
        drag: DrawingDrag,
        position: Point<Pixels>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        cx.notify();
        if self.index != drag.sheet
            || self.history.revision() != drag.revision
            || !self.allow_navigation(cx)
        {
            return;
        }
        let (start, end, size) = {
            let scroll = &self.sheets.grid.scroll;
            let columns = scroll.col_axis.borrow();
            let rows = scroll.row_axis.borrow();
            let edges = drag.edges_at(position, [columns.total_extent(), rows.total_extent()]);
            if edges == drag.edges {
                return;
            }
            let [left, top, right, bottom] = edges;
            (
                drawing_marker(left, top, &columns, &rows),
                drawing_marker(right, bottom, &columns, &rows),
                ((right - left) as f32, (bottom - top) as f32),
            )
        };
        self.commit_sheet_format(w, cx, move |book, sheet| {
            book.resize_drawing(sheet, drag.object, start, end, size)
        });
    }
}

impl GridFrame {
    pub(super) fn worksheet_drawings(
        &self,
        columns: &AxisMetrics,
        rows: &AxisMetrics,
        position: impl Fn((u32, u32), (f32, f32), (f32, f32)) -> (Bounds<Pixels>, Bounds<Pixels>),
        foreground: Hsla,
    ) -> Vec<AnyElement> {
        let geometry = |object, anchor, offset, size: (f32, f32), end: Option<DrawingMarker>| {
            let (row, col) = anchor;
            let (x, y): (f32, f32) = offset;
            let left = columns.offset_of(col) + f64::from(x);
            let top = rows.offset_of(row) + f64::from(y);
            let (right, bottom) =
                end.map_or((left + f64::from(size.0), top + f64::from(size.1)), |end| {
                    (
                        columns.offset_of(end.cell.1) + f64::from(end.offset.0),
                        rows.offset_of(end.cell.0) + f64::from(end.offset.1),
                    )
                });
            let edges = [left, top, right, bottom];
            let drag = match self.grid.scroll.pointer.get() {
                GridPointer::ResizeDrawing(drag)
                    if drag.object == object && drag.sheet == self.sheet =>
                {
                    Some(drag)
                }
                _ => None,
            };
            let preview = match self.grid.scroll.pointer.get() {
                GridPointer::MoveDrawing(drag)
                    if drag.object == object && drag.sheet == self.sheet =>
                {
                    drag.edges_at(drag.position, &self.grid.scroll)
                }
                _ => drag.map_or(edges, |drag| {
                    drag.edges_at(drag.position, [columns.total_extent(), rows.total_extent()])
                }),
            };
            let [left, top, right, bottom] = preview;
            if right <= left || bottom <= top {
                return None;
            }
            let marker = if preview[..2] == edges[..2] {
                DrawingMarker {
                    cell: anchor,
                    offset,
                }
            } else {
                drawing_marker(left, top, columns, rows)
            };
            let angle = self.book.drawing_rotation(self.sheet, object).unwrap_or(0.);
            let (clip, rect) = position(
                marker.cell,
                marker.offset,
                ((right - left) as f32, (bottom - top) as f32),
            );
            if clip
                .intersect(&rotated_bounds(box_frame(rect, angle)))
                .is_empty()
            {
                return None;
            }
            Some(DrawingGeometry {
                object,
                edges,
                clip,
                rect,
                angle,
                drag,
            })
        };

        let mut drawings = Vec::new();
        let zoom = self.zoom / 100.;
        for (index, chart) in self.book.worksheet_charts(self.sheet).iter().enumerate() {
            if let Some(geometry) = geometry(
                DrawingObject::Chart(index),
                chart.anchor,
                chart.offset,
                chart.size,
                chart.end,
            ) && let Ok(data) = self.book.worksheet_chart_data(self.sheet, chart)
            {
                let body =
                    super::super::sheets::chart_tools::placed_chart(chart, data, geometry.rect);
                drawings.push(self.drawing_element(geometry, body.into_any_element()));
            }
        }
        for (index, picture) in self.book.worksheet_pictures(self.sheet).iter().enumerate() {
            if let Some(geometry) = geometry(
                DrawingObject::Picture(index),
                picture.anchor,
                picture.offset,
                picture.size,
                picture.end,
            ) {
                let format = match picture.format {
                    skaf_sheets_engine::PictureFormat::Png => ImageFormat::Png,
                    skaf_sheets_engine::PictureFormat::Jpeg => ImageFormat::Jpeg,
                };
                let linked = picture.link().and_then(|link| {
                    let sheet = self.book.picture_link_sheet(link)?;
                    Some(linked_picture::Source {
                        book: self.book.clone(),
                        sheet,
                        range: link.range,
                    })
                });
                let body = GridPicture {
                    index,
                    format,
                    bytes: picture.bytes.clone(),
                    rect: geometry.rect,
                    angle: geometry.angle,
                    linked,
                };
                drawings.push(self.drawing_element(geometry, body.into_any_element()));
            }
        }
        for (index, shape) in self.book.worksheet_shapes(self.sheet).iter().enumerate() {
            if let Some(geometry) = geometry(
                DrawingObject::Shape(index),
                shape.anchor,
                shape.offset,
                shape.size,
                shape.end,
            ) {
                let body = super::super::sheets::drawing_tools::worksheet_shape(
                    shape,
                    geometry.rect,
                    zoom,
                    geometry.angle,
                );
                drawings.push(self.drawing_element(geometry, body.into_any_element()));
            }
        }
        for (index, equation) in self.book.worksheet_equations(self.sheet).iter().enumerate() {
            if let Some(geometry) = geometry(
                DrawingObject::Equation(index),
                equation.anchor,
                equation.offset,
                equation.size,
                equation.end,
            ) {
                let body = super::super::sheets::equations::worksheet_equation(
                    equation,
                    geometry.rect,
                    zoom,
                    foreground,
                    geometry.angle,
                );
                drawings.push(self.drawing_element(geometry, body.into_any_element()));
            }
        }
        drawings
    }

    fn drawing_element(&self, geometry: DrawingGeometry, body: AnyElement) -> AnyElement {
        let DrawingGeometry {
            object,
            edges,
            clip,
            rect,
            angle,
            drag,
        } = geometry;
        let selected = self.drawing_selection == Some(object);
        let sheet = self.sheet;
        let revision = self.revision;
        let accent = selection_accent(self.colors);
        let frame = box_frame(rect, angle);
        let mut elements = vec![body];
        if self.drawing_interactive {
            elements.push(self.drawing_hit_surface(object, frame, rect.origin, edges, clip));
        }
        if selected {
            let kind = match object {
                DrawingObject::Chart(_) => "chart",
                DrawingObject::Picture(_) => "picture",
                DrawingObject::Shape(_) => "shape",
                DrawingObject::Equation(_) => "equation",
            };
            let preview = match self.grid.scroll.pointer.get() {
                GridPointer::RotateDrawing(turn)
                    if turn.sheet == sheet && turn.object == object =>
                {
                    BoxFrame {
                        angle: f64::from(turn.angle_at(turn.position, turn.snap)),
                        ..frame
                    }
                }
                _ => frame,
            };
            let rotatable = !matches!(object, DrawingObject::Chart(_));
            let origin = coordinates(clip.origin);
            let local_frame = BoxFrame {
                center: [preview.center[0] - origin[0], preview.center[1] - origin[1]],
                ..preview
            };
            let (stem, knob) = local_frame.rotation_handle(
                1.,
                [
                    f64::from(f32::from(clip.size.width)),
                    f64::from(f32::from(clip.size.height)),
                ],
            );
            let stem = pixels([stem[0] + origin[0], stem[1] + origin[1]]);
            let knob = pixels([knob[0] + origin[0], knob[1] + origin[1]]);
            elements.push(
                canvas(
                    |_, _, _| (),
                    move |bounds, _, w, _| {
                        let mut outline = preview.outline_path(bounds.origin, 1.);
                        if rotatable {
                            outline.move_to(bounds.origin + stem);
                            outline.line_to(bounds.origin + knob);
                        }
                        if let Ok(path) = outline.build() {
                            w.paint_path(path, accent);
                        }
                    },
                )
                .absolute()
                .inset_0()
                .size_full()
                .into_any_element(),
            );
            let scale = f64::from(self.zoom) / 100.;
            elements.extend(GRIPS.map(|direction| {
                let at = pixels(preview.grip(direction));
                let active = drag.is_some_and(|drag| drag.direction == direction);
                let editor = self.editor.clone();
                resize_handle(at, accent, active)
                    .debug_selector(move || {
                        format!("sheet-{kind}-resize-{}-{}", direction[0], direction[1])
                    })
                    .when(self.drawing_interactive, |handle| {
                        handle
                            .block_mouse_except_scroll()
                            .cursor(Control::Resize(direction).cursor(preview.angle))
                            .on_mouse_down(MouseButton::Left, move |event, w, cx| {
                                start_drawing_drag(
                                    &editor,
                                    sheet,
                                    revision,
                                    w,
                                    cx,
                                    GridPointer::ResizeDrawing(DrawingDrag {
                                        sheet,
                                        object,
                                        revision,
                                        edges,
                                        direction,
                                        origin: event.position,
                                        position: event.position,
                                        scale,
                                        angle,
                                    }),
                                );
                            })
                    })
                    .into_any_element()
            }));
            if rotatable {
                let interactive = self.drawing_interactive;
                let editor = self.editor.clone();
                elements.push(
                    canvas(
                        move |bounds, w, _| {
                            let center = bounds.origin + knob;
                            (
                                bounds.origin,
                                w.insert_hitbox(
                                    Bounds::new(
                                        center - point(px(7.), px(7.)),
                                        size(px(14.), px(14.)),
                                    ),
                                    HitboxBehavior::Normal,
                                ),
                            )
                        },
                        move |_, (origin, hitbox), w, _| {
                            if interactive {
                                w.set_cursor_style(CursorStyle::OpenHand, &hitbox);
                                w.on_mouse_event(move |event: &MouseDownEvent, phase, w, cx| {
                                    if phase == DispatchPhase::Bubble
                                        && event.button == MouseButton::Left
                                        && hitbox.is_hovered(w)
                                    {
                                        let [x, y] = coordinates(origin);
                                        let absolute = BoxFrame {
                                            center: [frame.center[0] + x, frame.center[1] + y],
                                            ..frame
                                        };
                                        start_drawing_drag(
                                            &editor,
                                            sheet,
                                            revision,
                                            w,
                                            cx,
                                            GridPointer::RotateDrawing(RotationDrag {
                                                sheet,
                                                object,
                                                revision,
                                                frame: absolute,
                                                origin: event.position,
                                                position: event.position,
                                                snap: event.modifiers.shift,
                                            }),
                                        );
                                    }
                                });
                            }
                        },
                    )
                    .absolute()
                    .inset_0()
                    .size_full()
                    .into_any_element(),
                );
                elements.push(
                    div()
                        .absolute()
                        .left(knob.x - px(7.))
                        .top(knob.y - px(7.))
                        .size(px(14.))
                        .rounded_full()
                        .bg(accent)
                        .flex()
                        .items_center()
                        .justify_center()
                        .text_color(gpui::white())
                        .child(ui::icon("rotate-handle", 10.))
                        .debug_selector(move || format!("sheet-{kind}-rotate"))
                        .into_any_element(),
                );
            }
        }
        frozen::pane_text(clip, elements).into_any_element()
    }

    fn drawing_hit_surface(
        &self,
        object: DrawingObject,
        frame: BoxFrame,
        anchor: Point<Pixels>,
        edges: [f64; 4],
        clip: Bounds<Pixels>,
    ) -> AnyElement {
        let bounds = rotated_bounds(frame);
        let editor = self.editor.clone();
        let sheet = self.sheet;
        let revision = self.revision;
        let clipped_anchor = [anchor.x < clip.left(), anchor.y < clip.top()];
        let moving = matches!(self.grid.scroll.pointer.get(), GridPointer::MoveDrawing(drag) if drag.object == object && drag.started());
        canvas(
            move |absolute, w, _| w.insert_hitbox(absolute, HitboxBehavior::Normal),
            move |absolute, hitbox, w, _| {
                let offset = absolute.origin - bounds.origin;
                w.set_cursor_style(
                    if moving {
                        CursorStyle::ClosedHand
                    } else {
                        CursorStyle::OpenHand
                    },
                    &hitbox,
                );
                w.on_mouse_event(move |event: &MouseDownEvent, phase, w, cx| {
                    if phase != DispatchPhase::Bubble
                        || event.button != MouseButton::Left
                        || !hitbox.is_hovered(w)
                    {
                        return;
                    }
                    let [x, y] = frame.local(coordinates(event.position - offset));
                    if !(0. ..=frame.size[0]).contains(&x) || !(0. ..=frame.size[1]).contains(&y) {
                        return;
                    }
                    let _ = editor.update(cx, |view, cx| {
                        if view.index == sheet
                            && view.history.revision() == revision
                            && view.allow_navigation(cx)
                        {
                            view.dismiss_sheet_comment(w, cx);
                            let scroll = &view.sheets.grid.scroll;
                            scroll.selected_drawing.set(Some(object));
                            scroll.pointer.set(GridPointer::MoveDrawing(DrawingMove {
                                sheet,
                                object,
                                revision,
                                edges,
                                origin: event.position,
                                position: event.position,
                                screen_anchor: scroll.viewport_bounds().origin + anchor,
                                clipped_anchor,
                            }));
                            view.sheets.grid.focus(w, cx);
                            cx.notify();
                        }
                    });
                    w.prevent_default();
                    cx.stop_propagation();
                });
            },
        )
        .absolute()
        .left(bounds.left())
        .top(bounds.top())
        .w(bounds.size.width)
        .h(bounds.size.height)
        .into_any_element()
    }
}

fn start_drawing_drag(
    editor: &WeakEntity<OfficeView>,
    sheet: usize,
    revision: u64,
    w: &mut Window,
    cx: &mut App,
    pointer: GridPointer,
) {
    let _ = editor.update(cx, |view, cx| {
        if view.index == sheet && view.history.revision() == revision && view.allow_navigation(cx) {
            view.sheets.grid.scroll.pointer.set(pointer);
            cx.notify();
        }
    });
    w.prevent_default();
    cx.stop_propagation();
}

struct DrawingGeometry {
    object: DrawingObject,
    edges: [f64; 4],
    clip: Bounds<Pixels>,
    rect: Bounds<Pixels>,
    angle: f32,
    drag: Option<DrawingDrag>,
}

#[cfg(test)]
mod tests;
