//! One resolved instance of a static or variable typeface. Layout stores a
//! strong reference to the instance so closing a font pack cannot break a page.
use super::names::{LocalName, east_asian_font};
use super::{
    Arc, AtomicU32, BezPath, DrawSettings, Engine, GlyphId, GlyphStyles, Hinting, HintingInstance, HintingOptions, Location, LocationRef,
    MetadataProvider, Ordering, OutlineGlyphFormat, OutlinePen, Size, SmoothMode, Target,
};
use kurbo::{PathEl, Point};
use skrifa::{FontRef, raw::TableProvider};
use std::{
    cell::RefCell,
    sync::{
        OnceLock, Weak,
        atomic::{AtomicBool, AtomicU8},
    },
};

pub const FALLBACK_FAMILY: &str = "Source Sans 3";
pub(super) static NEXT_ID: AtomicU32 = AtomicU32::new(1);

macro_rules! packaged {
    ($family:literal,$style:literal) => {
        include_bytes!(concat!("../../../../assets/fonts/", $family, "-", $style, ".ttf"))
    };
}
pub(super) static BUNDLED: &[&[u8]] = &[
    packaged!("SourceSans3", "Regular"),
    packaged!("SourceSans3", "Semibold"),
    packaged!("SourceSans3", "Bold"),
    packaged!("SourceSans3", "It"),
    packaged!("SourceSerif4", "Regular"),
    packaged!("SourceSerif4", "It"),
    packaged!("SourceSerif4", "Semibold"),
    packaged!("SourceSerif4", "Bold"),
    packaged!("SourceSerif4", "BoldIt"),
    font_pack::INTER_REGULAR,
    packaged!("Inter", "Medium"),
    font_pack::INTER_SEMIBOLD,
    packaged!("Inter", "Bold"),
    packaged!("Inter", "Italic"),
    packaged!("Inter", "BoldItalic"),
    packaged!("JetBrainsMono", "Regular"),
];
pub fn bundled() -> &'static [&'static [u8]] {
    BUNDLED
}
pub fn bundled_inter() -> [(&'static str, &'static [u8]); 2] {
    [("Regular", font_pack::INTER_REGULAR), ("SemiBold", font_pack::INTER_SEMIBOLD)]
}

#[derive(Clone)]
pub(super) enum FontBytes {
    Owned(Arc<Vec<u8>>),
    Static(&'static [u8]),
}

#[derive(Clone, Copy)]
#[repr(u8)]
enum HintingPhase {
    #[cfg(not(target_arch = "wasm32"))]
    Enabled = 0,
    #[cfg(not(target_arch = "wasm32"))]
    SlowDraw = 1,
    Disabled = 2,
}

#[derive(Default)]
pub(super) struct HintingState(AtomicU8);

impl HintingState {
    fn disabled(&self) -> bool {
        self.0.load(Ordering::Relaxed) == HintingPhase::Disabled as u8
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn record(&self, slow: bool) -> bool {
        self.0
            .try_update(Ordering::Relaxed, Ordering::Relaxed, |phase| {
                let next = match (phase, slow) {
                    (phase, _) if phase == HintingPhase::Disabled as u8 => return None,
                    (phase, true) if phase == HintingPhase::SlowDraw as u8 => HintingPhase::Disabled,
                    (_, true) => HintingPhase::SlowDraw,
                    (_, false) => HintingPhase::Enabled,
                };
                Some(next as u8)
            })
            .is_ok_and(|previous| slow && previous == HintingPhase::SlowDraw as u8)
    }
}

impl AsRef<[u8]> for FontBytes {
    fn as_ref(&self) -> &[u8] {
        match self {
            Self::Static(bytes) => bytes,
            Self::Owned(storage) => storage.as_slice(),
        }
    }
}
pub struct FontFace {
    pub(super) id: u32,
    pub(super) index: u32,
    pub(super) bytes: FontBytes,
    pub hb: harfrust::Font,
    pub coords: Vec<([u8; 4], f32)>,
    pub(super) location: Location,

    pub family: String,
    pub legacy_family: String,
    pub style: String,
    pub local_names: Vec<LocalName>,
    pub(super) postscript: Option<String>,
    pub(super) full_name: Option<String>,
    pub italic: bool,
    pub weight: f32,

    /// Design-unit measurements. Descent is a positive distance below the baseline.
    pub upem: f64,
    pub ascent: f64,
    pub descent: f64,
    pub avg_char_width: f64,
    pub x_height: f64,
    pub cap_height: f64,
    pub(crate) color_tables: OnceLock<bool>,
    pub(crate) line_metrics: OnceLock<(f64, f64)>,
    pub(crate) math_table: OnceLock<Option<Arc<crate::math::MathTable>>>,
    pub(super) bmp: OnceLock<Box<[u64]>>,
    pub(super) glyph_styles: OnceLock<GlyphStyles>,
    pub(super) outline_hinter: OnceLock<Option<HintingInstance>>,
    pub(super) retired: AtomicBool,
    pub(super) hinting: HintingState,
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) hint_strike: std::time::Duration,
}

impl std::fmt::Debug for FontFace {
    fn fmt(&self, out: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        out.write_str("FontFace(")?;
        out.write_str(&self.family)?;
        out.write_str(" ")?;
        out.write_str(&self.style)?;
        out.write_str(")")
    }
}

#[derive(Debug, Clone)]
pub struct FaceRef(Arc<FontFace>);
impl std::ops::Deref for FaceRef {
    type Target = FontFace;
    fn deref(&self) -> &Self::Target {
        self.0.as_ref()
    }
}
impl PartialEq for FaceRef {
    fn eq(&self, rhs: &Self) -> bool {
        Arc::ptr_eq(&self.0, &rhs.0) || self.id() == rhs.id()
    }
}
impl FaceRef {
    pub fn of(source: &Arc<FontFace>) -> Self {
        Self(source.clone())
    }
    pub fn get(&self) -> &FontFace {
        self
    }
    pub(crate) fn upgrade(source: &Weak<FontFace>) -> Option<Self> {
        Some(Self(source.upgrade()?))
    }
    pub(crate) fn downgrade(&self) -> Weak<FontFace> {
        Arc::downgrade(&self.0)
    }
}

pub struct UnscaledMetrics<'a> {
    glyphs: Option<skrifa::metrics::GlyphMetrics<'a>>,
    half_em: f64,
}
impl UnscaledMetrics<'_> {
    pub fn advance(&self, gid: u32) -> f64 {
        let id = GlyphId::new(gid);
        let width = self.glyphs.as_ref().and_then(|table| table.advance_width(id));
        width.map_or(self.half_em, f64::from)
    }
}

impl FontFace {
    pub fn id(&self) -> u32 {
        self.id
    }
    pub fn index(&self) -> u32 {
        self.index
    }
    pub fn data(&self) -> &[u8] {
        self.bytes.as_ref()
    }
    pub fn location(&self) -> LocationRef<'_> {
        LocationRef::from(&self.location)
    }
    pub fn skrifa(&self) -> Option<FontRef<'_>> {
        let bytes = self.bytes.as_ref();
        FontRef::from_index(bytes, self.index).ok()
    }
    pub fn is_variable(&self) -> bool {
        !self.coords.is_empty()
    }
    pub fn units_per_em(&self) -> f64 {
        self.upem
    }
    pub fn vertical_metrics(&self) -> (f64, f64) {
        (self.ascent, self.descent)
    }
    pub fn unscaled_metrics(&self) -> UnscaledMetrics<'_> {
        let glyphs = self.skrifa().map(|font| font.glyph_metrics(Size::unscaled(), self.location()));
        UnscaledMetrics { glyphs, half_em: self.units_per_em() / 2. }
    }
    pub fn advance(&self, gid: u32) -> f64 {
        // OpenType stores the glyph count in an unsigned 16-bit field.
        // Synthetic IDs outside that range cannot name an advance record.
        if gid < u32::from(u16::MAX) {
            return self.unscaled_metrics().advance(gid);
        }
        self.units_per_em() * 0.5
    }
    pub fn named(&self, query: &str) -> bool {
        [Some(self.family.as_str()), Some(&self.legacy_family), self.full_name.as_deref(), self.postscript.as_deref()]
            .into_iter()
            .flatten()
            .any(|alias| alias.eq_ignore_ascii_case(query))
    }
    fn mapped(&self, c: char) -> Option<GlyphId> {
        self.skrifa()?.charmap().map(c)
    }
    pub fn glyph_for(&self, c: char) -> u32 {
        self.mapped(c).unwrap_or_default().to_u32()
    }
    pub fn chars(&self) -> Vec<(char, u32)> {
        let mut result = Vec::new();
        if let Some(font) = self.skrifa() {
            for (code, id) in font.charmap().mappings() {
                if let Some(ch) = char::from_u32(code) {
                    result.push((ch, id.to_u32()));
                }
            }
            if !result.is_sorted_by_key(|entry| entry.0) {
                result.sort_unstable_by_key(|entry| entry.0);
            }
            result.dedup_by_key(|entry| entry.0);
        }
        result
    }
    pub fn covers(&self, c: char) -> bool {
        let code = c as usize;
        if code > u16::MAX as usize {
            return self.mapped(c).is_some();
        }
        let mask = self.bmp.get_or_init(|| {
            let mut blocks = vec![0u64; 1 << 10];
            if let Some(font) = self.skrifa() {
                for (value, _) in font.charmap().mappings() {
                    if let Some(bits) = blocks.get_mut((value >> 6) as usize) {
                        *bits |= 1u64 << (value & 63);
                    }
                }
            }
            blocks.into_boxed_slice()
        });
        mask[code >> 6] & (1u64 << (code & 63)) != 0
    }
    pub fn has_layout_tables(&self) -> bool {
        matches!(self.skrifa(),Some(font) if font.gsub().is_ok())
    }
    pub fn is_east_asian(&self) -> bool {
        self.skrifa().as_ref().is_some_and(east_asian_font)
    }
    pub fn is_serif(&self) -> bool {
        if let Some(serif) = classify_name(&self.family) {
            return serif;
        }
        let Some(font) = self.skrifa() else {
            return false;
        };
        let Ok(os) = font.os2() else {
            return false;
        };
        match os.s_family_class().to_be_bytes()[0] {
            1..=5 | 7 => true,
            8 => false,
            _ => matches!(os.panose_10().get(..2), Some([2, 2..=10])),
        }
    }
}

// Recognize words in concatenated family names as well as normal spaced names.
// A sans marker in "Sans Serif" takes precedence over a later serif marker.
fn classify_name(family: &str) -> Option<bool> {
    fn classify(token: &str) -> Option<bool> {
        match token {
            "aptos" | "arial" | "calibri" | "carlito" | "dotum" | "gothic" | "gulim" | "hei" | "heiti" | "helvetica" | "inter" | "malgun"
            | "meiryo" | "pingfang" | "sans" | "segoe" | "simhei" | "tahoma" | "verdana" | "yahei" | "zenhei" => Some(false),
            "baskerville" | "batang" | "bookman" | "caladea" | "cambria" | "century" | "fangsong" | "garamond" | "georgia" | "ming" | "mingti"
            | "mincho" | "nsimsun" | "palatino" | "serif" | "simsun" | "song" | "songti" | "sun" | "times" | "tinos" => Some(true),
            _ => None,
        }
    }
    let mut combined = String::with_capacity(family.len().min(128));
    let mut positive = false;
    for word in family.split(|c: char| !c.is_alphanumeric()).filter(|s| !s.is_empty()) {
        let mut letters = word.chars().peekable();
        let mut prior = None::<char>;
        let mut start = combined.len();
        while let Some(ch) = letters.next() {
            if let Some(prev) = prior {
                let upper = ch.is_uppercase();
                let new_word = upper && (prev.is_lowercase() || prev.is_uppercase() && letters.peek().is_some_and(|next| next.is_lowercase()));
                if new_word || prev.is_numeric() != ch.is_numeric() {
                    match classify(&combined[start..]) {
                        Some(false) => return Some(false),
                        Some(true) => positive = true,
                        None => (),
                    }
                    start = combined.len();
                }
            }
            combined.push(ch.to_ascii_lowercase());
            prior = Some(ch);
        }
        match classify(&combined[start..]) {
            Some(false) => return Some(false),
            Some(true) => positive = true,
            None => (),
        }
    }
    classify(&combined).or(positive.then_some(true))
}

pub(super) const OUTLINE_CACHE_MAX: usize = 1 << 14;
pub(super) const HINTED_CACHE_MAX: usize = 1 << 13;
pub(super) const HINTER_CACHE_MAX: usize = 128;
pub(super) const HINT_PPEM: std::ops::RangeInclusive<f32> = 4.0..=96.0;
#[cfg(not(target_arch = "wasm32"))]
// One glyph should not consume more than one 60 Hz display frame.
pub(super) const HINT_DRAW_BUDGET: std::time::Duration = std::time::Duration::from_nanos(1_000_000_000 / 60);
const HINT_WORKSPACE: usize = 256 * 1024;

thread_local! {
    static OUTLINE_WORKSPACE: RefCell<Vec<u8>> = const { RefCell::new(Vec::new()) };
}

fn shared_workspace<T>(size: usize, mut draw: impl FnMut(Option<&mut [u8]>) -> T) -> T {
    // Small draws already use the rasterizer's stack buffer.
    if size <= 16 * 1024 || size > HINT_WORKSPACE {
        return draw(None);
    }
    let reused = OUTLINE_WORKSPACE.try_with(|cell| {
        let mut buffer = cell.try_borrow_mut().ok()?;
        if buffer.len() < size {
            buffer.resize(size.next_power_of_two(), 0);
        }
        // The rasterizer's default scratch is zero-initialized for every glyph.
        let scratch = &mut buffer[..size];
        scratch.fill(0);
        Some(draw(Some(scratch)))
    });
    reused.ok().flatten().unwrap_or_else(|| draw(None))
}

/// All path operators share one budget. Overflow invalidates the whole outline.
pub(super) struct FlipPen {
    pub(super) path: BezPath,
    pub(super) room: usize,
    pub(super) hinted: bool,
    pub(super) over: bool,
}
impl FlipPen {
    fn new(room: usize, hinted: bool) -> Self {
        Self { room, path: BezPath::new(), hinted, over: false }
    }
    fn emit(&mut self, op: PathEl) {
        if self.room == 0 || self.over {
            self.over = true;
            return;
        }
        self.room -= 1;
        self.path.push(op);
    }
}

fn down(x: f32, y: f32) -> Point {
    Point::new(x.into(), f64::from(-y))
}
impl OutlinePen for FlipPen {
    fn close(&mut self) {
        self.emit(PathEl::ClosePath);
    }
    fn move_to(&mut self, x: f32, y: f32) {
        self.emit(PathEl::MoveTo(down(x, y)));
    }
    fn line_to(&mut self, x: f32, y: f32) {
        self.emit(PathEl::LineTo(down(x, y)));
    }
    fn quad_to(&mut self, a: f32, b: f32, x: f32, y: f32) {
        self.emit(PathEl::QuadTo(down(a, b), down(x, y)));
    }
    fn curve_to(&mut self, a: f32, b: f32, c: f32, d: f32, x: f32, y: f32) {
        self.emit(PathEl::CurveTo(down(a, b), down(c, d), down(x, y)));
    }
}

impl FontFace {
    pub fn glyph_outline(&self, gid: u32) -> BezPath {
        match self.glyph_outline_capped(gid, usize::MAX) {
            Some(outline) => outline,
            None => BezPath::new(),
        }
    }
    pub fn glyph_outline_capped(&self, gid: u32, max_elements: usize) -> Option<BezPath> {
        let result = self.draw_outline(gid, max_elements);
        if result.over { None } else { Some(result.path) }
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn count_hinted(&self, slow: bool) -> bool {
        // Tolerate an isolated delay. Two consecutive missed budgets switch the
        // current face to unhinted drawing, regardless of older activity.
        self.hinting.record(slow)
    }

    pub(super) fn hinting_disabled(&self) -> bool {
        self.hinting.disabled()
    }

    pub(super) fn retire(&self) {
        self.retired.store(true, Ordering::Release);
    }

    pub(super) fn is_retired(&self) -> bool {
        self.retired.load(Ordering::Acquire)
    }

    pub(super) fn draw_outline(&self, gid: u32, limit: usize) -> FlipPen {
        let mut result = FlipPen::new(limit, false);
        let Some(font) = self.skrifa() else {
            return result;
        };
        let Some(glyph) = font.outline_glyphs().get(GlyphId::new(gid)) else {
            return result;
        };
        let needed = glyph.draw_memory_size(Hinting::Embedded);
        if !self.hinting_disabled()
            && needed <= HINT_WORKSPACE
            && let Some(interpreter) = self.hinter()
        {
            result.hinted = true;
            #[cfg(not(target_arch = "wasm32"))]
            let clock = std::time::Instant::now();
            let drawn = shared_workspace(needed, |buffer| glyph.draw(DrawSettings::hinted(interpreter, false).with_memory(buffer), &mut result));
            #[cfg(not(target_arch = "wasm32"))]
            if self.count_hinted(clock.elapsed() > self.hint_strike) {
                log::warn!("Disabling slow font interpreter for {:?}", self.family);
            }
            if !self.hinting_disabled() && drawn.is_ok() {
                return result;
            }
            // Discard partial pen output before retrying without instructions.
            result = FlipPen::new(limit, false);
        }
        let unhinted = shared_workspace(glyph.draw_memory_size(Hinting::None), |buffer| {
            glyph.draw(DrawSettings::unhinted(Size::unscaled(), self.location()).with_memory(buffer), &mut result)
        });
        if let Err(problem) = unhinted {
            log::warn!("Glyph {gid} in {:?} could not be drawn: {problem}", self.family);
            result.path = BezPath::new();
        }
        result
    }

    fn interpreter_allowed(font: &FontRef<'_>) -> bool {
        let Ok(limits) = font.maxp() else { return false };
        limits.max_stack_elements().unwrap_or_default() <= 4096 && limits.max_twilight_points().unwrap_or_default() <= 1024
    }
    fn rasterizer(&self, screen: Option<f32>) -> Option<HintingInstance> {
        let font = self.skrifa()?;
        let outlines = font.outline_glyphs();
        let mono = outlines.require_interpreter();
        if mono && !Self::interpreter_allowed(&font) {
            return None;
        }
        if !mono && screen.is_none() {
            return None;
        }
        let engine = if !mono && outlines.format() == Some(OutlineGlyphFormat::Glyf) {
            let styles = self.glyph_styles.get_or_init(|| GlyphStyles::new(&outlines));
            Engine::Auto(Some(styles.clone()))
        } else {
            Engine::Interpreter
        };
        let target =
            if mono { Target::Mono } else { Target::Smooth { preserve_linear_metrics: true, symmetric_rendering: true, mode: SmoothMode::Light } };
        let size = Size::new(screen.unwrap_or(self.upem as f32));
        HintingInstance::new(&outlines, size, self.location(), HintingOptions { engine, target }).ok()
    }
    pub(super) fn hinter(&self) -> Option<&HintingInstance> {
        self.outline_hinter.get_or_init(|| self.rasterizer(None)).as_ref()
    }
    pub(super) fn screen_hinter(&self, ppem: f32) -> Option<HintingInstance> {
        if !HINT_PPEM.contains(&ppem) || self.hinting_disabled() {
            return None;
        }
        self.rasterizer(Some(ppem))
    }
    pub(super) fn hinted_glyph_outline(&self, gid: u32, hinter: &HintingInstance) -> Option<BezPath> {
        if self.hinting_disabled() {
            return None;
        }
        let font = self.skrifa()?;
        let glyph = font.outline_glyphs().get(GlyphId::new(gid))?;
        let needed = glyph.draw_memory_size(Hinting::Embedded);
        if needed > HINT_WORKSPACE {
            return None;
        }
        let mut output = FlipPen::new(usize::MAX, true);
        #[cfg(not(target_arch = "wasm32"))]
        let clock = std::time::Instant::now();
        let result = shared_workspace(needed, |buffer| glyph.draw(DrawSettings::hinted(hinter, false).with_memory(buffer), &mut output));
        #[cfg(not(target_arch = "wasm32"))]
        self.count_hinted(clock.elapsed() > self.hint_strike);
        if self.hinting_disabled() {
            return None;
        }
        result.ok()?;
        Some(output.path)
    }
}

#[cfg(test)]
mod tests {
    use super::classify_name;
    #[test]
    fn family_class_respects_word_boundaries() {
        for sample in ["STHeiti", "BIZ UDPGothic", "MS PGothic", "Microsoft YaHei", "SimHei", "WenQuanYi Zen Hei", "Source Sans 3", "Sans Serif"] {
            assert_eq!(classify_name(sample), Some(false), "{sample}");
        }
        for sample in ["SimSun", "NSimSun", "BIZ UDPMincho", "MS PMincho", "Shippori Mincho", "Source Serif 4", "Heisei Mincho"] {
            assert_eq!(classify_name(sample), Some(true), "{sample}");
        }
        assert_eq!(classify_name("Sunflower"), None);
    }
}
