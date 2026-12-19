//! Convert page glyphs into UTF-8 ranges and local caret geometry.
use super::Point2;
use crate::{
    content::{
        contains,
        handles::{BoxFrame, bounds_of},
    },
    geometry::Rect,
};
use skaf_pdf_engine::render::PageText;
use std::ops::Range;

#[derive(Clone, Debug)]
pub(super) struct CellBox {
    pub(super) bytes: Range<usize>,
    pub(super) rect: Rect,
    pub(super) rtl: bool,
}

pub(super) fn cell_map(
    value: &str,
    layer: &PageText,
    bounds: Rect,
    frame: BoxFrame,
) -> Vec<CellBox> {
    // The renderer and editor differ on implicit word gaps and soft line breaks.
    // Keep PDF advances and map each Unicode glyph to UTF-8 bytes in the input.
    let mut bytes = value.char_indices().peekable();
    let mut result = Vec::new();
    let (s, c) = frame.angle.to_radians().sin_cos();
    for glyph in &layer.glyphs {
        let rect = glyph.rect.map(f64::from);
        if !contains(
            bounds,
            [(rect[0] + rect[2]) / 2., (rect[1] + rect[3]) / 2.],
            1.5,
        ) {
            continue;
        }
        let rect = bounds_of(glyph.quad.map(|p| frame.local(p.map(f64::from))));
        let rtl = f64::from(glyph.direction[0]) * c + f64::from(glyph.direction[1]) * s < 0.;
        let mut start = None;
        let mut end = 0;
        for ch in glyph.text.chars() {
            if ch.is_whitespace() {
                continue;
            }
            let mut scan = bytes.clone();
            if let Some((pos, c)) = scan
                .by_ref()
                .filter(|(_, c)| !c.is_whitespace())
                .take(3)
                .find(|(_, c)| *c == ch)
            {
                start.get_or_insert(pos);
                end = pos + c.len_utf8();
                bytes = scan;
            }
        }
        if let Some(start) = start {
            result.push(CellBox {
                bytes: start..end,
                rect,
                rtl,
            });
        }
        if bytes.peek().is_none() {
            break;
        }
    }
    result
}

// The saved height is a minimum. A narrower box can create more lines.
// Keep the upper left corner fixed so the glyphs stay in the same local coordinates.
pub(super) fn fit_rows(frame: BoxFrame, cells: &[CellBox]) -> BoxFrame {
    let height = cells
        .iter()
        .fold(frame.size[1], |h, cell| h.max(cell.rect[3]));
    if height > frame.size[1] + 0.01 {
        frame.with_size([frame.size[0], height])
    } else {
        frame
    }
}

pub(super) fn hit(cells: &[CellBox], at: Point2) -> usize {
    let distance = |c: &CellBox| {
        let [x, y, r, b] = c.rect;
        let dx = at[0] - at[0].clamp(x, r);
        let dy = at[1] - at[1].clamp(y, b);
        dx * dx + dy * dy * 6.
    };
    let Some(cell) = cells
        .iter()
        .min_by(|a, b| distance(a).total_cmp(&distance(b)))
    else {
        return 0;
    };
    let [left, _, right, _] = cell.rect;
    if (at[0] < (left + right) * 0.5) ^ cell.rtl {
        cell.bytes.start
    } else {
        cell.bytes.end
    }
}

pub(super) fn word(text: &str, at: usize) -> Range<usize> {
    let interior = |ch: char| ch.is_alphanumeric() || matches!(ch, '_' | '\'' | '’' | '-');
    let at = text.floor_char_boundary(at.min(text.len()));
    let start = text[..at]
        .char_indices()
        .rev()
        .find(|(_, c)| !interior(*c))
        .map_or(0, |(i, c)| i + c.len_utf8());
    let end = text[at..]
        .char_indices()
        .find(|(_, c)| !interior(*c))
        .map_or(text.len(), |(i, _)| i + at);
    start..end
}

pub(super) fn caret(
    cells: &[CellBox],
    value: &str,
    offset: usize,
    box_rect: Rect,
    size: f64,
) -> Rect {
    let offset = value.floor_char_boundary(offset.min(value.len()));
    if let Some(c) = cells.iter().find(|c| c.bytes.start == offset) {
        let [l, t, r, b] = c.rect;
        let x = if c.rtl { r } else { l };
        return [x, t, x, b];
    }
    if let Some(c) = cells.iter().rev().find(|c| c.bytes.end <= offset) {
        let [l, t, r, b] = c.rect;
        let rest = value.get(c.bytes.end..offset).unwrap_or("");
        let lines = rest.matches('\n').count();
        if lines > 0 {
            let y = t + lines as f64 * size * 1.2;
            return [box_rect[0], y, box_rect[0], y + size];
        }
        let x = if c.rtl { l } else { r } + rest.chars().count() as f64 * size * 0.28;
        return [x, t, x, b];
    }
    [box_rect[0], box_rect[1], box_rect[0], box_rect[1] + size]
}
