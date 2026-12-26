//! Compare text import with independent encoding and classification expectations.
use encoding_rs::{Encoding, UTF_8, UTF_16BE, UTF_16LE, WINDOWS_1252};

fn guess(bytes: &[u8]) -> &'static Encoding {
    use chardetng::{EncodingDetector, Iso2022JpDetection, Utf8Detection};
    let mut detector = EncodingDetector::new(Iso2022JpDetection::Deny);
    let (preview, rest) = bytes.split_at(bytes.len().min(1_048_576));
    detector.feed(preview, rest.is_empty());
    detector.guess(None, Utf8Detection::Deny)
}

// Infer the high byte lane from the proportion of zeros in complete words.
fn wide(bytes: &[u8]) -> Option<&'static Encoding> {
    let (pairs, incomplete) = bytes.as_chunks::<2>();
    if !incomplete.is_empty() || pairs.len() < 2 {
        return None;
    }
    let probe = &pairs[..pairs.len().min(256)];
    let percent = |lane: usize| probe.iter().filter(|word| word[lane] == 0).count() * 100 / probe.len();
    match (percent(0), percent(1)) {
        (40.., 0..=9) => Some(UTF_16BE),
        (0..=9, 40..) => Some(UTF_16LE),
        _ => None,
    }
}

fn acceptable(code: u16) -> bool {
    matches!(code, 9 | 10 | 12 | 13 | 26 | 27 | 32..=126 | 128..)
}

fn classification(bytes: &[u8]) -> bool {
    if Encoding::for_bom(bytes).is_some() {
        return true;
    }
    if bytes.starts_with(b"%PDF-") {
        return false;
    }
    let preview = &bytes[..bytes.len().min(65_536)];
    let (unusual, units) = if let Some(order) = wide(preview) {
        let read = if order == UTF_16LE { u16::from_le_bytes } else { u16::from_be_bytes };
        let words = preview.as_chunks::<2>().0;
        (words.iter().filter(|word| !acceptable(read(**word))).count(), words.len())
    } else {
        if preview.contains(&0) {
            return false;
        }
        (preview.iter().filter(|&&byte| !acceptable(byte.into())).count(), preview.len())
    };
    unusual <= units / 100
}

fn compare(bytes: &[u8]) {
    let encoding = guess(bytes);
    let fallback = encoding.decode_without_bom_handling(bytes).0;
    assert_eq!(super::legacy(bytes), fallback);
    assert_eq!(super::is_text(bytes), classification(bytes));
    let (codec, skip) =
        Encoding::for_bom(bytes).unwrap_or_else(|| (wide(bytes).unwrap_or_else(|| if str::from_utf8(bytes).is_ok() { UTF_8 } else { encoding }), 0));
    let mut payload = &bytes[skip..];
    if codec == UTF_16BE || codec == UTF_16LE {
        payload = &payload[..payload.len() & !1];
    }
    assert_eq!(super::decode(bytes), codec.decode_without_bom_handling(payload).0);
}

#[test]
fn western_byte_values_and_multilingual_samples() {
    compare(&[]);
    for byte in 0..=u8::MAX {
        let raw = [byte];
        assert_eq!(Some(super::cp1252(byte)), WINDOWS_1252.decode_without_bom_handling(&raw).0.chars().next());
        compare(&raw);
        if (0x80..=0x9f).contains(&byte) {
            for phrase in [b"r\xe9sum\xe9 ".as_slice(), b"prix du caf\xe9: ", b""] {
                compare(&[phrase, &raw, b" francs"].concat());
            }
        }
    }
    for (codec, phrase) in [
        (encoding_rs::SHIFT_JIS, "数年前に図書館へ寄ったとき、この町の古い新聞を読みました。"),
        (encoding_rs::GBK, "春天的早上，我们去了公园散步，然后坐下来喝茶。"),
        (encoding_rs::BIG5, "春天到了，我們在週末的早上去河邊散步。"),
        (encoding_rs::EUC_KR, "봄이 오면 우리는 작은 정원에 꽃을 심습니다."),
        (encoding_rs::WINDOWS_1251, "В субботу мы поехали за город и вернулись поздно вечером."),
    ] {
        compare(&codec.encode(phrase).0);
    }
    for bytes in [
        b"# sample\r\nitem".as_slice(),
        b"%PDF-1.6",
        b"\x89PNG\r\n\x1a\n\0",
        &[0xff, 0xfe, 65, 0, 99],
        &[0xef, 0xbb, 0xbf, 0xc0, 0x80],
        &[0xfe, 0xff, 0, 65, 99],
        "naïve π".as_bytes(),
    ] {
        compare(bytes);
    }
    let text = "Plain paragraphs — with emoji 📚";
    for (bom, write) in [([0xff, 0xfe], u16::to_le_bytes as fn(u16) -> [u8; 2]), ([0xfe, 0xff], u16::to_be_bytes)] {
        let data: Vec<_> = text.encode_utf16().flat_map(write).collect();
        compare(&data);
        compare(&[&bom[..], &data].concat());
    }
}

#[test]
fn sniffing_stops_at_the_limit_but_decodes_the_entire_file() {
    let mut suffix = vec![b'x'; 1_048_576];
    suffix.extend_from_slice(b"\xe8 fin");
    compare(&suffix);
    let mut multilingual = "Maß und Größe ".repeat(140_000).into_bytes();
    multilingual.push(0xdf);
    compare(&multilingual);
    compare(&vec![0x87; 2_097_152]);
}

#[test]
fn mixed_binary_western_and_zero_padded_inputs() {
    let mut state = 0xd52a_84c1u32;
    let mut next = || {
        state ^= state << 13;
        state ^= state >> 17;
        state ^= state << 5;
        state
    };
    for case in 0..3000 {
        let n = (next() % 701) as usize;
        let sample: Vec<_> = (0..n)
            .map(|_| {
                let bits = next();
                match case % 4 {
                    0 => bits as u8,
                    1 => 128 + (bits % 32) as u8,
                    2 if bits % 3 == 0 => 0,
                    2 => (bits % 128) as u8,
                    _ if bits % 5 == 0 => (bits >> 24) as u8 | 128,
                    _ => b'A' + (bits % 26) as u8,
                }
            })
            .collect();
        compare(&sample);
    }
}
