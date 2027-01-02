use std::{rc::Rc, time::Instant};

use gpui::{prelude::*, *};

use super::{
    CellRange, GridScroll, InsertAxis, OfficeView, PaintOverlay, Position,
    shift_motion::{DURATION, MAX_TRAVEL, paint_motion_gap, translated_cells},
};
use crate::document::{GRID_COLUMNS, GRID_ROWS};

#[cfg(test)]
mod tests;

#[derive(Clone, Copy)]
pub(crate) struct SheetMove {
    pub(in crate::render) sheet: usize,
    pub(in crate::render) source: CellRange,
    pub(in crate::render) destination: CellRange,
    pub(in crate::render) insert: Option<InsertAxis>,
}

#[derive(Clone, Copy)]
pub(super) struct MoveMotion {
    edit: SheetMove,
    forward: bool,
    revision: u64,
    started: Instant,
}

pub(crate) struct SheetMoveAnimation(SheetMove, bool);

impl SheetMove {
    pub(crate) fn prepare_animation(
        &self,
        view: &OfficeView,
        forward: bool,
        cx: &App,
    ) -> Option<SheetMoveAnimation> {
        (view.displayed_sheet() == self.sheet && !cx.reduce_motion())
            .then_some(SheetMoveAnimation(*self, forward))
    }

    fn translations(self) -> Vec<(CellRange, CellRange)> {
        let Self {
            source,
            destination,
            insert,
            ..
        } = self;
        let mut bands = Vec::new();
        if let Some(axis) = insert {
            let (first, first_lane) = axis.coordinates(source.first);
            let (last, last_lane) = axis.coordinates(source.last);
            let (target, target_lane) = axis.coordinates(destination.first);
            let (_, target_last_lane) = axis.coordinates(destination.last);
            let (limit, _) = axis.coordinates((GRID_ROWS, GRID_COLUMNS));
            let length = last - first + 1;
            let mut lanes = [first_lane, last_lane + 1, target_lane, target_last_lane + 1];
            lanes.sort_unstable();
            // Split where cutting or inserting changes the coordinate mapping.
            let mut edges = [
                0,
                first,
                last + 1,
                target,
                (target + length).min(limit),
                limit,
            ];
            edges.sort_unstable();
            for lane in lanes.windows(2).filter(|pair| pair[0] < pair[1]) {
                for edge in edges.windows(2).filter(|pair| pair[0] < pair[1]) {
                    let from = axis.coordinates((edge[0], lane[0]));
                    if source.contains(from) {
                        continue;
                    }
                    let to = axis.shifted_cell(source, destination, false, from);
                    let (new, _) = axis.coordinates(to);
                    if to == from || new >= limit {
                        continue;
                    }
                    let count = (edge[1] - edge[0]).min(limit - new);
                    bands.push((
                        CellRange::new(from, axis.coordinates((edge[0] + count - 1, lane[1] - 1))),
                        CellRange::new(to, axis.coordinates((new + count - 1, lane[1] - 1))),
                    ));
                }
            }
        }
        // The selection travels on top of the cells it crosses.
        bands.push((source, destination));
        bands
    }
}

impl SheetMoveAnimation {
    pub(crate) fn play(self, view: &OfficeView, cx: &App) {
        if view.displayed_sheet() == self.0.sheet && !cx.reduce_motion() {
            view.sheets.grid.cancel_shift_motion();
            view.sheets.grid.scroll.move_motion.set(Some(MoveMotion {
                edit: self.0,
                forward: self.1,
                revision: view.history.revision(),
                started: cx.background_executor().now(),
            }));
        }
    }
}

impl GridScroll {
    pub(super) fn move_frame(
        &self,
        sheet: usize,
        revision: u64,
        viewport: Bounds<Pixels>,
        rect_of: &impl Fn(u32, u32, u32, u32) -> Bounds<Pixels>,
        window: &Window,
        cx: &App,
    ) -> Option<MoveFrame> {
        let motion = self.move_motion.get()?;
        let elapsed = cx
            .background_executor()
            .now()
            .saturating_duration_since(motion.started);
        if motion.edit.sheet != sheet
            || motion.revision != revision
            || elapsed >= DURATION
            || cx.reduce_motion()
        {
            self.move_motion.set(None);
            return None;
        }
        let progress = ui::motion::ease_out(elapsed.as_secs_f32() / DURATION.as_secs_f32());
        let rect =
            |range: CellRange| rect_of(range.first.0, range.first.1, range.last.0, range.last.1);
        let bands = motion
            .edit
            .translations()
            .into_iter()
            .filter_map(|(from, to)| {
                let selection = from == motion.edit.source && to == motion.edit.destination;
                let (from, to) = if motion.forward {
                    (from, to)
                } else {
                    (to, from)
                };
                let final_rect = rect(to);
                let travel = rect(from).origin - final_rect.origin;
                let distance = travel.x.abs().max(travel.y.abs());
                if distance == px(0.) {
                    return None;
                }
                let offset = travel
                    * (f32::from(px(MAX_TRAVEL).min(distance)) / f32::from(distance)
                        * (1. - progress));
                let settled = final_rect.intersect(&viewport);
                let moving = (final_rect + offset).intersect(&viewport);
                (!settled.is_empty() || !moving.is_empty()).then_some(MoveBand {
                    to,
                    settled,
                    moving,
                    offset,
                    selection,
                })
            })
            .collect::<Vec<_>>();
        if bands.is_empty() {
            return None;
        }
        window.request_animation_frame();
        Some(MoveFrame {
            bands,
            selection_opacity: 0.2 + 0.8 * progress.powi(4),
        })
    }
}

pub(super) struct MoveFrame {
    pub(super) bands: Vec<MoveBand>,
    pub(super) selection_opacity: f32,
}

pub(super) struct MoveBand {
    to: CellRange,
    settled: Bounds<Pixels>,
    moving: Bounds<Pixels>,
    pub(super) offset: Point<Pixels>,
    selection: bool,
}

#[derive(Default)]
pub(super) struct MoveText {
    pub(super) cells: Vec<AnyElement>,
    pub(super) spill: Vec<Bounds<Pixels>>,
}

impl MoveFrame {
    pub(super) fn band_for(&self, position: Position) -> Option<usize> {
        self.bands
            .iter()
            .position(|band| band.to.contains(position))
    }

    pub(super) fn shows(&self, position: Position, bounds: Bounds<Pixels>) -> bool {
        self.band_for(position).is_some_and(|index| {
            let band = &self.bands[index];
            !(bounds + band.offset).intersect(&band.moving).is_empty()
        })
    }

    pub(super) fn padding(&self) -> Point<Pixels> {
        self.bands.iter().fold(Point::default(), |pad, band| {
            point(
                pad.x.max(band.offset.x.abs()),
                pad.y.max(band.offset.y.abs()),
            )
        })
    }

    pub(super) fn layer(self, paint: Rc<PaintOverlay>, text: Vec<MoveText>, sheet_bg: Rgba) -> Div {
        let gaps: Vec<_> = self
            .bands
            .iter()
            .map(|band| band.settled)
            .filter(|gap| !gap.is_empty())
            .collect();
        let background = paint.clone();
        div()
            .absolute()
            .inset_0()
            .child(
                canvas(
                    |_, _, _| (),
                    move |bounds, _, window, _| {
                        for &gap in &gaps {
                            paint_motion_gap(bounds, gap, &background, sheet_bg, window);
                        }
                    },
                )
                .absolute()
                .inset_0(),
            )
            .children(self.bands.into_iter().zip(text).map(|(band, text)| {
                translated_cells(
                    band.moving,
                    band.offset,
                    paint.clone(),
                    text.cells,
                    text.spill,
                    sheet_bg,
                    if band.selection {
                        "sheet-transfer-moving-selection"
                    } else {
                        "sheet-transfer-moving-neighbors"
                    },
                )
            }))
    }
}
