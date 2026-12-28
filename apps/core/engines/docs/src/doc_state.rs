//! Data held by the editor for one document or selection.

use std::mem;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use document::math_edit::MathPos;
use document::props::CharProps;
use document::{Document, Path, Pos, StoryRef, Table};
use serde::{Deserialize, Serialize};

/// The start stays fixed while the user moves the end, including backwards.
/// Only ordered_refs should be used to obtain a range for indexing.
#[derive(Clone, Debug, Default, Eq, PartialEq, Deserialize, Serialize)]
#[serde(transparent, bound(serialize = "Position: Serialize", deserialize = "Position: Deserialize<'de>"))]
pub struct Selection<Position = Pos> {
    #[serde(with = "SavedSelection")]
    pub drag: std::ops::Range<Position>,
}

#[derive(Serialize, Deserialize)]
#[serde(remote = "std::ops::Range", rename = "Selection")]
struct SavedSelection<P> {
    #[serde(rename = "anchor")]
    start: P,
    #[serde(rename = "focus")]
    end: P,
}

impl<P> Selection<P> {
    pub fn new(anchor: P, focus: P) -> Self {
        Self { drag: anchor..focus }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SelectionDirection {
    Forward,
    Backward,
    Stationary,
}

impl<Position: Ord> Selection<Position> {
    pub fn direction(&self) -> SelectionDirection {
        match self.drag.start.cmp(&self.drag.end) {
            std::cmp::Ordering::Less => SelectionDirection::Forward,
            std::cmp::Ordering::Greater => SelectionDirection::Backward,
            std::cmp::Ordering::Equal => SelectionDirection::Stationary,
        }
    }

    /// Borrow the ordered endpoints while keeping the original drag direction.
    pub fn ordered_refs(&self) -> (&Position, &Position) {
        match self.direction() {
            SelectionDirection::Backward => (&self.drag.end, &self.drag.start),
            SelectionDirection::Forward | SelectionDirection::Stationary => (&self.drag.start, &self.drag.end),
        }
    }
}

impl Selection {
    pub fn caret(position: Pos) -> Self {
        Self::new(position.clone(), position)
    }

    pub fn is_collapsed(&self) -> bool {
        self.direction() == SelectionDirection::Stationary
    }

    /// Return the two endpoints in document order, independent of drag direction.
    pub fn ordered(&self) -> (Pos, Pos) {
        let (start, end) = self.ordered_refs();
        (start.clone(), end.clone())
    }
}

/// Disjoint text ranges from a rectangle, cell range, or style match.
#[derive(Clone, Debug, PartialEq)]
pub struct ColumnBlock<Segments = Vec<(Pos, Pos)>, Endpoints = Selection, Grid = CellRange> {
    /// Stream selection at the time the rectangle was formed.
    pub sel: Endpoints,
    /// Text matched by style has no rectangular gesture.
    pub axes: Option<ColumnAxes>,
    /// Ranges in document order. Each range stays in a single paragraph.
    pub segments: Segments,
    pub cells: Option<Grid>,
}

/// The horizontal endpoints retain the direction of a rectangular gesture.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ColumnAxes(pub f32, pub f32);

/// Inclusive grid bounds, including cells that span across the edge.
#[derive(Clone, Debug, PartialEq)]
pub struct CellRange<Route = Path> {
    pub story: StoryRef,
    pub table: Route,
    pub bounds: GridBounds,
    pub stream: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GridBounds {
    pub rows: (usize, usize),
    pub cols: (usize, usize),
}

impl<Route> std::ops::Deref for CellRange<Route> {
    type Target = GridBounds;

    fn deref(&self) -> &Self::Target {
        &self.bounds
    }
}

impl<Route> CellRange<Route> {
    pub fn view(&self) -> CellRange<&Route> {
        CellRange { story: self.story, table: &self.table, bounds: self.bounds, stream: self.stream }
    }

    pub fn iter_cells<'a>(&self, table: &'a Table) -> impl Iterator<Item = (usize, usize)> + 'a {
        let (left, right) = self.cols;
        let (first, last) = self.rows;
        let count = if first > last { 0 } else { last.saturating_sub(first).saturating_add(1) };
        table.rows.iter().enumerate().skip(first).take(count).flat_map(move |(row_index, row)| {
            row.cells
                .iter()
                .enumerate()
                .scan(row.first_grid(), move |start, (index, cell)| {
                    if *start > right {
                        return None;
                    }
                    let end = start.saturating_add(cell.span());
                    *start = end;
                    Some((left < end).then_some((row_index, index)))
                })
                .flatten()
        })
    }

    pub fn cells(&self, table: &Table) -> Vec<(usize, usize)> {
        self.iter_cells(table).collect()
    }
}

impl ColumnBlock {
    pub fn view(&self) -> ColumnBlock<&[(Pos, Pos)], &Selection, CellRange<&Path>> {
        ColumnBlock { sel: &self.sel, axes: self.axes, segments: &self.segments, cells: self.cells.as_ref().map(CellRange::view) }
    }
}

/// Expanded selection and its original endpoints for subsequent extension.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Widened(Arc<(Selection, Selection)>);

impl Widened {
    /// Copy the displayed range only when expansion changed the endpoints.
    /// Previews and inactive views share the same pair until selection moves.
    pub(crate) fn capture(displayed: &Selection, original: Selection) -> Option<Self> {
        (displayed != &original).then(|| Self(Arc::new((displayed.clone(), original))))
    }

    pub(crate) fn original_for(&self, displayed: &Selection) -> Option<&Selection> {
        let (expected, original) = self.0.as_ref();
        (expected == displayed).then_some(original)
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) struct TypedWord {
    pub(super) at: Pos,
    pub(super) bytes: std::ops::Range<usize>,
}

/// A word in progress must have a letter or digit before the insertion point.
pub(super) fn typed_range(text: &str, caret: usize) -> Option<std::ops::Range<usize>> {
    let (before, after) = text.split_at_checked(caret)?;
    let boundary = |c| !matches!(c, '-' | '’') && !document::bidi::is_word_char(c);
    let mut start = caret;
    let mut eligible = false;
    for (offset, ch) in before.char_indices().rev() {
        if boundary(ch) {
            break;
        }
        start = offset;
        eligible |= ch.is_alphanumeric();
    }
    eligible.then(|| start..caret + after.find(boundary).unwrap_or(after.len()))
}

#[test]
fn saved_selection_keeps_the_active_end() -> serde_json::Result<()> {
    use serde_json::{from_value, json, to_value};
    for (anchor, focus) in [(9, 4), (4, 9), (2, 2)] {
        let range = Selection::new(anchor, focus);
        let saved = json!({"anchor":anchor,"focus":focus});
        assert_eq!(to_value(&range)?, saved);
        assert_eq!(from_value::<Selection<i32>>(saved)?, range);
        assert_eq!(range.ordered_refs(), (&anchor.min(focus), &anchor.max(focus)));
    }
    Ok(())
}

#[cfg(test)]
mod typing_bounds {
    use super::typed_range;

    #[test]
    fn a_caret_inside_a_scalar_or_after_only_punctuation_is_not_a_word() {
        assert_eq!(typed_range("é", 1), None);
        assert_eq!(typed_range("-’word", 4), None);
        assert_eq!(typed_range(" Élan’s-end!", 3), Some(1.." Élan’s-end".len()));
        assert_eq!(typed_range("word", usize::MAX), None);
    }
}

/// Matching options stored under their existing preference keys.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(default, rename_all = "camelCase")]
pub struct SearchOptions {
    pub match_case: bool,
    pub whole_word: bool,
    pub fuzzy: bool,
    pub regex: bool,
    pub wildcards: bool,
    pub literal: bool,
    pub match_prefix: bool,
    pub match_suffix: bool,
    pub ignore_punct: bool,
    pub ignore_space: bool,
}

/// Search preferences and the current document's transient match cache.
#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(default, rename_all = "camelCase")]
pub struct FindState {
    pub query: String,
    pub replace: String,
    #[serde(flatten)]
    pub options: SearchOptions,
    #[serde(skip)]
    pub results: Vec<(Pos, Pos)>,
    #[serde(skip)]
    pub results_revision: Option<(u64, StoryRef)>,
    #[serde(skip)]
    pub results_selection: Option<(Pos, Pos)>,
    #[serde(skip)]
    pub results_gen: u64,
    #[serde(skip)]
    results_from: Option<Arc<SearchKey>>,
    pub current: usize,
    pub highlight: bool,
    #[serde(skip)]
    pub highlights: Option<(u64, Vec<(Pos, Pos)>)>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
struct SearchKey {
    query: String,
    scope: (StoryRef, bool),
    options: SearchOptions,
}

impl std::ops::Deref for FindState {
    type Target = SearchOptions;

    fn deref(&self) -> &SearchOptions {
        &self.options
    }
}

impl std::ops::DerefMut for FindState {
    fn deref_mut(&mut self) -> &mut SearchOptions {
        &mut self.options
    }
}

impl FindState {
    /// Keep the generation when the same search is refreshed against edited text.
    pub fn set_results(&mut self, results: Vec<(Pos, Pos)>, story: StoryRef, limited: bool) {
        let scope = (story, limited);
        if self.results_from.as_ref().is_none_or(|key| key.scope != scope || key.options != self.options || key.query != self.query) {
            self.results_gen = self.results_gen.wrapping_add(1);
            self.results_from = Some(Arc::new(SearchKey { query: self.query.clone(), scope, options: self.options.clone() }));
        }
        self.results = results;
    }

    pub(crate) fn current_body_results(&self, revision: u64) -> bool {
        self.results_revision == Some((revision, StoryRef::Body))
            && self.results_selection.is_none()
            && self
                .results_from
                .as_ref()
                .is_some_and(|key| key.scope == (StoryRef::Body, false) && key.query == self.query && key.options == self.options)
    }

    pub(crate) fn replace_navigation(&mut self, revision: u64, story: StoryRef, ranges: Vec<(Pos, Pos)>) {
        self.current = self.current.min(ranges.len().saturating_sub(1));
        self.results_revision = Some((revision, story));
        self.results = ranges;
    }

    pub fn clear_results(&mut self) {
        let had_results = self.results_from.is_some() || !self.results.is_empty();
        let generation = self.results_gen.wrapping_add(u64::from(had_results));
        let empty = StashedResults { cursor: self.current, generation, ..StashedResults::default() };
        self.restore_results(empty);
    }

    /// Give a temporary search ownership of the current results without copying the ranges.
    pub fn stash_results(&mut self) -> StashedResults {
        let mut temporary = StashedResults { cursor: self.current, generation: self.results_gen, ..StashedResults::default() };
        self.exchange_results(&mut temporary);
        temporary
    }

    pub fn restore_results(&mut self, mut saved: StashedResults) {
        self.exchange_results(&mut saved);
    }

    fn exchange_results(&mut self, other: &mut StashedResults) {
        mem::swap(&mut self.results, &mut other.matches);
        mem::swap(&mut self.results_revision, &mut other.document);
        mem::swap(&mut self.results_selection, &mut other.bounds);
        mem::swap(&mut self.current, &mut other.cursor);
        mem::swap(&mut self.results_gen, &mut other.generation);
        mem::swap(&mut self.results_from, &mut other.key);
    }
}

#[derive(Debug, Default)]
pub struct StashedResults {
    matches: Vec<(Pos, Pos)>,
    document: Option<(u64, StoryRef)>,
    bounds: Option<(Pos, Pos)>,
    cursor: usize,
    generation: u64,
    key: Option<Arc<SearchKey>>,
}

#[test]
fn cleared_search_releases_ranges_and_preserves_stashed_search() {
    let mut search = FindState { query: "x".into(), ..FindState::default() };
    let start = Pos::body(0, 0);
    let end = Pos::body(0, 1);
    search.set_results(vec![(start, end)], StoryRef::Body, false);
    let generation = search.results_gen;
    let mut copy = search.clone();
    let saved = search.stash_results();
    copy.clear_results();
    assert_eq!(copy.results.capacity(), 0);
    assert_ne!(copy.results_gen, generation);
    search.restore_results(saved);
    assert_eq!(search.results.len(), 1);
    search.set_results(Vec::new(), StoryRef::Body, false);
    assert_eq!(search.results_gen, generation);
}

/// Data needed to exchange the working document with one history entry.
#[derive(Clone)]
pub(super) struct Undo {
    pub(super) doc: Document,
    pub(super) sel: Selection,
    pub(super) label: String,
    pub(super) pending: Option<CharProps>,
    pub(super) pending_at: Option<Pos>,
    pub(super) column: Option<ColumnBlock>,
    pub(super) math_bold: Option<(Pos, bool)>,
    pub(super) edit_before: Option<Selection>,
    pub(super) edit_after: Option<Selection>,
    pub(super) replaces_body: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct MathEdit {
    pub at: Pos,
    pub pos: MathPos,
    /// Editing context for IME requests, renewed on entry and after history changes.
    pub session: u64,
    pub bold: Option<bool>,
}

pub fn next_math_session() -> Option<u64> {
    static SESSIONS: AtomicU64 = AtomicU64::new(1);
    SESSIONS.try_update(Ordering::Relaxed, Ordering::Relaxed, |session| session.checked_add(1)).ok()
}

pub(super) fn doc_bib_style(doc: &Document) -> String {
    let stored = doc.settings.bib_style.as_deref().unwrap_or("APA");
    if stored == "APA" {
        return stored.to_owned();
    }
    match crate::cmd::citations::find_style(stored) {
        Some(style) => style.name.to_owned(),
        None => "APA".into(),
    }
}

// Bound front-end work and history retained by each session.
pub const MAX_UI_REQUESTS: usize = 64;
pub const UNDO_LIST_MAX: usize = 100;
pub(super) const MAX_UNDO: usize = 500;
pub(super) const EDIT_MARKS: usize = 4;
