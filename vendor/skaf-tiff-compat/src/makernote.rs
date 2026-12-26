//! Camera maker-note directory layouts. See https://exiv2.org/makernote.html.
use crate::{ByteOrder, Ifd, ParseOptions, parse_ifd_at};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MakerNoteKind {
    Plain,
    NikonV3,
    NikonV1,
    Sony,
    Fujifilm,
    OlympusNew,
    OlympusOld,
    Panasonic,
    PentaxAoc,
    Pentax,
}

#[derive(Clone, Debug, PartialEq)]
pub struct MakerNote {
    pub kind: MakerNoteKind,
    pub order: ByteOrder,
    pub base: u64,
    pub ifd: Ifd,
}

struct Directory {
    kind: MakerNoteKind,
    order: ByteOrder,
    start: u64,
    base: u64,
    wide: bool,
}

fn endian(mark: &[u8]) -> Option<ByteOrder> {
    match mark {
        b"II" => Some(ByteOrder::Little),
        b"MM" => Some(ByteOrder::Big),
        _ => None,
    }
}

fn nikon(note: &[u8], note_at: u64) -> Option<Directory> {
    const HEADER_AT: usize = 10;
    let header = note.get(HEADER_AT..)?;
    let order = endian(header.get(..2)?)?;
    let (wide, position, minimum) = match order.read_u16(header, 2)? {
        42 => (false, u64::from(order.read_u32(header, 4)?), 8),
        43 if order.read_u16(header, 4) == Some(8) && order.read_u16(header, 6) == Some(0) => {
            (true, order.read_u64(header, 8)?, 16)
        }
        _ => return None,
    };
    if position < minimum {
        return None;
    }
    let base = note_at.checked_add(HEADER_AT as u64)?;
    Some(Directory {
        kind: MakerNoteKind::NikonV3,
        order,
        start: base.checked_add(position)?,
        base,
        wide,
    })
}

fn address(note: &[u8], offset: u64, order: ByteOrder) -> Option<Directory> {
    use MakerNoteKind::*;
    if note.starts_with(b"Nikon\0") && note.get(6) != Some(&1) {
        return nikon(note, offset);
    }
    let (kind, displacement, order, base) = if let Some(header) = note.strip_prefix(b"FUJIFILM") {
        (
            Fujifilm,
            u64::from(ByteOrder::Little.read_u32(header, 0)?),
            ByteOrder::Little,
            offset,
        )
    } else if note.starts_with(b"SONY DSC ")
        || note.starts_with(b"SONY CAM ")
        || note.starts_with(b"SONY MOBILE")
    {
        (Sony, 12, order, 0)
    } else if note.starts_with(b"Nikon\0\x01\0") {
        (NikonV1, 8, order, 0)
    } else if let Some(header) = note.strip_prefix(b"OLYMPUS\0") {
        (OlympusNew, 12, endian(header.get(..2)?)?, offset)
    } else if note.starts_with(b"OLYMP\0") || note.starts_with(b"EPSON\0") {
        (OlympusOld, 8, order, 0)
    } else if note.starts_with(b"Panasonic\0\0\0") {
        (Panasonic, 12, order, 0)
    } else if let Some(header) = note.strip_prefix(b"AOC\0") {
        (PentaxAoc, 6, endian(header.get(..2)?).unwrap_or(order), 0)
    } else if let Some(header) = note.strip_prefix(b"PENTAX \0") {
        (Pentax, 10, endian(header.get(..2)?)?, offset)
    } else {
        (Plain, 0, order, 0)
    };
    Some(Directory {
        kind,
        order,
        start: offset.checked_add(displacement)?,
        base,
        wide: false,
    })
}

/// Offsets in some camera layouts refer to values outside the note, elsewhere
/// in the enclosing TIFF stream.
pub fn parse_makernote(
    data: &[u8],
    offset: u64,
    len: u64,
    order: ByteOrder,
    _make: &str,
) -> Option<MakerNote> {
    let first = usize::try_from(offset).ok()?;
    let last = usize::try_from(offset.checked_add(len)?).ok()?;
    let note = data.get(first..last)?;
    let Directory {
        kind,
        order,
        start,
        base,
        wide,
    } = address(note, offset, order)?;
    // Require the directory table to lie within the note. Only value offsets
    // can refer to the larger Exif buffer.
    let i = usize::try_from(start).ok()?;
    let directory = data.get(i..last)?;
    let (count, count_width, entry_width) = if wide {
        (order.read_u64(directory, 0)?, 8u64, 20u64)
    } else {
        (u64::from(order.read_u16(directory, 0)?), 2, 12)
    };
    let bytes = count.checked_mul(entry_width)?.checked_add(count_width)?;
    if count == 0 || bytes > directory.len() as u64 {
        return None;
    }
    let (ifd, _) = parse_ifd_at(data, start, order, base, wide, &ParseOptions::default()).ok()?;
    Some(MakerNote {
        kind,
        order,
        base,
        ifd,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn camera_directory_uses_the_note_byte_order_and_origin() {
        let mut bytes = vec![0; 20];
        bytes.extend_from_slice(b"FUJIFILM\x0c\0\0\0");
        // One inline SHORT field with a value of 19.
        bytes.extend_from_slice(&[1, 0, 65, 1, 3, 0, 1, 0, 0, 0, 19, 0, 0, 0, 0, 0, 0, 0]);
        let note = parse_makernote(&bytes, 20, 30, ByteOrder::Big, "Fujifilm").unwrap();
        assert_eq!(
            (note.kind, note.order, note.base),
            (MakerNoteKind::Fujifilm, ByteOrder::Little, 20)
        );
        assert_eq!(note.ifd.u16(321), Some(19));
        assert!(parse_makernote(&bytes, 20, 17, ByteOrder::Big, "Fujifilm").is_none());
    }
}
