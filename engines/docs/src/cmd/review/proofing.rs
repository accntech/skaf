use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::ops::ControlFlow;

use layout::Placed;
use layout::para::{is_list_item, paragraph_issues, proof_runs};
use document::{Block, Document, PARA_WALK_DEPTH, Paragraph, Path, count_chars, count_chars_no_spaces, count_words};
use proof::{Issue, IssueKind, Options, ProofLang, suggest_in};

use super::{CmdError, CmdResult, Pos, Selection, Session, StoryRef, Value, json, p, pos_json};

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
    doc: &'a Document,
    options: Options,
}

impl<'a> Checker<'a> {
    fn new(session: &'a Session) -> Self {
        Self { doc: &session.doc, options: session.prefs.spelling() }
    }

    fn check(&self, para: &Paragraph) -> Vec<Issue> {
        let runs = proof_runs(self.doc, para, None);
        paragraph_issues(para, &runs, &self.options, true, is_list_item(self.doc, para))
    }

    fn at(&self, pos: &Pos, exact: Option<(usize, usize)>) -> Option<(&'a Paragraph, Issue)> {
        let para = self.doc.para_at(pos)?;
        let issues = self.check(para);
        let index = exact
            .and_then(|range| issues.iter().position(|issue| (issue.start, issue.end) == range))
            .or_else(|| issues.iter().position(|issue| (issue.start..=issue.end).contains(&pos.off)))?;
        Some((para, issues.into_iter().nth(index)?))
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
    let (_, issue) = Checker::new(s).at(at, selected_range(s, at))?;
    let sel = issue_selection(at.story, &at.path, &issue);
    Some((sel.drag.start, sel.drag.end, issue))
}

type SpellingSuggestions<'a> = HashMap<(ProofLang, &'a str), Vec<String>>;

fn issue_context(text: &str, start: usize, end: usize) -> (String, String) {
    const MAX_SIDE_CHARS: usize = 32;
    let before_raw = text.get(..start).unwrap_or_default();
    let after_raw = text.get(end..).unwrap_or_default();

    let before = {
        let chars: Vec<(usize, char)> = before_raw.char_indices().collect();
        if chars.len() <= MAX_SIDE_CHARS {
            before_raw.replace(['\n', '\r', '\t'], " ")
        } else {
            let cut = chars[chars.len() - MAX_SIDE_CHARS].0;
            let slice = &before_raw[cut..];
            let trimmed = slice.find(char::is_whitespace).map_or(slice, |ws| &slice[ws..]).trim_start();
            format!("…{}", trimmed.replace(['\n', '\r', '\t'], " "))
        }
    };
    let after = {
        let chars: Vec<(usize, char)> = after_raw.char_indices().collect();
        if chars.len() <= MAX_SIDE_CHARS {
            after_raw.replace(['\n', '\r', '\t'], " ")
        } else {
            let cut = chars[MAX_SIDE_CHARS].0;
            let slice = &after_raw[..cut];
            let trimmed = slice.rfind(char::is_whitespace).map_or(slice, |ws| &slice[..ws]).trim_end();
            format!("{}…", trimmed.replace(['\n', '\r', '\t'], " "))
        }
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
    visit: &mut impl FnMut(&Path, &'a Paragraph) -> ControlFlow<T>,
) -> ControlFlow<T> {
    let depth = path.0.len();
    if depth / 3 > PARA_WALK_DEPTH {
        return ControlFlow::Continue(());
    }

    let skip = after.first().copied().unwrap_or_default() as usize;
    for (index, block) in blocks.iter().enumerate().skip(skip) {
        path.0.push(index as u32);
        let tail = if index == skip && !after.is_empty() { &after[1..] } else { &[] };
        match block.as_ref() {
            Block::Text(para) if index != skip || after.is_empty() => visit(path, para)?,
            Block::Text(_) => {}
            Block::Grid(table) => {
                let first_row = tail.first().copied().unwrap_or_default() as usize;
                for (r, row) in table.rows.iter().enumerate().skip(first_row) {
                    let first_col = if r == first_row { tail.get(1).copied().unwrap_or_default() as usize } else { 0 };
                    for (c, cell) in row.cells.iter().enumerate().skip(first_col) {
                        path.0.extend([r as u32, c as u32]);
                        let cell_bound = if r == first_row && c == first_col { tail.get(2..).unwrap_or_default() } else { &[] };
                        visit_paragraphs(&cell.blocks, path, cell_bound, visit)?;
                        path.0.truncate(depth + 1);
                    }
                }
            }
        }
        path.0.truncate(depth);
    }
    ControlFlow::Continue(())
}

fn find_next(s: &Session, wrap: bool) -> Option<(Selection, Value)> {
    let caret = (&s.sel.drag.start).max(&s.sel.drag.end);
    let checker = Checker::new(s);
    let story = s.doc.story(caret.story)?;
    let mut from_caret = None;
    if !caret.path.0.is_empty()
        && caret.path.depth() <= PARA_WALK_DEPTH
        && let Some(para) = s.doc.para_at(caret)
    {
        let mut first = None;
        for issue in checker.check(para) {
            if issue.start >= caret.off {
                let selected = issue_selection(caret.story, &caret.path, &issue);
                let result = describe_issue(para, &issue, &selected, None);
                return Some((selected, result));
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
        if let Some(issue) = checker.check(para).into_iter().next() {
            let selected = issue_selection(caret.story, path, &issue);
            let result = describe_issue(para, &issue, &selected, None);
            ControlFlow::Break(Some((selected, result)))
        } else {
            ControlFlow::Continue(())
        }
    };
    if let ControlFlow::Break(found) = visit_paragraphs(story, &mut path, after, &mut first_issue) {
        return found;
    }
    if wrap && let Some((para, earlier)) = from_caret {
        let mut before_caret = |path: &Path, para: &Paragraph| {
            if path >= &caret.path { ControlFlow::Break(None) } else { first_issue(path, para) }
        };
        if let ControlFlow::Break(Some(found)) = visit_paragraphs(story, &mut path, &[], &mut before_caret) {
            return Some(found);
        }
        if let Some(issue) = earlier {
            let selected = issue_selection(caret.story, &caret.path, &issue);
            let result = describe_issue(para, &issue, &selected, None);
            return Some((selected, result));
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
    let _ = visit_paragraphs(story, &mut Path::default(), &[], &mut |path, para| {
        for issue in checker.check(para) {
            total += 1;
            if index.is_none()
                && path == &target.drag.start.path
                && issue.start == target.drag.start.off
                && issue.end == target.drag.end.off
            {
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
    if let Some((selection, mut result)) = find_next(s, p::bool(v, "wrap").unwrap_or(true)) {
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
        return Ok(result);
    }
    s.status = "Finished checking spelling and grammar.".into();
    Ok(json!({"done": true}))
}

pub(super) fn all_issues(s: &mut Session, _: &Value) -> CmdResult {
    const REPORT_LIMIT: usize = 500;
    let mut results = Vec::new();
    if let Some(body) = s.doc.story(StoryRef::Body) {
        let checker = Checker::new(s);
        let mut cache = HashMap::new();
        let _ = visit_paragraphs(body, &mut Path::default(), &[], &mut |path, para| {
            for issue in checker.check(para) {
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
    let Some((para, issue)) = Checker::new(s).at(pos, exact) else {
        return Ok(Value::Null);
    };
    let selected = issue_selection(pos.story, &pos.path, &issue);
    Ok(describe_issue(para, &issue, &selected, None))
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

    use document::{Table, para_block};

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
}
