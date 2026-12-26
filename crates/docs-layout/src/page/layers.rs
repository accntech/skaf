//! Page paint order and the reading positions of reordered objects.

use std::ops::Range;

use super::{Page, PageBuilder, Placed};

#[derive(Clone, Default)]
pub(crate) struct Layers {
    underlay: usize,
    /// Indices in the sequence after the underlay prefix. Drawing more
    /// backgrounds must not move these indices.
    raised: Vec<Range<usize>>,
}

#[derive(Clone, Copy)]
pub(crate) struct PaintMark {
    len: usize,
    underlay: usize,
}

impl PageBuilder<'_> {
    pub(crate) fn add_drawings(&mut self, mut under: Vec<Placed>, over: Vec<Placed>, lift: Range<usize>) {
        let Some((sheet, layers)) = self.pages.last_mut().zip(self.layers.last_mut()) else { return };
        let flow_count = sheet.items.len().saturating_sub(layers.underlay);
        if !lift.is_empty() {
            layers.raised.push(flow_count.saturating_add(lift.start)..flow_count.saturating_add(lift.end));
        }
        if !under.is_empty() {
            layers.underlay += under.len();
            if sheet.items.is_empty() {
                std::mem::swap(&mut sheet.items, &mut under);
            } else {
                sheet.items.splice(..0, under);
            }
        }
        sheet.items.extend(over);
    }

    pub(crate) fn drawing_mark(&self) -> PaintMark {
        PaintMark { len: self.pages.last().map_or(0, |sheet| sheet.items.len()), underlay: self.underlay_len() }
    }

    pub(crate) fn underlay_len(&self) -> usize {
        self.layers.last().map_or(0, |layer| layer.underlay)
    }

    pub(crate) fn rewind_drawings(&mut self, sheet_count: usize, mark: PaintMark) {
        self.pages.truncate(sheet_count);
        self.layers.truncate(sheet_count);
        if let Some((sheet, layers)) = self.pages.last_mut().zip(self.layers.last_mut()) {
            layers.raised.retain(|interval| interval.end <= mark.len.saturating_sub(mark.underlay));
            let extras = layers.underlay.saturating_sub(mark.underlay).min(sheet.items.len());
            sheet.items.drain(..extras);
            sheet.items.truncate(mark.len);
            layers.underlay = mark.underlay;
        }
    }

    pub(crate) fn into_paint_order(self) -> Vec<Page> {
        let Self { mut pages, layers, .. } = self;
        for (page, layer) in pages.iter_mut().zip(layers) {
            layer.place_overlays(page);
        }
        pages
    }
}

impl Layers {
    fn place_overlays(mut self, page: &mut Page) {
        if self.raised.is_empty() {
            return;
        }
        let total = page.items.len();
        self.raised.sort_unstable_by_key(|interval| interval.start);
        let mut write = 0;
        for read in 0..self.raised.len() {
            let interval = &self.raised[read];
            let start = interval.start.saturating_add(self.underlay).min(total);
            let end = interval.end.saturating_add(self.underlay).min(total);
            if start >= end {
                continue;
            }
            if write > 0 && start <= self.raised[write - 1].end {
                let last = &mut self.raised[write - 1];
                last.end = last.end.max(end);
            } else {
                self.raised[write] = start..end;
                write += 1;
            }
        }
        self.raised.truncate(write);

        // Generate the output order as input indices. Keep their relative order
        // within both layers. A sparse list of runs needs no per-item bitmap.
        let mut cursor = 0;
        page.reading.clear();
        page.reading.reserve(total);
        for interval in &self.raised {
            page.reading.extend(cursor..interval.start);
            cursor = interval.end;
        }
        page.reading.extend(cursor..total);
        page.reading.extend(self.raised.into_iter().flatten());

        // Follow permutation cycles in place. Array indices are bounded by
        // isize::MAX, so the high bit can mark completed positions temporarily.
        const MOVED: usize = !isize::MAX as usize;
        for head in 0..total {
            let mut index = head;
            while page.reading[index] & MOVED == 0 {
                let next = page.reading[index];
                page.reading[index] |= MOVED;
                if next == head {
                    break;
                }
                page.items.swap(index, next);
                index = next;
            }
        }
        for index in &mut page.reading {
            *index &= !MOVED;
        }
    }
}

#[test]
fn paint_order_keeps_both_layers_stable_across_redundant_ranges() {
    use crate::{Rect, Rgb};
    let items = (0..10).map(|i| Placed::Fill { rect: Rect::new(i as f32, 0.0, 1.0, 1.0), color: Rgb::WHITE }).collect();
    let mut page = Page { items, ..Page::default() };
    let a = 1..3;
    let b = 8..usize::MAX;
    Layers { underlay: 1, raised: vec![6..7, a, 2..5, 0..1, b] }.place_overlays(&mut page);
    let expected = [0, 6, 8, 1, 2, 3, 4, 5, 7, 9];
    assert_eq!(page.reading, expected);
    for (item, expected) in page.items.iter().zip(expected) {
        assert!(matches!(item, Placed::Fill { rect, .. } if rect.x == expected as f32));
    }
}
