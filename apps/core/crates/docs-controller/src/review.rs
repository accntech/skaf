//! Build a tracked copy from an original snapshot and a revised file.

use anyhow::{Context, Result};
use std::path::Path;

use crate::{Session, doc::Document};

#[derive(Clone, Copy)]
pub enum Action {
    Compare,
    Combine,
}

impl Action {
    pub fn command(self) -> &'static str {
        match self {
            Self::Compare => "review.compare",
            Self::Combine => "review.combine",
        }
    }
}

pub struct Comparison {
    pub document: Document,
    pub changes: u64,
    pub used_fallback: bool,
}

pub fn compare(
    original: Document,
    revised: &Path,
    author: String,
    action: Action,
) -> Result<Comparison> {
    let path = revised
        .to_str()
        .context("Choose a document with a valid filename.")?;
    let mut session = Session::new(original);
    session.author = author;
    let options = serde_json::json!({"path": path, "showIn": "new"});
    let summary = session.run(action.command(), &options)?;
    Ok(Comparison {
        document: session.doc,
        changes: summary["changes"].as_u64().unwrap_or_default(),
        used_fallback: summary["notHonoured"]
            .as_array()
            .is_some_and(|options| !options.is_empty()),
    })
}
