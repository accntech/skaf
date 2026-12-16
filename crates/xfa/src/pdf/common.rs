use super::{Dict, Document, Family, Object, PdfString, Rect, Rounded, Stream};

/// Width and height of a JPEG from its first frame header (SOF0–SOF15, not the DNL/JPG/DAC/DHT
/// markers). `None` for anything else.
pub fn jpeg_size(data: &[u8]) -> Option<(u32, u32)> {
    jpeg_info(data).map(|(w, h, ..)| (w, h))
}

/// The SHA-256 of a picture's bytes, to find its XObject again.
pub(super) fn content_hash(data: &[u8]) -> [u8; 32] {
    use sha2::Digest;
    sha2::Sha256::digest(data).into()
}

pub(super) fn hex32(h: &[u8; 32]) -> Vec<u8> {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    let mut encoded = Vec::with_capacity(64);
    for &byte in h {
        encoded.extend([DIGITS[usize::from(byte >> 4)], DIGITS[usize::from(byte & 15)]]);
    }
    encoded
}

pub(super) fn parse_hex32(s: &[u8]) -> Option<[u8; 32]> {
    let pairs = s.first_chunk::<64>().filter(|_| s.len() == 64)?.as_chunks::<2>().0;
    let mut digest = [0; 32];
    for (dest, [high, low]) in digest.iter_mut().zip(pairs) {
        let digit = |c: u8| char::from(c).to_digit(16).map(|i| i as u8);
        *dest = (digit(*high)? << 4) | digit(*low)?;
    }
    Some(digest)
}

/// Width, height, components and whether an Adobe APP14 segment is present (such CMYK JPEGs
/// store inverted values).
pub(super) fn jpeg_info(data: &[u8]) -> Option<(u32, u32, u8, bool)> {
    let mut rest = data.strip_prefix(&[0xff, 0xd8])?;
    let mut adobe = false;
    for _ in 0..10_000 {
        let (&byte, tail) = rest.split_first()?;
        rest = tail;
        if byte != 0xff || rest.first() == Some(&0xff) {
            continue;
        }
        let (&marker, tail) = rest.split_first()?;
        rest = tail;
        if matches!(marker, 0x01 | 0xd0..=0xd9) {
            continue;
        }
        let (length, body) = rest.split_first_chunk::<2>()?;
        let segment_len = usize::from(u16::from_be_bytes(*length)).checked_sub(2)?;
        if matches!(marker,0xc0..=0xc3|0xc5..=0xc7|0xc9..=0xcb|0xcd..=0xcf) {
            let &[_, h1, h2, w1, w2, components] = body.get(..segment_len.min(body.len()))?.first_chunk::<6>()?;
            let (w, h) = (u16::from_be_bytes([w1, w2]), u16::from_be_bytes([h1, h2]));
            return (w > 0 && h > 0).then_some((w.into(), h.into(), components, adobe));
        }
        let (segment, tail) = body.split_at_checked(segment_len)?;
        if marker == 0xee && segment.starts_with(b"Adobe") {
            adobe = true;
        }
        rest = tail;
    }
    None
}

/// Format a number for content streams.
pub(super) fn n(v: f64) -> String {
    if !v.is_finite() || v.abs() < 0.0005 {
        return "0".into();
    }
    let mut rendered = format!("{v:.3}");
    let trimmed = rendered.trim_end_matches('0').trim_end_matches('.').len();
    rendered.truncate(trimmed);
    if rendered == "-0" {
        rendered.remove(0);
    }
    rendered
}

pub(super) fn rgb(c: [f64; 3]) -> String {
    format!("{} {} {}", n(c[0]), n(c[1]), n(c[2]))
}

pub(super) fn rgb_array(c: [f64; 3]) -> Object {
    Object::Array(c.iter().map(|v| Object::Real(v.clamp(0.0, 1.0))).collect())
}

fn named_entries(pairs: &[(&[u8], &str)]) -> Dict {
    let mut dict = Dict::new();
    for &(key, value) in pairs {
        dict.set(key.to_vec(), Object::name(value));
    }
    dict
}
pub(super) fn standard_font(base: &str) -> Object {
    Object::Dict(named_entries(&[(b"Type", "Font"), (b"Subtype", "Type1"), (b"BaseFont", base), (b"Encoding", "WinAnsiEncoding")]))
}

/// Every face the content streams or `/DA` strings may name.
pub(super) fn all_faces() -> Vec<(&'static str, &'static str)> {
    [Family::Helvetica, Family::Courier, Family::Times]
        .into_iter()
        .flat_map(|family| {
            (0..4).map(move |style| {
                let (bold, italic) = (matches!(style, 1 | 3), style >= 2);
                (family.resource_name(bold, italic), family.base_font(bold, italic))
            })
        })
        .collect()
}

/// The content that draws rounded box `r` on a page `page_h` tall: its fill along its curves,
/// then its edge inside it. A side a page break cut has no edge.
pub(crate) fn rounded(r: &Rounded, page_h: f64) -> String {
    use std::fmt::Write;
    let mut stream = String::new();
    if let Some(ink) = r.fill {
        let path = outline(r.rect, r.radii, r.inverted, (false, false), page_h);
        let _ = writeln!(stream, "{} rg {path}f", rgb(ink));
    }
    let Some((width, ink, dashed)) = r.edge else { return stream };
    let half = width * 0.5;
    let stroke_box = Rect::new(r.rect.x + half, r.rect.y + half, (r.rect.w - width).max(0.), (r.rect.h - width).max(0.));
    let max_radius = stroke_box.w.min(stroke_box.h) * 0.5;
    let mut corners = r.radii;
    for (radius, inward) in corners.iter_mut().zip(r.inverted) {
        *radius = if *radius > 0. { (*radius + if inward { half } else { -half }).clamp(0., max_radius) } else { 0. };
    }
    let path = outline(stroke_box, corners, r.inverted, (r.open_top, r.open_bottom), page_h);
    let dash = if dashed { "[2 2] 0 d " } else { "" };
    let _ = writeln!(stream, "q {} RG {} w {dash}{path}S Q", rgb(ink), n(width));
    stream
}

/// The path around `rect` (top-left based, on a page `page_h` tall) with the corners `radii`
/// (top-left, top-right, bottom-right, bottom-left), each curving around the box or, when
/// `inverted`, into it. `open` leaves out the top or bottom side (and doesn't close the path):
/// those are where a page break cut the box. Ends with a space, for the paint operator.
fn outline(rect: Rect, radii: [f64; 4], inverted: [bool; 4], open: (bool, bool), page_h: f64) -> String {
    use std::fmt::Write;
    let (left, right, top, bottom) = (rect.x, rect.right(), rect.y, rect.bottom());
    let corners = [(left, top), (right, top), (right, bottom), (left, bottom)];
    let directions = [((0.0, 1.0), (1.0, 0.0)), ((-1.0, 0.0), (0.0, 1.0)), ((0.0, -1.0), (-1.0, 0.0)), ((1.0, 0.0), (0.0, -1.0))];
    let mut path = String::new();
    let point = |path: &mut String, (x, y): (f64, f64)| {
        let _ = write!(path, "{} {} ", n(x), n(page_h - y));
    };
    let command = |path: &mut String, at, op: &str| {
        point(path, at);
        path.push_str(op);
    };
    let corner = |path: &mut String, i: usize, op| {
        let (x, y) = corners[i];
        let ((ax, ay), (bx, by)) = directions[i];
        let r = radii[i];
        let start = (x + r * ax, y + r * ay);
        let end = (x + r * bx, y + r * by);
        command(path, start, op);
        if r > 0.0 {
            let (a, b) = if inverted[i] { ((bx, by), (ax, ay)) } else { ((-ax, -ay), (-bx, -by)) };
            let amount = 0.5523 * r;
            point(path, (start.0 + a.0 * amount, start.1 + a.1 * amount));
            point(path, (end.0 + b.0 * amount, end.1 + b.1 * amount));
            command(path, end, "c ");
        }
    };
    match open {
        (false, false) => {
            for i in 0..4 {
                corner(&mut path, i, if i == 0 { "m " } else { "l " });
            }
            path.push_str("h ");
        }
        (true, true) => {
            for x in [left, right] {
                command(&mut path, (x, top), "m ");
                command(&mut path, (x, bottom), "l ");
            }
        }
        (true, false) => {
            command(&mut path, (right, top), "m ");
            corner(&mut path, 2, "l ");
            corner(&mut path, 3, "l ");
            command(&mut path, (left, top), "l ");
        }
        (false, true) => {
            command(&mut path, (left, bottom), "m ");
            corner(&mut path, 0, "l ");
            corner(&mut path, 1, "l ");
            command(&mut path, (right, bottom), "l ");
        }
    }
    path
}

/// A PDF appearance-state name for a check button's on value.
pub(super) fn state_name(on: &str) -> String {
    let trimmed = on.trim();
    if matches!(trimmed, "" | "Off") {
        return "Yes".into();
    }
    trimmed.replace(|ch: char| ch.is_control() || ch.is_whitespace() || "()<>[]{}/%#".contains(ch), "_")
}

pub(super) fn empty_form(doc: &mut Document, w: f64, h: f64) -> Object {
    let mut form = named_entries(&[(b"Type", "XObject"), (b"Subtype", "Form")]);
    form.set(b"BBox".to_vec(), Object::Array([0., 0., w, h].into_iter().map(Object::Real).collect()));
    Object::Ref(doc.add(Object::Stream(Stream::from_raw(form, Vec::new()))))
}

/// `s` as a JavaScript string literal, quotes included: a quote, a backslash or a line break in
/// it stays text instead of ending the string and running as code.
pub(super) fn js_string(s: &str) -> String {
    use std::fmt::Write;
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    let mut begin = 0;
    for (pos, ch) in s.char_indices() {
        if ch == '"' || ch == '\\' || ch.is_control() || matches!(ch, '\u{2028}' | '\u{2029}') {
            out.push_str(&s[begin..pos]);
            begin = pos + ch.len_utf8();
            if matches!(ch, '"' | '\\') {
                out.push('\\');
                out.push(ch);
            } else {
                let _ = write!(out, r"\u{:04x}", u32::from(ch));
            }
        }
    }
    out.push_str(&s[begin..]);
    out.push('"');
    out
}

pub(super) fn js_action(js: &str) -> Object {
    let mut action = named_entries(&[(b"S", "JavaScript")]);
    action.set(b"JS".to_vec(), Object::String(PdfString::literal(js.as_bytes())));
    Object::Dict(action)
}

#[cfg(test)]
mod js_string_tests {
    use super::js_string;

    /// A date pattern that tries to close the string and run code stays one string literal.
    #[test]
    fn a_pattern_cannot_leave_its_string() {
        assert_eq!(js_string("yyyy-mm-dd"), "\"yyyy-mm-dd\"");
        assert_eq!(js_string("x\");app.alert(1);//"), "\"x\\\");app.alert(1);//\"");
        assert_eq!(js_string("a\\\nb\u{2028}"), "\"a\\\\\\u000ab\\u2028\"");
    }
}
