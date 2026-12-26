//! Validate the sector index before handing its counts to the compound parser.
use std::io::{Cursor, Read, Seek, SeekFrom};

use crate::{ENDOFCHAIN, Error, FREESECT, SIGNATURE};

pub(crate) fn u32_at(bytes: &[u8], offset: usize) -> Option<u32> {
    Some(u32::from_le_bytes(*bytes.get(offset..)?.first_chunk()?))
}

pub(crate) struct Allocation {
    pub header: [u8; 512],
    pub stride: usize,
    pub length: u64,
    fat: Vec<u32>,
}

impl Allocation {
    fn sector_offset(&self, sector: u32) -> Option<u64> {
        let start = (u64::from(sector) + 1) * self.stride as u64;
        (start + self.stride as u64 <= self.length).then_some(start)
    }

    fn read_sector(&self, reader: &mut (impl Read + Seek), sector: u32, buffer: &mut [u8]) -> Result<(), Error> {
        let start = self.sector_offset(sector).ok_or_else(|| invalid("sector is missing"))?;
        at(reader, start, buffer)
    }

    fn successor(&self, reader: &mut (impl Read + Seek), sector: u32) -> Result<u32, Error> {
        let index = u64::from(sector) * 4;
        let fat_page = self
            .fat
            .get((index / self.stride as u64) as usize)
            .and_then(|&page| self.sector_offset(page))
            .ok_or_else(|| invalid("sector is not covered by the allocation table"))?;
        let mut next = [0; 4];
        at(reader, fat_page + index % self.stride as u64, &mut next)?;
        Ok(u32::from_le_bytes(next))
    }

    pub(crate) fn directory(
        &self,
        reader: &mut (impl Read + Seek),
        cap: usize,
        mut consume: impl FnMut(&[u8]) -> Result<(), Error>,
    ) -> Result<(), Error> {
        let mut page = u32_at(&self.header, 48).unwrap_or(ENDOFCHAIN);
        let mut buffer = [0; 4096];
        let sector = &mut buffer[..self.stride];
        let mut visited = std::collections::HashSet::new();
        let mut entries = cap;
        while page != ENDOFCHAIN {
            if !visited.insert(page) {
                return Err(invalid("directory chain repeats"));
            }
            entries = entries.checked_sub(self.stride / 128).ok_or_else(|| Error::LimitExceeded(format!("more than {cap} directory entries")))?;
            self.read_sector(reader, page, sector)?;
            for entry in sector.as_chunks::<128>().0 {
                consume(entry)?;
            }
            page = self.successor(reader, page)?;
        }
        Ok(())
    }

    pub(crate) fn validate_stream_chain(&self, reader: &mut (impl Read + Seek), mut page: u32, size: u64) -> Result<(), Error> {
        if size == 0 {
            return Ok(());
        }
        let mut expected = size.div_ceil(self.stride as u64);
        let mut tortoise = page;
        let mut skip = true;
        while page != ENDOFCHAIN {
            self.sector_offset(page).ok_or_else(|| invalid("invalid root mini stream sector"))?;
            expected = expected.saturating_sub(1);
            page = self.successor(reader, page)?;
            if !skip {
                tortoise = self.successor(reader, tortoise)?;
            }
            if page != ENDOFCHAIN && page == tortoise {
                return Err(invalid("root mini stream chain repeats"));
            }
            skip = !skip;
        }
        if expected != 0 {
            return Err(invalid("root mini stream is truncated"));
        }
        Ok(())
    }
}

fn at(reader: &mut (impl Read + Seek), offset: u64, output: &mut [u8]) -> Result<(), Error> {
    reader.seek(SeekFrom::Start(offset))?;
    reader.read_exact(output).map_err(Error::from)
}

fn invalid(reason: &str) -> Error {
    Error::Invalid(reason.to_owned())
}

struct Sectors {
    seen: Vec<u8>,
    available: usize,
    indexed: usize,
    repeated: Option<u32>,
    missing: Option<u32>,
}

impl Sectors {
    fn mark(&mut self, id: u32, kind: u8) -> bool {
        let slot = id as usize;
        let bits = &mut self.seen[slot / 4];
        let tag = kind << (2 * (slot % 4));
        let first = *bits & tag == 0;
        *bits |= tag;
        first
    }

    fn add(&mut self, id: u32, count: usize, fat: &mut Vec<u32>) -> Result<(), Error> {
        if id == FREESECT || count == 0 {
            return Ok(());
        }
        self.indexed = self.indexed.saturating_add(count);
        if self.indexed > self.available {
            return Err(Error::LimitExceeded(format!("the DIFAT lists {} FAT sectors in a file of {} sectors", self.indexed, self.available)));
        }
        if id as usize >= self.available {
            self.missing.get_or_insert(id);
        } else if !self.mark(id, 1) || count > 1 {
            self.repeated.get_or_insert(id);
        } else {
            fat.push(id);
        }
        Ok(())
    }
}

pub(crate) fn scan(reader: &mut (impl Read + Seek)) -> Result<Option<Allocation>, Error> {
    let length = reader.seek(SeekFrom::End(0))?;
    if length < 512 {
        return Ok(None);
    }
    let mut header = [0; 512];
    at(reader, 0, &mut header)?;
    if !header.starts_with(&SIGNATURE) {
        return Ok(None);
    }
    let stride = match u16::from_le_bytes([header[26], header[27]]) {
        3 => 512,
        4 => 4096,
        _ => return Ok(None),
    };
    let Some(body) = length.checked_sub(stride as u64) else {
        return Ok(None);
    };
    let sector_count = body.div_ceil(stride as u64);
    let available = usize::try_from(sector_count)
        .ok()
        .filter(|_| sector_count <= u64::from(crate::MAXREGSECT))
        .ok_or_else(|| Error::LimitExceeded("too many physical sectors".into()))?;
    let size = available.div_ceil(4);
    let mut seen = Vec::new();
    seen.try_reserve_exact(size).map_err(|error| Error::LimitExceeded(error.to_string()))?;
    seen.resize(size, 0);
    let mut status = Sectors { seen, available, indexed: 0, repeated: None, missing: None };
    let mut allocation = Allocation { header, stride, length, fat: Vec::new() };
    for entry in header[76..].as_chunks::<4>().0 {
        status.add(u32::from_le_bytes(*entry), 1, &mut allocation.fat)?;
    }

    // Older writers use zero padding in the final extension after the
    // advertised FAT entries. Count it only if a later value makes it real.
    let mut expected = u32_at(&header, 44).unwrap_or(0).saturating_sub(109);
    let mut zeroes = 0;
    let mut next = u32_at(&header, 68).unwrap_or(ENDOFCHAIN);
    let mut buffer = [0; 4096];
    while next != ENDOFCHAIN && next != FREESECT {
        if next as usize >= available || !status.mark(next, 2) {
            return Err(Error::Invalid(format!("invalid or repeated DIFAT chain sector {next}")));
        }
        let sector = &mut buffer[..stride];
        allocation.read_sector(reader, next, sector).map_err(|_| Error::Invalid(format!("truncated DIFAT chain sector {next}")))?;
        let next_offset = sector.len() - 4;
        for entry in sector[..next_offset].as_chunks::<4>().0 {
            let id = u32::from_le_bytes(*entry);
            if id == 0 && expected == 0 {
                zeroes += 1;
            } else {
                status.add(0, std::mem::take(&mut zeroes), &mut allocation.fat)?;
                status.add(id, 1, &mut allocation.fat)?;
                expected = expected.saturating_sub(1);
            }
        }
        next = u32_at(sector, next_offset).unwrap_or(ENDOFCHAIN);
    }
    if let Some(id) = status.repeated {
        return Err(Error::Invalid(format!("the DIFAT lists FAT sector {id} twice")));
    }
    if let Some(id) = status.missing {
        return Err(Error::Invalid(format!("FAT sector {id} is outside the file")));
    }
    Ok(Some(allocation))
}

/// Preflight compound input without claiming to identify or fully parse it.
pub fn check(bytes: &[u8]) -> Result<(), String> {
    scan(&mut Cursor::new(bytes)).map(|_| ()).map_err(|error| match error {
        Error::Invalid(reason) | Error::LimitExceeded(reason) => reason,
        error => error.to_string(),
    })
}
