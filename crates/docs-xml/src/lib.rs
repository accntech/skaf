//! Bounded XML document processing for Skaf Docs.
#![forbid(unsafe_code)]
mod decode;
mod input;
mod model;
mod serialize;
pub mod value;
pub use decode::{entity, to_utf8, unescape};
pub use input::*;
pub use model::*;
pub use serialize::*;

#[derive(Clone, Debug, Eq, PartialEq, thiserror::Error)]
pub enum Error {
    #[error("No document element")]
    NoRoot,
    #[error("Document type declaration is disabled")]
    Doctype,
    #[error("Invalid encoding at byte {0}")]
    Encoding(usize),
    #[error("Invalid XML at byte {at}: {msg}")]
    Syntax { at: usize, msg: String },
    #[error("Undefined reference {name} at byte {at}")]
    UnknownEntity { at: usize, name: String },
    #[error("Exceeded XML byte limit ({0})")]
    TooLarge(usize),
    #[error("Exceeded XML nesting limit ({0})")]
    TooDeep(usize),
    #[error("Exceeded XML element limit ({0})")]
    TooManyElements(usize),
    #[error("Exceeded XML node limit ({0})")]
    TooManyNodes(usize),
    #[error("Element exceeds attribute limit ({0})")]
    TooManyAttrs(usize),
    #[error("Document exceeds attribute limit ({0})")]
    TooManyAttrsTotal(usize),
}
impl Error {
    pub fn is_limit(&self) -> bool {
        matches!(
            self,
            Self::TooDeep(_)
                | Self::TooManyNodes(_)
                | Self::TooLarge(_)
                | Self::TooManyElements(_)
                | Self::TooManyAttrs(_)
                | Self::TooManyAttrsTotal(_)
        )
    }
}

#[cfg(test)]
mod tests;
