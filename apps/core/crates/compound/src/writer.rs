//! Build compound files incrementally so borrowed stream contents can be written directly.
use crate::{Error, Result, validate_name};
use std::io::{Cursor, Write};
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Version {
    V3,
    #[default]
    V4,
}

impl From<Version> for cfb::Version {
    fn from(value: Version) -> Self {
        match value {
            Version::V3 => Self::V3,
            Version::V4 => Self::V4,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct NodeId(pub usize);

pub struct Writer {
    file: Result<cfb::CompoundFile<Cursor<Vec<u8>>>>,
    paths: Vec<PathBuf>,
}

impl Default for Writer {
    fn default() -> Self {
        Self::new(Version::default())
    }
}

impl Writer {
    pub const ROOT: NodeId = NodeId(0);

    pub fn new(version: Version) -> Self {
        Self {
            file: cfb::CompoundFile::create_with_version(version.into(), Cursor::new(Vec::new())).map_err(Error::from),
            paths: vec![PathBuf::from("/")],
        }
    }

    fn path(&self, parent: NodeId, name: &str) -> Result<PathBuf> {
        validate_name(name)?;
        let directory = self.paths.get(parent.0).ok_or_else(|| Error::NotFound(format!("entry {}", parent.0)))?;
        Ok(directory.join(name))
    }

    fn add_storage(&mut self, path: &Path, clsid: [u8; 16]) -> Result<()> {
        let file = self.file.as_mut().map_err(|error| error.clone())?;
        if file.exists(path) {
            return Err(Error::BadName(path.display().to_string()));
        }
        file.create_storage(path)?;
        file.set_storage_clsid(path, uuid::Uuid::from_bytes_le(clsid)).map_err(Error::from)
    }

    fn add_stream(&mut self, path: &Path, contents: &[u8]) -> Result<()> {
        let file = self.file.as_mut().map_err(|error| error.clone())?;
        if file.exists(path) {
            return Err(Error::BadName(path.display().to_string()));
        }
        let mut stream = file.create_new_stream(path)?;
        stream.write_all(contents)?;
        stream.flush().map_err(Error::from)
    }

    fn remember(&mut self, path: PathBuf) -> NodeId {
        let id = NodeId(self.paths.len());
        self.paths.push(path);
        id
    }

    pub fn storage(&mut self, parent: NodeId, name: &str, clsid: [u8; 16]) -> Result<NodeId> {
        let path = self.path(parent, name)?;
        self.add_storage(&path, clsid)?;
        Ok(self.remember(path))
    }

    pub fn stream(&mut self, parent: NodeId, name: &str, data: Vec<u8>) -> Result<NodeId> {
        let path = self.path(parent, name)?;
        self.add_stream(&path, &data)?;
        Ok(self.remember(path))
    }

    fn write_at(&mut self, name: &str, contents: &[u8]) -> Result<PathBuf> {
        let mut components = name.split('/').filter(|part| !part.is_empty()).peekable();
        let mut path = PathBuf::from("/");
        while let Some(part) = components.next() {
            validate_name(part)?;
            path.push(part);
            if components.peek().is_none() {
                self.add_stream(&path, contents)?;
                return Ok(path);
            }
            let file = self.file.as_mut().map_err(|error| error.clone())?;
            if !file.is_storage(&path) {
                file.create_storage(&path)?;
            }
        }
        Err(Error::BadName(name.to_owned()))
    }

    pub fn stream_at(&mut self, path: &str, data: Vec<u8>) -> Result<NodeId> {
        let path = self.write_at(path, &data)?;
        Ok(self.remember(path))
    }

    pub fn set_clsid(&mut self, id: NodeId, clsid: [u8; 16]) {
        if let (Some(path), Ok(file)) = (self.paths.get(id.0), &mut self.file)
            && file.is_storage(path)
            && let Err(error) = file.set_storage_clsid(path, uuid::Uuid::from_bytes_le(clsid))
        {
            self.file = Err(Error::from(error));
        }
    }

    pub fn try_finish(self) -> Result<Vec<u8>> {
        let mut file = self.file?;
        file.flush()?;
        Ok(file.into_inner().into_inner())
    }

    /// Legacy writer API for callers that already checked each write.
    pub fn finish(self) -> Vec<u8> {
        self.try_finish().unwrap_or_default()
    }
}

pub fn write_streams(version: Version, streams: &[(&str, &[u8])]) -> Result<Vec<u8>> {
    let mut writer = Writer::new(version);
    for (path, contents) in streams {
        writer.write_at(path, contents)?;
    }
    writer.try_finish()
}
