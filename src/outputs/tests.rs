mod cancellation;
mod files;

use super::{
    CompletedOutput, Operation, OutputFile, Plan, Snapshot, StagedOutput, output_name, parse_count,
    parse_pages, run_output,
};
use crate::document;
use anyhow::Result;
use baya_pdf_engine::{SplitBy, split_ranges};
use std::fs;
use std::sync::atomic::AtomicBool;

fn file(name: impl Into<String>) -> OutputFile {
    OutputFile {
        name: name.into(),
        detail: String::new(),
    }
}

fn source(pages: usize, kind: super::OutputKind) -> Result<Snapshot> {
    let mut session = document::session();
    let pdf = session.create_blank(612., 792., pages)?;
    let id = session.open_new("Source.pdf", pdf)?;
    let doc = session.get(id).unwrap();
    Snapshot::capture(&session, doc, kind)
}
