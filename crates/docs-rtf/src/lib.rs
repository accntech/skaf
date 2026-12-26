//! Read and write Rich Text Format for Skaf Docs.
#![forbid(unsafe_code)]

mod dates;
mod encoding;
mod lexer;
mod neutral;
mod output;

pub mod codepage {
    pub use skaf_code_pages::*;
}

#[cfg(feature = "doc")]
#[path = "document/mod.rs"]
pub mod doc;
#[cfg(not(feature = "doc"))]
#[allow(dead_code)]
#[path = "document/mod.rs"]
mod doc;

pub use dates::{date_words, dttm_to_iso, iso_date, iso_to_dttm};
pub use encoding::TextDecoder;
pub use lexer::{Escape, Token, Tokens, is_rtf};
pub use neutral::{Align, Block, Cell, CharFmt, Document, NotRtf, Para, Run, Table, VertAlign, read, write, write_text_only};
pub use output::{OutlineWriter, esc, esc_font, push_esc};

pub const MAX_GROUPS: usize = 512;
pub const MAX_FONTS: usize = 4096;
pub const MAX_COLORS: usize = 4096;
pub const MAX_FONT_NAME: usize = 256;
pub const LINE_BREAK: char = '\n';
pub const PAGE_BREAK: char = '\x0c';
pub const COLUMN_BREAK: char = '\x0e';
