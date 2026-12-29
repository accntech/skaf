//! Write a complete, private recovery file before publishing it.
use anyhow::{Context, Result};
use std::{
    io::Write,
    path::{Path, PathBuf},
};
use tempfile::{NamedTempFile, TempPath};

pub enum Format {
    Pdf,
    Docx,
}

pub struct Pending {
    file: NamedTempFile,
    destination: PathBuf,
}

impl Pending {
    pub fn write(folder: &Path, format: Format, bytes: &[u8]) -> Result<Self> {
        const PREFIX: &str = ".pending-";
        let suffix = match format {
            Format::Pdf => ".pdf",
            Format::Docx => ".docx",
        };
        let mut file = tempfile::Builder::new().prefix(PREFIX).suffix(suffix).tempfile_in(folder)?;
        let token = file
            .path()
            .file_name()
            .and_then(|name| name.to_str())
            .and_then(|name| name.strip_prefix(PREFIX))
            .context("Invalid recovery filename.")?;
        let destination = folder.join(format!("Recovered-{token}"));
        file.write_all(bytes)?;
        file.as_file().sync_all()?;
        Ok(Self { file, destination })
    }

    pub fn publish(self) -> Result<TempPath> {
        self.file.persist_noclobber(&self.destination)?;
        Ok(TempPath::try_from_path(self.destination)?)
    }
}
