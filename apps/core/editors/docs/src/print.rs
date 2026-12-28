//! Snapshot and PDF rendering for printing an open Docs tab.
use anyhow::{Context, Result};
use serde_json::json;
use skaf_docs_engine::{
    Prefs, Session,
    doc::Document,
    layout::{DocLayout, NumeralMode},
};

/// Isolated snapshot of a Docs session for background print rendering.
#[derive(Clone)]
pub struct PrintSource {
    doc: Document,
    prefs: Prefs,
    numeral: NumeralMode,
}

impl PrintSource {
    pub fn capture(session: &Session) -> Self {
        Self::from_document(session, session.doc.clone())
    }

    pub fn from_document(session: &Session, doc: Document) -> Self {
        Self {
            doc,
            prefs: session.prefs.clone(),
            numeral: session.view.numeral,
        }
    }

    /// True when the document contains comments or tracked changes.
    pub fn has_markup(&self) -> bool {
        !self.doc.comments.is_empty() || !self.doc.revisions.is_empty()
    }

    pub fn print_markup(&self) -> bool {
        self.prefs.print_markup
    }

    /// Render the document as a PDF for physical printing (`links = false`) or Save as PDF (`links = true`).
    pub fn render_pdf(&self, markup: bool, links: bool) -> Result<Vec<u8>> {
        let mut session = Session::new(self.doc.clone());
        session.prefs = self.prefs.clone();
        session.view.numeral = self.numeral;
        let params = json!({ "markup": markup });
        let (bytes, _) = if links {
            session.print_pdf(&params)
        } else {
            session.print_job_pdf(&params)
        }
        .map_err(anyhow::Error::msg)
        .context("Couldn’t prepare the document for printing.")?;
        if links {
            crate::pdf::word_line_metrics(bytes)
        } else {
            Ok(bytes)
        }
    }
}

/// Zero-based page indices covered by a non-empty text selection spanning 2 or more pages.
pub fn selected_pages(session: &Session, layout: &DocLayout) -> Vec<usize> {
    if session.sel.is_collapsed() {
        return Vec::new();
    }
    let (first, last) = session.current_pages(layout);
    if last > first {
        (first..=last).collect()
    } else {
        Vec::new()
    }
}
