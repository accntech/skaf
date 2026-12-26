//! Translate between an input method's visible text and stored paragraph positions.

use crate::{
    Document, InlineObject, Pos,
    para::{OBJ, Paragraph},
};
use std::{borrow::Cow, ops::Range};

pub const MAX_IME_TEXT_BYTES: usize = 4000;
const SCAN_CHUNK: usize = 4096;

pub type ImeWindow = SurroundingText<String>;

/// Directional UTF-8 offsets. Keep the two endpoints together when
/// projecting them from a paragraph to an input method's view.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Endpoints {
    pub focus: usize,
    pub anchor: usize,
}

impl Endpoints {
    fn window(self, base: usize, size: usize) -> Option<Self> {
        let focus = self.focus.checked_sub(base)?;
        let anchor = self.anchor.checked_sub(base)?;
        (focus.max(anchor) <= size).then_some(Self { focus, anchor })
    }

    fn interval(self) -> Range<usize> {
        self.focus.min(self.anchor)..self.focus.max(self.anchor)
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SurroundingText<Text> {
    pub text: Text,
    pub selection: Endpoints,
}

impl<Text> SurroundingText<Text> {
    /// Primary byte offset within the returned text.
    pub const fn cursor(&self) -> usize {
        self.selection.focus
    }

    pub const fn anchor(&self) -> usize {
        self.selection.anchor
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DeleteUnit {
    Chars,
    Bytes,
}

pub type ImeDelete = SurroundingDeletion<Range<usize>>;

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SurroundingDeletion<Span> {
    /// Stored ranges outside the selection.
    pub before: Option<Span>,
    pub after: Option<Span>,
    /// Selection positions in the document before either range is erased.
    pub selection: Endpoints,
}

impl<Span> SurroundingDeletion<Span> {
    pub const fn anchor(&self) -> usize {
        self.selection.anchor
    }

    pub const fn focus(&self) -> usize {
        self.selection.focus
    }
}

struct VisibleSpan(Range<usize>);

impl SurroundingDeletion<VisibleSpan> {
    fn stored(self, source: &VisibleParagraph<'_>) -> Option<ImeDelete> {
        let translate = |VisibleSpan(range): VisibleSpan| {
            let start = source.stored_offset_after(range.start)?;
            let end = source.stored_offset_before(range.end)?;
            Some((start < end).then_some(start..end))
        };
        let [before, after] = [self.before, self.after].map(|span| span.map_or(Some(None), translate));
        Some(ImeDelete { before: before?, after: after?, selection: self.selection })
    }
}

impl SurroundingText<Cow<'_, str>> {
    fn into_owned(self) -> ImeWindow {
        let Self { text, selection } = self;
        ImeWindow { text: text.into_owned(), selection }
    }
}

pub struct VisibleParagraph<'a> {
    source: &'a Paragraph,
    hidden: Vec<Range<usize>>,
}

#[derive(Clone, Copy, Eq, PartialEq)]
enum Kind {
    Text,
    Object,
    Hidden,
}

struct Segment<'a> {
    source: Range<usize>,
    text: &'a str,
    kind: Kind,
}

struct Scan<'a, 'b> {
    at: usize,
    object: usize,
    hidden: std::iter::Peekable<std::slice::Iter<'b, Range<usize>>>,
    stored: &'a str,
    objects: &'a [InlineObject],
}

impl<'a> Iterator for Scan<'a, '_> {
    type Item = Segment<'a>;

    fn next(&mut self) -> Option<Self::Item> {
        let start = self.at;
        if start == self.stored.len() {
            return None;
        }
        while self.hidden.next_if(|region| region.end <= start).is_some() {}
        let boundary = self.hidden.peek().map_or(self.stored.len(), |region| {
            let limit = if region.contains(&start) { region.end } else { region.start };
            self.stored.ceil_char_boundary(limit)
        });
        let boundary = boundary.min(self.stored.ceil_char_boundary(start.saturating_add(SCAN_CHUNK)));
        if self.hidden.peek().is_some_and(|region| region.contains(&start)) {
            self.object = self.object.saturating_add(self.stored[start..boundary].matches(OBJ).count());
            self.at = boundary;
            return Some(Segment { source: start..boundary, text: "", kind: Kind::Hidden });
        }

        let slice = &self.stored[start..boundary];
        if slice.starts_with(OBJ) {
            let field = self.objects.get(self.object).map_or("", InlineObject::plain_text);
            self.object += 1;
            self.at = start + OBJ.len_utf8();
            return Some(Segment { source: start..self.at, text: field, kind: Kind::Object });
        }
        let end = slice.find(OBJ).unwrap_or(slice.len());
        self.at = start + end;
        Some(Segment { source: start..self.at, text: &slice[..end], kind: Kind::Text })
    }
}

#[derive(Clone, Copy)]
enum Affinity {
    BeforeHidden,
    Visible,
    AfterEmpty,
}

impl Affinity {
    fn accepts(self, segment: &Segment<'_>) -> bool {
        match self {
            Self::BeforeHidden => true,
            Self::Visible => segment.kind != Kind::Hidden,
            Self::AfterEmpty => !segment.text.is_empty(),
        }
    }
}

impl<'a> VisibleParagraph<'a> {
    pub fn new(source: &'a Paragraph) -> Self {
        let mut hidden = source.deleted_ranges();
        if !hidden.is_sorted_by_key(|span| span.start) {
            hidden.sort_unstable_by_key(|span| span.start);
        }
        Self { source, hidden }
    }

    fn contiguous(&self) -> bool {
        self.hidden.is_empty() && self.source.objects.is_empty() && !self.source.text.contains(OBJ)
    }

    fn scan(&self) -> Scan<'a, '_> {
        Scan { at: 0, object: 0, hidden: self.hidden.iter().peekable(), stored: &self.source.text, objects: &self.source.objects }
    }

    fn visible(&self) -> impl Iterator<Item = (usize, Segment<'a>)> + '_ {
        self.scan().filter(|item| item.kind != Kind::Hidden).scan(0usize, |end, item| {
            let begin = *end;
            *end = begin.saturating_add(item.text.len());
            Some((begin, item))
        })
    }

    pub fn visible_len(&self) -> usize {
        self.visible().last().map_or(0, |(offset, item)| offset.saturating_add(item.text.len()))
    }

    /// Translate a raw caret location. The endpoints of hidden ranges are
    /// addressable, while their interiors are not.
    pub fn visible_offset(&self, stored: usize) -> Option<usize> {
        self.project_offsets([stored]).map(|[offset]| offset)
    }

    /// Project endpoints in stored-text order while retaining their input
    /// order. Each piece contributes its visible length at most once.
    fn project_offsets<const N: usize>(&self, stored: [usize; N]) -> Option<[usize; N]> {
        for &endpoint in &stored {
            if !self.source.text.is_char_boundary(endpoint) {
                return None;
            }
            let next = self.hidden.partition_point(|span| span.end <= endpoint);
            if self.hidden.get(next).is_some_and(|span| span.start < endpoint && endpoint < span.end) {
                return None;
            }
        }

        let mut result = [0; N];
        let mut order: [usize; N] = std::array::from_fn(|index| index);
        order.sort_unstable_by_key(|&index| stored[index]);
        let mut pieces = self.scan().peekable();
        let mut prefix = 0usize;
        for index in order {
            let endpoint = stored[index];
            while let Some(piece) = pieces.next_if(|piece| piece.source.end <= endpoint) {
                prefix = prefix.saturating_add(piece.text.len());
            }
            let within = pieces.peek().filter(|piece| piece.kind == Kind::Text).map_or(0, |piece| endpoint.saturating_sub(piece.source.start));
            result[index] = prefix.saturating_add(within);
        }
        Some(result)
    }

    pub fn stored_offset(&self, visible: usize) -> Option<usize> {
        self.raw_position(visible, Affinity::Visible)
    }

    pub fn stored_offset_after(&self, visible: usize) -> Option<usize> {
        self.raw_position(visible, Affinity::AfterEmpty)
    }

    pub fn stored_offset_before(&self, visible: usize) -> Option<usize> {
        self.raw_position(visible, Affinity::BeforeHidden)
    }

    fn raw_position(&self, visible: usize, affinity: Affinity) -> Option<usize> {
        let mut position = 0usize;
        for segment in self.scan() {
            let within = visible - position;
            if within == 0 && affinity.accepts(&segment) {
                return Some(segment.source.start);
            }
            if within < segment.text.len() {
                return (segment.kind == Kind::Text && segment.text.is_char_boundary(within)).then_some(segment.source.start + within);
            }
            position = position.saturating_add(segment.text.len());
        }
        (visible == position).then_some(self.source.text.len())
    }

    pub fn ceil_boundary(&self, visible: usize) -> usize {
        self.round_boundary(visible, true)
    }

    pub fn floor_boundary(&self, visible: usize) -> usize {
        self.round_boundary(visible, false)
    }

    fn round_boundary(&self, visible: usize, up: bool) -> usize {
        let mut total = 0;
        for (start, segment) in self.visible() {
            total = start.saturating_add(segment.text.len());
            if visible >= total {
                continue;
            }
            let within = visible.saturating_sub(start);
            let offset = match (segment.kind, up) {
                (Kind::Object, true) if within > 0 => segment.text.len(),
                (Kind::Object, _) => 0,
                (_, true) => segment.text.ceil_char_boundary(within),
                (_, false) => segment.text.floor_char_boundary(within),
            };
            return start.saturating_add(offset);
        }
        total
    }

    pub fn window(&self, cursor: usize, anchor: usize, max_bytes: usize) -> Option<ImeWindow> {
        self.window_view(cursor, anchor, max_bytes).map(SurroundingText::into_owned)
    }

    fn window_view(&self, cursor: usize, anchor: usize, max_bytes: usize) -> Option<SurroundingText<Cow<'a, str>>> {
        let limit = max_bytes.min(MAX_IME_TEXT_BYTES);
        let width = cursor.abs_diff(anchor);
        let margin = limit.checked_sub(width)? / 2;
        let start = cursor.min(anchor).saturating_sub(margin);
        let end = start.saturating_add(limit);
        let mut collected = Cow::Borrowed("");
        let mut base = None;
        let mut focus_seen = cursor == 0;
        let mut anchor_seen = anchor == 0;
        for (offset, piece) in self.visible() {
            let body = piece.text;
            let right = offset.saturating_add(body.len());
            focus_seen |= cursor.checked_sub(offset).is_some_and(|local| body.is_char_boundary(local));
            anchor_seen |= anchor.checked_sub(offset).is_some_and(|local| body.is_char_boundary(local));
            if right > start && offset < end {
                let low = body.ceil_char_boundary(start.saturating_sub(offset));
                let high = body.floor_char_boundary(end.saturating_sub(offset).min(body.len()));
                if let Some(visible) = body.get(low..high).filter(|part| !part.is_empty()) {
                    if base.is_none() {
                        base = Some(offset + low);
                        collected = Cow::Borrowed(visible);
                    } else {
                        collected.to_mut().push_str(visible);
                    }
                }
            }
            if right >= end {
                break;
            }
        }
        if !(focus_seen && anchor_seen) {
            return None;
        }
        let selection = Endpoints { focus: cursor, anchor }.window(base.unwrap_or(cursor), collected.len())?;
        Some(SurroundingText { text: collected, selection })
    }

    fn deletion(&self, cursor: usize, anchor: usize, before: usize, after: usize, unit: DeleteUnit) -> Option<ImeDelete> {
        let [c, a] = self.project_offsets([cursor, anchor])?;
        let selection = Endpoints { focus: c, anchor: a }.interval();
        let (low, high) = match unit {
            DeleteUnit::Bytes => {
                let first = selection.start.checked_sub(before)?;
                let last = selection.end.checked_add(after)?;
                if last > self.visible_len() {
                    return None;
                }
                (self.ceil_boundary(first), self.floor_boundary(last))
            }
            DeleteUnit::Chars => self.scalar_range(&selection, before, after),
        };
        let before = VisibleSpan(low..selection.start);
        let after = VisibleSpan(selection.end..high);
        SurroundingDeletion { before: Some(before), after: Some(after), selection: Endpoints { focus: cursor, anchor } }.stored(self)
    }

    fn scalar_range(&self, selection: &Range<usize>, before: usize, mut after: usize) -> (usize, usize) {
        if self.contiguous() {
            let text = &self.source.text;
            let start = text[..selection.start].char_indices().rev().take(before).last().map_or(selection.start, |(at, _)| at);
            let end = text[selection.end..].char_indices().nth(after).map_or(text.len(), |(at, _)| selection.end + at);
            return (start, end);
        }
        let prefix_size = |offset: usize, body: &str| selection.start.saturating_sub(offset).min(body.len());
        let leading = self
            .visible()
            .take_while(|(at, _)| *at < selection.start)
            .map(|(at, segment)| segment.text[..prefix_size(at, segment.text)].chars().count())
            .sum::<usize>();
        let mut skip = leading.saturating_sub(before);
        let mut low = selection.start;
        let mut high = selection.end;
        let mut found_start = before == 0;
        for (offset, segment) in self.visible() {
            let text = segment.text;
            if !found_start && offset < selection.start {
                let prefix = &text[..prefix_size(offset, text)];
                if let Some((relative, _)) = prefix.char_indices().nth(skip) {
                    low = offset + relative;
                    found_start = true;
                } else {
                    skip = skip.saturating_sub(prefix.chars().count());
                }
            }
            let start = selection.end.saturating_sub(offset);
            if let Some(tail) = text.get(start..).filter(|tail| !tail.is_empty()) {
                let base = offset + start;
                if let Some((relative, _)) = tail.char_indices().nth(after) {
                    high = base + relative;
                    break;
                }
                high = base + tail.len();
                after = after.saturating_sub(tail.chars().count());
            }
        }
        (low, high)
    }
}

impl Document {
    pub fn ime_surrounding(&self, cursor: &Pos, anchor: &Pos, max_bytes: usize) -> Option<ImeWindow> {
        self.ime_surrounding_view(cursor, anchor, max_bytes).map(SurroundingText::into_owned)
    }

    /// Borrow the surrounding text window if it comes from one visible span.
    pub fn ime_surrounding_view(&self, cursor: &Pos, anchor: &Pos, max_bytes: usize) -> Option<SurroundingText<Cow<'_, str>>> {
        let paragraph = same_paragraph(self, cursor, anchor)?;
        let [focus, origin] = paragraph.project_offsets([cursor.off, anchor.off])?;
        paragraph.window_view(focus, origin, max_bytes)
    }

    pub fn ime_delete_surrounding(&self, cursor: &Pos, anchor: &Pos, before: usize, after: usize, unit: DeleteUnit) -> Option<ImeDelete> {
        if (before, after) == (0, 0) {
            return None;
        }
        same_paragraph(self, cursor, anchor)?.deletion(cursor.off, anchor.off, before, after, unit)
    }
}

fn same_paragraph<'a>(document: &'a Document, cursor: &Pos, anchor: &Pos) -> Option<VisibleParagraph<'a>> {
    (cursor.story == anchor.story && cursor.path == anchor.path).then_some(())?;
    Some(VisibleParagraph::new(document.para_at(cursor)?))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        Block, Path, StoryRef, Table,
        control::{ContentControl, ControlKind},
        para::{Paragraph, Run},
        para_block,
        props::CharProps,
    };
    use std::sync::Arc;

    fn paragraph(parts: &[(&str, bool)]) -> Paragraph {
        let mut result = Paragraph::new();
        for &(string, deleted) in parts {
            result.text.push_str(string);
            result.runs.push(Run::new(string.len(), CharProps { del: deleted.then_some(0), ..CharProps::default() }));
        }
        result
    }

    #[test]
    fn projecting_two_carets_preserves_order_and_rejects_hidden_interiors() {
        let source = paragraph(&[("α", false), ("🦔hidden", true), ("終xyz", false)]);
        let visible = VisibleParagraph::new(&source);
        let left = "α".len();
        let right = "α🦔hidden終".len();
        assert_eq!(visible.project_offsets([right, left]), Some(["α終".len(), left]));
        assert_eq!(visible.project_offsets([left, right]), Some([left, "α終".len()]));
        assert_eq!(visible.project_offsets([left, left]), Some([left, left]));
        assert_eq!(visible.project_offsets([right, left + "🦔".len()]), None);
        assert_eq!(visible.project_offsets([right, 1]), None);
    }

    fn document(body: Paragraph) -> Document {
        Document { body: vec![Arc::new(Block::Text(body))], ..Document::default() }
    }

    #[test]
    fn edits_and_queries_map_around_hidden_runs() {
        let stored = paragraph(&[("ab", false), ("DEL", true), ("cd", false)]);
        let view = VisibleParagraph::new(&stored);
        assert_eq!(view.visible_len(), 4);
        for (source, target) in [(0, Some(0)), (2, Some(2)), (3, None), (5, Some(2)), (7, Some(4))] {
            assert_eq!(view.visible_offset(source), target);
        }
        assert_eq!(view.stored_offset(2), Some(5));
        assert_eq!(view.stored_offset_before(2), Some(2));
        assert_eq!(view.stored_offset(4), Some(7));
        assert_eq!(view.window(2, 2, 100).unwrap().text, "abcd");
        let doc = document(stored);
        let caret = Pos::body(0, 7);
        let removed = doc.ime_delete_surrounding(&caret, &caret, 1, 0, DeleteUnit::Bytes).unwrap();
        assert_eq!(removed.before, Some(6..7));

        let fragment = "vDEL".repeat(2000);
        let parts = fragment
            .as_bytes()
            .as_chunks::<4>()
            .0
            .iter()
            .flat_map(|part| {
                let text = std::str::from_utf8(part).unwrap();
                [(&text[..1], false), (&text[1..], true)]
            })
            .collect::<Vec<_>>();
        let stored = paragraph(&parts);
        let view = VisibleParagraph::new(&stored);
        assert_eq!(view.visible_len(), 2000);
        assert_eq!(view.visible_offset(stored.text.len()), Some(2000));
        assert_eq!(view.window(0, 0, 100).unwrap().text, "v".repeat(100));
    }

    #[test]
    fn empty_documents_and_utf8_windows_have_explicit_boundaries() {
        let p = Paragraph::new();
        assert_eq!(
            VisibleParagraph::new(&p).window(0, 0, MAX_IME_TEXT_BYTES),
            Some(ImeWindow { text: String::new(), selection: Endpoints::default() })
        );
        let caret = Pos::body(0, 0);
        assert_eq!(Document::new().ime_surrounding(&caret, &caret, MAX_IME_TEXT_BYTES).unwrap().text, "");
        let p = Paragraph::with_text("abé", CharProps::default());
        let view = VisibleParagraph::new(&p);
        assert!(view.window(3, 3, 100).is_none());
        assert!(view.window(5, 5, 100).is_none());
        assert_eq!(view.window(4, 4, 0), Some(ImeWindow { text: String::new(), selection: Endpoints::default() }));
        assert_eq!(view.ceil_boundary(0), 0);

        let content = "a".repeat(10_000);
        let p = Paragraph::with_text(&content, CharProps::default());
        let view = VisibleParagraph::new(&p);
        let window = view.window(5000, 5000, usize::MAX).unwrap();
        assert_eq!(window.text.len(), MAX_IME_TEXT_BYTES);
        assert_eq!((window.cursor(), window.anchor()), (2000, 2000));
        assert!(view.window(0, 4001, MAX_IME_TEXT_BYTES).is_none());
        assert_eq!(Document::from_text(&content).ime_surrounding(&caret, &caret, usize::MAX).unwrap().text.len(), MAX_IME_TEXT_BYTES);
    }

    #[test]
    fn plain_surroundings_can_share_the_document_text() {
        let doc = Document::from_text("aébc");
        let cursor = Pos::body(0, 3);
        let anchor = Pos::body(0, 1);
        let view = doc.ime_surrounding_view(&cursor, &anchor, 4).unwrap();
        let Cow::Borrowed(text) = view.text else { panic!("plain text should stay borrowed") };
        let stored = doc.para_at(&cursor).unwrap().text.as_str();
        assert_eq!(text, "aéb");
        assert_eq!(text.as_ptr(), stored.as_ptr());
        assert_eq!((view.cursor(), view.anchor()), (3, 1));
    }

    #[test]
    fn deletion_skips_a_selection_and_byte_counts_round_toward_it() {
        let unicode = Document::from_text("aé👍b");
        let end = Pos::body(0, 8);
        for (count, wanted) in [(1, 7..8), (2, 7..8), (6, 3..8)] {
            assert_eq!(unicode.ime_delete_surrounding(&end, &end, count, 0, DeleteUnit::Bytes).unwrap().before, Some(wanted));
        }
        assert!(unicode.ime_delete_surrounding(&end, &end, 99, 0, DeleteUnit::Bytes).is_none());
        assert!(unicode.ime_delete_surrounding(&end, &end, 0, 1, DeleteUnit::Bytes).is_none());
        let plain = Document::from_text("abcd");
        let reverse = plain.ime_delete_surrounding(&Pos::body(0, 1), &Pos::body(0, 3), 1, 1, DeleteUnit::Bytes).unwrap();
        assert_eq!(reverse, ImeDelete { before: Some(0..1), after: Some(3..4), selection: Endpoints { anchor: 3, focus: 1 } });
        let multi = Document::from_text("ab\ncd");
        let first = Pos::body(0, 1);
        let second = Pos::body(1, 1);
        assert_eq!(multi.ime_delete_surrounding(&first, &first, 0, 99, DeleteUnit::Chars).unwrap().after, Some(1..2));
        assert!(multi.ime_delete_surrounding(&first, &first, 0, 0, DeleteUnit::Chars).is_none());
        assert!(multi.ime_delete_surrounding(&first, &second, 1, 0, DeleteUnit::Chars).is_none());
        assert!(multi.ime_surrounding(&first, &second, 100).is_none());
    }

    #[test]
    fn visible_equations_are_atomic_for_delete_boundaries() {
        let format = CharProps::default();
        let mut p = Paragraph::with_text("ab", format.clone());
        p.insert_object(1, InlineObject::Equation { linear: "x+y".into(), display: false, math: Default::default() }, &format).unwrap();
        let view = VisibleParagraph::new(&p);
        assert_eq!(view.visible_len(), 5);
        for offset in [1, 4] {
            assert_eq!(view.visible_offset(offset), Some(offset));
            assert_eq!(view.stored_offset(offset), Some(offset));
        }
        assert!(view.stored_offset(2).is_none());
        let doc = document(p);
        let caret = Pos::body(0, 5);
        assert_eq!(doc.ime_delete_surrounding(&caret, &caret, 2, 0, DeleteUnit::Bytes).unwrap().before, Some(4..5));
        assert!(doc.ime_delete_surrounding(&caret, &caret, 2, 0, DeleteUnit::Chars).is_none());
        assert_eq!(doc.ime_delete_surrounding(&caret, &caret, 5, 0, DeleteUnit::Bytes).unwrap().before, Some(0..5));
    }

    #[test]
    fn deletion_respects_zero_width_markers_at_both_range_boundaries() {
        let format = CharProps::default();
        let mut p = Paragraph::with_text("preAdaX", format.clone());
        let mut control = ContentControl::new(ControlKind::RichText);
        control.placeholder_text = String::from("Enter name");
        p.insert_object(3, InlineObject::ControlStart { control: Box::new(control) }, &format).unwrap();
        p.insert_object(9, InlineObject::ControlEnd, &format).unwrap();
        let doc = document(p);
        let caret = Pos::body(0, 9);
        let del = doc.ime_delete_surrounding(&caret, &caret, 3, 1, DeleteUnit::Bytes).unwrap();
        assert_eq!(del, ImeDelete { before: Some(6..9), after: Some(12..13), selection: Endpoints { anchor: 9, focus: 9 } });
    }

    #[test]
    fn surrounding_text_can_come_from_a_table_cell() {
        let mut doc = Document::from_text("outside");
        let mut table = Table::new(1, 1, 100.);
        table.rows[0].cells[0].blocks = vec![para_block(Paragraph::with_text("cell", CharProps::default()))];
        doc.body.push(Arc::new(Block::Grid(table)));
        let path = Path(vec![1, 0, 0, 0]);
        let cursor = Pos::new(StoryRef::Body, path.clone(), 4);
        let anchor = Pos::new(StoryRef::Body, path, 2);
        assert_eq!(
            doc.ime_surrounding(&cursor, &anchor, MAX_IME_TEXT_BYTES),
            Some(ImeWindow { text: "cell".into(), selection: Endpoints { focus: 4, anchor: 2 } })
        );
    }
}
