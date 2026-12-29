use std::{borrow::Cow, sync::Arc};

use layout::{
    LayoutOptions, NumeralMode,
    display::{DisplayOptions, MarkupOptions},
};

use crate::imposition::Imposition;

/// Plan errors occur before any page is sent to the PDF writer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum SheetError {
    #[error("Select up to 5000 logical pages for one print job")]
    PageCapacity,
    #[error("Check the width and height of the print sheet")]
    Dimensions,
    #[error("Choose 1, 2, 4, 6, 9 or 16 pages per sheet")]
    UnsupportedGrid,
}

#[derive(Debug, Clone, PartialEq, thiserror::Error)]
pub enum PdfError<Detail = String> {
    #[error("PDF writing failed: {0}")]
    Plan(#[from] SheetError),
    #[error("Add a page before exporting the document")]
    NoPages,
    #[error("page {0} does not exist")]
    BadPage(usize),
    #[error("PDF writing failed: {0}")]
    Write(Detail),
}
// Planning uses fixed diagnostics. Only materialize an owned message if
// the caller propagates the failure across the public export boundary.
impl From<PdfError<&'static str>> for PdfError {
    fn from(reason: PdfError<&'static str>) -> Self {
        match reason {
            PdfError::Plan(reason) => Self::Plan(reason),
            PdfError::NoPages => Self::NoPages,
            PdfError::BadPage(n) => Self::BadPage(n),
            PdfError::Write(text) => Self::Write(String::from(text)),
        }
    }
}

pub const WATERMARK_MAX_CHARS: usize = 200;

/// Select the content, document properties and sheet arrangement for PDF export.
#[derive(Clone, Debug)]
pub struct PdfOptions {
    /// Zero-based layout page indices, in output order. None selects every page.
    pub pages: Option<Vec<usize>>,
    pub numeral: NumeralMode,
    pub bookmark_error: Option<Arc<str>>,
    pub revisions: MarkupOptions,
    pub comments: bool,
    pub include_markup: bool,

    /// Overrides for the document title and author.
    pub title: Option<String>,
    pub author: Option<String>,
    pub tagged: bool,
    pub links: bool,
    pub compress: bool,
    /// Use the embedded TrueType horizontal metrics for Word-compatible text selection.
    pub word_line_metrics: bool,

    /// Requested paper dimensions in points. Each sheet turns to fit its content.
    pub paper: Option<(f32, f32)>,
    pub imposition: Imposition,
    /// Repeat sheets or booklet pairs, retaining any blank sides.
    pub sheet_copies: u32,
    pub sheet_collate: bool,
}

impl PdfOptions {
    pub(crate) fn selected_pages(&self, available: usize) -> Result<Cow<'_, [usize]>, PdfError> {
        if let Some(requested) = &self.pages {
            if requested.is_empty() {
                return Err(PdfError::NoPages);
            }
            for &page in requested {
                if page >= available {
                    return Err(PdfError::BadPage(page.saturating_add(1)));
                }
            }
            return Ok(Cow::Borrowed(requested));
        }
        if available > 0 { Ok(Cow::Owned((0..available).collect())) } else { Err(PdfError::NoPages) }
    }

    /// Repeated print layouts share logical tag positions. Skip a structure tree
    /// for copy jobs so one content reference cannot identify multiple sheets.
    pub(crate) fn tagged_output(&self) -> bool {
        self.tagged && self.sheet_copies <= 1
    }

    /// The display used for both PDF output and its font coverage checks.
    pub fn display_options(&self) -> DisplayOptions {
        let mut display = DisplayOptions { markup: self.include_markup, revisions: self.revisions.clone(), ..DisplayOptions::default() };
        display.marks = false;
        display.placeholders = false;
        display.dim_body = false;
        display.dim_header = false;
        display
    }

    /// Use page reference results from final pagination and optionally show
    /// comments in the margin.
    pub fn layout_options(&self) -> LayoutOptions {
        LayoutOptions {
            output_page_refs: true,
            comment_balloons: self.comments,
            numeral: self.numeral,
            bookmark_error: self.bookmark_error.clone(),
            hide_marked: self.revisions.hidden_deletions(),
            hide_deleted: !self.include_markup,
            ..LayoutOptions::default()
        }
    }
}

impl Default for PdfOptions {
    fn default() -> Self {
        Self {
            pages: None,
            title: None,
            author: None,
            include_markup: false,
            comments: false,
            paper: None,
            bookmark_error: None,
            numeral: NumeralMode::Arabic,
            revisions: MarkupOptions::default(),
            tagged: true,
            links: true,
            compress: true,
            word_line_metrics: false,
            imposition: Imposition::Single,
            sheet_collate: true,
            sheet_copies: 1,
        }
    }
}
