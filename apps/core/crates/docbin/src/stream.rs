//! Read the Word 97–2003 compound-file directory and piece table. Character
//! positions (CP) measure UTF-16 units, even for single-byte text.
use crate::DocbinError as Error;
use compound::{CompoundFile, EntryKind, Limits};
use document::encoding::cp1252;
use office::rc4::Key;
use std::ops::Range;

type Result<T> = std::result::Result<T, Error>;
const CLEAR_HEADER: usize = 68;
const WORD97: u16 = 0xa5ec;
const WORD6: u16 = 0xa5dc;
const FIB_DIRECTORY: usize = 154;
const FIB_MAX: usize = FIB_DIRECTORY + 183 * 8;
const PASSWORD: u16 = 1 << 8;
const ONE_TABLE: u16 = 1 << 9;
const OBFUSCATED: u16 = 1 << 15;
const MAX_UNITS: u64 = 64 << 20;
const PASSWORD_HEADER_PREFIX: usize = 4096;

fn package(input: &[u8]) -> Result<CompoundFile<'_>> {
    CompoundFile::open_with(input, Limits::default().with_stream(1 << 30)).map_err(|err| Error::Container(err.to_string()))
}

fn read_at<const LEN: usize>(bytes: &[u8], offset: usize) -> Result<[u8; LEN]> {
    bytes.get(offset..).and_then(|tail| tail.first_chunk()).copied().ok_or_else(|| Error::Malformed("Truncated Word record".into()))
}
pub(super) fn short(bytes: &[u8], offset: usize) -> Result<u16> {
    read_at(bytes, offset).map(u16::from_le_bytes)
}
pub(super) fn long(bytes: &[u8], offset: usize) -> Result<usize> {
    read_at(bytes, offset).map(|data| u32::from_le_bytes(data) as usize)
}

pub(super) fn window(bytes: &[u8], offset: usize, length: usize) -> Result<&[u8]> {
    bytes.get(offset..).and_then(|tail| tail.get(..length)).ok_or_else(|| Error::Malformed("Word record extends past its stream".into()))
}

/// Password probes must never allocate the full document stream.
pub(super) fn encrypted(input: &[u8]) -> bool {
    let Ok(file) = package(input) else {
        return false;
    };
    let Ok(id) = file.find("WordDocument") else {
        return false;
    };
    let mut prefix = [0; CLEAR_HEADER];
    file.copy_stream_range(id, 0, CLEAR_HEADER as u64, prefix.as_mut_slice()).is_ok()
        && matches!(short(&prefix, 0), Ok(WORD97 | WORD6))
        && short(&prefix, 10).is_ok_and(|flags| flags & PASSWORD != 0)
}

pub(super) struct Source {
    word: Vec<u8>,
    table: Vec<u8>,
    count: usize,
    pub lengths: [usize; 7],
    pub core: document::CoreProps,
    contiguous: Option<Contiguous>,
}

impl Source {
    // None means this record family cannot be decoded safely.
    pub fn open(input: &[u8], password: Option<&str>) -> Result<Option<Self>> {
        let file = package(input)?;
        let id = file.find("WordDocument").map_err(|_| Error::NotWord("Missing WordDocument stream".into()))?;
        let length = file.entry(id).ok_or_else(|| Error::NotWord("Missing directory entry".into()))?.size;
        let mut prefix = [0; FIB_MAX];
        let prefix_len = length.min(FIB_MAX as u64) as usize;
        if prefix_len < FIB_DIRECTORY {
            return Ok(None);
        }
        let head = &mut prefix[..prefix_len];
        file.copy_stream_range(id, 0, prefix_len as u64, &mut *head).map_err(|e| Error::Container(e.to_string()))?;
        match short(head, 0)? {
            WORD97 => {}
            WORD6 => return Self::plain_word6(&file, id, head, length),
            _ => return Ok(None),
        }
        let flags = short(head, 10)?;
        let protected = flags & PASSWORD != 0;
        if protected && password.is_none() {
            return Err(Error::PasswordRequired);
        }
        if flags & OBFUSCATED != 0 {
            return Ok(None);
        }
        if !protected && Self::modern_directory(head, length)?.is_none() {
            return Ok(None);
        }
        let table_name = if flags & ONE_TABLE != 0 { "1Table" } else { "0Table" };
        let Ok(table_id) = file.find(table_name) else {
            return Ok(None);
        };
        let Some(entry) = file.entry(table_id).filter(|entry| entry.kind == EntryKind::Stream) else {
            return Ok(None);
        };
        let key = if protected {
            let table_size = entry.size;
            let mut buffer = [0; PASSWORD_HEADER_PREFIX];
            let count = table_size.min(PASSWORD_HEADER_PREFIX as u64);
            file.copy_stream_range(table_id, 0, count, &mut buffer[..count as usize]).map_err(|e| Error::Container(e.to_string()))?;
            let (key, clear) = match Key::open(&buffer[..count as usize], password.ok_or(Error::PasswordRequired)?) {
                Ok(value) => value,
                Err(office::Error::WrongPassword) => return Err(Error::WrongPassword),
                Err(_) if count < table_size => return Ok(None),
                Err(error) => return Err(Error::Encryption(error.to_string())),
            };
            key.decrypt_blocks(head, CLEAR_HEADER).map_err(|error| Error::Encryption(error.to_string()))?;
            Some((key, clear))
        } else {
            None
        };
        let Some((count, lengths)) = Self::modern_directory(head, length)? else {
            return Ok(None);
        };
        let mut word = file.read(id).map_err(|e| Error::Container(e.to_string()))?;
        let mut table = file.read(table_id).map_err(|e| Error::Container(e.to_string()))?;
        if let Some((key, clear)) = key {
            key.decrypt_blocks(&mut word, CLEAR_HEADER).map_err(|error| Error::Encryption(error.to_string()))?;
            key.decrypt_blocks(&mut table, clear).map_err(|error| Error::Encryption(error.to_string()))?;
        }
        Ok(Some(Self { word, table, count, lengths, core: super::metadata::core(&file), contiguous: None }))
    }

    fn modern_directory(head: &[u8], length: u64) -> Result<Option<(usize, [usize; 7])>> {
        let Some(lengths) = Self::sizes(head, length)? else {
            return Ok(None);
        };
        let count = usize::from(short(head, 152)?);
        let minimum = match short(head, 2)? {
            193 | 194 => 93,
            217 => 108,
            257 => 136,
            268 => 164,
            274 => 183,
            _ => return Ok(None),
        };
        if !(minimum..=183).contains(&count) {
            return Ok(None);
        }
        window(head, FIB_DIRECTORY, count * 8)?;
        Ok(Some((count, lengths)))
    }

    fn plain_word6(file: &CompoundFile<'_>, id: usize, head: &[u8], file_len: u64) -> Result<Option<Self>> {
        // Word 6 and Word 95 can store one continuous main story directly in
        // WordDocument. Later versions describe text with an external piece table.
        let flags = short(head, 10)?;
        if head.len() < 0x58 + 34 * 8 || flags & PASSWORD != 0 || file.has_stream("Data") {
            return Ok(None);
        }
        let body = long(head, 0x34)?;
        let headers = long(head, 0x3c)?;
        let units = body.checked_add(headers).ok_or_else(|| Error::Limit("Word 6/95 story length overflow".into()))?;
        if units as u64 > MAX_UNITS || units as u64 > file_len {
            return Err(Error::Limit("Word 6/95 text exceeds its character budget".into()));
        }
        if [0x38, 0x40, 0x44, 0x48, 0x4c, 0x50].into_iter().any(|at| long(head, at).is_ok_and(|len| len != 0)) {
            return Ok(None);
        }
        let code = short(head, 0x14)?;
        let mac = code == 256;
        let wide = flags & 0x1000 != 0;
        let fast_saved = flags & 0x04 != 0;
        if !matches!(code, 0 | 256 | 1252) {
            return Ok(None);
        }
        // Paragraph height, printer, and page-cache records are advisory.
        // Their offsets must still fit in WordDocument.
        for i in 0..34 {
            let at = 0x58 + i * 8;
            let size = long(head, at + 4)?;
            if size == 0 {
                continue;
            }
            if !matches!(i, 0 | 1 | 6 | 8 | 11..=13 | 15..=17 | 21..=24 | 27..=33) {
                return Ok(None);
            }
            let offset = long(head, at)?;
            if (offset as u64).saturating_add(size as u64) > file_len {
                return Err(Error::Malformed("Word 6/95 FIB record extends past WordDocument".into()));
            }
        }
        let start = long(head, 0x18)?;
        let limit = long(head, 0x1c)?;
        let bytes = units * if wide { 2 } else { 1 };
        let end = if fast_saved {
            start
        } else {
            start
                .checked_add(bytes)
                .filter(|&end| end <= limit && end as u64 <= file_len)
                .ok_or_else(|| Error::Malformed("Word 6/95 text extends past WordDocument".into()))?
        };
        let word = file.read(id).map_err(|e| Error::Container(e.to_string()))?;
        let mut lengths = [0; 7];
        lengths[0] = body;
        lengths[2] = headers;
        let source = Self {
            word,
            table: Vec::new(),
            count: 34,
            lengths,
            core: super::metadata::core(file),
            contiguous: Some(Contiguous { wide, start, end, page: if mac { 10000 } else { 1252 }, fast_saved }),
        };
        let commands = source.record(24)?;
        if !matches!(commands, [] | [0xff, 0x40]) {
            return Ok(None);
        }
        Ok(Some(source))
    }

    pub fn legacy(&self) -> bool {
        self.contiguous.is_some()
    }

    pub fn legacy_string_page(&self) -> Option<u16> {
        let default = self.contiguous?.page;
        match short(self.word(), 0x16).ok()? {
            0 => Some(default),
            256 => Some(10000),
            page @ 1250..=1258 => Some(page),
            _ => None,
        }
    }

    pub fn word(&self) -> &[u8] {
        &self.word
    }

    fn sizes(header: &[u8], length: u64) -> Result<Option<[usize; 7]>> {
        if short(header, 2)? < 193 || short(header, 32)? != 14 || short(header, 62)? != 22 {
            return Ok(None);
        }
        let mut lengths = [0; 7];
        let mut total = 0u64;
        for (dest, at) in lengths.iter_mut().zip([76, 80, 84, 92, 96, 100, 104]) {
            *dest = long(header, at)?;
            total += *dest as u64;
        }
        let limit = MAX_UNITS.min(length.saturating_mul(2));
        if total > limit {
            return Err(Error::Limit(format!("document repeats text beyond its character budget ({total} > {limit})")));
        }
        Ok(Some(lengths))
    }

    pub fn record(&self, id: usize) -> Result<&[u8]> {
        if id >= self.count {
            return Ok(&[]);
        }
        let at = (if self.legacy() { 0x58 } else { FIB_DIRECTORY }) + id * 8;
        let n = long(&self.word, at + 4)?;
        if n == 0 {
            return Ok(&[]);
        }
        let store = if self.legacy() { &self.word } else { &self.table };
        window(store, long(&self.word, at)?, n)
    }

    /// Inspect a short tail past a variable-size table record only when it
    /// fits before every other directory entry. Old writers sometimes report
    /// the size before updating the final variable-length style record.
    pub fn record_tail(&self, id: usize, cap: usize) -> Option<&[u8]> {
        if self.legacy() || id >= self.count {
            return None;
        }
        let at = FIB_DIRECTORY + id * 8;
        let start = long(&self.word, at).ok()?;
        let end = start.checked_add(long(&self.word, at + 4).ok()?)?;
        let mut limit = self.table.len().min(end.saturating_add(cap));
        for other in 0..self.count {
            if other == id {
                continue;
            }
            let at = FIB_DIRECTORY + other * 8;
            let length = long(&self.word, at + 4).ok()?;
            let position = long(&self.word, at).ok()?;
            if length == 0 {
                continue;
            }
            if position > start {
                limit = limit.min(position);
            } else if position.checked_add(length)? > end {
                return None;
            }
        }
        self.table.get(start..limit)
    }

    pub fn table_suffix(&self, id: usize) -> Result<&[u8]> {
        if id >= self.count || self.legacy() {
            return Ok(&[]);
        }
        let entry = FIB_DIRECTORY + 8 * id;
        let at = long(&self.word, entry)?;
        self.table.get(at..).ok_or_else(|| Error::Malformed("Word table points past its stream".into()))
    }

    pub fn pieces(&self) -> Result<Option<Pieces<'_>>> {
        if let Some(legacy) = self.contiguous.filter(|legacy| !legacy.fast_saved) {
            return Ok(Some(Pieces::Contiguous { data: &self.word[legacy.start..legacy.end], legacy }));
        }
        let mut clx = self.record(33)?;
        let mut properties = Vec::new();
        while clx.first() == Some(&1) {
            if properties.len() == 32_768 {
                return Err(Error::Limit("Too many Word piece property records".into()));
            }
            let len = usize::from(short(clx, 1)?);
            properties.push(window(clx, 3, len)?);
            clx = clx.get(3 + len..).ok_or_else(|| Error::Malformed("Truncated Word piece properties".into()))?;
        }
        if clx.first() != Some(&2) {
            return Ok(None);
        }
        let len = long(clx, 1)?;
        let Some(data_len) = len.checked_sub(4).filter(|n| n.is_multiple_of(12)) else {
            return Ok(None);
        };
        let entries = data_len / 12;
        if entries > 1_000_000 {
            return Err(Error::Limit("Too many Word text pieces".into()));
        }
        let raw = window(clx, 5, len)?;
        let (positions, descriptors) = raw.split_at(4 * (entries + 1));
        let mut end = 0;
        if long(positions, 0)? != 0 {
            return Ok(None);
        }
        for (index, item) in descriptors.as_chunks::<8>().0.iter().enumerate() {
            let prm = short(item, 6)?;
            if overlay(prm, &properties, self.legacy()).is_none() {
                return Ok(None);
            }
            let next = long(positions, (index + 1) * 4)?;
            if next <= end {
                return Ok(None);
            }
            end = next;
        }
        if end < self.lengths.iter().sum() {
            return Ok(None);
        }
        Ok(Some(Pieces::Indexed { word: &self.word, positions, descriptors, properties, legacy: self.contiguous }))
    }
}

/// Borrow the two parallel arrays. Even a document with a million pieces
/// needs no secondary vector of decoded descriptors.
#[derive(Clone, Copy)]
pub(super) struct Contiguous {
    wide: bool,
    start: usize,
    end: usize,
    page: u16,
    fast_saved: bool,
}
pub(super) enum Pieces<'a> {
    Indexed { word: &'a [u8], positions: &'a [u8], descriptors: &'a [u8], properties: Vec<&'a [u8]>, legacy: Option<Contiguous> },
    Contiguous { data: &'a [u8], legacy: Contiguous },
}

#[derive(Clone, Copy, Default)]
pub(super) struct PieceAttrs<'a> {
    pub key: u16,
    pub page: Option<u16>,
    pub overlay: Overlay<'a>,
}

#[derive(Clone, Copy, Default)]
pub(super) enum Overlay<'a> {
    #[default]
    None,
    Single([u8; 3]),
    LegacySingle([u8; 2]),
    Group(&'a [u8]),
}

impl Overlay<'_> {
    pub fn bytes(&self) -> &[u8] {
        match self {
            Self::None => &[],
            Self::Single(bytes) => bytes,
            Self::LegacySingle(bytes) => bytes,
            Self::Group(bytes) => bytes,
        }
    }
}

fn overlay<'a>(prm: u16, groups: &[&'a [u8]], legacy: bool) -> Option<Overlay<'a>> {
    if prm == 0 {
        return Some(Overlay::None);
    }
    if prm & 1 != 0 {
        let bytes = *groups.get(usize::from(prm >> 1))?;
        return (bytes.len() <= 16_384).then_some(Overlay::Group(bytes));
    }
    if legacy {
        let opcode = ((prm >> 1) & 0x7f) as u8;
        return matches!(opcode, 0x05 | 0x08 | 0x18 | 0x19 | 0x55 | 0x56 | 0x5a | 0x5b | 0x5e | 0x62)
            .then_some(Overlay::LegacySingle([opcode, (prm >> 8) as u8]));
    }
    // MS-DOC Prm0 stores an index into the fixed one-byte SPRM table.
    let code: u16 = match (prm >> 1) & 0x7f {
        0x05 => 0x2461,
        0x07 => 0x2405,
        0x08 => 0x2406,
        0x09 => 0x2407,
        0x0c => 0x260a,
        0x0e => 0x240c,
        0x18 => 0x2416,
        0x19 => 0x2417,
        0x1d => 0x261b,
        0x2c => 0x242a,
        0x4d => 0x2a0c,
        0x55..=0x57 | 0x5a..=0x5c => 0x0800 | (((prm >> 1) & 0x7f) - 0x20),
        0x5e => 0x2a3e,
        0x62 => 0x2a42,
        0x68 => 0x2a48,
        0x75 => 0x0855,
        0x78 => 0x2640,
        _ => return None,
    };
    let [lo, hi] = code.to_le_bytes();
    Some(Overlay::Single([lo, hi, (prm >> 8) as u8]))
}

/// A run within an already bounded stream. The byte position in the file
/// differs from the slice offset for contiguous Word 6 and 95 documents.
struct TextRun<'a> {
    data: &'a [u8],
    file_base: usize,
    wide: bool,
    attrs: PieceAttrs<'a>,
}

impl<'a> TextRun<'a> {
    fn read(
        &self,
        first: usize,
        units: usize,
        count: usize,
        emit: &mut impl FnMut(usize, usize, u16, PieceAttrs<'a>) -> Result<bool>,
    ) -> Result<bool> {
        let width = if self.wide { 2 } else { 1 };
        let bad_range = || Error::Malformed("Word text range exceeds address space".into());
        let offset = units.checked_mul(width).ok_or_else(bad_range)?;
        let bytes = window(self.data, offset, count.checked_mul(width).ok_or_else(bad_range)?)?;
        let address = self.file_base.checked_add(offset).ok_or_else(bad_range)?;
        address.checked_add(bytes.len()).ok_or_else(bad_range)?;
        if self.wide {
            for (i, pair) in bytes.as_chunks::<2>().0.iter().enumerate() {
                if !emit(first + i, address + i * 2, u16::from_le_bytes(*pair), self.attrs)? {
                    return Ok(false);
                }
            }
        } else {
            for (i, &byte) in bytes.iter().enumerate() {
                let unit = if self.attrs.page.is_some() { u16::from(byte) } else { cp1252(byte) as u16 };
                if !emit(first + i, address + i, unit, self.attrs)? {
                    return Ok(false);
                }
            }
        }
        Ok(true)
    }
}

impl<'a> Pieces<'a> {
    pub(super) fn overlay_at(&self, cp: usize) -> Option<Overlay<'a>> {
        let Self::Indexed { positions, descriptors, properties, legacy, .. } = self else {
            return Some(Overlay::None);
        };
        let boundaries = positions.as_chunks::<4>().0;
        let index = boundaries.partition_point(|&boundary| u32::from_le_bytes(boundary) as usize <= cp).checked_sub(1)?;
        let key = short(descriptors, index * 8 + 6).ok()?;
        overlay(key, properties, legacy.is_some())
    }

    /// A false return stops decoding immediately. The caller has found a
    /// record that requires another reader, so the remaining text is unused.
    pub fn visit(&self, span: Range<usize>, mut emit: impl FnMut(usize, usize, u16, PieceAttrs<'a>) -> Result<bool>) -> Result<()> {
        if span.is_empty() {
            return Ok(());
        }
        let (word, positions, descriptors, properties, legacy) = match self {
            Self::Indexed { word, positions, descriptors, properties, legacy } => (*word, *positions, *descriptors, properties, *legacy),
            Self::Contiguous { data, legacy } => {
                let attrs = PieceAttrs { page: (!legacy.wide).then_some(legacy.page), ..Default::default() };
                let run = TextRun { data, file_base: legacy.start, wide: legacy.wide, attrs };
                return run.read(span.start, span.start, span.len(), &mut emit).map(|_| ());
            }
        };
        // Source::pieces validates strictly increasing boundaries and one
        // more boundary than descriptor. Skip pieces ending before the span.
        let bounds = positions.as_chunks::<4>().0;
        let first_piece = bounds[1..].partition_point(|&end| u32::from_le_bytes(end) as usize <= span.start);
        for i in first_piece..descriptors.len() / 8 {
            let start = long(positions, 4 * i)?;
            if start >= span.end {
                break;
            }
            let stop = long(positions, 4 * (i + 1))?.min(span.end);
            let first = span.start.max(start);
            let address = long(descriptors, 8 * i + 2)?;
            let (base, single) = match legacy {
                Some(legacy) => (address, !legacy.wide),
                None => {
                    let compressed = address & (1 << 30) != 0;
                    ((address & 0x3fff_ffff) >> usize::from(compressed), compressed)
                }
            };
            let data = word.get(base..).ok_or_else(|| Error::Malformed("Invalid Word piece offset".into()))?;
            let key = short(descriptors, 8 * i + 6)?;
            let overlay =
                overlay(key, properties, legacy.is_some()).ok_or_else(|| Error::Malformed("Invalid Word piece property reference".into()))?;
            let attrs = PieceAttrs { key, page: legacy.filter(|_| single).map(|file| file.page), overlay };
            let run = TextRun { data, file_base: base, wide: !single, attrs };
            if !run.read(first, first - start, stop - first, &mut emit)? {
                break;
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests;
