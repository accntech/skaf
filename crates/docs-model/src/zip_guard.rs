//! Allocation preflight for ZIP readers. Never reserve from an unverified directory count.
//! The archive reader remains responsible for validation of the actual entries.

const END: &[u8; 4] = b"PK\x05\x06";
const LARGE_END: &[u8; 4] = b"PK\x06\x06";
const LOCATOR: &[u8; 4] = b"PK\x06\x07";
const DIRECTORY: &[u8; 4] = b"PK\x01\x02";
const SEARCH_LIMIT: usize = 16;

fn read<const N: usize>(data: &[u8], index: usize) -> Option<[u8; N]> {
    data.get(index..)?.first_chunk().copied()
}

fn check_count(count: u64, limit: u64) -> Result<(), String> {
    if count <= limit {
        return Ok(());
    }
    Err(format!("ZIP directory declares {count} entries (limit {limit})"))
}

fn check_large(prefix: &[u8], pointer: &[u8; 20], limit: u64) -> Result<(), String> {
    let disks = u32::from_le_bytes(read(pointer, 16).unwrap_or_default());
    if disks > 1 {
        return Ok(());
    }
    let start = u64::from_le_bytes(read(pointer, 8).unwrap_or_default());
    let Some(region) = usize::try_from(start).ok().and_then(|offset| prefix.get(offset..)) else {
        return Ok(());
    };
    // A self-extracting stub may shift the actual record past the stored offset.
    for (index, magic) in region.windows(4).enumerate() {
        if magic != LARGE_END {
            continue;
        }
        for offset in [24, 32] {
            if let Some(raw) = read(region, index + offset) {
                check_count(u64::from_le_bytes(raw), limit)?;
            }
        }
    }
    Ok(())
}

pub fn check(bytes: &[u8], max_entries: u64) -> Result<(), String> {
    let candidates = bytes.windows(4).enumerate().rev().filter(|(_, tag)| *tag == END);
    for (attempt, (pos, _)) in candidates.enumerate() {
        if attempt == SEARCH_LIMIT {
            return Err(format!("ZIP contains too many end of central directory records (limit {SEARCH_LIMIT})"));
        }
        let (prefix, record) = bytes.split_at(pos);
        let Some(length) = read(record, 20) else { continue };
        if record.len() < 22 + usize::from(u16::from_le_bytes(length)) {
            continue;
        }

        let disk = u16::from_le_bytes(read(record, 8).unwrap_or_default());
        let count = u16::from_le_bytes(read(record, 10).unwrap_or_default());
        let size = u32::from_le_bytes(read(record, 12).unwrap_or_default());
        let offset = u32::from_le_bytes(read(record, 16).unwrap_or_default());
        let extended = count == u16::MAX || disk == u16::MAX || size == u32::MAX || offset == u32::MAX;
        if extended
            && let Some((body, pointer)) = prefix.split_last_chunk::<20>()
            && pointer.starts_with(LOCATOR)
        {
            check_large(body, pointer, max_entries)?;
            // A malformed locator can cause a reader to retry an earlier directory.
            continue;
        }
        if count == 0 {
            return Ok(());
        }
        if let Some(section) = prefix.get(offset as usize..)
            && section.windows(4).any(|tag| tag == DIRECTORY)
        {
            return check_count(u64::from(count.max(disk)), max_entries);
        }
    }
    Ok(())
}

/// Synthetic archive directory for exercising count checks without storing any content.
#[cfg(any(test, feature = "test-support"))]
pub fn zip64_entry_count_sample(entries: u64) -> Vec<u8> {
    let mut out = vec![0; 46];
    out[..4].copy_from_slice(DIRECTORY);
    let offset = out.len() as u64;
    out.extend(LARGE_END);
    out.extend(44u64.to_le_bytes());
    out.extend([45, 0, 45, 0]);
    out.extend([0; 8]);
    out.extend(entries.to_le_bytes().repeat(2));
    out.extend(offset.to_le_bytes());
    out.extend([0; 8]);
    out.extend(LOCATOR);
    out.extend([0; 4]);
    out.extend(offset.to_le_bytes());
    out.extend(1u32.to_le_bytes());
    out.extend(END);
    out.extend([0; 4]);
    out.extend([255; 12]);
    out.extend([0; 2]);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn directory(count: u16, comment: &[u8]) -> Vec<u8> {
        let mut data = vec![0; 68];
        data[..4].copy_from_slice(DIRECTORY);
        data[46..50].copy_from_slice(END);
        data[54..58].copy_from_slice(&count.to_le_bytes().repeat(2));
        data[58] = 46;
        data[66..68].copy_from_slice(&(comment.len() as u16).to_le_bytes());
        data.extend(comment);
        data
    }

    #[test]
    fn limits_are_inclusive_for_both_record_types() {
        for n in [1, 3, 10, 20000, 30000, 65534] {
            for data in [directory(n, b"abc"), zip64_entry_count_sample(n.into())] {
                for budget in [0, 9, 10, 19999, 20000, u64::from(n)] {
                    assert_eq!(check(&data, budget).is_ok(), budget >= u64::from(n));
                }
            }
        }
        let mut cut = directory(255, b"x");
        cut.pop();
        assert!(check(&cut, 0).is_ok());
        for size in [0, 1, 100, 5000] {
            assert!(check(&vec![127; size], 0).is_ok());
        }
    }

    #[test]
    fn size_alone_selects_zip64_including_with_a_preamble() {
        let mut data = vec![0; 4096];
        data.extend(zip64_entry_count_sample(u64::MAX));
        let offset = data.len() - 14;
        data[offset..offset + 4].copy_from_slice(&[1, 0, 1, 0]);
        data[offset + 8..offset + 12].fill(0);
        assert!(check(&data, 20000).unwrap_err().contains(&u64::MAX.to_string()));
        for n in 0..=data.len() - 4096 {
            let _ = check(&data[4096..4096 + n], 5);
            let _ = check(&data[4096 + n..], 5);
        }
    }

    #[test]
    fn spurious_trailers_cannot_mask_large_counts_or_trigger_unbounded_retries() {
        let mut archive = zip64_entry_count_sample(5_000_000);
        let mut fake = directory(1, b"").split_off(46);
        fake[16..20].fill(255);
        archive.extend(&fake);
        assert!(check(&archive, 20_000).unwrap_err().contains("5000000 entries"));
        assert!(check(&fake.repeat(SEARCH_LIMIT + 1), 20000).unwrap_err().contains("end of central directory records"));
        let sample = zip64_entry_count_sample(99);
        for n in 0..=sample.len() {
            let _ = check(&sample[..n], 50);
            let _ = check(&sample[n..], 50);
        }
    }
}
