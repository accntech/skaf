//! Estimate line spacing from projections of the ink onto both axes.
//! This needs two vectors of counters instead of a second page raster.
pub(crate) const SMALL_PITCH: f64 = 9.;
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Lines {
    Blank,
    Unclear,
    Pitch(f64),
}
impl Lines {
    pub fn wants_tiles(self) -> bool {
        self == Self::Unclear || matches!(self,Self::Pitch(v) if v<SMALL_PITCH)
    }
}

fn peak(c: &[f64]) -> Option<(usize, f64)> {
    let first = c.iter().position(|&x| x < 0.)?;
    let peaks = || c.windows(3).enumerate().skip(first).filter_map(|(i, w)| (w[1] > 0.05 && w[1] >= w[0] && w[1] > w[2]).then_some((i + 1, w[1])));
    let target = peaks().map(|p| p.1).fold(0., f64::max) * 0.6;
    peaks().find(|&(_, strength)| strength >= target)
}
fn spacing(profile: &[u64], extent: u32) -> Option<(f64, f64)> {
    let n = profile.len();
    let mut centered: Vec<_> = profile.iter().map(|&x| x as f64).collect();
    let end = ((31. * n as f64 / f64::from(extent)).ceil() as usize).clamp(4, 512).min(n / 3);
    if end < 4 {
        return None;
    }
    let mut sum = vec![0.];
    for (i, &v) in centered.iter().enumerate() {
        sum.push(sum[i] + v);
    }
    for (i, value) in centered.iter_mut().enumerate() {
        let low = i.saturating_sub(end);
        let hi = (i + end + 1).min(n);
        *value -= (sum[hi] - sum[low]) / (hi - low) as f64;
    }
    let dot = |lag| centered.iter().zip(centered.iter().skip(lag)).map(|(a, b)| a * b).sum::<f64>();
    let energy = dot(0);
    if energy == 0. {
        return None;
    }
    let c: Vec<_> = (0..=end).map(|lag| dot(lag) / energy).collect();
    let (lag, score) = peak(&c)?;
    (score > 0.20).then_some((lag as f64 * f64::from(extent) / n as f64, score * energy / n as f64))
}
pub(crate) fn lines(pixels: &[u8], width: u32, height: u32, channels: usize, input: (u32, u32)) -> Lines {
    let (w, h) = (width as usize, height as usize);
    if !(1..=4).contains(&channels)
        || w.min(h) < 2
        || input.0.min(input.1) == 0
        || w.max(h) > 65536
        || w.checked_mul(h).and_then(|n| n.checked_mul(channels)) != Some(pixels.len())
    {
        return Lines::Blank;
    }
    let mut cols = vec![0; w];
    let mut rows = vec![0; h];
    let mut range = (255, 0);
    for (row, acc) in pixels.chunks_exact(w * channels).zip(&mut rows) {
        for (px, col) in row.chunks_exact(channels).zip(&mut cols) {
            let shade = if channels < 3 { px[0] } else { ((77 * u32::from(px[0]) + 150 * u32::from(px[1]) + 29 * u32::from(px[2])) >> 8) as u8 };
            range = (range.0.min(shade), range.1.max(shade));
            let ink = u64::from(255 - shade);
            *acc += ink;
            *col += ink;
        }
    }
    if range.0 == range.1 {
        return Lines::Blank;
    }
    let a = spacing(&cols, input.0);
    let b = spacing(&rows, input.1);
    [a, b].into_iter().flatten().max_by(|a, b| a.1.total_cmp(&b.1)).map_or(Lines::Unclear, |(p, _)| Lines::Pitch(p))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The detector of the ocrs models reads 600 × 800 pixels.
    const INPUT: (u32, u32) = (600, 800);
    /// A4 at 300 dpi.
    const A4: (u32, u32) = (2480, 3508);

    /// A white grey page with lines of "words" (dark bars) every `pitch` pixels, 40 % of the
    /// pitch tall, within 200-pixel margins; `sideways` turns the lines a quarter turn.
    fn print(pitch: u32, sideways: bool) -> Vec<u8> {
        let (w, h) = A4;
        let mut px = vec![255u8; (w * h) as usize];
        for y in 200..h - 200 {
            for x in 200..w - 200 {
                let (along, line) = if sideways { (y, x) } else { (x, y) };
                // Words of 4 × 15 pixels with a space of 15 between them.
                if line % pitch < pitch * 2 / 5 && (along / 15) % 5 != 4 {
                    px[(y * w + x) as usize] = 0;
                }
            }
        }
        px
    }

    fn pitch_of(lines: Lines) -> f64 {
        match lines {
            Lines::Pitch(p) => p,
            other => panic!("no pitch: {other:?}"),
        }
    }

    #[test]
    fn a_blank_page_is_not_tiled() {
        let (w, h) = A4;
        let lines = lines(&vec![255u8; (w * h) as usize], w, h, 1, INPUT);
        assert_eq!(lines, Lines::Blank);
        assert!(!lines.wants_tiles());
    }

    #[test]
    fn large_print_is_not_tiled() {
        // Lines every 100 pixels of an A4 page at 300 dpi (8 mm, a 20-point font) repeat every
        // 100 × 800 / 3508 = 22.8 detector pixels.
        let (w, h) = A4;
        let lines = lines(&print(100, false), w, h, 1, INPUT);
        let p = pitch_of(lines);
        assert!((21.0..24.0).contains(&p), "{p}");
        assert!(!lines.wants_tiles());
    }

    #[test]
    fn small_print_is_tiled() {
        // Lines every 30 pixels (2.5 mm, a 7-point font): 6.8 detector pixels.
        let (w, h) = A4;
        let lines = lines(&print(30, false), w, h, 1, INPUT);
        let p = pitch_of(lines);
        assert!((6.0..7.5).contains(&p), "{p}");
        assert!(lines.wants_tiles());
        // The same page in RGB and RGBA.
        for channels in [3, 4] {
            let px: Vec<u8> = print(30, false).into_iter().flat_map(|v| std::iter::repeat_n(v, channels)).collect();
            assert_eq!(super::lines(&px, w, h, channels, INPUT), lines, "{channels} channels");
        }
    }

    #[test]
    fn sideways_small_print_is_tiled() {
        // Lines every 30 pixels across a 2480-pixel width: 30 × 600 / 2480 = 7.3 detector pixels.
        let (w, h) = A4;
        let lines = lines(&print(30, true), w, h, 1, INPUT);
        let p = pitch_of(lines);
        assert!((6.5..8.0).contains(&p), "{p}");
        assert!(lines.wants_tiles());
    }

    #[test]
    fn ink_without_lines_is_tiled() {
        // Noise (a picture, a blurred photo): the pixels cannot tell how tall the text is.
        let (w, h) = A4;
        let mut seed = 0x2545_f491_4f6c_dd1du64;
        let px: Vec<u8> = (0..w * h)
            .map(|_| {
                seed ^= seed << 13;
                seed ^= seed >> 7;
                seed ^= seed << 17;
                if seed & 1 == 0 { 0 } else { 255 }
            })
            .collect();
        let lines = lines(&px, w, h, 1, INPUT);
        assert_eq!(lines, Lines::Unclear);
        assert!(lines.wants_tiles());
    }

    #[test]
    fn odd_inputs_give_an_answer_without_panicking() {
        assert_eq!(lines(&[], 0, 0, 1, INPUT), Lines::Blank);
        assert_eq!(lines(&[0], 1, 1, 1, INPUT), Lines::Blank);
        assert_eq!(lines(&[0, 0, 0], 1, 1, 3, INPUT), Lines::Blank);
        // Fewer or more bytes than the size claims, no channels, too many, a detector of no size.
        assert_eq!(lines(&[0; 7], 2, 2, 2, INPUT), Lines::Blank);
        assert_eq!(lines(&[0; 4], 2, 2, 0, INPUT), Lines::Blank);
        assert_eq!(lines(&[0; 20], 2, 2, 5, INPUT), Lines::Blank);
        assert_eq!(lines(&[0; 4], u32::MAX, u32::MAX, 4, INPUT), Lines::Blank);
        assert_eq!(lines(&print(30, false), A4.0, A4.1, 1, (0, 0)), Lines::Blank);
        // A sliver: one side shrinks to nothing, or too short to show a pitch.
        assert_eq!(lines(&[0; 5000], 1, 5000, 1, INPUT), Lines::Blank);
        let tall = (0..3 * 40_000u32).map(|i| if (i / 3) % 30 < 12 { 0 } else { 255 }).collect::<Vec<u8>>();
        let _ = lines(&tall, 3, 40_000, 1, INPUT);
        // A black page: ink everywhere, but nothing that varies.
        assert_eq!(lines(&vec![0u8; 2000 * 2000], 2000, 2000, 1, INPUT), Lines::Blank);
    }

    #[test]
    fn the_first_strong_peak_is_the_pitch() {
        // Peaks at 5 (0.5), 10 (0.8), 15 (0.3): 5 is past the share of the strongest, so it is
        // the pitch and 10 its double.
        let mut c = vec![0.0; 18];
        c[0] = 1.0;
        c[2] = -0.2;
        c[5] = 0.5;
        c[10] = 0.8;
        c[15] = 0.3;
        assert_eq!(peak(&c), Some((5, 0.5)));
        c[5] = 0.4;
        assert_eq!(peak(&c), Some((10, 0.8)));
        // No zero crossing, or nothing above the floor: no pitch.
        assert_eq!(peak(&[1.0, 0.5, 0.4, 0.5, 0.3]), None);
        assert_eq!(peak(&[1.0, -0.1, 0.01, 0.0, 0.02, 0.0]), None);
        assert_eq!(peak(&[]), None);
    }
}
