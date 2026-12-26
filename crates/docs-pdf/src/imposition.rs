//! Arrange document pages on print sheets. Slots carry top-down coordinates in points.

use crate::PdfError;
use crate::export::Fit;
use skaf_docs_layout::DocLayout;

const PAGE_LIMIT: usize = 5_000;
const SHEET_LIMIT: f32 = 200.0 * 72.0;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Imposition {
    #[default]
    Single,
    NUp(u8),
    /// Pair pages for duplex printing and fold the sheets into a booklet.
    Booklet {
        reverse: bool,
    },
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Slot<P = usize> {
    pub page: P,
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Sheet<S = Vec<Slot>> {
    pub width: f32,
    pub height: f32,
    pub slots: S,
}

fn unknown_page(index: usize) -> PdfError<&'static str> {
    PdfError::BadPage(index.saturating_add(1))
}

/// A page selection is validated once. Rendering and link resolution can
/// then visit the same sheet in any order without storing all its placements.
pub(crate) struct Plan<'a> {
    document: &'a DocLayout,
    pages: &'a [usize],
    pattern: Pattern,
}

enum Pattern {
    Whole(Option<(f32, f32)>),
    Cells { cols: usize, rows: usize, size: [f32; 2], binding: Option<bool> },
}

impl Imposition {
    pub fn sheets(self, document: &DocLayout, pages: &[usize], paper: Option<(f32, f32)>) -> Result<Vec<Sheet>, PdfError> {
        let plan = self.plan(document, pages, paper)?;
        Ok((0..plan.len())
            .map(|index| {
                let Sheet { width, height, slots } = plan.side(index);
                Sheet { width, height, slots: slots.collect() }
            })
            .collect())
    }

    pub(crate) fn plan<'a>(self, document: &'a DocLayout, pages: &'a [usize], paper: Option<(f32, f32)>) -> Result<Plan<'a>, PdfError<&'static str>> {
        let Some(&first) = pages.first() else { return Err(PdfError::NoPages) };
        if self != Self::Single && pages.len() > PAGE_LIMIT {
            return Err(PdfError::Plan(crate::SheetError::PageCapacity));
        }
        if let Some(&bad) = pages.iter().find(|&&index| index >= document.pages.len()) {
            return Err(unknown_page(bad));
        }
        let pattern = if self == Self::Single {
            Pattern::Whole(paper)
        } else {
            let page = &document.pages[first];
            let (w, h) = paper.unwrap_or((page.w - page.markup, page.h));
            if !(1.0..=SHEET_LIMIT).contains(&w) || !(1.0..=SHEET_LIMIT).contains(&h) {
                return Err(PdfError::Plan(crate::SheetError::Dimensions));
            }
            let (cols, rows, binding) = match self {
                Self::Booklet { reverse } => (2, 1, Some(reverse)),
                Self::NUp(2) => (2, 1, None),
                Self::NUp(4) => (2, 2, None),
                Self::NUp(6) => (2, 3, None),
                Self::NUp(9) => (3, 3, None),
                Self::NUp(16) => (4, 4, None),
                _ => return Err(PdfError::Plan(crate::SheetError::UnsupportedGrid)),
            };
            let size = if rows == 1 { [w.max(h), w.min(h)] } else { [w, h] };
            Pattern::Cells { cols, rows, size, binding }
        };
        Ok(Plan { document, pages, pattern })
    }
}

impl Plan<'_> {
    pub(crate) fn len(&self) -> usize {
        match self.pattern {
            Pattern::Whole(_) => self.pages.len(),
            Pattern::Cells { binding: Some(_), .. } => 2 * self.pages.len().div_ceil(4),
            Pattern::Cells { cols, rows, .. } => self.pages.len().div_ceil(cols * rows),
        }
    }

    pub(crate) fn side(&self, index: usize) -> Sheet<impl Iterator<Item = Slot> + '_> {
        debug_assert!(index < self.len());
        let (cols, rows, width, height, binding) = match self.pattern {
            Pattern::Whole(paper) => {
                let page = &self.document.pages[self.pages[index]];
                let (w, h) = Fit::of(page, paper).paper_size();
                (1, 1, w, h, None)
            }
            Pattern::Cells { cols, rows, size: [w, h], binding } => (cols, rows, w, h, binding),
        };
        let count = cols * rows;
        let slots = (0..count).filter_map(move |cell| {
            let position = match binding {
                None => index * count + cell,
                // Each side pairs one page from each end of the padded
                // selection. Turn the sheet over to swap the inside edge.
                Some(reverse) if (cell ^ index ^ usize::from(reverse)) & 1 == 0 => self.len() * 2 - 1 - index,
                Some(_) => index,
            };
            let &page = self.pages.get(position)?;
            Some(Slot {
                page,
                x: (cell % cols) as f32 * width / cols as f32,
                y: (cell / cols) as f32 * height / rows as f32,
                width: width / cols as f32,
                height: height / rows as f32,
            })
        });
        Sheet { width, height, slots }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use skaf_docs_layout::{LayoutCache, LayoutOptions, layout};
    use skaf_docs_model::Document;

    fn pages(number: usize) -> DocLayout {
        let source = (1..=number).map(|n| n.to_string()).collect::<Vec<_>>().join("\u{c}");
        layout(&Document::from_text(&source), &mut LayoutCache::new(), &LayoutOptions::default())
    }

    #[test]
    fn random_access_to_partial_and_repeated_sides() {
        let doc = pages(3);
        let selected = [2, 0, 1, 2, 0, 2, 1, 1];
        let plan = Imposition::NUp(6).plan(&doc, &selected, Some((400., 600.))).unwrap();
        assert_eq!(plan.len(), 2);
        for side in [1, 0, 1] {
            let sheet = plan.side(side);
            let first = side * 6;
            let expected = &selected[first..(first + 6).min(selected.len())];
            let slots: Vec<_> = sheet.slots.collect();
            assert!(slots.iter().map(|s| s.page).eq(expected.iter().copied()));
            for (i, slot) in slots.iter().enumerate() {
                assert_eq!((slot.x, slot.y), ((i % 2) as f32 * 200., (i / 2) as f32 * 200.));
            }
        }
        assert!(matches!(Imposition::Single.plan(&doc, &[0, usize::MAX], None), Err(PdfError::BadPage(usize::MAX))));
    }

    fn folded(layout: &DocLayout, selected: &[usize], reverse: bool) -> Vec<[Option<usize>; 2]> {
        Imposition::Booklet { reverse }
            .sheets(layout, selected, None)
            .unwrap()
            .iter()
            .map(|sheet| {
                let mut pair = [None; 2];
                assert!(sheet.width >= sheet.height);
                for slot in &sheet.slots {
                    let column = if slot.x == 0.0 { 0 } else { 1 };
                    assert_eq!(
                        (slot.y, slot.x, slot.width, slot.height),
                        (0.0, column as f32 * (sheet.width / 2.0), sheet.width / 2.0, sheet.height)
                    );
                    assert!(pair[column].replace(slot.page).is_none());
                }
                pair
            })
            .collect()
    }

    #[test]
    fn folding_retains_padded_sides_in_both_binding_directions() {
        let layout = pages(9);
        assert_eq!(layout.pages.len(), 9);
        let expected: [&[(i32, i32)]; 5] = [
            &[(-1, 0), (1, -1), (-1, 2), (3, 4)],
            &[(-1, 0), (1, -1), (5, 2), (3, 4)],
            &[(-1, 0), (1, 6), (5, 2), (3, 4)],
            &[(7, 0), (1, 6), (5, 2), (3, 4)],
            &[(-1, 0), (1, -1), (-1, 2), (3, 8), (7, 4), (5, 6)],
        ];
        for (i, side_pairs) in expected.into_iter().enumerate() {
            let selection = (0..i + 5).collect::<Vec<_>>();
            for reverse in [false, true] {
                let observed = folded(&layout, &selection, reverse);
                let sides = side_pairs.iter().map(|&(a, b)| {
                    let positions = if reverse { [b, a] } else { [a, b] };
                    positions.map(|n| usize::try_from(n).ok())
                });
                assert!(observed.iter().copied().eq(sides));
                let mut present = observed.into_iter().flatten().flatten().collect::<Vec<_>>();
                present.sort_unstable();
                assert_eq!(selection, present);
            }
        }
    }

    #[test]
    fn booklet_preserves_selected_order_and_uses_padding_after_it() {
        let document = pages(8);
        let selection = [1, 3, 5, 7, 0];
        let a = Some(1);
        let b = Some(3);
        let c = Some(5);
        let d = Some(7);
        let e = Some(0);
        assert_eq!(folded(&document, &selection, false), [[None, a], [b, None], [None, c], [d, e]]);
        assert_eq!(folded(&document, &selection, true), [[a, None], [None, b], [c, None], [e, d]]);
    }
}
