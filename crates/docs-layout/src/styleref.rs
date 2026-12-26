//! Word STYLEREF field parsing, style indexing, and nearest-match lookup.

use std::{borrow::Cow, collections::HashMap, sync::Arc};

use skaf_docs_model::{
    Document, Paragraph, Path, StoryRef, StyleKind,
    numbering::{Counters, NumberingIndex},
    para::{InlineObject, OBJ},
    section::NumFormat,
};

pub const NO_TEXT: &str = "Error: no paragraph in this style.";

/// Content to return after locating the target paragraph.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Number {
    #[default]
    Content,
    Label(LabelScope),
    ChapterIndex,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LabelScope {
    Local,
    IncludingParents,
}

#[allow(non_upper_case_globals)]
impl Number {
    pub const Text: Self = Self::Content;
    pub const Plain: Self = Self::Label(LabelScope::Local);
    pub const Full: Self = Self::Label(LabelScope::IncludingParents);
    pub const Chapter: Self = Self::ChapterIndex;

    fn read(key: u8) -> Option<Self> {
        match key {
            b'n' => Some(Self::Plain),
            b'w' | b'r' => Some(Self::Full),
            b's' => Some(Self::Chapter),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct StyleRefCode<S = String> {
    pub style: S,
    pub last: bool,
    pub number: Number,
    pub position: bool,
    pub suppress: bool,
}

fn take_word<'s>(input: &mut &'s str) -> Option<(Cow<'s, str>, bool)> {
    let text = input.trim_start();
    if text.is_empty() {
        return None;
    }
    if let Some(value) = text.strip_prefix('"') {
        let mut unescaped = String::new();
        let mut rest = value;
        while let Some(end) = rest.find(['"', '\\']) {
            let (prefix, tail) = rest.split_at(end);
            if let Some(after) = tail.strip_prefix('"') {
                *input = after;
                if unescaped.is_empty() && rest.len() == value.len() {
                    return Some((Cow::Borrowed(prefix), true));
                }
                unescaped.push_str(prefix);
                return Some((Cow::Owned(unescaped), true));
            }
            let after = &tail[1..];
            unescaped.push_str(prefix);
            if matches!(after.as_bytes().first(), Some(b'"' | b'\\')) {
                unescaped.push(char::from(after.as_bytes()[0]));
                rest = &after[1..];
            } else {
                unescaped.push('\\');
                rest = after;
            }
        }
        *input = "";
        if unescaped.is_empty() && rest.len() == value.len() {
            return Some((Cow::Borrowed(rest), true));
        }
        unescaped.push_str(rest);
        return Some((Cow::Owned(unescaped), true));
    }
    let end = text.find(|ch: char| ch == '"' || ch.is_whitespace()).unwrap_or(text.len());
    let (word, after) = text.split_at(end);
    *input = after;
    Some((Cow::Borrowed(word), false))
}

pub fn parse(instruction: &str) -> StyleRefCode {
    let StyleRefCode { style, last, number, position, suppress } = read_code(instruction);
    StyleRefCode { style: style.into_owned(), last, number, position, suppress }
}

// Formatted field results normally need the style only for one lookup.
// A single name can point directly into the instruction string.
fn read_code(mut instruction: &str) -> StyleRefCode<Cow<'_, str>> {
    let mut code = StyleRefCode::<Cow<'_, str>>::default();
    take_word(&mut instruction);
    while let Some((word, quoted)) = take_word(&mut instruction) {
        let delimiter = if quoted { None } else { word.strip_prefix('\\') };
        if let Some(switch) = delimiter {
            match switch.as_bytes().first().map(u8::to_ascii_lowercase) {
                Some(b'l') => code.last = true,
                Some(b'p') => code.position = true,
                Some(b't') => code.suppress = true,
                Some(b'*' | b'@' | b'#') => {
                    take_word(&mut instruction);
                }
                Some(key) => {
                    if let Some(number) = Number::read(key) {
                        code.number = number;
                    }
                }
                None => {}
            }
        } else if code.style.is_empty() {
            code.style = word;
        } else if !quoted {
            let label = code.style.to_mut();
            label.push(' ');
            label.push_str(&word);
        }
    }
    code
}

type StyleId = usize;

#[derive(Clone, Copy, Debug)]
struct Target {
    id: StyleId,
    character: bool,
}

#[derive(Clone, Debug, Default)]
struct ListText {
    label: Option<String>,
    // Level, counter and visibility in the pattern.
    levels: Vec<(u8, String, bool)>,
    depth: u8,
}

#[derive(Clone, Debug)]
struct Entry {
    block: usize,
    text: String,
    first_runs: Vec<(StyleId, String)>,
    list: ListText,
    ordinal: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum At<Boundary = usize> {
    Visible(PageSpan<Boundary>),
    Through(Boundary),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct PageSpan<B> {
    first: B,
    last: Option<B>,
}

impl<B> At<B> {
    pub fn sheet(first: B, last: Option<B>) -> Self {
        Self::Visible(PageSpan { first, last })
    }
}

impl At {
    fn find(self, hits: &[usize], len: usize, from_bottom: bool) -> Option<(usize, bool)> {
        let after = match self {
            Self::Through(row) => {
                let tail = len.checked_sub(1)?;
                let bound = row.min(tail);
                hits.partition_point(|&candidate| candidate <= bound)
            }
            Self::Visible(PageSpan { first, last }) => {
                let page_start = hits.partition_point(|&candidate| candidate < first);
                let page_end = last.map_or(page_start, |bound| hits.partition_point(|&candidate| candidate <= bound));
                if page_start < page_end {
                    let selected = if from_bottom { page_end - 1 } else { page_start };
                    return Some((hits[selected], true));
                }
                if let Some(&candidate) = hits[..page_start].last() {
                    return Some((candidate, false));
                }
                page_end
            }
        };
        after.checked_sub(1).map(|previous| (hits[previous], false)).or_else(|| hits.get(after).map(|&row| (row, true)))
    }
}

impl At<&Path> {
    /// Resolve every referenced address against one index snapshot.
    pub fn resolve(self, index: &StyleIndex) -> Option<At> {
        Some(match self {
            Self::Visible(PageSpan { first, last }) => At::sheet(index.index_of(first)?, last.and_then(|p| index.index_of(p))),
            Self::Through(path) => At::Through(index.index_of(path)?),
        })
    }
}

#[derive(Clone, Debug, Default)]
struct Postings {
    name: Arc<str>,
    paragraphs: Vec<usize>,
    characters: Vec<usize>,
}

#[derive(Clone, Debug, Default)]
pub struct StyleIndex {
    body: Vec<Entry>,
    paths: HashMap<Path, usize>,
    names: HashMap<String, Target>,
    ids: HashMap<Arc<str>, StyleId>,
    styles: Vec<Postings>,
    headings: [Option<StyleId>; 9],
}

fn clean(mut text: String) -> String {
    if text.chars().any(char::is_control) {
        text = text.chars().map(|ch| if ch.is_control() { ' ' } else { ch }).collect();
    }
    text.truncate(text.trim_end().len());
    let start = text.len() - text.trim_start().len();
    if start != 0 {
        text.drain(..start);
    }
    text
}

fn list_text(p: &Paragraph, doc: &Document, index: &NumberingIndex<'_>, counters: &mut Counters) -> ListText {
    let mut record = ListText::default();
    let direct = p.props.numbering.or_else(|| doc.styles.resolve_para(&p.props).numbering);
    if let Some(num) = direct.filter(|n| n.num() != 0)
        && let Some((label, level)) = counters.next_label_indexed(index, num.num(), num.level())
        && level.format != NumFormat::Bullet
    {
        record.depth = num.level().min(8);
        let values = counters.counted_values_indexed(index, num.num());
        for depth in 0..=record.depth {
            let Some(ancestor) = index.level(num.num(), depth) else {
                continue;
            };
            if matches!(ancestor.format, NumFormat::None | NumFormat::Bullet) {
                continue;
            }
            let value = values[usize::from(depth)].unwrap_or(ancestor.start);
            let format = if level.legal && ancestor.format != NumFormat::DecimalZero { NumFormat::Decimal } else { ancestor.format };
            let token = [b'%', b'1' + depth];
            record.levels.push((depth, format.format(value), level.text.as_bytes().windows(2).any(|s| s == token)));
        }
        record.label = Some(label);
    }
    if p.section.is_some() {
        counters.section_break(&doc.numbering);
    }
    record
}

impl StyleIndex {
    fn intern_id(&mut self, name: &str) -> StyleId {
        if let Some(&id) = self.ids.get(name) {
            return id;
        }
        let name = Arc::<str>::from(name);
        let id = self.styles.len();
        self.ids.insert(Arc::clone(&name), id);
        self.styles.push(Postings { name, ..Postings::default() });
        id
    }

    pub fn build(doc: &Document) -> Self {
        let mut index = Self::default();
        for definition in &doc.styles.styles {
            let id = index.intern_id(&definition.id);
            let target = Target { id, character: definition.kind == StyleKind::Character };
            index.names.entry(definition.name.to_lowercase()).or_insert(target);
            index.names.insert(definition.id.to_lowercase(), target);
        }
        let numbering = NumberingIndex::new(&doc.numbering);
        let mut counters = Counters::default();
        for path in doc.para_paths(StoryRef::Body) {
            let Some(p) = doc.para(StoryRef::Body, &path) else {
                continue;
            };
            let style = index.intern_id(p.props.style.as_deref().unwrap_or("Normal"));
            let row = index.body.len();
            let hits = &mut index.styles[style].paragraphs;
            hits.push(row);
            let ordinal = u32::try_from(hits.len()).unwrap_or(u32::MAX);
            let block = path.0.first().copied().unwrap_or(0) as usize;
            let first_runs = index.index_runs(p, row);
            let list = list_text(p, doc, &numbering, &mut counters);
            index.paths.insert(path, row);
            index.body.push(Entry { block, text: clean(p.plain_text()), first_runs, list, ordinal });
        }
        for (i, heading) in index.headings.iter_mut().enumerate() {
            let level = i + 1;
            *heading = index
                .names
                .get(&format!("heading {level}"))
                .or_else(|| index.names.get(&format!("heading{level}")))
                .map(|target| target.id)
                .or_else(|| index.ids.get(format!("Heading{level}").as_str()).copied());
        }
        index
    }

    fn index_runs(&mut self, p: &Paragraph, row: usize) -> Vec<(StyleId, String)> {
        let mut offset = 0usize;
        let mut position = None;
        let mut previous = None;
        let mut picked: Vec<(StyleId, String)> = Vec::new();
        for run in &p.runs {
            let start = offset;
            offset = start.saturating_add(run.len);
            let Some(name) = run.props.style.as_deref() else {
                continue;
            };
            let Some(value) = p.text.get(start..offset) else {
                continue;
            };
            let id = self.intern_id(name);
            if previous != Some(id) {
                previous = Some(id);
                let hits = &mut self.styles[id].characters;
                position = if hits.last() == Some(&row) {
                    None
                } else {
                    hits.push(row);
                    let slot = picked.len();
                    picked.push((id, String::new()));
                    Some(slot)
                };
            }
            if let Some((_, fragment)) = position.and_then(|slot| picked.get_mut(slot)) {
                fragment.extend(value.chars().filter(|&ch| ch != OBJ));
            }
        }
        picked
    }

    pub fn index_of(&self, path: &Path) -> Option<usize> {
        let &row = self.paths.get(path)?;
        Some(row)
    }

    pub fn page_at<'a>(&self, paths: impl Iterator<Item = &'a Path>, first_block: usize) -> At {
        let mut hits = paths.filter_map(|p| self.index_of(p));
        let Some(seed) = hits.next() else {
            let first = self.body.partition_point(|entry| entry.block < first_block);
            return At::sheet(first, None);
        };
        let (first, last) = hits.fold((seed, seed), |(lo, hi), row| (lo.min(row), hi.max(row)));
        At::sheet(first, Some(last))
    }

    fn target(&self, lookup: &str) -> Option<Target> {
        let name = lookup.trim();
        if let Ok(level) = name.parse::<u8>() {
            let id = *self.headings.get(usize::from(level.checked_sub(1)?))?.as_ref()?;
            return Some(Target { id, character: false });
        }
        let key = if name.bytes().all(|b| b.is_ascii() && !b.is_ascii_uppercase()) { Cow::Borrowed(name) } else { Cow::Owned(name.to_lowercase()) };
        if let Some(&target) = self.names.get(key.as_ref()) {
            return Some(target);
        }
        // Word can derive a localized heading id by stripping its accented
        // letters. Limit this fallback to the matching built-in heading.
        if name.is_ascii() {
            return None;
        }
        let compressed: String = name.chars().filter(char::is_ascii_alphanumeric).map(|c| c.to_ascii_lowercase()).collect();
        let level = compressed.as_bytes().last().copied().filter(|c| (b'1'..=b'9').contains(c))? - b'0';
        let target = *self.names.get(&format!("heading {level}"))?;
        let same_heading = self.styles[target.id].name.eq_ignore_ascii_case(&compressed);
        (same_heading && compressed.bytes().any(|ch| ch.is_ascii_alphabetic())).then_some(target)
    }

    pub fn eval(&self, instruction: &str, at: At) -> String {
        let code = read_code(instruction);
        let Some(target) = self.target(&code.style) else {
            return NO_TEXT.to_owned();
        };
        let style = &self.styles[target.id];
        let hits = if target.character { &style.characters } else { &style.paragraphs };
        let Some((row, below)) = at.find(hits, self.body.len(), code.last) else {
            return NO_TEXT.to_owned();
        };
        let p = &self.body[row];
        let mut value = match code.number {
            Number::Text if code.position => String::new(),
            Number::Text if target.character => {
                p.first_runs.iter().find(|(id, _)| *id == target.id).map_or_else(String::new, |(_, text)| clean(text.clone()))
            }
            Number::Text => p.text.clone(),
            Number::Chapter => p.list.chapter(p.ordinal),
            Number::Plain | Number::Full => p.list.number(p.ordinal, &code),
        };
        if code.position {
            if !value.is_empty() {
                value.push(' ');
            }
            value.push_str(if below { "below" } else { "above" });
        }
        value
    }
}

fn chapter_number(label: &str) -> &str {
    trim_number(label.split_whitespace().next_back().unwrap_or_default())
}

fn trim_number(word: &str) -> &str {
    word.trim_matches(|ch: char| !ch.is_alphanumeric())
}

impl ListText {
    fn chapter(&self, ordinal: u32) -> String {
        let part = self.label.as_deref().and_then(|label| {
            let shown = label.split_whitespace().rev().find_map(|word| numeric_fragment(word, &self.levels)).map(trim_number);
            shown.or_else(|| self.levels.iter().any(|&(depth, _, _)| depth == self.depth).then(|| chapter_number(label)))
        });
        part.filter(|s| !s.is_empty()).map_or_else(|| ordinal.to_string(), str::to_owned)
    }

    fn number(&self, ordinal: u32, code: &StyleRefCode<Cow<'_, str>>) -> String {
        let Some(label) = &self.label else {
            return ordinal.to_string();
        };
        let own =
            if code.suppress { Cow::Owned(suppress(label, &self.levels, self.depth)) } else { Cow::Borrowed(label.trim().trim_end_matches('.')) };
        if code.number != Number::Full {
            return own.into_owned();
        }
        let prefixes = self.levels.iter().filter_map(|(depth, value, shown)| (*depth < self.depth && !*shown).then_some(value.as_str()));
        let mut result = String::new();
        for part in prefixes.chain((!own.is_empty()).then_some(own.as_ref())) {
            if !result.is_empty() {
                result.push('.');
            }
            result.push_str(part);
        }
        result
    }
}

fn suppress(label: &str, levels: &[(u8, String, bool)], depth: u8) -> String {
    let mut out = String::new();
    for word in label.split_whitespace().filter_map(|word| numeric_fragment(word, levels)) {
        if !out.is_empty() {
            out.push(' ');
        }
        out.push_str(word);
    }
    if out.is_empty() && levels.iter().any(|&(level, _, _)| level == depth) {
        out.push_str(label.trim());
    }
    out.truncate(out.trim_end_matches('.').len());
    out
}

fn numeric_fragment<'a>(word: &'a str, levels: &[(u8, String, bool)]) -> Option<&'a str> {
    let (mut first, mut last) = (word.len(), 0);
    for (_, value, shown) in levels {
        if !shown || value.is_empty() {
            continue;
        }
        let letters = value.contains(char::is_alphabetic);
        for (start, part) in word.match_indices(value) {
            let stop = start + part.len();
            if letters && (word[..start].ends_with(char::is_alphabetic) || word[stop..].starts_with(char::is_alphabetic)) {
                continue;
            }
            first = first.min(start);
            last = last.max(stop);
        }
    }
    if first >= last {
        return None;
    }
    let start = word[..first].trim_end_matches(|ch: char| !ch.is_alphanumeric()).len();
    let end = word.len() - word[last..].trim_start_matches(|ch: char| !ch.is_alphanumeric()).len();
    Some(&word[start..end])
}

pub fn has_styleref(p: &Paragraph) -> bool {
    p.objects.iter().any(|item| matches!(item, InlineObject::Field { instr, .. } if crate::fields::keyword(instr).eq_ignore_ascii_case("STYLEREF")))
}

pub fn headers_use_styleref(doc: &Document) -> bool {
    doc.parts.keys().any(|&id| {
        let story = StoryRef::part(id);
        doc.para_paths(story).into_iter().any(|path| doc.para(story, &path).is_some_and(has_styleref))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ordinary_style_lookup_borrows_the_name() {
        assert!(matches!(read_code(r#"STYLEREF "Heading 1" \n"#).style, Cow::Borrowed("Heading 1")));
        assert!(matches!(read_code(r"STYLEREF 2 \s").style, Cow::Borrowed("2")));
        assert!(matches!(read_code(r"STYLEREF Two Words").style,Cow::Owned(s) if s=="Two Words"));
    }

    #[test]
    fn parses_names_levels_and_switches() {
        for (input, name, number, last, suppress, position) in [
            (r#"STYLEREF "Heading 1" \l \n \t \* MERGEFORMAT"#, "Heading 1", Number::Plain, true, true, false),
            (r"STYLEREF 1 \s", "1", Number::Chapter, false, false, false),
            (r"STYLEREF Heading 2 \p", "Heading 2", Number::Text, false, false, true),
            (r#"STYLEREF "Quote \"heading\"" \r"#, "Quote \"heading\"", Number::Full, false, false, false),
            ("STYLEREF", "", Number::Text, false, false, false),
        ] {
            let expected = StyleRefCode { style: name.to_owned(), number, last, suppress, position };
            assert_eq!(parse(input), expected, "{input}");
        }
    }

    fn walking(hits: &[usize], count: usize, at: At, reverse: bool) -> Option<(usize, bool)> {
        let below = |r| (r, true);
        let above = |r| (r, false);
        let (first, after, page) = match at {
            At::Through(row) => {
                let after = row.saturating_add(1).min(count);
                (after, after, None)
            }
            At::Visible(PageSpan { first, last }) => (first, last.map_or(first, |n| n.saturating_add(1)), last.filter(|n| *n >= first)),
        };
        if let Some(end) = page {
            let visible = first..end.saturating_add(1).min(count);
            let found = if reverse { visible.rev().find(|i| hits.contains(i)) } else { visible.into_iter().find(|i| hits.contains(i)) };
            if let Some(row) = found {
                return Some(below(row));
            }
        }
        (0..first.min(count)).rev().find(|i| hits.contains(i)).map(above).or_else(|| (after..count).find(|i| hits.contains(i)).map(below))
    }

    #[test]
    fn the_index_finds_what_walking_the_body_finds() {
        for count in 0..=7 {
            let edge = count + 1;
            let locations = (0..=edge)
                .map(At::Through)
                .chain((0..=edge).flat_map(|first| (0..=edge).map(Some).chain([None]).map(move |last| At::sheet(first, last))))
                .collect::<Vec<_>>();
            for mask in 0..(1usize << count) {
                let hits = (0..count).filter(|row| mask & (1 << row) != 0).collect::<Vec<_>>();
                for &at in &locations {
                    for reverse in [false, true] {
                        assert_eq!(at.find(&hits, count, reverse), walking(&hits, count, at, reverse), "{hits:?} {at:?} {reverse}");
                    }
                }
            }
        }
    }

    #[test]
    fn suppress_keeps_the_number() {
        for (label, parts, depth, expected) in [
            ("Chapter 2.", vec![(0, "2", true)], 0, "2"),
            ("Chapter", vec![(0, "a", false)], 1, ""),
            ("Section3", vec![(0, "3", true)], 1, "3"),
            ("Chapter a.", vec![(0, "a", true)], 0, "a"),
            ("(iv)", vec![(0, "iv", true)], 0, "(iv)"),
            ("1.2", vec![(0, "1", true), (1, "2", true)], 1, "1.2"),
            ("Note", vec![(0, "3", false)], 1, ""),
            ("Appendix", vec![(0, "3", false)], 0, "Appendix"),
        ] {
            let levels = parts.into_iter().map(|(i, n, shown)| (i, n.to_owned(), shown)).collect::<Vec<_>>();
            assert_eq!(suppress(label, &levels, depth), expected, "{label}");
        }
        assert_eq!(chapter_number("Chapter IV."), "IV");
    }
}
