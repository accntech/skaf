//! Resolve and position text embedded in Windows metafile drawings.
use skaf_docs_fonts::{FaceRef, FontDb, ShapedGlyph, shape, word};
use skaf_docs_metafile::{HAlign, SYMBOL_CHARSET, Text, VAlign};
use skaf_docs_model::symbol_fonts;
use std::collections::HashMap;

pub struct MetafileTextSpan {
    pub face: FaceRef,
    /// Byte clusters address the complete text record.
    pub glyphs: Vec<ShapedGlyph>,
}
pub struct MetafileTextRun {
    /// The primary face supplies line metrics even after splitting a run.
    pub face: FaceRef,
    pub spans: Vec<MetafileTextSpan>,
}
pub struct MetafileTextLayout<P = Vec<(f64, f64)>> {
    pub vertical: TextMetrics,
    /// Local origins, in painting order.
    pub positions: P,
    /// Extents of the background cell including backtracking advances.
    pub cell: [f64; 4],
}

pub struct TextMetrics {
    pub em: f64,
    pub baseline: f64,
}

impl<P: AsRef<[(f64, f64)]>> MetafileTextLayout<P> {
    pub fn positions(&self) -> impl Iterator<Item = (f64, f64)> + '_ {
        self.positions.as_ref().iter().copied()
    }
}

fn units(value: f64) -> f64 {
    if value.is_finite() && value > 0. { value } else { 1000. }
}

impl MetafileTextRun {
    pub fn glyphs(&self) -> impl Iterator<Item = (FaceRef, &ShapedGlyph)> {
        self.spans.iter().flat_map(|part| part.glyphs.iter().map(|g| (part.face.clone(), g)))
    }

    pub fn layout(&self, record: &Text) -> Option<MetafileTextLayout> {
        let reference = units(self.face.upem);
        let positions = self.spans.iter().flat_map(|part| {
            let ratio = reference / part.face.upem.max(1.);
            part.glyphs
                .iter()
                .map(move |g| (g.cluster, f64::from(g.x_advance) * ratio, f64::from(g.offset[0]) * ratio, f64::from(g.offset[1]) * ratio))
        });
        place(record, reference, self.face.ascent, self.face.descent, positions)
    }
}

fn private(ch: char) -> bool {
    matches!(u32::from(ch),0xe000..=0xf8ff|0xf0000..=0x10ffff)
}
/// Emit a segment in one face. Unassigned private codes explicitly use
/// glyph zero, so a fallback font cannot show an unrelated private symbol.
fn segment(input: &str, from: usize, to: usize, face: FaceRef, map: impl Fn(char) -> Option<char>) -> MetafileTextSpan {
    let mut glyphs = Vec::new();
    let append = |start: usize, end: usize, out: &mut Vec<ShapedGlyph>| {
        if start == end {
            return;
        }
        let shape = shape(&face, &input[start..end], &[], |ch| map(ch).unwrap_or(ch));
        out.extend(shape.into_iter().map(|mut g| {
            g.cluster += start;
            g
        }));
    };
    let mut cursor = from;
    for (offset, ch) in input[from..to].char_indices() {
        if map(ch).is_some() {
            continue;
        }
        let index = from + offset;
        append(cursor, index, &mut glyphs);
        glyphs.push(ShapedGlyph::at_pen(0, index, face.advance(0).round() as i32));
        cursor = index + ch.len_utf8();
    }
    append(cursor, to, &mut glyphs);
    MetafileTextSpan { face, glyphs }
}

pub fn metafile_text_run(record: &Text) -> MetafileTextRun {
    let font = &record.font;
    let name = font.family_or("Arial");
    let bold = font.is_bold();
    let selection = word::resolve(name, bold, font.decoration.italic());
    let primary = selection.face;
    let text = record.text.as_str();
    let simple =
        |font: &FaceRef, shaped| MetafileTextRun { face: font.clone(), spans: vec![MetafileTextSpan { face: font.clone(), glyphs: shaped }] };
    if !symbol_fonts::is_symbol_font(name) || (font.charset != SYMBOL_CHARSET && !text.chars().any(|c| ('\u{f020}'..='\u{f0ff}').contains(&c))) {
        return simple(&primary, shape(&primary, text, &[], std::convert::identity));
    }
    let decoded = |ch| symbol_fonts::symbol_char(name, ch).unwrap_or(ch);
    let direct = |ch| !selection.substituted && primary.covers(ch);
    let native = |ch| {
        if direct(ch) {
            return Some(ch);
        }
        let mapped = decoded(ch);
        (!private(mapped)).then_some(mapped)
    };
    let alternate = |ch| {
        let mapped = decoded(ch);
        (!private(mapped)).then_some(mapped)
    };
    if text.chars().all(|ch| native(ch).is_some_and(|glyph| primary.covers(glyph))) {
        return simple(&primary, shape(&primary, text, &[], |ch| native(ch).unwrap_or(ch)));
    }

    let database = FontDb::global();
    let substitute = |sample: &[char]| database.fallback_for_run(sample, primary.id(), bold, font.decoration.italic()).map(|font| FaceRef::of(&font));
    // Keep any symbol codes provided by the requested face. Otherwise
    // prefer a single substitute covering the entire translated record.
    if !text.chars().any(|ch| direct(ch) && (private(ch) || symbol_fonts::symbol_char(name, ch).is_some())) {
        let sample: Vec<_> = text.chars().filter_map(alternate).collect();
        let replacement = if sample.is_empty() {
            None
        } else if sample.iter().all(|ch| primary.covers(*ch)) {
            Some(primary.clone())
        } else {
            substitute(&sample)
        };
        if let Some(face) = replacement {
            let all = segment(text, 0, text.len(), face.clone(), alternate);
            return MetafileTextRun { face, spans: vec![all] };
        }
    }

    let mut fonts = HashMap::new();
    let mut spans = Vec::new();
    let mut first = 0;
    let build = |a, b, font: &FaceRef| segment(text, a, b, font.clone(), |ch| if font.id() == primary.id() { native(ch) } else { alternate(ch) });
    // Keep references independent of the map as entries are added.
    let mut chosen = primary.clone();
    for (byte, ch) in text.char_indices() {
        let selected = if let Some(letter) = native(ch)
            && !primary.covers(letter)
        {
            fonts.entry(letter).or_insert_with(|| substitute(&[letter]).unwrap_or_else(|| primary.clone()))
        } else {
            &primary
        };
        if selected.id() != chosen.id() {
            if first < byte {
                spans.push(build(first, byte, &chosen));
            }
            first = byte;
            chosen = selected.clone();
        }
    }
    spans.push(build(first, text.len(), &chosen));
    MetafileTextRun { face: primary, spans }
}

type Placement = (usize, f64, f64, f64);

pub fn layout_metafile_text(record: &Text, upem: f64, ascent: f64, descent: f64, glyphs: &[Placement]) -> Option<MetafileTextLayout> {
    place(record, units(upem), ascent, descent, glyphs.iter().copied())
}

fn place(record: &Text, units: f64, above: f64, below: f64, positions: impl Iterator<Item = Placement>) -> Option<MetafileTextLayout> {
    let height = f64::from(record.font.metrics[0]);
    let cell_height = if height == 0. { 16. } else { height };
    // A positive height measures the line cell. A negative height measures the em.
    let body = above + below;
    let em = if cell_height > 0. && body.is_finite() && body > 0. { cell_height * units / body } else { cell_height.abs() };
    if !em.is_finite() || em <= 0. {
        return None;
    }
    let scale = em / units;
    let baseline = match record.v_align {
        VAlign::Baseline => 0.,
        VAlign::Bottom => -below * scale,
        VAlign::Top => above * scale,
    };
    // GDI supplies per-character offsets only for some records. With
    // ordinary advances the pen needs no index and no character array.
    let explicit = !record.dx.is_empty() && record.dx.len() == record.text.chars().count();
    let mut anchors = Vec::new();
    let (mut low, mut high, mut width) = (0f64, 0f64, 0f64);
    let mut advance = |dx: f64| {
        width += dx;
        low = low.min(width);
        high = high.max(width);
        width
    };
    if explicit {
        anchors.reserve(record.dx.len());
        let mut location = 0.;
        for ((byte, _), dx) in record.text.char_indices().zip(&record.dx) {
            anchors.push((byte, location));
            location = advance(f64::from(*dx));
        }
    }
    let mut glyphs = Vec::new();
    glyphs.try_reserve_exact(positions.size_hint().0).ok()?;
    let mut cursor = 0.;
    let mut prior = None;
    for (byte, step, offset, rise) in positions {
        if explicit {
            // Shaped clusters usually arrive in logical order. Check the active
            // interval before looking up a position for a new cluster.
            let index = prior
                .filter(|&i: &usize| anchors[i].0 <= byte && anchors.get(i + 1).is_none_or(|next| byte < next.0))
                .unwrap_or_else(|| anchors.partition_point(|(at, _)| *at <= byte).saturating_sub(1));
            if prior != Some(index) {
                cursor = anchors.get(index)?.1;
                prior = Some(index);
            }
        }
        glyphs.push((cursor + offset * scale, baseline - rise * scale));
        if explicit {
            cursor += step * scale;
        } else {
            cursor = advance(step * scale);
        }
    }
    let left = match record.h_align {
        HAlign::Center => -width / 2.,
        HAlign::Left => 0.,
        HAlign::Right => -width,
    };
    if left != 0. {
        for (x, _) in &mut glyphs {
            *x += left;
        }
    }
    let cell = [low + left, baseline - above * scale, high + left, baseline + below * scale];
    Some(MetafileTextLayout { vertical: TextMetrics { em, baseline }, positions: glyphs, cell })
}
