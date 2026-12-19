//! Local letter generation. Recipient data belongs to the tab, never to the
//! saved template. Finishing in a separate session preserves the source history.
use anyhow::{Context, Result, ensure};
use serde_json::json;
use std::path::Path;
use wordcraft_engine::{
    Session,
    cmd::mailings::{MAX_TEXT_BYTES, MergeState},
    doc::Document,
    io,
};

pub fn read_recipients(path: &Path) -> Result<MergeState> {
    let bytes = io::read_regular_file_within(path, MAX_TEXT_BYTES as u64)
        .context("Choose a readable recipient list up to 64 MiB.")?;
    let csv = std::str::from_utf8(&bytes).context("Choose a UTF-8 CSV file.")?;
    let mut session = Session::new(Document::new());
    session.run("mailings.start", &json!({"kind":"letters"}))?;
    session.run(
        "mailings.recipients",
        &json!({"csv":csv.trim_start_matches('\u{feff}')}),
    )?;
    ensure!(
        !session.merge.rows.is_empty(),
        "The recipient list has no records."
    );
    Ok(session.merge)
}

pub fn merge_letters(template: &Session) -> Result<Document> {
    let mut result = Session::new(template.doc.clone());
    result.merge = template.merge.clone();
    result.run("mailings.finish", &json!({}))?;
    Ok(result.doc)
}
