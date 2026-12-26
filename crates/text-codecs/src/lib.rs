//! Identify plain text without interpreting an entire binary file as a string.
use chardetng::{EncodingDetector, Iso2022JpDetection, Utf8Detection};

type Order = fn([u8; 2]) -> u16;

fn infer_order(data: &[u8]) -> Option<Order> {
    let (pairs, tail) = data.as_chunks::<2>();
    if !tail.is_empty() || pairs.len() < 2 {
        return None;
    }
    let sample = &pairs[..pairs.len().min(256)];
    let mut zeros = [0; 2];
    for &[a, b] in sample {
        zeros[0] += usize::from(a == 0);
        zeros[1] += usize::from(b == 0);
    }
    // The high byte is zero at least 40% of the time and the low byte under 10%.
    let high = usize::from(zeros[1] > zeros[0]);
    if zeros[high] * 5 < sample.len() * 2 || zeros[1 - high] * 10 >= sample.len() {
        return None;
    }
    Some(if high == 1 { u16::from_le_bytes } else { u16::from_be_bytes })
}

fn words(bytes: &[u8], order: Order) -> impl Iterator<Item = u16> + '_ {
    bytes.as_chunks::<2>().0.iter().copied().map(order)
}

fn readable(iter: impl Iterator<Item = u16>, size: usize, reject_null: bool) -> bool {
    let mut allowance = size / 100;
    for code in iter {
        match code {
            0 if reject_null => return false,
            9 | 10 | 12 | 13 | 26 | 27 => continue,
            0..=31 | 127 if allowance == 0 => return false,
            0..=31 | 127 => allowance -= 1,
            _ => {}
        }
    }
    true
}

pub fn is_text(data: &[u8]) -> bool {
    if encoding_rs::Encoding::for_bom(data).is_some() {
        return true;
    }
    if data.starts_with(b"%PDF-") {
        return false;
    }
    let head = &data[..data.len().min(65_536)];
    match infer_order(head) {
        Some(order) => readable(words(head, order), head.len() / 2, false),
        None => readable(head.iter().copied().map(u16::from), head.len(), true),
    }
}

/// Detect the legacy code page from at most one MiB and decode the entire payload.
pub fn legacy(data: &[u8]) -> String {
    let mut probe = EncodingDetector::new(Iso2022JpDetection::Deny);
    let n = data.len().min(1024 * 1024);
    probe.feed(&data[..n], n == data.len());
    let encoding = probe.guess(None, Utf8Detection::Deny);
    encoding.decode_without_bom_handling(data).0.into_owned()
}

/// Borrow clean UTF-8 during import. Wide text streams directly into its final
/// buffer, including replacement characters for unpaired UTF-16 surrogates.
pub fn text(data: &[u8]) -> std::borrow::Cow<'_, str> {
    let (payload, order): (&[u8], Option<Order>) = match data {
        [0xef, 0xbb, 0xbf, bytes @ ..] => return String::from_utf8_lossy(bytes),
        [0xff, 0xfe, bytes @ ..] => (bytes, Some(u16::from_le_bytes)),
        [0xfe, 0xff, bytes @ ..] => (bytes, Some(u16::from_be_bytes)),
        _ => (data, infer_order(data)),
    };
    if let Some(read) = order {
        let mut output = String::with_capacity(payload.len() / 2);
        output.extend(char::decode_utf16(words(payload, read)).map(|v| v.unwrap_or(char::REPLACEMENT_CHARACTER)));
        return output.into();
    }
    match str::from_utf8(data) {
        Ok(clean) => clean.into(),
        Err(_) => legacy(data).into(),
    }
}

pub fn decode(data: &[u8]) -> String {
    text(data).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn valid_utf8_needs_no_copy() {
        let body = "A message in Ελληνικά".as_bytes();
        assert!(matches!(text(body), std::borrow::Cow::Borrowed(_)));
        let marked = b"\xef\xbb\xbfhello";
        assert_eq!(text(marked).as_ptr(), marked[3..].as_ptr());
    }
    #[test]
    fn malformed_wide_text_keeps_complete_units() {
        assert_eq!(decode(&[255, 254, 0, 216, 97, 0, 0]), "�a");
        assert_eq!(decode(&[254, 255, 0, 65, 220, 0, 0]), "A�");
    }
    #[test]
    fn control_threshold_depends_on_sample_length() {
        let mut input = [b'X'; 100];
        input[1] = 1;
        assert!(is_text(&input));
        assert!(!is_text(&input[..99]));
        input[1] = 0;
        assert!(!is_text(&input));
    }
}
