//! Local Baya PDF automation for batch jobs and the CLI. Pages are one-based and
//! coordinates are in points from the top left of the displayed page.

#![deny(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::unimplemented, clippy::todo, clippy::unreachable)]

mod a11y;
mod appearance;
mod batch;
mod bates;
mod comments;
mod content;
mod conventions;
pub mod file_access;
mod forms;
mod links;
mod measure;
mod model3d;
mod model_render;
mod ocr_engines;
#[cfg(not(target_arch = "wasm32"))]
mod ocr_models;
mod print_colour;
mod printing;
mod redact;
mod signing;
mod text_cache;
mod tools;

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use baya_pdf_engine::{BlockKey, CombineSource, DocId, Document, Edit, Session, TextBlock, block_overlapping, commands};
use baya_pdf_render::{PageRenderer, PageText, RenderConfig, RenderRequest, RequestKind};
use serde_json::{Value, json};

pub use baya_pdf_render::Pixels;
pub use tools::{ToolDef, tools};

use text_cache::TextCache;

mod assemble;
mod bookmark_io;
mod dispatch;
mod documents;
mod error;
mod json;
mod pages;
mod paths;

#[cfg(test)]
use baya_pdf_engine::input::MAX_INPUT_BYTES as MAX_INPUT;
pub use dispatch::Content;
pub use error::ToolError;
use error::{Result, failed};
pub(crate) use json::destination;
pub use json::view_rect;
use json::{Args, info, summary};
use pages::{DEFAULT_DPI, MAX_DPI, encode_png, rendered_content};
#[cfg(test)]
use pages::{FIND_FIRST_BATCH, FIND_MAX_WARNING_BYTES, FIND_MAX_WARNINGS, extract_parallel};
use paths::{child, lexical, write_atomic};
pub(crate) use paths::{read_input, read_input_bytes};

struct OcrReview {
    handle: u64,
    guard: baya_pdf_engine::ocr::OcrGuard,
    pages: Vec<baya_pdf_engine::ocr::OcrPage>,
}

/// A headless Baya PDF session driven by tool calls.
#[derive(Default)]
pub struct Automation {
    session: Session,
    root: Option<PathBuf>,
    /// The read and write folders of `--automation-read-root` / `--automation-write-root`.
    roots: Option<Arc<file_access::AutomationRoots>>,
    /// Synchronous renderers, rebuilt when a document's working bytes change.
    renderers: HashMap<DocId, (Arc<Vec<u8>>, PageRenderer)>,
    /// Extracted page text, under one memory budget across all open documents.
    texts: TextCache,
    /// The paragraphs of the last `text_paragraphs` listing of each page, so a paragraph number
    /// keeps naming that paragraph after edits regroup the page (#2516).
    listed: HashMap<(DocId, usize), Vec<BlockKey>>,
    /// Documents that lost a listing to the cap. A page of one with no listing is refused rather
    /// than read as "a number is a position", which the page may no longer match.
    evicted: HashSet<DocId>,
    /// Review sessions held for `ocr_words` (a guard and the pages read), by document.
    ocr_reviews: HashMap<DocId, OcrReview>,
    next_ocr_review: u64,
    /// What object_copy copied, for object_paste into any open document.
    objects_clipboard: Option<baya_pdf_engine::ObjectClipboard>,
    /// The header and footer ids handed out, by document (see `documents::HeaderFooterIds`).
    header_footer_ids: HashMap<DocId, documents::HeaderFooterIds>,
    /// The last serial a header and footer id was given; none is given twice.
    last_header_footer: u64,
}

impl Automation {
    pub fn new() -> Self {
        Self { session: Session::new(), ..Self::default() }
    }
    pub fn with_root(self, root: impl Into<PathBuf>) -> std::io::Result<Self> {
        let folder = root.into().canonicalize()?;
        if folder.is_dir() {
            return Ok(Self { root: Some(folder), ..self });
        }
        Err(std::io::Error::new(std::io::ErrorKind::InvalidInput, "the root must be a folder"))
    }
    pub fn with_automation_roots(self, roots: Option<Arc<file_access::AutomationRoots>>) -> Self {
        Self { roots, ..self }
    }
    pub fn with_clock(self, clock: fn() -> i64) -> Self {
        Self { session: self.session.with_clock(clock), ..self }
    }
    pub fn with_xfa_time_scale(self, factor: u32) -> Self {
        Self { session: self.session.with_xfa_time_scale(factor), ..self }
    }
    pub fn with_wall_clock(self, clock: fn() -> i64, utc_offset: fn() -> i64) -> Self {
        Self { session: self.session.with_wall_clock(clock, utc_offset), ..self }
    }
    pub fn session(&self) -> &Session {
        &self.session
    }
    pub fn write_output(&self, path: &str, bytes: &[u8]) -> Result<PathBuf> {
        let file = self.resolve(path, true)?;
        if self.root.is_none()
            && self.roots.is_none()
            && let Ok(meta) = std::fs::metadata(&file)
            && !meta.is_dir()
            && !meta.is_file()
        {
            std::fs::write(&file, bytes).map_err(|err| failed(format!("{path}: {err}")))?;
        } else {
            write_atomic(&file, bytes)?
        }
        Ok(file)
    }
}
#[cfg(test)]
mod tests;
