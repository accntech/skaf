//! Math measurements and recipes for stretchy operators, in font units.
//! See the OpenType MATH specification at
//! <https://learn.microsoft.com/en-us/typography/opentype/spec/math>.
use crate::{FaceRef, FontDb, FontFace};
use kurbo::Shape;
use std::{
    collections::HashMap,
    sync::{Arc, LazyLock, Mutex},
};

/// Record numbers in MathConstants after the initial four scalar fields.
/// Explicit positions keep an added accessor from renumbering existing ones.
#[repr(usize)]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum C {
    MathLeading = 0,
    AxisHeight = 1,
    AccentBaseHeight = 2,
    FlattenedAccentBaseHeight = 3,
    SubscriptShiftDown = 4,
    SubscriptTopMax = 5,
    SubscriptBaselineDropMin = 6,
    SuperscriptShiftUp = 7,
    SuperscriptShiftUpCramped = 8,
    SuperscriptBottomMin = 9,
    SuperscriptBaselineDropMax = 10,
    SubSuperscriptGapMin = 11,
    SuperscriptBottomMaxWithSubscript = 12,
    SpaceAfterScript = 13,
    UpperLimitGapMin = 14,
    UpperLimitBaselineRiseMin = 15,
    LowerLimitGapMin = 16,
    LowerLimitBaselineDropMin = 17,
    StackTopShiftUp = 18,
    StackTopDisplayStyleShiftUp = 19,
    StackBottomShiftDown = 20,
    StackBottomDisplayStyleShiftDown = 21,
    StackGapMin = 22,
    StackDisplayStyleGapMin = 23,
    StretchStackTopShiftUp = 24,
    StretchStackBottomShiftDown = 25,
    StretchStackGapAboveMin = 26,
    StretchStackGapBelowMin = 27,
    FractionNumeratorShiftUp = 28,
    FractionNumeratorDisplayStyleShiftUp = 29,
    FractionDenominatorShiftDown = 30,
    FractionDenominatorDisplayStyleShiftDown = 31,
    FractionNumeratorGapMin = 32,
    FractionNumDisplayStyleGapMin = 33,
    FractionRuleThickness = 34,
    FractionDenominatorGapMin = 35,
    FractionDenomDisplayStyleGapMin = 36,
    SkewedFractionHorizontalGap = 37,
    SkewedFractionVerticalGap = 38,
    OverbarVerticalGap = 39,
    OverbarRuleThickness = 40,
    OverbarExtraAscender = 41,
    UnderbarVerticalGap = 42,
    UnderbarRuleThickness = 43,
    UnderbarExtraDescender = 44,
    RadicalVerticalGap = 45,
    RadicalDisplayStyleVerticalGap = 46,
    RadicalRuleThickness = 47,
    RadicalExtraAscender = 48,
    RadicalKernBeforeDegree = 49,
    RadicalKernAfterDegree = 50,
}
const VALUE_COUNT: usize = C::RadicalKernAfterDegree as usize + 1;

#[derive(PartialEq, Debug, Copy, Clone)]
pub struct GlyphPart {
    pub gid: u32,
    /// Extenders can repeat to fill a gap between the fixed pieces.
    pub extender: bool,
    pub full_advance: f32,
    pub start_connector: f32,
    pub end_connector: f32,
}

#[derive(Default, PartialEq, Debug, Clone)]
pub struct Construction {
    presets: Box<[(u32, f32)]>,
    assembly: Box<[GlyphPart]>,
}

impl Construction {
    pub fn variants(&self) -> &[(u32, f32)] {
        &self.presets
    }

    pub fn parts(&self) -> &[GlyphPart] {
        &self.assembly
    }

    /// Use the first entry at least as large as the target. Font record order
    /// breaks ties and may differ from sorted size order in damaged tables.
    pub fn first_at_least(&self, target: f32) -> Option<u32> {
        self.presets.iter().find_map(|&(gid, span)| (span >= target).then_some(gid))
    }

    pub fn closest(&self, target: f32) -> Option<(u32, f32)> {
        self.presets.iter().copied().min_by(|(_, a), (_, b)| (a - target).abs().total_cmp(&(b - target).abs()))
    }

    pub fn final_variant(&self) -> Option<u32> {
        self.presets.last().map(|&(gid, _)| gid)
    }

    pub fn assembly(&self, repeat: usize) -> impl Iterator<Item = &GlyphPart> {
        let mut remaining = self.assembly.iter();
        let mut copies = 0;
        let mut current = None;
        std::iter::from_fn(move || {
            while copies == 0 {
                let part = remaining.next()?;
                current = Some(part);
                copies = if part.extender { repeat } else { 1 };
            }
            copies -= 1;
            current
        })
    }
}

type Recipes = HashMap<u32, Arc<Construction>>;
#[derive(Clone, Debug, Default)]
pub struct MathTable {
    values: Vec<f32>,
    pub script_percent: f32,
    pub script_script_percent: f32,
    pub radical_degree_bottom_raise_percent: f32,
    pub min_connector_overlap: f32,
    pub display_operator_min_height: f32,
    pub delimited_sub_formula_min_height: f32,
    pub top_accent: HashMap<u32, f32>,
    pub italics: HashMap<u32, f32>,
    pub horiz: Recipes,
    pub vert: Recipes,
}
impl MathTable {
    pub fn get(&self, metric: C) -> f32 {
        match self.values.get(metric as usize) {
            Some(&value) => value,
            None => 0.0,
        }
    }
}

/// Subtable offsets are relative to this base. The original MATH table bounds all reads.
#[derive(Clone, Copy)]
struct Data<'a> {
    bytes: &'a [u8],
    base: usize,
}

impl<'a> Data<'a> {
    fn word(self, at: usize) -> Option<u16> {
        let bytes = *self.bytes.get(self.base.checked_add(at)?..)?.first_chunk::<2>()?;
        Some(u16::from_be_bytes(bytes))
    }

    fn signed(self, at: usize) -> Option<f32> {
        self.word(at).map(|word| f32::from(word as i16))
    }

    fn child(self, at: usize) -> Option<Self> {
        let distance = usize::from(self.word(at)?);
        let base = self.base.checked_add(distance)?;
        (distance != 0 && base < self.bytes.len()).then_some(Self { bytes: self.bytes, base })
    }

    fn count(self, at: usize) -> usize {
        usize::from(self.word(at).unwrap_or_default())
    }

    fn records<const N: usize>(self, at: usize, count: usize) -> &'a [[u8; N]] {
        let available = self.base.checked_add(at).and_then(|start| self.bytes.get(start..)).unwrap_or_default();
        let (records, _) = available.as_chunks::<N>();
        &records[..records.len().min(count)]
    }

    fn covered(self, field: usize, max: usize) -> Vec<Option<u16>> {
        let Some(coverage) = self.child(field) else { return Vec::new() };
        let count = coverage.count(2);
        match coverage.word(0) {
            Some(1) => coverage.records::<2>(4, count.min(max)).iter().map(|&bytes| Some(u16::from_be_bytes(bytes))).collect(),
            Some(2) => cover_ranges(coverage.records::<6>(4, count), max),
            _ => Vec::new(),
        }
    }
}

fn range_fields([a, b, c, d, i, j]: [u8; 6], limit: usize) -> Option<(usize, usize, u16)> {
    let first = u16::from_be_bytes([a, b]);
    let last = u16::from_be_bytes([c, d]);
    let start = usize::from(u16::from_be_bytes([i, j]));
    let width = usize::from(last.checked_sub(first)?) + 1;
    (start < limit).then_some((start, (start + width).min(limit), first))
}

/// On overlap the last format-2 record wins. Visit records in reverse and skip
/// assigned indices so repeated ranges cannot cause repeated full expansions.
fn cover_ranges(records: &[[u8; 6]], limit: usize) -> Vec<Option<u16>> {
    let mut length = 0;
    let mut ordered = true;
    for &record in records {
        if let Some((start, end, _)) = range_fields(record, limit) {
            ordered &= start >= length;
            length = length.max(end);
        }
    }
    let mut glyphs = vec![None; length];
    if ordered {
        for &record in records {
            if let Some((start, end, first)) = range_fields(record, limit) {
                for (offset, glyph) in glyphs[start..end].iter_mut().enumerate() {
                    *glyph = Some(first + offset as u16);
                }
            }
        }
    } else {
        // The u16 record count also bounds the sentinel index.
        let mut next_free: Vec<u16> = (0..=length as u16).collect();
        for &record in records.iter().rev() {
            let Some((start, end, first)) = range_fields(record, limit) else { continue };
            let mut index = successor(&mut next_free, start);
            while index < end {
                glyphs[index] = Some(first + (index - start) as u16);
                let next = successor(&mut next_free, index + 1);
                next_free[index] = next as u16;
                index = next;
            }
        }
    }
    glyphs
}

fn successor(next: &mut [u16], mut index: usize) -> usize {
    while usize::from(next[index]) != index {
        let parent = usize::from(next[index]);
        next[index] = next[parent];
        index = usize::from(next[index]);
    }
    index
}

fn corrections(data: Data<'_>) -> HashMap<u32, f32> {
    let available = data.bytes.len() - data.base;
    // A complete value can precede a truncated device offset.
    let present = available.saturating_sub(2) / 4;
    data.covered(0, data.count(2).min(present))
        .into_iter()
        .enumerate()
        .filter_map(|(index, glyph)| Some((u32::from(glyph?), data.signed(4 + index * 4)?)))
        .collect()
}

fn construction(data: Data<'_>) -> Construction {
    let choices = data.records::<4>(4, data.count(2).min(256));
    let pieces = data.child(0).map_or(&[][..], |assembly| assembly.records::<10>(6, assembly.count(4).min(64)));
    Construction {
        presets: choices.iter().map(|&[a, b, c, d]| (u32::from(u16::from_be_bytes([a, b])), f32::from(u16::from_be_bytes([c, d])))).collect(),
        assembly: pieces
            .iter()
            .map(|&[a, b, c, d, e, f, g, h, i, j]| GlyphPart {
                gid: u32::from(u16::from_be_bytes([a, b])),
                start_connector: f32::from(u16::from_be_bytes([c, d])),
                end_connector: f32::from(u16::from_be_bytes([e, f])),
                full_advance: f32::from(u16::from_be_bytes([g, h])),
                extender: u16::from_be_bytes([i, j]) & 1 == 1,
            })
            .collect(),
    }
}

fn constructions(
    data: Data<'_>,
    coverage_field: usize,
    count: usize,
    offsets_field: usize,
    cache: &mut RecipeStore,
) -> HashMap<u32, Arc<Construction>> {
    let present = (data.bytes.len() - data.base).saturating_sub(offsets_field) / 2;
    let mut referenced = HashMap::new();
    for (index, glyph) in data.covered(coverage_field, count.min(present)).into_iter().enumerate() {
        if let (Some(glyph), Some(source)) = (glyph, data.child(offsets_field + index * 2)) {
            referenced.insert(u32::from(glyph), source);
        }
    }
    // Decode the surviving records only, sharing their storage across directions.
    let mut output = Recipes::with_capacity(referenced.len());
    for (glyph, source) in referenced {
        if let Some(existing) = cache.seen.get(&source.base) {
            output.insert(glyph, Arc::clone(existing));
            continue;
        }
        let decoded = construction(source);
        let cost = std::mem::size_of_val(decoded.parts()) + std::mem::size_of_val(decoded.variants());
        let Some(next) = cache.remaining.checked_sub(cost) else {
            cache.exhausted = true;
            return Recipes::new();
        };
        cache.remaining = next;
        let item = Arc::new(decoded);
        cache.seen.insert(source.base, item.clone());
        output.insert(glyph, item);
    }
    output
}

// Different offsets can point into overlapping arrays. Charge each unique
// decoded allocation across both directions, without charging aliases twice.
struct RecipeStore {
    seen: HashMap<usize, Arc<Construction>>,
    remaining: usize,
    exhausted: bool,
}
impl Default for RecipeStore {
    fn default() -> Self {
        Self { seen: HashMap::new(), remaining: 16 * 1024 * 1024, exhausted: false }
    }
}

/// Parse the OpenType MATH header, constants and available glyph mappings.
pub fn parse(bytes: &[u8]) -> Option<MathTable> {
    let header = Data { bytes, base: 0 };
    if header.word(0)? != 1 {
        return None;
    }
    let constants = header.child(4)?;
    let mut table = MathTable {
        script_percent: constants.signed(0)?,
        script_script_percent: constants.signed(2)?,
        delimited_sub_formula_min_height: f32::from(constants.word(4)?),
        display_operator_min_height: f32::from(constants.word(6)?),
        values: (0..VALUE_COUNT).map(|index| constants.signed(8 + index * 4).unwrap_or(0.0)).collect(),
        radical_degree_bottom_raise_percent: constants.signed(8 + VALUE_COUNT * 4).unwrap_or(60.0),
        ..MathTable::default()
    };
    if let Some(info) = header.child(6) {
        table.italics = info.child(0).map(corrections).unwrap_or_default();
        table.top_accent = info.child(2).map(corrections).unwrap_or_default();
    }
    if let Some(variants) = header.child(8) {
        let mut decoded = RecipeStore::default();
        let vertical = variants.count(6);
        table.min_connector_overlap = f32::from(variants.word(0).unwrap_or_default());
        table.vert = constructions(variants, 2, vertical, 10, &mut decoded);
        if decoded.exhausted {
            return None;
        }
        table.horiz = constructions(variants, 4, variants.count(8), 10 + vertical * 2, &mut decoded);
        if decoded.exhausted {
            return None;
        }
    }
    Some(table)
}

/// The parsed MATH table, shared for the lifetime of the face.
pub fn table(face: &FontFace) -> Option<Arc<MathTable>> {
    face.math_table
        .get_or_init(|| {
            let font = face.skrifa()?;
            let raw = font.table_data(skrifa::raw::types::Tag::new(b"MATH"))?;
            Some(Arc::new(parse(raw.as_bytes())?))
        })
        .clone()
}

/// Ink bounds in font units in the order left, bottom, right, top (y up).
pub fn glyph_bounds(face: &FontFace, gid: u32) -> Option<(f32, f32, f32, f32)> {
    let path = FontDb::global().outline(face, gid);
    if path.elements().is_empty() {
        return None;
    }
    let bounds = path.bounding_box();
    let [left, bottom, right, top] = [bounds.x0 as f32, -bounds.y1 as f32, bounds.x1 as f32, -bounds.y0 as f32];
    [left, bottom, right, top].into_iter().all(f32::is_finite).then_some((left, bottom, right, top))
}

const MATH_CACHE_MAX: usize = 1024;

/// Limit the key size in the math lookup cache. Larger names still use normal resolution.
const MATH_KEY_MAX: usize = 256;

#[derive(Default)]
struct MathMemo {
    generation: u64,
    choices: HashMap<String, (std::sync::Weak<FontFace>, bool)>,
}

static MATH_CACHE: LazyLock<Mutex<MathMemo>> = LazyLock::new(Default::default);

fn remembered(family: &str, generation: u64) -> Option<(FaceRef, bool)> {
    let mut memo = MATH_CACHE.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    if memo.generation != generation {
        memo.choices.clear();
        memo.generation = generation;
    }
    let (weak, math) = memo.choices.get(family)?;
    Some((FaceRef::upgrade(weak)?, *math))
}

fn math_face(db: &FontDb, family: &str) -> Option<(FaceRef, Arc<MathTable>)> {
    let desired = db.face(family, "Regular");
    if desired.family.eq_ignore_ascii_case(family)
        && let Some(metrics) = table(&desired)
    {
        return Some((FaceRef::of(&desired), metrics));
    }
    let proportions = |font: &FontFace| {
        let em = font.units_per_em().max(1.0);
        [font.x_height / em, font.cap_height / em, font.avg_char_width / em]
    };
    let target = proportions(&desired);
    db.math_families()
        .into_iter()
        .filter(|name| !name.eq_ignore_ascii_case(family))
        .filter_map(|name| {
            let face = db.face(&name, "Regular");
            let metrics = table(&face)?;
            let difference: f64 = proportions(&face).into_iter().zip(target).map(|(a, b)| (a - b).powi(2)).sum();
            Some((FaceRef::of(&face), metrics, difference))
        })
        .min_by(|a, b| a.2.total_cmp(&b.2).then_with(|| a.0.family.cmp(&b.0.family)))
        .map(|(face, metrics, _)| (face, metrics))
}

/// No fixed substitutes are configured. Use [`resolve_math`] to query the active catalog.
pub const MATH_SUBSTITUTES: &[&str] = &[];

/// Prefer the request's MATH face, then the installed math substitutes, then the
/// ordinary text face. Cached choices hold weak references.
pub fn resolve_math(family: &str) -> (FaceRef, Option<Arc<MathTable>>) {
    let db = FontDb::global();
    let generation = db.generation();
    if let Some((face, has_math)) = remembered(family, generation) {
        let parsed = if has_math { table(&face) } else { None };
        return (face, parsed);
    }

    let (face, metrics) = match math_face(db, family) {
        Some((face, metrics)) => (face, Some(metrics)),
        None => (crate::word::resolve(family, false, false).face, None),
    };
    if family.len() <= MATH_KEY_MAX {
        let mut memo = MATH_CACHE.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        if memo.generation == generation {
            if memo.choices.len() >= MATH_CACHE_MAX {
                memo.choices.clear();
            }
            memo.choices.insert(family.to_owned(), (face.downgrade(), metrics.is_some()));
        }
    }
    (face, metrics)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::PoisonError;
    fn words(numbers: impl IntoIterator<Item = u16>) -> Vec<u8> {
        numbers.into_iter().flat_map(u16::to_be_bytes).collect()
    }
    fn wrapper(body: &[u8]) -> Vec<u8> {
        let header = words([1, 0, 10, 0, (10 + 8 + 4 * VALUE_COUNT + 2) as u16]);
        let mut table = header;
        table.extend(words([78, 58, 1200, 1600]));
        for slot in 0..VALUE_COUNT {
            table.extend(words([slot as u16 + 1, 0]));
        }
        table.extend(words([59]));
        table.extend_from_slice(body);
        table
    }

    #[test]
    fn registration_invalidates_a_cached_math_miss() {
        let fonts = FontDb::global();
        let family = "Skaf Equation";
        assert_ne!(resolve_math(family).0.family, family);
        let base = crate::fontdb::user::tests::renamed("SourceSans3-Regular.ttf", family);
        let mut entries = crate::fontdb::user::tests::tables(&base);
        entries.push((*b"MATH", wrapper(&[])));
        entries.sort_by_key(|item| item.0);
        let file = crate::fontdb::mini_font(&entries);
        fonts.install_font("skaf-math-test.ttf", &file).unwrap();
        let (choice, raw) = resolve_math(family);
        fonts.remove_user_font(family).unwrap();
        assert_eq!(choice.family, family);
        let table = raw.unwrap();
        assert_eq!(table.get(C::AxisHeight), 2.);
        assert_eq!(table.get(C::FractionRuleThickness), 35.);
        assert_eq!(table.get(C::RadicalKernAfterDegree), 51.);
        assert_eq!(table.radical_degree_bottom_raise_percent, 59.);
        assert_ne!(resolve_math(family).0.family, family);
    }

    #[test]
    fn missing_names_obey_both_limits() {
        let huge = "字".repeat(10000);
        for n in 0..MATH_CACHE_MAX + 50 {
            resolve_math(&format!("Skaf measurement {n}"));
        }
        resolve_math(&huge);
        let guard = MATH_CACHE.lock().unwrap_or_else(PoisonError::into_inner);
        assert!(guard.choices.len() <= MATH_CACHE_MAX);
        assert!(!guard.choices.contains_key(&huge));
    }

    fn recipe(shift: u16) -> Vec<u8> {
        let mut result = words([4 + 4 * 256, 256]);
        for advance in 500..756 {
            result.extend(words([7, advance + shift]));
        }
        result.extend(words([0, 0, 64]));
        result.extend(words([8, 10, 20, 600 + shift, 1]).repeat(64));
        result
    }
    fn variants(n: u16, alternate: bool) -> Vec<u8> {
        let first = recipe(0);
        let coverage = 10 + n * 4;
        let start = coverage + 10;
        let mut data = words([50, coverage, coverage, n, n]);
        for slot in 0..2 * n {
            let offset = if alternate && slot % 2 != 0 { first.len() as u16 } else { 0 };
            data.extend(words([start + offset]));
        }
        data.extend(words([2, 1, 0, n - 1, 0]));
        data.extend(first);
        if alternate {
            data.extend(recipe(1));
        }
        data
    }

    #[test]
    fn thousands_of_aliases_share_one_recipe() {
        let result = parse(&wrapper(&variants(16000, false))).unwrap();
        let shared = &result.vert[&0];
        assert_eq!(shared.variants().len(), 256);
        assert_eq!(shared.variants().last(), Some(&(7, 755.)));
        let piece = GlyphPart { gid: 8, extender: true, start_connector: 10., end_connector: 20., full_advance: 600. };
        assert_eq!(shared.parts(), vec![piece; 64]);
        for direction in [&result.horiz, &result.vert] {
            assert_eq!(direction.len(), 16000);
            assert!(direction.values().all(|record| Arc::ptr_eq(record, shared)));
        }
    }
    #[test]
    fn directions_share_offsets_but_keep_alternates_separate() {
        let parsed = parse(&wrapper(&variants(4, true))).unwrap();
        for id in 0..4 {
            let item = &parsed.vert[&id];
            assert!(Arc::ptr_eq(item, &parsed.horiz[&id]));
            assert_eq!(item.variants()[0], (7, 500. + (id % 2) as f32));
            assert_eq!(item.parts()[0].full_advance, 600. + (id % 2) as f32);
            assert_eq!(Arc::ptr_eq(item, &parsed.vert[&0]), id % 2 == 0);
        }
    }
    #[test]
    fn partial_recipe_retains_only_complete_variants() {
        let mut block = variants(4, false);
        let start = 10 + 4 * 4 + 10;
        block[10..12].fill(0);
        block.truncate(start + 14);
        let parsed = parse(&wrapper(&block)).unwrap();
        assert!(!parsed.vert.contains_key(&0));
        let sample = &parsed.vert[&1];
        assert_eq!(sample.variants(), vec![(7, 500.), (7, 501.)]);
        assert!(sample.parts().is_empty());
        for group in [&parsed.horiz, &parsed.vert] {
            assert!(group.values().all(|shared| Arc::ptr_eq(shared, sample)));
        }
    }
    #[test]
    fn repeated_glyph_keeps_last_valid_reference() {
        let mut block = variants(3, true);
        let offset = 10 + 4 * 3;
        block[offset..offset + 10].copy_from_slice(&words([1, 3, 7, 7, 7]));
        let data = Data { base: 0, bytes: &block };
        let mut store = RecipeStore::default();
        for (direction, head, value, count) in [(2, 10, 500., 1), (4, 16, 501., 2)] {
            let decoded = constructions(data, direction, 3, head, &mut store);
            assert_eq!(decoded.len(), 1);
            assert_eq!(decoded[&7].variants()[0], (7, value));
            assert_eq!(store.seen.len(), count);
        }
        block[14..16].fill(0);
        let table = parse(&wrapper(&block)).unwrap();
        assert_eq!(table.vert.len(), 1);
        assert_eq!(table.horiz.len(), 1);
        assert_eq!(table.vert[&7].variants()[0], (7, 501.));
        assert!(Arc::ptr_eq(&table.horiz[&7], &table.vert[&7]));
    }

    #[test]
    fn large_overlapping_ranges_and_sparse_entries() {
        let range = |start, end, index| <[u8; 6]>::try_from(words([start, end, index])).unwrap();
        let data = [range(8, 11, 1), range(40, 42, 2), range(90, 91, 7), range(99, 98, 0)];
        let expected = [None, Some(8), Some(40), Some(41), Some(42), None, None, Some(90)];
        assert_eq!(cover_ranges(&data, expected.len()), expected);
        let covers = vec![range(0, 60000, 0); 60000];
        assert!(cover_ranges(&covers, 60001).into_iter().eq((0..=60000).map(Some)));
    }
    #[test]
    fn invalid_or_truncated_tables_are_safe_to_read() {
        let valid = wrapper(&variants(2, true));
        for length in 0..18 {
            assert!(parse(&valid[..length]).is_none());
        }
        let mut bytes = words([1, 0, 10, 255, u16::MAX]);
        bytes.resize(40, 255);
        let _ = parse(&bytes);
        for seed in 0..64u8 {
            let mut candidate = words([1]);
            candidate.extend((2..300).map(|slot| (slot as u8).wrapping_mul(seed).wrapping_add(7)));
            let _ = parse(&candidate);
        }
    }

    #[test]
    fn over_budget_recipes_are_discarded_as_a_unit() {
        let data = variants(3, true);
        let mut limited = RecipeStore { remaining: 1, ..Default::default() };
        let map = constructions(Data { base: 0, bytes: &data }, 2, 3, 10, &mut limited);
        assert!(map.is_empty());
        assert!(limited.seen.is_empty());
    }
    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn system_math_font_has_a_table() {
        let (chosen, metrics) = resolve_math("Cambria Math");
        if let Some(found) = metrics {
            for key in [C::AxisHeight, C::FractionRuleThickness] {
                assert!(found.get(key) > 0.);
            }
            assert!(!found.vert[&chosen.glyph_for('(')].variants().is_empty());
        }
    }
}
