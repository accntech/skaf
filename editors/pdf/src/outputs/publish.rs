//! Staging avoids leaving a half-exported set when PDF rendering or encoding
//! fails. Persist without replacing a file someone creates while we work.
use super::{CompletedOutput, plan::OutputFile};
use crate::document;
use anyhow::{Context as _, Result, ensure};
use std::{
    collections::BTreeSet,
    io::Write as _,
    path::{Path, PathBuf},
};
use tempfile::{NamedTempFile, TempPath};

pub(super) struct StagedOutput {
    folder: PathBuf,
    destinations: Vec<PathBuf>,
    names: BTreeSet<String>,
    staged: Vec<TempPath>,
}

impl StagedOutput {
    pub(super) fn new(folder: &Path, files: &[OutputFile], open_files: &[PathBuf]) -> Result<Self> {
        let folder = folder
            .canonicalize()
            .context("The output folder is no longer available.")?;
        ensure!(folder.is_dir(), "Choose an output folder.");
        let mut output = Self {
            folder,
            destinations: Vec::new(),
            names: BTreeSet::new(),
            staged: Vec::new(),
        };
        output.add_files(files, open_files)?;
        Ok(output)
    }

    pub(super) fn add_files(&mut self, files: &[OutputFile], open_files: &[PathBuf]) -> Result<()> {
        let folder = &self.folder;
        let open_files: BTreeSet<_> = open_files
            .iter()
            .filter_map(|p| {
                let dir = p.parent()?.canonicalize().ok()?;
                Some(dir.join(p.file_name()?))
            })
            .collect();
        let destinations = files
            .iter()
            .map(|file| {
                ensure!(
                    self.names.insert(file.name.to_lowercase()),
                    "More than one output is named {}. Include the source name or page numbers in the filename pattern.",
                    file.name
                );
                let path = folder.join(&file.name);
                ensure!(
                    !open_files.contains(&path),
                    "Choose a different filename from the open document {}.",
                    file.name
                );
                match path.symlink_metadata() {
                    Ok(_) => anyhow::bail!(
                        "{} already exists. Change the filename or choose a different folder.",
                        file.name
                    ),
                    Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(path),
                    Err(error) => {
                        Err(error).with_context(|| format!("Couldn’t check {}", file.name))
                    }
                }
            })
            .collect::<Result<Vec<_>>>()?;
        ensure!(!destinations.is_empty(), "There are no files to save.");
        self.destinations.extend(destinations);
        Ok(())
    }

    pub(super) fn stage(&mut self, bytes: &[u8]) -> Result<()> {
        self.stage_with(|file| Ok(file.write_all(bytes)?))
    }

    pub(super) fn stage_with(
        &mut self,
        write: impl FnOnce(&mut NamedTempFile) -> Result<()>,
    ) -> Result<()> {
        let dest = self
            .destinations
            .get(self.staged.len())
            .context("More files were generated than expected.")?;
        let mut file = NamedTempFile::new_in(&self.folder)
            .with_context(|| format!("Couldn’t create {} in this folder", document::name(dest)))?;
        write(&mut file)?;
        file.as_file().sync_all()?;
        self.staged.push(file.into_temp_path());
        Ok(())
    }

    pub(super) fn finish(self) -> Result<CompletedOutput> {
        let count = self.destinations.len();
        ensure!(
            count == self.staged.len(),
            "Fewer files were generated than expected."
        );
        let path = if count == 1 {
            self.destinations[0].clone()
        } else {
            self.folder.clone()
        };
        for (written, (file, path)) in self.staged.into_iter().zip(self.destinations).enumerate() {
            file.persist_noclobber(&path).with_context(|| {
                let name = document::name(&path);
                if written == 0 {
                    format!("Couldn’t save {name}. Choose a new filename or folder and try again.")
                } else {
                    format!(
                        "Saved {written} of {count} files to {}. Couldn’t write {name}. The saved files are available in that folder.",
                        self.folder.display(),
                    )
                }
            })?;
        }
        Ok(CompletedOutput::Disk { path, count })
    }
}
