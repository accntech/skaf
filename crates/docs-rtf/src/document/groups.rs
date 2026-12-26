//! Index brace pairs once. The reader can skip destinations in constant time.

use crate::{MAX_GROUPS, TextDecoder, Token, Tokens, encoding};

#[derive(Clone, Copy)]
pub(crate) enum Item<'a> {
    Group(Group<'a>),
    Token(Token<'a>),
}

/// Only an opening delimiter needs a skip distance. Close delimiters
/// never need storage. Keep the original token budget separately.
#[derive(Clone, Copy)]
enum Record<'a> {
    Children(u32),
    Leaf(Token<'a>),
}

#[derive(Clone, Copy)]
pub(crate) struct Group<'a> {
    records: &'a [Record<'a>],
}

pub(crate) struct Items<'a> {
    group: Group<'a>,
    offset: usize,
}

impl<'a> Iterator for Items<'a> {
    type Item = Item<'a>;

    fn next(&mut self) -> Option<Self::Item> {
        let record = *self.group.records.get(self.offset)?;
        self.offset += 1;
        match record {
            Record::Leaf(token) => Some(Item::Token(token)),
            Record::Children(count) => {
                let end = self.offset.checked_add(count as usize)?;
                let children = self.group.records.get(self.offset..end)?;
                self.offset = end;
                Some(Item::Group(Group { records: children }))
            }
        }
    }
}

pub(crate) struct File<'a> {
    records: Vec<Record<'a>>,
}

impl<'a> File<'a> {
    pub fn new(input: &'a [u8]) -> Result<Self, String> {
        if !crate::is_rtf(input) {
            return Err(String::from(r"Expected an RTF document beginning with {\rtf"));
        }
        if input.len() > 256 * 1024 * 1024 {
            return Err(String::from("RTF exceeds the input size limit"));
        }
        let mut records = Vec::new();
        let mut consumed = 0usize;
        let mut levels = Vec::new();
        let mut excess = 0_usize;
        for token in Tokens::new(input.trim_ascii_start()) {
            if excess > 0 {
                match token {
                    Token::Open => {
                        excess += 1;
                        continue;
                    }
                    Token::Close => {
                        excess -= 1;
                        continue;
                    }
                    Token::Text(_)
                    | Token::Escape(crate::Escape::CodePage(_) | crate::Escape::Control(_))
                    | Token::Word { name: "u" | "bin", .. } => {}
                    _ => continue,
                }
            }
            if consumed >= 2_000_000 {
                return Err(String::from("RTF exceeds the token limit"));
            }
            match token {
                Token::Open if levels.len() == MAX_GROUPS => {
                    excess = 1;
                    continue;
                }
                Token::Open => {
                    levels.push(records.len());
                    records.push(Record::Children(0));
                }
                Token::Close if levels.is_empty() => continue,
                // A damaged document can continue after the outer brace.
                Token::Close if levels.len() == 1 => records.push(Record::Leaf(Token::Word { name: "", param: None })),
                Token::Close => {
                    if let Some(open) = levels.pop() {
                        records[open] = Record::Children((records.len() - open - 1) as u32);
                    }
                }
                leaf => records.push(Record::Leaf(leaf)),
            }
            consumed += 1;
        }
        // Unclosed destinations span the remaining input. The input cap
        // keeps all skip distances below two million even for malformed files.
        for open in levels {
            records[open] = Record::Children((records.len() - open - 1) as u32);
        }
        Ok(Self { records })
    }

    pub fn root(&self) -> Group<'_> {
        Group { records: self.records.get(1..).unwrap_or_default() }
    }
}

impl<'a> Group<'a> {
    pub fn items(self) -> Items<'a> {
        Items { group: self, offset: 0 }
    }

    pub fn destination(self) -> (&'a str, bool) {
        let mut parts = self.items().filter(|item| !matches!(item, Item::Token(Token::Text(s)) if s.trim_ascii().is_empty()));
        let next = parts.next();
        let starred = matches!(next, Some(Item::Token(Token::Escape(crate::Escape::OptionalDestination))));
        let command = if starred { parts.next() } else { next };
        let name = match command {
            Some(Item::Token(Token::Word { name, .. })) => name,
            _ => "",
        };
        (name, starred)
    }

    pub fn words(self) -> impl Iterator<Item = (&'a str, Option<i32>)> {
        self.items().filter_map(|item| match item {
            Item::Token(Token::Word { name, param }) => Some((name, param)),
            _ => None,
        })
    }

    pub fn param(self, word: &str) -> Option<i32> {
        self.words().find_map(|(name, arg)| if name == word { arg } else { None })
    }

    pub fn has(self, word: &str) -> bool {
        self.words().any(|(name, _)| name == word)
    }

    pub fn groups(self) -> impl Iterator<Item = Group<'a>> {
        self.items().filter_map(|item| match item {
            Item::Group(group) => Some(group),
            _ => None,
        })
    }

    pub fn flat_entries(self, name: &str) -> impl Iterator<Item = Group<'a>> {
        let mut items = self.items();
        let mut start = None;
        std::iter::from_fn(move || {
            loop {
                let offset = items.offset;
                match items.next() {
                    Some(Item::Token(Token::Word { name: word, .. })) if word == name => {
                        if let Some(begin) = start.replace(offset) {
                            return Some(Group { records: &self.records[begin..offset] });
                        }
                    }
                    Some(Item::Group(_)) => {
                        if let Some(begin) = start.take() {
                            return Some(Group { records: &self.records[begin..offset] });
                        }
                    }
                    None => {
                        return start.take().map(|begin| Group { records: &self.records[begin..offset] });
                    }
                    _ => {}
                }
            }
        })
    }

    pub fn get(self, name: &str) -> Option<Group<'a>> {
        self.groups().find(|group| group.destination().0 == name)
    }

    pub fn is_single_text_run(self) -> bool {
        let mut frames = vec![self.items()];
        while let Some(items) = frames.last_mut() {
            match items.next() {
                None => {
                    frames.pop();
                }
                Some(Item::Group(child)) if !child.destination().1 => {
                    if child.words().any(|(word, _)| !matches!(word, "fldrslt" | "u" | "uc" | "emdash" | "endash" | "tab")) {
                        return false;
                    }
                    frames.push(child.items());
                }
                Some(Item::Token(Token::Word { name: "par" | "line" | "sect" | "cell" | "row" | "v" | "pict" | "field", .. })) => return false,
                _ => {}
            }
        }
        true
    }

    pub fn string(self, page: u16, limit: usize) -> Option<String> {
        let mut decoder = TextDecoder::new();
        let mut text = String::new();
        let mut frames = vec![(self.items(), 1)];
        while let Some((items, uc)) = frames.last_mut() {
            match items.next() {
                None => {
                    frames.pop();
                }
                Some(Item::Group(child)) if !child.destination().1 => {
                    let inherited = *uc;
                    frames.push((child.items(), inherited));
                }
                Some(Item::Token(Token::Word { name: "uc", param: Some(n) })) => *uc = n.clamp(0, 32) as usize,
                Some(Item::Token(Token::Word { name: "u", param: Some(n) })) => decoder.unicode(n, *uc, &mut text),
                Some(Item::Token(Token::Word { name, .. })) => {
                    if !decoder.skip()
                        && let Some(ch) = encoding::special(name)
                    {
                        decoder.char(ch, &mut text);
                    }
                }
                Some(Item::Token(Token::Escape(crate::Escape::Control(b)))) => {
                    if !decoder.skip()
                        && let Some(ch) = encoding::symbol(b)
                    {
                        decoder.char(ch, &mut text);
                    }
                }
                Some(Item::Token(Token::Escape(crate::Escape::CodePage(b)))) => decoder.byte(b, page, &mut text),
                Some(Item::Token(Token::Text(bytes))) => {
                    if bytes.len() > limit.saturating_sub(text.len()).saturating_add(32) {
                        return None;
                    }
                    decoder.bytes(bytes, page, &mut text);
                }
                _ => {}
            }
            if text.len() > limit {
                return None;
            }
        }
        decoder.finish(&mut text);
        (text.len() <= limit).then_some(text)
    }
}

#[cfg(test)]
mod tape_tests {
    use super::*;

    #[test]
    fn skip_lengths_include_nested_and_unterminated_groups() {
        let doc = File::new(br"{\rtf1{\a{\b}}{}{\c{\d").unwrap();
        let mut top = doc.root().groups();
        let first = top.next().unwrap();
        assert!(first.has("a"));
        assert!(first.groups().next().unwrap().has("b"));
        assert!(top.next().unwrap().items().next().is_none());
        let final_group = top.next().unwrap();
        assert!(final_group.has("c"));
        assert!(final_group.groups().next().unwrap().has("d"));
        assert!(top.next().is_none());
        assert!(size_of::<Record<'_>>() <= size_of::<Token<'_>>() + size_of::<usize>());
    }

    #[test]
    fn closed_siblings_do_not_need_a_record_for_each_closing_brace() {
        let input = format!("{{\\rtf1{}}}", "{}".repeat(8192));
        let doc = File::new(input.as_bytes()).unwrap();
        assert_eq!(doc.root().groups().count(), 8192);
        assert_eq!(doc.records.len(), 8195);
    }
}
