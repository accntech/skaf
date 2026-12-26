use crate::Error;
use memchr::memmem;

fn field<const N: usize>(bytes: &[u8], offset: usize) -> Option<[u8; N]> {
    bytes.get(offset..)?.first_chunk().copied()
}

pub fn stored_mimetype(bytes: &[u8]) -> Option<&[u8]> {
    let local = bytes.strip_prefix(b"PK\x03\x04")?;
    let length = u32::from_le_bytes(field(local, 14)?) as usize;
    if u16::from_le_bytes(field(local, 4)?) != 0 || length > 256 || u16::from_le_bytes(field(local, 22)?) != 8 || local.get(26..34)? != b"mimetype" {
        return None;
    }
    let payload = 34 + usize::from(u16::from_le_bytes(field(local, 24)?));
    local.get(payload..)?.get(..length)
}

fn enforce(declared: u64, limit: u64) -> Result<(), Error> {
    if declared > limit { Err(Error::TooManyEntries { declared, limit }) } else { Ok(()) }
}

/// Bound index allocation before handing a package to the ZIP decoder. A prefixed
/// executable may move the ZIP64 record beyond the relative offset in the locator.
pub fn check_entry_count(bytes: &[u8], limit: u64) -> Result<(), Error> {
    let start = bytes.len().saturating_sub(22 + 65536);
    for (attempt, relative) in memmem::rfind_iter(&bytes[start..], b"PK\x05\x06").enumerate() {
        let end = start + relative;
        if attempt == 16 {
            return Err(Error::TooManyEndRecords(attempt));
        }
        let (prefix, tail) = bytes.split_at(end);
        let Some(header) = tail.first_chunk::<22>() else { continue };
        let word = |at| u16::from_le_bytes([header[at], header[at + 1]]);
        if tail.len() - 22 < usize::from(word(20)) {
            continue;
        }
        let offset = u32::from_le_bytes(field(header, 16).unwrap_or_default());
        let size = u32::from_le_bytes(field(header, 12).unwrap_or_default());
        let count = word(8).max(word(10));
        if (size == u32::MAX || offset == u32::MAX || word(10) == u16::MAX)
            && let Some((preceding, locator)) = prefix.split_last_chunk::<20>()
            && locator.starts_with(b"PK\x06\x07")
        {
            let minimum = u64::from_le_bytes(field(locator, 8).unwrap_or_default());
            if let Some(region) = usize::try_from(minimum).ok().and_then(|p| preceding.get(p..)) {
                for position in memmem::find_iter(region, b"PK\x06\x06") {
                    let extended = &region[position..];
                    if field(extended, 4).map(u64::from_le_bytes) != (extended.len() as u64).checked_sub(12) {
                        continue;
                    }
                    if let (Some(local), Some(total)) = (field(extended, 24), field(extended, 32)) {
                        enforce(u64::from_le_bytes(local).max(u64::from_le_bytes(total)), limit)?;
                    }
                }
            }
            continue;
        }
        if word(4) != 0 || word(6) != 0 || word(8) != word(10) || offset as usize > end {
            continue;
        }
        if count == 0 {
            break;
        }
        if let Some(directory) = end.checked_sub(size as usize)
            && directory >= offset as usize
            && prefix[directory..].starts_with(b"PK\x01\x02")
        {
            // The decoder commits to an abutting directory even if parsing fails.
            return enforce(count.into(), limit);
        }
        if prefix.get(offset as usize..).is_some_and(|region| memmem::find(region, b"PK\x01\x02").is_some()) {
            enforce(count.into(), limit)?;
            // A damaged directory can cause the decoder to try an earlier record.
            // Only the decoder knows which candidates it can successfully parse.
        }
    }
    Ok(())
}

#[cfg(any(test, feature = "test-support"))]
pub fn zip64_entry_count_sample(count: u64) -> Vec<u8> {
    let mut bytes = vec![0; 46 + 56 + 20 + 22];
    let (central, end) = bytes.split_at_mut(46);
    central[..4].copy_from_slice(b"PK\x01\x02");
    let (extended, end) = end.split_at_mut(56);
    extended[..4].copy_from_slice(b"PK\x06\x06");
    extended[4..12].copy_from_slice(&44u64.to_le_bytes());
    extended[12..16].copy_from_slice(&[45, 0, 45, 0]);
    extended[24..32].copy_from_slice(&count.to_le_bytes());
    extended[32..40].copy_from_slice(&count.to_le_bytes());
    extended[40..48].copy_from_slice(&46u64.to_le_bytes());
    let (locator, end) = end.split_at_mut(20);
    locator[..4].copy_from_slice(b"PK\x06\x07");
    locator[8..16].copy_from_slice(&46u64.to_le_bytes());
    locator[16] = 1;
    end[..4].copy_from_slice(b"PK\x05\x06");
    end[8..20].fill(255);
    bytes
}
