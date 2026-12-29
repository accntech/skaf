use crate::{Budget, Error, check_entry_count, has_traversal_component, has_traversal_component_bytes, sanitize_path};
use std::{
    borrow::Cow,
    io::{Cursor, Read, Seek, Write},
    sync::Arc,
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Limits {
    entries: u64,
    allowance: Budget,
}

impl Limits {
    pub const fn new(entries: u64, bytes: u64) -> Self {
        Self { entries, allowance: Budget::new("archive", bytes) }
    }

    /// Reject oversized ZIP64 declarations before the central directory allocates.
    /// Validate the physical directory separately because entry counts can disagree.
    fn index<'a>(self, input: Source<'a>) -> Result<Archive<'a>, Error> {
        let container = open_zip(input, self.entries)?;
        Ok(Archive { container, allowance: self.allowance })
    }
}

/// Open a ZIP index with an entry limit, for callers that need raw ZIP metadata
/// or need to copy compressed entries. Callers bound their own decoded reads.
pub fn open_zip<T: AsRef<[u8]>>(input: T, max_entries: u64) -> Result<zip::ZipArchive<Cursor<T>>, Error> {
    check_entry_count(input.as_ref(), max_entries)?;
    let container = zip::ZipArchive::new(Cursor::new(input)).map_err(invalid)?;
    let declared = container.len() as u64;
    if declared > max_entries {
        return Err(Error::TooManyEntries { declared, limit: max_entries });
    }
    Ok(container)
}

#[derive(Clone)]
enum Source<'a> {
    View(&'a [u8]),
    Shared(Arc<Vec<u8>>),
}
impl AsRef<[u8]> for Source<'_> {
    fn as_ref(&self) -> &[u8] {
        match self {
            Self::View(bytes) => bytes,
            Self::Shared(bytes) => bytes,
        }
    }
}

type EntryReader<'reader, 'data> = zip::read::ZipFile<'reader, Cursor<Source<'data>>>;

/// A lazy document package. Clones share the index and source bytes, while each
/// clone tracks how many decoded bytes its caller has consumed.
#[derive(Clone)]
pub struct Archive<'a> {
    container: zip::ZipArchive<Cursor<Source<'a>>>,
    allowance: Budget,
}

impl Archive<'static> {
    pub fn open_owned(bytes: Vec<u8>, limits: Limits) -> Result<Self, Error> {
        Self::from_source(Source::Shared(Arc::new(bytes)), limits)
    }
}

impl<'a> Archive<'a> {
    pub fn open(bytes: &'a [u8], limits: Limits) -> Result<Self, Error> {
        Self::from_source(Source::View(bytes), limits)
    }
    fn from_source(source: Source<'a>, limits: Limits) -> Result<Self, Error> {
        limits.index(source)
    }
    pub fn len(&self) -> usize {
        self.container.len()
    }
    pub fn is_empty(&self) -> bool {
        self.container.is_empty()
    }
    pub fn has_duplicate_names(&self) -> bool {
        if self.container.has_duplicate_names() {
            return true;
        }
        // Some directories understate their count. Inspect the header immediately
        // after the indexed entries as well, without building a second index.
        let bytes = self.container.clone().into_inner().into_inner();
        let bytes = bytes.as_ref();
        let next = if let Some(last) = self.len().checked_sub(1) {
            let Ok(entry) = self.container.by_index_data(last) else { return false };
            let Ok(offset) = usize::try_from(entry.central_header_start()) else { return false };
            let Some(header) = bytes.get(offset..).and_then(|b| b.first_chunk::<46>()) else { return false };
            let tail = header[28..34].as_chunks::<2>().0.iter().map(|&pair| usize::from(u16::from_le_bytes(pair))).sum::<usize>();
            let Some(next) = (offset + 46).checked_add(tail) else { return false };
            next
        } else {
            let Ok(start) = usize::try_from(self.container.central_directory_start()) else { return false };
            start
        };
        bytes.get(next..).is_some_and(|b| b.starts_with(b"PK\x01\x02"))
    }
    pub fn has_overlapping_files(&mut self) -> Result<bool, Error> {
        self.container.has_overlapping_files().map_err(invalid)
    }
    pub fn has_traversal_component(&self) -> bool {
        self.container.file_names_raw().any(has_traversal_component_bytes)
    }
    pub fn names(&self) -> impl Iterator<Item = Cow<'_, str>> {
        self.container.file_names().filter_map(Result::ok).filter(|name| !has_traversal_component(name))
    }
    fn index(&self, name: &str) -> Option<usize> {
        if has_traversal_component(name) {
            return None;
        }
        self.container.index_for_name(name)
    }
    pub fn contains(&self, name: &str) -> bool {
        self.index(name).is_some()
    }

    fn raw(&mut self, index: usize) -> Result<Option<EntryReader<'_, 'a>>, Error> {
        if index >= self.len() {
            return Ok(None);
        }
        self.container.by_index_raw(index).map(Some).map_err(invalid)
    }
    fn safe_raw(&mut self, index: usize) -> Result<Option<EntryReader<'_, 'a>>, Error> {
        Ok(self.raw(index)?.filter(|entry| !has_traversal_component_bytes(entry.name_raw())))
    }
    pub fn entry_name(&mut self, index: usize) -> Result<Option<String>, Error> {
        let Some(entry) = self.safe_raw(index)? else { return Ok(None) };
        let name = entry.name().map_err(invalid)?;
        Ok((!has_traversal_component(&name)).then(|| name.into_owned()))
    }
    pub fn raw_entry_name(&mut self, index: usize) -> Result<Option<String>, Error> {
        self.raw(index)?.map(|entry| entry.name().map(Cow::into_owned).map_err(invalid)).transpose()
    }
    fn virtual_entry(&self, index: usize) -> Option<zip::read::ZipFileEntry<'_>> {
        let entry = self.container.by_index_data(index).ok()?;
        sanitize_path(std::str::from_utf8(entry.name_raw()).ok()?)?;
        Some(entry)
    }
    pub fn virtual_entry_name(&mut self, index: usize) -> Result<Option<String>, Error> {
        Ok(self.virtual_entry(index).and_then(|entry| sanitize_path(std::str::from_utf8(entry.name_raw()).ok()?).map(str::to_owned)))
    }
    pub fn virtual_entry_size(&mut self, index: usize) -> Result<Option<u64>, Error> {
        Ok(self.virtual_entry(index).map(|entry| entry.size()))
    }
    pub fn entry_is_dir(&mut self, index: usize) -> Result<Option<bool>, Error> {
        Ok(self.safe_raw(index)?.map(|entry| entry.is_dir()))
    }
    pub fn entry_is_symlink(&mut self, index: usize) -> Result<Option<bool>, Error> {
        Ok(self.safe_raw(index)?.map(|entry| entry.is_symlink()))
    }
    pub fn entry_is_encrypted(&mut self, index: usize) -> Result<Option<bool>, Error> {
        Ok(self.safe_raw(index)?.map(|entry| entry.encrypted()))
    }
    pub fn entry_sizes(&mut self, index: usize) -> Result<Option<(u64, u64)>, Error> {
        Ok(self.safe_raw(index)?.map(|entry| (entry.size(), entry.compressed_size())))
    }
    /// Copy a safe, unencrypted entry as compressed data without expanding it.
    pub fn copy_entry_to<W: Write + Seek>(&mut self, index: usize, output: &mut crate::Writer<W>) -> Result<(), Error> {
        let entry = self.safe_raw(index)?.filter(|entry| !entry.encrypted() && !entry.is_symlink()).ok_or_else(|| invalid("unsafe ZIP entry"))?;
        output.copy_compressed(entry)
    }
    pub fn comment(&self) -> &[u8] {
        self.container.comment()
    }
    pub fn declared_size(&mut self, name: &str) -> Option<u64> {
        let index = self.index(name)?;
        self.entry_sizes(index).ok()?.map(|(size, _)| size)
    }
    pub fn compressed_size(&mut self, name: &str) -> Option<u64> {
        let index = self.index(name)?;
        self.entry_sizes(index).ok()?.map(|(_, size)| size)
    }
    pub fn is_stored(&mut self, name: &str) -> Option<bool> {
        let index = self.index(name)?;
        Some(self.safe_raw(index).ok()??.compression() == zip::CompressionMethod::Stored)
    }
    pub fn read(&mut self, name: &str, max: u64) -> Result<Option<Vec<u8>>, Error> {
        let Some(index) = self.index(name) else { return Ok(None) };
        self.decode(index, name, max, false).map(Some)
    }
    pub fn read_head(&mut self, name: &str, n: usize) -> Result<Option<Vec<u8>>, Error> {
        let Some(index) = self.index(name) else { return Ok(None) };
        self.decode(index, name, n as u64, true).map(Some)
    }
    pub fn read_index(&mut self, index: usize, max: u64) -> Result<Option<Vec<u8>>, Error> {
        let Some(name) = self.entry_name(index)? else { return Ok(None) };
        self.decode(index, &name, max, false).map(Some)
    }
    pub fn read_virtual_index(&mut self, index: usize, max: u64) -> Result<Option<Vec<u8>>, Error> {
        let Some(name) = self.virtual_entry_name(index)? else { return Ok(None) };
        self.decode(index, &name, max, false).map(Some)
    }
    fn decode(&mut self, index: usize, name: &str, cap: u64, prefix: bool) -> Result<Vec<u8>, Error> {
        let failure = |msg| Error::Entry { name: name.to_owned(), msg };
        let mut input = self.container.by_index(index).map_err(|e| failure(e.to_string()))?;
        let declared = input.size();
        if !prefix && declared > cap {
            return Err(Error::EntryTooLarge { name: name.to_owned(), limit: cap });
        }
        let expected = declared.min(cap);
        let spent = || Error::BudgetSpent { name: name.to_owned(), limit: self.allowance.limit() };
        if prefix && expected > self.allowance.remaining() {
            return Err(spent());
        }
        let bound = expected.min(self.allowance.remaining());
        // Grow only after decoding bytes. A declared size may be much larger than its payload.
        let mut output = Vec::new();
        let limit = if prefix { bound } else { bound.saturating_add(1) };
        let mut bounded = (&mut input).take(limit);
        let mut chunk = [0; 8192];
        loop {
            let n = bounded.read(&mut chunk).map_err(|e| failure(e.to_string()))?;
            if n == 0 {
                break;
            }
            if n as u64 > bound.saturating_sub(output.len() as u64) {
                if bound < expected {
                    return Err(spent());
                }
                return Err(Error::EntryTooLarge { name: name.to_owned(), limit: expected });
            }
            output.try_reserve(n).map_err(|e| failure(e.to_string()))?;
            output.extend_from_slice(&chunk[..n]);
        }
        self.allowance.charge_len(output.len()).map_err(|e| Error::BudgetSpent { name: name.to_owned(), limit: e.limit })?;
        Ok(output)
    }
    pub fn budget(&self) -> &Budget {
        &self.allowance
    }
    pub fn budget_mut(&mut self) -> &mut Budget {
        &mut self.allowance
    }
}

fn invalid(error: impl std::fmt::Display) -> Error {
    Error::NotZip(error.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn last_reader_releases_owned_source() -> Result<(), Error> {
        let source = Arc::new(crate::Writer::new().finish()?);
        let witness = Arc::downgrade(&source);
        let package = Archive::from_source(Source::Shared(source), Limits::new(0, 0))?;
        let copy = package.clone();
        drop(package);
        assert_eq!(witness.strong_count(), 1);
        drop(copy);
        assert!(witness.upgrade().is_none());
        Ok(())
    }
}
