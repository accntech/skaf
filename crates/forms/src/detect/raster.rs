//! Field detection on scanned pages: the [`Shapes`] that [`detect`](super::detect) needs, read
//! from a picture of the page instead of its content stream.
//!
//! Steps:
//! - Ink is a pixel clearly darker than the paper around it (a local mean, so the uneven paper
//!   of a scan or photo still reads as paper).
//! - Straight lines are runs of ink at least [`MIN_LINE`] long, horizontal or vertical, with
//!   short gaps (noise, a faint print) bridged.
//! - A box is a patch of paper that the lines enclose and that is close to a rectangle. Its
//!   writing area is the whole box when it is empty, or else the largest band of empty rows or
//!   columns in it (many official forms print a small label in the corner of each box).
//! - The remaining horizontal lines, the ones that are not the edge of a box, are rules.
//! - Small isolated ink rings are recorded separately as potential radio buttons.
//!
//! Everything is bounded: pictures larger than [`MAX_PIXELS`] are refused (the caller renders
//! at a resolution that fits), and the results are capped.

use super::Shapes;

/// The largest picture analysed (about A3 at 200 dpi).
pub const MAX_PIXELS: usize = 12_000_000;
/// The shortest run of ink that counts as a line, in points (a check box side is at least 5).
const MIN_LINE: f64 = 4.0;
/// Gaps up to this long (points) inside a line are bridged.
const GAP: f64 = 1.0;
/// Lines thicker than this (points, on average) are dark areas, not rules.
const MAX_THICKNESS: f64 = 3.0;
/// The shortest rule reported, in points ([`detect`](super::detect) wants 40 for a field).
const MIN_RULE: f64 = 20.0;
/// A box is at least this share of its bounding rectangle (a skewed scan loses a little).
const RECTANGULAR: f64 = 0.75;
/// Boxes taller than this (points) are frames around parts of the form, not places to write.
const MAX_BOX_HEIGHT: f64 = 120.0;
/// At most this many boxes, rules or circles are reported per shape type.
const MAX_SHAPES: usize = 4000;

/// A grey picture (0 black, 255 white) and its size.
struct Grey {
    w: usize,
    h: usize,
    v: Vec<u8>,
}

/// The shapes in `rgba` (premultiplied RGBA8, `width` × `height`, the whole page as displayed),
/// where `px_per_pt` pixels make a point. Coordinates are points with the origin at the
/// picture's bottom-left and y up, the frame [`detect`](super::detect) expects. Empty when the
/// picture is malformed or larger than [`MAX_PIXELS`].
pub fn shapes(rgba: &[u8], width: u32, height: u32, px_per_pt: f64) -> Shapes {
    let (w, h) = (width as usize, height as usize);
    let valid = w >= 8
        && h >= 8
        && px_per_pt.is_finite()
        && (0.25..=20.0).contains(&px_per_pt)
        && w.checked_mul(h).is_some_and(|n| n <= MAX_PIXELS)
        && w.checked_mul(h).and_then(|n| n.checked_mul(4)) == Some(rgba.len());
    if !valid {
        return Shapes::default();
    }
    let grey = grey(rgba, w, h);
    let ink = ink(&grey, px_per_pt);
    let px = |pt: f64| (pt * px_per_pt).round().max(1.0) as usize;
    let (min_line, gap) = (px(MIN_LINE), px(GAP));
    let horizontal = runs(&ink, w, h, min_line, gap, true);
    let vertical = runs(&ink, w, h, min_line, gap, false);
    // The lines, a pixel thicker so that a hairline crack in a corner still encloses.
    let lines = dilated_lines(&horizontal, &vertical, w, h);
    let areas = enclosed(&lines, &ink, w, h, px_per_pt);
    let to_pt = |x: usize, y: usize| [x as f64 / px_per_pt, (h as f64 - y as f64) / px_per_pt];
    let rect_to_pt = |[x0, y0, x1, y1]: [usize; 4]| {
        let (a, b) = (to_pt(x0, y1), to_pt(x1, y0));
        [a[0], a[1], b[0], b[1]]
    };
    let circles = circles(&ink, w, h, px_per_pt);
    let tol = px(2.0);
    let mut out = Shapes::default();
    for area in areas {
        // The straight strokes near a ring's four extrema can also enclose a paper region.
        // If that region coincides with the ring, keep only the radio geometry.
        let first = circles.partition_point(|c| c[1] < area[1].saturating_sub(tol));
        let near_ring =
            circles[first..].iter().take_while(|c| c[1] <= area[1] + tol).any(|circle| area.iter().zip(circle).all(|(a, b)| a.abs_diff(*b) <= tol));
        if !near_ring {
            out.boxes.push(rect_to_pt(area));
        }
    }
    out.circles.extend(circles.into_iter().map(rect_to_pt));
    // Whether a vertical line passes the end of a horizontal one at column `x`.
    let attached = |x: usize, l: &Component| {
        (l.y0.saturating_sub(tol)..l.y1.saturating_add(tol).min(h))
            .any(|y| (x.saturating_sub(tol)..x.saturating_add(tol + 1).min(w)).any(|x| vertical.get(y * w + x).copied().unwrap_or(false)))
    };
    for l in components(&horizontal, w, h) {
        let len = l.x1 - l.x0;
        let thick = l.count as f64 / len.max(1) as f64;
        if (len as f64) < MIN_RULE * px_per_pt || thick > MAX_THICKNESS * px_per_pt {
            continue;
        }
        let y = l.y_sum as f64 / l.count.max(1) as f64;
        // The scan's own border is not a line on the form.
        if y < tol as f64 || y > h.saturating_sub(tol) as f64 {
            continue;
        }
        // Closed at both ends: the edge of a box, a table or a frame, not a line to write on.
        if attached(l.x0, &l) && attached(l.x1 - 1, &l) {
            continue;
        }
        let y = (h as f64 - y) / px_per_pt;
        out.rules.push([l.x0 as f64 / px_per_pt, y, l.x1 as f64 / px_per_pt, y]);
        if out.rules.len() == MAX_SHAPES {
            break;
        }
    }
    out
}

/// The bounding boxes of evenly rounded rings, ordered by the top row of each component.
fn circles(ink: &[bool], width: usize, height: usize, px_per_pt: f64) -> Vec<[usize; 4]> {
    components(ink, width, height)
        .filter_map(|c| {
            let (w, h) = ((c.x1 - c.x0) as f64, (c.y1 - c.y0) as f64);
            let small = w.min(h);
            let large = w.max(h);
            if small < (5.0 * px_per_pt).max(7.0)
                || large > 24.0 * px_per_pt
                || small < 0.78 * large
                || c.x0 == 0
                || c.y0 == 0
                || c.x1 == width
                || c.y1 == height
                || c.count as f64 > 0.57 * w * h
            {
                return None;
            }
            // An isolated choice has a little white space on both sides. Reject round
            // letters embedded in printed words even when the scan has no text layer.
            let pad = (1.5 * px_per_pt).round() as usize;
            let next_to_ink = (c.y0..c.y1)
                .filter(|&y| (c.x0.saturating_sub(pad)..c.x0).chain(c.x1..c.x1.saturating_add(pad).min(width)).any(|x| ink[y * width + x]))
                .count();
            if next_to_ink as f64 > 0.2 * h {
                return None;
            }
            let cx = c.x0 as f64 + (w - 1.0) * 0.5;
            let cy = c.y0 as f64 + (h - 1.0) * 0.5;
            let rx = (w - 1.0) * 0.5;
            let ry = (h - 1.0) * 0.5;
            let sample = |dx: f64, dy: f64| {
                let x = (cx + rx * dx).round() as usize;
                let y = (cy + ry * dy).round() as usize;
                y < height && x < width && ink[y * width + x]
            };
            // An unmarked ring has a blank centre. Project spokes towards the expected edge
            // of an ellipse to distinguish its contour from a square or a diamond.
            if [[0.0, 0.0], [-0.4, 0.0], [0.4, 0.0], [0.0, -0.4], [0.0, 0.4]].into_iter().any(|[x, y]| sample(x, y)) {
                return None;
            }
            let coverage = (0..16)
                .filter(|&i| {
                    let (sin, cos) = (i as f64 * std::f64::consts::TAU / 16.0).sin_cos();
                    [0.84, 0.92, 1.0, 1.06].into_iter().any(|r| sample(r * cos, r * sin))
                })
                .count();
            (coverage >= 14).then_some([c.x0, c.y0, c.x1, c.y1])
        })
        .take(MAX_SHAPES)
        .collect()
}

/// Luminance over white paper (a transparent pixel is paper).
fn grey(rgba: &[u8], w: usize, h: usize) -> Grey {
    let colors = rgba.as_chunks::<4>().0;
    let v = colors
        .iter()
        .map(|pixel| {
            let [red, green, blue, alpha] = pixel.map(u16::from);
            // Channel weights sum to 256, so the sum fits a u16 even for white.
            let luma = (red * 77 + green * 150 + blue * 29) / 256;
            let paper = 255 - alpha;
            (luma + paper).min(255) as u8
        })
        .collect();
    Grey { w, h, v }
}

/// Which pixels are ink: darker than 80 % of the mean around them (a window of about 20 points),
/// or dark outright.
fn ink(g: &Grey, px_per_pt: f64) -> Vec<bool> {
    let (w, h) = (g.w, g.h);
    let r = ((10.0 * px_per_pt).round() as usize).clamp(2, 200);
    // Each horizontal mean is truncated before the vertical mean. Keep only the rows that
    // still contribute to that vertical mean and update contiguous column sums together.
    fn horizontal(input: &[u8], radius: usize, output: &mut Vec<u8>) {
        output.clear();
        let mut first = 0;
        let mut last = (radius + 1).min(input.len());
        let mut sum: u32 = input[..last].iter().map(|&value| u32::from(value)).sum();
        for center in 0..input.len() {
            output.push((sum / (last - first) as u32) as u8);
            if center >= radius {
                sum -= u32::from(input[first]);
                first += 1;
            }
            if let Some(&value) = input.get(last) {
                sum += u32::from(value);
                last += 1;
            }
        }
    }

    let mut sums = vec![0u32; w];
    let mut active = std::collections::VecDeque::<Vec<u8>>::new();
    let mut source = g.v.chunks_exact(w);
    let mut add = |row: &mut Vec<u8>, sums: &mut [u32]| -> bool {
        let Some(input) = source.next() else { return false };
        horizontal(input, r, row);
        for (sum, value) in sums.iter_mut().zip(row) {
            *sum += u32::from(*value);
        }
        true
    };
    for _ in 0..(r + 1).min(h) {
        let mut row = Vec::with_capacity(w);
        add(&mut row, &mut sums);
        active.push_back(row);
    }
    let mut bits = Vec::with_capacity(w * h);
    for (y, pixels) in g.v.chunks_exact(w).enumerate() {
        let height = active.len() as u32;
        bits.extend(pixels.iter().zip(&sums).map(|(&value, &sum)| {
            let value = u32::from(value);
            value < 96 || (value < 224 && value * 5 < 4 * (sum / height))
        }));
        let mut reusable = if y >= r {
            if let Some(row) = active.pop_front() {
                for (sum, &value) in sums.iter_mut().zip(&row) {
                    *sum -= u32::from(value);
                }
                row
            } else {
                Vec::new()
            }
        } else {
            Vec::new()
        };
        if add(&mut reusable, &mut sums) {
            active.push_back(reusable);
        }
    }
    bits
}

/// The pixels on straight runs of ink at least `min` long, along rows (`across`) or columns,
/// with gaps up to `gap` bridged. A run is nearly solid: a word in small print, its letters
/// run together by noise, has more gaps than a line.
fn runs(ink: &[bool], w: usize, h: usize, min: usize, gap: usize, across: bool) -> Vec<bool> {
    let mut output = vec![false; w * h];
    let (lines, count, step, advance) = if across { (h, w, 1, w) } else { (w, h, w, 1) };
    for line in 0..lines {
        let base = line * advance;
        let marks = (0..count).filter(|&i| ink.get(base + i * step).copied().unwrap_or(false));
        let mut marks = marks.peekable();
        while let Some(start) = marks.next() {
            let (mut end, mut n) = (start, 1);
            while marks.peek().is_some_and(|&next| next - end - 1 <= gap) {
                end = marks.next().unwrap_or(end);
                n += 1;
            }
            let len = end - start + 1;
            if len < min || n < len - len / 4 {
                continue;
            }
            if across {
                output[base + start..=base + end].fill(true);
            } else {
                for i in start..=end {
                    output[base + i * step] = true;
                }
            }
        }
    }
    output
}

/// Dilate both line masks by one pixel in the four cardinal directions.
fn dilated_lines(horizontal: &[bool], vertical: &[bool], w: usize, h: usize) -> Vec<bool> {
    let mut result = vec![false; w * h];
    for (index, (&horizontal, &vertical)) in horizontal.iter().zip(vertical).enumerate() {
        if horizontal || vertical {
            result[index] = true;
            let (x, y) = (index % w, index / w);
            if x > 0 {
                result[index - 1] = true;
            }
            if x + 1 < w {
                result[index + 1] = true;
            }
            if y > 0 {
                result[index - w] = true;
            }
            if y + 1 < h {
                result[index + w] = true;
            }
        }
    }
    result
}

struct RegionScan<'a, T> {
    mask: &'a [bool],
    width: usize,
    height: usize,
    marks: Vec<T>,
    unmarked: T,
    match_value: bool,
    connect_diagonals: bool,
    pending: Vec<(usize, usize, usize)>,
}

impl<T: Copy + PartialEq> RegionScan<'_, T> {
    fn open(&self, index: usize) -> bool {
        self.marks[index] == self.unmarked && self.mask[index] == self.match_value
    }

    fn claim(&mut self, x: usize, y: usize, mark: T) -> usize {
        let row = y * self.width;
        let mut start = x;
        while start > 0 && self.open(row + start - 1) {
            start -= 1;
        }
        let mut end = x + 1;
        while end < self.width && self.open(row + end) {
            end += 1;
        }
        self.marks[row + start..row + end].fill(mark);
        self.pending.push((start, end, y));
        end
    }

    /// Flood by horizontal spans. Every queued span is already marked and owns all of its
    /// unclaimed neighboring pixels in the same row.
    fn component(&mut self, seed: usize, mark: T) -> Component {
        let mut shape = Component { x0: usize::MAX, x1: 0, y0: usize::MAX, y1: 0, count: 0, y_sum: 0 };
        self.claim(seed % self.width, seed / self.width, mark);
        while let Some((left, right, y)) = self.pending.pop() {
            shape.x0 = shape.x0.min(left);
            shape.x1 = shape.x1.max(right);
            shape.y0 = shape.y0.min(y);
            shape.y1 = shape.y1.max(y + 1);
            shape.count += right - left;
            shape.y_sum += y as u64 * (right - left) as u64;
            let diagonal = usize::from(self.connect_diagonals);
            let edge = (right + diagonal).min(self.width);
            for row in [y.checked_sub(1), (y + 1 < self.height).then_some(y + 1)].into_iter().flatten() {
                let mut x = left.saturating_sub(diagonal);
                while x < edge {
                    x = if self.open(row * self.width + x) { self.claim(x, row, mark) } else { x + 1 };
                }
            }
        }
        shape
    }
}

/// Enclosed components of paper, followed in top-left pixel order.
fn enclosed(lines: &[bool], ink: &[bool], w: usize, h: usize, px_per_pt: f64) -> Vec<[usize; 4]> {
    let mut scan = RegionScan {
        mask: lines,
        width: w,
        height: h,
        marks: vec![0u32; w * h],
        unmarked: 0,
        match_value: false,
        connect_diagonals: false,
        pending: Vec::new(),
    };
    let mut areas = Vec::new();
    let min = (MIN_LINE * px_per_pt) as usize;
    let max_height = (MAX_BOX_HEIGHT * px_per_pt) as usize;
    let mut mark = 0;
    for seed in 0..w * h {
        if !scan.open(seed) {
            continue;
        }
        mark += 1;
        let Component { x0, y0, x1, y1, count, .. } = scan.component(seed, mark);
        let (width, height) = (x1 - x0, y1 - y0);
        let border = x0 == 0 || y0 == 0 || x1 == w || y1 == h;
        if !border
            && width >= min
            && (min..=max_height).contains(&height)
            && count as f64 >= RECTANGULAR * (width * height) as f64
            && let Some(area) = writing_area(&scan.marks, ink, [w, h], [x0, y0, x1, y1], mark, px_per_pt)
        {
            areas.push(area);
            if areas.len() == MAX_SHAPES {
                break;
            }
        }
    }
    areas
}

/// Where to write in the region `id` with bounding rectangle `rect`, in pixels: all of it when it is empty,
/// else the largest band of empty rows big enough for a line of handwriting (below or above a
/// label), else the largest such band of columns (beside one). A small square (a check box)
/// with ink in it is already ticked or is a letter, not a blank. Ink counts anywhere in the
/// rectangle except inside other regions: the strokes of a label are lines of their own.
///
/// A side of the area that is a side of the region reaches out to the middle of the line around
/// it (the region stops short of it by the dilation and half a line); a side that faces a label
/// keeps a point away from it.
fn writing_area(label: &[u32], ink: &[bool], [w, h]: [usize; 2], rect: [usize; 4], id: u32, px_per_pt: f64) -> Option<[usize; 4]> {
    let [x0, y0, x1, y1] = rect;
    let width = x1.checked_sub(x0)?;
    let height = y1.checked_sub(y0)?;
    let mut rows = Vec::with_capacity(height);
    let mut columns = vec![0; width];
    for row in y0..y1 {
        let left = row.checked_mul(w)?.checked_add(x0)?;
        let right = left.checked_add(width)?;
        let label_row = label.get(left..right)?;
        let ink_row = ink.get(left..right)?;
        let mut count = 0;
        for ((&label, &ink), column) in label_row.iter().zip(ink_row).zip(&mut columns) {
            if ink && (label == 0 || label == id) {
                count += 1;
                *column += 1;
            }
        }
        rows.push(count);
    }

    let row_noise = (width / 200).max(1);
    let col_noise = (height / 200).max(1);
    let no_print = rows.iter().all(|&count| count <= row_noise);
    let area = if no_print {
        rect
    } else if width as f64 <= 24.0 * px_per_pt && height as f64 <= 24.0 * px_per_pt {
        return None;
    } else {
        let longest_blank_run = |projection: &[usize], noise: usize| {
            let mut offset = 0;
            let mut best = 0..0;
            for band in projection.split(|&value| value > noise) {
                let end = offset + band.len();
                if band.len() > best.len() {
                    best = offset..end;
                }
                offset = end + 1;
            }
            best
        };
        let min_width = 40.0 * px_per_pt;
        let min_height = 12.0 * px_per_pt;
        let row = longest_blank_run(&rows, row_noise);
        if row.len() as f64 >= min_height && width as f64 >= min_width {
            [x0, y0 + row.start, x1, y0 + row.end]
        } else {
            let column = longest_blank_run(&columns, col_noise);
            if (column.len() as f64) < min_width || (height as f64) < min_height {
                return None;
            }
            [x0 + column.start, y0, x0 + column.end, y1]
        }
    };

    let pt = |length: f64| (length * px_per_pt).round().max(1.0) as usize;
    let pad = pt(0.5).saturating_add(1);
    let gap = pt(1.0);
    let low = |value: usize, edge| if value == edge { value.saturating_sub(pad) } else { value.saturating_add(gap) };
    let high = |value: usize, edge, limit| if value == edge { value.saturating_add(pad).min(limit) } else { value.saturating_sub(gap) };
    let area = [low(area[0], x0), low(area[1], y0), high(area[2], x1, w), high(area[3], y1, h)];
    (area[0] < area[2] && area[1] < area[3]).then_some(area)
}

/// A connected piece of a line mask.
struct Component {
    x0: usize,
    x1: usize,
    y0: usize,
    y1: usize,
    count: usize,
    /// The sum of the rows of its pixels (u64: on 32-bit targets it outgrows `usize`).
    y_sum: u64,
}

/// The 8-connected pieces of `mask`.
fn components(mask: &[bool], w: usize, h: usize) -> impl Iterator<Item = Component> + '_ {
    let mut scan = RegionScan {
        mask,
        width: w,
        height: h,
        marks: vec![false; w * h],
        unmarked: false,
        match_value: true,
        connect_diagonals: true,
        pending: Vec::new(),
    };
    let mut next = 0;
    std::iter::from_fn(move || {
        let seed = (next..w * h).find(|&seed| scan.open(seed))?;
        next = seed + 1;
        Some(scan.component(seed, true))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A white page `w` × `h` pixels to draw a form on, two pixels to the point.
    struct Page {
        w: usize,
        h: usize,
        px: Vec<u8>,
    }

    const S: f64 = 2.0;

    impl Page {
        fn new(w: usize, h: usize) -> Self {
            Page { w, h, px: vec![255; w * h * 4] }
        }
        fn fill(&mut self, x0: usize, y0: usize, x1: usize, y1: usize, v: u8) {
            for y in y0..y1.min(self.h) {
                for x in x0..x1.min(self.w) {
                    let i = (y * self.w + x) * 4;
                    self.px[i..i + 3].copy_from_slice(&[v, v, v]);
                }
            }
        }
        /// An outlined box, `t` pixels thick.
        fn frame(&mut self, x0: usize, y0: usize, x1: usize, y1: usize, t: usize) {
            self.fill(x0, y0, x1, y0 + t, 0);
            self.fill(x0, y1 - t, x1, y1, 0);
            self.fill(x0, y0, x0 + t, y1, 0);
            self.fill(x1 - t, y0, x1, y1, 0);
        }
        /// Something like a word: short strokes, none a line.
        fn word(&mut self, x: usize, y: usize, letters: usize) {
            for i in 0..letters {
                self.fill(x + i * 12, y, x + i * 12 + 2, y + 14, 30);
                self.fill(x + i * 12 + 4, y + 6, x + i * 12 + 9, y + 8, 30);
            }
        }
        fn shapes(&self) -> Shapes {
            shapes(&self.px, self.w as u32, self.h as u32, S)
        }
    }

    /// Points (y up) of a pixel rectangle on a page `h` pixels high.
    fn pt(h: usize, [x0, y0, x1, y1]: [usize; 4]) -> [f64; 4] {
        [x0 as f64 / S, (h - y1) as f64 / S, x1 as f64 / S, (h - y0) as f64 / S]
    }

    fn near(a: [f64; 4], b: [f64; 4], tol: f64) -> bool {
        a.iter().zip(b).all(|(p, q)| (p - q).abs() <= tol)
    }

    #[test]
    fn moving_luminance_matches_the_separable_reference_at_edges() {
        for (width, height, scale) in [(9, 8, 0.25), (19, 13, 0.5), (13, 19, 1.0)] {
            let grey = Grey { w: width, h: height, v: (0..width * height).map(|i| ((i * 59 + i * i) % 255) as u8).collect() };
            let radius = ((10.0_f64 * scale).round() as usize).clamp(2, 200);
            let horizontal = |x: usize, y: usize| {
                let start = x.saturating_sub(radius);
                let end = (x + radius + 1).min(width);
                let sum: u32 = grey.v[y * width + start..y * width + end].iter().map(|&pixel| u32::from(pixel)).sum();
                sum / (end - start) as u32
            };
            let expected: Vec<_> = (0..width * height)
                .map(|index| {
                    let (x, y) = (index % width, index / width);
                    let start = y.saturating_sub(radius);
                    let end = (y + radius + 1).min(height);
                    let mean = (start..end).map(|row| horizontal(x, row)).sum::<u32>() / (end - start) as u32;
                    let pixel = u32::from(grey.v[index]);
                    pixel < 96 || (pixel * 5 < mean * 4 && pixel < 224)
                })
                .collect();
            assert_eq!(ink(&grey, scale), expected);
        }
    }

    #[test]
    fn a_scanned_form_gives_its_rules_boxes_and_check_boxes() {
        let mut p = Page::new(600, 400);
        // A label and the rule to write on after it.
        p.word(20, 40, 4);
        p.fill(80, 56, 400, 58, 0);
        // An empty box, and a box with a small label in its top-left corner.
        p.frame(20, 100, 420, 150, 2);
        p.frame(20, 180, 420, 260, 2);
        p.word(26, 186, 3);
        // A check box (10 pt) with a label to its right.
        p.frame(20, 300, 40, 320, 2);
        p.word(50, 303, 5);
        let s = p.shapes();
        assert_eq!(s.rules.len(), 1, "{s:?}");
        let r = s.rules[0];
        assert!((r[0] - 40.0).abs() < 1.5 && (r[2] - 200.0).abs() < 1.5 && (r[1] - (400.0 - 57.0) / S).abs() < 1.0, "{r:?}");
        assert_eq!(s.boxes.len(), 3, "{s:?}");
        // The empty box is the inside of its frame (give or take the line).
        assert!(s.boxes.iter().any(|b| near(*b, pt(400, [20, 100, 420, 150]), 2.0)), "{s:?}");
        // The labelled box: only the part below the label.
        let lower = s.boxes.iter().find(|b| (b[1] - (400.0 - 260.0) / S).abs() < 2.0).expect("labelled box");
        assert!(lower[3] <= (400.0 - 200.0) / S + 2.0 && lower[3] - lower[1] >= 12.0, "{lower:?}");
        // The check box is square and about 10 pt.
        assert!(s.boxes.iter().any(|b| near(*b, pt(400, [20, 300, 40, 320]), 1.5)), "{s:?}");
    }

    #[test]
    fn scanned_radio_rings_are_distinct_from_squares_diamonds_and_bullets() {
        let mut p = Page::new(240, 180);
        for (center, shape) in [([25_usize, 25], "ring"), ([25, 55], "ring"), ([25, 85], "diamond"), ([25, 115], "bullet"), ([25, 145], "marked")] {
            let [cx, cy] = center;
            for y in cy - 12..=cy + 12 {
                for x in cx - 12..=cx + 12 {
                    let (dx, dy) = (x.abs_diff(cx) as f64, y.abs_diff(cy) as f64);
                    let radius = dx.hypot(dy);
                    let dark = match shape {
                        "diamond" => (10.0..=12.0).contains(&(dx + dy)),
                        "bullet" => radius <= 11.0,
                        "marked" => (9.0..=11.0).contains(&radius) || radius <= 3.0,
                        _ => (9.0..=11.0).contains(&radius),
                    };
                    if dark {
                        p.fill(x, y, x + 1, y + 1, 0);
                    }
                }
            }
        }
        p.frame(50, 15, 71, 36, 2);
        for y in [18, 48, 78, 108, 138] {
            p.word(86, y, 6);
        }
        let shapes = p.shapes();
        assert_eq!(shapes.circles.len(), 2, "{shapes:?}");
        for y in [25, 55] {
            let expected = pt(180, [14, y - 11, 37, y + 12]);
            assert!(shapes.circles.iter().any(|r| near(*r, expected, 1.0)), "{shapes:?}");
            assert!(!shapes.boxes.iter().any(|r| near(*r, expected, 3.0)), "{shapes:?}");
        }
        assert!(shapes.boxes.iter().any(|r| near(*r, pt(180, [50, 15, 71, 36]), 2.0)), "{shapes:?}");
    }

    #[test]
    fn text_and_a_frame_around_the_page_are_not_shapes() {
        let mut p = Page::new(400, 300);
        for line in 0..6 {
            p.word(30, 30 + line * 30, 20);
        }
        // A frame around the whole page, and a solid dark bar (a logo, a censored part).
        p.frame(4, 4, 396, 296, 2);
        p.fill(40, 240, 360, 270, 0);
        let s = p.shapes();
        assert!(s.boxes.is_empty() && s.rules.is_empty() && s.circles.is_empty(), "{s:?}");
    }

    #[test]
    fn noise_and_uneven_paper_do_not_hide_the_lines() {
        let mut p = Page::new(600, 300);
        p.fill(80, 56, 400, 58, 0);
        p.frame(20, 100, 420, 150, 2);
        p.frame(20, 200, 40, 220, 2);
        // Paper that darkens to the right (a shadow) and speckled with deterministic noise; the
        // lines lose some pixels.
        let mut seed: u32 = 12345;
        for y in 0..p.h {
            for x in 0..p.w {
                seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12345);
                let noise = (seed >> 16) % 41;
                let i = (y * p.w + x) * 4;
                let v = p.px[i];
                let shade = (x * 60 / p.w) as u8;
                let v = if v == 0 { if noise < 3 { 200 } else { 40 + noise as u8 } } else { 255u8.saturating_sub(shade).saturating_sub(noise as u8) };
                p.px[i..i + 3].copy_from_slice(&[v, v, v]);
            }
        }
        let s = p.shapes();
        assert_eq!(s.rules.len(), 1, "{s:?}");
        assert_eq!(s.boxes.len(), 2, "{s:?}");
    }

    #[test]
    fn malformed_pictures_give_nothing() {
        let white = vec![255u8; 64 * 64 * 4];
        assert_eq!(shapes(&white, 64, 64, 2.0), Shapes::default());
        // Size and data disagree, sizes overflow, or the scale is nonsense.
        assert_eq!(shapes(&white, 64, 65, 2.0), Shapes::default());
        assert_eq!(shapes(&white, u32::MAX, u32::MAX, 2.0), Shapes::default());
        assert_eq!(shapes(&[], 0, 0, 2.0), Shapes::default());
        for s in [0.0, -1.0, f64::NAN, f64::INFINITY, 1e9] {
            assert_eq!(shapes(&white, 64, 64, s), Shapes::default(), "{s}");
        }
        // All black: one dark area, no lines.
        let black: Vec<u8> = [0u8, 0, 0, 255].repeat(64 * 64);
        assert_eq!(shapes(&black, 64, 64, 2.0), Shapes::default());
    }
}
