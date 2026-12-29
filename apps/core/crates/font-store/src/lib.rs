//! Resolve typefaces and shape text into clusters measured in design units.
//! Page layout applies the point size and paragraph spacing separately.
#![forbid(unsafe_code)]
#![deny(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::unimplemented, clippy::todo, clippy::unreachable)]
#![allow(clippy::type_complexity, reason = "Font metrics and axis queries return tuples")]

pub mod color;
pub mod download;
mod fontdb;
pub mod math;
mod script;
mod ui_fallback;
pub mod word;

pub use harfrust::Feature;
use harfrust::{Buffer, Direction, ShapeOptions, ShapePlan, ShapePlanKey, ShaperFont, Tag};
pub use kurbo::BezPath;
use skrifa::{MetadataProvider, instance::Size};

pub use fontdb::{FALLBACK_FAMILY, FaceRef, FontDb, FontFace, LocalName, UnscaledMetrics, bundled, bundled_inter, system_font_dirs};
pub use fontdb::{
    FONT_FILE_EXTS, FontFormat, Installed, MAX_FONT_FILE_BYTES, UserFont, UserFontError, base_style, decode_font_file, is_font_file_name,
    legacy_family, name_language_matches, sniff,
};
pub use script::{fallback_rank, is_emoji, joins_cursively, needs_layout_tables, script_fallbacks};
pub use ui_fallback::is_cjk;

pub const DEFAULT_FAMILY: &str = "Source Serif 4";

mod pack;
pub use pack::PackagedFont;

impl PackagedFont {
    pub fn supports_script(&self, script: &str) -> bool {
        font_pack::supports_script(self.scripts, script)
    }
}
include!(concat!(env!("OUT_DIR"), "/font_pack.rs"));
// Source compatibility for existing callers that supply their own pack.
pub use FONT_PACK as CRAFT_FONTS;
pub use PackagedFont as CraftFont;

pub fn japanese_fonts() -> impl Iterator<Item = &'static PackagedFont> {
    fn japanese(entry: &&PackagedFont) -> bool {
        entry.supports_script("Jpan")
    }
    FONT_PACK.iter().filter(japanese)
}
pub fn japanese_document_fonts() -> Vec<&'static PackagedFont> {
    // Stable buckets preserve the manifest's order within a fallback tier.
    let mut groups: [Vec<_>; 4] = Default::default();
    for item in japanese_fonts() {
        let category = usize::from(!item.family.contains("Mincho")) * 2 + usize::from(item.style != "Regular");
        groups[category].push(item);
    }
    groups.into_iter().flatten().collect()
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ShapedGlyph<Cluster = usize> {
    pub gid: u32,
    /// Start byte in the source substring, even when a mapping changes UTF-8 length.
    pub cluster: Cluster,
    /// Movement to the next pen position, in font units.
    pub x_advance: i32,
    /// Signed pen adjustment in font coordinates.
    pub offset: [i32; 2],
}

impl ShapedGlyph {
    /// A glyph positioned directly at the pen, with no shaping adjustment.
    pub const fn at_pen(gid: u32, cluster: usize, x_advance: i32) -> Self {
        Self { gid, cluster, x_advance, offset: [0; 2] }
    }

    fn with_offset(self, offset: usize) -> Self {
        Self { cluster: self.cluster + offset, ..self }
    }
}

impl ShapedGlyph<u32> {
    fn from_buffer(glyph: &harfrust::GlyphInfo, delta: &harfrust::GlyphPosition) -> Self {
        Self { gid: glyph.glyph_id, cluster: glyph.cluster, x_advance: delta.x_advance, offset: [delta.x_offset, delta.y_offset] }
    }

    fn absolute(self, base: usize) -> ShapedGlyph {
        let Self { gid, cluster, x_advance, offset } = self;
        ShapedGlyph { gid, cluster: cluster as usize, x_advance, offset }.with_offset(base)
    }
}

/// Accept one four-byte tag with an optional explicit enable or disable sign.
pub fn feature(tag: &str) -> Option<Feature> {
    let (value, bytes) = match tag.as_bytes() {
        [b'-', name @ ..] => (0, name),
        [b'+', name @ ..] => (1, name),
        name => (1, name),
    };
    bytes.try_into().ok().map(|key| feature_value(key, value))
}

/// Build a feature that applies across the whole shaping input.
pub const fn feature_value(tag: &[u8; 4], value: u32) -> Feature {
    Feature { tag: Tag::new(tag), value, start: Feature::GLOBAL_START, end: Feature::GLOBAL_END }
}

/// Reports a strong right-to-left character according to Unicode bidi classes.
pub fn is_rtl(c: char) -> bool {
    c >= '\u{590}' && strong_direction(c) == Some(Direction::RightToLeft)
}

/// Whether the scalar has a strong right-to-left direction. Weak and
/// neutral characters inherit direction from the surrounding context.
pub fn strong_rtl(ch: char) -> Option<bool> {
    if ch.is_ascii() {
        return ch.is_ascii_alphabetic().then_some(false);
    }
    strong_direction(ch).map(|dir| dir == Direction::RightToLeft)
}

fn strong_direction(ch: char) -> Option<Direction> {
    // Unicode Standard Annex #9, table 4, lists the three strong classes.
    use unicode_bidi::BidiClass::{AL, L, R};
    match unicode_bidi::bidi_class(ch) {
        R | AL => Some(Direction::RightToLeft),
        L => Some(Direction::LeftToRight),
        _ => None,
    }
}

struct DirectionSpans<'a> {
    input: std::str::CharIndices<'a>,
    start: usize,
    end: Option<usize>,
    direction: Option<Direction>,
}

impl<'a> DirectionSpans<'a> {
    fn new(text: &'a str) -> Self {
        Self { input: text.char_indices(), start: 0, end: Some(text.len()), direction: None }
    }
}

impl Iterator for DirectionSpans<'_> {
    type Item = (std::ops::Range<usize>, Direction);

    fn next(&mut self) -> Option<Self::Item> {
        for (index, ch) in self.input.by_ref() {
            let Some(current) = strong_direction(ch) else { continue };
            if let Some(previous) = self.direction.replace(current)
                && previous != current
            {
                let start = std::mem::replace(&mut self.start, index);
                return Some((start..index, previous));
            }
        }
        Some((self.start..self.end.take()?, self.direction.unwrap_or(Direction::LeftToRight)))
    }
}

/// Shape spans in logical reading order, with glyph positions in font units and
/// cluster offsets in the original text. The mapping changes code points only.
pub fn shape(face: &FontFace, text: &str, features: &[Feature], map: impl Fn(char) -> char) -> Vec<ShapedGlyph> {
    if text.is_empty() {
        return Vec::new();
    }
    shape_in(face, text, features, map, ShapeContext::default())
}

/// Neighboring text that can affect shaping of a substring.
#[derive(Clone, Copy, Debug, Default)]
pub struct ShapeContext<'a>([&'a str; 2]);

impl<'a> ShapeContext<'a> {
    pub const fn new(before: &'a str, after: &'a str) -> Self {
        Self([before, after])
    }

    pub fn around(text: &'a str, span: std::ops::Range<usize>) -> Self {
        let before = text.get(..span.start).unwrap_or_default();
        let after = text.get(span.end..).unwrap_or_default();
        Self::new(before, after)
    }

    pub fn with_outer(self, outer: Self) -> Self {
        Self(std::array::from_fn(|axis| {
            let inside = self.0[axis];
            if inside.is_empty() { outer.0[axis] } else { inside }
        }))
    }

    fn for_script(self, span: &std::ops::Range<usize>, length: usize) -> Self {
        let [before, after] = self.0;
        Self::new(if span.start == 0 { before } else { "" }, if span.end == length { after } else { "" })
    }
}

pub fn shape_in(face: &FontFace, text: &str, features: &[Feature], map: impl Fn(char) -> char, around: ShapeContext<'_>) -> Vec<ShapedGlyph> {
    if text.is_ascii() || !text.chars().any(is_rtl) {
        return around.shape_single(face, features, &map, text, Direction::LeftToRight);
    }
    let mut shaping = Shaping::new(face, features, &map, text.len());
    for (span, direction) in DirectionSpans::new(text) {
        let edges = around.for_script(&span, text.len());
        shaping.span(&text[span.clone()], span.start, direction, edges, true);
    }
    shaping.glyphs
}

/// Shape one run whose direction the caller already knows.
pub fn shape_run(face: &FontFace, text: &str, features: &[Feature], map: impl Fn(char) -> char, rtl: bool) -> Vec<ShapedGlyph> {
    ShapeContext::default().shape_single(face, features, &map, text, direction(rtl))
}

/// Shape a run in its known direction. The context only affects joining at
/// the two edges. Cluster offsets refer to the run itself in logical order.
pub fn shape_run_in<F>(face: &FontFace, text: &str, features: &[Feature], map: F, rtl: bool, around: ShapeContext<'_>) -> Vec<ShapedGlyph>
where
    F: Fn(char) -> char,
{
    around.shape_single(face, features, &map, text, direction(rtl))
}

impl ShapeContext<'_> {
    fn shape_single(self, face: &FontFace, features: &[Feature], map: &impl Fn(char) -> char, text: &str, flow: Direction) -> Vec<ShapedGlyph> {
        if text.is_empty() {
            return Vec::new();
        }
        let mut run = Shaping::new(face, features, map, text.len());
        run.span(text, 0, flow, self, true);
        run.glyphs
    }
}

fn direction(rtl: bool) -> Direction {
    if rtl { Direction::RightToLeft } else { Direction::LeftToRight }
}

struct Shaping<'a, F> {
    face: &'a FontFace,
    font: ShaperFont<'a, 'a>,
    features: &'a [Feature],
    map: &'a F,
    buffer: Buffer,
    glyphs: Vec<ShapedGlyph>,
}

impl<'a, F: Fn(char) -> char> Shaping<'a, F> {
    fn new(face: &'a FontFace, features: &'a [Feature], map: &'a F, capacity: usize) -> Self {
        // Cluster offsets are bytes but the result holds glyphs. Reserving
        // the entire input length overallocates on multilingual text and
        // keeps that spare capacity live in the returned shaped run.
        const INITIAL_GLYPHS: usize = 1024;
        Self { face, font: ShaperFont::new(&face.hb), features, map, buffer: Buffer::new(), glyphs: Vec::with_capacity(capacity.min(INITIAL_GLYPHS)) }
    }

    fn span(&mut self, text: &str, base: usize, direction: Direction, context: ShapeContext<'_>, logical: bool) {
        let first_glyph = self.glyphs.len();
        for script in script::script_runs(text) {
            let context = context.for_script(&script, text.len());
            let start = script.start;
            self.script(&text[script], base, start, direction, context);
        }
        if logical && direction == Direction::RightToLeft {
            logical_clusters(&mut self.glyphs[first_glyph..]);
        }
    }

    fn script(&mut self, text: &str, base: usize, start: usize, direction: Direction, context: ShapeContext<'_>) {
        let Ok(end) = u32::try_from(start.saturating_add(text.len())) else {
            cmap_glyphs(self.face, text, base + start, self.map, &mut self.glyphs);
            return;
        };
        let start_offset = end - text.len() as u32;
        for (offset, ch) in text.char_indices() {
            self.buffer.push(u32::from((self.map)(ch)), start_offset + offset as u32);
        }
        // Harfrust clears the post-context as code points are appended.
        let ShapeContext([before, after]) = context;
        self.buffer.set_pre_context(before);
        self.buffer.set_post_context(after);
        self.buffer.guess_segment_properties();
        self.buffer.set_direction(direction);
        let plan = shape_plan(self.face, &self.buffer, self.features);
        let options = ShapeOptions::new().plan(plan.as_deref()).features(self.features);
        if harfrust::shape(&self.font, &mut self.buffer, options).is_ok() && self.buffer.allocation_successful() {
            let glyphs = self.buffer.glyph_infos().iter().zip(self.buffer.glyph_positions());
            self.glyphs.extend(glyphs.map(|(glyph, position)| ShapedGlyph::from_buffer(glyph, position).absolute(base)));
            self.buffer.clear();
        } else {
            cmap_glyphs(self.face, text, base + start, self.map, &mut self.glyphs);
            // Discard a buffer whose shaping operation did not complete.
            self.buffer = Buffer::new();
        }
    }
}

fn logical_clusters(glyphs: &mut [ShapedGlyph]) {
    if glyphs.windows(2).all(|pair| pair[0].cluster >= pair[1].cluster) {
        glyphs.reverse();
        for cluster in glyphs.chunk_by_mut(|a, b| a.cluster == b.cluster) {
            cluster.reverse();
        }
    } else {
        // More than one script can contribute descending stretches in one RTL span.
        glyphs.sort_by_key(|glyph| glyph.cluster);
    }
}

fn cmap_glyphs(face: &FontFace, text: &str, base: usize, map: &impl Fn(char) -> char, out: &mut Vec<ShapedGlyph>) {
    let Some(font) = face.skrifa() else { return };
    let cmap = font.charmap();
    let metrics = font.glyph_metrics(Size::unscaled(), face.location());
    let missing_advance = (face.upem as f32 * 0.5).round() as i32;
    out.reserve(text.chars().size_hint().0);
    for (offset, scalar) in text.char_indices() {
        let id = cmap.map(map(scalar)).unwrap_or_default();
        let advance = match metrics.advance_width(id) {
            Some(units) => units.round() as i32,
            None => missing_advance,
        };
        out.push(ShapedGlyph::at_pen(id.to_u32(), base + offset, advance));
    }
}

const MAX_SHAPE_PLANS: usize = 64;

// Face IDs are allocated once and never reused, including after a font
// is removed. They identify a specific collection member and instance.
type Plan = std::rc::Rc<ShapePlan>;
type PlanQueue = std::collections::VecDeque<(u32, Plan)>;

thread_local! {
    static SHAPE_PLANS: std::cell::RefCell<PlanQueue> = const { std::cell::RefCell::new(PlanQueue::new()) };
}

/// Reuse only when the font and Harfrust's complete shaping key match.
fn shape_plan(face: &FontFace, buffer: &Buffer, features: &[Feature]) -> Option<Plan> {
    let direction = buffer.direction();
    if direction == Direction::Invalid {
        return None;
    }
    let script = buffer.script().filter(|&script| script != harfrust::Script::UNKNOWN);
    let language = buffer.language();
    let key = ShapePlanKey::new(&face.hb, script, direction).language(language).features(features);
    let identity = face.id();
    SHAPE_PLANS.with(|storage| {
        let mut plans = storage.try_borrow_mut().ok()?;
        // Repeated runs through the same face and script already sit at
        // the back, so don't unlink and reinsert the hot entry.
        if let Some((_, plan)) = plans.back().filter(|(owner, plan)| *owner == identity && key.matches(plan)) {
            return Some(Plan::clone(plan));
        }
        if let Some(index) = plans.iter().rposition(|(owner, plan)| *owner == identity && key.matches(plan)) {
            let recent = plans.remove(index)?;
            let plan = Plan::clone(&recent.1);
            plans.push_back(recent);
            return Some(plan);
        }
        let built = Plan::new(ShapePlan::new(&face.hb, direction, script, language, features));
        if plans.len() == MAX_SHAPE_PLANS {
            plans.pop_front();
        }
        plans.push_back((identity, Plan::clone(&built)));
        Some(built)
    })
}

#[cfg(test)]
fn kept_shape_plans() -> usize {
    SHAPE_PLANS.with(|queue| match queue.try_borrow() {
        Ok(active) => active.len(),
        Err(_) => 0,
    })
}

/// First mapped glyph, or the missing-glyph id when every candidate is absent.
pub fn first_glyph(face: &FontFace, chars: &[char]) -> u32 {
    for &ch in chars {
        let glyph = face.glyph_for(ch);
        if glyph != 0 {
            return glyph;
        }
    }
    0
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::convert::identity;
    use std::sync::Arc;

    fn primary() -> Arc<FontFace> {
        FontDb::global().face(DEFAULT_FAMILY, "Regular")
    }
    fn isolated() -> FontDb {
        let fonts = FontDb::with_font_dirs(vec![]);
        fonts.set_system_fallback(false);
        fonts
    }

    #[test]
    fn unicode_direction_covers_every_scalar() {
        use unicode_bidi::{BidiClass, bidi_class};
        for ch in char::MIN..=char::MAX {
            let expected = [BidiClass::R, BidiClass::AL].contains(&bidi_class(ch));
            assert_eq!(is_rtl(ch), expected, "U+{:04X}", u32::from(ch));
        }
    }

    #[test]
    fn bundled_fonts_are_usable_without_system_access() {
        let db = isolated();
        let fallback = fontdb::last_resort_face();
        assert_eq!(fallback.family, FALLBACK_FAMILY);
        assert!(fallback.upem > 0.);
        for family in [FALLBACK_FAMILY, DEFAULT_FAMILY] {
            assert!(db.families().contains(&family.to_owned()));
        }
        let styles = db.styles(DEFAULT_FAMILY);
        for style in ["Semibold", "Bold", "Italic", "Regular"] {
            assert!(styles.iter().any(|s| s == style));
            let face = db.face(DEFAULT_FAMILY, style);
            assert_eq!((&*face.family, &*face.style), (DEFAULT_FAMILY, style));
            assert!(face.descent > 0. && face.ascent > 0. && face.x_height < face.cap_height);
            assert!(!db.outline(&face, face.glyph_for('O')).elements().is_empty());
        }
        let face = db.face(DEFAULT_FAMILY, "Regular");
        let latin = shape(&face, "Hello", &[], identity);
        assert!(latin.iter().map(|item| item.cluster).eq(0..5));
        assert!(latin.iter().all(|item| item.gid != 0 && item.x_advance > 0));
        if FONT_PACK.is_empty() {
            assert_eq!(japanese_fonts().count(), 0);
            assert!(japanese_document_fonts().is_empty());
            assert!(db.fallback_for('語', face.id()).is_none());
        }
    }

    #[test]
    fn features_and_substitution_preserve_input_offsets() {
        let face = primary();
        for tag in ["abc", "-123", "abcde", "+"] {
            assert!(feature(tag).is_none());
        }
        let unjoined = shape(&face, "office", &[feature("-liga").unwrap()], identity);
        assert_eq!(unjoined.len(), 6);
        assert!(shape(&face, "office", &[], identity).len() <= unjoined.len());
        let mut direct = vec![];
        cmap_glyphs(&face, "abéx", 5, &identity, &mut direct);
        assert!(direct.iter().map(|g| g.cluster).eq([5, 6, 7, 9]));
        assert!(direct.iter().all(|g| g.gid > 0 && g.x_advance > 0));
        let converted = shape(&face, "ab", &[], |c| c.to_ascii_uppercase());
        assert_eq!((converted[0].gid, converted[1].cluster), (face.glyph_for('A'), 1));
    }

    #[test]
    fn logical_order_is_stable_at_cluster_boundaries() {
        for indices in [[8, 8, 1, 1, 0], [1, 1, 8, 8, 0], [0, 8, 0, 1, 0]] {
            let mut actual: Vec<_> =
                indices.into_iter().enumerate().map(|(i, cluster)| ShapedGlyph { cluster, gid: i as u32, offset: [0; 2], x_advance: 1 }).collect();
            let mut expected = actual.clone();
            expected.sort_by_key(|g| (g.cluster, g.gid));
            logical_clusters(&mut actual);
            assert_eq!(actual, expected);
        }
    }

    fn compare_with_harfrust(face: &FontFace, sample: &str, right: bool, options: &[Feature]) {
        let mut source = Buffer::new();
        source.push_str(sample);
        source.guess_segment_properties();
        source.set_direction(direction(right));
        let config = ShapeOptions::new().features(options);
        let uncached = harfrust::shape(&ShaperFont::new(&face.hb), &mut source, config);
        // Compare in the shaping library's native order, before logical cluster sorting.
        let mut run = Shaping::new(face, options, &identity, sample.len());
        run.span(sample, 0, direction(right), ShapeContext::default(), false);
        let actual = run.glyphs;
        if uncached.is_err() {
            assert!(actual.is_empty());
            return;
        }
        let expected = source.glyph_positions().iter().zip(source.glyph_infos()).map(|(delta, item)| ShapedGlyph {
            gid: item.glyph_id,
            cluster: item.cluster as usize,
            offset: [delta.x_offset, delta.y_offset],
            x_advance: delta.x_advance,
        });
        assert!(expected.eq(actual), "{sample} / {} / {options:?}", face.family);
    }

    #[test]
    fn cached_plans_agree_with_direct_shaping() {
        let db = FontDb::global();
        let sets =
            [vec![], vec![feature_value(b"liga", 0)], vec![feature("-kern").unwrap()], vec![feature("+smcp").unwrap(), feature_value(b"kern", 0)]];
        for face in [primary(), db.face(DEFAULT_FAMILY, "Italic"), db.face(FALLBACK_FAMILY, "Regular")] {
            for config in &sets {
                for sample in ["", "office affine", "12, 34.", "AVATAR Wolf", "abc"] {
                    for _ in 0..2 {
                        compare_with_harfrust(&face, sample, sample == "abc", config);
                    }
                }
            }
        }
    }

    #[test]
    fn plan_evictions_preserve_positions() {
        let face = primary();
        for index in 0..(MAX_SHAPE_PLANS * 3) as u32 {
            let combination = [feature_value(b"kern", index & 1), feature_value(b"liga", index)];
            compare_with_harfrust(&face, "office", index.is_multiple_of(3), &combination);
            assert!(kept_shape_plans() <= MAX_SHAPE_PLANS);
        }
        assert_eq!(kept_shape_plans(), MAX_SHAPE_PLANS);
    }

    #[test]
    fn a_hot_shaping_plan_survives_cold_entries() {
        let font = primary();
        let mut buffer = Buffer::new();
        buffer.push(u32::from('A'), 0);
        buffer.guess_segment_properties();
        let hot = shape_plan(&font, &buffer, &[]).unwrap();
        for setting in 1..=(MAX_SHAPE_PLANS * 2) as u32 {
            shape_plan(&font, &buffer, &[feature_value(b"liga", setting)]).unwrap();
            let cached = shape_plan(&font, &buffer, &[]).unwrap();
            assert!(Plan::ptr_eq(&cached, &hot));
        }
        assert_eq!(kept_shape_plans(), MAX_SHAPE_PLANS);
    }

    #[test]
    fn named_weights_and_custom_instances_render_independently() {
        // Use the repository's variable typeface on all platforms.
        let db = FontDb::test_fonts();
        assert!(db.add_font(include_bytes!("../../../assets/fonts/DancingScript.ttf").to_vec()) > 0);
        let family = "Dancing Script";
        let mut named: Vec<_> = db.styles(family).iter().map(|s| db.face(family, s)).filter(|f| f.is_variable()).collect();
        named.sort_by(|a, b| a.weight.total_cmp(&b.weight));
        assert!(named.len() >= 2);
        let first = &named[0];
        let last = named.last().unwrap();
        assert!(first.weight < last.weight);
        let render = |face: &FontFace| {
            let glyph = shape(face, "H", &[], identity)[0];
            let outline = db.outline(face, glyph.gid);
            (kurbo::Shape::bounding_box(outline.as_ref()).area(), glyph.x_advance)
        };
        assert_ne!(render(first), render(last));
        let (_, _, lo, _, hi) = db.axes(family, &first.style).into_iter().find(|a| a.0 == "wght").unwrap();
        let target = (lo + hi) * 0.5;
        let custom = db.face(family, &format!("{} {{wght:{target}}}", first.style));
        assert!(custom.is_variable() && custom.coords.contains(&(*b"wght", target)));
        assert!(db.styles(family).iter().all(|s| !s.contains('{')));
        assert_eq!(db.face(DEFAULT_FAMILY, "Regular {wght:700}").style, "Regular");
    }

    #[test]
    fn japanese_document_fonts_supply_vertical_punctuation() {
        let db = isolated();
        let japanese = japanese_document_fonts();
        if japanese.is_empty() {
            assert_eq!(japanese_fonts().count(), 0);
            return;
        }
        assert!(japanese[0].family.contains("Mincho"));
        let settings = [feature_value(b"vert", 1), feature_value(b"vrt2", 1)];
        for entry in japanese {
            let face = db.face(entry.family, entry.style);
            assert_eq!(face.family, entry.family);
            let raw = skrifa::FontRef::new(entry.bytes).unwrap();
            let map = raw.charmap();
            for ch in "日本語縦書き横書きルビ、。「」".chars() {
                assert_ne!(map.map(ch).unwrap_or_default(), skrifa::GlyphId::NOTDEF, "{ch}");
            }
            let punctuation = "「」、。";
            let ids = |features: &[Feature]| shape(&face, punctuation, features, identity).into_iter().map(|glyph| glyph.gid).collect::<Vec<_>>();
            let (h, v) = (ids(&[]), ids(&settings));
            assert_eq!(h.len(), v.len());
            assert_ne!(h, v);
        }
        let latin = db.face(DEFAULT_FAMILY, "Regular");
        assert!(db.fallback_for('語', latin.id()).unwrap().family.contains("Mincho"));
    }

    #[test]
    fn east_asian_run_fallback_uses_one_face() {
        let db = isolated();
        let skip = db.face(DEFAULT_FAMILY, "Regular").id();
        for (script, sample) in [("Hans", "分类监督学习"), ("Jpan", "日本語")] {
            let chars: Vec<_> = sample.chars().collect();
            if FONT_PACK.is_empty() {
                assert!(db.fallback_for_run(&chars[..2], skip, false, false).is_none());
            }
            if FONT_PACK.iter().any(|entry| entry.supports_script(script)) {
                let face = db.fallback_for_run(&chars, skip, false, false).unwrap();
                assert!(chars.iter().all(|&ch| face.covers(ch)));
                if script == "Jpan" {
                    assert!(face.family.contains("Mincho"));
                }
            }
        }
    }

    #[test]
    fn arabic_pack_covers_persian_and_contextual_forms() {
        let Some(entry) = FONT_PACK.iter().find(|f| f.supports_script("Arab")) else { return };
        let db = isolated();
        let base = db.face(DEFAULT_FAMILY, "Regular");
        let fallback = |ch| db.fallback_for(ch, base.id()).unwrap();
        for letter in "ابتثجحخدذرزسشصضطظعغفقكلمنهويءآأإةى،؛؟٠١٢٣٤٥٦٧٨٩ًٌٍَُِّْ".chars() {
            assert!(!base.covers(letter));
            assert!(fallback(letter).family.contains("Arabic"));
        }
        for letter in "مرحباپچژگ۱۲۳".chars() {
            assert_eq!(fallback(letter).family, entry.family);
        }
        let face = fallback('ع');
        let single = shape(&face, "ع", &[], identity);
        let joined = shape(&face, "ععع", &[], identity);
        assert_eq!(single.len(), 1);
        assert_eq!(joined.len(), 3);
        assert!(joined.iter().all(|g| g.gid != 0));
        assert!(joined.iter().any(|g| g.gid != single[0].gid));
    }
}
