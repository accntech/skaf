//! Revision colors, legacy checkbox painting and top-to-bottom text.
use std::{cell::OnceCell, collections::HashMap, ops::Range};

use super::{Document, Draw, FaceRef, Rect, Rgb, ShapeKind, Spin, Stroke, TextColor, revision_color};

#[path = "orientation.rs"]
mod orientation;

pub(crate) fn author_order<'a>(authors: impl Iterator<Item = &'a str>) -> HashMap<&'a str, u32> {
    let mut palette = HashMap::new();
    let mut next: u32 = 0;
    for name in authors {
        crate::work::steps(1);
        palette.entry(name).or_insert_with(|| {
            let slot = next;
            next = next.saturating_add(1);
            slot
        });
    }
    palette
}

// The first request resolves each revision to a palette slot. Repainting a
// revision then costs one array lookup, independent of the author's name.
pub(super) struct Authors<'a> {
    source: &'a Document,
    slots: OnceCell<Vec<u32>>,
}

impl<'a> Authors<'a> {
    pub(super) fn new(source: &'a Document) -> Self {
        let slots = OnceCell::new();
        if source.revisions.is_empty() {
            let _ = slots.set(Vec::new());
        }
        Self { source, slots }
    }

    pub(super) fn color(&self, revision: u32) -> Rgb {
        let slots = self.slots.get_or_init(|| {
            let names = self.source.revisions.iter().map(|entry| entry.author.as_str());
            let index = author_order(names.clone());
            names.map(|name| index.get(name).copied().unwrap_or_default()).collect()
        });
        revision_color(slots.get(revision as usize).copied().unwrap_or_default())
    }
}

/// Positioned text with no link, background or horizontal scaling.
pub(super) struct StandaloneText {
    pub face: FaceRef,
    pub size: f32,
    pub color: Rgb,
    pub simulation: (bool, bool),
}

impl StandaloneText {
    pub(super) fn draw(self, glyphs: Vec<(u32, f32, f32)>, text: String, ranges: Vec<Range<usize>>, alpha: f32) -> Draw {
        let Self { face, size, color, simulation: (synth_bold, synth_italic) } = self;
        Draw::Glyphs { glyphs, text, ranges, face, size, color, synth_bold, synth_italic, alpha, link: None, text_bg: None, x_scale: 1. }
    }
}

pub const CHECK_BOX_INSET: f32 = 1.16;

pub fn check_box(frame: Rect, checked: bool, color: Rgb, alpha: f32, out: &mut Vec<Draw>) {
    let gap = (frame.w.min(frame.h) * 0.25).clamp(0.0, CHECK_BOX_INSET);
    let extent = |side: f32| (side - 2. * gap).max(0.5);
    let rect = Rect::new(frame.x + gap, frame.y + gap, extent(frame.w), extent(frame.h));
    out.reserve(if checked { 3 } else { 1 });
    out.push(Draw::Shape {
        rect,
        kind: ShapeKind::Rectangle,
        stroke_width: 0.72,
        stroke: Some(color),
        fill: None,
        corner: None,
        effects: Default::default(),
        cap: Default::default(),
        dash: vec![],
    });
    if checked {
        let left = rect.x;
        let right = left + rect.w;
        for (x0, x1) in [(left, right), (right, left)] {
            out.push(Draw::Line { x0, x1, y0: rect.y, y1: rect.y + rect.h, stroke: Stroke::Solid, width: 0.48, alpha, color, text_bg: None });
        }
    }
}

pub fn text_color(color: &TextColor, background: Option<Rgb>) -> Rgb {
    match (color, background) {
        (TextColor(Some(value)), _) => *value,
        (_, Some(surface)) if surface.luma() < 100. => Rgb::WHITE,
        _ => Rgb::BLACK,
    }
}

/// UAX #50 fallback glyph orientation with the editor's symbol-font exceptions.
pub fn upright_in_vertical(c: char) -> bool {
    let code = u32::from(c);
    code >= 0x2ea && orientation::BOUNDARIES.partition_point(|&edge| edge <= code) % 2 == 1
}

fn coverage(source: &str, spans: &[Range<usize>]) -> (String, Vec<Range<usize>>) {
    // Clusters may run backwards or overlap (ligatures).
    let window = spans.iter().fold(source.len()..0, |bounds, span| bounds.start.min(span.start)..bounds.end.max(span.end));
    let Some(slice) = source.get(window.clone()) else { return Default::default() };
    let relative = spans.iter().map(|span| span.start - window.start..span.end - window.start);
    (slice.to_owned(), relative.collect())
}

/// Undo the surrounding page rotation for upright glyphs. Only runs that
/// contain one of these characters need to be broken into new commands.
pub(super) fn upright_east_asian(items: Vec<Draw>) -> Vec<Draw> {
    let mut parts = Vec::with_capacity(items.len());
    for run in items {
        let Draw::Glyphs { ranges, text, face, size, glyphs, synth_bold, synth_italic, link, color, alpha, text_bg, x_scale } = &run else {
            parts.push(run);
            continue;
        };
        if ranges.len() != glyphs.len() {
            parts.push(run);
            continue;
        }
        let vertical = ranges.iter().enumerate().filter_map(|(k, span)| {
            let ch = text.get(span.clone())?.chars().next()?;
            upright_in_vertical(ch).then_some((k, ch))
        });
        let mut upright = vertical.peekable();
        if upright.peek().is_none() {
            parts.push(run);
            continue;
        }
        let emit = |span: Range<usize>, shift: f32| {
            let (text, ranges) = coverage(text, &ranges[span.clone()]);
            let mut glyphs = glyphs[span].to_vec();
            if shift != 0.
                && let Some((_, x, y)) = glyphs.first_mut()
            {
                *x += shift;
                *y -= shift;
            }
            Draw::Glyphs {
                text,
                ranges,
                glyphs,
                face: face.clone(),
                link: link.clone(),
                size: *size,
                color: *color,
                alpha: *alpha,
                text_bg: *text_bg,
                x_scale: *x_scale,
                synth_bold: *synth_bold,
                synth_italic: *synth_italic,
            }
        };
        let em = *size;
        let mut start = 0;
        for (i, ch) in upright {
            if start < i {
                parts.push(emit(start..i, 0.));
            }
            let (id, x, baseline) = glyphs[i];
            let valid = |width: &f32| *width > 0. && *width < 2. * em;
            let punct = matches!(ch, '、' | '。' | '，' | '．');
            let spacing = glyphs.get(i + 1).map(|next| next.1 - x).filter(valid);
            let nominal = if punct || spacing.is_none() {
                let advance = face.advance(id) as f32 * em / face.upem.max(1.) as f32 * x_scale;
                if valid(&advance) { advance } else { em }
            } else {
                em
            };
            let offset = if punct { 0.5 * nominal + 0.05 * em } else { 0. };
            parts.push(Draw::Rotated {
                spin: Spin::new(-90., false, false),
                cx: x + spacing.unwrap_or(nominal) * 0.5,
                cy: baseline - em * 0.38,
                items: vec![emit(i..i + 1, offset)],
            });
            start = i + 1;
        }
        if start < glyphs.len() {
            parts.push(emit(start..glyphs.len(), 0.));
        }
    }
    parts
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn upright_ranges_are_sorted_and_apart() {
        let bounds = orientation::BOUNDARIES;
        assert!(bounds.len().is_multiple_of(2));
        assert!(bounds.windows(2).all(|pair| pair[0] < pair[1]));
        assert!(bounds.last().is_some_and(|&last| last <= 0x110000));
        assert!("★あ文한。Ａ".chars().all(upright_in_vertical));
        assert!("A©±".chars().all(|c| !upright_in_vertical(c)));
        assert!(!upright_in_vertical('\u{f020}'));
        assert!(upright_in_vertical('①'));
    }

    #[test]
    fn extraction_keeps_visual_order_and_shared_clusters() {
        assert_eq!(coverage("x一二y", &[4..7, 1..4, 1..4]), ("一二".into(), vec![3..6, 0..3, 0..3]));
        assert_eq!(coverage("文", &[1..2, 4..5]), Default::default());
    }
}
