//! Capture the permitted operation on the interactive session. Workers open
//! the isolated copy and only publish after the last cancellation check.
use super::{
    OutputKind,
    plan::{Operation, Plan},
    publish::StagedOutput,
    split_plan::SplitPlan,
};
use crate::document;
use anyhow::{Context as _, Result, ensure};
use skaf_pdf_engine::{
    DocId, Document, Edit, Session, SplitBy,
    export::{ExportSource, Exporter},
};
use std::{
    io::Write as _,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

type EditingJob = Box<dyn FnOnce() -> Result<(Session, DocId), skaf_pdf_engine::EditError> + Send>;

pub(super) enum Snapshot {
    Edit(EditingJob),
    Render(ExportSource),
}

impl Snapshot {
    pub(super) fn capture(session: &Session, doc: &Document, kind: OutputKind) -> Result<Self> {
        if matches!(kind, OutputKind::Images | OutputKind::Text) {
            doc.check_copying()?;
            return Ok(Self::Render(doc.export_source()));
        }
        if kind == OutputKind::StaticCopy {
            ensure!(
                !doc.is_signed(),
                "This PDF has a digital signature. Keep the signed file intact."
            );
        }
        Ok(Self::Edit(Box::new(session.output_copy_job(doc.id)?)))
    }

    pub(super) fn for_editing(self) -> Result<(Session, DocId)> {
        let Self::Edit(open) = self else {
            anyhow::bail!("Couldn’t prepare the PDF output.");
        };
        Ok(open()?)
    }

    fn for_rendering(self) -> Result<Exporter> {
        let Self::Render(source) = self else {
            anyhow::bail!("Couldn’t prepare the page render.");
        };
        Ok(Exporter::from_source(source))
    }
}

pub(super) enum CompletedOutput {
    Tab(String, Arc<Vec<u8>>),
    Disk { path: PathBuf, count: usize },
}

pub(super) struct ImageDestination {
    pub path: PathBuf,
    pub replacement: Option<skaf_docs::SaveReplacement>,
}

pub(super) fn run_single_image(
    plan: Plan,
    source: Snapshot,
    destination: ImageDestination,
    open_files: &[PathBuf],
    cancelled: &AtomicBool,
) -> Result<CompletedOutput> {
    let Operation::Images(pages, dpi, format) = plan.operation else {
        anyhow::bail!("Choose a page to save as an image.");
    };
    let [page] = pages.as_slice() else {
        anyhow::bail!("Choose a folder to export multiple images.");
    };
    let ImageDestination { path, replacement } = destination;
    let folder = path
        .parent()
        .context("Choose a location to save the image.")?;
    let name = path
        .file_name()
        .and_then(|name| name.to_str())
        .context("Enter an image filename.")?;
    let resolved = path.canonicalize().ok();
    ensure!(
        !open_files.iter().any(|open| open == &path
            || resolved
                .as_ref()
                .is_some_and(|target| open.canonicalize().as_ref().ok() == Some(target))),
        "Choose a different filename from the open document."
    );
    ensure!(!cancelled.load(Ordering::Relaxed), OutputCancelled);
    let bytes = source
        .for_rendering()?
        .image(*page, dpi, format)
        .map_err(anyhow::Error::msg)?;
    if let Some(replacement) = replacement {
        ensure!(!cancelled.load(Ordering::Relaxed), OutputCancelled);
        replacement.publish_checked(&path, &bytes, || {
            ensure!(!cancelled.load(Ordering::Relaxed), OutputCancelled);
            Ok(())
        })?;
        return Ok(CompletedOutput::Disk { path, count: 1 });
    }
    let mut writer = StagedOutput::new(
        folder,
        &[super::OutputFile {
            name: name.to_owned(),
            detail: String::new(),
        }],
        open_files,
    )?;
    writer.stage(&bytes)?;
    ensure!(!cancelled.load(Ordering::Relaxed), OutputCancelled);
    writer.finish()
}

#[derive(Debug)]
pub(super) struct OutputCancelled;

impl std::fmt::Display for OutputCancelled {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("The output was cancelled.")
    }
}

impl std::error::Error for OutputCancelled {}

pub(super) fn run_output(
    plan: Plan,
    source: Option<Snapshot>,
    destination: Option<PathBuf>,
    open_files: Vec<PathBuf>,
    cancelled: &AtomicBool,
) -> Result<CompletedOutput> {
    run_output_with_cancellation(plan, source, destination, open_files, || {
        cancelled.load(Ordering::Relaxed)
    })
}

pub(super) fn run_output_with_cancellation(
    plan: Plan,
    source: Option<Snapshot>,
    destination: Option<PathBuf>,
    open_files: Vec<PathBuf>,
    mut is_cancelled: impl FnMut() -> bool,
) -> Result<CompletedOutput> {
    let mut check_cancelled = || {
        ensure!(!is_cancelled(), OutputCancelled);
        Ok::<_, anyhow::Error>(())
    };
    check_cancelled()?;
    let Plan { operation, files } = plan;
    if let Some(destination) = destination {
        if let Operation::Split(split, pattern) = operation {
            return split.run(
                source.context("The source PDF was closed.")?,
                &destination,
                &pattern,
                open_files,
                check_cancelled,
            );
        }
        let mut writer = StagedOutput::new(&destination, &files, &open_files)?;
        let source = source.context("The source PDF was closed.")?;
        match operation {
            Operation::Split(..) => {
                anyhow::bail!("Split output needs a separate destination for each file.")
            }
            Operation::Extract(pages) => {
                let (session, id) = source.for_editing()?;
                let bytes = session.extract(id, &pages)?;
                writer.stage(&bytes)?;
            }
            Operation::Images(pages, dpi, format) => {
                let mut exporter = source.for_rendering()?;
                for page in pages {
                    check_cancelled()?;
                    let bytes = exporter
                        .image(page, dpi, format)
                        .map_err(anyhow::Error::msg)?;
                    writer.stage(&bytes)?;
                }
            }
            Operation::Text(pages) => {
                let mut exporter = source.for_rendering()?;
                writer.stage_with(|file| {
                    let mut has_text = false;
                    for page in pages {
                        check_cancelled()?;
                        let text = exporter.text(page).map_err(anyhow::Error::msg)?;
                        has_text |= !text.trim().is_empty();
                        file.write_all(text.as_bytes())?;
                        file.write_all(b"\n\n")?;
                    }
                    ensure!(has_text, "The selected pages have no selectable text.");
                    Ok(())
                })?;
            }
            Operation::StaticCopy => {
                let (mut session, id) = source.for_editing()?;
                session.apply(
                    id,
                    Edit::Flatten {
                        comments: true,
                        fields: true,
                    },
                )?;
                let bytes = session.save_full_bytes(id)?;
                session.check_save(id, &bytes)?;
                writer.stage(&bytes)?;
            }
        }
        check_cancelled()?;
        return writer.finish();
    }
    let name = files
        .into_iter()
        .next()
        .context("No output file was selected.")?
        .name;
    let bytes = match operation {
        Operation::Extract(pages) => {
            let (session, id) = source
                .context("The source PDF was closed.")?
                .for_editing()?;
            session.extract(id, &pages)?
        }
        _ => anyhow::bail!("Choose an output folder first."),
    };
    check_cancelled()?;
    Ok(CompletedOutput::Tab(name, bytes))
}

impl SplitPlan {
    pub(super) fn run(
        self,
        source: Snapshot,
        destination: &Path,
        pattern: &str,
        mut protected_paths: Vec<PathBuf>,
        mut check_cancelled: impl FnMut() -> Result<()>,
    ) -> Result<CompletedOutput> {
        protected_paths.extend(self.sources.iter().cloned());
        let (session, id) = source.for_editing()?;
        let (rule, files) = self.parts(&session, id, pattern, true)?;
        let mut writer = StagedOutput::new(destination, &files, &protected_paths)?;
        stage_parts(&mut writer, &session, id, &rule, &mut check_cancelled)?;
        drop(session);

        for path in &self.sources {
            check_cancelled()?;
            (|| {
                let name = document::name(path);
                let bytes = skaf_pdf_engine::input::read(path)?;
                let mut session = document::session();
                let id = session.open(&name, None, Arc::new(bytes), None)?;
                let (rule, files) = self.parts(&session, id, pattern, false)?;
                writer.add_files(&files, &protected_paths)?;
                stage_parts(&mut writer, &session, id, &rule, &mut check_cancelled)
            })()
            .with_context(|| format!("Couldn’t split {}", document::name(path)))?;
        }
        check_cancelled()?;
        writer.finish()
    }
}

fn stage_parts(
    writer: &mut StagedOutput,
    session: &Session,
    id: DocId,
    by: &SplitBy,
    mut check_cancelled: impl FnMut() -> Result<()>,
) -> Result<()> {
    let mut parts = session.split_parts(id, by)?;
    loop {
        check_cancelled()?;
        let Some(part) = parts.next() else { break };
        let (_, _, bytes) = part?;
        writer.stage(&bytes)?;
    }
    Ok(())
}
