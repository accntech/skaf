//! Text, formatting and anchors within a paragraph.
//!
//! The UTF-8 buffer supplies positions for runs and editing. Run lengths
//! count bytes and cover the complete buffer. Each object marker (U+FFFC)
//! consumes one entry from the object list, in marker order. Objects include
//! drawings, fields, note links and range boundaries.
//!
//! Tab and LF characters represent a tab and a manual line break within this
//! paragraph. Form feed (U+000C) and shift out (U+000E) request a page and
//! column break respectively.

mod navigation;

use std::ops::Range;

use serde::{Deserialize, Serialize};

use crate::props::{CharProps, ParaProps};
use crate::section::SectionProps;
use crate::{DocError, Result};

mod float;
mod inline_kinds;
mod inline_object;
#[cfg(not(feature = "reader-schema"))]
mod run;
#[cfg(feature = "reader-schema")]
use document::para as run;

pub use self::{
    float::{
        AltText, Anchor, Float, FloatAlign, MAX_ALT_TEXT, MAX_QR_TEXT_BYTES, MAX_SHARE_LEN, RelSize, SizeFrom, Wrap, WrapText, cap_alt,
        valid_creation_id,
    },
    inline_kinds::{NoteKind, PTabAlign, PTabBase, RubyAlign, ShapeKind, ruby_offset, ruby_raise},
    inline_object::{CanvasStyle, GroupChild, InlineObject, MAX_GROUP_CHILDREN},
    run::{COLUMN_BREAK, LINE_BREAK, NB_HYPHEN, NBSP, OBJ, PAGE_BREAK, Run, SOFT_HYPHEN, next_rev},
};

/// A UTF-8 paragraph with byte-length formatting runs. Object placeholders
/// pair with inline records in their order of occurrence.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Paragraph {
    pub text: String,
    pub runs: Vec<Run>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub objects: Vec<InlineObject>,

    #[serde(default, skip_serializing_if = "ParaProps::is_empty")]
    pub props: ParaProps,
    #[serde(default, skip_serializing_if = "CharProps::is_empty")]
    pub mark: CharProps,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub section: Option<Box<SectionProps>>,
    #[serde(skip, default = "next_rev")]
    pub rev: u64,
}

impl PartialEq for Paragraph {
    fn eq(&self, other: &Self) -> bool {
        (&self.text, &self.runs, &self.objects, &self.props, &self.mark, &self.section)
            == (&other.text, &other.runs, &other.objects, &other.props, &other.mark, &other.section)
    }
}

impl Default for Paragraph {
    fn default() -> Self {
        Self {
            text: String::new(),
            runs: Vec::new(),
            objects: Vec::new(),
            props: ParaProps::default(),
            mark: CharProps::default(),
            section: None,
            rev: next_rev(),
        }
    }
}

impl Paragraph {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_text(text: &str, formatting: CharProps) -> Self {
        let mut paragraph = Self { mark: formatting, ..Self::default() };
        paragraph.text = text.replace(OBJ, "");
        if !paragraph.text.is_empty() {
            paragraph.runs.push(Run::new(paragraph.text.len(), paragraph.mark.clone()));
        }
        paragraph
    }

    /// Set the paragraph style, reusing the existing identifier's storage.
    pub fn styled(mut self, id: &str) -> Self {
        if let Some(name) = &mut self.props.style {
            id.clone_into(name);
        } else {
            self.props.style = Some(id.to_owned());
        }
        self
    }

    /// Invalidate cached layout after editing the paragraph.
    pub fn touch(&mut self) {
        self.rev = next_rev();
    }

    /// Length in UTF-8 bytes, including inline object markers.
    pub fn len(&self) -> usize {
        self.text.len()
    }

    pub fn is_empty(&self) -> bool {
        self.text.is_empty()
    }

    /// Resolve inline objects to their text results.
    pub fn plain_text(&self) -> String {
        self.resolve_text(std::iter::empty(), false)
    }

    /// Resolve only the selected source bytes. A bookmark can include fields
    /// whose displayed text has a different byte length from their marker.
    pub fn plain_text_in(&self, selected: Range<usize>) -> Option<String> {
        let raw = self.text.get(selected.clone())?;
        if !raw.contains(OBJ) {
            return Some(raw.to_owned());
        }
        let omitted = [0..selected.start, selected.end..self.len()];
        Some(self.resolve_text(omitted.into_iter(), false))
    }

    /// Resolve object results and text displayed using a symbol font.
    pub fn shown_text(&self) -> String {
        self.resolve_text(std::iter::empty(), true)
    }

    /// Resolve text with tracked deletions hidden.
    pub fn final_text(&self) -> String {
        let mut deletions = self.dead_ranges().peekable();
        if deletions.peek().is_none() {
            return self.plain_text();
        }
        self.resolve_pieces(deletions, false)
    }

    fn dead_ranges(&self) -> impl Iterator<Item = Range<usize>> + '_ {
        self.run_ranges().filter_map(|(range, props)| props.del.is_some().then_some(range))
    }

    pub fn deleted_ranges(&self) -> Vec<Range<usize>> {
        self.dead_ranges().collect()
    }

    pub fn live_objects(&self) -> Vec<&InlineObject> {
        let mut removed = self.dead_ranges().peekable();
        if removed.peek().is_none() {
            return self.objects.iter().collect();
        }
        self.objects_with_offsets()
            .filter_map(|(offset, object)| {
                while removed.next_if(|range| range.end <= offset).is_some() {}
                removed.peek().is_none_or(|range| range.start > offset).then_some(object)
            })
            .collect()
    }

    /// Resolve text while omitting the characters whose start bytes are in any supplied range.
    pub fn text_without(&self, dropped: &[Range<usize>]) -> String {
        let mut ranges = dropped.to_vec();
        ranges.sort_unstable_by_key(|range| range.start);
        self.resolve_text(ranges.into_iter(), false)
    }

    fn resolve_text(&self, hidden: impl Iterator<Item = Range<usize>>, symbols: bool) -> String {
        if !symbols && self.objects.is_empty() && !self.text.contains(OBJ) {
            let mut ranges = hidden.peekable();
            if ranges.peek().is_none() {
                return self.text.clone();
            }
            return self.resolve_pieces(ranges, false);
        }
        self.resolve_pieces(hidden.peekable(), symbols)
    }

    fn resolve_pieces(&self, mut hidden: std::iter::Peekable<impl Iterator<Item = Range<usize>>>, symbols: bool) -> String {
        let mut output = String::with_capacity(self.text.len());
        let mut objects = self.objects.iter();
        let mut runs = self.run_ranges().peekable();
        for (at, current) in self.text.char_indices() {
            let object = if current == OBJ { objects.next() } else { None };
            while hidden.next_if(|range| range.end <= at).is_some() {}
            if hidden.peek().is_some_and(|range| range.start <= at) {
                continue;
            }
            if current == OBJ {
                if let Some(object) = object {
                    output.push_str(object.plain_text());
                }
            } else if symbols {
                while runs.next_if(|(range, _)| range.end <= at).is_some() {}
                let font = runs.peek().filter(|(range, _)| range.contains(&at)).and_then(|(_, props)| props.shown_font());
                output.push(font.and_then(|font| crate::symbol_fonts::symbol_char(font, current)).unwrap_or(current));
            } else {
                output.push(current);
            }
        }
        output
    }

    fn check(&self, off: usize) -> Result<()> {
        if self.text.is_char_boundary(off) { Ok(()) } else { Err(DocError::BadOffset(off)) }
    }

    /// Clamp a stored byte offset to the preceding UTF-8 boundary.
    pub fn clamp(&self, off: usize) -> usize {
        self.text.floor_char_boundary(off)
    }

    /// Typing continues the preceding character's formatting at run boundaries.
    pub fn props_at(&self, off: usize) -> &CharProps {
        if off == 0 { self.runs.first().map_or(&self.mark, |run| &run.props) } else { self.props_of_char(off - 1) }
    }

    pub fn props_of_char(&self, off: usize) -> &CharProps {
        self.run_ranges().find(|(range, _)| range.end > off).map_or(&self.mark, |(_, props)| props)
    }

    pub fn run_ranges(&self) -> impl Iterator<Item = (Range<usize>, &CharProps)> {
        self.runs.iter().scan(0usize, |start, run| {
            let end = run.containing_end(*start);
            let from = std::mem::replace(start, end);
            Some((from..end, &run.props))
        })
    }

    fn objects_before(&self, offset: usize) -> usize {
        self.text.get(..offset).map_or(0, |prefix| marker_offsets(prefix).count())
    }

    fn slot_at(&self, offset: usize) -> Option<usize> {
        self.text.get(offset..)?.starts_with(OBJ).then(|| self.objects_before(offset))
    }

    pub fn object_at(&self, offset: usize) -> Option<&InlineObject> {
        self.objects.get(self.slot_at(offset)?)
    }

    pub fn object_at_mut(&mut self, offset: usize) -> Option<&mut InlineObject> {
        let slot = self.slot_at(offset)?;
        self.objects.get_mut(slot)
    }

    pub fn object_offsets(&self) -> Vec<usize> {
        marker_offsets(&self.text).collect()
    }

    pub fn objects_with_offsets(&self) -> impl Iterator<Item = (usize, &InlineObject)> + '_ {
        marker_offsets(&self.text).zip(&self.objects)
    }

    /// Delete selected object markers and their records in a single edit.
    /// Offsets come from this paragraph, so every deletion spans one complete marker.
    pub fn remove_objects_where(&mut self, mut remove: impl FnMut(&InlineObject) -> bool) {
        let spans: Vec<_> = self.objects_with_offsets().filter_map(|(at, object)| remove(object).then_some(at..at + OBJ.len_utf8())).collect();
        self.remove_bytes(&spans);
    }

    /// Remove selected placeholders together. Offsets must be in document order.
    pub(crate) fn remove_object_markers(&mut self, offsets: impl Iterator<Item = usize>) -> usize {
        let spans: Vec<_> = offsets
            .filter(|&offset| self.text.get(offset..).is_some_and(|piece| piece.starts_with(OBJ)))
            .map(|offset| offset..offset + OBJ.len_utf8())
            .collect();
        debug_assert!(spans.windows(2).all(|pair| pair[0].end <= pair[1].start));
        self.remove_bytes(&spans);
        spans.len()
    }

    /// Append plain text without scanning prior runs or copying the input.
    pub fn push_text(&mut self, text: &str, props: &CharProps) -> usize {
        let before = self.text.len();
        for literal in text.split(OBJ) {
            self.text.push_str(literal);
        }
        self.finish_append(before, props)
    }

    /// Append a single drawing or marker, keeping the object index in text order.
    pub fn push_object(&mut self, object: InlineObject, props: &CharProps) {
        let before = self.text.len();
        self.objects.push(object);
        self.text.push(OBJ);
        self.finish_append(before, props);
    }

    fn finish_append(&mut self, before: usize, props: &CharProps) -> usize {
        let bytes = self.text.len() - before;
        if bytes > 0 {
            crate::work::steps(1);
            if let Some(run) = self.runs.last_mut().filter(|r| &r.props == props) {
                run.len = run.len.saturating_add(bytes);
            } else {
                self.runs.push(Run::new(bytes, props.clone()));
            }
            self.touch();
        }
        bytes
    }

    /// Insert plain UTF-8 text. Only insert_object can add an object marker.
    pub fn insert_text(&mut self, off: usize, s: &str, props: &CharProps) -> Result<usize> {
        if off == self.len() {
            return Ok(self.push_text(s, props));
        }
        self.check(off)?;
        let clean;
        let input = if s.contains(OBJ) {
            clean = s.replace(OBJ, "");
            clean.as_str()
        } else {
            s
        };
        if !input.is_empty() {
            self.text.insert_str(off, input);
            self.insert_run(off, input.len(), props.clone());
            self.touch();
        }
        Ok(input.len())
    }

    pub fn insert_object(&mut self, off: usize, obj: InlineObject, props: &CharProps) -> Result<()> {
        if off == self.len() {
            self.push_object(obj, props);
        } else {
            self.check(off)?;
            let slot = self.objects_before(off).min(self.objects.len());
            self.objects.insert(slot, obj);
            self.text.insert(off, OBJ);
            self.insert_run(off, OBJ.len_utf8(), props.clone());
            self.touch();
        }
        Ok(())
    }

    fn insert_run(&mut self, off: usize, additional: usize, props: CharProps) {
        let mut start = 0usize;
        let split = self.runs.iter().position(|run| {
            let end = run.containing_end(start);
            if off < end {
                return true;
            }
            start = end;
            false
        });
        let index = if let Some(index) = split {
            if off > start {
                let run = &mut self.runs[index];
                let left = off - start;
                let right = Run::new(run.len - left, run.props.clone());
                run.len = left;
                self.runs.insert(index + 1, right);
                index + 1
            } else {
                index
            }
        } else {
            self.runs.len()
        };
        self.runs.insert(index, Run::new(additional, props));
        self.normalize();
    }

    /// Reuse the run buffer while restoring UTF-8 coverage. The output
    /// index advances only for nonempty runs with distinct formatting.
    pub fn normalize(&mut self) {
        let text = &self.text;
        let mut written = 0;
        let mut cursor = 0usize;
        for source in 0..self.runs.len() {
            let covered = self.runs[source].len;
            let end = text.ceil_char_boundary(cursor.saturating_add(covered).min(text.len()));
            let amount = end - cursor;
            cursor = end;
            if amount != 0 {
                if written > 0 && self.runs[written - 1].props == self.runs[source].props {
                    self.runs[written - 1].len += amount;
                } else {
                    self.runs[source].len = amount;
                    self.runs.swap(written, source);
                    written += 1;
                }
            }
            if cursor == text.len() {
                break;
            }
        }
        self.runs.truncate(written);
        let uncovered = text.len() - cursor;
        if uncovered != 0 {
            match self.runs.last_mut() {
                Some(previous) => previous.len += uncovered,
                None => self.runs.push(Run::new(uncovered, self.mark.clone())),
            }
        }
    }

    /// Keep matched inline objects and strip surplus object records or placeholders.
    pub fn reconcile_objects(&mut self) {
        let mut matched = self.text.match_indices(OBJ).inspect(|_| crate::work::steps(1));
        let assigned = matched.by_ref().take(self.objects.len()).count();
        let mut extra: Vec<Range<usize>> = Vec::new();
        for (offset, marker) in matched {
            let end = offset + marker.len();
            if let Some(last) = extra.last_mut().filter(|last| last.end == offset) {
                last.end = end;
            } else {
                extra.push(offset..end);
            }
        }
        if assigned < self.objects.len() {
            self.objects.truncate(assigned);
            self.touch();
        }
        self.remove_bytes(&extra);
    }

    /// Remove a UTF-8 byte range and the inline objects it contains.
    pub fn delete(&mut self, a: usize, b: usize) -> Result<()> {
        let range = self.checked_range(a, b)?;
        self.remove_bytes(std::slice::from_ref(&range));
        Ok(())
    }

    /// Remove a range while keeping specified object placeholders, typically control markers.
    pub fn delete_except(&mut self, a: usize, b: usize, keep: &[usize]) -> Result<()> {
        let range = self.checked_range(a, b)?;
        if keep.is_empty() {
            self.remove_bytes(std::slice::from_ref(&range));
            return Ok(());
        }
        let width = OBJ.len_utf8();
        let mut kept: Vec<_> = keep
            .iter()
            .copied()
            .filter(|&offset| {
                offset >= range.start
                    && offset.saturating_add(width) <= range.end
                    && self.text.get(offset..).is_some_and(|text| text.starts_with(OBJ))
            })
            .collect();
        if !kept.is_sorted() {
            kept.sort_unstable();
        }
        kept.dedup();
        let mut removed = Vec::with_capacity(kept.len() + 1);
        let mut next = range.start;
        for offset in kept {
            if next < offset {
                removed.push(next..offset);
            }
            next = offset + width;
        }
        if next < range.end {
            removed.push(next..range.end);
        }
        self.remove_bytes(&removed);
        Ok(())
    }

    fn checked_range(&self, a: usize, b: usize) -> Result<Range<usize>> {
        let (start, end) = (a.min(b), a.max(b));
        self.check(start)?;
        self.check(end)?;
        Ok(start..end)
    }

    /// Apply sorted, disjoint removals against their original offsets. Runs and objects are
    /// visited only once even when many control markers are preserved.
    fn remove_bytes(&mut self, removed: &[Range<usize>]) {
        if removed.is_empty() || (removed.len() == 1 && removed[0].is_empty()) {
            return;
        }
        if removed.iter().map(Range::len).sum::<usize>() == self.text.len() {
            let old = &self.mark;
            let mut mark = self.props_of_char(0).clone();
            mark.ins = old.ins;
            mark.del = old.del;
            mark.fmt_change.clone_from(&old.fmt_change);
            self.mark = mark;
        }
        if !self.objects.is_empty() {
            let mut offsets = self.text.match_indices(OBJ);
            let mut edits = removed.iter().peekable();
            self.objects.retain(|_| {
                let Some((offset, _)) = offsets.next() else { return true };
                while edits.next_if(|range| range.end <= offset).is_some() {}
                edits.peek().is_none_or(|range| range.start > offset)
            });
        }
        let mut start = 0;
        let mut edits = removed.iter().peekable();
        for run in &mut self.runs {
            crate::work::steps(1);
            let end = run.containing_end(start);
            while let Some(range) = edits.peek().filter(|range| range.start < end) {
                run.len = run.len.saturating_sub(range.end.min(end).saturating_sub(range.start.max(start)));
                if range.end > end {
                    break;
                }
                edits.next();
            }
            start = end;
        }
        if let [range] = removed {
            self.text.replace_range(range.clone(), "");
        } else {
            let mut offset = 0;
            let mut edits = removed.iter().peekable();
            self.text.retain(|scalar| {
                let at = offset;
                offset += scalar.len_utf8();
                while edits.next_if(|range| range.end <= at).is_some() {}
                edits.peek().is_none_or(|range| range.start > at)
            });
        }
        self.normalize();
        self.touch();
    }

    /// Apply an edit to the formatting inside the requested byte range.
    pub fn format(&mut self, a: usize, b: usize, change: &dyn Fn(&mut CharProps)) -> Result<()> {
        let range = self.checked_range(a, b)?;
        if range.is_empty() {
            return Ok(());
        }
        let mut output = Vec::with_capacity(self.runs.len() + 2);
        let mut start = 0;
        for run in self.runs.drain(..) {
            let end = run.containing_end(start);
            let begin_edit = start.max(range.start);
            let end_edit = end.min(range.end);
            if begin_edit >= end_edit {
                run.coalesce_into(&mut output);
            } else {
                run.format_segment(begin_edit - start, end_edit - begin_edit, end - end_edit, change, &mut output);
            }
            start = end;
        }
        self.runs = output;
        self.normalize();
        self.touch();
        Ok(())
    }

    /// Split at a UTF-8 boundary. The section break follows the ending paragraph mark.
    pub fn split_off(&mut self, off: usize) -> Result<Self> {
        self.check(off)?;
        let objects = self.objects_before(off).min(self.objects.len());
        // Keep the original run allocation on the left. Only the first run
        // after the split can straddle the byte offset.
        let mut covered = 0;
        let split = self
            .runs
            .iter()
            .position(|run| {
                let next = run.containing_end(covered);
                if next > off {
                    true
                } else {
                    covered = next;
                    false
                }
            })
            .unwrap_or(self.runs.len());
        let mut after = self.runs.split_off(split);
        if covered < off
            && let Some(crossing) = after.first_mut()
        {
            let left_len = off - covered;
            let right_len = crossing.containing_end(covered) - off;
            self.runs.push(Run::new(left_len, crossing.props.clone()));
            crossing.len = right_len;
        }
        let mut tail = Self {
            text: self.text.split_off(off),
            objects: self.objects.split_off(objects),
            runs: after,
            props: self.props.clone(),
            mark: self.props_at(off).unlinked(),
            section: self.section.take(),
            rev: next_rev(),
        };
        if off == 0 && !tail.is_empty() {
            tail.mark.clone_from(&self.mark);
        }
        self.normalize();
        tail.normalize();
        self.touch();
        Ok(tail)
    }

    pub fn append(&mut self, other: Self) {
        self.text.push_str(&other.text);
        self.objects.extend(other.objects);
        self.runs.extend(other.runs);
        if let Some(break_) = other.section {
            self.section = Some(break_);
        }
        self.normalize();
        self.touch();
    }

    pub fn append_text_runs<I>(&mut self, text: &str, formatting: I)
    where
        I: IntoIterator<Item = (usize, CharProps)>,
    {
        if text.is_empty() {
            return;
        }

        if text.contains(OBJ) {
            let mut start = 0usize;
            for (width, props) in formatting {
                let end = start.saturating_add(width).min(text.len());
                if let Some(chunk) = text.get(start..end) {
                    let before = self.text.len();
                    self.text.extend(chunk.split(OBJ).flat_map(str::chars));
                    let len = self.text.len() - before;
                    Run::new(len, props).coalesce_into(&mut self.runs);
                }
                start = end;
                if start == text.len() {
                    break;
                }
            }
        } else {
            self.text.push_str(text);
            self.runs.extend(formatting.into_iter().filter_map(|(len, props)| (len != 0).then_some(Run::new(len, props))));
        }
        self.normalize();
        self.touch();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use crate::tests::paragraph as literal;

    fn strong() -> CharProps {
        CharProps { bold: Some(true), ..CharProps::default() }
    }

    fn result(value: &str) -> InlineObject {
        InlineObject::Field { instr: "PAGE".into(), result: value.into(), locked: false, dirty: false, code: false, form: String::new() }
    }

    #[test]
    fn pruning_comment_ranges_does_not_move_styles_onto_surviving_objects() {
        let mut paragraph = literal("Í");
        let bold = strong();
        let normal = CharProps::default();
        for id in 0..1024 {
            paragraph.push_object(InlineObject::CommentStart { id }, &normal);
        }
        paragraph.push_text("月", &bold);
        let page = result("24");
        paragraph.push_object(page.clone(), &normal);
        for id in (0..1024).rev() {
            paragraph.push_object(InlineObject::CommentEnd { id }, &bold);
        }
        paragraph.push_text("☺", &normal);
        paragraph.remove_objects_where(|obj| matches!(obj, InlineObject::CommentStart { .. } | InlineObject::CommentEnd { .. }));
        assert_eq!(paragraph.text, format!("Í月{OBJ}☺"));
        assert_eq!(paragraph.objects, [page]);
        assert_eq!(paragraph.props_of_char("Í".len()), &bold);
        assert_eq!(paragraph.props_of_char("Í月".len()), &normal);
        assert_eq!(paragraph.props_of_char(paragraph.len() - "☺".len()), &normal);
    }

    #[test]
    fn sentence_navigation_respects_trailing_spaces_and_tight_punctuation() {
        for (source, cases) in [
            ("Hello. World", &[(0, (0, 7)), (6, (0, 7)), (7, (7, 12)), (8, (7, 12)), (99, (7, 12))][..]),
            ("Hello.World", &[(6, (6, 11)), (8, (6, 11))]),
            ("One.  ", &[(4, (0, 6)), (6, (0, 6))]),
        ] {
            let paragraph = literal(source);
            for &(offset, expected) in cases {
                assert_eq!(paragraph.sentence_at(offset), expected, "{source:?} at {offset}");
            }
        }
    }

    #[test]
    fn text_selection_includes_trailing_spaces_and_contraction_marks() {
        let paragraph = literal("The quick  brown fox.");
        assert_eq!([paragraph.word_end(0), paragraph.word_end(4), paragraph.word_start(10), paragraph.word_start(11)], [4, 11, 4, 4]);
        assert_eq!(paragraph.word_at(5), (4, 11));
        assert_eq!(paragraph.sentence_at(3), (0, 21));
        assert_eq!((paragraph.next_boundary(0), paragraph.prev_boundary(0)), (1, 0));
        for (sample, at, wanted) in [
            ("don’t stop", 1, (0, 8)),
            ("don’t stop", 2, (0, 8)),
            ("the dogs’ bone", 5, (4, 12)),
            ("’tis here", 3, (0, 7)),
            ("’tis here", 4, (0, 7)),
            ("well-known", 1, (0, 4)),
        ] {
            assert_eq!(literal(sample).word_at(at), wanted, "{sample:?} at {at}");
        }
    }

    #[test]
    fn omitted_ranges_are_original_byte_offsets_in_any_order() {
        let mut p = literal("añb€c");
        p.insert_object(3, result("7"), &CharProps::default()).unwrap();
        let end = p.len();
        let middle = 1..3;
        let after_marker = 3..end + 10;
        let spans: &[&[Range<usize>]] = &[
            &[],
            std::slice::from_ref(&middle),
            &[5..end, 0..1],
            &[0..4, 2..3, 3..6],
            &[2..9, 1..2, 4..4, 0..end],
            &[6..6, 9..end, 0..0],
            std::slice::from_ref(&after_marker),
        ];
        for &omitted in spans {
            let expected = p
                .text
                .char_indices()
                .filter(|(offset, _)| !omitted.iter().any(|range| range.contains(offset)))
                .map(|(_, ch)| if ch == OBJ { '7' } else { ch })
                .collect::<String>();
            assert_eq!(p.text_without(omitted), expected);
        }
        assert_eq!(p.text_without(std::slice::from_ref(&middle)), "a7b€c");
    }

    #[test]
    fn insert_and_format_do_not_split_scalars_and_follow_run_boundaries() {
        let mut edited = literal("Hello world");
        edited.insert_text(5, ",", &CharProps::default()).unwrap();
        assert_eq!((edited.text.as_str(), edited.runs.len()), ("Hello, world", 1));
        edited.insert_text(0, "Oh ", &strong()).unwrap();
        assert_eq!((edited.runs.len(), edited.runs[0].len), (2, 3));
        assert!(edited.insert_text(100, "x", &strong()).is_err());
        assert!(literal("é").insert_text(1, "x", &strong()).is_err());

        let mut edited = literal("abcdef");
        let emphasize = |format: &mut CharProps| format.bold = Some(true);
        edited.format(2, 4, &emphasize).unwrap();
        assert_eq!(edited.run_ranges().map(|(span, _)| span).collect::<Vec<_>>(), [0..2, 2..4, 4..6]);
        assert_eq!(edited.props_of_char(2).bold, Some(true));
        let mut deleted = edited.clone();
        deleted.delete(2, 4).unwrap();
        assert_eq!((deleted.text.as_str(), deleted.runs.len()), ("abef", 1));
        deleted.delete(0, 4).unwrap();
        assert!(deleted.runs.is_empty());
        edited.format(0, 6, &emphasize).unwrap();
        assert_eq!(edited.runs.len(), 1);
    }

    #[test]
    fn retained_inline_markers_keep_formatting_and_move_with_text() {
        let bookmark = |label: &str| InlineObject::BookmarkStart { name: label.into() };
        let mut p = literal("aéz");
        p.insert_object(1, bookmark("keep"), &strong()).unwrap();
        p.insert_object(6, bookmark("remove"), &CharProps::default()).unwrap();
        let initial = p.clone();
        assert!(p.delete_except(2, 10, &[1]).is_err());
        assert_eq!(p, initial);
        p.delete_except(0, 10, &[1, 1, usize::MAX]).unwrap();
        assert_eq!(p.text, OBJ.to_string());
        assert_eq!(p.objects, [bookmark("keep")]);
        assert_eq!(p.runs, [Run::new(OBJ.len_utf8(), strong())]);

        let mut p = literal("ab");
        p.insert_object(1, result("1"), &CharProps::default()).unwrap();
        p.insert_object(0, bookmark("start"), &CharProps::default()).unwrap();
        let offsets = p.object_offsets();
        assert_eq!(offsets, [0, 4]);
        assert_eq!(p.object_at(offsets[0]), Some(&bookmark("start")));
        assert_eq!(p.object_at(offsets[1]), Some(&result("1")));
        let direct = offsets.iter().map(|&loc| (loc, p.object_at(loc).unwrap())).collect::<Vec<_>>();
        assert_eq!(p.objects_with_offsets().collect::<Vec<_>>(), direct);
        assert_eq!(p.plain_text(), "a1b");
        p.delete(0, 3).unwrap();
        assert_eq!(p.objects.len(), 1);
        let head = p.object_offsets()[0];
        let tail = p.split_off(head).unwrap();
        assert!(p.objects.is_empty());
        assert_eq!(tail.objects, [result("1")]);
    }

    #[test]
    fn split_append_and_emptying_preserve_mark_formatting() {
        let mut p = Paragraph::with_text("Hello world", strong());
        let right = p.split_off(5).unwrap();
        assert_eq!((p.text.as_str(), right.text.as_str(), right.runs[0].props.bold), ("Hello", " world", Some(true)));
        p.append(right);
        assert_eq!((p.text.as_str(), p.runs.len()), ("Hello world", 1));
        let empty = p.split_off(p.len()).unwrap();
        assert!(empty.is_empty());
        assert_eq!(empty.mark.bold, Some(true));

        for mark_revision in [None, Some(7)] {
            let mut text_format = strong();
            text_format.ins = Some(3);
            text_format.del = Some(4);
            let mut p = Paragraph::with_text("Hello", text_format);
            p.mark = CharProps { del: mark_revision, ..strong() };
            p.delete(0, p.len()).unwrap();
            assert!(p.is_empty());
            assert_eq!((p.mark.bold, p.mark.ins, p.mark.del), (Some(true), None, mark_revision));
        }
    }

    #[test]
    fn normalization_reuses_storage_and_repairs_malformed_lengths() {
        let mut p = literal("éa");
        p.runs.reserve(10);
        let ptr = p.runs.as_ptr();
        p.runs.clear();
        p.runs.extend([Run::new(0, strong()), Run::new(1, strong()), Run::new(usize::MAX, CharProps::default()), Run::new(1, strong())]);
        p.normalize();
        assert_eq!(p.runs.as_ptr(), ptr);
        assert_eq!(p.run_ranges().map(|(range, props)| (range, props.bold)).collect::<Vec<_>>(), [(0..2, Some(true)), (2..3, None)]);
    }

    proptest::proptest! {
        #[test]
        fn edits_preserve_utf8_run_coverage_and_marker_cardinality(
            actions in proptest::collection::vec((0..5u8, 0..40usize, 0..40usize, "[a-zé ]{0,5}"), 0..40)
        ) {
            let mut p = literal("seed text");
            for (operation, first, second, insertion) in actions {
                let (start, end) = (p.clamp(first), p.clamp(second));
                match operation {
                    0 => { p.insert_text(start, &insertion, &strong()).unwrap(); }
                    1 => p.delete(start, end).unwrap(),
                    2 => p.format(start, end, &|format| format.italic = Some(true)).unwrap(),
                    3 => {
                        let tail = p.split_off(start).unwrap();
                        p.append(tail);
                    }
                    _ => p.insert_object(start, result("1"), &strong()).unwrap(),
                }
                let pieces: Vec<_> = p.run_ranges().map(|(span, _)| span).collect();
                proptest::prop_assert_eq!(pieces.last().map(|piece| piece.end).unwrap_or(0), p.len());
                proptest::prop_assert!(pieces.iter().all(|span| !span.is_empty() && p.text.is_char_boundary(span.end)));
                proptest::prop_assert_eq!(p.text.matches(OBJ).count(), p.objects.len());
            }
        }
    }
}

fn marker_offsets(text: &str) -> impl Iterator<Item = usize> + '_ {
    text.match_indices(OBJ).map(|(offset, _)| {
        crate::work::steps(1);
        offset
    })
}

mod order;
pub use order::{FileOrderScan, FileOrders};

#[cfg(test)]
mod append_tests {
    use super::*;

    #[test]
    fn alternating_styles_and_object_markers_take_one_step_per_append() -> Result<()> {
        let mut p = Paragraph::new();
        let regular = CharProps::default();
        let strong = CharProps { bold: Some(true), ..Default::default() };
        let steps = crate::work::count(|| {
            for _ in 0..4096 {
                assert_eq!(p.push_text("α\u{fffc}", &regular), 2);
                p.push_object(InlineObject::note_separator(false), &strong);
            }
        });
        assert_eq!(steps, 8192);
        assert_eq!(p.objects.len(), 4096);
        assert_eq!(p.runs.len(), 8192);
        assert_eq!(p.runs.iter().map(|r| r.len).sum::<usize>(), p.text.len());
        let revision = p.rev;
        assert_eq!(p.insert_text(p.len(), "\u{fffc}", &strong)?, 0);
        assert_eq!(p.rev, revision);
        p.insert_text(p.len(), "界", &strong)?;
        assert_eq!(p.runs.last().map(|r| r.len), Some(6));
        Ok(())
    }
}
