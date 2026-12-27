//! Rebuild document tables from local inputs without linking the desktop workspace.
mod catalog;
mod code_pages;
mod english;
mod layout;
mod model;

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Context, Result, ensure};
use clap::{Args, Subcommand};

#[derive(Args)]
pub(crate) struct Options {
    /// Compare generated data with the current files without writing them.
    #[arg(long, global = true)]
    check: bool,
    #[command(subcommand)]
    generator: Generator,
}

#[derive(Subcommand)]
enum Generator {
    /// Build the automation directory from the Docs registry.
    Catalog,
    /// Build Windows, Mac Roman and DOS character tables.
    CodePages,
    /// Build spelling and hyphenation indexes from Moby Hyphenator II (files.zip).
    English { archive: PathBuf },
    /// Derive line-height rules from regular Times New Roman and Unicode 18 Blocks.txt.
    TwinMetrics { font: PathBuf, blocks: PathBuf },
    /// Build upright text ranges from Unicode 18 VerticalOrientation.txt.
    VerticalOrientation { data: PathBuf },
    #[command(flatten)]
    Model(model::Model),
}

impl Options {
    pub(crate) fn run(self, root: &Path) -> Result<()> {
        let check = self.check;
        match self.generator {
            Generator::Catalog => catalog::generate(root, check),
            Generator::CodePages => code_pages::generate(root, check),
            Generator::English { archive } => english::generate(root, &archive, check),
            Generator::TwinMetrics { font, blocks } => layout::metrics(root, &font, &blocks, check),
            Generator::VerticalOrientation { data } => layout::orientation(root, &data, check),
            Generator::Model(model) => model.run(root, check),
        }
    }
}

fn write(path: &Path, bytes: &[u8], check: bool) -> Result<()> {
    if check {
        let current = fs::read(path).with_context(|| format!("Cannot read {}", path.display()))?;
        ensure!(
            current == bytes,
            "{} is stale. Run again without --check",
            path.display()
        );
    } else {
        fs::write(path, bytes).with_context(|| format!("Cannot write {}", path.display()))?;
    }
    Ok(())
}

fn output(command: &mut Command) -> Result<String> {
    let result = command
        .output()
        .with_context(|| format!("Cannot start {command:?}"))?;
    ensure!(
        result.status.success(),
        "{command:?} failed ({}): {}",
        result.status,
        String::from_utf8_lossy(&result.stderr)
    );
    String::from_utf8(result.stdout).with_context(|| format!("Expected UTF-8 from {command:?}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_output_preserves_operation_and_io_cause() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("table");
        let error = write(&path, b"new", true).unwrap_err();
        assert_eq!(error.to_string(), format!("Cannot read {}", path.display()));
        let cause = error
            .source()
            .and_then(|source| source.downcast_ref::<std::io::Error>());
        assert_eq!(
            cause.map(std::io::Error::kind),
            Some(std::io::ErrorKind::NotFound)
        );
        Ok(())
    }

    #[test]
    fn checking_never_creates_or_replaces_files() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let file = dir.path().join("table");
        assert!(write(&file, b"new", true).is_err());
        assert!(!file.exists());
        write(&file, b"original", false)?;
        assert!(write(&file, b"new", true).is_err());
        write(&file, b"original", true)
    }
}
