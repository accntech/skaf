//! A provisional deletion can erase ink only when the surrounding pixels agree.
use super::{CellBox, DeletionPreview, PaintedText, ShiftedSuffix};
use crate::content::{corners, handles::bounds_of};
use std::ops::Range;

pub(super) struct Raster<'a> {
    pub(super) size: [usize; 2],
    pub(super) bytes: &'a [u8],
}

/// Work in whole raster pixels and return page fractions to align both images.
pub(super) fn plan(
    painted: &PaintedText<&str>,
    value: &str,
    start: usize,
    glyphs: &[CellBox],
    page: [f64; 2],
    before: Raster<'_>,
    backdrop: Raster<'_>,
) -> Option<DeletionPreview> {
    let end = start.checked_add(painted.value.len().checked_sub(value.len())?)?;
    if end == start
        || painted.area.angle.abs() > 1e-5
        || start > value.len()
        || !painted
            .value
            .bytes()
            .all(|b| b == b' ' || b.is_ascii_graphic())
        || painted.value.get(..start) != value.get(..start)
        || painted.value.get(end..) != value.get(start..)
    {
        return None;
    }
    let offsets = painted
        .value
        .bytes()
        .enumerate()
        .filter(|&(_, b)| b != b' ')
        .map(|(i, _)| i..i + 1);
    if !glyphs.iter().map(|g| g.bytes.clone()).eq(offsets) || glyphs.iter().any(|g| g.rtl) {
        return None;
    }
    let first = glyphs.partition_point(|g| g.bytes.start < start);
    let last = glyphs.partition_point(|g| g.bytes.start < end);
    if first == last {
        return None;
    }
    let row = glyphs.first()?.rect;
    let line_height = row[3] - row[1];
    if glyphs
        .windows(2)
        .any(|pair| pair[0].rect[0] > pair[1].rect[0])
        || glyphs
            .iter()
            .any(|g| (g.rect[1] + g.rect[3] - row[1] - row[3]).abs() > line_height)
    {
        return None;
    }

    let [width, height] = before.size;
    let len = width.checked_mul(height)?.checked_mul(4)?;
    if len == 0
        || before.size != backdrop.size
        || before.bytes.len() != len
        || backdrop.bytes.len() != len
        || page.iter().any(|n| !n.is_finite() || *n <= 0.)
    {
        return None;
    }
    let old = before.bytes;
    let clean = backdrop.bytes;
    let [x, y] = painted.area.world([0., 0.]);
    let column =
        |local: f64| ((local + x) / page[0] * width as f64).clamp(0., width as f64) as usize;
    let pixel_row =
        |local: f64| ((local + y) / page[1] * height as f64).clamp(0., height as f64) as usize;
    let [l, t, r, b] = bounds_of(glyphs.iter().flat_map(|g| corners(g.rect)));
    let pad = line_height * 0.35;
    let rows = pixel_row(t - pad)..pixel_row(b + pad);
    if rows.is_empty() {
        return None;
    }
    let unchanged = |row: usize, column: usize| {
        let at = (row * width + column) * 4;
        old[at..at + 4] == clean[at..at + 4]
    };
    let blank_column = |x| x == width || rows.clone().all(|y| unchanged(y, x));
    let separator = |left: &CellBox, right: &CellBox| {
        let midpoint = |g: &CellBox| column((g.rect[0] + g.rect[2]) / 2.);
        let expected = column((left.rect[2] + right.rect[0]) / 2.);
        let start = midpoint(left).max(expected.saturating_sub(8));
        let end = midpoint(right).min(expected + 9);
        // Advance boxes alone miss overhangs. Only cut between columns with no changed pixels.
        (start..end)
            .filter(|&x| blank_column(x))
            .min_by_key(|&x| x.abs_diff(expected))
    };
    let left = if first == 0 {
        column(l - pad)
    } else {
        separator(&glyphs[first - 1], &glyphs[first])?
    };
    let right = if last == glyphs.len() {
        column(r + pad)
    } else {
        separator(&glyphs[last - 1], &glyphs[last])?
    };
    let blank_edges = |columns: Range<usize>| {
        [rows.start, rows.end - 1]
            .into_iter()
            .all(|y| columns.clone().all(|x| unchanged(y, x)))
    };
    if left >= right || !blank_column(left) || !blank_column(right) || !blank_edges(left..right) {
        return None;
    }
    let horizontal = |x: usize| x as f32 / width as f32;
    let mut clear_right = right;
    let mut suffix = None;
    if last < glyphs.len() && !painted.value[start..end].contains(' ') {
        let suffix_end = column(r + pad);
        // Avoid scanning a large raster on the UI thread and leave other artwork in place.
        if suffix_end.saturating_sub(right).saturating_mul(rows.len()) <= 131_072
            && blank_column(suffix_end)
            && blank_edges(right..suffix_end)
            && let Some(suffix_left) = (right..suffix_end).find(|&x| !blank_column(x))
        {
            let advance = glyphs[last - 1].rect[2] - glyphs[first].rect[0];
            let shift = (advance / page[0] * width as f64).round() as usize;
            let shift = shift.min(suffix_left - left);
            if shift > 0
                && rows.clone().all(|y| {
                    let offset = (y * width + suffix_left) * 4;
                    let end = (y * width + suffix_end) * 4;
                    clean[offset..end] == clean[offset - shift * 4..end - shift * 4]
                })
            {
                clear_right = suffix_end;
                suffix = Some(ShiftedSuffix {
                    left: horizontal(suffix_left),
                    offset: horizontal(shift),
                });
            }
        }
    }
    Some(DeletionPreview {
        clear: [
            horizontal(left),
            rows.start as f32 / height as f32,
            horizontal(clear_right),
            rows.end as f32 / height as f32,
        ],
        suffix,
    })
}

#[cfg(test)]
mod tests {
    use super::{CellBox, DeletionPreview, PaintedText, Raster, plan};
    use crate::content::handles::BoxFrame;

    struct Sample {
        painted: PaintedText<&'static str>,
        glyphs: Vec<CellBox>,
        size: [usize; 2],
        old: Vec<u8>,
        clean: Vec<u8>,
    }

    impl Sample {
        fn new(width: usize, height: usize) -> Self {
            let mut old = vec![0; width * height * 4];
            for x in [5, 11, 17] {
                old[(width * 5 + x) * 4] = 255;
            }
            let glyphs = (0..3)
                .map(|i| {
                    let x = 4. + i as f64 * 6.;
                    CellBox {
                        bytes: i..i + 1,
                        rect: [x, 4., x + 6., 12.],
                        rtl: false,
                    }
                })
                .collect();
            Self {
                painted: PaintedText {
                    value: "abc",
                    area: BoxFrame::from_rect([0., 0., 32., 16.]),
                },
                glyphs,
                size: [width, height],
                old,
                clean: vec![0; width * height * 4],
            }
        }

        fn delete(&self, text: &str, cursor: usize) -> Option<DeletionPreview> {
            let size = self.size;
            plan(
                &self.painted,
                text,
                cursor,
                &self.glyphs,
                size.map(|x| x as f64),
                Raster {
                    size,
                    bytes: &self.old,
                },
                Raster {
                    size,
                    bytes: &self.clean,
                },
            )
        }
    }

    #[test]
    fn safe_cut_returns_exact_page_fractions_and_keeps_artwork_fixed() {
        let mut s = Sample::new(32, 16);
        let preview = s.delete("ac", 1).unwrap();
        assert_eq!(preview.clear, [10. / 32., 1. / 16., 24. / 32., 14. / 16.]);
        let suffix = preview.suffix.unwrap();
        assert_eq!((suffix.left, suffix.offset), (17. / 32., 6. / 32.));
        assert_eq!(
            s.delete("ab", 2).unwrap().clear,
            [16. / 32., 1. / 16., 24. / 32., 14. / 16.]
        );
        assert_eq!(
            s.delete("", 0).unwrap().clear,
            [1. / 32., 1. / 16., 24. / 32., 14. / 16.]
        );
        let mark = (5 * 32 + 18) * 4;
        s.clean[mark] = 127;
        s.old[mark] = 127;
        let safe = s.delete("ac", 1).unwrap();
        assert!(safe.suffix.is_none());
        assert_eq!(safe.clear, [10. / 32., 1. / 16., 16. / 32., 14. / 16.]);
        s.old[(5 * 32 + 7) * 4..(5 * 32 + 14) * 4].fill(255);
        assert!(s.delete("ac", 1).is_none());
    }

    #[test]
    fn unsupported_edits_and_unsafe_glyph_layouts_skip_the_overlay() {
        let mut s = Sample::new(32, 16);
        for (value, at) in [
            ("abc", 1),
            ("abbc", 1),
            ("ax", 1),
            ("ac", usize::MAX),
            ("é", 1),
        ] {
            assert!(s.delete(value, at).is_none());
        }
        s.painted.area.angle = 1.;
        assert!(s.delete("ac", 1).is_none());
        s.painted.area.angle = 0.;
        s.glyphs[1].rtl = true;
        assert!(s.delete("ac", 1).is_none());
        s.glyphs[1].rtl = false;
        let original = s.glyphs[1].rect;
        s.glyphs[1].rect = [10., 20., 16., 28.];
        assert!(s.delete("ac", 1).is_none());
        s.glyphs[1].rect = original;
        s.glyphs[1].bytes = 2..3;
        assert!(s.delete("ac", 1).is_none());
        s.painted.value = "aé".into();
        assert!(s.delete("a", 1).is_none());
        s.painted.value = "a bc".into();
        s.glyphs[2].bytes = 3..4;
        assert!(s.delete("abc", 1).is_none());
        assert!(s.delete("ac", 1).unwrap().suffix.is_none());
    }

    #[test]
    fn invalid_rasters_and_changed_cut_edges_are_rejected() {
        let mut s = Sample::new(32, 16);
        for size in [[0, 16], [usize::MAX, 16], [32, 17]] {
            s.size = size;
            assert!(s.delete("ac", 1).is_none());
        }
        s.size = [32, 16];
        let a = Raster {
            size: s.size,
            bytes: &s.old,
        };
        let b = Raster {
            size: [16, 32],
            bytes: &s.clean,
        };
        assert!(plan(&s.painted, "ac", 1, &s.glyphs, [32., 16.], a, b).is_none());
        s.old.pop();
        assert!(s.delete("ac", 1).is_none());
        s.old.push(0);
        s.clean.pop();
        assert!(s.delete("ac", 1).is_none());
        s.clean.push(0);
        s.old[(32 + 11) * 4] = 255;
        assert!(s.delete("ac", 1).is_none());
    }

    #[test]
    fn suffix_scan_limit_is_inclusive_and_accepts_the_right_edge() {
        for columns in [1024, 1025] {
            let width = 16 + columns;
            let mut s = Sample::new(width, 128);
            for g in &mut s.glyphs {
                g.rect[1] = 0.;
                g.rect[3] = 128.;
            }
            s.glyphs[2].rect[2] = width as f64;
            let preview = s.delete("ac", 1).unwrap();
            assert_eq!(preview.suffix.is_some(), columns == 1024);
            assert_eq!(
                preview.clear[2],
                if columns == 1024 {
                    1.
                } else {
                    16. / width as f32
                }
            );
        }
    }
}
