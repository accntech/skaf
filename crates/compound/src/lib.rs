//! Read compound documents with bounded metadata and stream allocations.
#![forbid(unsafe_code)]

use std::cmp::Ordering;
use std::fmt;
use std::io::{Cursor, Read, Seek, SeekFrom, Write};
use std::sync::Mutex;

mod preflight;
mod writer;
pub use preflight::check;
pub use writer::{NodeId, Version, Writer, write_streams};

pub const SIGNATURE: [u8; 8] = 0xE11AB1A1E011CFD0u64.to_le_bytes();
pub const FREESECT: u32 = u32::MAX;
pub const NOSTREAM: u32 = FREESECT;
pub const ENDOFCHAIN: u32 = FREESECT - 1;
pub const FATSECT: u32 = FREESECT - 2;
pub const DIFSECT: u32 = FREESECT - 3;
pub const MAXREGSECT: u32 = 0xFFFF_FFFA;
pub const MINI_STREAM_CUTOFF: u32 = 4096;
pub const MINI_SECTOR_SIZE: usize = 64;
pub const MAX_NAME_LEN: usize = 31;

// Keep the externally visible categories and their diagnostics in one table.
macro_rules! compound_errors {
    ($io:ident => $io_msg:literal, $signature:ident => $sig_msg:literal, $($kind:ident => $label:literal),+ $(,)?) => {
        #[derive(Clone, Debug, Eq, PartialEq)]
        #[non_exhaustive]
        pub enum Error {
            $io(String),
            Interrupted(std::io::ErrorKind,String),
            $signature,
            $($kind(String)),+
        }

        impl fmt::Display for Error {
            fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
                match self {
                    Self::$signature => out.write_str($sig_msg),
                    Self::Interrupted(_,cause)|Self::$io(cause) => write!(out, concat!($io_msg, ": {}"), cause),
                    $(Self::$kind(detail) => write!(out, concat!($label, ": {}"), detail)),+
                }
            }
        }
    };
}

compound_errors! {
    Io => "compound file I/O",
    NotCfb => "not a compound file",
    Invalid => "invalid compound file",
    NotFound => "compound file entry not found",
    BadName => "invalid compound file entry name",
    LimitExceeded => "compound file limit exceeded",
}

impl std::error::Error for Error {}
pub type Result<T> = std::result::Result<T, Error>;

impl From<std::io::Error> for Error {
    fn from(source: std::io::Error) -> Self {
        match source.kind() {
            kind @ (std::io::ErrorKind::Interrupted | std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut) => {
                Self::Interrupted(kind, source.to_string())
            }
            _ => Self::Io(source.to_string()),
        }
    }
}

fn invalid(text: impl Into<String>) -> Error {
    Error::Invalid(text.into())
}

pub fn sniff(bytes: &[u8]) -> bool {
    bytes.starts_with(&SIGNATURE)
}

fn folded(unit: u16) -> u16 {
    if let Some(ch) = char::from_u32(unit.into()) {
        let mut uppercase = ch.to_uppercase();
        if let (Some(ch), None) = (uppercase.next(), uppercase.next())
            && let Ok(result) = u16::try_from(u32::from(ch))
        {
            return result;
        }
    }
    unit
}

pub fn compare_names(left: &str, right: &str) -> Ordering {
    if left.is_ascii() && right.is_ascii() {
        return left
            .len()
            .cmp(&right.len())
            .then_with(|| left.bytes().map(|byte| byte.to_ascii_uppercase()).cmp(right.bytes().map(|byte| byte.to_ascii_uppercase())));
    }
    left.encode_utf16().count().cmp(&right.encode_utf16().count()).then_with(|| left.encode_utf16().map(folded).cmp(right.encode_utf16().map(folded)))
}

pub fn validate_name(name: &str) -> Result<()> {
    if name.is_empty() || name == "." || name == ".." || name.encode_utf16().count() > MAX_NAME_LEN || name.contains(['\0', '/', '\\', ':', '!']) {
        Err(Error::BadName(name.to_owned()))
    } else {
        Ok(())
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Limits {
    directory: usize,
    stream: u64,
}

impl Limits {
    /// Bound directory enumeration and individual stream reads independently.
    pub const fn new(directory: usize, stream: u64) -> Self {
        Self { directory, stream }
    }
    pub const fn with_stream(self, stream: u64) -> Self {
        Self { stream, ..self }
    }
}

/// No directory policy needs to survive a successful open.
#[derive(Clone, Copy, Debug)]
struct StreamWindow {
    per_read: u64,
    container: u64,
}

impl Entry {
    fn check_size(&self, requested: u64, cap: u64) -> Result<()> {
        if requested <= cap {
            return Ok(());
        }
        Err(Error::LimitExceeded(format!("stream {:?} exceeds {cap} bytes", self.name)))
    }
}

impl Default for Limits {
    fn default() -> Self {
        Self::new(1 << 20, 1 << 30)
    }
}

#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub enum EntryKind {
    Unknown,
    Storage,
    Stream,
    Root,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Entry {
    pub name: String,
    pub kind: EntryKind,
    pub clsid: [u8; 16],
    pub state_bits: u32,
    pub created: u64,
    pub modified: u64,
    pub start: u32,
    pub size: u64,
    pub parent: Option<usize>,
    pub children: Vec<usize>,
}

type Reader<'a> = Box<dyn FileInput + 'a>;
trait FileInput: Read + Seek + Send + Sync {}
impl<T: Read + Seek + Send + Sync> FileInput for T {}

// A generic reader need only be Send. The file owns it and only mutably
// borrows it while reading or seeking; the mutex makes that contract explicit.
struct ExclusiveInput<R>(Mutex<R>);
impl<R: Read> Read for ExclusiveInput<R> {
    fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
        self.0.get_mut().map_err(|_| std::io::Error::other("compound reader lock is poisoned"))?.read(buffer)
    }
}
impl<R: Seek> Seek for ExclusiveInput<R> {
    fn seek(&mut self, offset: SeekFrom) -> std::io::Result<u64> {
        self.0.get_mut().map_err(|_| std::io::Error::other("compound reader lock is poisoned"))?.seek(offset)
    }
}

// Some writers leave an unused mini allocation table full of zeros. Hide
// that table only when no reachable nonempty stream uses mini sectors.
// The reader keeps the original container bytes and regular sectors intact.
struct WithoutMiniFat<'a> {
    source: Reader<'a>,
    position: u64,
}

impl Read for WithoutMiniFat<'_> {
    fn read(&mut self, out: &mut [u8]) -> std::io::Result<usize> {
        const EMPTY_INDEX: [u8; 8] = [0xfe, 0xff, 0xff, 0xff, 0, 0, 0, 0];
        let size = self.source.read(out)?;
        let start = self.position;
        let end = start + size as u64;
        let lo = start.max(60);
        let hi = end.min(68);
        if lo < hi {
            out[(lo - start) as usize..(hi - start) as usize].copy_from_slice(&EMPTY_INDEX[(lo - 60) as usize..(hi - 60) as usize]);
        }
        self.position = end;
        Ok(size)
    }
}

impl Seek for WithoutMiniFat<'_> {
    fn seek(&mut self, from: SeekFrom) -> std::io::Result<u64> {
        self.position = self.source.seek(from)?;
        Ok(self.position)
    }
}

pub struct CompoundFile<'a> {
    file: Mutex<cfb::CompoundFile<Reader<'a>>>,
    pub version: u16,
    pub header_clsid: [u8; 16],
    pub entries: Vec<Entry>,
    window: StreamWindow,
    root_valid: Result<()>,
}

impl fmt::Debug for CompoundFile<'_> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.debug_struct("CompoundFile").field("version", &self.version).field("entries", &self.entries.len()).finish()
    }
}

fn field<const N: usize>(bytes: &[u8], offset: usize) -> Result<[u8; N]> {
    bytes.get(offset..).and_then(<[u8]>::first_chunk).copied().ok_or_else(|| invalid("truncated directory entry"))
}

fn directory_label(data: &[u8]) -> Option<String> {
    let length = u16::from_le_bytes(field(data, 64).ok()?) as usize;
    if !(2..=64).contains(&length) {
        return None;
    }
    let chars = data[..length - 2].as_chunks::<2>().0.iter().map(|word| u16::from_le_bytes(*word)).take_while(|&word| word != 0);
    Some(char::decode_utf16(chars).map(|code| code.unwrap_or(char::REPLACEMENT_CHARACTER)).collect())
}

fn description(data: &[u8], version: u16) -> Result<Entry> {
    let kind = match data[66] {
        1 => EntryKind::Storage,
        2 => EntryKind::Stream,
        5 => EntryKind::Root,
        _ => EntryKind::Unknown,
    };
    let name = match kind {
        EntryKind::Unknown => String::new(),
        _ => directory_label(data).unwrap_or_default(),
    };
    let size = if version == 3 { u64::from(u32::from_le_bytes(field(data, 120)?)) } else { u64::from_le_bytes(field(data, 120)?) };
    Ok(Entry {
        name,
        kind,
        clsid: field(data, 80)?,
        state_bits: u32::from_le_bytes(field(data, 96)?),
        created: u64::from_le_bytes(field(data, 100)?),
        modified: u64::from_le_bytes(field(data, 108)?),
        start: u32::from_le_bytes(field(data, 116)?),
        size,
        parent: None,
        children: Vec::new(),
    })
}

fn describe_directory(directory: &preflight::Allocation, input: &mut (impl Read + Seek), limits: Limits, version: u16) -> Result<Vec<Entry>> {
    let mut entries = Vec::new();
    let mut links = Vec::new();
    directory.directory(input, limits.directory, |item| {
        let link = |offset| field(item, offset).map(u32::from_le_bytes);
        entries.push(description(item, version)?);
        links.push([link(68)?, link(72)?, link(76)?]);
        Ok(())
    })?;
    let root = entries.first().ok_or_else(|| invalid("directory has no root"))?;
    if root.kind != EntryKind::Root {
        return Err(invalid("directory has no root"));
    }
    let mut open = vec![0usize];
    let mut stack = Vec::new();
    while let Some(parent) = open.pop() {
        let mut branch = links[parent][2];
        loop {
            if branch != NOSTREAM {
                let index = branch as usize;
                let node = entries.get_mut(index).ok_or_else(|| invalid("directory link is outside the file"))?;
                if node.parent.replace(parent).is_some() || matches!(node.kind, EntryKind::Unknown | EntryKind::Root) {
                    return Err(invalid("invalid directory tree"));
                }
                stack.push(index);
                branch = links[index][0];
            } else if let Some(index) = stack.pop() {
                if entries[index].kind == EntryKind::Storage {
                    open.push(index);
                }
                entries[parent].children.push(index);
                branch = links[index][1];
            } else {
                break;
            }
        }
    }
    Ok(entries)
}

impl<'a> CompoundFile<'a> {
    pub fn open(bytes: &'a [u8]) -> Result<Self> {
        // A short or misidentified input needs no heap-allocated reader.
        if bytes.len() < 512 || !sniff(bytes) {
            return Err(Error::NotCfb);
        }
        Self::open_with(bytes, Limits::default())
    }

    pub fn open_with(bytes: &'a [u8], limits: Limits) -> Result<Self> {
        Self::from_reader(Box::new(Cursor::new(bytes)), limits)
    }

    fn from_reader(mut input: Reader<'a>, limits: Limits) -> Result<Self> {
        let directory = preflight::scan(&mut input)?.ok_or(Error::NotCfb)?;
        let version = if directory.stride == 512 { 3 } else { 4 };
        let entries = describe_directory(&directory, &mut input, limits, version)?;
        let root_valid = directory.validate_stream_chain(&mut input, entries[0].start, entries[0].size);
        let header_clsid = field(&directory.header, 8)?;
        let uses_mini_fat = entries
            .iter()
            .any(|entry| entry.parent.is_some() && entry.kind == EntryKind::Stream && (1..u64::from(MINI_STREAM_CUTOFF)).contains(&entry.size));
        if !uses_mini_fat && preflight::u32_at(&directory.header, 60) != Some(ENDOFCHAIN) {
            input.rewind()?;
            input = Box::new(WithoutMiniFat { source: input, position: 0 });
        }
        let file = cfb::OpenOptions::new().max_buffer_size(64 * 1024).open_with(input).map_err(|error| invalid(error.to_string()))?;
        Ok(Self {
            file: Mutex::new(file),
            version,
            header_clsid,
            entries,
            window: StreamWindow { per_read: limits.stream, container: directory.length },
            root_valid,
        })
    }

    pub fn open_reader<R: Read + Seek + Send + 'static>(reader: R, limits: Limits) -> Result<Self> {
        Self::from_reader(Box::new(ExclusiveInput(Mutex::new(reader))), limits)
    }

    pub fn root(&self) -> &Entry {
        &self.entries[0]
    }

    pub fn validate_root_chain(&self) -> Result<()> {
        self.root_valid.clone()
    }

    pub fn entry(&self, id: usize) -> Option<&Entry> {
        self.entries.get(id)
    }

    pub fn child(&self, parent: usize, name: &str) -> Option<usize> {
        let children = &self.entries.get(parent)?.children;
        let found = children.binary_search_by(|&id| compare_names(&self.entries[id].name, name)).ok()?;
        Some(children[found])
    }

    pub fn find(&self, path: &str) -> Result<usize> {
        path.split('/')
            .filter(|name| !name.is_empty())
            .try_fold(0, |parent, name| self.child(parent, name).ok_or_else(|| Error::NotFound(path.to_owned())))
    }

    pub fn has_stream(&self, path: &str) -> bool {
        self.find(path).is_ok_and(|id| self.entries[id].kind == EntryKind::Stream)
    }

    pub fn walk(&self) -> Vec<usize> {
        let mut order = Vec::new();
        let Some(root) = self.entries.first() else { return order };
        let mut levels = vec![root.children.iter()];
        while let Some(level) = levels.last_mut() {
            if let Some(&id) = level.next() {
                order.push(id);
                if let Some(item) = self.entries.get(id)
                    && !item.children.is_empty()
                {
                    levels.push(item.children.iter());
                }
            } else {
                levels.pop();
            }
        }
        order
    }

    pub fn path(&self, mut id: usize) -> Option<String> {
        let mut names = Vec::new();
        while id != 0 {
            if names.len() == self.entries.len() {
                return None;
            }
            let item = self.entries.get(id)?;
            names.push(item.name.as_str());
            id = item.parent?;
        }
        names.reverse();
        Some(names.join("/"))
    }

    fn stream(&self, id: usize) -> Result<&Entry> {
        self.entry(id).filter(|item| item.kind == EntryKind::Stream).ok_or_else(|| invalid(format!("entry {id} is not a stream")))
    }

    fn open_stream(&self, id: usize) -> Result<impl Read + Seek + use<'a>> {
        let path = self.path(id).ok_or_else(|| Error::NotFound(format!("entry {id}")))?;
        self.file.lock().map_err(|_| invalid("compound stream reader lock is poisoned"))?.open_stream(path).map_err(Error::from)
    }

    pub fn read(&self, id: usize) -> Result<Vec<u8>> {
        self.read_capped(id, self.window.per_read)
    }

    pub fn read_capped(&self, id: usize, cap: u64) -> Result<Vec<u8>> {
        let stream = self.stream(id)?;
        let cap = cap.min(self.window.per_read);
        stream.check_size(stream.size, cap)?;
        let size = usize::try_from(stream.size)
            .ok()
            .filter(|_| stream.size <= self.window.container)
            .ok_or_else(|| invalid("stream is larger than its container"))?;
        let mut bytes = Vec::new();
        bytes.try_reserve_exact(size).map_err(|error| Error::LimitExceeded(error.to_string()))?;
        self.copy_stream_range(id, 0, stream.size, &mut bytes)?;
        Ok(bytes)
    }

    pub fn copy_stream_range(&self, id: usize, offset: u64, length: u64, mut sink: impl Write) -> Result<()> {
        let entry = self.stream(id)?;
        offset
            .checked_add(length)
            .filter(|&end| end <= entry.size && end <= self.window.container)
            .ok_or_else(|| invalid("range outside compound stream"))?;
        entry.check_size(length, self.window.per_read)?;
        if length == 0 {
            return Ok(());
        }
        let mut stream = self.open_stream(id)?;
        stream.seek(SeekFrom::Start(offset))?;
        let copied = std::io::copy(&mut stream.take(length), &mut sink)?;
        if copied != length {
            return Err(invalid("compound stream is truncated"));
        }
        Ok(())
    }

    pub fn read_path(&self, path: &str) -> Result<Vec<u8>> {
        self.read_path_capped(path, self.window.per_read)
    }

    pub fn read_path_capped(&self, path: &str, cap: u64) -> Result<Vec<u8>> {
        // Most reads address a stream directly under the root storage.
        // Preserve the general resolver's handling of separators and empty paths.
        let entry = if path.is_empty() || path.contains('/') {
            self.find(path)?
        } else {
            self.child(0, path).ok_or_else(|| Error::NotFound(path.to_owned()))?
        };
        self.read_capped(entry, cap)
    }

    pub fn sector_size(&self) -> usize {
        if self.version == 3 { 512 } else { 4096 }
    }
}

/// List directory entries without opening streams. This also works when the
/// mini stream or tree links are damaged but the directory sectors are intact.
pub fn directory_names(bytes: &[u8], limits: &Limits) -> Option<Vec<String>> {
    let mut input = Cursor::new(bytes);
    let table = preflight::scan(&mut input).ok()??;
    let stop = Error::LimitExceeded("directory name limit reached".into());
    let mut names = Vec::new();
    let state = table.directory(&mut input, usize::MAX, |entry| {
        if let Some(name) = directory_label(entry) {
            if names.len() == limits.directory {
                return Err(stop.clone());
            }
            names.push(name);
        }
        Ok(())
    });
    if state.is_ok() || state == Err(stop) || state == Err(invalid("directory chain repeats")) { Some(names) } else { None }
}

/// Name hint for diagnostics. A damaged directory can only be checked for
/// literal UTF-16LE names, which might also occur in a stream.
pub fn has_entry_named(bytes: &[u8], name: &str, limits: &Limits) -> bool {
    if !sniff(bytes) {
        return false;
    }
    if let Some(names) = directory_names(bytes, limits) {
        return names.iter().any(|entry| compare_names(entry, name).is_eq());
    }
    let key: Vec<_> = name.encode_utf16().flat_map(u16::to_le_bytes).collect();
    !key.is_empty() && bytes.windows(key.len()).any(|word| word == key)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trips_storage_metadata_and_mini_and_regular_streams() -> Result<()> {
        for (version, sector_size) in [(Version::V3, 512), (Version::V4, 4096)] {
            let mut writer = Writer::new(version);
            let user = writer.storage(Writer::ROOT, "Data", [4; 16])?;
            writer.set_clsid(Writer::ROOT, [42; 16]);
            writer.stream(user, "Links", b"small stream".to_vec())?;
            let body = [42u8; 7000];
            writer.stream_at("/Contents", body.to_vec())?;
            writer.stream_at("Data/Empty", Vec::new())?;
            assert!(writer.stream_at("data/links", b"duplicate".to_vec()).is_err());
            let bytes = writer.try_finish()?;
            let read = CompoundFile::open(&bytes)?;
            assert_eq!(read.root().clsid, [42; 16]);
            assert_eq!(read.entries[read.find("DATA")?].clsid, [4; 16]);
            assert_eq!(read.sector_size(), sector_size);
            assert_eq!(read.path(read.find("data/links")?).as_deref(), Some("Data/Links"));
            assert_eq!(read.read_path("data/links")?, b"small stream");
            assert_eq!(read.read_path("Data/Empty")?, []);
            assert_eq!(read.read_path("Contents")?, body);
            assert!(read.has_stream("Data/Links"));
            assert!(!read.has_stream("Data"));
            assert!(has_entry_named(&bytes, "links", &Limits::default()));
            assert_eq!(read.walk().len(), 4);
            read.validate_root_chain()?;
        }
        Ok(())
    }

    #[test]
    fn a_stream_cap_is_checked_before_any_bytes_are_copied() -> Result<()> {
        let bytes = write_streams(Version::V3, &[("Body", &[5; 7777]), ("Sidecar", b"tiny")])?;
        let read = CompoundFile::open_with(&bytes, Limits { stream: 100, ..Limits::default() })?;
        let body = read.find("Body")?;
        assert!(matches!(read.read(body), Err(Error::LimitExceeded(_))));
        assert!(matches!(read.read_path_capped("Sidecar", 3), Err(Error::LimitExceeded(_))));
        assert!(read.copy_stream_range(body, u64::MAX, 1, std::io::sink()).is_err());
        assert!(read.copy_stream_range(body, 7775, 3, std::io::sink()).is_err());
        let mut output = Vec::new();
        assert!(matches!(read.copy_stream_range(body, 500, 101, &mut output), Err(Error::LimitExceeded(_))));
        assert!(output.is_empty());
        read.copy_stream_range(body, 500, 33, &mut output)?;
        assert_eq!(output, [5; 33]);
        assert!(matches!(CompoundFile::open_with(&bytes, Limits { directory: 1, ..Limits::default() }), Err(Error::LimitExceeded(_))));
        Ok(())
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn textutil_documents_with_unused_mini_fat_remain_readable() -> Result<()> {
        use std::process::{Command, Stdio};
        let mut process = Command::new("/usr/bin/textutil")
            .args(["-convert", "doc", "-format", "txt", "-stdin", "-stdout"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()?;
        process.stdin.take().ok_or_else(|| invalid("textutil stdin is unavailable"))?.write_all(b"Skaf compound compatibility")?;
        let output = process.wait_with_output()?;
        if !output.status.success() {
            return Err(invalid("textutil could not generate a Word document"));
        }
        let before = output.stdout[60..68].to_vec();
        let file = CompoundFile::open(&output.stdout)?;
        let word = file.read_path("WordDocument")?;
        assert!(word.starts_with(&[0xec, 0xa5]));
        assert_eq!(output.stdout[60..68], before);
        Ok(())
    }

    #[test]
    fn seekable_input_reads_metadata_and_selected_range_without_copying_payload() -> Result<()> {
        use std::sync::{
            Arc,
            atomic::{AtomicUsize, Ordering::Relaxed},
        };
        struct Count {
            inner: Cursor<Vec<u8>>,
            total: Arc<AtomicUsize>,
        }
        impl Read for Count {
            fn read(&mut self, out: &mut [u8]) -> std::io::Result<usize> {
                let count = self.inner.read(out)?;
                self.total.fetch_add(count, Relaxed);
                Ok(count)
            }
        }
        impl Seek for Count {
            fn seek(&mut self, offset: SeekFrom) -> std::io::Result<u64> {
                self.inner.seek(offset)
            }
        }
        let bytes = write_streams(Version::V3, &[("Body", &vec![7; 4 << 20])])?;
        let total = Arc::new(AtomicUsize::new(0));
        let input = Count { inner: Cursor::new(bytes), total: total.clone() };
        let read = CompoundFile::open_reader(input, Limits::default())?;
        let mut prefix = Vec::new();
        read.copy_stream_range(read.find("Body")?, 10, 23, &mut prefix)?;
        assert_eq!(prefix, [7; 23]);
        let fetched = total.load(Relaxed);
        assert!(fetched < 512 << 10, "read {fetched} bytes");
        Ok(())
    }

    #[test]
    fn allocation_validation_accepts_legacy_padding_and_rejects_bad_indices() {
        for (size, version) in [(512, 3u8), (4096, 4)] {
            let tail = 3 * size - 4;
            let mut bytes = vec![0; 5 * size];
            bytes[..8].copy_from_slice(&SIGNATURE);
            bytes[26] = version;
            bytes[44] = 1;
            bytes[68] = 1;
            bytes[80..512].fill(0xff);
            bytes[tail..tail + 4].copy_from_slice(&ENDOFCHAIN.to_le_bytes());
            assert!(check(&bytes).is_ok());
            assert!(check(&bytes[..tail]).is_err());
            bytes[tail..tail + 4].copy_from_slice(&1u32.to_le_bytes());
            assert!(check(&bytes).is_err());
            bytes[tail..tail + 4].copy_from_slice(&ENDOFCHAIN.to_le_bytes());
            bytes[2 * size + 4] = 2;
            assert!(check(&bytes).is_err());
        }
        assert!(check(b"not compound").is_ok());
    }
}
