//! BIFF8 values for mail merge. Workbook directories provide page offsets,
//! and each record owns a bounded view of the stream. Ignore drawing records
//! and executable formula bodies, reading only their saved results.
use super::{Content, Pick, SparseRows, number, resolve};
use compound::CompoundFile;

const BAD: &str = "Invalid or truncated Excel workbook";
const MAX_STREAM: u64 = 128 << 20;
const CONTINUE: u16 = 0x003c;
type Result<T> = std::result::Result<T, String>;

fn container(bytes: &[u8]) -> Result<(CompoundFile<'_>, &'static str)> {
    if !compound::sniff(bytes) {
        return Err("Select an Excel or OpenDocument workbook".into());
    }
    let book = CompoundFile::open(bytes).map_err(|e| e.to_string())?;
    for path in ["/Workbook", "/Book"] {
        if book.has_stream(path) {
            return Ok((book, path));
        }
    }
    Err("Missing Excel Workbook stream".into())
}

pub(super) fn contains_book(bytes: &[u8]) -> bool {
    container(bytes).is_ok()
}

fn at<const N: usize>(data: &[u8], i: usize) -> Result<[u8; N]> {
    data.get(i..).and_then(|s| s.first_chunk()).copied().ok_or_else(|| BAD.into())
}
fn short(data: &[u8], i: usize) -> Result<u16> {
    Ok(u16::from_le_bytes(at(data, i)?))
}
fn long(data: &[u8], i: usize) -> Result<u32> {
    Ok(u32::from_le_bytes(at(data, i)?))
}

struct Stream<'a>(&'a [u8]);
impl<'a> Stream<'a> {
    fn record(&mut self) -> Result<(u16, &'a [u8])> {
        let tag = short(self.0, 0)?;
        let size = short(self.0, 2)? as usize;
        let (payload, tail) = self.0[4..].split_at_checked(size).ok_or(BAD)?;
        self.0 = tail;
        Ok((tag, payload))
    }
    fn begin(&mut self) -> Result<u16> {
        let (tag, data) = self.record()?;
        if tag != 0x0809 || short(data, 0)? != 0x0600 {
            return Err("Expected an Excel 97–2003 worksheet".into());
        }
        short(data, 2)
    }
}

// A continued string switches character width only if the record boundary
// splits its character array. Runs and phonetic data use raw continuation.
struct Text<'a, 'b> {
    block: &'a [u8],
    stream: &'b mut Stream<'a>,
}
#[derive(Clone, Copy)]
enum CharacterWidth {
    Compressed,
    Utf16,
}

impl CharacterWidth {
    fn from_flags(flags: u8) -> Self {
        if flags & 1 == 0 { Self::Compressed } else { Self::Utf16 }
    }

    fn stride(self) -> usize {
        match self {
            Self::Compressed => 1,
            Self::Utf16 => 2,
        }
    }

    fn append(self, units: &[u8], output: &mut Vec<u16>) {
        match self {
            Self::Compressed => output.extend(units.iter().copied().map(u16::from)),
            Self::Utf16 => output.extend(units.as_chunks::<2>().0.iter().copied().map(u16::from_le_bytes)),
        }
    }
}

impl Text<'_, '_> {
    fn more(&mut self) -> Result<()> {
        let (tag, payload) = self.stream.record()?;
        if tag != CONTINUE || payload.is_empty() {
            return Err(BAD.into());
        }
        self.block = payload;
        Ok(())
    }
    fn byte(&mut self) -> Result<u8> {
        if self.block.is_empty() {
            self.more()?;
        }
        let (&ch, rest) = self.block.split_first().ok_or(BAD)?;
        self.block = rest;
        Ok(ch)
    }
    fn word(&mut self) -> Result<u16> {
        Ok(u16::from_le_bytes([self.byte()?, self.byte()?]))
    }
    fn skip(&mut self, mut n: usize) -> Result<()> {
        while n > 0 {
            if self.block.is_empty() {
                self.more()?;
            }
            let amount = n.min(self.block.len());
            self.block = &self.block[amount..];
            n -= amount;
        }
        Ok(())
    }
    fn string(&mut self) -> Result<String> {
        let count = self.word()? as usize;
        self.value(count)
    }
    fn value(&mut self, count: usize) -> Result<String> {
        let flags = self.byte()?;
        let runs = if flags & 8 != 0 { self.word()? as usize } else { 0 };
        let extra = if flags & 4 != 0 { u32::from_le_bytes([self.byte()?, self.byte()?, self.byte()?, self.byte()?]) as usize } else { 0 };
        let mut width = CharacterWidth::from_flags(flags);
        let mut utf16 = Vec::with_capacity(count.min(self.block.len()));
        while utf16.len() < count {
            if self.block.is_empty() {
                self.more()?;
                width = CharacterWidth::from_flags(self.byte()?);
            }
            let stride = width.stride();
            let units = (self.block.len() / stride).min(count - utf16.len());
            if units == 0 {
                return Err(BAD.into());
            }
            let (data, remaining) = self.block.split_at(units * stride);
            width.append(data, &mut utf16);
            self.block = remaining;
        }
        self.skip(runs * 4)?;
        self.skip(extra)?;
        Ok(String::from_utf16_lossy(&utf16))
    }
}

fn shared(text: &mut Text<'_, '_>) -> Result<Vec<String>> {
    let mut pool = Vec::new();
    let n = long(text.block, 4)?;
    if n > 2_000_000 {
        return Err("Too many Excel shared strings".into());
    }
    text.skip(8)?;
    let mut room = super::MAX_OUTPUT_TEXT_BYTES;
    for _ in 0..n {
        let entry = text.string()?;
        room = room.checked_sub(entry.len()).ok_or("Excel shared string budget exceeded")?;
        pool.push(entry);
    }
    Ok(pool)
}

pub(super) fn compact(raw: u32) -> String {
    let n = if raw & 2 != 0 { f64::from((raw as i32) >> 2) } else { f64::from_bits(u64::from(raw & !3) << 32) };
    number(if raw & 1 != 0 { n / 100. } else { n })
}

pub(super) fn special(value: u8, error: bool) -> String {
    if !error {
        return if value == 0 { "FALSE" } else { "TRUE" }.to_owned();
    }
    match value {
        0 => "#NULL!",
        7 => "#DIV/0!",
        15 => "#VALUE!",
        23 => "#REF!",
        29 => "#NAME?",
        36 => "#NUM!",
        42 => "#N/A",
        43 => "#GETTING_DATA",
        _ => "#VALUE!",
    }
    .to_owned()
}

#[derive(Clone, Copy)]
enum FormulaResult {
    None,
    AwaitingString { row: u32, column: u32 },
}

enum SheetRecords {
    Cells(FormulaResult),
    Substream { depth: usize, saved: FormulaResult },
}

impl SheetRecords {
    fn enter_substream(&mut self) {
        match self {
            Self::Cells(saved) => *self = Self::Substream { depth: 1, saved: *saved },
            Self::Substream { depth, .. } => *depth += 1,
        }
    }

    /// A worksheet EOF ends the scan, while a nested EOF resumes its parent.
    fn leave_substream(&mut self) -> bool {
        match self {
            Self::Cells(_) => true,
            Self::Substream { depth: 1, saved } => {
                *self = Self::Cells(*saved);
                false
            }
            Self::Substream { depth, .. } => {
                *depth -= 1;
                false
            }
        }
    }
}

fn sheet(data: &[u8], pool: &[String]) -> Result<crate::sheet::NumberedRows> {
    let mut input = Stream(data);
    if input.begin()? != 0x10 {
        return Err(BAD.into());
    }
    let mut rows = SparseRows::default();
    let mut state = SheetRecords::Cells(FormulaResult::None);
    let mut count = 0usize;
    loop {
        let (kind, body) = input.record()?;
        match kind {
            0x0809 => {
                state.enter_substream();
                continue;
            }
            0x000a => {
                if state.leave_substream() {
                    break;
                }
                continue;
            }
            _ => {}
        }
        let SheetRecords::Cells(formula) = &mut state else { continue };
        match kind {
            0x0207 => {
                if let FormulaResult::AwaitingString { row, column } = std::mem::replace(formula, FormulaResult::None) {
                    let value = Text { block: body, stream: &mut input }.string()?;
                    rows.push(row, column, || value)?;
                }
                continue;
            }
            0x0203 | 0x027e | 0x00bd | 0x00fd | 0x0204 | 0x00d6 | 0x0205 | 0x0006 => {}
            _ => continue,
        }
        count += 1;
        if count > 4_000_000 {
            return Err("Excel cell record limit exceeded".to_string());
        }
        let r = u32::from(short(body, 0)?);
        let c = u32::from(short(body, 2)?);
        if c > 255 {
            return Err(BAD.into());
        }
        *formula = FormulaResult::None;
        let value = match kind {
            0x00fd => {
                let s = pool.get(long(body, 6)? as usize).ok_or(BAD)?;
                rows.push(r, c, || s.clone())?;
                continue;
            }
            0x0203 => number(f64::from_le_bytes(at(body, 6)?)),
            0x027e => compact(long(body, 6)?),
            0x00bd => {
                let end = body.len().checked_sub(2).ok_or(BAD)?;
                let last = u32::from(short(body, end)?);
                if !(c..=255).contains(&last) || end != 4 + 6 * (last - c + 1) as usize {
                    return Err(BAD.into());
                }
                for col in c..=last {
                    let encoded = long(body, 6 + 6 * (col - c) as usize)?;
                    rows.push(r, col, || compact(encoded))?;
                }
                continue;
            }
            0x0204 | 0x00d6 => Text { block: body.get(6..).ok_or(BAD)?, stream: &mut input }.string()?,
            0x0205 => {
                let [value, error] = at(body, 6)?;
                special(value, error != 0)
            }
            0x0006 => {
                let result: [u8; 8] = at(body, 6)?;
                if result[6..] != [255, 255] {
                    number(f64::from_le_bytes(result))
                } else {
                    match result[0] {
                        0 => {
                            *formula = FormulaResult::AwaitingString { row: r, column: c };
                            continue;
                        }
                        1 | 2 => special(result[2], result[0] == 2),
                        _ => continue,
                    }
                }
            }
            _ => return Err(BAD.into()),
        };
        rows.push(r, c, || value)?;
    }
    Ok(rows.data)
}

pub(super) fn read(bytes: &[u8], pick: Option<Pick<'_>>) -> Result<Content> {
    let (container, path) = container(bytes)?;
    let buffer = container.read_path_capped(path, MAX_STREAM).map_err(|e| e.to_string())?;
    let mut records = Stream(&buffer);
    if records.begin()? != 5 {
        return Err(BAD.into());
    }
    let mut tabs = Vec::new();
    let mut offsets = Vec::new();
    let mut pool = None;
    loop {
        let (id, fields) = records.record()?;
        match id {
            0x0a => break,
            0x2f => return Err("Password-protected XLS files cannot supply recipients".into()),
            0x85 => {
                if *fields.get(5).ok_or(BAD)? != 0 {
                    continue;
                }
                if tabs.len() >= 16384 {
                    return Err("Too many Excel worksheets".into());
                }
                let offset = long(fields, 0)? as usize;
                let len = *fields.get(6).ok_or(BAD)? as usize;
                let label = Text { block: &fields[7..], stream: &mut records }.value(len)?;
                if !buffer.get(offset..).is_some_and(|d| short(d, 2).is_ok() && short(d, 6) == Ok(0x10)) {
                    continue;
                }
                tabs.push(label);
                offsets.push(offset);
            }
            0xfc if pick.is_some() => {
                if pool.is_some() {
                    return Err(BAD.into());
                }
                pool = Some(shared(&mut Text { block: fields, stream: &mut records })?);
            }
            _ => {}
        }
    }
    if tabs.is_empty() {
        return Err("No Excel worksheets found".to_owned());
    }
    let rows = match pick {
        Some(key) => sheet(&buffer[offsets[resolve(&tabs, key)?]..], pool.as_deref().unwrap_or_default())?,
        None => Default::default(),
    };
    Ok((tabs, rows))
}

#[cfg(any(test, feature = "test-support"))]
mod fixtures {
    use super::*;

    fn record(data: &mut Vec<u8>, tag: u16, body: &[u8]) -> Result<()> {
        let len = u16::try_from(body.len()).map_err(|_| BAD)?;
        data.extend(tag.to_le_bytes());
        data.extend(len.to_le_bytes());
        data.extend(body);
        Ok(())
    }
    fn start(kind: u16) -> Result<Vec<u8>> {
        let mut data = vec![];
        let head: Vec<_> = [0x0600, kind, 0x0dbb, 1997, 0x41, 0, 6, 0].into_iter().flat_map(u16::to_le_bytes).collect();
        record(&mut data, 0x0809, &head)?;
        Ok(data)
    }
    fn encode(value: &str) -> Vec<u8> {
        value.encode_utf16().flat_map(u16::to_le_bytes).collect()
    }

    #[doc(hidden)]
    pub fn xls_fixture(sheets: &[(&str, Vec<Vec<String>>)]) -> Result<Vec<u8>> {
        let mut catalog = start(5)?;
        let mut parts = vec![];
        for (name, rows) in sheets {
            let label = encode(name);
            let mut directory = vec![0; 6];
            directory.push(u8::try_from(label.len() / 2).map_err(|_| BAD)?);
            directory.push(1);
            directory.extend(label);
            let offset = catalog.len() + 4;
            record(&mut catalog, 0x85, &directory)?;
            let mut page = start(16)?;
            for (r, line) in rows.iter().enumerate() {
                for (c, value) in line.iter().enumerate() {
                    if c > 255 || r > 65535 {
                        return Err(BAD.into());
                    }
                    let text = encode(value);
                    if text.len() / 2 > 32767 {
                        return Err(BAD.into());
                    }
                    let mut field = Vec::new();
                    for word in [r as u16, c as u16, 0, (text.len() / 2) as u16] {
                        field.extend(word.to_le_bytes());
                    }
                    field.push(1);
                    let mut chunks = text.chunks(8000);
                    if let Some(head) = chunks.next() {
                        field.extend(head);
                    }
                    record(&mut page, 0x0204, &field)?;
                    for chunk in chunks {
                        field.clear();
                        field.push(1);
                        field.extend(chunk);
                        record(&mut page, CONTINUE, &field)?;
                    }
                }
            }
            record(&mut page, 10, &[])?;
            parts.push((offset, page));
        }
        record(&mut catalog, 10, &[])?;
        for (index, body) in parts {
            let start = u32::try_from(catalog.len()).map_err(|_| BAD)?;
            catalog[index..index + 4].copy_from_slice(&start.to_le_bytes());
            catalog.extend(body);
        }
        compound::write_streams(compound::Version::V3, &[("/Workbook", &catalog)]).map_err(|e| e.to_string())
    }

    #[test]
    fn read_multilingual_pages_and_continued_labels() {
        let long = "🌊月".repeat(4600);
        let bytes = xls_fixture(&[("People", vec![vec!["Name".into(), "Place".into()]]), ("データ", vec![vec![long.clone()]])]).unwrap();
        assert_eq!(super::super::detect(&bytes), Some(super::super::Kind::Xls));
        assert_eq!(super::super::sheet_names(&bytes).unwrap(), ["People", "データ"]);
        assert_eq!(read(&bytes, Some(Pick::Name("people"))).unwrap().1.into_values().collect::<Vec<_>>(), [["Name", "Place"]]);
        assert_eq!(read(&bytes, Some(Pick::Index(1))).unwrap().1.into_values().collect::<Vec<_>>(), [[long]]);
        assert!(read(&bytes, Some(Pick::Index(2))).is_err());
    }

    #[test]
    fn excel_numbers_errors_and_formula_caches() {
        let mut page = start(16).unwrap();
        for (col, tag, raw) in [
            (0, 0x0203, (-3.5f64).to_le_bytes().to_vec()),
            (1, 0x027e, ((459u32 << 2) | 3).to_le_bytes().to_vec()),
            (2, 0x0205, vec![7, 1]),
            (3, 0x0205, vec![1, 0]),
            (4, 0x0006, vec![0, 0, 0, 0, 0, 0, 255, 255]),
            (5, 0x00fd, 0u32.to_le_bytes().to_vec()),
            (6, 0x0006, 5.25f64.to_le_bytes().to_vec()),
            (7, 0x00bd, vec![6, 0, 0, 0, 0, 0, 10, 0, 0, 0, 8, 0]),
        ] {
            let mut cell = vec![0, 0, col, 0, 0, 0];
            cell.extend(raw);
            record(&mut page, tag, &cell).unwrap();
            if col == 4 {
                record(&mut page, 0x0207, b"\x02\0\0OK").unwrap();
            }
        }
        record(&mut page, 10, &[]).unwrap();
        assert_eq!(
            sheet(&page, &["shared".into()]).unwrap().into_values().collect::<Vec<_>>(),
            [["-3.5", "4.59", "#DIV/0!", "TRUE", "OK", "shared", "5.25", "1", "2"]]
        );
        assert!(sheet(&page, &[]).is_err());
        for end in 0..page.len() {
            assert!(sheet(&page[..end], &["test".into()]).is_err());
        }
    }

    #[test]
    fn shared_strings_may_switch_width_at_a_continue_boundary() {
        let mut tail = vec![];
        record(&mut tail, CONTINUE, &[1, 0x2d, 0x4e, 1, 0, 0, b'Z']).unwrap();
        let mut input = Stream(&tail);
        let mut text = Text { block: b"\x02\0\0\0\x02\0\0\0\x02\0\0A", stream: &mut input };
        assert_eq!(shared(&mut text).unwrap(), ["A中", "Z"]);
    }
}
#[cfg(feature = "test-support")]
pub use fixtures::xls_fixture;
