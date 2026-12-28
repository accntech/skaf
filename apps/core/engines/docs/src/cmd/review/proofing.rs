use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::ops::ControlFlow;
use std::sync::Arc;

use document::{Block, Blocks, PARA_WALK_DEPTH, Paragraph, Path, count_chars, count_chars_no_spaces, count_words, styles::StyleSheet};
use layout::para::{is_list_item_in, paragraph_issues, proof_runs_in};
use layout::{Placed, display::SpellingException};
use proof::{Issue, IssueKind, Options, ProofLang, suggest_in};

use super::{CmdError, CmdResult, Pos, Selection, Session, StoryRef, Value, json, p, pos_json};

pub use proof::IssueKind as ProofKind;

/// The live inputs that determine the findings in the current story.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ProofKey {
    pub story: StoryRef,
    document: u64,
    revision: u64,
    options: Options,
    dictionary: u64,
    review: u64,
}

impl ProofKey {
    pub fn current(session: &Session) -> Self {
        Self {
            story: session.story(),
            document: session.document_id(),
            revision: session.rev(),
            options: session.prefs.spelling(),
            dictionary: proof::dictionary_generation(),
            review: session.proof_review.generation,
        }
    }
}

/// A finding's identity within one set of proofing inputs.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProofIssueId {
    pub path: Arc<Path>,
    pub start: usize,
    pub end: usize,
    pub kind: ProofKind,
    pub occurrence: usize,
}

impl ProofIssueId {
    fn new(path: Arc<Path>, issue: &Issue, occurrence: usize) -> Self {
        Self { path, start: issue.start, end: issue.end, kind: issue.kind, occurrence }
    }

    fn matches(&self, issue: &Issue) -> bool {
        (self.start, self.end, self.kind) == (issue.start, issue.end, issue.kind)
    }

    pub fn selection(&self, story: StoryRef) -> Selection {
        Selection::new(Pos::new(story, (*self.path).clone(), self.start), Pos::new(story, (*self.path).clone(), self.end))
    }
}

#[derive(Clone)]
struct ReviewException {
    revision: Option<u64>,
    rule: SpellingException,
}

impl ReviewException {
    fn applies(&self, revision: u64) -> bool {
        self.revision.is_none_or(|recorded| recorded == revision)
    }
}

#[derive(Default)]
pub(crate) struct ReviewExceptions {
    generation: u64,
    entries: Arc<Vec<ReviewException>>,
}

impl ReviewExceptions {
    fn matches_at(entries: &[ReviewException], key: ProofKey, path: &Path, issue: &Issue, text: &str) -> bool {
        issue.kind == IssueKind::Spelling
            && entries.iter().any(|entry| entry.applies(key.revision) && entry.rule.matches(key.story, path, text, issue.start..issue.end))
    }
}

/// Versions of the dictionary and review exceptions used to paint spelling marks.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct SpellingDisplayGeneration {
    dictionary: u64,
    review: u64,
}

pub fn spelling_display_generation(s: &Session) -> SpellingDisplayGeneration {
    SpellingDisplayGeneration { dictionary: proof::dictionary_generation(), review: s.proof_review.generation }
}

/// Active spelling exceptions for one screen render.
pub fn spelling_display_exceptions(s: &Session) -> Arc<[SpellingException]> {
    s.proof_review.entries.iter().filter(|entry| entry.applies(s.rev())).map(|entry| entry.rule.clone()).collect()
}

/// Ignore the displayed spelling finding in this document's review.
pub fn ignore_finding(s: &mut Session, key: ProofKey, id: &ProofIssueId, text: &str, all: bool) -> bool {
    if id.kind != IssueKind::Spelling || !original_matches(s, key, id, text) || exact_finding(s, key, id).is_none() {
        return false;
    }
    let review = &mut s.proof_review;
    let entries = Arc::make_mut(&mut review.entries);
    entries.retain(|entry| entry.applies(key.revision));
    entries.push(if all {
        ReviewException { revision: None, rule: SpellingException::Word(Arc::from(text)) }
    } else {
        ReviewException {
            revision: Some(key.revision),
            rule: SpellingException::Occurrence { story: key.story, path: id.path.clone(), range: id.start..id.end },
        }
    });
    review.generation = review.generation.wrapping_add(1);
    true
}

/// Whether the last ignore still applies to the document's current revision.
pub fn can_undo_ignore(s: &Session) -> bool {
    s.proof_review.entries.last().is_some_and(|entry| entry.applies(s.rev()))
}

/// Short description of the most recent ignore that can still be undone.
pub fn last_ignore_summary(s: &Session) -> Option<String> {
    let entry = s.proof_review.entries.last().filter(|entry| entry.applies(s.rev()))?;
    Some(match &entry.rule {
        SpellingException::Word(word) => format!("Ignored “{word}” in doc"),
        SpellingException::Occurrence { .. } => "Ignored once".to_owned(),
    })
}

/// Undo the most recent ignore in this document's review.
pub fn undo_ignore(s: &mut Session) -> bool {
    if !can_undo_ignore(s) {
        return false;
    }
    let review = &mut s.proof_review;
    Arc::make_mut(&mut review.entries).pop();
    review.generation = review.generation.wrapping_add(1);
    true
}

#[derive(Debug)]
pub struct ProofReport {
    pub issues: Vec<ProofIssueId>,
    pub more: bool,
}

enum ProofSource {
    Story(Blocks),
    Paragraph { path: Arc<Path>, block: Arc<Block> },
}

/// The immutable story roots or a single paragraph needed by a background job.
pub struct ProofSnapshot {
    key: ProofKey,
    styles: Arc<StyleSheet>,
    source: ProofSource,
    exceptions: Arc<Vec<ReviewException>>,
}

impl ProofSnapshot {
    pub fn new(session: &Session, key: ProofKey) -> Option<Self> {
        if key != ProofKey::current(session) {
            return None;
        }
        let source = ProofSource::Story(session.doc.story(key.story).cloned().unwrap_or_default());
        Some(Self { key, styles: session.doc.styles.clone(), source, exceptions: session.proof_review.entries.clone() })
    }

    pub fn for_issue(session: &Session, key: ProofKey, issue: &ProofIssueId) -> Option<Self> {
        if key != ProofKey::current(session) || !valid_path(&issue.path) {
            return None;
        }
        let block = session.doc.container(key.story, &issue.path)?.get(issue.path.last())?.clone();
        let source = ProofSource::Paragraph { path: issue.path.clone(), block };
        Some(Self { key, styles: session.doc.styles.clone(), source, exceptions: session.proof_review.entries.clone() })
    }

    /// Read findings in source order. Return no report when cancelled or superseded by a dictionary change.
    pub fn scan(&self, cancelled: impl Fn() -> bool) -> Option<ProofReport> {
        const LIMIT: usize = 500;
        let ProofSource::Story(blocks) = &self.source else { return None };
        let checker = Checker { styles: &self.styles, key: self.key, exceptions: &self.exceptions };
        let mut report = ProofReport { issues: Vec::new(), more: false };
        let outcome = visit_paragraphs(blocks, &mut Path::default(), &[], &|| cancelled().then_some(true), &mut |path, para| {
            let mut range = None;
            let mut spelling = 0;
            let mut grammar = 0;
            let mut shared_path = None;
            for issue in checker.check(para, self.key.story, path) {
                if report.issues.len() == LIMIT {
                    report.more = true;
                    return ControlFlow::Break(false);
                }
                if range != Some((issue.start, issue.end)) {
                    range = Some((issue.start, issue.end));
                    spelling = 0;
                    grammar = 0;
                }
                let occurrence = match issue.kind {
                    IssueKind::Spelling => &mut spelling,
                    IssueKind::Grammar => &mut grammar,
                };
                let path = shared_path.get_or_insert_with(|| Arc::new(path.clone()));
                report.issues.push(ProofIssueId::new(path.clone(), &issue, *occurrence));
                *occurrence += 1;
            }
            ControlFlow::Continue(())
        });
        (outcome != ControlFlow::Break(true) && !cancelled() && proof::dictionary_generation() == self.key.dictionary).then_some(report)
    }

    /// Describe one exact finding in the snapshot.
    pub fn details(&self, id: &ProofIssueId) -> Option<Value> {
        if proof::dictionary_generation() != self.key.dictionary || !valid_path(&id.path) {
            return None;
        }
        let para = match &self.source {
            ProofSource::Story(blocks) => paragraph_in(blocks, &id.path)?,
            ProofSource::Paragraph { path, block } if *path == id.path => block.as_para()?,
            ProofSource::Paragraph { .. } => return None,
        };
        let checker = Checker { styles: &self.styles, key: self.key, exceptions: &self.exceptions };
        let issue = checker.exact(para, id)?;
        let details = describe_issue(para, &issue, &id.selection(self.key.story), None);
        (proof::dictionary_generation() == self.key.dictionary).then_some(details)
    }
}

fn valid_path(path: &Path) -> bool {
    !path.0.is_empty() && path.depth() <= PARA_WALK_DEPTH && path.parent().len().is_multiple_of(3)
}

fn paragraph_in<'a>(mut blocks: &'a [Arc<Block>], path: &Path) -> Option<&'a Paragraph> {
    for &[table, row, cell] in path.parent().as_chunks::<3>().0 {
        blocks = &blocks.get(table as usize)?.as_table()?.rows.get(row as usize)?.cells.get(cell as usize)?.blocks;
    }
    blocks.get(path.last())?.as_para()
}

#[derive(Default)]
struct TextCounts {
    paragraphs: usize,
    characters: usize,
    characters_with_spaces: usize,
}

impl TextCounts {
    fn add(&mut self, text: &str) {
        self.paragraphs += text.split('\n').filter(|line| !line.trim().is_empty()).count();
        self.characters += count_chars_no_spaces(text);
        self.characters_with_spaces += count_chars(text);
    }
}

pub(super) fn word_count(s: &mut Session, v: &Value) -> CmdResult {
    let count_notes = p::bool(v, "includeTextBoxes").unwrap_or(s.prefs.count_notes);
    s.prefs.count_notes = count_notes;
    let stories: HashSet<_> = s.counted_stories().into_iter().collect();

    let mut counts = TextCounts::default();
    let words = if !s.sel.is_collapsed() && crate::cmd::objects::object_selection(s).is_none() {
        let selected = s.selected_text();
        counts.add(&selected);
        count_words(&selected)
    } else {
        stories
            .iter()
            .map(|&story| {
                counts.add(&s.doc.plain_text(story));
                s.doc.story_word_count(story)
            })
            .sum()
    };

    let layout = s.layout();
    let lines: usize = layout
        .pages
        .iter()
        .flat_map(|page| &page.items)
        .filter_map(|item| match item {
            Placed::Lines { l0, l1, story, .. } if stories.contains(story) => Some(l1 - l0),
            _ => None,
        })
        .sum();

    Ok(json!({
        "pages": layout.pages.len(),
        "words": words,
        "characters": counts.characters,
        "charactersWithSpaces": counts.characters_with_spaces,
        "paragraphs": counts.paragraphs,
        "lines": lines,
        "includeTextBoxes": count_notes,
    }))
}

struct Checker<'a> {
    styles: &'a StyleSheet,
    key: ProofKey,
    exceptions: &'a [ReviewException],
}

impl<'a> Checker<'a> {
    fn new(session: &'a Session) -> Self {
        Self { styles: &session.doc.styles, key: ProofKey::current(session), exceptions: &session.proof_review.entries }
    }

    fn check(&self, para: &Paragraph, story: StoryRef, path: &Path) -> Vec<Issue> {
        let runs = proof_runs_in(self.styles, para, None);
        let mut issues = paragraph_issues(para, &runs, &self.key.options, true, is_list_item_in(self.styles, para));
        if !self.exceptions.is_empty() {
            let key = ProofKey { story, ..self.key };
            issues.retain(|issue| !ReviewExceptions::matches_at(self.exceptions, key, path, issue, &para.text));
        }
        issues
    }

    fn exact(&self, para: &Paragraph, id: &ProofIssueId) -> Option<Issue> {
        self.check(para, self.key.story, &id.path).into_iter().filter(|issue| id.matches(issue)).nth(id.occurrence)
    }

    fn at(&self, para: &Paragraph, pos: &Pos, exact: Option<(usize, usize)>) -> Option<Issue> {
        let issues = self.check(para, pos.story, &pos.path);
        let index = exact
            .and_then(|range| issues.iter().position(|issue| (issue.start, issue.end) == range))
            .or_else(|| issues.iter().position(|issue| (issue.start..=issue.end).contains(&pos.off)))?;
        issues.into_iter().nth(index)
    }
}

fn selected_range(session: &Session, pos: &Pos) -> Option<(usize, usize)> {
    let anchor = &session.sel.drag.start;
    (pos == &session.sel.drag.end && pos.story == anchor.story && pos.path == anchor.path).then(|| (anchor.off.min(pos.off), anchor.off.max(pos.off)))
}

fn issue_selection(story: StoryRef, path: &Path, issue: &Issue) -> Selection {
    Selection::new(Pos::new(story, path.clone(), issue.start), Pos::new(story, path.clone(), issue.end))
}

pub(super) fn issue_at(s: &Session, at: &Pos) -> Option<(Pos, Pos, Issue)> {
    let issue = Checker::new(s).at(s.doc.para_at(at)?, at, selected_range(s, at))?;
    let sel = issue_selection(at.story, &at.path, &issue);
    Some((sel.drag.start, sel.drag.end, issue))
}

type SpellingSuggestions<'a> = HashMap<(ProofLang, &'a str), Vec<String>>;

fn issue_context(text: &str, start: usize, end: usize) -> (String, String) {
    const MAX_SIDE_CHARS: usize = 32;
    let before_raw = text.get(..start).unwrap_or_default();
    let after_raw = text.get(end..).unwrap_or_default();

    let before = match before_raw.char_indices().rev().nth(MAX_SIDE_CHARS - 1) {
        Some((cut, _)) if cut > 0 => {
            let slice = &before_raw[cut..];
            let trimmed = slice.find(char::is_whitespace).map_or(slice, |ws| &slice[ws..]).trim_start();
            format!("…{}", trimmed.replace(['\n', '\r', '\t'], " "))
        }
        _ => before_raw.replace(['\n', '\r', '\t'], " "),
    };
    let after = match after_raw.char_indices().nth(MAX_SIDE_CHARS) {
        Some((cut, _)) => {
            let slice = &after_raw[..cut];
            let trimmed = slice.rfind(char::is_whitespace).map_or(slice, |ws| &slice[..ws]).trim_end();
            format!("{}…", trimmed.replace(['\n', '\r', '\t'], " "))
        }
        None => after_raw.replace(['\n', '\r', '\t'], " "),
    };
    (before, after)
}

fn describe_issue<'a>(para: &'a Paragraph, issue: &Issue, selection: &Selection, cache: Option<&mut SpellingSuggestions<'a>>) -> Value {
    let text = para.text.get(issue.start..issue.end).unwrap_or_default();
    let (before, after) = issue_context(&para.text, issue.start, issue.end);
    let (kind, suggestions) = match issue.kind {
        IssueKind::Spelling => {
            let suggestions = match cache {
                Some(cache) => Cow::Borrowed(cache.entry((issue.lang, text)).or_insert_with(|| suggest_in(text, 6, issue.lang)).as_slice()),
                None => Cow::Owned(suggest_in(text, 6, issue.lang)),
            };
            ("spelling", suggestions)
        }
        IssueKind::Grammar => ("grammar", Cow::Borrowed(issue.suggestions.as_slice())),
    };
    json!({
        "start": pos_json(&selection.drag.start),
        "end": pos_json(&selection.drag.end),
        "text": text,
        "context": {"before": before, "after": after},
        "kind": kind,
        "message": issue.message,
        "suggestions": suggestions,
        "lang": issue.lang.tag(),
    })
}

/// Visit paragraphs in document order with a single reusable path. A lower bound
/// lets F7 resume inside a table cell without rechecking earlier blocks.
fn visit_paragraphs<'a, T>(
    blocks: &'a [std::sync::Arc<Block>],
    path: &mut Path,
    after: &[u32],
    stop: &impl Fn() -> Option<T>,
    visit: &mut impl FnMut(&Path, &'a Paragraph) -> ControlFlow<T>,
) -> ControlFlow<T> {
    let depth = path.0.len();
    if depth / 3 > PARA_WALK_DEPTH {
        return ControlFlow::Continue(());
    }

    let skip = after.first().copied().unwrap_or_default() as usize;
    for (index, block) in blocks.iter().enumerate().skip(skip) {
        if let Some(result) = stop() {
            return ControlFlow::Break(result);
        }
        path.0.push(index as u32);
        let tail = if index == skip && !after.is_empty() { &after[1..] } else { &[] };
        match block.as_ref() {
            Block::Text(para) if index != skip || after.is_empty() => visit(path, para)?,
            Block::Text(_) => {}
            Block::Grid(table) => {
                let first_row = tail.first().copied().unwrap_or_default() as usize;
                for (r, row) in table.rows.iter().enumerate().skip(first_row) {
                    if let Some(result) = stop() {
                        return ControlFlow::Break(result);
                    }
                    let first_col = if r == first_row { tail.get(1).copied().unwrap_or_default() as usize } else { 0 };
                    for (c, cell) in row.cells.iter().enumerate().skip(first_col) {
                        if let Some(result) = stop() {
                            return ControlFlow::Break(result);
                        }
                        path.0.extend([r as u32, c as u32]);
                        let cell_bound = if r == first_row && c == first_col { tail.get(2..).unwrap_or_default() } else { &[] };
                        visit_paragraphs(&cell.blocks, path, cell_bound, stop, visit)?;
                        path.0.truncate(depth + 1);
                    }
                }
            }
        }
        path.0.truncate(depth);
    }
    ControlFlow::Continue(())
}

fn find_next(s: &Session, selection: &Selection, wrap: bool) -> Option<(Selection, ProofIssueId, Value)> {
    let caret = (&selection.drag.start).max(&selection.drag.end);
    let checker = Checker::new(s);
    let story = s.doc.story(caret.story)?;
    // Eligibility depends on the start offset, so F7 always takes the first
    // occurrence among findings with the same range and kind.
    let describe = |path: &Path, para: &Paragraph, issue: &Issue| {
        let id = ProofIssueId::new(Arc::new(path.clone()), issue, 0);
        let selection = id.selection(caret.story);
        let result = describe_issue(para, issue, &selection, None);
        (selection, id, result)
    };
    let mut from_caret = None;
    if !caret.path.0.is_empty()
        && caret.path.depth() <= PARA_WALK_DEPTH
        && let Some(para) = s.doc.para_at(caret)
    {
        let mut first = None;
        for issue in checker.check(para, caret.story, &caret.path) {
            if issue.start >= caret.off {
                return Some(describe(&caret.path, para, &issue));
            }
            if wrap && first.is_none() {
                first = Some(issue);
            }
        }
        from_caret = Some((para, first));
    }

    let after = from_caret.as_ref().map_or(&[][..], |_| caret.path.0.as_slice());
    let mut path = Path(Vec::new());
    let mut first_issue = |path: &Path, para: &'_ Paragraph| {
        if let Some(issue) = checker.check(para, caret.story, path).into_iter().next() {
            ControlFlow::Break(Some(describe(path, para, &issue)))
        } else {
            ControlFlow::Continue(())
        }
    };
    if let ControlFlow::Break(found) = visit_paragraphs(story, &mut path, after, &|| None, &mut first_issue) {
        return found;
    }
    if wrap && let Some((para, earlier)) = from_caret {
        let mut before_caret = |path: &Path, para: &Paragraph| {
            if path >= &caret.path { ControlFlow::Break(None) } else { first_issue(path, para) }
        };
        if let ControlFlow::Break(Some(found)) = visit_paragraphs(story, &mut path, &[], &|| None, &mut before_caret) {
            return Some(found);
        }
        if let Some(issue) = earlier {
            return Some(describe(&caret.path, para, &issue));
        }
    }
    None
}

fn issue_progress(s: &Session, target: &Selection) -> (Option<usize>, usize, bool) {
    const COUNT_LIMIT: usize = 500;
    let Some(story) = s.doc.story(target.drag.start.story) else {
        return (None, 0, false);
    };
    let checker = Checker::new(s);
    let mut index = None;
    let mut total = 0usize;
    let mut capped = false;
    let _ = visit_paragraphs(story, &mut Path::default(), &[], &|| None, &mut |path, para| {
        for issue in checker.check(para, target.drag.start.story, path) {
            total += 1;
            if index.is_none() && path == &target.drag.start.path && issue.start == target.drag.start.off && issue.end == target.drag.end.off {
                index = Some(total);
            }
            if total == COUNT_LIMIT {
                capped = true;
                return ControlFlow::Break(());
            }
        }
        ControlFlow::Continue(())
    });
    (index, total, capped)
}

pub(super) fn next_issue(s: &mut Session, v: &Value) -> CmdResult {
    Ok(advance(s, v, None).0)
}

fn advance(s: &mut Session, v: &Value, from: Option<&Selection>) -> (Value, Option<ProofIssueId>) {
    if let Some((selection, id, mut result)) = find_next(s, from.unwrap_or(&s.sel), p::bool(v, "wrap").unwrap_or(true)) {
        let (index, total, capped) = issue_progress(s, &selection);
        if let Some(obj) = result.as_object_mut() {
            if let Some(index) = index {
                obj.insert("index".into(), json!(index));
            }
            obj.insert("total".into(), json!(total));
            if capped {
                obj.insert("more".into(), json!(true));
            }
        }
        s.sel = selection;
        return (result, Some(id));
    }
    s.status = "Finished checking spelling and grammar.".into();
    (json!({"done": true}), None)
}

/// Run the F7 command and retain the exact finding for the desktop inspector.
pub fn run_next(s: &mut Session, params: &Value, from: Option<&ProofIssueId>) -> Result<(Value, Option<ProofIssueId>), CmdError> {
    let mut selection = None;
    if let Some(from) = from {
        let key = ProofKey::current(s);
        if exact_finding(s, key, from).is_none() {
            return Ok((json!({"stale": true}), None));
        }
        selection = Some(from.selection(key.story));
    }
    let mut found = None;
    let result = s.run_prepared_edit("review.spelling", params, |s| {
        let (result, id) = advance(s, params, selection.as_ref());
        found = id;
        Ok(result)
    })?;
    Ok((result, found))
}

fn exact_finding(s: &Session, key: ProofKey, id: &ProofIssueId) -> Option<()> {
    if key != ProofKey::current(s) || !valid_path(&id.path) {
        return None;
    }
    let para = s.doc.para(key.story, &id.path)?;
    Checker::new(s).exact(para, id)?;
    (key == ProofKey::current(s)).then_some(())
}

fn original_matches(s: &Session, key: ProofKey, id: &ProofIssueId, original: &str) -> bool {
    valid_path(&id.path) && s.doc.para(key.story, &id.path).and_then(|para| para.text.get(id.start..id.end)) == Some(original)
}

/// Replace the displayed finding as one normal editing transaction.
pub fn apply_suggestion(s: &mut Session, key: ProofKey, id: &ProofIssueId, original: &str, replacement: &str) -> CmdResult {
    if !original_matches(s, key, id, original) || exact_finding(s, key, id).is_none() {
        return Ok(json!({"stale": true}));
    }
    // The transaction checks protection and captures undo using its entry selection.
    let target = id.selection(key.story);
    let previous = std::mem::replace(&mut s.sel, target.clone());
    let mut invalidated = false;
    let result = s.run_prepared_edit("review.applySuggestion", &json!({"text": replacement, "displayedFinding": true}), |s| {
        if key != ProofKey::current(s) || !original_matches(s, key, id, original) || s.sel != target {
            invalidated = true;
            return Err(CmdError::Failed("The proofing finding has changed.".into()));
        }
        crate::cmd::type_text(s, replacement)?;
        crate::cmd::sel_result(s)
    });
    if result.is_err() {
        s.set_selection(previous);
    }
    if invalidated { Ok(json!({"stale": true})) } else { result }
}

/// Apply a dictionary action to the displayed spelling finding.
pub fn apply_dictionary(s: &mut Session, key: ProofKey, id: &ProofIssueId, original: &str, save: bool) -> CmdResult {
    if id.kind != IssueKind::Spelling || !original_matches(s, key, id, original) || exact_finding(s, key, id).is_none() {
        return Ok(json!({"stale": true}));
    }
    let command = if save { "review.addToDictionary" } else { "review.ignoreAll" };
    s.run(command, &json!({"word": original}))
}

pub(super) fn all_issues(s: &mut Session, _: &Value) -> CmdResult {
    const REPORT_LIMIT: usize = 500;
    let mut results = Vec::new();
    if let Some(body) = s.doc.story(StoryRef::Body) {
        let checker = Checker::new(s);
        let mut cache = HashMap::new();
        let _ = visit_paragraphs(body, &mut Path::default(), &[], &|| None, &mut |path, para| {
            for issue in checker.check(para, StoryRef::Body, path) {
                let selected = issue_selection(StoryRef::Body, path, &issue);
                results.push(describe_issue(para, &issue, &selected, Some(&mut cache)));
                if results.len() == REPORT_LIMIT {
                    return ControlFlow::Break(());
                }
            }
            ControlFlow::Continue(())
        });
    }
    Ok(Value::Array(results))
}

pub(super) fn suggestions(s: &mut Session, v: &Value) -> CmdResult {
    let explicit = v.get("pos").and_then(crate::cmd::parse_pos);
    let pos = explicit.as_ref().unwrap_or(&s.sel.drag.end);
    let exact = if explicit.is_none() { selected_range(s, pos) } else { None };
    Ok(suggestions_at(s, pos, exact).unwrap_or(Value::Null))
}

pub fn suggestions_at(s: &Session, pos: &Pos, exact: Option<(usize, usize)>) -> Option<Value> {
    let para = s.doc.para_at(pos)?;
    let issue = Checker::new(s).at(para, pos, exact)?;
    let selected = issue_selection(pos.story, &pos.path, &issue);
    Some(describe_issue(para, &issue, &selected, None))
}

fn caret_word(s: &Session) -> Option<(usize, &str)> {
    let pos = &s.sel.drag.end;
    let para = s.doc.para_at(pos)?;
    let (start, end) = para.word_at(pos.off);
    let raw = para.text.get(start..end)?;
    let separator = |c: char| c.is_whitespace() || matches!(c, '\'' | '‘' | '’');
    let from_word = raw.trim_start_matches(separator);
    Some((start + raw.len() - from_word.len(), from_word.trim_end_matches(separator)))
}

/// The replacement range excludes surrounding spaces and quotes.
pub fn thesaurus_word(s: &Session) -> Option<(Pos, Pos)> {
    let (start, word) = caret_word(s)?;
    let pos = &s.sel.drag.end;
    Some((Pos { off: start, ..pos.clone() }, Pos { off: start + word.len(), ..pos.clone() }))
}

pub(super) fn thesaurus(s: &mut Session, v: &Value) -> CmdResult {
    let query = p::str(v, "word").or_else(|| caret_word(s).map(|(_, word)| word)).ok_or_else(|| CmdError::Failed("no word".into()))?;
    let word = query.to_lowercase();
    Ok(json!({"word": word, "synonyms": synonyms(&word)}))
}

// A term can participate in more than one sense. Grouping by sense lets the
// context menu offer reverse lookups without storing duplicate lists.
fn synonyms(word: &str) -> Vec<&'static str> {
    const GROUPS: &[&[&str]] = &[
        &["change", "revise", "amend", "adjust", "alter", "modify", "edit"],
        &["change", "shift", "transition", "switch"],
        &["think", "consider", "reflect", "ponder", "reason"],
        &["think", "believe", "suppose", "reckon", "assume"],
        &["idea", "thought", "concept", "notion", "proposal", "plan"],
        &["say", "state", "express", "remark", "mention", "tell"],
        &["show", "demonstrate", "illustrate", "explain", "reveal"],
        &["show", "present", "display", "exhibit"],
        &["important", "essential", "critical", "vital", "key", "significant", "major"],
        &["very", "highly", "exceptionally", "especially", "extremely", "really", "truly"],
        &["new", "recent", "modern", "current", "latest"],
        &["new", "novel", "original", "fresh"],
        &["old", "ancient", "aged", "vintage", "historic"],
        &["old", "previous", "earlier", "former"],
        &["good", "excellent", "great", "fine", "superb", "terrific"],
        &["good", "solid", "sound", "decent", "worthy"],
        &["bad", "poor", "substandard", "inferior", "faulty", "unpleasant"],
        &["beautiful", "striking", "lovely", "stunning", "attractive", "gorgeous"],
        &["happy", "pleased", "delighted", "glad", "content", "cheerful", "joyful"],
        &["sad", "downcast", "unhappy", "gloomy", "sorrowful", "upset"],
        &["hard", "challenging", "difficult", "demanding", "tough"],
        &["hard", "firm", "rigid", "solid"],
        &["easy", "straightforward", "simple", "effortless", "undemanding"],
        &["big", "great", "large", "considerable", "substantial", "major", "sizable"],
        &["big", "vast", "enormous", "huge"],
        &["small", "compact", "little", "tiny", "modest", "minor"],
        &["fast", "rapid", "quick", "speedy", "swift", "brisk"],
        &["slow", "gradual", "unhurried", "sluggish", "leisurely"],
        &["help", "support", "assist", "serve", "aid"],
        &["community", "collective", "group", "network", "circle", "society"],
        &["shared", "joint", "mutual", "common", "collective", "communal"],
        &["use", "apply", "employ", "operate", "utilize"],
        &["make", "produce", "create", "construct", "build", "form", "craft"],
        &["work", "function", "operate", "run"],
        &["work", "job", "task", "assignment", "effort", "labor"],
        &["start", "begin", "initiate", "launch", "open", "commence"],
        &["end", "conclude", "finish", "complete", "stop", "close"],
        &["document", "record", "file", "report"],
        &["draft", "outline", "sketch", "plan"],
        &["summarize", "condense", "shorten", "abridge"],
        &["review", "check", "inspect", "examine", "assess"],
    ];
    let mut result = Vec::new();
    for group in GROUPS.iter().filter(|group| group.contains(&word)) {
        for &term in *group {
            if term != word && !result.contains(&term) {
                result.push(term);
            }
        }
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    use document::{Document, Table, para_block};

    #[test]
    fn thesaurus_links_senses_in_both_directions_without_duplicates() {
        assert!(synonyms("amend").contains(&"revise"));
        assert!(synonyms("revise").contains(&"amend"));
        let terms = synonyms("great");
        assert!(!terms.contains(&"great"));
        assert!(terms.contains(&"excellent") && terms.contains(&"substantial"));
        assert_eq!(terms.iter().collect::<std::collections::BTreeSet<_>>().len(), terms.len());
    }

    #[test]
    fn spelling_navigation_resumes_and_wraps_across_nested_cells() {
        let marked = || para_block(Paragraph::with_text("A brwn fox.", Default::default()));
        let mut inner = Table::new(1, 1, 100.0);
        inner.rows[0].cells[0].blocks = vec![marked(), marked()];

        let mut outer = Table::new(2, 2, 200.0);
        outer.rows[0].cells[1].blocks = vec![Arc::new(Block::Grid(inner)), marked()];
        outer.rows[1].cells[0].blocks = vec![marked()];

        let mut doc = Document::new();
        doc.body = vec![marked(), Arc::new(Block::Grid(outer)), marked()];
        let mut s = Session::new(doc);
        s.sel = Selection::caret(Pos::new(StoryRef::Body, Path(vec![1, 0, 1, 0, 0, 0, 0]), 6));

        for expected in [&[1, 0, 1, 0, 0, 0, 1][..], &[1, 0, 1, 1][..], &[1, 1, 0, 0][..], &[2][..], &[0][..]] {
            s.run("review.spelling", &json!({})).unwrap();
            assert_eq!(s.sel.drag.start.path.0, expected);
            assert_eq!(s.sel.drag.start.off, 2);
        }
    }

    #[test]
    fn next_issue_reports_context_and_progress_count() {
        let mut doc = Document::new();
        doc.body = vec![
            para_block(Paragraph::with_text("The quick brwn fox jumps.", Default::default())),
            para_block(Paragraph::with_text("Another mispeled word here.", Default::default())),
        ];
        let mut s = Session::new(doc);
        let first = s.run("review.spelling", &json!({})).unwrap();
        assert_eq!(first["text"], "brwn");
        assert_eq!(first["index"], 1);
        assert_eq!(first["total"], 2);
        assert_eq!(first["context"]["before"], "The quick ");
        assert_eq!(first["context"]["after"], " fox jumps.");

        let second = s.run("review.spelling", &json!({})).unwrap();
        assert_eq!(second["text"], "mispeled");
        assert_eq!(second["index"], 2);
        assert_eq!(second["total"], 2);
    }

    #[test]
    fn background_proofing_distinguishes_two_grammar_findings_at_the_same_range() {
        let mut session = Session::new(Document::from_text("a apple."));
        let key = ProofKey::current(&session);
        let snapshot = ProofSnapshot::new(&session, key).unwrap();
        let report = snapshot.scan(|| false).unwrap();
        let ids: Vec<_> = report.issues.iter().filter(|id| (id.start, id.end, id.kind) == (0, 1, ProofKind::Grammar)).collect();
        assert_eq!(ids.len(), 2);
        assert_eq!((ids[0].occurrence, ids[1].occurrence), (0, 1));
        assert_eq!(snapshot.details(ids[0]).unwrap()["suggestions"][0], "A");
        assert_eq!(ProofSnapshot::for_issue(&session, key, ids[1]).unwrap().details(ids[1]).unwrap()["suggestions"][0], "an");
        let (result, chosen) = run_next(&mut session, &json!({}), None).unwrap();
        assert_eq!(chosen.as_ref(), Some(ids[0]));
        assert_eq!(result["suggestions"][0], "A");
    }

    #[test]
    fn background_proofing_caps_results_and_cancels_during_a_clean_story() {
        for count in [499, 500, 501] {
            let session = Session::new(Document::from_text(&"A brwn fox.\n".repeat(count)));
            let report = ProofSnapshot::new(&session, ProofKey::current(&session)).unwrap().scan(|| false).unwrap();
            assert_eq!(report.issues.len(), count.min(500));
            assert_eq!(report.more, count > 500);
            for (index, issue) in report.issues.iter().enumerate() {
                assert_eq!(*issue.path, Path(vec![index as u32]));
            }
        }
        let session = Session::new(Document::from_text(&"A brown fox.\n".repeat(100)));
        let snapshot = ProofSnapshot::new(&session, ProofKey::current(&session)).unwrap();
        let visited = std::cell::Cell::new(0);
        assert!(
            snapshot
                .scan(|| {
                    visited.set(visited.get() + 1);
                    visited.get() >= 10
                })
                .is_none()
        );
        assert!(visited.get() < 20);
        assert!(snapshot.scan(|| false).unwrap().issues.is_empty());
    }

    #[test]
    fn background_proofing_checks_only_the_active_story_including_nested_cells() {
        let mut document = Document::from_text("A brwn fox.");
        let mut inner = Table::new(1, 1, 100.0);
        inner.rows[0].cells[0].blocks = vec![para_block(Paragraph::with_text("A blak cat.", Default::default()))];
        let mut outer = Table::new(1, 1, 200.0);
        outer.rows[0].cells[0].blocks = vec![Arc::new(Block::Grid(inner))];
        let story = StoryRef::part(document.add_part(document::PartKind::Header, vec![Arc::new(Block::Grid(outer))]));
        let mut session = Session::new(document);
        session.set_selection(Selection::caret(Pos::new(story, Path(vec![0, 0, 0, 0, 0, 0, 0]), 0)));
        let selection = session.sel.clone();
        let doc = session.doc.clone();
        let snapshot = ProofSnapshot::new(&session, ProofKey::current(&session)).unwrap();
        let report = snapshot.scan(|| false).unwrap();
        assert_eq!(report.issues.len(), 1);
        assert_eq!(*report.issues[0].path, selection.drag.start.path);
        assert_eq!(snapshot.details(&report.issues[0]).unwrap()["text"], "blak");
        assert_eq!(session.sel, selection);
        assert_eq!(session.doc, doc);
    }

    #[test]
    fn background_proofing_reports_no_issues_when_the_story_has_no_blocks() {
        let mut session = Session::new(Document::from_text("A brwn fox."));
        session.set_selection(Selection::caret(Pos::new(StoryRef::part(10), Path(vec![0]), 0)));
        let snapshot = ProofSnapshot::new(&session, ProofKey::current(&session)).unwrap();
        let report = snapshot.scan(|| false).unwrap();
        assert!(report.issues.is_empty());
        assert!(!report.more);
    }

    #[test]
    fn displayed_correction_targets_its_original_range_after_caret_movement() {
        let mut session = Session::new(Document::from_text("A brwn fox.\nA blak cat."));
        let key = ProofKey::current(&session);
        let report = ProofSnapshot::new(&session, key).unwrap().scan(|| false).unwrap();
        let id = &report.issues[0];
        session.set_selection(Selection::caret(Pos::body(1, 3)));
        apply_suggestion(&mut session, key, id, "brwn", "brown").unwrap();
        assert_eq!(session.doc.plain_text(StoryRef::Body), "A brown fox.\nA blak cat.");
        let selection = session.sel.clone();
        assert_eq!(apply_suggestion(&mut session, key, id, "brwn", "blue").unwrap()["stale"], true);
        assert_eq!(session.sel, selection);
        session.run("edit.undo", &json!({})).unwrap();
        assert_eq!(session.doc.plain_text(StoryRef::Body), "A brwn fox.\nA blak cat.");
    }

    #[test]
    fn displayed_correction_obeys_protection_at_the_target() {
        let mut session = Session::new(Document::from_text("A brwn fox.\nA blak cat."));
        session.set_selection(Selection::new(Pos::body(1, 0), Pos::body(1, 11)));
        session.run("review.restrict", &json!({"exception": "add"})).unwrap();
        session.run("review.restrict", &json!({"mode": "readOnly"})).unwrap();
        session.set_selection(Selection::caret(Pos::body(1, 3)));
        let selection = session.sel.clone();
        let key = ProofKey::current(&session);
        let report = ProofSnapshot::new(&session, key).unwrap().scan(|| false).unwrap();
        assert!(matches!(apply_suggestion(&mut session, key, &report.issues[0], "brwn", "brown"), Err(CmdError::Disabled(_))));
        assert_eq!(session.sel, selection);
        assert_eq!(session.doc.plain_text(StoryRef::Body), "A brwn fox.\nA blak cat.");
        session.set_selection(Selection::caret(Pos::body(0, 3)));
        apply_suggestion(&mut session, key, &report.issues[1], "blak", "black").unwrap();
        assert_eq!(session.doc.plain_text(StoryRef::Body), "A brwn fox.\nA black cat.");
    }
}
