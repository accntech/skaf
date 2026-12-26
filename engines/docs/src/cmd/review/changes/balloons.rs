//! Inline move sources have their own balloons. Plain deletions coalesce
//! across a paragraph break only when the author and document ranges agree.
use super::{after, position};
use crate::Session;
use skaf_docs_model::{
    Document, Pos, StoryRef,
    para::{COLUMN_BREAK, LINE_BREAK, OBJ, PAGE_BREAK},
};

#[derive(Clone, Debug, PartialEq)]
pub struct DeletionBalloon<Author = String> {
    origin: Pos,
    pub author: Author,
    pub text: String,
}

impl<Author> DeletionBalloon<Author> {
    pub fn position(&self) -> &Pos {
        &self.origin
    }

    pub(crate) fn new(origin: Pos, author: Author, text: String) -> Self {
        Self { origin, author, text }
    }
}

impl DeletionBalloon<&str> {
    fn owned(self) -> DeletionBalloon {
        DeletionBalloon::new(self.origin, self.author.to_owned(), self.text)
    }
}

pub const DELETION_TEXT_CHARS: usize = 200;
const DISPLAY_LIMIT: usize = 500;

fn deleted(doc: &Document, rev: Option<u32>) -> Option<u32> {
    rev.filter(|&id| doc.move_name(Some(id)).is_none())
}

pub fn has_deletions(doc: &Document) -> bool {
    doc.any_paragraph(StoryRef::Body, |para| {
        deleted(doc, para.mark.del).is_some() || para.runs.iter().any(|run| deleted(doc, run.props.del).is_some())
    })
}

struct Balloons<'a> {
    results: Vec<DeletionBalloon>,
    last_end: Option<Pos>,
    visible: usize,
    last_author: &'a str,
    full: bool,
}

impl<'a> Balloons<'a> {
    fn append(&mut self, start: Pos, end: Pos, author: &'a str, text: &str) {
        if self.full {
            return;
        }
        let contiguous = self.last_author == author && self.last_end.as_ref() == Some(&start);
        if !contiguous {
            if self.results.len() == DISPLAY_LIMIT {
                self.full = true;
                return;
            }
            self.results.push(DeletionBalloon::new(start, author, String::new()).owned());
            self.last_author = author;
            self.visible = 0;
        }
        self.last_end = Some(end);
        if let Some(entry) = self.results.last_mut() {
            for character in text.chars() {
                if self.visible > DELETION_TEXT_CHARS {
                    break;
                }
                let visible = match character {
                    OBJ => continue,
                    '\t' | LINE_BREAK | PAGE_BREAK | COLUMN_BREAK => ' ',
                    c if c.is_control() => continue,
                    c => c,
                };
                self.visible += 1;
                entry.text.push(if self.visible <= DELETION_TEXT_CHARS { visible } else { '…' });
            }
        }
    }
}

pub fn deletion_balloons(editor: &Session) -> Vec<DeletionBalloon> {
    let doc = &editor.doc;
    let mut balloons = Balloons { results: Vec::new(), last_end: None, last_author: "", visible: 0, full: false };
    let author = |id: u32| doc.revisions.get(id as usize).map_or("", |rev| rev.author.as_str());
    let story = StoryRef::Body;
    doc.visit_paragraphs(story, |path, paragraph| {
        if balloons.full {
            return;
        }
        let point = |off| position(story, path, off);
        for (bytes, props) in paragraph.run_ranges() {
            if balloons.full {
                return;
            }
            if let Some(id) = deleted(doc, props.del) {
                balloons.append(point(bytes.start), point(bytes.end), author(id), paragraph.text.get(bytes).unwrap_or_default());
            }
        }
        if !balloons.full
            && let Some(id) = deleted(doc, paragraph.mark.del)
        {
            let mark = point(paragraph.len());
            let end = after(doc, &mark);
            balloons.append(mark, end, author(id), "¶");
        }
    });
    balloons.results
}
