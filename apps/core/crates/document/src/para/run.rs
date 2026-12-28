use std::sync::atomic::{AtomicU64, Ordering};

use crate::props::CharProps;

/// Stored placeholder for an entry in the paragraph's inline-object list.
pub const OBJ: char = '\u{FFFC}';

/// In-paragraph separators and discretionary or nonbreaking characters.
pub const LINE_BREAK: char = '\n';
pub const PAGE_BREAK: char = '\u{000C}';
pub const COLUMN_BREAK: char = '\u{000E}';
pub const SOFT_HYPHEN: char = '\u{00AD}';
pub const NB_HYPHEN: char = '\u{2011}';
pub const NBSP: char = '\u{00A0}';

/// Issue a paragraph revision for caches shared by multiple documents.
pub fn next_rev() -> u64 {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

/// A format applied over a measured number of bytes in a paragraph.
#[derive(Clone, Debug, PartialEq)]
pub struct Run {
    coverage: RunCoverage,
    pub props: CharProps,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RunCoverage {
    pub len: usize,
}

impl std::ops::Deref for Run {
    type Target = RunCoverage;
    fn deref(&self) -> &Self::Target {
        &self.coverage
    }
}
impl std::ops::DerefMut for Run {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.coverage
    }
}

impl Run {
    pub fn new(len: usize, props: CharProps) -> Self {
        Self { coverage: RunCoverage { len }, props }
    }

    pub fn len(&self) -> usize {
        self.coverage.len
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    pub fn resize(&mut self, len: usize) {
        self.coverage.len = len;
    }
}

crate::native_record::native_adapter! {
    Run, SavedRun, "Run",
    wire { "len" => bytes: usize, #[serde(default)] "props" => format: CharProps },
    from record => Self::new(record.bytes, record.format),
    project run { "len" => run.len(), "props" => &run.props; !run.props.is_empty() }
}

impl Run {
    #[doc(hidden)]
    pub fn containing_end(&self, start: usize) -> usize {
        start.saturating_add(self.len())
    }

    /// Apply formatting to the middle of a split run. Discarded empty
    /// endpoints do not need their own copy of the run formatting.
    pub fn format_segment(self, left: usize, middle: usize, right: usize, apply: &dyn Fn(&mut CharProps), output: &mut Vec<Self>) {
        let mut original = self.props;
        if left == 0 && right == 0 {
            apply(&mut original);
            Self::new(middle, original).coalesce_into(output);
            return;
        }
        let mut changed = original.clone();
        apply(&mut changed);
        if right == 0 {
            Self::new(left, original).coalesce_into(output);
            Self::new(middle, changed).coalesce_into(output);
        } else {
            if left != 0 {
                Self::new(left, original.clone()).coalesce_into(output);
            }
            Self::new(middle, changed).coalesce_into(output);
            Self::new(right, original).coalesce_into(output);
        }
    }

    #[doc(hidden)]
    pub fn coalesce_into(self, runs: &mut Vec<Self>) {
        if self.is_empty() {
            return;
        }
        if let Some(prior) = runs.last_mut().filter(|prior| prior.props == self.props) {
            prior.resize(prior.len().saturating_add(self.len()));
        } else {
            runs.push(self);
        }
    }
}
