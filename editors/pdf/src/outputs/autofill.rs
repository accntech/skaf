use super::{OutputFile, StagedOutput, output_name, safe_default_stem};
use anyhow::{Context as _, Result};
use skaf_docs::{
    Session, Storage,
    mail::{self, MergeState},
};
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
};

pub(crate) fn save_pdfs(
    folder: &Path,
    template_name: &str,
    template: &Session,
    source: &MergeState,
    matches: &HashMap<String, usize>,
    included: &[bool],
    open_files: &[PathBuf],
) -> Result<usize> {
    let stem = Path::new(template_name)
        .file_stem()
        .and_then(|stem| stem.to_str())
        .map_or_else(|| "Document".into(), safe_default_stem);
    let storage = Storage::default();
    let digits = source.rows.len().to_string().len();
    let mut output: Option<StagedOutput> = None;
    let mut saved = 0;
    mail::for_each_autofill_document(template, source, matches, included, |row, document| {
        let record = row + 1;
        let suffix = format!(" - Record {record:0digits$}");
        let end = stem.floor_char_boundary(stem.len().min(255 - suffix.len() - ".pdf".len()));
        let stem = &stem[..end];
        let files = [OutputFile {
            name: output_name(&format!("{stem}{suffix}"), "pdf")?,
            detail: String::new(),
        }];
        let destination = match &mut output {
            Some(destination) => {
                destination.add_files(&files, open_files)?;
                destination
            }
            None => output.insert(StagedOutput::new(folder, &files, open_files)?),
        };
        let pdf = storage
            .pdf_bytes(&document)
            .with_context(|| format!("Couldn’t render the PDF for record {record}"))?;
        destination.stage(&pdf)?;
        saved += 1;
        Ok(())
    })?;
    output
        .context("The template's rules excluded every selected row.")?
        .finish()?;
    Ok(saved)
}
