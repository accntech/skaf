//! Numbered review notes for HTML, Markdown, and plain text copies.

use std::collections::{HashMap, HashSet, VecDeque};
use std::fmt::Write;

use skaf_docs_model::para::{InlineObject, OBJ};
use skaf_docs_model::{Document, StoryRef};

const MAX_QUOTE: usize = 200;
const MAX_COMMENTS: usize = 5_000;
const MAX_REPLIES: usize = 200;
const MAX_PARENT_CHAIN: usize = 64;
const QUOTE_WINDOW: usize = MAX_QUOTE + 2;

/// The author, selected text, and content of a comment thread.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Note<Author = String> {
    /// Stable root identity for navigation to the original comment thread.
    pub root_id: u32,
    pub author: Author,
    pub quote: String,
    pub text: String,
    pub replies: Vec<(Author, String)>,
}

fn thread_root(doc: &Document, id: u32) -> u32 {
    let mut node = id;
    for _ in 0..MAX_PARENT_CHAIN {
        match doc.comments.get(&node).and_then(|comment| comment.parent) {
            Some(parent) if doc.comments.contains_key(&parent) => node = parent,
            _ => return node,
        }
    }
    node
}

fn writer(name: &str) -> &str {
    match name.trim() {
        "" => "Author",
        name => name,
    }
}

fn comment_text(doc: &Document, part: u32) -> String {
    doc.plain_text(StoryRef::part(part)).trim().to_owned()
}

/// A bounded window of the latest visible characters. Every open anchor needs only its first
/// quoted characters, and overlapping anchors can read from the same window.
#[derive(Default)]
struct Quotes {
    chars: VecDeque<char>,
    offset: usize,
    whitespace: bool,
    latest: HashMap<u32, usize>,
    finish_at: VecDeque<(u32, usize)>,
    completed: HashMap<u32, String>,
}

impl Quotes {
    fn start(&mut self, id: u32) {
        if !self.latest.contains_key(&id) && !self.completed.contains_key(&id) {
            self.latest.insert(id, self.offset);
            self.finish_at.push_back((id, self.offset + QUOTE_WINDOW));
        }
    }

    fn finish(&mut self, id: u32) {
        let Some(start) = self.latest.remove(&id) else { return };
        let first = self.offset.saturating_sub(self.chars.len());
        let text = self.chars.iter().skip(start.saturating_sub(first)).collect::<String>();
        let trimmed = text.trim();
        let quote = match trimmed.char_indices().nth(MAX_QUOTE) {
            Some((end, _)) => format!("{}…", &trimmed[..end]),
            None => trimmed.to_owned(),
        };
        self.completed.insert(id, quote);
    }

    fn push(&mut self, ch: char) {
        if ch.is_whitespace() {
            self.whitespace = true;
            return;
        }
        if self.whitespace && self.offset > 0 {
            self.emit(' ');
        }
        self.whitespace = false;
        self.emit(ch);
    }

    fn emit(&mut self, ch: char) {
        if self.chars.len() == QUOTE_WINDOW {
            self.chars.pop_front();
        }
        self.chars.push_back(ch);
        self.offset += 1;
        while self.finish_at.front().is_some_and(|&(_, end)| self.offset == end) {
            if let Some((id, _)) = self.finish_at.pop_front() {
                self.finish(id);
            }
        }
    }

    fn close(self) -> HashMap<u32, String> {
        let mut quotes = self;
        while let Some((id, _)) = quotes.finish_at.pop_front() {
            quotes.finish(id);
        }
        quotes.completed
    }
}

/// Top-level comments appear in document order, then unanchored threads in comment order.
pub fn notes(doc: &Document) -> Vec<Note> {
    collect_notes(doc, str::to_owned)
}

fn collect_notes<'a, A>(doc: &'a Document, author: impl Fn(&'a str) -> A) -> Vec<Note<A>> {
    if doc.comments.is_empty() {
        return Vec::new();
    }
    let mut order = Vec::new();
    let mut seen = HashSet::new();
    let mut quotes = Quotes::default();
    let mut roots = HashMap::new();
    for path in doc.para_paths(StoryRef::Body) {
        let Some(paragraph) = doc.para(StoryRef::Body, &path) else { continue };
        let mut objects = paragraph.objects.iter();
        skaf_docs_model::work::steps(paragraph.text.len());
        for ch in paragraph.text.chars() {
            if ch != OBJ {
                quotes.push(ch);
                continue;
            }
            match objects.next() {
                Some(InlineObject::CommentStart { id }) if doc.comments.contains_key(id) => {
                    let root = *roots.entry(*id).or_insert_with(|| thread_root(doc, *id));
                    if order.len() < MAX_COMMENTS && seen.insert(root) {
                        order.push(root);
                    }
                    if *id == root && seen.contains(&root) {
                        quotes.start(root);
                    }
                }
                Some(InlineObject::CommentEnd { id }) => quotes.finish(*id),
                _ => {}
            }
        }
        quotes.push(' ');
    }
    for &id in doc.comments.keys() {
        if order.len() == MAX_COMMENTS {
            break;
        }
        let root = *roots.entry(id).or_insert_with(|| thread_root(doc, id));
        if seen.insert(root) {
            order.push(root);
        }
    }
    let mut replies: HashMap<u32, Vec<(A, String)>> = HashMap::new();
    for (&id, comment) in &doc.comments {
        let root = *roots.entry(id).or_insert_with(|| thread_root(doc, id));
        if root != id && seen.contains(&root) {
            let list = replies.entry(root).or_default();
            if list.len() < MAX_REPLIES {
                list.push((author(writer(&comment.author)), comment_text(doc, comment.part)));
            }
        }
    }
    let mut quotes = quotes.close();
    order
        .into_iter()
        .filter_map(|id| {
            let comment = doc.comments.get(&id)?;
            Some(Note {
                root_id: id,
                author: author(writer(&comment.author)),
                quote: quotes.remove(&id).unwrap_or_default(),
                text: comment_text(doc, comment.part),
                replies: replies.remove(&id).unwrap_or_default(),
            })
        })
        .collect()
}

/// Append the review notes in the selected format.
pub fn append(ext: &str, doc: &Document, mut bytes: Vec<u8>) -> Vec<u8> {
    if !matches!(ext, "html" | "htm" | "xhtml" | "md" | "markdown" | "txt" | "text") {
        return bytes;
    }
    let notes = collect_notes(doc, |name| name);
    if notes.is_empty() {
        return bytes;
    }
    match ext {
        "html" | "htm" | "xhtml" => match String::from_utf8(bytes) {
            Ok(mut page) => {
                let footer = write_html(&notes);
                let offset = page.rfind("</body>").unwrap_or(page.len());
                page.insert_str(offset, &footer);
                page.into_bytes()
            }
            Err(error) => error.into_bytes(),
        },
        "md" | "markdown" => {
            bytes.extend_from_slice(write_markdown(&notes).as_bytes());
            bytes
        }
        "txt" | "text" => {
            bytes.extend_from_slice(write_text(&notes).as_bytes());
            bytes
        }
        _ => bytes,
    }
}

fn write_html(notes: &[Note<&str>]) -> String {
    use crate::html::esc;
    let mut html = String::from("<section class=\"comments\">\n<h2>Comments</h2>\n<ol>\n");
    for (index, note) in notes.iter().enumerate() {
        let _ = write!(html, "<li id=\"comment-{}\"><p><strong>{}</strong>", index + 1, esc(note.author));
        if !note.quote.is_empty() {
            let _ = write!(html, " on <q>{}</q>", esc(&note.quote));
        }
        let _ = write!(html, ": {}</p>", esc(&note.text));
        if !note.replies.is_empty() {
            html.push_str("<ul>");
            for (author, reply) in &note.replies {
                let _ = write!(html, "<li><strong>{}</strong>: {}</li>", esc(author), esc(reply));
            }
            html.push_str("</ul>");
        }
        html.push_str("</li>\n");
    }
    html.push_str("</ol>\n</section>\n");
    html
}

fn write_markdown(notes: &[Note<&str>]) -> String {
    use crate::markdown::escape;
    let mut text = String::from("\n\n## Comments\n\n");
    for (index, note) in notes.iter().enumerate() {
        let _ = write!(text, "{}. **{}**", index + 1, escape(note.author));
        if !note.quote.is_empty() {
            let _ = write!(text, " on “{}”", escape(&note.quote));
        }
        let _ = writeln!(text, ": {}", escape(&note.text));
        for (author, reply) in &note.replies {
            let _ = writeln!(text, "    - **{}**: {}", escape(author), escape(reply));
        }
    }
    text
}

fn write_text(notes: &[Note<&str>]) -> String {
    let mut text = String::from("\r\n\r\nComments\r\n");
    for (index, note) in notes.iter().enumerate() {
        let _ = write!(text, "\r\n[{}] {}", index + 1, note.author);
        if !note.quote.is_empty() {
            let _ = write!(text, " on “{}”", note.quote);
        }
        let _ = write!(text, ": {}\r\n", note.text);
        for (author, reply) in &note.replies {
            let _ = write!(text, "    {author}: {reply}\r\n");
        }
    }
    text
}

#[cfg(test)]
mod tests;
