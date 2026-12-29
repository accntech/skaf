//! ZIP containers used by the Skaf document readers and writers.
#![forbid(unsafe_code)]
mod archive;
mod directory;
mod writer;
pub use archive::{Archive, Limits, open_zip};
#[cfg(any(test, feature = "test-support"))]
pub use directory::zip64_entry_count_sample;
pub use directory::{check_entry_count, stored_mimetype};
pub use writer::{Compression, Writer};

/// Word packages can contain thousands of parts, but their ZIP indexes are bounded.
pub const OFFICE_MAX_ZIP_ENTRIES: u64 = 20_000;

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum Error {
    #[error("invalid ZIP directory: {0}")]
    NotZip(String),
    #[error("ZIP directory declares {declared} entries (limit {limit})")]
    TooManyEntries { declared: u64, limit: u64 },
    #[error("too many ZIP end of central directory records (limit {0})")]
    TooManyEndRecords(usize),
    #[error("{name} is larger than {limit} bytes")]
    EntryTooLarge { name: String, limit: u64 },
    #[error("reading {name} exceeds the archive budget of {limit} bytes")]
    BudgetSpent { name: String, limit: u64 },
    #[error("{name}: {msg}")]
    Entry { name: String, msg: String },
    #[error("cannot write ZIP: {0}")]
    Write(String),
}

impl Error {
    pub fn is_limit(&self) -> bool {
        matches!(self, Self::TooManyEntries { .. } | Self::EntryTooLarge { .. } | Self::BudgetSpent { .. } | Self::TooManyEndRecords(_))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
#[error("{what} budget of {limit} cannot accommodate a charge of {requested}")]
pub struct Exceeded<Charge = u64> {
    pub what: &'static str,
    pub limit: u64,
    pub requested: Charge,
    /// Bytes still available at the time of rejection.
    pub remaining: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Budget {
    label: &'static str,
    ceiling: u64,
    available: u64,
}

impl Budget {
    pub const fn new(what: &'static str, limit: u64) -> Self {
        Self { label: what, ceiling: limit, available: limit }
    }
    pub fn charge(&mut self, requested: u64) -> Result<(), Exceeded> {
        self.debit(requested, Some(requested))
    }

    /// Charge an allocation without narrowing its size at the call site.
    pub fn charge_len(&mut self, size: usize) -> Result<(), Exceeded<usize>> {
        self.debit(size, u64::try_from(size).ok())
    }

    fn debit<N>(&mut self, requested: N, amount: Option<u64>) -> Result<(), Exceeded<N>> {
        match amount.and_then(|n| self.available.checked_sub(n)) {
            Some(rest) => {
                self.available = rest;
                Ok(())
            }
            None => Err(Exceeded { what: self.label, limit: self.ceiling, requested, remaining: self.available }),
        }
    }
    pub const fn remaining(&self) -> u64 {
        self.available
    }
    pub const fn used(&self) -> u64 {
        self.ceiling - self.available
    }
    pub const fn limit(&self) -> u64 {
        self.ceiling
    }
    pub const fn what(&self) -> &'static str {
        self.label
    }
}

pub fn has_traversal_component(path: &str) -> bool {
    has_traversal_component_bytes(path.as_bytes())
}
pub fn has_traversal_component_bytes(path: &[u8]) -> bool {
    fn separator(b: &u8) -> bool {
        matches!(b, b'/' | b'\\')
    }
    path.first().is_some_and(separator)
        || path.contains(&0)
        || path.split(separator).any(|part| part == b".." || matches!(part, [drive, b':', ..] if drive.is_ascii_alphabetic()))
}
pub fn sanitize_path(path: &str) -> Option<&str> {
    let relative = path.trim_start_matches(['/', '\\']);
    (!relative.is_empty() && !has_traversal_component(relative)).then_some(relative)
}

#[cfg(test)]
mod tests;
