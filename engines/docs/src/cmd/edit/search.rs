//! A text projection shared by Find, highlighting and replacement. Adjacent
//! formatting runs share an origin. A revision gap starts a new search range,
//! while keeping the surrounding live text visible to regex anchors.
use super::find_pattern::{self as pattern, ExpansionBudget, Opts, PARA_MARK, Piece, Quotes, SECT_MARK};
use crate::{CmdError, Session};
use regex_automata::{Input, PatternID, meta::Regex, util::syntax};
use document::{Paragraph, Path, Pos, StoryRef};
use std::{borrow::Cow, ops::Range};

pub(crate) struct Found {
    pub a: Pos,
    pub b: Pos,
    /// An empty replacement removes the matched text. No replacement means
    /// a search-only match or text that already has the intended quotes.
    pub replacement: Option<String>,
}

struct Origin {
    start: usize,
    path: usize,
    offset: usize,
    separator: bool,
}

#[derive(Default)]
struct TextWindow {
    text: String,
    origins: Vec<Origin>,
    limits: Vec<usize>,
    breaks: Vec<usize>,
}

impl TextWindow {
    fn reset(&mut self) {
        self.origins.clear();
        self.limits.clear();
        self.breaks.clear();
        self.text.clear();
    }

    fn append(&mut self, index: usize, para: &Paragraph, separator: Option<char>) {
        let mut cursor = 0;
        for (range, style) in para.run_ranges() {
            if style.del.is_some() || range.is_empty() {
                continue;
            }
            let Some(part) = para.text.get(range.clone()) else { continue };
            if cursor != range.start {
                self.limits.push(self.text.len())
            }
            if cursor == 0 || cursor != range.start {
                self.origins.push(Origin { start: self.text.len(), path: index, offset: range.start, separator: false });
            }
            self.text.push_str(part);
            cursor = range.end;
        }
        if let Some(ch) = separator {
            let start = self.text.len();
            if cursor != para.text.len() {
                self.limits.push(start)
            }
            self.origins.push(Origin { start, path: index, offset: para.text.len(), separator: true });
            if ch == '\n' {
                self.breaks.push(start)
            }
            self.text.push(ch);
        }
    }

    fn locate(&self, story: StoryRef, paths: &[Path], byte: usize, end: bool) -> Option<Pos> {
        // An end boundary belongs to the previous byte, including the case
        // where a deleted run lies between two consecutive live bytes.
        let probe = byte.checked_sub(usize::from(end))?;
        let count = self.origins.partition_point(|origin| origin.start <= probe);
        let origin = self.origins.get(count.checked_sub(1)?)?;
        let (index, off) = if origin.separator && end { (origin.path + 1, 0) } else { (origin.path, origin.offset + (byte - origin.start)) };
        Some(Pos::new(story, paths.get(index)?.clone(), off))
    }

    fn excerpt(&self, range: Range<usize>) -> Cow<'_, str> {
        let value = &self.text[range.clone()];
        let first = self.breaks.partition_point(|&byte| byte < range.start);
        let Some(&start) = self.breaks.get(first).filter(|&&byte| byte < range.end) else { return Cow::Borrowed(value) };
        let mut result = String::with_capacity(value.len());
        result.push_str(&self.text[range.start..start]);
        let mut next = start;
        for &at in &self.breaks[first..] {
            if at >= range.end {
                break;
            }
            result.push_str(&self.text[next..at]);
            result.push(PARA_MARK);
            next = at + 1;
        }
        result.push_str(&self.text[next..range.end]);
        Cow::Owned(result)
    }
}

pub(super) struct SearchPlan {
    regex: Regex,
    multiline: bool,
    spans: bool,
    template: Option<Vec<Piece>>,
    smart: bool,
    budget: ExpansionBudget,
}

impl SearchPlan {
    pub(super) fn build(s: &Session, replacing: bool) -> Result<Self, CmdError> {
        let state = &s.find;
        let opts = Opts {
            regex: state.regex,
            wildcards: state.wildcards,
            literal: state.literal,
            ignore_space: state.ignore_space,
            ignore_punct: state.ignore_punct,
            match_case: state.match_case,
            prefix: state.match_prefix,
            suffix: state.match_suffix,
            whole_word: state.whole_word,
        };
        let query = pattern::compile(&state.query, &opts).map_err(CmdError::Params)?;
        let syntax = syntax::Config::new().multi_line(opts.regex).case_insensitive(query.case_insensitive);
        let regex = Regex::builder()
            .configure(Regex::config().nfa_size_limit(Some(1 << 20)))
            .syntax(syntax)
            .build(&query.pattern)
            .map_err(|error| CmdError::Params(format!("bad pattern: {error}")))?;
        let template = replacing.then(|| {
            let parts = pattern::parse_replace(&state.replace, &opts);
            pattern::resolve_names(parts, &|key| regex.group_info().to_index(PatternID::ZERO, key))
        });
        let settings = &s.prefs.autocorrect;
        let smart = settings.enabled && settings.smart_quotes && template.as_deref().is_some_and(pattern::has_typed_quote);
        Ok(Self { regex, spans: query.spans_paras, multiline: opts.regex, smart, template, budget: ExpansionBudget::default() })
    }

    fn separator(&self, para: &Paragraph, path: &Path, next: Option<&Path>) -> Option<char> {
        if !self.spans {
            return None;
        }
        let other = next?;
        if path.parent() != other.parent() || path.last().checked_add(1) != Some(other.last()) {
            return None;
        }
        if self.multiline {
            return (para.section.is_none() && para.mark.del.is_none()).then_some('\n');
        }
        Some(if para.section.is_some() { SECT_MARK } else { PARA_MARK })
    }

    pub(super) fn scan(&mut self, s: &Session, story: StoryRef, chain: bool) -> Result<Vec<Found>, CmdError> {
        if s.find.query.is_empty() {
            return Ok(Vec::new());
        }
        let paths = s.doc.para_paths(story);
        let mut window = TextWindow::default();
        let mut hits = Vec::new();
        let mut caps = self.regex.create_captures();
        for (i, path) in paths.iter().enumerate() {
            if let Some(paragraph) = s.doc.para(story, path) {
                let boundary = self.separator(paragraph, path, paths.get(i + 1));
                window.append(i, paragraph, boundary);
                if boundary.is_some() {
                    continue;
                }
            }
            let mut cursor = 0;
            let mut previous = None;
            for limit in window.limits.iter().copied().chain(std::iter::once(window.text.len())) {
                while cursor < limit {
                    let input = Input::new(&window.text).range(cursor..limit);
                    self.regex.search_captures(&input, &mut caps);
                    let Some(m) = caps.get_match() else { break };
                    cursor = m.end();
                    if m.is_empty() {
                        let Some(ch) = window.text[cursor..limit].chars().next() else { break };
                        cursor += ch.len_utf8();
                        continue;
                    }
                    let Some(a) = window.locate(story, &paths, m.start(), false) else { continue };
                    let Some(b) = window.locate(story, &paths, m.end(), true) else { continue };
                    let replacement = if let Some(template) = self.template.as_deref() {
                        let before = match previous {
                            Some((edge, last)) if edge == m.start() => last,
                            _ => window.text[..m.start()].chars().next_back(),
                        }
                        .filter(|&c| c != SECT_MARK);
                        let mode = if self.smart { Quotes::Smart { before } } else { Quotes::Straight };
                        let replacement = self
                            .budget
                            .expand(
                                template,
                                &window.excerpt(m.range()),
                                &|idx| caps.get_group(idx).map(|capture| window.excerpt(capture.range())),
                                &s.clipboard_text,
                                mode,
                            )
                            .map_err(|e| CmdError::Params(e.into()))?;
                        let original = &window.text[m.range()];
                        let keep = self.smart && pattern::already_curled(original, &replacement);
                        if chain && self.smart {
                            let text = if keep { original } else { replacement.as_str() };
                            previous = Some((cursor, text.chars().next_back().or(before)));
                        }
                        (!keep).then_some(replacement)
                    } else {
                        None
                    };
                    hits.push(Found { a, b, replacement });
                    if hits.len() == 100_000 {
                        return Ok(hits);
                    }
                }
                cursor = limit;
            }
            window.reset();
        }
        Ok(hits)
    }
}

pub(crate) fn search_full(s: &Session, story: StoryRef, with_rep: bool) -> Result<Vec<Found>, CmdError> {
    if s.find.query.is_empty() {
        return Ok(vec![]);
    }
    SearchPlan::build(s, with_rep)?.scan(s, story, false)
}

pub(crate) fn search(s: &Session, story: StoryRef) -> Result<Vec<(Pos, Pos)>, CmdError> {
    if s.find.fuzzy && let Some(query) = skaf_search::FuzzyQuery::new(&s.find.query, s.find.match_case) {
        let paths = s.doc.para_paths(story);
        let mut window = TextWindow::default();
        let mut matches = Vec::new();
        for (index, path) in paths.iter().enumerate() {
            let Some(paragraph) = s.doc.para(story, path) else { continue };
            window.append(index, paragraph, None);
            let mut start = 0;
            for end in window.limits.iter().copied().chain(std::iter::once(window.text.len())) {
                let (mut offsets, chars): (Vec<_>, Vec<_>) = window.text[start..end].char_indices().unzip();
                offsets.push(end - start);
                for range in query.find(&chars, 100_000 - matches.len()) {
                    let a = window.locate(story, &paths, start + offsets[range.start], false);
                    let b = window.locate(story, &paths, start + offsets[range.end], true);
                    if let (Some(a), Some(b)) = (a, b) {
                        matches.push((a, b));
                    }
                }
                if matches.len() == 100_000 {
                    return Ok(matches);
                }
                start = end;
            }
            window.reset();
        }
        return Ok(matches);
    }
    let matches = search_full(s, story, false)?;
    Ok(matches.into_iter().map(|Found { a, b, .. }| (a, b)).collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use document::Document;

    #[test]
    fn late_clipboard_limit_error_preserves_document_and_selection() {
        let mut editor = Session::new(Document::from_text("A A"));
        editor.find.query = "A".into();
        editor.find.replace = "^c".into();
        editor.clipboard_text = "🙂".into();
        let caret = editor.sel.clone();
        let undo = editor.undo_mark();
        let mut plan = SearchPlan::build(&editor, true).unwrap();
        plan.budget = ExpansionBudget::for_test(7);
        let err = super::super::apply_all(&mut editor, plan).unwrap_err();
        assert!(matches!(err,CmdError::Params(msg) if msg.contains("expansion")));
        assert_eq!(editor.doc.para_at(&Pos::body(0, 0)).unwrap().text.as_str(), "A A");
        assert_eq!(editor.sel, caret);
        assert_eq!(editor.undo_mark(), undo);
    }
}
