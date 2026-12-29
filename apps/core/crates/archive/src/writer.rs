use crate::{Error, has_traversal_component};
use std::io::{Cursor, Seek, Write};
use zip::{CompressionMethod, ZipWriter, write::SimpleFileOptions};

#[derive(Debug, Clone, Copy, Eq, PartialEq)]
pub enum Compression {
    Stored,
    Deflated,
    Level(u8),
}

impl Compression {
    fn options(self) -> SimpleFileOptions {
        let options = SimpleFileOptions::default().last_modified_time(zip::DateTime::default());
        match self {
            Self::Stored => options.compression_method(CompressionMethod::Stored),
            Self::Deflated => Self::Level(6).options(),
            Self::Level(level) => options.compression_method(CompressionMethod::Deflated).compression_level(Some(i64::from(level.min(9)))),
        }
    }
}

pub struct Writer<W: Write + Seek = Cursor<Vec<u8>>> {
    inner: ZipWriter<W>,
    legacy: bool,
}

fn fail(error: impl std::fmt::Display) -> Error {
    Error::Write(error.to_string())
}

impl Default for Writer {
    fn default() -> Self {
        Self::to_writer(Cursor::default())
    }
}
impl Writer {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn legacy_utf8() -> Self {
        Self { legacy: true, ..Self::new() }
    }
    pub fn finish(self) -> Result<Vec<u8>, Error> {
        let mut bytes = self.inner.finish().map_err(fail)?.into_inner();
        if self.legacy {
            set_legacy_headers(&mut bytes)?;
        }
        Ok(bytes)
    }
}

impl<W: Write + Seek> Writer<W> {
    pub fn to_writer(destination: W) -> Self {
        Self { inner: ZipWriter::new(destination), legacy: false }
    }
    pub fn set_comment(&mut self, comment: &[u8]) -> Result<(), Error> {
        self.inner.set_raw_comment(comment.into()).map_err(fail)
    }
    pub(crate) fn copy_compressed<R: std::io::Read>(&mut self, entry: zip::read::ZipFile<'_, R>) -> Result<(), Error> {
        self.inner.raw_copy_file(entry).map_err(fail)
    }
    pub fn finish_into(self) -> Result<W, Error> {
        if self.legacy {
            return Err(fail("use finish for legacy UTF-8 headers"));
        }
        self.inner.finish().map_err(fail)
    }
    pub fn add_directory(&mut self, name: &str) -> Result<(), Error> {
        validate(name)?;
        self.inner.add_directory(name, Compression::Stored.options()).map_err(fail)
    }
    fn start(&mut self, name: &str, options: SimpleFileOptions) -> Result<(), Error> {
        validate(name)?;
        self.inner.start_file(name, options).map_err(fail)
    }
    pub fn add(&mut self, name: &str, data: &[u8], compression: Compression) -> Result<(), Error> {
        let zip64 = data.len() as u64 >= u64::from(u32::MAX) / 2;
        self.start(name, compression.options().large_file(zip64))?;
        self.inner.write_all(data).map_err(fail)
    }
    pub fn add_with(&mut self, name: &str, compression: Compression, write: impl FnOnce(&mut dyn Write) -> std::io::Result<()>) -> Result<(), Error> {
        self.start(name, compression.options().large_file(true))?;
        if let Err(error) = write(&mut self.inner) {
            self.inner.abort_file().map_err(fail)?;
            return Err(fail(error));
        }
        Ok(())
    }
    pub fn add_stored_aligned(&mut self, name: &str, data: &[u8], alignment: u16) -> Result<(), Error> {
        if !alignment.is_power_of_two() || alignment > 4096 {
            return Err(fail("alignment must be a power of two from 1 to 4096"));
        }
        self.start(name, Compression::Stored.options().with_alignment(alignment))?;
        self.inner.write_all(data).map_err(fail)
    }
}

fn validate(name: &str) -> Result<(), Error> {
    if has_traversal_component(name) {
        return Err(fail(format!("unsafe ZIP entry path: {name}")));
    }
    Ok(())
}

// The legacy profile uses the DOS host and the UTF-8 bit even for ASCII.
// Use the writer's indexed offsets so signatures in a payload are never changed.
fn set_legacy_headers(bytes: &mut [u8]) -> Result<(), Error> {
    let cursor = Cursor::new(&*bytes);
    let index = zip::ZipArchive::new(cursor).map_err(fail)?.metadata();
    for position in 0..index.len() {
        let file = index.entry(position).map_err(fail)?;
        let central = usize::try_from(file.central_header_start()).map_err(fail)?;
        let local = usize::try_from(file.header_start()).map_err(fail)?;
        let cd = bytes.get_mut(central..).and_then(|b| b.first_chunk_mut::<46>()).ok_or_else(|| fail("incomplete directory entry"))?;
        cd[4..6].copy_from_slice(&20u16.to_le_bytes());
        cd[9] |= 8;
        cd[38..42].fill(0);
        let classic = u16::from_le_bytes([cd[6], cd[7]]) < 45;
        if classic {
            cd[6..8].copy_from_slice(&20u16.to_le_bytes());
        }
        let entry = bytes.get_mut(local..).and_then(|b| b.first_chunk_mut::<30>()).ok_or_else(|| fail("incomplete local file header"))?;
        entry[7] |= 8;
        if classic {
            entry[4..6].copy_from_slice(&20u16.to_le_bytes());
        }
    }
    Ok(())
}
