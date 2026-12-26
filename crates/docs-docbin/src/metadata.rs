//! Read the document properties from the OLE property set stream.
//! Each property's value is confined to its own offset range.

use skaf_docs_compound::CompoundFile;
use skaf_docs_model::{CoreProps, encoding};

// MS-OLEPS SummaryInformation FMTID. GUID integers use little-endian
// storage for the first three fields. The last eight bytes keep wire order.
fn summary_fmtid() -> [u8; 16] {
    let mut id = [0; 16];
    id[..4].copy_from_slice(&0xf29f85e0_u32.to_le_bytes());
    id[4..6].copy_from_slice(&0x4ff9_u16.to_le_bytes());
    id[6..8].copy_from_slice(&0x1068_u16.to_le_bytes());
    id[8..].copy_from_slice(&0xab91_08002b27b3d9_u64.to_be_bytes());
    id
}

pub(crate) fn core(file: &CompoundFile<'_>) -> CoreProps {
    file.read_path_capped("\u{5}SummaryInformation", 2 << 20).ok().and_then(|bytes| read(&bytes)).unwrap_or_default()
}

fn number(bytes: &[u8], at: usize) -> Option<usize> {
    Some(u32::from_le_bytes(bytes.get(at..)?.first_chunk().copied()?) as usize)
}

fn read(bytes: &[u8]) -> Option<CoreProps> {
    let signature = bytes.first_chunk::<4>()?;
    if signature[0..2] != [0xfe, 0xff] || u16::from_le_bytes([signature[2], signature[3]]) > 1 || number(bytes, 24)? == 0 {
        return None;
    }
    if bytes.get(28..44)? != summary_fmtid() {
        return None;
    }
    let offset = number(bytes, 44)?;
    if offset < 48 || !offset.is_multiple_of(4) {
        return None;
    }
    let rest = bytes.get(offset..)?;
    let set = rest.get(..number(rest, 0)?)?;
    let count = number(set, 4)?;
    if count > 4096 {
        return None;
    }
    let end = 8 + count * 8;
    let directory = set.get(8..end)?.as_chunks::<8>().0;
    let mut offsets = directory
        .iter()
        .filter_map(|row| {
            let id = number(row, 0)?;
            let start = number(row, 4)?;
            Some((start, id))
        })
        .collect::<Vec<_>>();
    offsets.sort_unstable();
    let mut values = [None; 14];
    for (index, &(start, id)) in offsets.iter().enumerate() {
        if start < end || !start.is_multiple_of(4) || id >= values.len() {
            continue;
        }
        let end = offsets.get(index + 1).map_or(set.len(), |(start, _)| *start);
        if let Some(bytes) = set.get(start..end.min(set.len())).filter(|value| value.len() >= 4) {
            values[id].get_or_insert(bytes);
        }
    }
    let page = values[1]
        .and_then(|value| {
            if !matches!(number(value, 0), Some(2 | 3)) {
                return None;
            }
            Some(u16::from_le_bytes(value.get(4..)?.first_chunk().copied()?))
        })
        .unwrap_or(1252);
    let string = |id: usize| values[id].and_then(|value| decode(value, page)).unwrap_or_default();
    let time = |id: usize| values[id].and_then(timestamp).unwrap_or_default();
    Some(CoreProps {
        title: string(2),
        subject: string(3),
        creator: string(4),
        keywords: string(5),
        description: string(6),
        last_modified_by: string(8),
        revision: string(9).parse().unwrap_or_default(),
        created: time(12),
        modified: time(13),
        ..Default::default()
    })
}

fn decode(bytes: &[u8], page: u16) -> Option<String> {
    let kind = number(bytes, 0)?;
    let count = number(bytes, 4)?;
    let size = match kind {
        30 => count,
        31 => count.checked_mul(2)?,
        _ => return None,
    };
    if size > 65536 {
        return None;
    }
    let raw = bytes.get(8..8 + size)?;
    if kind == 31 || page == 1200 {
        let (chunks, remainder) = raw.as_chunks::<2>();
        if !remainder.is_empty() {
            return None;
        }
        let utf16 = chunks.iter().copied().map(u16::from_le_bytes).take_while(|value| *value != 0);
        return Some(char::decode_utf16(utf16).map(|c| c.unwrap_or(char::REPLACEMENT_CHARACTER)).collect());
    }
    let end = raw.iter().position(|&byte| byte == 0).unwrap_or(raw.len());
    if page == 65001 {
        Some(String::from_utf8_lossy(&raw[..end]).into_owned())
    } else if encoding::SINGLE_BYTE_CODE_PAGES.contains(&page) {
        Some(raw[..end].iter().map(|&byte| encoding::windows_byte(page, byte)).collect())
    } else {
        None
    }
}

fn timestamp(bytes: &[u8]) -> Option<String> {
    if number(bytes, 0)? != 64 {
        return None;
    }
    const UNIX_EPOCH: u64 = 116_444_736_000_000_000;
    let unix_ticks = u64::from_le_bytes(bytes.get(4..)?.first_chunk().copied()?).checked_sub(UNIX_EPOCH)?;
    let seconds = unix_ticks / 10_000_000;
    let days = seconds / 86_400;
    // Leap rules repeat every 400 years. Count from the start of 1601,
    // then skip complete cycles so century dates and very large ticks
    // don't turn calendar conversion into an unbounded loop.
    let days = days + 134_774;
    let mut year = 1601 + 400 * (days / 146_097);
    let mut within = days % 146_097;
    let leap = |year: u64| year.is_multiple_of(4) && (!year.is_multiple_of(100) || year.is_multiple_of(400));
    loop {
        let length = 365 + u64::from(leap(year));
        if within < length {
            break;
        }
        within -= length;
        year += 1;
    }
    let feb = if leap(year) { 29 } else { 28 };
    for (month, length) in [31, feb, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31].into_iter().enumerate() {
        if within < length {
            let day = within + 1;
            let hour = seconds / 3600 % 24;
            let minute = seconds / 60 % 60;
            return Some(format!("{year:04}-{:02}-{day:02}T{hour:02}:{minute:02}:{:02}Z", month + 1, seconds % 60));
        }
        within -= length;
    }
    None
}

#[cfg(test)]
mod tests {
    use super::timestamp;

    #[test]
    fn filetime_epoch_and_leap_date() {
        let converter = |ticks: u64| timestamp(&[64_u32.to_le_bytes().as_slice(), &ticks.to_le_bytes()].concat());
        assert_eq!(converter(116_444_736_000_000_000).as_deref(), Some("1970-01-01T00:00:00Z"));
        assert_eq!(converter(125_962_560_000_000_000).as_deref(), Some("2000-02-29T00:00:00Z"));
        assert_eq!(converter(1), None);
    }
}
