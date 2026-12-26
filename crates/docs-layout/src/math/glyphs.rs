//! Equation text, script scaling and OpenType extensible symbols.
use super::{
    C, Construction, Ctx, FaceRef, FontDb, MItem, MathTable, Rgb,
    bx::{Bx, St},
    glyph_bounds,
    state::fallback,
};
use skaf_docs_fonts::math::GlyphPart;

pub(super) struct TextAtom<'a> {
    /// Source location of the first character within the math tree.
    pub(super) path: &'a [(usize, usize)],
    pub(super) k0: usize,
    pub(super) text: &'a str,
    pub(super) face: FaceRef,
    pub(super) color: Rgb,
    pub(super) size: f32,
    pub(super) synth: (bool, bool),
    pub(super) level: u8,
}

fn percentage(value: Option<f32>, minimum: f32, default: f32) -> f32 {
    value.filter(|n| (minimum..=100.).contains(n)).unwrap_or(default) / 100.
}

impl Ctx {
    pub(super) fn scale(&self, depth: u8) -> f32 {
        match depth {
            0 => 1.,
            1 => percentage(self.t.as_ref().map(|m| m.script_percent), 30., 70.),
            _ => percentage(self.t.as_ref().map(|m| m.script_script_percent), 20., 50.),
        }
    }
    pub(super) fn em(&self, style: St) -> f32 {
        self.base * self.scale(style.level())
    }
    pub(super) fn size(&self, style: St) -> f32 {
        self.em(style)
    }
    pub(super) fn axis(&self, style: St) -> f32 {
        let scale = self.em(style);
        self.constant_at(C::AxisHeight, scale)
    }
    pub(super) fn k(&self, key: C, style: St) -> f32 {
        self.constant_at(key, self.em(style))
    }
    fn constant_at(&self, key: C, em: f32) -> f32 {
        match self.t.as_ref() {
            Some(font) => font.get(key) * em / self.upem,
            None => fallback(key) * em,
        }
    }

    pub(super) fn text_atom(&self, atom: TextAtom<'_>) -> Bx {
        self.shape_atom::<true>(atom)
    }

    pub(super) fn char_glyphs(&self, ch: char, size: f32, depth: u8) -> Bx {
        let mut bytes = [0; 4];
        let replacement = (!self.face.covers(ch)).then(|| FontDb::global().fallback_for(ch, self.face.id())).flatten();
        let selected = replacement.map_or_else(|| self.face.clone(), |candidate| FaceRef::of(&candidate));
        self.glyphs(selected, ch.encode_utf8(&mut bytes), size, depth, self.color, (false, false))
    }

    pub(super) fn glyphs(&self, face: FaceRef, text: &str, size: f32, level: u8, color: Rgb, synth: (bool, bool)) -> Bx {
        self.shape_atom::<false>(TextAtom { face, text, size, level, color, synth, path: &[], k0: 0 })
    }

    // Operators and decorations need no caret positions. For editable text,
    // emit slots directly at cluster boundaries instead of carrying a second
    // vector of advances in every box in the equation.
    fn shape_atom<const CARETS: bool>(&self, atom: TextAtom<'_>) -> Bx {
        let TextAtom { face, text, size, level, color, synth, path, k0 } = atom;
        let feature = (level != 0).then(|| skaf_docs_fonts::feature_value(b"ssty", u32::from(level)));
        let shaped = skaf_docs_fonts::shape(&face, text, feature.as_slice(), std::convert::identity);
        let unit = size / face.upem.max(1.) as f32;
        let mut result = Bx::default();
        let mut placement = Vec::with_capacity(shaped.len());
        let mut boundaries = text.char_indices().map(|(byte, _)| byte).peekable();
        let mut center = None;
        // A glyph cluster may start several scalar positions after its
        // predecessor. Map every intervening caret to the same advance.
        if CARETS {
            result.slots.reserve(shaped.len().min(text.len()).saturating_add(1));
        }
        for glyph in &shaped {
            crate::work::steps(1);
            while CARETS && boundaries.next_if(|at| *at <= glyph.cluster).is_some() {
                result.slot(path, k0.saturating_add(result.slots.len()), result.w);
            }
            let baseline = glyph.offset[1] as f32 * unit;
            let x = result.w + glyph.offset[0] as f32 * unit;
            placement.push((glyph.gid, x, baseline));
            if let Some((left, low, right, high)) = glyph_bounds(&face, glyph.gid) {
                center = Some((left + right) * 0.5 * unit);
                result.a = result.a.max(high * unit + baseline);
                result.d = result.d.max(-low * unit - baseline);
            }
            result.w += glyph.x_advance as f32 * unit;
        }
        if CARETS {
            // The final insertion point also exists for an empty run.
            for _ in 0..=boundaries.count() {
                result.slot(path, k0.saturating_add(result.slots.len()), result.w);
            }
        }
        let Some(last) = shaped.last() else { return result };
        let table = self.t.as_deref().filter(|_| face.id() == self.face.id());
        if let Some(value) = table.and_then(|math| math.italics.get(&last.gid)) {
            result.ic = value * unit;
        }
        if shaped.len() == 1 {
            let attachment = table.and_then(|math| math.top_accent.get(&last.gid)).map(|n| n * unit).or(center).unwrap_or(result.w / 2.);
            result.attachment = Some(attachment);
        }
        result.items.push(MItem::Glyphs {
            face,
            glyphs: placement,
            text: text.into(),
            ranges: crate::missing::cluster_ranges(text, &shaped),
            color,
            size,
            synth_bold: synth.0,
            synth_italic: synth.1,
        });
        result
    }

    pub(super) fn op_glyph(&self, original: &Bx, ch: char, style: St) -> Option<Bx> {
        original.items.iter().find_map(|item| {
            let MItem::Glyphs { face, size, synth_bold, synth_italic, color, .. } = item else { return None };
            let selected = if face.covers(ch) { face } else { &self.face };
            let mut bytes = [0; 4];
            let text = ch.encode_utf8(&mut bytes);
            let replacement = self.glyphs(selected.clone(), text, *size, style.level(), *color, (*synth_bold, *synth_italic));
            Some(replacement.cls(original.edges().0))
        })
    }

    fn symbol(&self, size: f32, color: Rgb, glyphs: Vec<(u32, f32, f32)>) -> MItem {
        MItem::Glyphs {
            face: self.face.clone(),
            glyphs,
            text: String::new(),
            ranges: Vec::new(),
            size,
            color,
            synth_italic: false,
            synth_bold: false,
        }
    }
    pub(super) fn glyph_id(&self, id: u32, size: f32, color: Rgb) -> Bx {
        let unit = size / self.face.upem.max(1.) as f32;
        let (_, low, _, high) = glyph_bounds(&self.face, id).unwrap_or_default();
        let correction = self.t.as_ref().and_then(|m| m.italics.get(&id)).copied().unwrap_or_default();
        Bx {
            w: self.face.advance(id) as f32 * unit,
            a: high * unit,
            d: -low * unit,
            ic: correction * unit,
            items: vec![self.symbol(size, color, vec![(id, 0., 0.)])],
            ..Bx::default()
        }
    }

    pub(super) fn delimiter(&self, ch: char, above: f32, below: f32, style: St, grow: bool, exact: bool) -> Bx {
        let em = self.em(style);
        let mut natural = self.char_glyphs(ch, em, 0);
        natural.attachment = None;
        if !grow {
            return natural;
        }
        let (center, height) = if exact {
            ((above - below) / 2., above + below)
        } else {
            let axis = self.axis(style);
            (axis, 2. * (above - axis).max(below + axis))
        };
        let id = self.face.glyph_for(ch);
        if id == 0 || height - em * 0.02 <= natural.a + natural.d {
            return natural;
        }
        let Some(tall) = self.stretch_v(id, height, em) else { return natural };
        let shift = center - (tall.a - tall.d) * 0.5;
        let mut result = Bx { w: tall.w, ..Bx::default() };
        result.put(tall, 0., shift);
        result
    }

    pub(super) fn stretch_h(&self, id: u32, width: f32, size: f32) -> Option<Bx> {
        self.extensible(id, size, width, Axis::Horizontal)
    }
    pub(super) fn stretch_v(&self, id: u32, height: f32, size: f32) -> Option<Bx> {
        self.extensible(id, size, height, Axis::Vertical)
    }

    fn extensible(&self, id: u32, em: f32, length: f32, axis: Axis) -> Option<Bx> {
        let math = self.t.as_deref()?;
        let construction = axis.recipe(math, id)?;
        let scale = em / self.upem;
        let goal = length / scale;
        if !goal.is_finite() || !scale.is_finite() || scale <= 0. {
            return None;
        }
        if let Some(variant) = construction.first_at_least(goal - 1.) {
            return Some(self.glyph_id(variant, em, self.color));
        }
        let overlap = math.min_connector_overlap;
        let Some(plan) = plan(construction.parts(), overlap, goal) else {
            return construction.final_variant().map(|gid| self.glyph_id(gid, em, self.color));
        };
        let mut parts = construction.assembly(plan.repeat).peekable();
        let mut run = Vec::with_capacity(plan.count);
        let mut result = Bx::default();
        let mut distance = 0.;
        // Stream the assembly directly into the output. Only one following
        // connector is needed to decide the overlap at each joint.
        while let Some(part) = parts.next() {
            crate::work::steps(1);
            let id = part.gid;
            let (_, bottom, _, top) = glyph_bounds(&self.face, id).unwrap_or_default();
            match axis {
                Axis::Horizontal => {
                    run.push((id, distance * scale, 0.));
                    result.d = result.d.max(-bottom * scale);
                    result.a = result.a.max(top * scale);
                }
                Axis::Vertical => {
                    run.push((id, 0., (distance - bottom) * scale));
                    result.w = result.w.max(self.face.advance(id) as f32 * scale);
                }
            }
            let shared = parts.peek().map_or(0., |next| {
                let available = part.end_connector.min(next.start_connector);
                plan.join.min(available.max(overlap))
            });
            distance += part.full_advance - shared;
        }
        match axis {
            Axis::Horizontal => result.w = distance * scale,
            Axis::Vertical => result.a = distance * scale,
        }
        result.items.push(self.symbol(em, self.color, run));
        Some(result)
    }
}

#[derive(Copy, Clone)]
enum Axis {
    Horizontal,
    Vertical,
}
impl Axis {
    fn recipe(self, math: &MathTable, id: u32) -> Option<&Construction> {
        let recipes = match self {
            Self::Vertical => &math.vert,
            Self::Horizontal => &math.horiz,
        };
        recipes.get(&id).map(AsRef::as_ref)
    }
}

// A single delimiter should never multiply a font's part list into millions
// of drawing operations. Oversized recipes fall back to a precomposed size.
const MAX_PIECES: usize = 4096;
struct Assembly {
    count: usize,
    repeat: usize,
    join: f32,
}
fn plan(parts: &[GlyphPart], overlap: f32, target: f32) -> Option<Assembly> {
    if parts.is_empty() || parts.len() > MAX_PIECES || !target.is_finite() {
        return None;
    }
    let mut counts = [0usize; 2];
    let mut lengths = [0f32; 2];
    for part in parts {
        let bucket = usize::from(part.extender);
        counts[bucket] += 1;
        lengths[bucket] += part.full_advance;
    }
    for repeat in 0..=100 {
        let count = counts[0] + counts[1] * repeat;
        if count > MAX_PIECES {
            return None;
        }
        if count == 0 {
            continue;
        }
        let joints = (count - 1) as f32;
        let span = lengths[0] + lengths[1] * repeat as f32 - overlap * joints;
        if span >= target || counts[1] == 0 || repeat == 100 {
            let join = overlap + (span - target).max(0.) / joints.max(1.);
            return Some(Assembly { count, repeat, join });
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    fn part(extender: bool) -> GlyphPart {
        GlyphPart { gid: 1, extender, full_advance: 100., start_connector: 30., end_connector: 30. }
    }
    #[test]
    fn repeated_parts_count_and_overlap_fit_the_target() {
        let recipe = [part(false), part(true), part(false)];
        let assembly = plan(&recipe, 10., 350.).unwrap();
        assert_eq!((assembly.count, assembly.repeat), (4, 2));
        assert!((assembly.join - 50. / 3.).abs() < 0.001);
        assert_eq!(plan(&recipe, 10., 190.).unwrap().repeat, 0);
    }
    #[test]
    fn untrusted_assembly_cannot_expand_without_bound() {
        let pieces = vec![part(true); MAX_PIECES];
        assert!(plan(&pieces, 10., 1_000_000.).is_none());
        assert!(plan(&pieces, 10., f32::INFINITY).is_none());
        assert!(plan(&[], 0., 32.).is_none());
        assert_eq!(plan(&[part(true)], 0., 500_000.).unwrap().count, 100);
    }
}
