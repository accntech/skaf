use std::time::Instant;

use super::*;

const EDGE_ZONE: Pixels = px(24.);
const SETTLE_DURATION: Duration = Duration::from_millis(170);

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct SheetTabDrag {
    editor: EntityId,
    from: usize,
}

#[derive(Default)]
pub(super) enum SheetTabDragState {
    #[default]
    Idle,
    Dragging(Pickup),
    Settling(Settle),
}

#[derive(Clone, Copy)]
pub(super) struct Pickup {
    drag: SheetTabDrag,
    pointer: Point<Pixels>,
    grab_x: Pixels,
    scroll_frame: Option<Instant>,
}

pub(super) struct Settle {
    from: usize,
    to: usize,
    width: Pixels,
    dragged_offset: Pixels,
    started: Instant,
}

impl Settle {
    fn elapsed(&self, cx: &App) -> Duration {
        cx.background_executor()
            .now()
            .saturating_duration_since(self.started)
    }
}

impl SheetTabDragState {
    fn pickup(&self) -> Option<Pickup> {
        match self {
            Self::Dragging(pickup) => Some(*pickup),
            Self::Idle | Self::Settling(_) => None,
        }
    }

    fn take_pickup(&mut self) -> Option<Pickup> {
        let pickup = self.pickup()?;
        *self = Self::Idle;
        Some(pickup)
    }

    fn settle(&self) -> Option<&Settle> {
        match self {
            Self::Settling(settle) => Some(settle),
            Self::Idle | Self::Dragging(_) => None,
        }
    }

    pub(super) fn is_dragging(&self, index: usize) -> bool {
        self.pickup()
            .is_some_and(|pickup| pickup.drag.from == index)
    }

    pub(super) fn settle_progress(&self, window: &Window, cx: &App) -> Option<f32> {
        let settle = self.settle()?;
        window.request_animation_frame();
        Some(ui::motion::ease_out(
            settle.elapsed(cx).as_secs_f32() / SETTLE_DURATION.as_secs_f32(),
        ))
    }

    pub(super) fn offset(&self, index: usize, progress: f32) -> Pixels {
        let Some(settle) = self.settle() else {
            return px(0.);
        };
        let offset = if index == settle.to {
            settle.dragged_offset
        } else if (settle.from..settle.to).contains(&index) {
            settle.width
        } else if (settle.to + 1..=settle.from).contains(&index) {
            -settle.width
        } else {
            px(0.)
        };
        offset * (1. - progress)
    }
}

struct TabPreview {
    name: SharedString,
    width: Pixels,
    colors: Colors,
}

impl Render for TabPreview {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let c = self.colors;
        row()
            .debug_selector(|| "worksheet-tab-drag-preview".into())
            .relative()
            .top(-px(31.))
            .w(self.width)
            .h(px(27.))
            .px_3()
            .rounded(px(5.))
            .border_1()
            .border_color(c.accent)
            .bg(c.bg)
            .text_color(c.fg)
            .text_size(px(12.))
            .font_weight(FontWeight::SEMIBOLD)
            .shadow_md()
            .child(div().min_w_0().truncate().child(self.name.clone()))
    }
}

impl OfficeView {
    pub(super) fn can_drag_sheet_tabs(&self, cx: &App) -> bool {
        self.workbook_session()
            .is_some_and(WorkbookSession::can_move_sheets)
            && self.visible_worksheet_indices().nth(1).is_some()
            && !self.busy()
            && !self.draft_changed(cx)
            && !self.browsing_formula_sheet()
            && !self.sheets.grid.inline_active()
            && !self.sheets.grid.resizing()
    }

    pub(in crate::render) fn sync_sheet_tab_drag(
        &mut self,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self
            .sheets
            .tab_drag
            .settle()
            .is_some_and(|settle| cx.reduce_motion() || settle.elapsed(cx) >= SETTLE_DURATION)
        {
            self.sheets.tab_drag = SheetTabDragState::Idle;
        }
        if matches!(self.sheets.tab_drag, SheetTabDragState::Dragging(_)) {
            if !cx.has_active_drag() {
                self.sheets.tab_drag = SheetTabDragState::Idle;
            } else if !self.can_drag_sheet_tabs(cx) {
                self.cancel_sheet_tab_drag(w, cx);
            }
        }
    }

    pub(super) fn draggable_sheet_tab(
        &self,
        mut tab: Button,
        from: usize,
        name: &str,
        colors: Colors,
        cx: &Context<Self>,
    ) -> Button {
        let editor = cx.weak_entity();
        let name = SharedString::from(name.to_owned());
        tab.interactivity().on_drag(
            SheetTabDrag {
                editor: cx.entity_id(),
                from,
            },
            move |drag, grab, w, cx| {
                let drag = *drag;
                let pointer = w.mouse_position();
                let width = editor
                    .update(cx, |view, cx| {
                        let width = view.visible_worksheet_indices().position(|index| index == from)
                            .and_then(|slot| view.sheets.tabs.bounds_for_item(slot))
                            .map_or(px(80.), |tab| tab.size.width);
                        view.sheets.tab_drag = SheetTabDragState::Dragging(Pickup {
                            drag,
                            pointer,
                            grab_x: grab.x,
                            scroll_frame: None,
                        });
                        view.start_tab_autoscroll(w, cx);
                        // GPUI registers the active drag after the preview callback returns.
                        cx.defer_in(w, move |view, w, cx| {
                            if let Some(pickup) = view.sheets.tab_drag.pickup()
                                && pickup.drag == drag
                            {
                                view.update_sheet_tab_drag_cursor(pickup.pointer, w, cx);
                            }
                        });
                        cx.notify();
                        width
                    })
                    .unwrap_or(px(80.));
                cx.new(|_| TabPreview {
                    name: name.clone(),
                    width,
                    colors,
                })
            },
        );
        tab
    }

    pub(super) fn move_sheet_tab_drag(
        &mut self,
        event: &DragMoveEvent<SheetTabDrag>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let SheetTabDragState::Dragging(pickup) = &mut self.sheets.tab_drag
            && pickup.drag == *event.drag(cx)
        {
            pickup.pointer = event.event.position;
            self.update_sheet_tab_drag_cursor(event.event.position, w, cx);
            self.start_tab_autoscroll(w, cx);
            cx.notify();
        }
    }

    fn update_sheet_tab_drag_cursor(&self, pointer: Point<Pixels>, w: &mut Window, cx: &mut App) {
        let cursor = if self.sheets.tabs.bounds().contains(&pointer) {
            CursorStyle::ClosedHand
        } else {
            CursorStyle::OperationNotAllowed
        };
        if cx.active_drag_cursor_style() != Some(cursor) {
            cx.set_active_drag_cursor_style(cursor, w);
        }
    }

    pub(super) fn drop_sheet_tab(
        &mut self,
        drag: &SheetTabDrag,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(pickup) = self
            .sheets
            .tab_drag
            .pickup()
            .filter(|pickup| pickup.drag == *drag)
        else {
            return;
        };
        self.sheets.tab_drag = SheetTabDragState::Idle;
        cx.stop_propagation();
        cx.notify();
        if !self.can_drag_sheet_tabs(cx) {
            return;
        }
        let visible = self.visible_worksheet_indices().collect::<Vec<_>>();
        let Some(from_slot) = visible.iter().position(|&index| index == drag.from) else {
            return;
        };
        let pointer = w.mouse_position();
        let tabs = &self.sheets.tabs;
        let Some(boundary) = drop_boundary(tabs, visible.len(), pointer) else {
            return;
        };
        let from = drag.from;
        let to_slot = boundary - usize::from(from_slot < boundary);
        if from_slot == to_slot {
            return;
        }
        let to = visible[to_slot];

        let settle = if cx.reduce_motion() {
            None
        } else {
            tabs.bounds_for_item(from_slot)
                .zip(tabs.bounds_for_item(to_slot))
                .map(|(source, target)| {
                    let left = if from < to {
                        target.right() - source.size.width
                    } else {
                        target.left()
                    };
                    Settle {
                        from,
                        to,
                        width: source.size.width,
                        dragged_offset: (pointer.x - pickup.grab_x - left - tabs.offset().x)
                            .clamp(-source.size.width, source.size.width),
                        started: cx.background_executor().now(),
                    }
                })
        };
        if self.move_sheet_tab(from, to, w, cx)
            && let Some(settle) = settle
        {
            self.sheets.tab_drag = SheetTabDragState::Settling(settle);
        }
    }

    pub(super) fn move_sheet_tab(&mut self, from: usize, to: usize, w: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(mut book) = self.workbook_session().cloned() else { return false };
        let old_names = book.sheet_names().to_vec();
        match book.move_sheet(from, to) {
            Ok(true) => {}
            Ok(false) => return false,
            Err(error) => {
                self.status = Some((true, error.to_string()));
                cx.notify();
                return false;
            }
        }
        let active = self.remap_sheet_views(&old_names, book.sheet_names());
        self.publish_sheet_tabs(book);
        self.set_worksheet_grouped(false);
        self.restore_sheet_view_at(active, false, w, cx);
        self.refresh_sheet_results(w, cx);
        true
    }

    pub(super) fn cancel_sheet_tab_drag(&mut self, w: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.sheets.tab_drag.take_pickup().is_none() {
            return false;
        }
        cx.stop_active_drag(w);
        cx.notify();
        true
    }

    pub(super) fn sheet_tab_drop_marker(
        &self,
        visible: &[usize],
        c: Colors,
    ) -> Option<impl IntoElement> {
        let pickup = self.sheets.tab_drag.pickup()?;
        let from = visible.iter().position(|&index| index == pickup.drag.from)?;
        let count = visible.len();
        let tabs = self.sheets.tabs.clone();
        Some(
            canvas(
                move |_, _, _| {
                    let boundary = drop_boundary(&tabs, count, pickup.pointer)?;
                    if boundary - usize::from(from < boundary) == from {
                        return None;
                    }
                    let edge = if boundary == count {
                        tabs.bounds_for_item(boundary - 1)?.right()
                    } else {
                        tabs.bounds_for_item(boundary)?.left()
                    } + tabs.offset().x;
                    let bounds = tabs.bounds();
                    let x = edge.clamp(bounds.left(), (bounds.right() - px(2.)).max(bounds.left()));
                    Some(Bounds::new(
                        point(x, bounds.top() + px(3.)),
                        size(px(2.), bounds.size.height - px(6.)),
                    ))
                },
                move |_, marker, w, _| {
                    if let Some(marker) = marker {
                        w.paint_quad(fill(marker, c.accent));
                    }
                },
            )
            .absolute()
            .inset_0(),
        )
    }

    fn start_tab_autoscroll(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if let SheetTabDragState::Dragging(pickup) = &mut self.sheets.tab_drag
            && pickup.scroll_frame.is_none()
            && tab_scroll_speed(&self.sheets.tabs, pickup.pointer) != 0.
        {
            pickup.scroll_frame = Some(cx.background_executor().now());
            cx.on_next_frame(w, OfficeView::autoscroll_sheet_tabs);
        }
    }

    fn autoscroll_sheet_tabs(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let SheetTabDragState::Dragging(pickup) = &mut self.sheets.tab_drag else {
            return;
        };
        let previous = pickup.scroll_frame.take();
        let tabs = &self.sheets.tabs;
        let speed = tab_scroll_speed(tabs, pickup.pointer);
        if !cx.has_active_drag() || speed == 0. {
            return;
        }
        let now = cx.background_executor().now();
        let seconds = previous
            .map_or(0., |then| now.saturating_duration_since(then).as_secs_f32())
            .min(0.05);
        let offset = tabs.offset();
        let x = (offset.x + px(speed * seconds)).clamp(-tabs.max_offset().x, px(0.));
        tabs.set_offset(point(x, offset.y));
        cx.notify();
        self.start_tab_autoscroll(w, cx);
    }
}

fn drop_boundary(tabs: &ScrollHandle, count: usize, pointer: Point<Pixels>) -> Option<usize> {
    if count == 0 || !tabs.bounds().contains(&pointer) {
        return None;
    }
    let x = pointer.x - tabs.offset().x;
    Some(
        (0..count)
            .find(|&tab| {
                tabs.bounds_for_item(tab)
                    .is_some_and(|bounds| x < bounds.center().x)
            })
            .unwrap_or(count),
    )
}

fn tab_scroll_speed(tabs: &ScrollHandle, pointer: Point<Pixels>) -> f32 {
    let bounds = tabs.bounds();
    if !bounds.contains(&pointer) || tabs.max_offset().x <= px(0.) {
        return 0.;
    }
    let zone = EDGE_ZONE.min(bounds.size.width * 0.5);
    if zone <= px(0.) {
        return 0.;
    }
    let left = pointer.x - bounds.left();
    let right = bounds.right() - pointer.x;
    if left < zone && tabs.offset().x < px(0.) {
        620. * (1. - left / zone)
    } else if right < zone && tabs.offset().x > -tabs.max_offset().x {
        -620. * (1. - right / zone)
    } else {
        0.
    }
}

#[cfg(test)]
mod tests;
