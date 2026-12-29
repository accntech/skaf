//! Binary SpreadsheetML parts. Record codes follow MS-XLSB §2.3.2.
//! <https://learn.microsoft.com/openspecs/office_file_formats/ms-xlsb/30e2eaae-0b1e-4e8e-a465-e1ce5575868d>
use super::super::xls::{compact, special};
use super::{MAX_CELL_CHARS, MAX_SHARED_ITEMS, MAX_TABS, MAX_TEXT_BYTES, SparseRows, Tab, number};

const INVALID: &str = "Invalid binary spreadsheet part";
type Result<T> = std::result::Result<T, String>;

fn take<'a>(input: &mut &'a [u8], size: usize) -> Result<&'a [u8]> {
    let (value, remaining) = input.split_at_checked(size).ok_or(INVALID)?;
    *input = remaining;
    Ok(value)
}
fn word(input: &mut &[u8]) -> Result<u32> {
    let bytes = take(input, 4)?;
    Ok(u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
}
fn var(input: &mut &[u8], bytes: u32) -> Result<u32> {
    let mut value = 0;
    for digit in 0..bytes {
        let byte = take(input, 1)?[0];
        value |= u32::from(byte & 127) << (7 * digit);
        if byte < 128 {
            return Ok(value);
        }
    }
    Err(INVALID.into())
}
fn records(mut bytes: &[u8], mut visit: impl FnMut(u32, &[u8]) -> Result<()>) -> Result<()> {
    let mut left = 8_000_000usize;
    while !bytes.is_empty() {
        left = left.checked_sub(1).ok_or("Too many binary spreadsheet records")?;
        let tag = var(&mut bytes, 2)?;
        let n = var(&mut bytes, 4)? as usize;
        visit(tag, take(&mut bytes, n)?)?;
    }
    Ok(())
}
fn wide(data: &mut &[u8], max: usize) -> Result<String> {
    let count = word(data)?;
    if count == u32::MAX {
        return Ok(String::new());
    }
    let n = (count as usize).checked_mul(2).ok_or(INVALID)?;
    let units = take(data, n)?.as_chunks::<2>().0.iter().copied().map(u16::from_le_bytes);
    Ok(char::decode_utf16(units).take(max).map(|ch| ch.unwrap_or(char::REPLACEMENT_CHARACTER)).collect())
}
pub(super) fn workbook(input: &[u8]) -> Result<(bool, Vec<Tab>)> {
    let mut date_1904 = false;
    let mut tabs = Vec::new();
    let mut in_book = false;
    let mut in_bundle = false;
    records(input, |tag, mut data| {
        match tag {
            131 => in_book = true,
            132 => in_book = false,
            143 if in_book => in_bundle = true,
            144 => in_bundle = false,
            153 if in_book => date_1904 = word(&mut data)? & 1 != 0,
            156 if in_book && in_bundle => {
                if tabs.len() >= MAX_TABS {
                    return Err("Too many binary sheets".into());
                }
                take(&mut data, 8)?;
                let id = wide(&mut data, 4096)?;
                let name = wide(&mut data, 4096)?;
                tabs.push(Tab { name, id: (!id.is_empty()).then_some(id) });
            }
            _ => {}
        }
        Ok(())
    })?;
    if in_book || in_bundle || tabs.is_empty() {
        return Err(INVALID.into());
    }
    Ok((date_1904, tabs))
}

pub(super) fn shared_strings(input: &[u8]) -> Result<Vec<Box<str>>> {
    let mut items = Vec::new();
    let mut remaining = MAX_TEXT_BYTES;
    records(input, |tag, mut data| {
        if tag == 19 {
            if items.len() >= MAX_SHARED_ITEMS {
                return Err("Too many binary shared strings".into());
            }
            take(&mut data, 1)?;
            let text = wide(&mut data, MAX_CELL_CHARS)?;
            remaining = remaining.checked_sub(text.len()).ok_or("Binary string table is too large")?;
            items.push(text.into_boxed_str());
        }
        Ok(())
    })?;
    Ok(items)
}

pub(super) fn read_sheet(input: &[u8], strings: &[Box<str>]) -> Result<crate::sheet::NumberedRows> {
    let mut rows = SparseRows::default();
    let mut current = None;
    let mut grid = false;
    let mut next = 0;
    records(input, |tag, mut data| {
        match tag {
            145 => {
                grid = true;
                current = None;
            }
            146 => grid = false,
            0 if grid => {
                current = Some(word(&mut data)?);
                next = 0;
            }
            1..=18 | 62 if grid => {
                let row = current.ok_or(INVALID)?;
                let implicit = (12..=18).contains(&tag);
                let col = if implicit { next } else { word(&mut data)? };
                next = col.checked_add(1).ok_or(INVALID)?;
                take(&mut data, 4)?;
                let kind = if implicit { tag - 11 } else { tag };
                let text = match kind {
                    1 => return Ok(()),
                    2 => compact(word(&mut data)?),
                    3 | 4 | 10 | 11 => special(take(&mut data, 1)?[0], matches!(kind, 3 | 11)),
                    5 | 9 => number(f64::from_le_bytes(take(&mut data, 8)?.try_into().map_err(|_| INVALID)?)),
                    6 | 8 => wide(&mut data, MAX_CELL_CHARS)?,
                    7 => {
                        let index = word(&mut data)? as usize;
                        let entry = strings.get(index).ok_or(INVALID)?;
                        return rows.push(row, col, || entry.to_string());
                    }
                    62 => {
                        take(&mut data, 1)?;
                        wide(&mut data, MAX_CELL_CHARS)?
                    }
                    _ => return Err(INVALID.into()),
                };
                rows.push(row, col, || text)?;
            }
            _ => {}
        }
        Ok(())
    })?;
    if grid {
        return Err(INVALID.into());
    }
    Ok(rows.data)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn binary_cached_results_and_shared_strings() {
        let pool = shared_strings(&[19, 9, 0, 2, 0, 0, 0, b'A', 0, b'B', 0]).unwrap();
        let mut data = vec![0x91, 1, 0, 0, 4, 3, 0, 0, 0];
        for (column, tag, value) in [(0, 7, vec![0, 0, 0, 0]), (2, 10, vec![1]), (3, 9, 42f64.to_le_bytes().to_vec()), (4, 11, vec![7])] {
            data.extend([tag, 8 + value.len() as u8, column, 0, 0, 0, 0, 0, 0, 0]);
            data.extend(value);
        }
        data.extend([0x92, 1, 0]);
        assert_eq!(read_sheet(&data, &pool).unwrap().into_values().collect::<Vec<_>>(), [["AB", "", "TRUE", "42", "#DIV/0!"]]);
        assert!(read_sheet(&data, &[]).is_err());
        data.pop();
        assert!(read_sheet(&data, &pool).is_err());
        assert!(workbook(&[255; 12]).is_err());
        assert!(shared_strings(&[19, 5, 0, 254, 255, 255, 255]).is_err());
    }
}
