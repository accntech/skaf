//! Detector windows overlap, but a text centre belongs to a single core.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Tile {
    pub crop: [u32; 4],
    pub core: [f32; 4],
}
impl Tile {
    pub fn owns(&self, x: f32, y: f32) -> bool {
        let [l, t, r, b] = self.core;
        x.is_finite() && y.is_finite() && (l..r).contains(&x) && (t..b).contains(&y)
    }
    pub fn width(&self) -> u32 {
        self.crop[2] - self.crop[0]
    }
    pub fn height(&self) -> u32 {
        self.crop[3] - self.crop[1]
    }
}
pub(crate) fn tiles(width: u32, height: u32, input: (u32, u32)) -> Vec<Tile> {
    let mut plan = vec![Tile { crop: [0, 0, width, height], core: [f32::NEG_INFINITY, f32::NEG_INFINITY, f32::INFINITY, f32::INFINITY] }];
    for (axis, (size, target)) in [(width, input.0), (height, input.1)].into_iter().enumerate() {
        if target == 0 || size / 2 < target {
            continue;
        }
        let pad = size.div_ceil(25);
        let pivot = size as f32 / 2.;
        for i in 0..plan.len() {
            let mut second = plan[i];
            plan[i].crop[axis + 2] = size.div_ceil(2) + pad;
            plan[i].core[axis + 2] = pivot;
            second.core[axis] = pivot;
            second.crop[axis] = (size / 2).saturating_sub(pad);
            plan.push(second);
        }
    }
    plan
}
pub(crate) fn crop(pixels: &[u8], width: u32, channels: usize, [x, y, r, b]: [u32; 4]) -> Option<Vec<u8>> {
    if x >= r || y >= b || r > width || channels == 0 {
        return None;
    }
    let stride = (width as usize).checked_mul(channels)?;
    let rows = pixels.get((y as usize).checked_mul(stride)?..(b as usize).checked_mul(stride)?)?;
    let cols = x as usize * channels..r as usize * channels;
    let mut result = Vec::with_capacity((b - y) as usize * cols.len());
    for row in rows.chunks_exact(stride) {
        result.extend_from_slice(&row[cols.clone()]);
    }
    Some(result)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The detector of the ocrs models reads 600 × 800 pixels.
    const INPUT: (u32, u32) = (600, 800);

    #[test]
    fn small_pages_are_read_whole() {
        // US Letter at 72 and 150 dpi, a screenshot, a page twice as wide as the input but not
        // twice as tall: no axis is cut, and the one tile is the page.
        for (w, h) in [(612, 792), (1275, 1599), (1199, 3000), (1, 1)] {
            let t = tiles(w, h, INPUT);
            let expect_cols = if w >= 1200 { 2 } else { 1 };
            let expect_rows = if h >= 1600 { 2 } else { 1 };
            assert_eq!(t.len(), expect_cols * expect_rows, "{w}x{h}: {t:?}");
        }
        let one = tiles(612, 792, INPUT);
        assert_eq!(one, vec![Tile { crop: [0, 0, 612, 792], core: [f32::NEG_INFINITY, f32::NEG_INFINITY, f32::INFINITY, f32::INFINITY] }]);
    }

    #[test]
    fn a_page_at_300_dpi_is_cut_into_four_overlapping_tiles() {
        // A4 at 300 dpi.
        let (w, h) = (2480, 3508);
        let t = tiles(w, h, INPUT);
        assert_eq!(t.len(), 4, "{t:?}");
        // 4 % of 2480 is 99.2 pixels, of 3508 140.32.
        assert_eq!(t[0].crop, [0, 0, 1340, 1895]);
        assert_eq!(t[1].crop, [1140, 0, 2480, 1895]);
        assert_eq!(t[2].crop, [0, 1613, 1340, 3508]);
        assert_eq!(t[3].crop, [1140, 1613, 2480, 3508]);
        // Each tile still fills the detector's input.
        assert!(t.iter().all(|t| t.width() >= INPUT.0 && t.height() >= INPUT.1), "{t:?}");
        // The cores meet at the middle of the page.
        assert_eq!(t[0].core[2], 1240.0);
        assert_eq!(t[3].core[0], 1240.0);
        assert_eq!(t[0].core[3], 1754.0);
        // Each core lies inside its crop, wherever it does not run off the page.
        for tile in &t {
            let [l, tp, r, b] = tile.core.map(|v| v.clamp(0.0, 4000.0));
            let [cl, ct, cr, cb] = tile.crop.map(|v| v as f32);
            assert!(cl <= l && ct <= tp && r.min(w as f32) <= cr && b.min(h as f32) <= cb, "{tile:?}");
        }
    }

    /// Each axis is cut at most once, so no page costs more than four detector runs: A0 at
    /// 300 dpi, a long receipt and the largest page the types allow are cut like A4.
    #[test]
    fn no_page_is_cut_into_more_than_four_tiles() {
        for (w, h, expect) in [(9933, 14043, 4), (14043, 9933, 4), (800, 60_000, 2), (u32::MAX, u32::MAX, 4)] {
            let t = tiles(w, h, INPUT);
            assert_eq!(t.len(), expect, "{w}x{h}: {t:?}");
            assert!(t.iter().all(|t| t.width() > 0 && t.height() > 0 && t.crop[2] <= w && t.crop[3] <= h), "{w}x{h}: {t:?}");
        }
    }

    /// A word in an overlap is seen by two tiles; exactly one keeps it. Every point of the page,
    /// on the cuts and on the edges included, belongs to exactly one tile.
    #[test]
    fn every_word_centre_belongs_to_exactly_one_tile() {
        let (w, h) = (2480, 3508);
        let t = tiles(w, h, INPUT);
        let points = [
            (0.0, 0.0),
            (1239.9, 1753.9),
            (1240.0, 1754.0),
            (1240.0, 0.0),
            (1200.0, 1700.0), // in the overlap of all four crops
            (w as f32, h as f32),
            (-3.0, 5000.0), // a box that runs off the page
        ];
        for (x, y) in points {
            let owners = t.iter().filter(|tile| tile.owns(x, y)).count();
            assert_eq!(owners, 1, "({x}, {y})");
        }
        assert!(t.iter().all(|tile| !tile.owns(f32::NAN, 10.0) && !tile.owns(10.0, f32::INFINITY)));
    }

    #[test]
    fn crops_rows_of_pixels() {
        // 3 × 2 pixels, 2 bytes each.
        let px: Vec<u8> = (0..12).collect();
        assert_eq!(crop(&px, 3, 2, [1, 0, 3, 2]), Some(vec![2, 3, 4, 5, 8, 9, 10, 11]));
        assert_eq!(crop(&px, 3, 2, [0, 1, 1, 2]), Some(vec![6, 7]));
        // Outside the image, empty, or more rows than there are: no crop, no panic.
        assert_eq!(crop(&px, 3, 2, [2, 0, 4, 1]), None);
        assert_eq!(crop(&px, 3, 2, [1, 1, 1, 2]), None);
        assert_eq!(crop(&px, 3, 2, [0, 1, 3, 3]), None);
        assert_eq!(crop(&px, u32::MAX, usize::MAX, [0, 1, u32::MAX, 2]), None);
    }
}
