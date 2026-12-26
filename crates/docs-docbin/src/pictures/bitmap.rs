//! MS-ODRAW 2.2.29 carries a packed bitmap without a BMP file header.
//! Import the uncompressed BITMAPINFOHEADER subset without decoding pixels.
//! Defer RLE, external colour masks and embedded profiles to the fallback.
use crate::stream::{long, short};
use skaf_docs_model::geom::{MAX_DECODED_BYTES, decode_fits};

pub(super) fn file(dib: &[u8], remaining: usize) -> Option<Vec<u8>> {
    const PREFIX: usize = 14;
    const INFO: usize = 40;
    let size = dib.len().checked_add(PREFIX)?;
    if size > remaining || long(dib, 0).ok()? != INFO || short(dib, 12).ok()? != 1 || long(dib, 16).ok()? != 0 {
        return None;
    }

    let width = i32::from_le_bytes(dib.get(4..8)?.try_into().ok()?);
    let width = u32::try_from(width).ok()?;
    let rows = i32::from_le_bytes(dib.get(8..12)?.try_into().ok()?).unsigned_abs();
    if !decode_fits(width, rows, MAX_DECODED_BYTES) {
        return None;
    }
    let depth = short(dib, 14).ok()?;
    let declared = long(dib, 32).ok()?;
    let colours = match depth {
        1 | 4 | 8 if declared == 0 => 1usize << depth,
        1 | 4 | 8 if declared <= 1usize << depth => declared,
        16 | 24 | 32 if declared == 0 => 0,
        _ => return None,
    };
    // Each stored scan line starts on a DWORD boundary, even for indexed images.
    let stride = (u64::from(width) * u64::from(depth)).div_ceil(32) * 4;
    let pixels = usize::try_from(stride.checked_mul(u64::from(rows))?).ok()?;
    let start = INFO + 4 * colours;
    let stated = long(dib, 20).ok()?;
    if dib.get(start..)?.len() != pixels || (stated != 0 && stated != pixels) {
        return None;
    }
    let mut bmp = Vec::new();
    bmp.try_reserve_exact(size).ok()?;
    bmp.extend_from_slice(b"BM");
    bmp.extend_from_slice(&u32::try_from(size).ok()?.to_le_bytes());
    bmp.extend_from_slice(&[0; 4]);
    bmp.extend_from_slice(&u32::try_from(PREFIX + start).ok()?.to_le_bytes());
    bmp.extend_from_slice(dib);
    Some(bmp)
}

#[cfg(test)]
mod tests {
    use super::super::Record;
    use super::*;

    fn sample(height: i32, depth: u16, payload: usize) -> Vec<u8> {
        let mut raw = vec![0; 40 + payload];
        raw[..4].copy_from_slice(&40u32.to_le_bytes());
        raw[4..8].copy_from_slice(&1u32.to_le_bytes());
        raw[8..12].copy_from_slice(&height.to_le_bytes());
        raw[12..14].copy_from_slice(&1u16.to_le_bytes());
        raw[14..16].copy_from_slice(&depth.to_le_bytes());
        raw[40..43].copy_from_slice(&[1, 2, 3]);
        raw
    }

    #[test]
    fn both_uid_lengths_keep_top_down_pixels_and_charge_the_file_header() {
        for (instance, offset) in [(0x7a8, 17), (0x7a9, 33)] {
            let mut blip = vec![0; offset];
            blip.extend(sample(-1, 24, 4));
            let read = |quota| Record { tag: 0xf01f, instance, data: &blip }.decode(quota);
            assert!(read(57).is_none());
            let (ext, bytes) = read(58).unwrap();
            assert_eq!(ext, "bmp");
            assert_eq!(&bytes[..2], b"BM");
            assert_eq!(long(&bytes, 2).unwrap(), bytes.len());
            assert_eq!(long(&bytes, 10).unwrap(), 54);
            assert_eq!(&bytes[14..], &blip[offset..]);
        }
    }

    #[test]
    fn indexed_bitmap_requires_a_complete_palette_and_padded_rows() {
        let dib = sample(2, 1, 16);
        let bmp = file(&dib, 70).unwrap();
        assert_eq!(long(&bmp, 10).unwrap(), 62);
        for end in 0..dib.len() {
            assert!(file(&dib[..end], 70).is_none());
        }
        for (field, invalid) in [(4, -1i32), (8, i32::MIN), (16, 1), (20, 7), (32, 3)] {
            let mut bad = dib.clone();
            bad[field..field + 4].copy_from_slice(&invalid.to_le_bytes());
            assert!(file(&bad, 70).is_none());
        }
    }
}
