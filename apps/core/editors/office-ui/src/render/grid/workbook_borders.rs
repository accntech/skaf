use std::{cmp::Reverse, collections::BTreeMap};

use gpui::{Bounds, Pixels, Rgba, Window, fill, point, px, rgb, size};
use skaf_sheets_engine::{BorderEdge, BorderStyle, CellBorders};

use super::{GridAxis, VisibleSlot, border_dash_pattern, border_thickness};

#[cfg(test)]
mod tests;

#[derive(Default)]
pub(super) struct WorkbookBorders {
    // Each key identifies a boundary and a segment along it in the visible grid.
    horizontal: BTreeMap<(usize, usize), BorderEdge>,
    vertical: BTreeMap<(usize, usize), BorderEdge>,
}

impl WorkbookBorders {
    // The grid visits cells from left to right, then top to bottom.
    pub(super) fn add_cell(&mut self, row: usize, col: usize, borders: CellBorders) {
        for (edges, key, edge) in [
            (&mut self.horizontal, (row, col), borders.top),
            (&mut self.vertical, (col, row), borders.left),
        ] {
            if let Some(edge) = edge {
                edges
                    .entry(key)
                    .and_modify(|earlier| *earlier = resolve_border(*earlier, edge))
                    .or_insert(edge);
            }
        }
        if let Some(edge) = borders.bottom {
            self.horizontal.insert((row + 1, col), edge);
        }
        if let Some(edge) = borders.right {
            self.vertical.insert((col + 1, row), edge);
        }
    }

    pub(super) fn strokes(self, rows: &[VisibleSlot], cols: &[VisibleSlot]) -> Vec<BorderStroke> {
        let mut strokes = Vec::with_capacity(self.horizontal.len() + self.vertical.len());
        for (axis, edges, across, along) in [
            (GridAxis::Row, self.horizontal, rows, cols),
            (GridAxis::Column, self.vertical, cols, rows),
        ] {
            for ((boundary_index, segment_index), edge) in edges {
                let boundary = across.get(boundary_index).map_or_else(
                    || {
                        let last = across[boundary_index - 1];
                        last.pos + last.size
                    },
                    |slot| slot.pos,
                );
                let segment = along[segment_index];
                strokes.push(BorderStroke {
                    axis,
                    boundary,
                    at_sheet_start: boundary_index == 0 && boundary == px(0.),
                    // Include the preceding grid pixel so perpendicular borders meet at corners.
                    start: segment.pos - px(1.),
                    length: segment.size + px(1.),
                    edge,
                });
            }
        }
        strokes
    }
}

fn resolve_border(earlier: BorderEdge, later: BorderEdge) -> BorderEdge {
    // Excel favors the line style first and the darker color for matching styles.
    let priority = |edge: BorderEdge| {
        let color = edge.color.unwrap_or(0);
        let red = (color >> 16) & 0xff;
        let green = (color >> 8) & 0xff;
        let blue = color & 0xff;
        let luma = 299 * red + 587 * green + 114 * blue;
        (border_strength(edge.style), Reverse(luma))
    };
    if priority(earlier) > priority(later) {
        earlier
    } else {
        later
    }
}

fn border_strength(style: BorderStyle) -> u8 {
    match style {
        BorderStyle::Hair => 0,
        BorderStyle::DashDotDot => 1,
        BorderStyle::DashDot => 2,
        BorderStyle::Dotted => 3,
        BorderStyle::Dashed => 4,
        BorderStyle::Thin => 5,
        BorderStyle::MediumDashDotDot => 6,
        BorderStyle::SlantDashDot => 7,
        BorderStyle::MediumDashDot => 8,
        BorderStyle::MediumDashed => 9,
        BorderStyle::Medium => 10,
        BorderStyle::Thick => 11,
        BorderStyle::Double => 12,
    }
}

#[derive(Clone, Copy)]
pub(super) struct BorderStroke {
    axis: GridAxis,
    boundary: Pixels,
    at_sheet_start: bool,
    start: Pixels,
    length: Pixels,
    edge: BorderEdge,
}

impl BorderStroke {
    fn segment(
        self,
        start: Pixels,
        length: Pixels,
        cross: Pixels,
        width: Pixels,
    ) -> Bounds<Pixels> {
        match self.axis {
            GridAxis::Row => Bounds::new(point(start, cross), size(length, width)),
            GridAxis::Column => Bounds::new(point(cross, start), size(width, length)),
        }
    }

    pub(super) fn gridline_gap(self) -> Option<Bounds<Pixels>> {
        (self.edge.style == BorderStyle::Double || !border_dash_pattern(self.edge.style).is_empty())
            .then(|| self.segment(self.start, self.length, self.boundary - px(1.), px(1.)))
    }

    pub(super) fn paint(self, origin: gpui::Point<Pixels>, default: Rgba, window: &mut Window) {
        let color = self.edge.color.map_or(default, rgb);
        self.for_each_segment(|segment| {
            window.paint_quad(fill(
                Bounds::new(origin + segment.origin, segment.size),
                color,
            ));
        });
    }

    fn for_each_segment(self, mut add: impl FnMut(Bounds<Pixels>)) {
        let mut paint = |start, length, cross, width| {
            add(self.segment(start, length, cross, width));
        };
        // The worksheet clips at the top and left headers.
        let cross = |inset| {
            if self.at_sheet_start {
                self.boundary
            } else {
                self.boundary - px(inset)
            }
        };
        if self.edge.style == BorderStyle::Double {
            // The gridline fits in the gap between Excel's two strokes.
            let first = cross(2.);
            paint(self.start, self.length, first, px(1.));
            paint(self.start, self.length, first + px(2.), px(1.));
            return;
        }

        let width = border_thickness(self.edge.style);
        let cross = cross(1. + (width / 2.).floor());
        let pattern = border_dash_pattern(self.edge.style);
        if pattern.is_empty() {
            paint(self.start, self.length, cross, px(width));
            return;
        }

        let mut offset = px(0.);
        for pair in pattern.chunks_exact(2).cycle() {
            if offset >= self.length {
                break;
            }
            let length = px(pair[0]).min(self.length - offset);
            paint(self.start + offset, length, cross, px(width));
            offset += px(pair[0] + pair[1]);
        }
    }
}
