//! Preflight WOFF containers before passing them to the decoder.

use std::io::{ErrorKind, Read};
use std::ops::Range;

use super::{FontFormat, MAX_DECODED_BYTES, UserFontError, sniff};

const MAX_COLLECTION_HEADER: usize = 16 << 20;
pub(super) const BAD_COLLECTION: &str = "The font directory exceeds the size limit or contains duplicate tables";
pub(super) const TOO_MANY_POINTS: &str = "A glyph exceeds the limit of 65536 points";

pub(super) fn decode(bytes: &[u8], format: FontFormat) -> Result<Vec<u8>, UserFontError> {
    let result = match format {
        FontFormat::Woff => {
            check_v1_directory(bytes)?;
            guarded_decode(|| wuff::decompress_woff1(bytes))
        }
        FontFormat::Woff2 => decode_v2(bytes),
        _ => return Err(UserFontError::NotAFont),
    }?;
    if result.len() > MAX_DECODED_BYTES {
        return Err(UserFontError::TooLarge { bytes: result.len() });
    }
    if sniff(&result).is_none_or(|format| matches!(format, FontFormat::Woff | FontFormat::Woff2)) {
        return Err(UserFontError::BadWebFont("No TrueType or OpenType data found".into()));
    }
    Ok(result)
}

fn check_v1_directory(bytes: &[u8]) -> Result<(), UserFontError> {
    let count = bytes.get(12..).and_then(<[u8]>::first_chunk::<2>).map_or(0, |count| usize::from(u16::from_be_bytes(*count)));
    let mut total = 12 + 16 * count;
    // A shortened final record can still contain both size fields.
    for row in bytes.get(44..).unwrap_or_default().chunks(20).take(count) {
        let Some([_, _, _, _, _, _, _, _, a, b, c, d, e, f, g, h]) = row.first_chunk::<16>().copied() else { break };
        let claimed = u32::from_be_bytes([a, b, c, d]).max(u32::from_be_bytes([e, f, g, h]));
        total = total.saturating_add((claimed as usize).saturating_add(3) & !3);
    }
    if total > MAX_DECODED_BYTES { Err(UserFontError::TooLarge { bytes: total }) } else { Ok(()) }
}

fn decode_v2(bytes: &[u8]) -> Result<Vec<u8>, UserFontError> {
    let directory = WebDirectory::read(bytes);
    if bytes.get(4..8) == Some(b"ttcf") && directory.as_ref().and_then(WebDirectory::collection_fits) == Some(false) {
        return Err(UserFontError::BadWebFont(BAD_COLLECTION.into()));
    }

    let mut bad_points = false;
    let answer = guarded_decode(|| {
        wuff::decompress_woff2_with_custom_brotli(bytes, &mut |compressed, length| {
            let stream = inflate(compressed, length)?;
            bad_points = directory.as_ref().is_none_or(|directory| !directory.glyphs_fit(&stream));
            if bad_points { Err(TOO_MANY_POINTS.into()) } else { Ok(stream) }
        })
    });
    if bad_points { Err(UserFontError::BadWebFont(TOO_MANY_POINTS.into())) } else { answer }
}

fn guarded_decode(decode: impl FnOnce() -> Result<Vec<u8>, wuff::WuffErr>) -> Result<Vec<u8>, UserFontError> {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(decode))
        .map_err(|_| UserFontError::BadWebFont("damaged file".into()))?
        .map_err(|error| UserFontError::BadWebFont(format!("{error:?}")))
}

fn inflate(input: &[u8], size: usize) -> Result<Vec<u8>, Box<dyn std::error::Error>> {
    const BAD_SIZE: &str = "Compressed length differs from the directory entry";
    let mut result = Vec::new();
    result.try_reserve_exact(size)?;
    result.resize(size, 0);
    let mut stream = brotli_decompressor::Decompressor::new(input, 4096);
    if let Err(error) = stream.read_exact(&mut result) {
        return if error.kind() == ErrorKind::UnexpectedEof { Err(BAD_SIZE.into()) } else { Err(error.into()) };
    }
    if stream.read(&mut [0])? != 0 {
        return Err(BAD_SIZE.into());
    }
    Ok(result)
}

/// A cursor over one untrusted field stream. Every read consumes exactly its encoded width.
#[derive(Clone, Copy)]
struct Cursor<'a>(&'a [u8]);

impl<'a> Cursor<'a> {
    fn bytes<const N: usize>(&mut self) -> Option<[u8; N]> {
        let (head, rest) = self.0.split_first_chunk::<N>()?;
        self.0 = rest;
        Some(*head)
    }

    fn byte(&mut self) -> Option<u8> {
        let [byte] = self.bytes()?;
        Some(byte)
    }

    fn var16(&mut self) -> Option<usize> {
        Some(match self.byte()? {
            253 => usize::from(u16::from_be_bytes(self.bytes()?)),
            254 => 506 + usize::from(self.byte()?),
            255 => 253 + usize::from(self.byte()?),
            value => usize::from(value),
        })
    }

    fn base128(&mut self) -> Option<usize> {
        let first = self.byte()?;
        if first == 0x80 {
            return None;
        }
        let mut encoded = first;
        let mut value = u32::from(first & 0x7f);
        for _ in 0..4 {
            if encoded < 128 {
                return Some(value as usize);
            }
            encoded = self.byte()?;
            value = value.checked_mul(128)?.checked_add(u32::from(encoded & 0x7f))?;
        }
        (encoded < 128).then_some(value as usize)
    }
}

struct WebDirectory<'a> {
    table_count: usize,
    collection: Cursor<'a>,
    outlines: Vec<Range<usize>>,
}

impl<'a> WebDirectory<'a> {
    fn read(bytes: &'a [u8]) -> Option<Self> {
        let table_count = usize::from(u16::from_be_bytes(*bytes.get(12..)?.first_chunk()?));
        let mut cursor = Cursor(bytes.get(48..)?);
        let mut outlines = Vec::new();
        let mut offset = 0usize;
        for _ in 0..table_count {
            let flags = cursor.byte()?;
            let (glyf, loca) = match flags & 63 {
                10 => (true, false),
                11 => (false, true),
                63 => match cursor.bytes::<4>()? {
                    tag if tag == *b"glyf" => (true, false),
                    tag if tag == *b"loca" => (false, true),
                    _ => (false, false),
                },
                _ => (false, false),
            };
            let unwrapped = cursor.base128()?;
            let transformed = (flags >> 6 == 0) == (glyf || loca);
            let width = if transformed { cursor.base128()? } else { unwrapped };
            let end = offset.checked_add(width)?;
            if transformed && glyf {
                outlines.push(offset..end);
            }
            offset = end;
        }
        Some(Self { table_count, collection: cursor, outlines })
    }

    fn collection_fits(&self) -> Option<bool> {
        let mut cursor = self.collection;
        let version = u32::from_be_bytes(cursor.bytes()?);
        let members = cursor.var16()?;
        let dsig = if version == 0x0002_0000 { 12 } else { 0 };
        let mut size = 12 + dsig + 4 * members;
        let mut last_seen = vec![0u16; self.table_count];
        for member in 1..=members {
            let count = cursor.var16()?;
            size = size.saturating_add(12 + 16 * count);
            if size > MAX_COLLECTION_HEADER {
                return Some(false);
            }
            let _flavor = cursor.bytes::<4>()?;
            let mut duplicate = false;
            for _ in 0..count {
                let table = cursor.var16()?;
                let prior = std::mem::replace(last_seen.get_mut(table)?, member as u16);
                duplicate |= prior == member as u16;
            }
            if duplicate {
                return Some(false);
            }
        }
        Some(true)
    }

    fn glyphs_fit(&self, stream: &[u8]) -> bool {
        self.outlines.iter().all(|span| stream.get(span.clone()).and_then(check_glyph_point_stream) == Some(true))
    }
}

fn check_glyph_point_stream(table: &[u8]) -> Option<bool> {
    let (_, remainder) = table.split_first_chunk::<4>()?;
    let mut header = Cursor(remainder);
    let glyph_count = usize::from(u16::from_be_bytes(header.bytes()?));
    let _index_format = header.bytes::<2>()?;
    let contour_len = u32::from_be_bytes(header.bytes()?) as usize;
    let point_len = u32::from_be_bytes(header.bytes()?) as usize;
    let (contours, tail) = table.get(36..)?.split_at_checked(contour_len)?;
    let mut points = Cursor(tail.get(..point_len)?);
    for contour_bytes in contours.as_chunks::<2>().0.iter().take(glyph_count) {
        let n = u16::from_be_bytes(*contour_bytes);
        if n == u16::MAX {
            continue;
        }
        let mut count = 0;
        for _ in 0..n {
            count += points.var16()?;
            if count > 65_536 {
                return Some(false);
            }
        }
    }
    (contours.len() / 2 >= glyph_count).then_some(true)
}
