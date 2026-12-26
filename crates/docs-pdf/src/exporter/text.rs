use std::borrow::Cow;
use std::collections::HashMap;
use std::ops::Range;

use super::draw::TextFrame;
use super::{Exporter, LinkMerge};
use crate::glyphs::{baseline, cluster_ends, glyph_id, glyph_outlines, left_to_right, split_clusters_with_actual, visual_order};
use crate::paint::{fill, ok, rect_path};
use crate::picture::paint_of;
use crate::tags::Role;
use crate::{ContentTag, FaceRef, Fill, FillRule, KrillaGlyph, Node, Point, Rect, Rgb, SpanTag, Stroke, Surface, Transform};

/// Shared paint settings for adjacent glyphs, including simulated font traits.
#[derive(Clone, Copy)]
pub(super) struct GlyphPaint {
    ink: (Rgb, f32),
    traits: u8,
}

impl GlyphPaint {
    const DOUBLE_STROKE: u8 = 1;
    const SHEAR: u8 = 2;

    pub(super) fn new(ink: Rgb, alpha: f32, bold: bool, italic: bool) -> Self {
        let traits = (u8::from(bold) * Self::DOUBLE_STROKE) | (u8::from(italic) * Self::SHEAR);
        Self { ink: (ink, alpha), traits }
    }

    fn bold(self) -> bool {
        self.traits & Self::DOUBLE_STROKE != 0
    }

    fn italic(self) -> bool {
        self.traits & Self::SHEAR != 0
    }
}

fn match_spelling(source: &str, glyphs: &[(u32, f32, f32)], reverse: &HashMap<u32, char>) -> Vec<Range<usize>> {
    // Keep scalar indices only when glyph and text counts disagree. A
    // malformed or decorative run can repeatedly look for a character far
    // ahead of the current glyph. Index large lookahead windows once.
    let letters = source.char_indices().collect::<Vec<_>>();
    let mut occurrences = None;
    let byte = |at: usize| letters.get(at).map_or(source.len(), |&(index, _)| index);
    let mut ranges: Vec<Range<usize>> = Vec::with_capacity(glyphs.len());
    let mut start = 0;
    for (slot, &(id, _, _)) in glyphs.iter().enumerate() {
        let available = letters.len() - start;
        let remaining = glyphs.len() - slot;
        if available == 0 {
            ranges.push(ranges.last().cloned().unwrap_or(0..source.len()));
            continue;
        }
        if remaining == 1 {
            ranges.push(byte(start)..source.len());
            break;
        }
        let same = reverse.get(&id) == Some(&letters[start].1);
        if remaining > available && !same && slot != 0 {
            ranges.push(ranges.last().cloned().unwrap_or(byte(start)..byte(start + 1)));
            continue;
        }

        let next_slot = if !same && available > remaining {
            let bound = letters.len() - (remaining - 1);
            match reverse.get(&glyphs[slot + 1].0) {
                None => bound,
                Some(&next) => {
                    let after = start + 1;
                    const DIRECT_WINDOW: usize = 32;
                    if occurrences.is_none() && bound - start <= DIRECT_WINDOW {
                        (after..=bound).find(|&index| letters[index].1 == next).unwrap_or(after)
                    } else {
                        let locations = occurrences.get_or_insert_with(|| {
                            let mut by_character: Vec<_> = letters.iter().enumerate().map(|(index, &(_, ch))| (ch, index)).collect();
                            by_character.sort_unstable();
                            by_character
                        });
                        let candidate = locations.partition_point(|&(ch, index)| (ch, index) < (next, after));
                        locations.get(candidate).filter(|&&(ch, index)| ch == next && index <= bound).map_or(after, |&(_, index)| index)
                    }
                }
            }
        } else {
            start + 1
        };
        ranges.push(byte(start)..byte(next_slot));
        start = next_slot;
    }
    ranges
}

#[cfg(test)]
#[test]
fn fallback_clusters_bound_lookahead_and_keep_utf8_ranges() {
    let cmap = HashMap::from([(1, 'x'), (2, 'Ω')]);
    let prefix = "α".repeat(128);
    let glyphs = [(1, 0.0, 0.0), (2, 1.0, 0.0)];
    let text = format!("{prefix}Ω!");
    assert_eq!(match_spelling(&text, &glyphs, &cmap), [0..prefix.len(), prefix.len()..text.len()]);
    let text = format!("{prefix}?");
    assert_eq!(match_spelling(&text, &glyphs, &cmap), [0..2, 2..text.len()]);
    let glyphs = [(1, 0.0, 0.0), (1, 1.0, 0.0), (2, 2.0, 0.0)];
    assert_eq!(match_spelling("xΩ", &glyphs, &cmap), [0..1, 0..1, 1..3]);
}

impl Exporter<'_> {
    /// Use the font's reverse cmap when layout has no source cluster indices.
    fn map_text<'a>(&mut self, face: &FaceRef, glyphs: &[(u32, f32, f32)], source: &'a str) -> (Cow<'a, str>, Vec<Range<usize>>) {
        if !source.is_empty() && source.chars().count() == glyphs.len() {
            return (Cow::Borrowed(source), source.char_indices().map(|(at, ch)| at..at + ch.len_utf8()).collect());
        }
        let cmap = self.cmap(face);
        if !source.is_empty() {
            return (Cow::Borrowed(source), match_spelling(source, glyphs, &cmap));
        }
        let mut ranges = Vec::with_capacity(glyphs.len());
        let mut generated = String::with_capacity(glyphs.len());
        for &(id, _, _) in glyphs {
            let start = generated.len();
            generated.push(cmap.get(&id).copied().unwrap_or(' '));
            ranges.push(start..generated.len());
        }
        (Cow::Owned(generated), ranges)
    }

    /// Draw a positioned font run and preserve the source text where a script
    /// needs special ordering or a replacement for its visual representation.
    pub(super) fn glyphs(
        &mut self,
        canvas: &mut Surface,
        (face, size): (&FaceRef, f32),
        positions: &[(u32, f32, f32)],
        style: GlyphPaint,
        (source, mapped): (&str, &[Range<usize>]),
        paragraph: Option<usize>,
    ) {
        let Some(&(_, _, first_y)) = positions.first() else { return };
        if !size.is_finite() || size <= 0.0 || size > 5_000.0 || positions.iter().any(|&(_, x, y)| !ok(x) || !ok(y)) {
            return;
        }
        let font = self.font(face);
        if font.is_none() && !self.outlined.contains(&face.id()) {
            log::warn!("Cannot embed font {} {} in the PDF", face.family, face.style);
            return;
        }
        let paragraph = paragraph.filter(|_| self.opts.tagged_output());
        if style.italic() {
            let vertical = baseline(positions).unwrap_or(first_y);
            const LEAN: f32 = 0.21;
            canvas.push_transform(&Transform::from_row(1.0, 0.0, -LEAN, 1.0, vertical * LEAN, 0.0));
        }
        let ink = fill(style.ink.0, style.ink.1);
        let weight = style.bold().then(|| Stroke { width: size * 0.03, paint: ink.paint.clone(), opacity: ink.opacity, ..Stroke::default() });
        canvas.set_fill(Some(ink));
        canvas.set_stroke(weight);
        match font {
            Some(font) => self.render_text(canvas, font, face, size, positions, source, mapped, paragraph),
            None => {
                if let Some(outline) = glyph_outlines(face, size, positions) {
                    if let Some(entry) = paragraph {
                        self.tagged(canvas, Role::Para(entry), None, |_, canvas| canvas.draw_path(&outline));
                    } else {
                        canvas.draw_path(&outline);
                    }
                } else if let Some(entry) = paragraph {
                    self.tagged(canvas, Role::Para(entry), None, |_, _| {});
                }
            }
        }
        canvas.set_fill(None);
        canvas.set_stroke(None);
        if style.italic() {
            canvas.pop();
        }
    }

    #[allow(clippy::too_many_arguments, reason = "Each input is borrowed from the current layout run")]
    fn render_text(
        &mut self,
        canvas: &mut Surface,
        font: super::Font,
        face: &FaceRef,
        size: f32,
        positions: &[(u32, f32, f32)],
        source: &str,
        mapped: &[Range<usize>],
        paragraph: Option<usize>,
    ) {
        let can_use_mapping = mapped.len() == positions.len() && mapped.iter().all(|r| source.get(r.clone()).is_some_and(|piece| !piece.is_empty()));
        let guessed;
        let mut text = source;
        let mut ranges = mapped;
        if !can_use_mapping {
            guessed = self.map_text(face, positions, source);
            text = guessed.0.as_ref();
            ranges = &guessed.1;
        }

        let mut direction = Direction::default();
        for ch in text.chars() {
            direction.word |= ch.is_alphanumeric();
            direction.right_to_left |= skaf_docs_fonts::is_rtl(ch);
            direction.split_vowels |= matches!(ch, '\u{0E00}'..='\u{0EFF}');
        }
        let bidi = (direction.right_to_left || !direction.word) && !left_to_right(positions);
        let split = direction.split_vowels && ranges.windows(2).any(|pair| pair[0] == pair[1]);
        let mut visual = None;
        let mut replacements = &[][..];
        let rewritten;
        if bidi || split {
            rewritten = split_clusters_with_actual(text, positions, ranges, &self.cmap(face), paragraph.is_some());
            let (display, resolved, marks) = &rewritten;
            if bidi {
                visual = Some(visual_order(text, positions, ranges, resolved));
            } else if !direction.right_to_left {
                let mut slots: Vec<usize> = (0..positions.len()).collect();
                slots.sort_by_key(|&slot| resolved.get(slot).map_or(usize::MAX, |range| range.start));
                visual = Some(slots);
            }
            text = display.as_ref();
            ranges = resolved.as_slice();
            replacements = marks.as_slice();
        }

        let total = positions.len();
        let run = GlyphRun { positions, ranges, visual: visual.as_deref(), text, face, size };
        if let Some(entry) = paragraph {
            for (piece, replacement) in text_segments(total, |index| run.source(index), replacements) {
                let tag = ContentTag::Span(SpanTag::empty().with_actual_text(replacement));
                let content = canvas.start_tagged(tag);
                run.emit(canvas, &font, piece);
                canvas.end_tagged();
                if let Some(paragraph) = self.tags.get_mut(entry) {
                    paragraph.children.push(Node::Leaf(content));
                }
            }
        } else {
            run.emit(canvas, &font, 0..total);
        }
    }

    pub(super) fn link_rect(
        &mut self,
        face: &FaceRef,
        size: f32,
        glyphs: &[(u32, f32, f32)],
        target: &str,
        frame: Option<TextFrame<'_>>,
        scale: f32,
    ) {
        let Some(&(_, _, baseline)) = glyphs.first() else { return };
        let metrics = face.unscaled_metrics();
        let mut left = f32::INFINITY;
        let mut right = f32::NEG_INFINITY;
        for &(index, x, _) in glyphs {
            let width = metrics.advance(index) as f32 * size / face.upem.max(1.0) as f32;
            let end = x + width * scale;
            if !ok(x) || !ok(end) {
                return;
            }
            left = left.min(x);
            right = right.max(end);
        }

        let top = baseline - size * 0.85;
        let bottom = baseline + size * 0.25;
        if ![left, top, right, bottom].into_iter().all(ok) || left >= right || top >= bottom {
            return;
        }
        let ([left, top, right, bottom], quad) = if let Some(frame) = frame {
            let [x0, y0, x1, y1] = [left, top, right, bottom].map(f64::from);
            let Some((rect, quad)) = frame.project_link(kurbo::Rect::new(x0, y0, x1, y1)) else { return };
            let extents = [rect.x0, rect.y0, rect.x1, rect.y1].map(|point| point as f32);
            let [left, top, right, bottom] = extents;
            if !extents.into_iter().all(ok) || left >= right || top >= bottom {
                return;
            }
            (extents, quad)
        } else {
            ([left, top, right, bottom], None)
        };
        if !self.can_link(target) {
            return;
        }

        // One paragraph's link can absorb the next piece only while nothing
        // has been read since the existing link group's last marked content.
        let can_continue = self.links.last().is_some_and(|previous| {
            let group_is_last = match previous.tag {
                None => true,
                Some((group, child)) => self.tags.get(group).is_some_and(|entry| entry.children.len() == child.saturating_add(1)),
            };
            let [_, y0, x1, _] = previous.bounds;
            let nearby = if frame.is_none() {
                previous.merge == LinkMerge::Horizontal && (y0 - top).abs() < 0.5 && left - x1 < size
            } else {
                previous.merge == LinkMerge::Turned
                    && previous.quad.is_none()
                    && quad.is_none()
                    && turned_neighbours(previous.bounds, [left, top, right, bottom], size)
            };
            previous.at == self.at && previous.target == target && group_is_last && nearby
        });
        if can_continue && let Some(previous) = self.links.last_mut() {
            let [x0, y0, x1, y1] = &mut previous.bounds;
            *x0 = x0.min(left);
            *x1 = x1.max(right);
            if frame.is_some() {
                *y0 = y0.min(top);
                *y1 = y1.max(bottom);
            }
            self.last_link = self.links.len().checked_sub(1);
            return;
        }
        let index = self.links.len();
        if index < 10_000 {
            self.links.push(super::LinkRect {
                bounds: [left, top, right, bottom],
                quad,
                target: target.to_owned(),
                merge: if frame.is_some() { LinkMerge::Turned } else { LinkMerge::Horizontal },
                tag: None,
                at: self.at,
            });
            self.last_link = Some(index);
        }
    }

    /// Reuse the graphics layout of a metafile text record and preserve
    /// character positioning across changes in font.
    pub(crate) fn vector_text(&mut self, canvas: &mut Surface, record: &skaf_docs_metafile::Text, location: kurbo::Affine) {
        let shaped = skaf_docs_layout::metafile_text_run(record);
        let Some(placement) = shaped.layout(record) else { return };
        let [a, b, c, d, e, f] = location.as_coeffs().map(|coefficient| coefficient as f32);
        let size = placement.vertical.em as f32;
        if ![a, b, c, d, e, f, size].into_iter().all(f32::is_finite) || size <= 0.0 {
            return;
        }
        let mut spans = Vec::with_capacity(shaped.spans.len());
        for span in &shaped.spans {
            let font = self.font(&span.face);
            let outline = self.outlined.contains(&span.face.id());
            spans.push((span, font, outline));
        }
        if spans.iter().all(|(_, face, outline)| face.is_none() && !outline) {
            return;
        }
        let transform = Transform::from_row(a, b, c, d, e, f);
        canvas.push_transform(&transform);
        canvas.set_stroke(None);
        let fill_record = |rgba| {
            let (paint, opacity) = paint_of(rgba);
            Fill { paint: paint.into(), opacity, rule: FillRule::NonZero }
        };
        if let Some(background) = record.background {
            let [left, top, right, bottom] = placement.cell.map(|point| point as f32);
            if let Some(cell) = rect_path(&Rect::new(left, top, right - left, bottom - top)) {
                canvas.set_fill(Some(fill_record(background)));
                canvas.draw_path(&cell);
            }
        }
        canvas.set_fill(Some(fill_record(record.color)));

        let clusters = shaped.glyphs().map(|(_, item)| item.cluster).collect::<Vec<_>>();
        let ends = cluster_ends(&clusters, record.text.len());
        let mut first = 0usize;
        for (span, font, outline) in spans {
            let range = first..first.saturating_add(span.glyphs.len());
            first = range.end;
            let Some(positions) = placement.positions.get(range.clone()) else { continue };
            if let Some(font) = font {
                let units_per_em = span.face.upem.max(1.0) as f32;
                let x = positions.first().map_or(0.0, |origin| origin.0) as f32;
                let baseline = placement.vertical.baseline as f32;
                let commands: Vec<_> = span
                    .glyphs
                    .iter()
                    .zip(positions)
                    .enumerate()
                    .map(|(index, (glyph, &(x, y)))| {
                        let record_index = range.start + index;
                        let advance = placement
                            .positions
                            .get(record_index + 1)
                            .map_or_else(|| glyph.x_advance as f32 / units_per_em, |next| ((next.0 - x) / placement.vertical.em) as f32);
                        let baseline_shift = ((placement.vertical.baseline - y) / placement.vertical.em) as f32;
                        let end = ends.get(record_index).copied().unwrap_or(record.text.len());
                        let from = glyph.cluster.min(end);
                        let source = if record.text.get(from..end).is_some() { from..end } else { 0..0 };
                        KrillaGlyph::new(glyph_id(glyph.gid), advance, 0.0, baseline_shift, 0.0, source, None)
                    })
                    .collect();
                canvas.draw_glyphs(Point::from_xy(x, baseline), &commands, font, &record.text, size, false);
            } else if outline {
                let outlines = span.glyphs.iter().zip(positions).map(|(item, &(x, y))| (item.gid, x as f32, y as f32)).collect::<Vec<_>>();
                if let Some(path) = glyph_outlines(&span.face, size, &outlines) {
                    canvas.draw_path(&path);
                }
            }
        }
        canvas.set_fill(None);
        canvas.pop();
    }
}

fn turned_neighbours(before: [f32; 4], after: [f32; 4], size: f32) -> bool {
    [0usize, 1].into_iter().any(|along| {
        let cross = 1 - along;
        let cross_edges_match = [cross, cross + 2].into_iter().all(|edge| (before[edge] - after[edge]).abs() < 0.5);
        let gap = before[along].max(after[along]) - before[along + 2].min(after[along + 2]);
        cross_edges_match && gap < size
    })
}

#[derive(Default)]
struct Direction {
    word: bool,
    right_to_left: bool,
    split_vowels: bool,
}

struct GlyphRun<'a> {
    positions: &'a [(u32, f32, f32)],
    ranges: &'a [Range<usize>],
    visual: Option<&'a [usize]>,
    text: &'a str,
    face: &'a FaceRef,
    size: f32,
}

impl GlyphRun<'_> {
    fn logical_slot(&self, slot: usize) -> usize {
        self.visual.and_then(|slots| slots.get(slot)).copied().unwrap_or(slot)
    }

    fn source(&self, slot: usize) -> Option<Range<usize>> {
        self.ranges.get(self.logical_slot(slot)).cloned()
    }

    fn position(&self, slot: usize) -> Option<(u32, f32, f32)> {
        self.positions.get(self.logical_slot(slot)).copied()
    }

    fn emit(&self, canvas: &mut Surface, font: &super::Font, slots: Range<usize>) {
        let Some((_, start_x, start_y)) = self.position(slots.start) else { return };
        let Some(last) = slots.end.checked_sub(1).filter(|&last| last >= slots.start) else { return };
        let font_units = self.face.upem.max(1.0) as f32;
        let mut commands = Vec::with_capacity(slots.len());
        for slot in slots {
            let Some((id, x, y)) = self.position(slot) else { return };
            let Some(bytes) = self.source(slot) else { return };
            let advance = if slot < last {
                self.position(slot + 1).map_or(0.0, |(_, after_x, _)| (after_x - x) / self.size)
            } else {
                self.face.advance(id) as f32 / font_units
            };
            let offset = (start_y - y) / self.size;
            if !advance.is_finite() || !offset.is_finite() {
                return;
            }
            commands.push(KrillaGlyph::new(glyph_id(id), advance, 0.0, offset, 0.0, bytes, None));
        }
        canvas.draw_glyphs(Point::from_xy(start_x, start_y), &commands, font.clone(), self.text, self.size, false);
    }
}

/// Replacement spans come in byte order from the mapper. If a visual run
/// revisits a span, only the first group receives its replacement string.
fn text_segments<'a>(
    count: usize,
    range: impl Fn(usize) -> Option<Range<usize>>,
    marks: &[(Range<usize>, &'a str)],
) -> impl Iterator<Item = (Range<usize>, Option<&'a str>)> {
    let locate = move |slot| {
        let glyph = range(slot)?;
        let index = marks.partition_point(|(bytes, _)| bytes.end < glyph.end);
        let (bytes, _) = marks.get(index)?;
        (bytes.start <= glyph.start).then_some(index)
    };
    let mut remaining = 0..count;
    let mut used = vec![false; marks.len()];
    std::iter::from_fn(move || {
        let first = remaining.next()?;
        if marks.is_empty() {
            let end = remaining.end;
            remaining.start = end;
            return Some((first..end, None));
        }
        let id = locate(first).filter(|&index| !used[index]);
        while !remaining.is_empty() && locate(remaining.start).filter(|&index| !used[index]) == id {
            remaining.next();
        }
        let replacement = id.map(|index| {
            used[index] = true;
            marks[index].1
        });
        Some((first..remaining.start, replacement))
    })
}
