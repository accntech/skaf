use std::{rc::Rc, time::Duration};

use gpui::{prelude::*, *};

use super::{
    CellRange, GridScroll, InsertAxis, OfficeView, PaintOverlay, Position, SheetGrid,
    paint_grid_formatting, paint_gridlines, paint_overlay,
};
use crate::render::SheetShift;

#[cfg(test)]
mod tests;

pub(super) const DURATION: Duration = Duration::from_millis(180);
pub(super) const MAX_TRAVEL: f32 = 160.;

#[derive(Clone, Copy)]
pub(super) struct ShiftMotion {
    sheet: usize,
    revision: u64,
    range: CellRange,
    axis: InsertAxis,
    insert: bool,
    removed_extent: f64,
    started: std::time::Instant,
}

pub(crate) struct SheetShiftAnimation {
    sheet: usize,
    range: CellRange,
    axis: InsertAxis,
    removed_extent: Option<f64>,
}

impl SheetShift {
    pub(crate) fn prepare_animation(
        &self,
        view: &OfficeView,
        forward: bool,
        cx: &App,
    ) -> Option<SheetShiftAnimation> {
        let sheet = view.displayed_sheet();
        if cx.reduce_motion() || !self.sheets.contains(&sheet) {
            return None;
        }
        let removed_extent = if self.insert == forward {
            None
        } else {
            let book = view.workbook_session()?;
            view.sheets.grid.sync_sheet(sheet, book.sheet_layout(sheet));
            Some(view.sheets.grid.shift_extent(self.range, self.axis))
        };
        Some(SheetShiftAnimation {
            sheet,
            range: self.range,
            axis: self.axis,
            removed_extent,
        })
    }
}

impl SheetShiftAnimation {
    pub(crate) fn play(self, view: &OfficeView, cx: &App) {
        if self.sheet == view.displayed_sheet() {
            view.sheets.grid.animate_shift(
                (self.sheet, view.history.revision()),
                self.range,
                self.axis,
                self.removed_extent,
                cx,
            );
        }
    }
}

impl SheetGrid {
    pub(crate) fn cancel_shift_motion(&self) {
        self.scroll.shift_motion.set(None);
        self.scroll.move_motion.set(None);
    }

    fn shift_extent(&self, range: CellRange, axis: InsertAxis) -> f64 {
        let (axis, first, last) = match axis {
            InsertAxis::Down => (&self.scroll.row_axis, range.first.0, range.last.0),
            InsertAxis::Right => (&self.scroll.col_axis, range.first.1, range.last.1),
        };
        let axis = axis.borrow();
        axis.offset_of(last + 1) - axis.offset_of(first)
    }

    fn animate_shift(
        &self,
        (sheet, revision): (usize, u64),
        range: CellRange,
        axis: InsertAxis,
        removed_extent: Option<f64>,
        cx: &App,
    ) {
        self.cancel_shift_motion();
        self.scroll
            .shift_motion
            .set((!cx.reduce_motion()).then(|| ShiftMotion {
                sheet,
                revision,
                range,
                axis,
                insert: removed_extent.is_none(),
                removed_extent: removed_extent.unwrap_or_default(),
                started: cx.background_executor().now(),
            }));
    }
}

impl GridScroll {
    pub(super) fn shift_frame(
        &self,
        sheet: usize,
        revision: u64,
        viewport: Bounds<Pixels>,
        rect_of: &impl Fn(u32, u32, u32, u32) -> Bounds<Pixels>,
        window: &Window,
        cx: &App,
    ) -> Option<ShiftFrame> {
        let motion = self.shift_motion.get()?;
        let elapsed = cx
            .background_executor()
            .now()
            .saturating_duration_since(motion.started);
        if motion.sheet != sheet
            || motion.revision != revision
            || elapsed >= DURATION
            || cx.reduce_motion()
        {
            self.shift_motion.set(None);
            return None;
        }
        let scale = self.scale();
        let range = motion.range;
        let rect = rect_of(range.first.0, range.first.1, range.last.0, range.last.1);
        let remaining = 1. - ui::motion::ease_out(elapsed.as_secs_f32() / DURATION.as_secs_f32());
        let distance = |inserted: Pixels| {
            let travel = if motion.insert {
                inserted
            } else {
                px((motion.removed_extent * scale) as f32)
            };
            travel.min(px(MAX_TRAVEL)) * remaining * if motion.insert { -1. } else { 1. }
        };
        let (band, source_start, offset) = match motion.axis {
            InsertAxis::Down => (
                Bounds::new(
                    rect.origin,
                    size(
                        rect.size.width,
                        (viewport.bottom() - rect.top()).max(px(0.)),
                    ),
                ),
                if motion.insert {
                    rect.bottom()
                } else {
                    rect.top()
                },
                point(px(0.), distance(rect.size.height)),
            ),
            InsertAxis::Right => (
                Bounds::new(
                    rect.origin,
                    size(
                        (viewport.right() - rect.left()).max(px(0.)),
                        rect.size.height,
                    ),
                ),
                if motion.insert {
                    rect.right()
                } else {
                    rect.left()
                },
                point(distance(rect.size.width), px(0.)),
            ),
        };
        let band = band.intersect(&viewport);
        if band.is_empty() || offset == Point::default() {
            return None;
        }
        let mut content = band;
        match motion.axis {
            InsertAxis::Down => {
                content.origin.y = band.top().max(source_start + offset.y);
                content.size.height = (band.bottom() - content.top()).max(px(0.));
            }
            InsertAxis::Right => {
                content.origin.x = band.left().max(source_start + offset.x);
                content.size.width = (band.right() - content.left()).max(px(0.));
            }
        }
        window.request_animation_frame();
        Some(ShiftFrame {
            motion,
            band,
            content,
            offset,
            selection_opacity: 0.2 + 0.8 * (1. - remaining).powi(4),
        })
    }
}

#[derive(Clone, Copy)]
pub(super) struct ShiftFrame {
    motion: ShiftMotion,
    band: Bounds<Pixels>,
    content: Bounds<Pixels>,
    pub(super) offset: Point<Pixels>,
    pub(super) selection_opacity: f32,
}

impl ShiftFrame {
    pub(super) fn moves(self, (row, column): Position) -> bool {
        let ShiftMotion {
            range,
            axis,
            insert,
            ..
        } = self.motion;
        match axis {
            InsertAxis::Down => {
                (range.first.1..=range.last.1).contains(&column)
                    && row
                        >= if insert {
                            range.last.0 + 1
                        } else {
                            range.first.0
                        }
            }
            InsertAxis::Right => {
                (range.first.0..=range.last.0).contains(&row)
                    && column
                        >= if insert {
                            range.last.1 + 1
                        } else {
                            range.first.1
                        }
            }
        }
    }

    pub(super) fn shows(self, position: Position, bounds: Bounds<Pixels>) -> bool {
        self.moves(position) && !(bounds + self.offset).intersect(&self.content).is_empty()
    }

    pub(super) fn layer(
        self,
        paint: Rc<PaintOverlay>,
        text: Vec<AnyElement>,
        spill_bounds: Vec<Bounds<Pixels>>,
        sheet_bg: Rgba,
    ) -> Div {
        let background = paint.clone();
        div()
            .absolute()
            .inset_0()
            .when(!self.motion.insert, |layer| {
                layer.child(
                    canvas(
                        |_, _, _| (),
                        move |bounds, _, window, _| {
                            paint_motion_gap(bounds, self.band, &background, sheet_bg, window);
                        },
                    )
                    .absolute()
                    .inset_0(),
                )
            })
            // During insertions, the moving cells uncover the new or restored cells.
            .child(translated_cells(
                self.content,
                self.offset,
                paint,
                text,
                spill_bounds,
                sheet_bg,
                "sheet-structure-moving-cells",
            ))
    }
}

pub(super) fn paint_motion_gap(
    bounds: Bounds<Pixels>,
    gap: Bounds<Pixels>,
    paint: &PaintOverlay,
    sheet_bg: Rgba,
    window: &mut Window,
) {
    let gap = gap + bounds.origin;
    window.with_content_mask(Some(ContentMask { bounds: gap }), |window| {
        window.paint_quad(fill(gap, sheet_bg));
        paint_gridlines(bounds, paint, &[], sheet_bg, window);
    });
}

pub(super) fn translated_cells(
    content: Bounds<Pixels>,
    offset: Point<Pixels>,
    paint: Rc<PaintOverlay>,
    text: Vec<AnyElement>,
    spill: Vec<Bounds<Pixels>>,
    sheet_bg: Rgba,
    selector: &'static str,
) -> Div {
    let background = paint.clone();
    let spill: Vec<_> = spill.into_iter().map(|bounds| bounds + offset).collect();
    div()
        .absolute()
        .inset_0()
        .when(!content.is_empty(), |layer| {
            layer
                .child(
                    canvas(
                        |_, _, _| (),
                        move |bounds, _, window, _| {
                            let clip = content + bounds.origin;
                            window.with_content_mask(
                                Some(ContentMask { bounds: clip }),
                                |window| {
                                    window.paint_quad(fill(clip, sheet_bg));
                                    // The grid runs through the viewport. Only the workbook
                                    // formatting follows the moving cells.
                                    paint_gridlines(bounds, &background, &spill, sheet_bg, window);
                                    paint_grid_formatting(
                                        bounds.origin + offset,
                                        &background,
                                        sheet_bg,
                                        window,
                                    );
                                },
                            );
                        },
                    )
                    .absolute()
                    .inset_0(),
                )
                .child(
                    div()
                        .absolute()
                        .left(content.left())
                        .top(content.top())
                        .w(content.size.width)
                        .h(content.size.height)
                        .overflow_hidden()
                        .child(
                            div()
                                .debug_selector(move || selector.into())
                                .absolute()
                                .left(offset.x - content.left())
                                .top(offset.y - content.top())
                                .size_full()
                                .children(text),
                        ),
                )
                .child(
                    canvas(
                        |_, _, _| (),
                        move |bounds, _, window, _| {
                            let clip = content + bounds.origin;
                            window.with_content_mask(
                                Some(ContentMask { bounds: clip }),
                                |window| {
                                    paint_overlay(bounds + offset, &paint, window);
                                },
                            );
                        },
                    )
                    .absolute()
                    .inset_0(),
                )
        })
}
