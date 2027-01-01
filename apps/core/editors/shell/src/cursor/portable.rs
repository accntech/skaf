use super::{WorksheetPointer, WorksheetTargets, worksheet_svg};
use gpui::{prelude::*, *};
use std::{cell::Cell, rc::Rc};

#[derive(Clone, Default)]
pub struct PaperCursor {
    presence: Rc<Cell<Presence>>,
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum Presence {
    #[default]
    InWindow,
    Outside,
}

impl PaperCursor {
    pub fn clear(&self) {
        self.presence.set(Presence::InWindow);
    }
}

impl WorksheetPointer {
    fn system_cursor(self) -> CursorStyle {
        match self {
            Self::Select | Self::Fill | Self::AlternateFill => CursorStyle::Crosshair,
            Self::SelectRow | Self::SelectColumn => CursorStyle::Arrow,
            Self::UnhideRow => CursorStyle::ResizeRow,
            Self::UnhideColumn => CursorStyle::ResizeColumn,
            Self::Move => CursorStyle::OpenHand,
            Self::Copy => CursorStyle::DragCopy,
        }
    }

    fn has_badge(self) -> bool {
        self != Self::Select
    }
}

pub(super) fn layers(
    cursor: PaperCursor,
    prepaint: impl FnOnce(Bounds<Pixels>, &mut Window, &mut App) -> WorksheetTargets + 'static,
) -> (AnyElement, Option<AnyElement>) {
    let targets = Rc::new(Cell::new(Vec::new()));
    let prepare_targets = targets.clone();
    let tracker = canvas(move |bounds, window, cx| prepare_targets.set(prepaint(bounds, window, cx)), |_, _, _, _| {}).absolute().inset_0();

    let overlay = canvas(
        |_, _, _| (),
        move |bounds, _, window, cx| {
            let targets = targets.take();
            let hovered = hovered_target(&targets, window);
            let painted = if cursor.presence.get() == Presence::Outside || !window.is_window_active() || cx.has_active_drag() {
                None
            } else if let Some((hit, pointer)) = hovered {
                window.set_cursor_style(pointer.system_cursor(), hit);
                if pointer.has_badge() {
                    paint_badge(pointer, bounds, window, cx);
                }
                Some(pointer)
            } else {
                None
            };

            let canvas_cursor = cursor.clone();
            window.on_mouse_event(move |_: &MouseMoveEvent, phase, window, cx| {
                if phase == DispatchPhase::Capture {
                    canvas_cursor.presence.set(Presence::InWindow);
                    let pointer = if window.is_window_active() && !cx.has_active_drag() {
                        hovered_target(&targets, window).map(|(_, pointer)| pointer)
                    } else {
                        None
                    };
                    if pointer != painted || pointer.is_some_and(WorksheetPointer::has_badge) {
                        window.refresh();
                    }
                }
            });
            window.on_mouse_event(move |_: &MouseExitEvent, phase, window, _| {
                if phase == DispatchPhase::Capture {
                    cursor.presence.set(Presence::Outside);
                    if painted.is_some() {
                        window.refresh();
                    }
                }
            });
        },
    )
    .absolute()
    .inset_0();

    (tracker.into_any_element(), Some(overlay.into_any_element()))
}

fn hovered_target<'a>(targets: &'a WorksheetTargets, window: &Window) -> Option<(&'a Hitbox, WorksheetPointer)> {
    let position = window.mouse_position();
    targets
        .iter()
        .rev()
        .find(|(hit, _)| hit.bounds.contains(&position) && hit.is_hovered(window))
        .and_then(|(hit, pointer)| pointer.map(|pointer| (hit, pointer)))
}

fn paint_badge(pointer: WorksheetPointer, area: Bounds<Pixels>, window: &mut Window, cx: &App) {
    let Some(bounds) = badge_bounds(window.mouse_position(), area) else {
        return;
    };
    let glyph = pointer.glyph();
    let Some(svg) = worksheet_svg(glyph) else {
        return;
    };
    window.paint_quad(quad(bounds, px(4.), white(), px(1.), rgb(0xaaaab0), BorderStyle::default()));
    let inset = px(2.);
    let icon = Bounds::new(bounds.origin + point(inset, inset), size(bounds.size.width - inset * 2., bounds.size.height - inset * 2.));
    let _ = window.paint_svg(icon, glyph.into(), Some(svg.as_bytes()), Default::default(), black(), cx);
}

fn badge_bounds(position: Point<Pixels>, area: Bounds<Pixels>) -> Option<Bounds<Pixels>> {
    let side = px(20.);
    let gap = px(12.);
    let anchor = |point: Pixels, start: Pixels, end: Pixels| {
        if point + gap + side <= end {
            Some(point + gap)
        } else if point - gap - side >= start {
            Some(point - gap - side)
        } else {
            None
        }
    };
    let x = anchor(position.x, area.left(), area.right())?;
    let y = anchor(position.y, area.top(), area.bottom())?;
    Some(Bounds::new(point(x, y), size(side, side)))
}

#[cfg(test)]
mod tests {
    use super::{PaperCursor, Presence, WorksheetPointer, badge_bounds, layers};
    use gpui::{Bounds, CursorStyle, point, px, size};

    #[test]
    fn fallback_layer_separates_hit_testing_from_badge_painting() {
        let cursor = PaperCursor::default();
        cursor.presence.set(Presence::Outside);
        cursor.clear();
        assert!(cursor.presence.get() == Presence::InWindow);
        let (_, badge) = layers(cursor, |_, _, _| Vec::new());
        assert!(badge.is_some());
        assert!(!WorksheetPointer::Select.has_badge());
        assert!(WorksheetPointer::Fill.has_badge());
        assert!(WorksheetPointer::AlternateFill.has_badge());
        assert_eq!(WorksheetPointer::UnhideRow.system_cursor(), CursorStyle::ResizeRow);
        assert_eq!(WorksheetPointer::UnhideColumn.system_cursor(), CursorStyle::ResizeColumn);
    }

    #[test]
    fn badges_stay_clear_of_the_pointer_at_sheet_edges() {
        let canvas = Bounds::new(point(px(10.), px(20.)), size(px(100.), px(80.)));
        assert_eq!(badge_bounds(point(px(10.), px(20.)), canvas).unwrap().origin, point(px(22.), px(32.)),);
        assert_eq!(badge_bounds(point(px(109.), px(99.)), canvas).unwrap().origin, point(px(77.), px(67.)),);
        let tiny = Bounds::new(canvas.origin, size(px(20.), px(20.)));
        assert_eq!(badge_bounds(canvas.origin, tiny), None);
    }
}
