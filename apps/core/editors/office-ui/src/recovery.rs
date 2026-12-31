//! Keep a recoverable Office edit session even when the package cannot yet be saved.
use crate::document::{CellKind, DraftValue, Kind, MAX_BYTES, Target, read_local};
use anyhow::{Context as _, Result, ensure};
use gpui::{App, Global, Task};
use serde::{Deserialize, Serialize};
use std::{
    io::Write,
    path::{Path, PathBuf},
    sync::Arc,
};
use tempfile::{NamedTempFile, TempPath};

pub const EXTENSION: &str = "skaf-recovery";
const HEADER: &[u8] = b"Skaf Office recovery 1\n";
const MAX_STATE_BYTES: usize = 64 << 20;

#[derive(Clone, Default, PartialEq, Eq)]
pub(crate) struct Config {
    pub(crate) minutes: u8,
    pub(crate) folder: Option<PathBuf>,
}

impl Global for Config {}

pub fn configure(minutes: u8, folder: Option<PathBuf>, cx: &mut App) {
    let config = Config { minutes, folder };
    if cx.try_global::<Config>() != Some(&config) {
        cx.set_global(config);
    }
}

#[derive(Default)]
pub(crate) struct Recovery {
    pub(crate) timer: Option<Task<()>>,
    pub(crate) last: Option<(Stamp, TempPath)>,
}

#[derive(Clone, PartialEq)]
pub(crate) struct Stamp {
    pub(crate) revision: u64,
    pub(crate) view: ViewState,
}

#[derive(Clone, Serialize, Deserialize, PartialEq)]
pub(crate) struct ViewState {
    pub(crate) index: usize,
    pub(crate) origin: (u32, u32),
    pub(crate) selection: Option<Target>,
    pub(crate) draft: Option<(String, DraftKind)>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) notes_draft: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) inline_shape: Option<u32>,
}

#[derive(Clone, Copy, Serialize, Deserialize, PartialEq)]
pub(crate) enum DraftKind {
    Text,
    Number,
    Boolean,
}

impl From<CellKind> for DraftKind {
    fn from(kind: CellKind) -> Self {
        match kind {
            CellKind::Text => Self::Text,
            CellKind::Number => Self::Number,
            CellKind::Boolean => Self::Boolean,
        }
    }
}

impl From<DraftKind> for CellKind {
    fn from(kind: DraftKind) -> Self {
        match kind {
            DraftKind::Text => Self::Text,
            DraftKind::Number => Self::Number,
            DraftKind::Boolean => Self::Boolean,
        }
    }
}

#[derive(Serialize, Deserialize)]
pub(crate) struct Manifest {
    pub(crate) kind: Kind,
    pub(crate) extension: String,
    pub(crate) view: ViewState,
    pub(crate) edits: Vec<(Target, DraftValue)>,
}

pub(crate) fn open(path: &Path) -> Result<(Manifest, Arc<[u8]>)> {
    let data = read_local(path, MAX_BYTES + MAX_STATE_BYTES as u64 + 64)?;
    let data = data
        .strip_prefix(HEADER)
        .context("This file is not a Skaf Office recovery file.")?;
    let size: [u8; 4] = data
        .get(..4)
        .context("The recovery file is incomplete.")?
        .try_into()?;
    let size = usize::try_from(u32::from_le_bytes(size))?;
    ensure!(
        size <= MAX_STATE_BYTES,
        "The recovery settings are too large."
    );
    let state = data
        .get(4..4 + size)
        .context("The recovery file is incomplete.")?;
    let manifest: Manifest =
        serde_json::from_slice(state).context("The recovery settings are invalid.")?;
    let source = &data[4 + size..];
    ensure!(
        !source.is_empty() && source.len() as u64 <= MAX_BYTES,
        "The recovered document has an invalid size."
    );
    Ok((manifest, Arc::from(source)))
}

pub(crate) struct Pending {
    file: NamedTempFile,
    destination: PathBuf,
}

impl Pending {
    pub(crate) fn write(folder: &Path, source: &[u8], state: &Manifest) -> Result<Self> {
        let state = serde_json::to_vec(state)?;
        ensure!(
            state.len() <= MAX_STATE_BYTES,
            "The recovery settings are too large."
        );
        std::fs::create_dir_all(folder)?;
        let mut file = tempfile::Builder::new()
            .prefix(".office-")
            .tempfile_in(folder)?;
        let token = file
            .path()
            .file_name()
            .and_then(|name| name.to_str())
            .and_then(|name| name.strip_prefix(".office-"))
            .context("Could not name the recovery file.")?;
        let destination = folder.join(format!("Recovered-{token}.{EXTENSION}"));
        file.write_all(HEADER)?;
        file.write_all(&u32::try_from(state.len())?.to_le_bytes())?;
        file.write_all(&state)?;
        file.write_all(source)?;
        file.as_file().sync_all()?;
        Ok(Self { file, destination })
    }

    pub(crate) fn publish(self) -> Result<TempPath> {
        self.file.persist_noclobber(&self.destination)?;
        Ok(TempPath::try_from_path(self.destination)?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn publishes_complete_recovery_and_cleans_up_when_the_editor_releases_it() -> Result<()> {
        let folder = tempfile::tempdir()?;
        let pending = Pending::write(
            folder.path(),
            b"Office source",
            &Manifest {
                kind: Kind::Workbook,
                extension: "xlsx".to_owned(),
                view: ViewState {
                    index: 1,
                    origin: (2, 3),
                    selection: Some(Target::Cell(1, 2, 3)),
                    draft: Some(("draft".to_owned(), DraftKind::Text)),
                    notes_draft: None,
                    inline_shape: None,
                },
                edits: vec![(Target::Cell(1, 2, 3), DraftValue::Number(4.))],
            },
        )?;
        let published = pending.publish()?;
        let (manifest, source) = open(&published)?;
        assert_eq!(&*source, b"Office source");
        assert!(matches!(
            manifest.edits.as_slice(),
            [(Target::Cell(1, 2, 3), DraftValue::Number(4.))]
        ));
        assert!(matches!(manifest.view.draft, Some((text, DraftKind::Text)) if text == "draft"));
        let path = published.to_path_buf();
        drop(published);
        assert!(!path.exists());
        Ok(())
    }
}
