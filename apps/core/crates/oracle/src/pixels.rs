//! Decode grayscale rendering fixtures and compare their 3 × 3 pixel neighborhoods.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Gray<'a> {
    width: usize,
    height: usize,
    pixels: &'a [u8],
}

impl<'a> Gray<'a> {
    pub fn new(width: usize, height: usize, pixels: &'a [u8]) -> Option<Self> {
        if pixels.len() != width.checked_mul(height)? {
            return None;
        }
        Some(Self { width, height, pixels })
    }

    pub fn width(&self) -> usize {
        self.width
    }

    pub fn height(&self) -> usize {
        self.height
    }

    pub fn get(&self, x: usize, y: usize) -> Option<u8> {
        let (_, row) = self.pixels.split_at_checked(y.checked_mul(self.width)?)?;
        row.get(..self.width)?.get(x).copied()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SizeMismatch {
    pub a: (usize, usize),
    pub b: (usize, usize),
}

impl std::fmt::Display for SizeMismatch {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let ((aw, ah), (bw, bh)) = (self.a, self.b);
        write!(f, "comparison requires a common render scale ({aw}x{ah} and {bw}x{bh})")
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Diff {
    /// Larger of the two directional counts of missing neighborhood matches.
    pub differing: usize,
    pub total: usize,
    /// Largest difference between pixels at the same coordinates.
    pub max_delta: u8,
}

impl Diff {
    pub fn fraction(&self) -> f64 {
        self.differing as f64 / self.total.max(1) as f64
    }

    pub fn percent(&self) -> f64 {
        100.0 * self.fraction()
    }
}

pub fn compare(a: Gray<'_>, b: Gray<'_>, tolerance: u8) -> Result<Diff, SizeMismatch> {
    let (width, height) = (a.width(), a.height());
    if (width, height) != (b.width(), b.height()) {
        return Err(SizeMismatch { a: (width, height), b: (b.width(), b.height()) });
    }
    let mut diff = Diff { differing: 0, total: a.pixels.len(), max_delta: 0 };
    if a.pixels == b.pixels {
        return Ok(diff);
    }

    let mut absent_from_a = 0;
    let mut absent_from_b = 0;
    for (index, (&ap, &bp)) in a.pixels.iter().zip(b.pixels).enumerate() {
        let delta = ap.abs_diff(bp);
        diff.max_delta = diff.max_delta.max(delta);
        if delta <= tolerance {
            continue;
        }
        let (x, y) = (index % width, index / width);
        let columns = x.saturating_sub(1)..(x + 2).min(width);
        let mut found_a = false;
        let mut found_b = false;
        for row in y.saturating_sub(1)..(y + 2).min(height) {
            let base = row * width;
            let range = (base + columns.start)..(base + columns.end);
            for (&neighbor_a, &neighbor_b) in a.pixels[range.clone()].iter().zip(&b.pixels[range]) {
                found_a |= bp.abs_diff(neighbor_a) <= tolerance;
                found_b |= ap.abs_diff(neighbor_b) <= tolerance;
                if found_a && found_b {
                    break;
                }
            }
            if found_a && found_b {
                break;
            }
        }
        absent_from_a += usize::from(!found_a);
        absent_from_b += usize::from(!found_b);
    }
    diff.differing = absent_from_a.max(absent_from_b);
    Ok(diff)
}

/// Read an 8-bit binary Netpbm grayscale image.
pub fn decode_pgm(bytes: &[u8]) -> Option<(usize, usize, Vec<u8>)> {
    let mut header = bytes.strip_prefix(b"P5")?;
    if !header.first()?.is_ascii_whitespace() {
        return None;
    }
    let width = decimal(next_pgm_token(&mut header)?)?;
    let height = decimal(next_pgm_token(&mut header)?)?;
    if next_pgm_token(&mut header)? != b"255" {
        return None;
    }
    // The separator consumes one byte. A whitespace byte can be the first pixel.
    let raster = header.get(1..)?.get(..width.checked_mul(height)?)?;
    Some((width, height, raster.to_vec()))
}

fn next_pgm_token<'a>(input: &mut &'a [u8]) -> Option<&'a [u8]> {
    loop {
        *input = input.trim_ascii_start();
        if !input.starts_with(b"#") {
            break;
        }
        let end = input.iter().position(|&b| b == b'\n')?;
        *input = input.get(end + 1..)?;
    }
    let end = input.iter().position(u8::is_ascii_whitespace)?;
    let (token, rest) = input.split_at(end);
    *input = rest;
    Some(token)
}

fn decimal(bytes: &[u8]) -> Option<usize> {
    if bytes.is_empty() || !bytes.iter().all(u8::is_ascii_digit) {
        return None;
    }
    bytes.iter().try_fold(0usize, |n, &digit| n.checked_mul(10)?.checked_add(usize::from(digit - b'0')))
}

/// Decode premultiplied RGB_ALPHA PAM, then composite over white and convert to Rec. 601 luma.
pub fn decode_pam_gray(bytes: &[u8]) -> Option<(usize, usize, Vec<u8>)> {
    let mut lines = bytes.split_inclusive(|&b| b == b'\n');
    let first_line = lines.next()?;
    if first_line.trim_ascii_end() != b"P7" {
        return None;
    }
    let mut header_len = first_line.len();
    let (mut width, mut height, mut depth, mut maxval, mut tuple_type) = (None, None, None, None, None);
    loop {
        let line = lines.next()?;
        header_len += line.len();
        if line.ends_with(b"\n") && line.trim_ascii() == b"ENDHDR" {
            break;
        }
        let line = line.trim_ascii();
        if line.is_empty() || line.starts_with(b"#") {
            continue;
        }
        let separator = line.iter().position(u8::is_ascii_whitespace)?;
        let name = &line[..separator];
        let value = line[separator..].trim_ascii_start();
        let replaced = match name {
            b"WIDTH" => width.replace(decimal(value)?).is_some(),
            b"HEIGHT" => height.replace(decimal(value)?).is_some(),
            b"DEPTH" => depth.replace(decimal(value)?).is_some(),
            b"MAXVAL" => maxval.replace(decimal(value)?).is_some(),
            b"TUPLTYPE" => tuple_type.replace(value).is_some(),
            _ => return None,
        };
        if replaced {
            return None;
        }
    }
    if (depth, maxval, tuple_type) != (Some(4), Some(255), Some(b"RGB_ALPHA".as_slice())) {
        return None;
    }
    let (width, height) = (width?, height?);
    let len = width.checked_mul(height)?.checked_mul(4)?;
    let data = bytes.get(header_len..)?.get(..len)?;
    let luma = data.as_chunks::<4>().0.iter().map(|&[red, green, blue, alpha]| {
        let white = 255 - alpha;
        let r = u32::from(red.saturating_add(white));
        let g = u32::from(green.saturating_add(white));
        let b = u32::from(blue.saturating_add(white));
        ((299 * r + 587 * g + 114 * b + 500) / 1000) as u8
    });
    Some((width, height, luma.collect()))
}

#[cfg(test)]
fn find(bytes: &[u8], pattern: &[u8]) -> Option<usize> {
    pattern.first()?;
    bytes.windows(pattern.len()).position(|window| window == pattern)
}

#[cfg(test)]
mod tests {
    /// A zero-width image of enormous height has no pixels to walk.
    #[test]
    fn an_image_without_pixels_compares_at_once() {
        let a = Gray { width: 0, height: usize::MAX, pixels: &[] };
        let d = compare(a, a, 0).unwrap();
        assert_eq!((d.differing, d.total), (0, 0));
    }

    use super::*;

    fn gray(w: usize, h: usize, fill: u8) -> Vec<u8> {
        vec![fill; w * h]
    }

    fn pam(w: usize, h: usize, px: &[u8]) -> Vec<u8> {
        let mut out = format!("P7\nWIDTH {w}\nHEIGHT {h}\nDEPTH 4\nMAXVAL 255\nTUPLTYPE RGB_ALPHA\nENDHDR\n").into_bytes();
        out.extend_from_slice(px);
        out
    }

    #[test]
    fn pam_flattens_to_the_grey_a_viewer_would_show() {
        // Opaque white, opaque black, opaque mid-grey.
        let px = [255, 255, 255, 255, 0, 0, 0, 255, 128, 128, 128, 255];
        let (w, h, g) = decode_pam_gray(&pam(3, 1, &px)).expect("a P7 image");
        assert_eq!((w, h), (3, 1));
        assert_eq!(g, vec![255, 0, 128]);
    }

    /// A fully transparent pixel is white on screen, not black. Getting this wrong would make the
    /// harness report a blank margin as a difference on every page that has one.
    #[test]
    fn transparent_pixels_composite_over_white() {
        let px = [0, 0, 0, 0, 0, 0, 0, 128];
        let (_, _, g) = decode_pam_gray(&pam(2, 1, &px)).expect("a P7 image");
        assert_eq!(g.first().copied(), Some(255), "fully transparent is white");
        assert_eq!(g.get(1).copied(), Some(127), "half-transparent black over white is mid grey");
    }

    #[test]
    fn hostile_pam_headers_are_rejected() {
        let px = [0u8; 8];
        assert!(decode_pam_gray(&pam(2, 1, &px)).is_some());
        let cases: Vec<Vec<u8>> = vec![
            b"".to_vec(),
            b"P7\n".to_vec(),
            b"P7\nWIDTH 2\nHEIGHT 1\nDEPTH 4\nMAXVAL 255\nTUPLTYPE RGB_ALPHA\n".to_vec(), // no ENDHDR
            pam(2, 1, &[0u8; 4]),                                                         // truncated data
            b"P6\nWIDTH 2\nHEIGHT 1\nDEPTH 4\nMAXVAL 255\nTUPLTYPE RGB_ALPHA\nENDHDR\n".to_vec(),
            b"P7\nWIDTH 2\nHEIGHT 1\nDEPTH 3\nMAXVAL 255\nTUPLTYPE RGB\nENDHDR\n".to_vec(), // no alpha
            b"P7\nWIDTH 2\nHEIGHT 1\nDEPTH 4\nMAXVAL 65535\nTUPLTYPE RGB_ALPHA\nENDHDR\n".to_vec(),
            b"P7\nWIDTH 99999999999999999999\nHEIGHT 1\nDEPTH 4\nMAXVAL 255\nTUPLTYPE RGB_ALPHA\nENDHDR\n".to_vec(),
        ];
        for case in &cases {
            assert!(decode_pam_gray(case).is_none(), "{:?}", String::from_utf8_lossy(case.get(..40).unwrap_or(case)));
        }
        // A declared area far larger than the data must fail on length, not allocate.
        let huge = b"P7\nWIDTH 4000000000\nHEIGHT 4000000000\nDEPTH 4\nMAXVAL 255\nTUPLTYPE RGB_ALPHA\nENDHDR\n".to_vec();
        assert!(decode_pam_gray(&huge).is_none());
    }

    #[test]
    fn identical_images_do_not_differ() {
        let buf = gray(16, 16, 128);
        let a = Gray::new(16, 16, &buf).expect("sized");
        let d = compare(a, a, 0).expect("same size");
        assert_eq!(d.differing, 0);
        assert_eq!(d.max_delta, 0);
        assert_eq!(d.fraction(), 0.0);
        assert_eq!(d.total, 256);
    }

    /// The whole point: a one-pixel shift of a stem is forgiven, because every moved pixel finds
    /// its match next door. This is what makes the number mean something across renderers.
    #[test]
    fn a_one_pixel_shift_is_forgiven() {
        let (w, h) = (9usize, 9usize);
        let mut left = gray(w, h, 255);
        let mut right = gray(w, h, 255);
        for y in 0..h {
            left[y * w + 4] = 0; // a vertical stem
            right[y * w + 5] = 0; // the same stem, one pixel over
        }
        let a = Gray::new(w, h, &left).expect("sized");
        let b = Gray::new(w, h, &right).expect("sized");
        let d = compare(a, b, 8).expect("same size");
        assert_eq!(d.differing, 0, "a one-pixel shift must not count as a difference");
        // ...but it is still visible as a large single-pixel delta, which is the honest signal.
        assert_eq!(d.max_delta, 255);
    }

    /// And the point of the point: content that is simply absent is *not* forgiven, however
    /// tolerant the neighbourhood test is.
    #[test]
    fn missing_content_is_not_forgiven() {
        let (w, h) = (16usize, 16usize);
        let blank = gray(w, h, 255);
        let mut drawn = blank.clone();
        // A filled 6x6 block: its interior is further than one pixel from any white pixel.
        for y in 5..11 {
            for x in 5..11 {
                drawn[y * w + x] = 0;
            }
        }
        let a = Gray::new(w, h, &blank).expect("sized");
        let b = Gray::new(w, h, &drawn).expect("sized");
        let d = compare(a, b, 8).expect("same size");
        // Scanning the blank against the drawn image forgives the block's border, whose
        // neighbourhood still reaches white, and counts only its 4x4 interior. Scanning the other
        // way counts all 36 black pixels, since a blank image offers no dark match anywhere. The
        // worse of the two is reported, so the whole block is -- which is the honest answer.
        assert_eq!(d.differing, 36, "every pixel of a missing block must be counted");
        assert!(d.fraction() > 0.0);
    }

    /// A three-pixel shift is beyond the 3x3 window and is reported.
    #[test]
    fn a_shift_wider_than_the_window_is_reported() {
        let (w, h) = (16usize, 16usize);
        let mut left = gray(w, h, 255);
        let mut right = gray(w, h, 255);
        for y in 0..h {
            for x in 4..8 {
                left[y * w + x] = 0;
            }
            for x in 11..15 {
                right[y * w + x] = 0;
            }
        }
        let a = Gray::new(w, h, &left).expect("sized");
        let b = Gray::new(w, h, &right).expect("sized");
        assert!(compare(a, b, 8).expect("same size").differing > 0);
    }

    #[test]
    fn tolerance_absorbs_small_differences_only() {
        let flat = gray(8, 8, 100);
        let near = gray(8, 8, 105);
        let far = gray(8, 8, 200);
        let a = Gray::new(8, 8, &flat).expect("sized");
        assert_eq!(compare(a, Gray::new(8, 8, &near).expect("sized"), 8).expect("ok").differing, 0);
        assert_eq!(compare(a, Gray::new(8, 8, &far).expect("sized"), 8).expect("ok").differing, 64);
        // Tolerance is inclusive at the boundary.
        assert_eq!(compare(a, Gray::new(8, 8, &near).expect("sized"), 5).expect("ok").differing, 0);
        assert_eq!(compare(a, Gray::new(8, 8, &near).expect("sized"), 4).expect("ok").differing, 64);
    }

    /// Comparison is symmetric: neither argument order flatters one renderer.
    #[test]
    fn comparison_is_symmetric() {
        let (w, h) = (12usize, 12usize);
        let mut thin = gray(w, h, 255);
        let mut thick = gray(w, h, 255);
        for y in 0..h {
            thin[y * w + 6] = 0;
            for x in 4..9 {
                thick[y * w + x] = 0;
            }
        }
        let a = Gray::new(w, h, &thin).expect("sized");
        let b = Gray::new(w, h, &thick).expect("sized");
        let forward = compare(a, b, 8).expect("ok");
        let backward = compare(b, a, 8).expect("ok");
        assert_eq!(forward, backward, "argument order must not change the verdict");
        assert!(forward.differing > 0, "a 1px stem against a 5px bar is a real difference");
    }

    #[test]
    fn different_sizes_are_an_error_not_a_score() {
        let small = gray(4, 4, 0);
        let large = gray(8, 8, 0);
        let err = compare(Gray::new(4, 4, &small).expect("sized"), Gray::new(8, 8, &large).expect("sized"), 0).expect_err("mismatch");
        assert_eq!(err, SizeMismatch { a: (4, 4), b: (8, 8) });
        assert!(err.to_string().contains("4x4"), "{err}");
    }

    #[test]
    fn a_buffer_that_is_not_the_stated_size_is_rejected() {
        let buf = gray(4, 4, 0);
        assert!(Gray::new(4, 4, &buf).is_some());
        assert!(Gray::new(5, 4, &buf).is_none());
        assert!(Gray::new(4, 5, &buf).is_none());
        assert!(Gray::new(usize::MAX, usize::MAX, &buf).is_none(), "the area must not overflow into a match");
        // A zero-sized image is representable and compares as no difference.
        let empty: [u8; 0] = [];
        let z = Gray::new(0, 0, &empty).expect("zero is a valid size");
        assert_eq!(compare(z, z, 0).expect("ok").fraction(), 0.0);
    }

    #[test]
    fn pgm_decodes_the_shape_pdftoppm_writes() {
        let mut bytes = b"P5\n4 2\n255\n".to_vec();
        bytes.extend_from_slice(&[0, 1, 2, 3, 4, 5, 6, 7]);
        let (w, h, px) = decode_pgm(&bytes).expect("a P5 image");
        assert_eq!((w, h), (4, 2));
        assert_eq!(px, vec![0, 1, 2, 3, 4, 5, 6, 7]);
    }

    #[test]
    fn pgm_handles_comments_and_odd_whitespace() {
        let mut bytes = b"P5\n# written by pdftoppm\n  4\t2\n255 ".to_vec();
        bytes.extend_from_slice(&[9; 8]);
        let (w, h, px) = decode_pgm(&bytes).expect("a commented P5 image");
        assert_eq!((w, h, px.len()), (4, 2, 8));
    }

    /// An empty needle is not found, rather than panicking in `windows(0)`.
    #[test]
    fn find_with_an_empty_needle_is_none() {
        assert_eq!(find(b"abc", b""), None);
        assert_eq!(find(b"", b""), None);
        assert_eq!(find(b"abcabc", b"ca"), Some(2));
    }

    /// Malformed or hostile headers return `None` rather than panicking or inventing a size.
    #[test]
    fn hostile_pgm_headers_are_rejected() {
        let cases: &[&[u8]] = &[
            b"",
            b"P5",
            b"P6\n4 2\n255\n",     // colour, not grayscale
            b"P5\n4 2\n65535\n",   // 16-bit: would be read as twice the pixels
            b"P5\n4 2\n255\n\x00", // truncated data
            b"P5\n-4 2\n255\n",    // negative
            b"P5\n99999999999999999999 2\n255\n",
            b"P5\n4\n", // header cut short
            b"P5\n#unterminated comment",
        ];
        for case in cases {
            assert!(decode_pgm(case).is_none(), "{:?}", String::from_utf8_lossy(case));
        }
        // A huge declared area must not allocate: it fails on the data length check.
        let huge = b"P5\n4000000000 4000000000\n255\n".to_vec();
        assert!(decode_pgm(&huge).is_none());
    }
}
