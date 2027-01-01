//! A forward-only scanner. Text tokens borrow the original bytes so clipboard
//! recovery can splice at the exact source offsets, including around entities.
use super::entities::expand;
use std::borrow::Cow;

#[derive(Debug)]
pub(super) struct Tag<'a> {
    pub name: Cow<'a, str>,
    pub self_close: bool,
    attrs: Vec<(&'a str, Cow<'a, str>)>,
}
impl Tag<'_> {
    pub fn get(&self, key: &str) -> Option<&str> {
        self.attrs.iter().find(|(k, _)| k.eq_ignore_ascii_case(key)).map(|(_, value)| value.as_ref())
    }
}

pub(super) enum Token<'a> {
    Text(&'a str),
    Start(Tag<'a>),
    End(Cow<'a, str>),
}

enum Markup {
    Opening,
    Closing,
    Comment,
    Declaration,
}

#[derive(Clone)]
pub(super) struct Lexer<'a> {
    input: &'a str,
    offset: usize,
    drop: &'static [&'static str],
}
impl<'a> Lexer<'a> {
    pub fn new(input: &'a str) -> Self {
        Self { input, offset: 0, drop: &[] }
    }
    pub fn ignoring(mut self, tags: &'static [&'static str]) -> Self {
        self.drop = tags;
        self
    }
    pub fn pos(&self) -> usize {
        self.offset
    }
    fn rest(&self) -> &'a str {
        &self.input[self.offset..]
    }
    fn advance(&mut self, bytes: usize) -> &'a str {
        let slice = &self.rest()[..bytes];
        self.offset += bytes;
        slice
    }
    fn consume(&mut self, marker: &str) -> bool {
        if !self.rest().starts_with(marker) {
            return false;
        }
        self.offset += marker.len();
        true
    }
    fn blanks(&mut self) {
        self.offset += self.rest().bytes().take_while(u8::is_ascii_whitespace).count();
    }
    fn through(&mut self, delimiter: &str) -> &'a str {
        let s = self.rest();
        if let Some(index) = s.find(delimiter) {
            self.offset += index + delimiter.len();
            &s[..index]
        } else {
            self.advance(s.len())
        }
    }
    pub fn raw(&mut self, tag: &str) -> &'a str {
        let start = self.offset;
        while let Some(pos) = self.rest().find("</") {
            self.offset += pos + 2;
            if self.rest().get(..tag.len()).is_some_and(|word| word.eq_ignore_ascii_case(tag))
                && self.rest().as_bytes().get(tag.len()).is_some_and(|b| b.is_ascii_whitespace() || matches!(b, b'>' | b'/'))
            {
                let end = self.offset - 2;
                self.through(">");
                return &self.input[start..end];
            }
        }
        self.offset = self.input.len();
        &self.input[start..]
    }
    fn comment(&mut self) {
        if self.consume(">") || self.consume("->") {
            return;
        }
        while let Some(k) = self.rest().find("--") {
            self.offset += k + 1;
            if self.consume("->") || self.consume("-!>") {
                return;
            }
        }
        self.offset = self.input.len();
    }
    fn value(&mut self) -> &'a str {
        self.blanks();
        match self.rest().as_bytes().first() {
            Some(b'\"' | b'\'') => {
                let quote = self.advance(1);
                self.through(quote)
            }
            _ => {
                let n = self.rest().bytes().take_while(|b| !b.is_ascii_whitespace() && !matches!(b, b'>' | b'<')).count();
                self.advance(n)
            }
        }
    }
    fn markup(&mut self) -> Markup {
        if self.consume("!--") {
            Markup::Comment
        } else if self.consume("!") || self.consume("?") {
            Markup::Declaration
        } else if self.consume("/") {
            Markup::Closing
        } else {
            Markup::Opening
        }
    }
    fn start_tag(&mut self, name: Cow<'a, str>) -> Tag<'a> {
        let mut tag = Tag { name, attrs: Vec::new(), self_close: false };
        loop {
            self.blanks();
            if self.consume(">") || self.rest().is_empty() || self.rest().starts_with('<') {
                return tag;
            }
            if self.consume("/>") {
                tag.self_close = true;
                return tag;
            }
            let n = self.rest().bytes().take_while(|b| !b.is_ascii_whitespace() && !matches!(b, b'=' | b'>' | b'<' | b'/')).count();
            if n == 0 {
                self.offset += 1;
                continue;
            }
            let key = self.advance(n);
            self.blanks();
            let val = if self.consume("=") { self.value() } else { "" };
            if tag.attrs.len() < 128 && key.len() <= 128 {
                tag.attrs.push((key, expand(val, true)));
            }
        }
    }
}
impl<'a> Iterator for Lexer<'a> {
    type Item = Token<'a>;
    fn next(&mut self) -> Option<Self::Item> {
        loop {
            let tail = self.rest();
            if tail.is_empty() {
                return None;
            }
            if !self.consume("<") {
                return Some(Token::Text(self.advance(tail.find('<').unwrap_or(tail.len()))));
            }
            let markup = self.markup();
            let prefix = match markup {
                Markup::Comment => {
                    self.comment();
                    continue;
                }
                Markup::Declaration => {
                    self.through(">");
                    continue;
                }
                Markup::Opening => 1,
                Markup::Closing => 2,
            };
            if !self.rest().as_bytes().first().is_some_and(u8::is_ascii_alphabetic) {
                return Some(Token::Text(&tail[..prefix]));
            }
            let len = self.rest().bytes().take_while(|b| b.is_ascii_alphanumeric() || matches!(b, b':' | b'-' | b'_')).count();
            let raw = self.advance(len);
            let name = if raw.len() > 128 {
                Cow::Borrowed("unknown")
            } else if raw.bytes().any(|byte| byte.is_ascii_uppercase()) {
                Cow::Owned(raw.to_ascii_lowercase())
            } else {
                Cow::Borrowed(raw)
            };
            if matches!(markup, Markup::Closing) {
                self.through(">");
                return Some(Token::End(name));
            }
            let tag = self.start_tag(name);
            if self.drop.contains(&tag.name.as_ref()) {
                if !tag.self_close {
                    self.raw(&tag.name);
                }
                continue;
            }
            return Some(Token::Start(tag));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lowercase_tags_borrow_names_and_long_names_are_bounded() {
        let source = format!("<span></span><DIV></DIV><{}>", "x".repeat(129));
        let mut input = Lexer::new(&source);
        assert!(matches!(input.next(), Some(Token::Start(Tag { name: Cow::Borrowed("span"), .. }))));
        assert!(matches!(input.next(), Some(Token::End(Cow::Borrowed("span")))));
        assert!(matches!(input.next(), Some(Token::Start(tag)) if tag.name == "div"));
        assert!(matches!(input.next(), Some(Token::End(name)) if name == "div"));
        assert!(matches!(input.next(), Some(Token::Start(Tag { name: Cow::Borrowed("unknown"), .. }))));
    }
}
