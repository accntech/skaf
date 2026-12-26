use std::borrow::Cow;

use oxiarc_jpeg::tables::{
    ANNEX_K_AC_CHROMA_BITS, ANNEX_K_AC_CHROMA_VALUES, ANNEX_K_AC_LUMA_BITS, ANNEX_K_AC_LUMA_VALUES,
    ANNEX_K_DC_CHROMA_BITS, ANNEX_K_DC_CHROMA_VALUES, ANNEX_K_DC_LUMA_BITS, ANNEX_K_DC_LUMA_VALUES,
};

pub fn with_avi1_default_huffman(jpeg: &[u8]) -> Cow<'_, [u8]> {
    let Some(mut markers) = jpeg.strip_prefix(&[255, 216]) else {
        return Cow::Borrowed(jpeg);
    };
    while let Some(after_prefix) = markers.strip_prefix(&[255]) {
        let Some(marker_at) = after_prefix.iter().position(|&byte| byte != 255) else {
            break;
        };
        let marker = after_prefix[marker_at];
        let after_marker = &after_prefix[marker_at + 1..];
        match marker {
            0xc4 => break,
            0xda => {
                let start = jpeg.len() - markers.len() + marker_at;
                return add_tables(jpeg, start);
            }
            0x01 | 0xd0..=0xd9 => markers = after_marker,
            _ => {
                let Some(len) = after_marker
                    .first_chunk()
                    .map(|&b| usize::from(u16::from_be_bytes(b)))
                else {
                    break;
                };
                if len < 2 {
                    break;
                };
                let Some(next) = after_marker.get(len..) else {
                    break;
                };
                markers = next;
            }
        }
    }
    Cow::Borrowed(jpeg)
}

fn add_tables(jpeg: &[u8], start: usize) -> Cow<'_, [u8]> {
    let tables: [(u8, &[u8], &[u8]); 4] = [
        (0x00, &ANNEX_K_DC_LUMA_BITS, &ANNEX_K_DC_LUMA_VALUES),
        (0x01, &ANNEX_K_DC_CHROMA_BITS, &ANNEX_K_DC_CHROMA_VALUES),
        (0x10, &ANNEX_K_AC_LUMA_BITS, &ANNEX_K_AC_LUMA_VALUES),
        (0x11, &ANNEX_K_AC_CHROMA_BITS, &ANNEX_K_AC_CHROMA_VALUES),
    ];
    let length = 2 + tables
        .iter()
        .map(|(_, bits, values)| 1 + bits.len() + values.len())
        .sum::<usize>();
    let Some(total) = jpeg.len().checked_add(2 + length) else {
        return Cow::Borrowed(jpeg);
    };
    let mut result = Vec::new();
    if result.try_reserve_exact(total).is_err() {
        return Cow::Borrowed(jpeg);
    }
    result.extend_from_slice(&jpeg[..start]);
    result.extend_from_slice(&[255, 196]);
    result.extend_from_slice(&(length as u16).to_be_bytes());
    for (id, bits, values) in tables {
        result.push(id);
        result.extend_from_slice(bits);
        result.extend_from_slice(values);
    }
    result.extend_from_slice(&jpeg[start..]);
    Cow::Owned(result)
}
