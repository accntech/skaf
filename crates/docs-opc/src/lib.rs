//! Read and write OPC document containers with caller-defined resource limits.
#![forbid(unsafe_code)]
mod input;
mod metadata;
mod names;
mod output;
pub use input::*;
pub use metadata::*;
pub use names::*;
pub use output::*;
#[cfg(feature = "test-support")]
pub use skaf_docs_archive::zip64_entry_count_sample;
pub const RT_BASE: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships/";
pub const NS_RELATIONSHIPS: &str = "http://schemas.openxmlformats.org/package/2006/relationships";
pub const NS_CONTENT_TYPES: &str = "http://schemas.openxmlformats.org/package/2006/content-types";
pub const CT_RELATIONSHIPS: &str = "application/vnd.openxmlformats-package.relationships+xml";
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Oversized {
    Skip,
    Refuse,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Limits {
    pub max_part: u64,
    pub max_total: u64,
    pub max_work: u64,
    pub oversized: Oversized,
    directory: skaf_docs_archive::Limits,
}

#[derive(Clone, Debug)]
struct ReadMeter {
    max_part: u64,
    allowance: skaf_docs_archive::Budget,
}

impl Limits {
    fn metered(self) -> ReadMeter {
        ReadMeter { max_part: self.max_part, allowance: skaf_docs_archive::Budget::new("OPC package", self.max_total) }
    }

    pub const fn new(max_entries: usize, max_part: u64, max_total: u64) -> Self {
        // The package tracks materialized bytes and skipped work itself.
        Self {
            directory: skaf_docs_archive::Limits::new(max_entries as u64, u64::MAX),
            max_part,
            max_total,
            max_work: max_total,
            oversized: Oversized::Refuse,
        }
    }
}
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum Error {
    #[error("invalid ZIP package: {0}")]
    Zip(String),
    #[error("package declares {declared} entries (limit {limit})")]
    TooManyEntries { declared: u64, limit: u64 },
    #[error("too many end of central directory records (limit {0})")]
    TooManyEndRecords(usize),
    #[error("{part} is larger than {limit} bytes")]
    PartTooLarge { part: String, limit: u64 },
    #[error("package is larger than {limit} bytes")]
    PackageTooLarge { limit: u64 },
    #[error("{part}: {error}")]
    Xml {
        part: String,
        #[source]
        error: skaf_docs_xml::Error,
    },
    #[error("cannot write document package: {0}")]
    Write(String),
}
impl Error {
    pub fn is_limit(&self) -> bool {
        match self {
            Self::Xml { error, .. } => error.is_limit(),
            Self::Zip(_) | Self::Write(_) => false,
            _ => true,
        }
    }
}
impl From<skaf_docs_archive::Error> for Error {
    fn from(e: skaf_docs_archive::Error) -> Self {
        use skaf_docs_archive::Error as Source;
        match e {
            Source::TooManyEntries { declared, limit } => Self::TooManyEntries { declared, limit },
            Source::TooManyEndRecords(n) => Self::TooManyEndRecords(n),
            Source::EntryTooLarge { name, limit } => Self::PartTooLarge { part: name, limit },
            Source::BudgetSpent { limit, .. } => Self::PackageTooLarge { limit },
            Source::Write(msg) => Self::Write(msg),
            _ => Self::Zip(e.to_string()),
        }
    }
}
pub fn check_entry_count(bytes: &[u8], max_entries: u64) -> Result<(), Error> {
    Ok(skaf_docs_archive::check_entry_count(bytes, max_entries)?)
}

#[cfg(test)]
mod tests;
