const CELL: usize = 8;

pub(crate) struct Raster<'a> {
    pub bytes: &'a [u8],
    pub width: usize,
    pub height: usize,
}

impl<'a> Raster<'a> {
    pub fn checked((bytes, width, height): (&'a [u8], u32, u32)) -> Option<Self> {
        let (width, height) = (usize::try_from(width).ok()?, usize::try_from(height).ok()?);
        let len = width.checked_mul(height)?.checked_mul(4)?;
        (len != 0).then_some(Self { bytes: bytes.get(..len)?, width, height })
    }

    pub fn row(&self, y: usize) -> &[[u8; 4]] {
        let first = y * self.width * 4;
        self.bytes[first..first + self.width * 4].as_chunks().0
    }
}

#[cfg(test)]
pub(crate) fn rgba_index(x: u32, y: u32, w: u32) -> usize {
    usize::try_from((u128::from(y) * u128::from(w) + u128::from(x)) * 4).unwrap_or(usize::MAX)
}

fn scale(index: usize, source: usize, destination: usize) -> usize {
    (index as u64 * destination as u64 / source as u64) as usize
}

/// Bounds of changed 8 × 8 cells in the first image's pixel coordinates.
/// Neighboring cells and cells separated by one cell form one region.
pub fn visual_regions(a: (&[u8], u32, u32), b: (&[u8], u32, u32), tolerance: u8) -> Vec<[u32; 4]> {
    let (Some(a), Some(b)) = (Raster::checked(a), Raster::checked(b)) else { return Vec::new() };
    let equal_width = a.width == b.width;
    let same_shape = equal_width && a.height == b.height;
    if same_shape && a.bytes == b.bytes {
        return Vec::new();
    }
    let columns = a.width.div_ceil(CELL);
    let rows = a.height.div_ceil(CELL);
    let mut changed = vec![false; columns * rows];
    for y in 0..a.height {
        let left = a.row(y);
        let right = b.row(scale(y, a.height, b.height));
        for (i, tile) in left.chunks(CELL).enumerate() {
            let cell = &mut changed[y / CELL * columns + i];
            if *cell {
                continue;
            }
            let x0 = i * CELL;
            *cell = if equal_width {
                tile.iter().zip(&right[x0..x0 + tile.len()]).any(|(p, q)| rgb_differs(p, q, tolerance))
            } else {
                tile.iter().enumerate().any(|(x, p)| rgb_differs(p, &right[scale(x0 + x, a.width, b.width)], tolerance))
            };
        }
    }

    let mut regions = Vec::new();
    let mut queue = Vec::new();
    for k in 0..changed.len() {
        if !std::mem::take(&mut changed[k]) {
            continue;
        }
        let mut bounds = [k % columns, k / columns, k % columns, k / columns];
        queue.push(k);
        while let Some(cell) = queue.pop() {
            let (x, y) = (cell % columns, cell / columns);
            bounds = [bounds[0].min(x), bounds[1].min(y), bounds[2].max(x), bounds[3].max(y)];
            let left = x.saturating_sub(2);
            let right = (x + 3).min(columns);
            for y2 in y.saturating_sub(2)..(y + 3).min(rows) {
                let row = y2 * columns;
                let base = row + left;
                for (i, item) in changed[base..row + right].iter_mut().enumerate() {
                    if std::mem::take(item) {
                        queue.push(base + i);
                    }
                }
            }
        }
        let edge = |cell: usize, extent: usize| cell.saturating_mul(CELL).min(extent) as u32;
        regions.push([edge(bounds[0], a.width), edge(bounds[1], a.height), edge(bounds[2] + 1, a.width), edge(bounds[3] + 1, a.height)]);
    }
    regions
}

fn rgb_differs(a: &[u8; 4], b: &[u8; 4], tolerance: u8) -> bool {
    a[0].abs_diff(b[0]) > tolerance || a[1].abs_diff(b[1]) > tolerance || a[2].abs_diff(b[2]) > tolerance
}
