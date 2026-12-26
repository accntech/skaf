//! Bounded directory traversal for TIFF 6.0 and BigTIFF.
use crate::{ByteOrder, Entry, FieldType, Ifd, Result, Tiff, TiffError, Value, tags};
use std::collections::HashSet;

#[derive(Clone, Debug)]
pub struct ParseOptions {
    pub max_ifds: usize,
    pub max_depth: usize,
    pub max_entries: usize,
    pub max_entries_total: usize,
    pub value_budget: Option<u64>,
    pub follow_children: bool,
    pub accept_raw_magic: bool,
}
impl Default for ParseOptions {
    fn default() -> Self {
        Self {
            max_ifds: 1024,
            max_depth: 10,
            max_entries: 8192,
            max_entries_total: 65536,
            value_budget: None,
            follow_children: true,
            accept_raw_magic: true,
        }
    }
}
impl ParseOptions {
    pub fn budget_for(&self, length: usize) -> u64 {
        self.value_budget
            .unwrap_or_else(|| (length as u64).saturating_mul(8).saturating_add(1 << 20))
    }
}

struct Wire {
    order: ByteOrder,
    wide: bool,
}

impl Wire {
    fn offset(&self, bytes: &[u8], at: usize) -> Option<u64> {
        if self.wide {
            self.order.read_u64(bytes, at)
        } else {
            self.order.read_u32(bytes, at).map(u64::from)
        }
    }

    fn offset_size(&self) -> usize {
        if self.wide { 8 } else { 4 }
    }

    fn directory(&self, bytes: &[u8], offset: u64, cap: usize) -> Result<DirectoryEntries> {
        let broken = TiffError::Truncated(offset);
        let at = usize::try_from(offset).map_err(|_| broken.clone())?;
        let (count, prefix) = if self.wide {
            (self.offset(bytes, at), 8)
        } else {
            (self.order.read_u16(bytes, at).map(u64::from), 2)
        };
        let count = count.ok_or_else(|| broken.clone())?;
        if count == 0 {
            return Err(TiffError::Invalid(format!("empty IFD at {offset}")));
        }
        let first = at.checked_add(prefix).ok_or_else(|| broken.clone())?;
        let stride = 4 + 2 * self.offset_size();
        let fit = (bytes.len() - first) / stride;
        let read = count.min(fit.min(cap) as u64) as usize;
        if read == 0 {
            return Err(broken);
        }
        Ok(DirectoryEntries {
            first,
            stride,
            read,
            count,
        })
    }

    fn span(&self, bytes: &[u8], at: usize, base: u64) -> Option<EntrySpan> {
        let width = self.offset_size();
        let entry = bytes.get(at..)?;
        let tag = self.order.read_u16(entry, 0)?;
        let field_type = FieldType::from_u16(self.order.read_u16(entry, 2)?)?;
        let count = self.offset(entry, 4)?;
        let len = count.checked_mul(field_type.size() as u64)?;
        let field = 4 + width;
        let start = if len <= width as u64 {
            at.checked_add(field)? as u64
        } else {
            base.checked_add(self.offset(entry, field)?)?
        };
        (start.checked_add(len)? <= bytes.len() as u64).then_some(EntrySpan {
            tag,
            field_type,
            count,
            start,
            len,
        })
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct DirectoryEntries {
    first: usize,
    stride: usize,
    read: usize,
    count: u64,
}
impl DirectoryEntries {
    pub fn positions(&self) -> impl Iterator<Item = usize> + use<> {
        let Self {
            first,
            stride,
            read,
            ..
        } = *self;
        (0..read).map(move |i| first + i * stride)
    }
    pub fn read(&self) -> usize {
        self.read
    }
    pub fn declared(&self) -> u64 {
        self.count
    }
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct EntrySpan {
    pub tag: u16,
    pub field_type: FieldType,
    pub count: u64,
    pub start: u64,
    pub len: u64,
}

pub fn directory_entries(
    bytes: &[u8],
    offset: u64,
    order: ByteOrder,
    bigtiff: bool,
    max_entries: usize,
) -> Result<DirectoryEntries> {
    Wire {
        order,
        wide: bigtiff,
    }
    .directory(bytes, offset, max_entries)
}
pub fn entry_span(
    bytes: &[u8],
    at: usize,
    order: ByteOrder,
    bigtiff: bool,
    base: u64,
) -> Option<EntrySpan> {
    Wire {
        order,
        wide: bigtiff,
    }
    .span(bytes, at, base)
}

pub(crate) fn header(bytes: &[u8], allow_raw: bool) -> Result<(ByteOrder, bool, u64)> {
    let order = match bytes.get(..2) {
        Some(b"II") => ByteOrder::Little,
        Some(b"MM") => ByteOrder::Big,
        _ => return Err(TiffError::NotTiff),
    };
    let version = order.read_u16(bytes, 2).ok_or(TiffError::NotTiff)?;
    let wide = match version {
        42 => false,
        43 => {
            let size = order.read_u16(bytes, 4).ok_or(TiffError::Truncated(4))?;
            let reserved = order.read_u16(bytes, 6).ok_or(TiffError::Truncated(6))?;
            if (size, reserved) != (8, 0) {
                return Err(TiffError::NotTiff);
            }
            true
        }
        0x4f52 | 0x5352 | 0x0055 if allow_raw => false,
        _ => return Err(TiffError::NotTiff),
    };
    let pos = if wide { 8 } else { 4 };
    let first = Wire { order, wide }
        .offset(bytes, pos)
        .ok_or(TiffError::Truncated(pos as u64))?;
    Ok((order, wide, first))
}

struct Parser<'a> {
    bytes: &'a [u8],
    wire: Wire,
    options: &'a ParseOptions,
    left_directories: usize,
    left_entries: usize,
    left_value_bytes: u64,
    active: Vec<u64>,
    complete: bool,
}
impl<'a> Parser<'a> {
    fn new(bytes: &'a [u8], order: ByteOrder, wide: bool, options: &'a ParseOptions) -> Self {
        Self {
            bytes,
            wire: Wire { order, wide },
            options,
            left_directories: options.max_ifds,
            left_entries: options.max_entries_total,
            left_value_bytes: options.budget_for(bytes.len()),
            active: Vec::new(),
            complete: true,
        }
    }

    fn visit(&mut self, offset: u64, base: u64, depth: usize) -> Result<(Ifd, u64)> {
        if depth > self.options.max_depth {
            return Err(TiffError::Limit("IFD nesting depth"));
        }
        if self.active.contains(&offset) {
            return Err(TiffError::Invalid(format!("IFD loop at {offset}")));
        }
        self.left_directories = self
            .left_directories
            .checked_sub(1)
            .ok_or(TiffError::Limit("IFD count"))?;
        let table = self
            .wire
            .directory(self.bytes, offset, self.options.max_entries)?;
        self.left_entries = self
            .left_entries
            .checked_sub(table.read())
            .ok_or(TiffError::Limit("entry count"))?;

        let mut ifd = Ifd {
            offset,
            entries: Vec::with_capacity(table.read()),
            ..Ifd::default()
        };
        for at in table.positions() {
            if let Some(entry) = self.read_entry(at, base) {
                ifd.entries.push(entry);
            } else {
                self.complete = false;
            }
        }
        ifd.entries.sort_by_key(|entry| entry.tag);
        let previous_len = ifd.entries.len();
        ifd.entries.dedup_by_key(|entry| entry.tag);
        self.complete &= previous_len == ifd.entries.len();

        let next = (table.read() as u64 == table.declared())
            .then(|| table.first + table.read * table.stride)
            .and_then(|at| self.wire.offset(self.bytes, at))
            .and_then(|offset| {
                if offset == 0 {
                    Some(0)
                } else {
                    base.checked_add(offset)
                }
            });
        self.complete &= next.is_some();

        self.active.push(offset);
        self.children(&mut ifd, base, depth);
        self.active.pop();
        Ok((ifd, next.unwrap_or_default()))
    }

    fn read_entry(&mut self, at: usize, base: u64) -> Option<Entry> {
        let span = self.wire.span(self.bytes, at, base)?;
        self.left_value_bytes = self.left_value_bytes.checked_sub(span.len)?;
        let start = usize::try_from(span.start).ok()?;
        let end = usize::try_from(span.start + span.len).ok()?;
        let value = decode_value(self.wire.order, span.field_type, &self.bytes[start..end]);
        Some(Entry {
            tag: span.tag,
            value,
            offset: span.start,
        })
    }

    fn children(&mut self, ifd: &mut Ifd, base: u64, depth: usize) {
        let child_tags = [
            tags::SUB_IFDS,
            tags::EXIF_IFD,
            tags::GPS_IFD,
            tags::INTEROP_IFD,
        ];
        let mut budget_stopped = false;
        for tag in child_tags {
            let Some(value) = ifd.value(tag) else {
                continue;
            };
            if !self.options.follow_children {
                self.complete = false;
                continue;
            }
            let multiple = tag == tags::SUB_IFDS;
            let count = value.count();
            self.complete &= multiple || count == 1;
            let mut children = Vec::new();
            for i in 0..if multiple { count } else { 1 } {
                let Some(offset) = value.get_u64(i).and_then(|pos| base.checked_add(pos)) else {
                    self.complete = false;
                    break;
                };
                if self.left_directories == 0 {
                    self.complete = false;
                    budget_stopped = true;
                    break;
                }
                match self.visit(offset, base, depth + 1) {
                    Ok((record, _)) => children.push(record),
                    Err(_) => self.complete = false,
                }
            }
            match tag {
                tags::SUB_IFDS => ifd.sub_ifds = children,
                tags::EXIF_IFD => ifd.exif = children.pop().map(Box::new),
                tags::GPS_IFD => ifd.gps = children.pop().map(Box::new),
                _ => ifd.interop = children.pop().map(Box::new),
            }
            if budget_stopped {
                break;
            }
        }
    }
}

pub fn parse_ifd_at(
    bytes: &[u8],
    offset: u64,
    order: ByteOrder,
    base: u64,
    bigtiff: bool,
    options: &ParseOptions,
) -> Result<(Ifd, u64)> {
    Parser::new(bytes, order, bigtiff, options).visit(offset, base, 0)
}
pub(crate) fn read(bytes: &[u8], options: &ParseOptions) -> Result<(Tiff, bool)> {
    let (order, bigtiff, mut offset) = header(bytes, options.accept_raw_magic)?;
    let mut tiff = Tiff {
        order,
        bigtiff,
        ifds: Vec::new(),
    };
    let mut visited = HashSet::new();
    let mut parser = Parser::new(bytes, order, bigtiff, options);
    while offset != 0 && visited.insert(offset) {
        match parser.visit(offset, 0, 0) {
            Ok((record, next)) => {
                tiff.ifds.push(record);
                offset = next;
            }
            Err(error) if tiff.ifds.is_empty() => return Err(error),
            Err(_) => break,
        }
    }
    if tiff.ifds.is_empty() {
        return Err(TiffError::Invalid("no IFDs".into()));
    }
    Ok((tiff, parser.complete && offset == 0))
}

pub fn decode_value(order: ByteOrder, kind: FieldType, bytes: &[u8]) -> Value {
    fn samples<const N: usize, T>(bytes: &[u8], convert: impl Fn([u8; N]) -> T) -> Vec<T> {
        bytes
            .as_chunks::<N>()
            .0
            .iter()
            .copied()
            .map(convert)
            .collect()
    }
    let words = || samples(bytes, |x| order.u16(x));
    let longs = || samples(bytes, |x| order.u32(x));
    let wides = || samples(bytes, |x| order.u64(x));
    let fractions = || {
        samples(bytes, |[a, b, c, d, e, f, g, h]| {
            (order.u32([a, b, c, d]), order.u32([e, f, g, h]))
        })
    };
    match kind {
        FieldType::Byte => Value::Byte(bytes.to_vec()),
        FieldType::Undefined => Value::Undefined(bytes.to_vec()),
        FieldType::Ascii => Value::Ascii(
            String::from_utf8_lossy(bytes)
                .trim_end_matches('\0')
                .to_owned(),
        ),
        FieldType::SByte => Value::SByte(bytes.iter().map(|&x| x as i8).collect()),
        FieldType::Short => Value::Short(words()),
        FieldType::SShort => Value::SShort(samples(bytes, |x| order.u16(x) as i16)),
        FieldType::Long => Value::Long(longs()),
        FieldType::Ifd => Value::Ifd(longs()),
        FieldType::SLong => Value::SLong(samples(bytes, |x| order.u32(x) as i32)),
        FieldType::Float => Value::Float(samples(bytes, |x| f32::from_bits(order.u32(x)))),
        FieldType::Rational => Value::Rational(fractions()),
        FieldType::SRational => Value::SRational(samples(bytes, |[a, b, c, d, e, f, g, h]| {
            (
                order.u32([a, b, c, d]) as i32,
                order.u32([e, f, g, h]) as i32,
            )
        })),
        FieldType::Double => Value::Double(samples(bytes, |x| f64::from_bits(order.u64(x)))),
        FieldType::Long8 => Value::Long8(wides()),
        FieldType::Ifd8 => Value::Ifd8(wides()),
        FieldType::SLong8 => Value::SLong8(samples(bytes, |x| order.u64(x) as i64)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn directory_fixture(order: ByteOrder, big: bool) -> Vec<u8> {
        let mut file = match order {
            ByteOrder::Little => b"II".to_vec(),
            ByteOrder::Big => b"MM".to_vec(),
        };
        let ptr = |file: &mut Vec<u8>, value| {
            if big {
                order.put_u64(file, value)
            } else {
                order.put_u32(file, value as u32)
            }
        };

        order.put_u16(&mut file, if big { 43 } else { 42 });
        if big {
            order.put_u16(&mut file, 8);
            order.put_u16(&mut file, 0);
        }
        ptr(&mut file, if big { 16 } else { 8 });
        if big {
            ptr(&mut file, 2);
        } else {
            order.put_u16(&mut file, 2);
        }
        order.put_u16(&mut file, tags::ORIENTATION);
        order.put_u16(&mut file, FieldType::Short as u16);
        ptr(&mut file, 1);
        order.put_u16(&mut file, 6);
        file.resize(file.len() + if big { 6 } else { 2 }, 0);
        order.put_u16(&mut file, tags::Y_RESOLUTION);
        order.put_u16(&mut file, FieldType::Rational as u16);
        ptr(&mut file, 1);
        if !big {
            ptr(&mut file, 38);
            ptr(&mut file, 0);
        }
        order.put_u32(&mut file, 600);
        order.put_u32(&mut file, 2);
        if big {
            ptr(&mut file, 0);
        }
        file
    }

    #[test]
    fn reads_inline_and_offset_samples_in_both_formats() {
        for order in [ByteOrder::Little, ByteOrder::Big] {
            for big in [false, true] {
                let (parsed, complete) = Tiff::parse_with_status(
                    &directory_fixture(order, big),
                    &ParseOptions::default(),
                )
                .unwrap();
                assert!(complete);
                assert_eq!((parsed.order, parsed.bigtiff), (order, big));
                assert_eq!(parsed.ifds[0].u16(tags::ORIENTATION), Some(6));
                assert_eq!(parsed.ifds[0].f64(tags::Y_RESOLUTION), Some(300.0));
            }
        }
    }

    #[test]
    fn keeps_intact_metadata_from_partial_directories() {
        let mut file = directory_fixture(ByteOrder::Little, false);
        file.pop();
        let (parsed, complete) = Tiff::parse_with_status(&file, &ParseOptions::default()).unwrap();
        assert!(!complete);
        assert_eq!(parsed.ifds[0].u16(tags::ORIENTATION), Some(6));
        assert_eq!(parsed.ifds[0].f64(tags::Y_RESOLUTION), None);
    }

    #[test]
    fn entry_span_requires_the_inline_value_and_allows_missing_padding() {
        for order in [ByteOrder::Little, ByteOrder::Big] {
            let mut field = Vec::new();
            order.put_u16(&mut field, tags::ISO_SPEED);
            order.put_u16(&mut field, FieldType::Short as u16);
            order.put_u32(&mut field, 1);
            order.put_u16(&mut field, 200);
            let span = entry_span(&field, 0, order, false, 0).unwrap();
            assert_eq!((span.start, span.len), (8, 2));
            field.pop();
            assert!(entry_span(&field, 0, order, false, 0).is_none());
        }
    }

    #[test]
    fn marks_directory_cycles_incomplete() {
        let mut file = directory_fixture(ByteOrder::Little, false);
        file[34] = 8;
        let (parsed, complete) = Tiff::parse_with_status(&file, &ParseOptions::default()).unwrap();
        assert!(!complete);
        assert_eq!(parsed.ifds.len(), 1);
    }
}
