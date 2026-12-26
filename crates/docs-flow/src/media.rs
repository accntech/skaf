use super::Img;
use std::sync::Arc;

pub fn mime_of(extension: &str) -> &'static str {
    match extension {
        "png" => "image/png",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "jpeg" | "jpg" => "image/jpeg",
        "svg" => "image/svg+xml",
        "emf" => "image/x-emf",
        "wmf" => "image/x-wmf",
        "bmp" => "image/bmp",
        "ico" => "image/x-icon",
        _ => "application/octet-stream",
    }
}

pub fn sniff_image(data: &[u8]) -> Option<&'static str> {
    match data {
        [0x89, b'P', b'N', b'G', 13, 10, 26, 10, ..] => Some("png"),
        [255, 216, 255, ..] => Some("jpeg"),
        [b'G', b'I', b'F', b'8', b'7' | b'9', b'a', ..] => Some("gif"),
        [b'B', b'M', ..] => Some("bmp"),
        [b'R', b'I', b'F', b'F', _, _, _, _, b'W', b'E', b'B', b'P', ..] => Some("webp"),
        _ => None,
    }
}

pub fn image_px(data: &[u8]) -> Option<(u32, u32)> {
    // Guess directly from the input slice. No reader or seek is needed for
    // the common rejection path, and no pixel buffer is decoded.
    let kind = image::guess_format(data).ok()?;
    let header = image::ImageReader::with_format(std::io::Cursor::new(data), kind);
    header.into_dimensions().ok()
}

pub fn make_img(data: impl Into<Arc<Vec<u8>>>, w: Option<f32>, h: Option<f32>, alt: &str) -> Option<Img> {
    let bytes = data.into();
    let extension = sniff_image(&bytes)?;
    let natural = image_px(&bytes).map(|(x, y)| (x as f32 * 0.75, y as f32 * 0.75));
    Some(sized_img(bytes, extension, natural, w, h, alt))
}

pub fn sized_img(data: Arc<Vec<u8>>, ext: &str, natural: Option<(f32, f32)>, w: Option<f32>, h: Option<f32>, alt: &str) -> Img {
    let (width, height) = natural.filter(|(x, y)| x.is_finite() && y.is_finite()).unwrap_or((72.0, 72.0));
    let (width, height) = (width.max(1.0), height.max(1.0));
    let explicit = |n: &f32| n.is_finite() && *n > 0.0;
    let (requested_w, requested_h) = match (w.filter(explicit), h.filter(explicit)) {
        (Some(x), Some(y)) => (x, y),
        (Some(x), None) => (x, x * height / width),
        (None, Some(y)) => (y * width / height, y),
        (None, None) => (width, height),
    };
    // Wrap pictures at a 6.5-inch column and cap their height at 22 inches.
    let shrink = (468.0 / requested_w).min(1.0);
    Img {
        data,
        ext: ext.into(),
        w: requested_w.clamp(1.0, 468.0),
        h: (requested_h * shrink).clamp(1.0, 1584.0),
        alt: alt.into(),
        crop: [0.0; 4],
        float: None,
        object: None,
        link: None,
    }
}

const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

pub fn base64_encode(bytes: &[u8]) -> String {
    let mut result = String::with_capacity(bytes.len().div_ceil(3).saturating_mul(4));
    for group in bytes.chunks(3) {
        let value = u32::from_be_bytes([0, group[0], group.get(1).copied().unwrap_or(0), group.get(2).copied().unwrap_or(0)]);
        for i in 0..4 {
            let symbol = if i > group.len() { b'=' } else { ALPHABET[((value >> (18 - 6 * i)) & 63) as usize] };
            result.push(char::from(symbol));
        }
    }
    result
}

/// Accept unpadded input, either alphabet, and ASCII whitespace between symbols.
pub fn base64_decode(encoded: &str) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    let mut bits = 0u8;
    let mut buffer = 0u16;
    for c in encoded.bytes() {
        let digit = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => 26 + c - b'a',
            b'0'..=b'9' => 52 + c - b'0',
            b'+' | b'-' => 62,
            b'/' | b'_' => 63,
            b'=' => break,
            _ if c.is_ascii_whitespace() => continue,
            _ => return None,
        };
        buffer = (buffer << 6) | u16::from(digit);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((buffer >> bits) as u8);
        }
    }
    Some(out)
}

pub fn percent_decode(text: &str) -> Vec<u8> {
    fn nibble(byte: u8) -> Option<u8> {
        match byte {
            b'0'..=b'9' => Some(byte - b'0'),
            b'a'..=b'f' => Some(byte - b'a' + 10),
            b'A'..=b'F' => Some(byte - b'A' + 10),
            _ => None,
        }
    }
    let mut data = text.as_bytes();
    let mut decoded = Vec::with_capacity(data.len());
    while let Some((&first, tail)) = data.split_first() {
        if first == b'%'
            && let [a, b, rest @ ..] = tail
            && let (Some(high), Some(low)) = (nibble(*a), nibble(*b))
        {
            decoded.push((high << 4) | low);
            data = rest;
        } else {
            decoded.push(first);
            data = tail;
        }
    }
    decoded
}

pub fn data_uri(uri: &str) -> Option<Vec<u8>> {
    let (header, body) = uri.trim().strip_prefix("data:")?.split_once(',')?;
    if header.ends_with(";base64") { base64_decode(body) } else { Some(percent_decode(body)) }
}
