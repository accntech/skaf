//! Skaf export pipeline for extracted text, artwork and table rules.
//! Each output format shares one reading order and layout analysis.
#![deny(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::unimplemented, clippy::todo, clippy::unreachable)]
mod as_docx;
mod as_html;
mod as_markdown;
mod as_rtf;
mod as_word;
mod clip;
mod flow;
mod layout;
mod pptx;
mod zip;

use as_docx::hex;
pub use as_docx::{docx, docx_with_language};
pub use as_html::{html, html_simple, html_simple_with_language, html_with_language};
pub use as_markdown::markdown;
pub use as_rtf::{rtf, rtf_with_title, rtf_with_title_checked};
pub use clip::{ClipBuilder, ClipSpan, ClipStyle, ClipText, MAX_CLIP_HTML_BYTES, MAX_CLIP_SPANS, MAX_CLIP_TEXT_BYTES, clip_html, font_family};
pub use docx::DocxError as DocxExportError;
#[cfg(test)]
use layout::tables;
pub use layout::{Block, Cell, Image, Page, Table};
pub use pptx::pptx;
pub use zip::Zip;

const MAX_MEDIA: usize = 1000;
#[derive(Default)]
struct MediaQuota {
    files: usize,
    bytes: usize,
}
impl MediaQuota {
    fn accept(&mut self, image: &Image) -> bool {
        let total = self.bytes.saturating_add(image.bytes.len());
        if image.bytes.is_empty() || self.files >= MAX_MEDIA || total > 512 << 20 {
            return false;
        }
        self.files += 1;
        self.bytes = total;
        true
    }
}

#[cfg(test)]
use {
    as_html::{allowed, base64},
    as_markdown::{emphasis, paragraph},
    flow::list_item,
    layout::{LOOKUP_STEPS, MAX_COLS, body_size},
};
#[cfg(test)]
mod tests;
