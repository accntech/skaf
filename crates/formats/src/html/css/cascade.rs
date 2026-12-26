//! Simple selectors in tag/class matching order. Comma-separated selectors
//! reference one declaration block, even when a sheet has a long selector list.
use super::Style;
use std::{
    cell::{Cell, RefCell},
    collections::{BTreeMap, HashMap, HashSet, VecDeque},
    sync::Arc,
};

type Text = Arc<str>;
pub(super) type Properties = BTreeMap<Text, Winner>;
#[derive(Clone)]
pub(super) struct Winner {
    pub value: Text,
    pub paint: Option<super::paint::Paint>,
    pub rank: (bool, u16, usize, usize),
}

struct Declaration {
    name: Text,
    value: Text,
    important: bool,
    paint: Option<super::paint::Paint>,
}
struct Rule {
    tag: String,
    classes: Vec<String>,
    block: usize,
    rank: u16,
}
struct CachedMatch {
    tag: String,
    class: String,
    properties: Properties,
}
#[derive(Default)]
pub(in crate::html) struct Sheet {
    blocks: Vec<Vec<Declaration>>,
    by_tag: HashMap<String, Vec<Rule>>,
    by_class: HashMap<String, Vec<Rule>>,
    rules: usize,
    parsed_bytes: usize,
    work: Cell<usize>,
    recent: RefCell<VecDeque<CachedMatch>>,
}

// A small stylesheet can still cause quadratic work on repeated cache
// misses. Count candidates and their declarations across the whole import.
const MATCH_BUDGET: usize = 16 * 1024 * 1024;
const MAX_RULES: usize = 4096;
const MAX_SELECTORS: usize = 16384;
const MAX_DECLS: usize = 512;
const MAX_VALUE: usize = 16384;

fn selector(input: &str, block: usize) -> Option<Rule> {
    if input.is_empty() || input.len() > 512 {
        return None;
    }
    let mut parts = input.split('.');
    let element = parts.next()?;
    let ident = |s: &str| !s.is_empty() && s.chars().all(|c| c.is_alphanumeric() || matches!(c, '-' | '_'));
    if !(element.is_empty() || element == "*" || ident(element)) {
        return None;
    }
    let tag = if element == "*" { String::new() } else { element.to_ascii_lowercase() };
    let mut classes = Vec::new();
    for item in parts {
        if !ident(item) || classes.len() >= 16 {
            return None;
        }
        classes.push(item.to_owned());
    }
    let rank = (classes.len() * 2 + usize::from(!tag.is_empty())) as u16;
    Some(Rule { tag, classes, rank, block })
}

fn declarations(input: &str) -> Vec<Declaration> {
    let mut out = Vec::new();
    let clean = remove_comments(input);
    let mut rest = clean.as_ref();
    for _ in 0..MAX_DECLS {
        if rest.is_empty() {
            break;
        }
        let (part, tail) = next_delimiter(rest, b";").map_or((rest, ""), |(i, _)| (&rest[..i], &rest[i + 1..]));
        rest = tail;
        let Some((key, raw)) = part.split_once(':') else { continue };
        let name = key.trim();
        if name.is_empty() || name.len() > 100 || !name.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'-') {
            continue;
        }
        let mut value = raw.trim();
        let mut important = false;
        if let Some((prefix, suffix)) = value.rsplit_once('!')
            && suffix.trim().eq_ignore_ascii_case("important")
        {
            value = prefix.trim_end();
            important = true;
        }
        if value.is_empty() || value.len() > MAX_VALUE {
            continue;
        }
        // Only document properties can affect a document's computed style.
        let property = name.to_ascii_lowercase();
        if !matches!(
            property.as_str(),
            "font"
                | "color"
                | "background"
                | "width"
                | "height"
                | "align"
                | "direction"
                | "display"
                | "visibility"
                | "line-height"
                | "white-space"
                | "vertical-align"
                | "float"
                | "clear"
        ) && !["border", "background-", "margin", "padding", "font-", "text-", "page-break-", "break-", "mso-", "list-style"]
            .iter()
            .any(|prefix| property.starts_with(prefix))
        {
            continue;
        }
        let paint = if matches!(property.as_str(), "background" | "background-color") {
            let Some(paint) = super::paint::parse(value, property == "background") else {
                continue;
            };
            Some(paint)
        } else {
            None
        };
        out.push(Declaration { name: Arc::from(property), value: Arc::from(value), important, paint });
    }
    out
}

// Return the first delimiter outside strings, parentheses and comments.
fn next_delimiter(s: &str, delimiters: &[u8]) -> Option<(usize, u8)> {
    let bytes = s.as_bytes();
    let mut index = 0;
    let mut quote = 0;
    let mut parens = 0usize;
    while let Some(&c) = bytes.get(index) {
        if quote != 0 {
            if c == b'\\' {
                index += 1;
            } else if c == quote {
                quote = 0;
            }
        } else {
            match c {
                b'\'' | b'"' => quote = c,
                b'(' => parens = parens.saturating_add(1),
                b')' => parens = parens.saturating_sub(1),
                _ if parens == 0 && delimiters.contains(&c) => return Some((index, c)),
                _ => {}
            }
        }
        index += 1;
    }
    None
}

fn remove_comments(input: &str) -> std::borrow::Cow<'_, str> {
    if !input.contains("/*") {
        return input.into();
    }
    let mut out = String::with_capacity(input.len());
    let bytes = input.as_bytes();
    let mut i = 0;
    let mut start = 0;
    let mut quote = 0;
    while i < bytes.len() {
        let b = bytes[i];
        if b == b'\\' {
            i = i.saturating_add(2);
            continue;
        }
        if quote != 0 {
            if b == quote {
                quote = 0;
            }
        } else if matches!(b, b'\'' | b'"') {
            quote = b;
        } else if bytes[i..].starts_with(b"/*") {
            out.push_str(&input[start..i]);
            let Some(end) = input[i + 2..].find("*/") else {
                return out.into();
            };
            i += end + 4;
            start = i;
            out.push(' ');
            continue;
        }
        i += 1;
    }
    out.push_str(&input[start..]);
    out.into()
}

impl Sheet {
    pub fn add(&mut self, input: &str) {
        self.recent.get_mut().clear();
        // Keep the amount of stylesheet data retained per document bounded.
        if self.blocks.len() >= MAX_RULES || self.rules >= MAX_SELECTORS {
            return;
        }
        let left = (4usize * 1024 * 1024).saturating_sub(self.parsed_bytes);
        let input = &input[..input.floor_char_boundary(input.len().min(left))];
        self.parsed_bytes += input.len();
        let clean = remove_comments(input);
        let mut tail = clean.trim().trim_start_matches("<!--").trim_end_matches("-->");
        while self.blocks.len() < MAX_RULES && self.rules < MAX_SELECTORS {
            let Some((at, token)) = next_delimiter(tail, b";{") else { break };
            let head = tail[..at].trim();
            tail = &tail[at + 1..];
            if token == b';' {
                continue;
            }
            let mut level = 1usize;
            let mut used = 0;
            while level > 0 {
                let Some((offset, delimiter)) = next_delimiter(&tail[used..], b"{}") else {
                    return;
                };
                used += offset + 1;
                if delimiter == b'}' {
                    level -= 1;
                } else {
                    level += 1;
                }
            }
            let body = &tail[..used - 1];
            tail = &tail[used..];
            if head.starts_with('@') {
                continue;
            }
            let mut seen = HashSet::new();
            let block = self.blocks.len();
            let start_count = self.rules;
            for raw in head.split(',').take(MAX_SELECTORS) {
                let raw = raw.trim();
                if raw.len() > 512 || !seen.insert(raw) {
                    continue;
                }
                if let Some(rule) = selector(raw, block) {
                    if let Some(first) = rule.classes.first() {
                        self.by_class.entry(first.clone()).or_default().push(rule);
                    } else {
                        self.by_tag.entry(rule.tag.clone()).or_default().push(rule);
                    }
                    self.rules += 1;
                    if self.rules >= MAX_SELECTORS {
                        break;
                    }
                }
            }
            if self.rules > start_count {
                self.blocks.push(declarations(body));
            }
        }
    }

    pub fn exhausted(&self) -> bool {
        self.work.get() > MATCH_BUDGET
    }
    fn charge(&self, n: usize) -> bool {
        self.work.set(self.work.get().saturating_add(n));
        !self.exhausted()
    }
    fn matched(&self, tag: &str, class: &str) -> Properties {
        if self.rules == 0 {
            return Properties::new();
        }
        let cacheable = self.rules > 8 && tag.len() <= 64 && class.len() <= 512;
        if cacheable && let Some(hit) = self.recent.borrow().iter().find(|e| e.tag == tag && e.class == class) {
            self.charge(hit.properties.len());
            return hit.properties.clone();
        }
        let mut own = Properties::new();
        let classes: HashSet<_> = class.split_ascii_whitespace().take(256).collect();
        let mut winners: BTreeMap<usize, u16> = BTreeMap::new();
        let groups = [self.by_tag.get(""), self.by_tag.get(tag)].into_iter().flatten().chain(classes.iter().filter_map(|c| self.by_class.get(*c)));
        for group in groups {
            if !self.charge(group.len()) {
                return own;
            }
            for rule in group {
                if (rule.tag.is_empty() || rule.tag == tag) && rule.classes.iter().all(|c| classes.contains(c.as_str())) {
                    let high = winners.entry(rule.block).or_default();
                    *high = (*high).max(rule.rank);
                }
            }
        }
        for (block, specificity) in winners {
            if !self.charge(self.blocks[block].len()) {
                break;
            }
            apply(&mut own, &self.blocks[block], specificity, block);
        }
        if cacheable && own.len() <= 64 {
            let mut recent = self.recent.borrow_mut();
            if recent.len() == 16 {
                recent.pop_front();
            }
            recent.push_back(CachedMatch { tag: tag.into(), class: class.into(), properties: own.clone() });
        }
        own
    }

    pub fn compute<'a>(&self, parent: &Style, tag: &str, attr: impl Fn(&str) -> Option<&'a str>, page: bool) -> Style {
        let mut own = self.matched(tag, attr("class").unwrap_or_default());
        if let Some(css) = attr("style") {
            apply(&mut own, &declarations(css), u16::MAX, self.blocks.len());
        }
        // Presentation attributes precede all author declarations.
        if let Some(value) = attr("valign").filter(|v| v.len() <= 16) {
            own.entry(Arc::from("vertical-align")).or_insert_with(|| Winner { value: Arc::from(value), rank: Default::default(), paint: None });
        }
        Style::child(parent, tag, attr, page, own)
    }
}

fn apply(target: &mut Properties, block: &[Declaration], specificity: u16, order: usize) {
    for (position, decl) in block.iter().enumerate() {
        let rank = (decl.important, specificity, order, position);
        if target.get(&decl.name).is_none_or(|old| old.rank <= rank) {
            target.insert(decl.name.clone(), Winner { value: decl.value.clone(), rank, paint: decl.paint });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_later_stylesheet_does_not_reset_the_document_work_limit() {
        let mut rules = Sheet::default();
        rules.add("h1 { color: maroon }");
        rules.work.set(MATCH_BUDGET - 1);
        rules.matched("h1", "");
        rules.add("div {text-align: left}");
        assert!(rules.exhausted());
    }
}
