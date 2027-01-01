//! Borrow slices directly from the input. Each operation consumes a prefix,
//! including when a closing delimiter is missing.
#[derive(Clone, Copy)]
pub(super) struct Source<'a>(pub &'a str);
impl<'a> Source<'a> {
    pub fn take(&mut self, n: usize) -> &'a str {
        let (first, tail) = self.0.split_at(n);
        self.0 = tail;
        first
    }
    pub fn next(&mut self) -> Option<char> {
        let ch = self.0.chars().next()?;
        self.take(ch.len_utf8());
        Some(ch)
    }
    pub fn eat(&mut self, s: &str) -> bool {
        if let Some(rest) = self.0.strip_prefix(s) {
            self.0 = rest;
            true
        } else {
            false
        }
    }
    /// A single space between words stays in the same borrowed slice. Only
    /// whitespace near a token boundary needs delayed formatting.
    pub fn text_tail(&self) -> usize {
        const STOP: [bool; 256] = {
            let mut map = [false; 256];
            let bytes = b"\\{}&%$~-`' \t\n";
            let mut i = 0;
            while i < bytes.len() {
                map[bytes[i] as usize] = true;
                i += 1;
            }
            map
        };
        let bytes = self.0.as_bytes();
        for (i, &byte) in bytes.iter().enumerate() {
            if STOP[byte as usize] && !(byte == b' ' && bytes.get(i + 1).is_some_and(|&next| !STOP[next as usize])) {
                return i;
            }
        }
        bytes.len()
    }
    pub fn horizontal(&mut self) {
        self.0 = self.0.trim_start_matches([' ', '\t']);
    }
    pub fn command(&mut self) -> &'a str {
        let n = self.0.bytes().take_while(u8::is_ascii_alphabetic).count();
        if n > 0 {
            return self.take(n);
        }
        let Some(ch) = self.0.chars().next() else { return "" };
        self.take(ch.len_utf8())
    }
    pub fn until(&mut self, end: &str) -> &'a str {
        if let Some((a, b)) = self.0.split_once(end) {
            self.0 = b;
            a
        } else {
            self.take(self.0.len())
        }
    }
    pub fn group(&mut self) -> Option<&'a str> {
        self.delimited('{', '}')
    }
    pub fn optional(&mut self) -> Option<&'a str> {
        self.delimited('[', ']')
    }
    pub fn options(&mut self, count: usize) {
        for _ in 0..count {
            if self.optional().is_none() {
                break;
            }
        }
    }
    fn delimited(&mut self, left: char, right: char) -> Option<&'a str> {
        let start = self.0.trim_start_matches([' ', '\t', '\n']);
        let inner = start.strip_prefix(left)?;
        let mut braces = 0usize;
        enum Scan {
            Text,
            Escaped,
            Comment,
        }

        let mut state = Scan::Text;
        for (i, ch) in inner.char_indices() {
            match state {
                Scan::Escaped => {
                    state = Scan::Text;
                    continue;
                }
                Scan::Comment => {
                    if ch == '\n' {
                        state = Scan::Text;
                    }
                    continue;
                }
                Scan::Text => {}
            }
            match ch {
                '\\' => state = Scan::Escaped,
                '%' if left == '{' => state = Scan::Comment,
                '{' => braces += 1,
                '}' if braces != 0 => braces -= 1,
                _ if ch == right && braces == 0 => {
                    self.0 = &inner[i + 1..];
                    return Some(&inner[..i]);
                }
                _ => {}
            }
        }
        self.0 = "";
        Some(inner)
    }
    pub fn argument(&mut self) -> &'a str {
        self.horizontal();
        if let Some(body) = self.group() {
            return body;
        }
        let original = self.0;
        if self.eat("\\") {
            self.command();
        } else {
            self.next();
        }
        &original[..original.len() - self.0.len()]
    }
    pub fn math(&mut self, fence: &str) -> &'a str {
        let start = self.0;
        while !self.0.is_empty() {
            let length = start.len() - self.0.len();
            if self.eat(fence) {
                return &start[..length];
            }
            if self.eat("\\") {
                self.next();
            } else if self.eat("%") {
                self.until("\n");
            } else {
                self.next();
            }
        }
        start
    }
}
