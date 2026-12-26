use super::headers::Header;
use super::{Refusal, too_large};

const FILE_HEADER: usize = 14;
const RGB: u32 = 0;
const BITFIELDS: u32 = 3;
const ALPHA_BITFIELDS: u32 = 6;
const BGRA: [u32; 4] = [0x00ff_0000, 0x0000_ff00, 0x0000_00ff, 0xff00_0000];

fn short(data: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_le_bytes(*data.get(at..)?.first_chunk()?))
}

fn long(data: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(*data.get(at..)?.first_chunk()?))
}

fn signed(data: &[u8], at: usize) -> Option<i32> {
    Some(i32::from_le_bytes(*data.get(at..)?.first_chunk()?))
}

pub(super) fn dimensions(data: &[u8]) -> Option<(u32, u32)> {
    match long(data, 0)? {
        12 => Some((short(data, 4)?.into(), short(data, 6)?.into())),
        40.. => Some((u32::try_from(signed(data, 4)?).ok()?, signed(data, 8)?.unsigned_abs())),
        _ => None,
    }
}

struct Layout {
    header: Header,
    end: usize,
    palette: usize,
    bpp: u16,
    compression: u32,
    pixel_bytes: u64,
}

impl Layout {
    fn read(data: &[u8]) -> Option<Self> {
        let end = usize::try_from(long(data, 0)?).ok()?;
        let buf = data.get(..end)?;
        let (w, h) = dimensions(buf)?;
        let (planes, bpp, compression, used, entry_bytes) = match end {
            12 => (short(buf, 8)?, short(buf, 10)?, 0, 0, 3),
            40 | 52 | 56 | 64 | 108 | 124 => (short(buf, 12)?, short(buf, 14)?, long(buf, 16)?, long(buf, 32)?, 4),
            _ => return None,
        };
        let supported = matches!((compression, bpp), (0, 1 | 2 | 4 | 8 | 16 | 24 | 32) | (1, 8) | (2, 4) | (3 | 6, 16 | 32));
        if planes != 1 || w == 0 || h == 0 || !supported {
            return None;
        }
        let colors = if bpp <= 8 {
            let total = 1u32 << bpp;
            match used {
                0 => total,
                count if count <= total => count,
                _ => return None,
            }
        } else {
            used.min(256)
        };
        let alpha = if end >= 56 && end != 64 {
            long(buf, 52)? != 0 && (compression == BITFIELDS || compression == ALPHA_BITFIELDS || bpp == 32 && compression == RGB)
        } else {
            compression == ALPHA_BITFIELDS && end == 40 && long(data, 52)? != 0
        };
        let row = (u64::from(w) * u64::from(bpp)).div_ceil(32) * 4;
        let pixel_bytes = row.checked_mul(u64::from(h))?;
        Some(Self {
            header: Header::new(w, h, if alpha { 4 } else { 3 }, alpha),
            end,
            palette: colors as usize * entry_bytes,
            bpp,
            compression,
            pixel_bytes,
        })
    }

    fn external_masks(&self) -> usize {
        match (self.end, self.compression) {
            (40, BITFIELDS) => 12,
            (40, ALPHA_BITFIELDS) => 16,
            _ => 0,
        }
    }
}

pub(super) fn bmp_header(data: &[u8]) -> Option<Header> {
    if !data.starts_with(b"BM") {
        return None;
    }
    let dib = data.get(FILE_HEADER..)?;
    let layout = Layout::read(dib)?;
    let start = usize::try_from(long(data, 10)?).ok()?;
    (start >= FILE_HEADER + layout.end + layout.external_masks() + layout.palette).then_some(layout.header)
}

/// Wrap existing data in place. BITMAPV4/V5 carry masks in the DIB header; some
/// producers repeat the three color masks ahead of the actual pixel array.
pub(super) fn wrap(mut data: Vec<u8>) -> Result<(Vec<u8>, Header), Refusal> {
    let layout = Layout::read(&data).ok_or_else(|| Refusal::Broken("unreadable DIB header".into()))?;
    let mut start = layout.end + layout.external_masks() + layout.palette;

    if layout.header.alpha && layout.compression == RGB && layout.bpp == 32 {
        data[16..20].copy_from_slice(&BITFIELDS.to_le_bytes());
        for (index, mask) in BGRA.into_iter().enumerate() {
            let at = 40 + index * 4;
            if long(&data, at) == Some(0) {
                data[at..at + 4].copy_from_slice(&mask.to_le_bytes());
            }
        }
    }
    if layout.end >= 108
        && long(&data, 16) == Some(BITFIELDS)
        && data.get(layout.end..layout.end + 12) == data.get(40..52)
        && (data.len() - layout.end) as u64 > layout.pixel_bytes
    {
        start += 12;
    }
    // BMP supports the same masks through BI_BITFIELDS with a 56-byte header.
    if layout.compression == ALPHA_BITFIELDS {
        data[16..20].copy_from_slice(&BITFIELDS.to_le_bytes());
        if layout.end == 40 {
            data[..4].copy_from_slice(&56u32.to_le_bytes());
        }
    }

    let refuse = || too_large(layout.header.width, layout.header.height);
    let total = data.len().checked_add(FILE_HEADER).and_then(|n| u32::try_from(n).ok()).ok_or_else(refuse)?;
    let offset = u32::try_from(start + FILE_HEADER).map_err(|_| refuse())?;
    data.try_reserve(FILE_HEADER).map_err(|_| refuse())?;
    data.resize(total as usize, 0);
    data.rotate_right(FILE_HEADER);
    data[..2].copy_from_slice(b"BM");
    data[2..6].copy_from_slice(&total.to_le_bytes());
    data[10..14].copy_from_slice(&offset.to_le_bytes());
    Ok((data, layout.header))
}
