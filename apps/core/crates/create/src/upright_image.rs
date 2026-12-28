//! Read camera metadata and normalize oriented JPEGs for PDF image streams.

use std::borrow::Cow;
use std::ops::Range;

use craft_image_codecs::{DecodeOptions, EncodeOptions, Format, Limits, jpeg_probe::jfif_dpi};

#[cfg(test)]
thread_local! {
    static DECODES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

struct Segment<'a> {
    mark: u8,
    range: Range<usize>,
    data: &'a [u8],
}

fn segments(bytes: &[u8]) -> impl Iterator<Item = Segment<'_>> {
    let mut position = 2;
    std::iter::from_fn(move || {
        loop {
            let remaining = bytes.get(position..)?;
            let start = position + remaining.iter().position(|&byte| byte == 0xff)?;
            let mark = *bytes.get(start + 1)?;
            position = start + 2;
            match mark {
                0xd9 | 0xda => {
                    position = bytes.len();
                    return None;
                }
                0xff => {
                    position -= 1;
                    continue;
                }
                0x00 | 0x01 | 0xd0..=0xd8 => continue,
                _ => {}
            }
            let length = u16::from_be_bytes(bytes.get(position..position + 2)?.try_into().ok()?);
            let data_start = position + 2;
            position += usize::from(length).max(2);
            let available = position.min(bytes.len());
            return Some(Segment { mark, range: start..available, data: bytes.get(data_start..available).unwrap_or_default() });
        }
    })
}

fn orientation(exif: &[u8]) -> Option<u16> {
    let order = match exif.get(..2)? {
        b"II" => craft_tiff::ByteOrder::Little,
        b"MM" => craft_tiff::ByteOrder::Big,
        _ => return None,
    };
    let offset = usize::try_from(order.read_u32(exif, 4)?).ok()?;
    let directory = exif.get(offset..)?;
    let entries = usize::from(order.read_u16(directory, 0)?);
    for slot in directory.get(2..)?.as_chunks::<12>().0.iter().take(entries) {
        if order.read_u16(slot, 0)? == craft_tiff::tags::ORIENTATION && order.read_u16(slot, 2)? == 3 && order.read_u32(slot, 4)? == 1 {
            return order.read_u16(slot, 8);
        }
    }
    None
}

pub fn jpeg_exif_orientation(bytes: &[u8]) -> u16 {
    if !bytes.starts_with(b"\xff\xd8") {
        return 1;
    }
    segments(bytes)
        .filter(|segment| segment.mark == 0xe1)
        .find_map(|segment| segment.data.strip_prefix(b"Exif\0\0"))
        .and_then(orientation)
        .unwrap_or(1)
}

fn jfif_density_dpi(bytes: &[u8]) -> Option<(f32, f32)> {
    segments(bytes).filter(|segment| segment.mark == 0xe0).find_map(|segment| jfif_dpi(segment.data)).map(|(x, y)| (x as f32, y as f32))
}

fn xmp_ranges(bytes: &[u8]) -> impl Iterator<Item = Range<usize>> {
    const EXTENDED_XMP: &[u8] = b"http://ns.adobe.com/xmp/extension/\0";
    segments(bytes).filter_map(|segment| (segment.mark == 0xe1 && segment.data.starts_with(EXTENDED_XMP)).then_some(segment.range))
}

#[cfg(test)]
fn extended_xmp_chunks(bytes: &[u8]) -> usize {
    xmp_ranges(bytes).count()
}

const MAX_EXTENDED_XMP_CHUNKS: usize = 1024;

pub(crate) fn decodable_metadata(bytes: &[u8]) -> bool {
    // A fixed work limit before the external decoder reassembles multi-segment XMP.
    xmp_ranges(bytes).nth(MAX_EXTENDED_XMP_CHUNKS).is_none()
}

pub(crate) fn without_extended_xmp(bytes: &[u8]) -> Vec<u8> {
    let kept = bytes.len() - xmp_ranges(bytes).map(|range| range.len()).sum::<usize>();
    let mut clean = Vec::with_capacity(kept);
    let mut copied = 0;
    for range in xmp_ranges(bytes) {
        clean.extend_from_slice(&bytes[copied..range.start]);
        copied = range.end;
    }
    clean.extend_from_slice(&bytes[copied..]);
    clean
}

pub(crate) fn upright(bytes: &[u8]) -> Cow<'_, [u8]> {
    orient(bytes).map_or(Cow::Borrowed(bytes), Cow::Owned)
}

fn orient(bytes: &[u8]) -> Option<Vec<u8>> {
    let orientation = jpeg_exif_orientation(bytes);
    if !matches!(orientation, 2..=8) || !decodable_metadata(bytes) {
        return None;
    }
    #[cfg(test)]
    DECODES.with(|count| count.set(count.get() + 1));
    let limits = Limits { max_pixels: 64 << 20, ..Limits::default() };
    let mut normalized = craft_image_codecs::decode_as_with(Format::Jpeg, bytes, &DecodeOptions { keep_orientation: false, limits }).ok()?;
    if let Some((x, y)) = jfif_density_dpi(bytes) {
        normalized.meta.dpi = Some(if orientation >= 5 { (y, x) } else { (x, y) });
    }
    craft_image_codecs::encode(&normalized, Format::Jpeg, &EncodeOptions { jpeg_quality: 92, embed_metadata: true, ..EncodeOptions::default() }).ok()
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::tests::phone_jpeg;

    #[test]
    fn orientation_is_applied_and_plain_images_are_left_alone() {
        let photo = phone_jpeg(6, 144);
        let turned = upright(&photo);
        assert!(matches!(turned, Cow::Owned(_)));
        let decoded = craft_image_codecs::decode(&turned).unwrap();
        assert_eq!((decoded.width(), decoded.height()), (20, 60));
        assert_eq!(jfif_density_dpi(&turned), Some((72.0, 144.0)));
        let stored = phone_jpeg(1, 72);
        assert!(matches!(upright(&stored), Cow::Borrowed(_)));
        assert!(matches!(upright(b"\x89PNG\r\n\x1a\n"), Cow::Borrowed(_)));
        assert!(matches!(upright(b"\xff\xd8 not a jpeg"), Cow::Borrowed(_)));
    }

    fn extended_xmp_chunk() -> Vec<u8> {
        let mut seg = b"http://ns.adobe.com/xmp/extension/\0".to_vec();
        seg.extend_from_slice(&[b'0'; 32]); // the packet's GUID
        seg.extend_from_slice(&1000u32.to_be_bytes()); // its full length
        seg.extend_from_slice(&0u32.to_be_bytes()); // this chunk's offset
        let mut chunk = vec![0xFF, 0xE1];
        chunk.extend_from_slice(&u16::try_from(seg.len() + 2).unwrap().to_be_bytes());
        chunk.extend_from_slice(&seg);
        chunk
    }

    /// `jpeg` with `n` empty chunks of one never-complete Extended XMP packet after its SOI.
    pub(crate) fn with_extended_xmp_chunks(jpeg: &[u8], n: usize) -> Vec<u8> {
        let chunk = extended_xmp_chunk();
        [&jpeg[..2], b"\0".as_slice(), &chunk.repeat(n), &jpeg[2..]].concat()
    }

    #[test]
    fn a_jpeg_with_thousands_of_extended_xmp_chunks_is_not_decoded() {
        // Empty chunks of one never-complete extended packet: the decoder re-sorts and rescans every
        // chunk so far after each marker, quadratic in their number.
        let photo = phone_jpeg(6, 144);
        let with = |n: usize| with_extended_xmp_chunks(&photo, n);
        DECODES.with(|c| c.set(0));
        assert!(matches!(upright(&with(4)), Cow::Owned(_)), "a few chunks are an ordinary photo");
        assert!(matches!(upright(&with(5_000)), Cow::Borrowed(_)));
        assert_eq!(DECODES.with(std::cell::Cell::get), 1, "only the ordinary photo reached the decoder");
    }

    #[test]
    fn stray_bytes_and_ff00_before_extended_xmp_chunks_are_preflighted_and_stripped() {
        let photo = phone_jpeg(6, 144);
        let noise = b"\x00\x12\xFF\xFF\xFF\x00\xFF\x01\xFF\xD0";
        let chunks = extended_xmp_chunk().repeat(MAX_EXTENDED_XMP_CHUNKS + 1);
        let flooded = [&photo[..2], noise.as_slice(), &chunks, &photo[2..]].concat();

        assert!(!decodable_metadata(&flooded));
        DECODES.with(|c| c.set(0));
        assert!(matches!(upright(&flooded), Cow::Borrowed(_)));
        assert_eq!(DECODES.with(std::cell::Cell::get), 0);
        assert_eq!(without_extended_xmp(&flooded), [&photo[..2], noise.as_slice(), &photo[2..]].concat());
    }

    #[test]
    fn short_and_truncated_app1_segments_are_handled_safely() {
        const PREFIX: &[u8] = b"http://ns.adobe.com/xmp/extension/\0";

        // Zero-length and short APP1 segments followed by PREFIX bytes must not be misread as chunks.
        let mut short_segments = vec![0xFF, 0xD8];
        short_segments.extend_from_slice(&[0xFF, 0xE1, 0x00, 0x00]);
        short_segments.extend_from_slice(PREFIX);
        short_segments.extend_from_slice(&[0xFF, 0xE1, 0x00, 0x04, 0x00, 0x00]);
        short_segments.extend_from_slice(PREFIX);
        assert_eq!(extended_xmp_chunks(&short_segments), 0);
        assert_eq!(without_extended_xmp(&short_segments), short_segments);

        // A truncated length header stops cleanly without panicking.
        let truncated_header = [0xFF, 0xD8, 0xFF, 0xE1, 0x00];
        assert_eq!(extended_xmp_chunks(&truncated_header), 0);
        assert_eq!(without_extended_xmp(&truncated_header), truncated_header);

        // A truncated Extended-XMP APP1 payload is still counted and stripped up to EOF.
        let mut truncated_payload = vec![0xFF, 0xD8, 0xFF, 0xE1, 0x01, 0x00];
        truncated_payload.extend_from_slice(PREFIX);
        assert_eq!(extended_xmp_chunks(&truncated_payload), 1);
        assert_eq!(without_extended_xmp(&truncated_payload), &[0xFF, 0xD8]);
    }
}
