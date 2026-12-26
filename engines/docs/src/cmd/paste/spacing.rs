//! Smart paste treats a deleted paragraph break as a join. Limit the search
//! to the adjacent paragraphs in the same container and the requested span.
use super::{Document, Fragment, Paragraph, Pos, Session};
use skaf_docs_model::para::OBJ;

struct Visible<'a> {
    paragraph: &'a Paragraph,
    deleted: Vec<std::ops::Range<usize>>,
    object: Option<usize>,
}
impl<'a> Visible<'a> {
    fn new(paragraph: &'a Paragraph) -> Self {
        Self { paragraph, object: None, deleted: paragraph.deleted_ranges() }
    }
    fn keep(&mut self, offset: usize, ch: char, reverse: bool) -> bool {
        if ch == OBJ {
            // Avoid scanning the paragraph prefix for ordinary text. Starting
            // at the first encountered object, update its ordinal incrementally.
            let i = *self.object.get_or_insert_with(|| self.paragraph.text[..offset].matches(OBJ).count());
            self.object = Some(if reverse { i.saturating_sub(1) } else { i + 1 });
            if self.paragraph.objects.get(i).is_some_and(|o| o.is_marker()) {
                return false;
            }
        }
        let next = self.deleted.partition_point(|r| r.end <= offset);
        self.deleted.get(next).is_none_or(|r| offset < r.start)
    }
    fn first(&mut self, offset: usize, limit: usize) -> Option<char> {
        self.paragraph
            .text
            .get(offset..)?
            .char_indices()
            .take_while(|(k, _)| offset + k < limit)
            .find_map(|(k, ch)| self.keep(offset + k, ch, false).then_some(ch))
    }
}

pub(in crate::cmd) fn first_char(f: &Fragment) -> Option<char> {
    Visible::new(f.blocks.first()?.as_para()?).first(0, usize::MAX)
}
fn following(doc: &Document, at: &Pos, stop: Option<&Pos>) -> Option<char> {
    let mut cursor = at.clone();
    loop {
        let p = doc.para_at(&cursor)?;
        let limit = stop.filter(|p| p.story == cursor.story && p.path == cursor.path).map(|end| end.off);
        let found = Visible::new(p).first(cursor.off, limit.unwrap_or(usize::MAX));
        if found.is_some() || limit.is_some() || p.mark.del.is_none() {
            return found;
        }
        cursor.path = cursor.path.with_last(cursor.path.last().checked_add(1)?);
        cursor.off = 0;
    }
}

fn sentence_end(doc: &Document, at: &Pos) -> bool {
    let mut pending = false;
    let mut cursor = at.clone();
    while let Some(p) = doc.para_at(&cursor) {
        let Some(prefix) = p.text.get(..cursor.off) else { break };
        let mut map = Visible::new(p);
        for (index, c) in prefix.char_indices().rev() {
            if !map.keep(index, c, true) {
                continue;
            }
            if pending {
                return c.is_alphanumeric() || matches!(c, ')' | ']' | '}' | '"' | '”' | '’');
            }
            if !matches!(c, '!' | '?' | '.') {
                return false;
            }
            pending = true;
        }
        let Some(previous) = cursor.path.last().checked_sub(1) else { break };
        cursor.path = cursor.path.with_last(previous);
        let Some(above) = doc.para_at(&cursor).filter(|p| p.mark.del.is_some()) else { break };
        cursor.off = above.text.len();
    }
    false
}

fn separated(c: char) -> bool {
    c.is_alphabetic()
        && !matches!(c,
        '\u{e00}'..='\u{e7f}' | '\u{3040}'..='\u{30ff}' | '\u{31f0}'..='\u{31ff}'
        | '\u{3400}'..='\u{4dbf}' | '\u{4e00}'..='\u{9fff}' | '\u{f900}'..='\u{faff}'
        | '\u{ff66}'..='\u{ff9d}' | '\u{20000}'..='\u{2fa1f}')
}

pub(in crate::cmd) fn wants_space(s: &Session, next: Option<char>) -> bool {
    if !s.prefs.paste_adjusts_spacing || !next.is_some_and(separated) {
        return false;
    }
    let (a, b) = s.sel.ordered();
    if a == b {
        let p = s.doc.past_field_ends(&a);
        return sentence_end(&s.doc, &p) && !following(&s.doc, &p, None).is_some_and(char::is_alphanumeric);
    }
    sentence_end(&s.doc, &a)
        && !following(&s.doc, &a, Some(&b)).is_some_and(char::is_alphanumeric)
        && !following(&s.doc, &b, None).is_some_and(char::is_alphanumeric)
}
pub(in crate::cmd) fn block_starts_with_word(s: &Session, spans: &[(Pos, Pos)]) -> bool {
    for (start, end) in spans {
        let left = s.doc.clamp(start);
        let right = s.doc.clamp(end);
        if left.story == right.story && left.path == right.path && left.off != right.off {
            return following(&s.doc, &left, Some(&right)).is_some_and(char::is_alphanumeric);
        }
    }
    false
}
