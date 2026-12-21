//! Background page rasterization.
//!
//! A `RenderPool` parses lazily once and shares that immutable parser between workers. Render
//! caches stay worker-local. Requests carry a caller tag that is echoed back.
//!
//! **Robustness:** every page render runs under `catch_unwind`. A panic inside the renderer on a
//! malformed page yields an error and permanently retires the pool's shared parser generation.
//! Workers discard its caches/results and fall back to private parsers. There is no shared
//! rebuild loop, and a timed-out shared initialization is never started again in that pool.

use std::panic::{AssertUnwindSafe, catch_unwind};
#[cfg(not(target_arch = "wasm32"))]
use std::sync::atomic::AtomicBool;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::SyncSender;
#[cfg(not(target_arch = "wasm32"))]
use std::sync::mpsc::{Receiver, sync_channel};

#[cfg(test)]
mod radial_softmask_tests;
mod work_queue;
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use work_queue::{ResultReceiver, WorkQueue};

use craft_pdf::interpret::font::{FontData, FontQuery};
use craft_pdf::interpret::hayro_cmap::CidFamily;
use craft_pdf::interpret::{ExtendedWarning, InterpreterSettings, InterpreterWarning};
use craft_pdf::raster::{self as shared_raster, Options as RasterOptions, RenderCache};
use craft_pdf::syntax::Pdf;
#[cfg(test)]
use hayro::vello_cpu::color::palette::css::WHITE;
#[cfg(test)]
use hayro::{RenderSettings, render_into};

use crate::{Pixels, ReadingColors};

mod pool;

use pool::lock;
#[cfg(test)]
use pool::{BusyPublishGate, ParseGate, ParserState, PoolParser, RenderGate, Shared, same_request, worker, worker_settings};
pub use pool::{RenderPool, Retiring};

/// Monotonic-ish timer that is safe on wasm32 (where `std::time::Instant` panics).
#[derive(Clone, Copy)]
struct Stopwatch(#[cfg(not(target_arch = "wasm32"))] std::time::Instant);

impl Stopwatch {
    fn start() -> Self {
        Self(
            #[cfg(not(target_arch = "wasm32"))]
            std::time::Instant::now(),
        )
    }
    fn millis(self) -> u32 {
        #[cfg(target_arch = "wasm32")]
        {
            0
        }
        #[cfg(not(target_arch = "wasm32"))]
        {
            u32::try_from(self.0.elapsed().as_millis()).unwrap_or(u32::MAX)
        }
    }
}
/// Per-document rendering configuration.
#[derive(Clone, Debug, Default)]
pub struct RenderConfig {
    /// User or owner password for encrypted documents.
    pub password: Option<Arc<str>>,
    /// Layer (optional content group) visibility overrides: (object number, generation, visible).
    pub layers: Arc<Vec<(i32, i32, bool)>>,
    /// View ▸ Hide all comments: markup annotations aren't drawn (fields and links still are).
    pub hide_comments: bool,
    /// Annotations shown or hidden for viewing in place of their Hidden and NoView flags (object
    /// number, generation, shown): fields a document's page actions and timers showed or hid
    /// (an animation's frames). Display only; the document never changes.
    pub annotations: Arc<Vec<(i32, i32, bool)>>,
    /// Annotations drawn with a form XObject as their normal appearance (object number and
    /// generation of the annotation, then of the form): push buttons a document's page actions
    /// and timers gave another icon (`buttonSetIcon`, an animation's frames). Display only; the
    /// document never changes.
    pub appearances: Arc<Vec<(i32, i32, i32, i32)>>,
    /// Refuse a whole-page raster that would be reduced by the renderer's hard size caps.
    /// Tiled requests remain available for pages that exceed those caps. Both modes refuse
    /// a raster whose rounded integer dimensions exceed the final pixel-allocation budget.
    pub reject_oversize: bool,
    /// View ▸ Reading colours: solid text and line-art paints are remapped for readability and
    /// the page clears to the setting's background. Display only; the document never changes.
    pub reading_colors: ReadingColors,
    /// The page clears to transparent instead of white (or the reading background): for a page
    /// holding only what is laid over another raster, such as a comment while it is dragged.
    pub transparent: bool,
    /// Draw a CID font of an Adobe CJK collection that the PDF does not embed with one face already
    /// installed on this machine (see `system_font`). Off by default and on only for on-screen
    /// viewer and preview rasters: exports, printing and OCR render without it, so nothing drawn with an
    /// installed font is saved or printed (licences.md; docs/development.md "Fonts and attribution").
    pub system_fonts: bool,
    /// The render is output for printing (print as image): the configuration's auto state for
    /// the View event (ISO 32000-2 §8.11.4.4) is not applied, since printing is not viewing.
    pub for_print: bool,
    /// Steps of JBIG2 decoding a render may take across the page's images, instead of the usual
    /// `hayro_syntax::MAX_PAGE_JBIG2_WORK`. Those past it aren't drawn, like an image that can't
    /// be decoded.
    pub jbig2_work: Option<u64>,
    /// Layer visibility overrides for print-preview rasters ([`PRINT_TAG`]), when the document
    /// prints its layers differently from how they are shown (the Print event's auto state, ISO
    /// 32000-2 §8.11.4.4): the preview shows the page as it prints. `None`: previews use `layers`.
    pub print_layers: Option<Arc<Vec<(i32, i32, bool)>>>,
}

#[derive(Debug, PartialEq)]
enum JapaneseFace {
    Mincho,
    Gothic { bold: bool },
}

impl RenderConfig {
    #[must_use]
    pub fn on_screen(mut self) -> Self {
        self.system_fonts = true;
        self
    }
    fn settings(&self) -> InterpreterSettings {
        let mut opts = InterpreterSettings::default();
        let system = self.system_fonts;
        let fallback = opts.font_resolver;
        opts.font_resolver = Arc::new(move |q| {
            if let Some(face) = japanese_fallback(q) {
                return Some(face);
            }
            if system && let Some(face) = system_fallback(q) {
                return Some(face);
            }
            fallback(q)
        });
        opts.ocg_overrides = Arc::clone(&self.layers);
        opts.annotation_overrides = Arc::clone(&self.annotations);
        opts.appearance_overrides = Arc::clone(&self.appearances);
        opts.view_auto_state = !self.for_print;
        opts.hide_comments = self.hide_comments;
        if let Some(budget) = self.jbig2_work {
            opts.jbig2_work = budget;
        }
        opts
    }
}
fn japanese_face(name: &str, serif: bool, bold: bool) -> JapaneseFace {
    let s = name.to_ascii_lowercase();
    let sans = ["goth", "kaku", "maru", "kozgo"].iter().any(|part| s.contains(part));
    if s.contains("min") || serif && !sans { JapaneseFace::Mincho } else { JapaneseFace::Gothic { bold } }
}
fn japanese_fallback(query: &FontQuery) -> Option<(FontData, u32)> {
    let FontQuery::Fallback(info) = query else { return None };
    if !matches!(&info.character_collection.as_ref()?.family, CidFamily::AdobeJapan1) {
        return None;
    }
    let kind = japanese_face(info.post_script_name.as_deref().unwrap_or(""), info.is_serif, info.font_weight >= 600 || info.is_bold);
    let (family, style) = match kind {
        JapaneseFace::Gothic { bold: true } => ("BIZ UDPGothic", "Bold"),
        JapaneseFace::Gothic { bold: false } => ("BIZ UDPGothic", "Regular"),
        JapaneseFace::Mincho => ("BIZ UDMincho", "Regular"),
    };
    let faces = skaf_fonts::ui_japanese_fonts();
    let face = faces
        .iter()
        .find(|face| face.family == family && face.style == style)
        .copied()
        .or_else(|| if kind == JapaneseFace::Mincho { skaf_fonts::document_japanese_font() } else { faces.first().copied() })?;
    Some((Arc::new(face.bytes), 0))
}
fn system_fallback(query: &FontQuery) -> Option<(FontData, u32)> {
    match query {
        FontQuery::Fallback(info) => crate::system_font::fallback(info),
        _ => None,
    }
}
/// Hard cap on a rendered side, to bound memory at extreme zoom levels (tiling arrives in M3.3).
pub const MAX_SIDE: f32 = 8192.0;
/// Hard cap on rendered pixels per page (~64 MP ≈ 256 MB RGBA).
pub const MAX_PIXELS: f32 = 64.0e6;

/// What a request asks for.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
pub enum RequestKind {
    /// A raster of the page.
    #[default]
    Pixels,
    /// Render into a byte buffer for direct upload to BGRA display surfaces.
    Bgra,
    /// The page's text layer (glyphs with Unicode and boxes); `scale` is ignored.
    Text,
}

/// A region of a scaled page, in device pixels (for tiled rendering of large pages).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Tile {
    pub x: u32,
    pub y: u32,
    pub w: u32,
    pub h: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Default)]
pub struct RenderRequest {
    pub page: usize,
    pub kind: RequestKind,
    /// Render only this region (device pixels at `scale`). `None` renders the whole page.
    pub tile: Option<Tile>,
    /// Device pixels per PDF point.
    pub scale: f32,
    /// Caller-defined tag, echoed back (used for zoom generations / thumbnail vs page).
    pub tag: u64,
    /// Low-detail render for previews (page backdrops, thumbnails): images covering only a
    /// few device pixels are skipped. Never set it for a final render (tiles, whole pages,
    /// print, export): previews may differ by those pixels.
    pub preview: bool,
}

/// The tag bit of a print-preview raster. Such requests always render the document's true
/// colours, ignoring `RenderConfig::reading_colors`: a preview's job is fidelity to the
/// printout, and the print itself — imposed from the document — is never recoloured.
/// Installed-font fallback is also disabled, matching the output's font policy.
pub const PRINT_TAG: u64 = 1 << 60;

/// The reading colours a request renders with: print previews ([`PRINT_TAG`]) ignore the
/// document's setting and render with reading colours off.
fn request_reading(config: &RenderConfig, req: &RenderRequest) -> ReadingColors {
    match req.tag & PRINT_TAG {
        0 => config.reading_colors,
        _ => ReadingColors::default(),
    }
}
/// What a render that panicked or overran the watchdog is remembered by: its page and kind. Not
/// its scale, tile or tag: the canvas tags every zoom level and tile anew, so a wider key would
/// let one pathological page tie up a worker for the full watchdog limit per zoom and per tile
/// (exhausting worker replacements) and re-parse the document for every new request.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct RequestFailureKey {
    page: usize,
    kind: RequestKind,
}

impl From<RenderRequest> for RequestFailureKey {
    fn from(RenderRequest { page, kind, .. }: RenderRequest) -> Self {
        // Both pixel formats use the same interpreter and share the watchdog.
        Self { page, kind: if kind == RequestKind::Bgra { RequestKind::Pixels } else { kind } }
    }
}

#[derive(Debug)]
pub struct RenderedPage {
    pub request: RenderRequest,
    pub width: u32,
    pub height: u32,
    /// Premultiplied RGBA8, row-major. Empty when `error` is set.
    pub rgba: Pixels,
    /// Premultiplied BGRA8 for a successful Bgra request. All other requests leave this empty.
    pub bgra: Vec<u8>,
    /// Why the page could not be rendered (renderer panic, empty page box, …).
    pub error: Option<String>,
    /// For `RequestKind::Text`.
    pub text: Option<Arc<crate::text::PageText>>,
    /// Non-fatal conditions that made the result partial or otherwise noteworthy.
    pub warnings: Vec<RenderWarning>,
    pub millis: u32,
}

/// A non-fatal condition reported while interpreting a page.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RenderWarning {
    /// Content was left out at one of the renderer's limits: content past the page's
    /// decoded-content budget or its JBIG2 allowance, or a picture whose JBIG2 mask is past a
    /// decoder limit.
    ContentTruncated,
    /// A colour could not be computed (a colour space that cannot be read, or a Separation or
    /// DeviceN tint transform that cannot be evaluated) and was painted in a fallback colour.
    ColourFallback,
    /// An image's `/Indexed` colour space is malformed (ISO 32000-2 §8.6.6.3), so the image may be
    /// drawn wrongly or not at all. It is drawn recovered when it can be: indices past a lookup
    /// table shorter than m × (hival + 1) bytes in black, a `hival` past 255 taken as 255, a real
    /// one truncated, or (a `hival` below zero or not a number) the image in DeviceGray. With no
    /// lookup table at all (missing, not a string or a stream, or a stream that does not decode)
    /// it is not drawn. Reported once per page however many images it affects.
    MalformedIndexedImage,
    /// A Type 3 font without the `/Widths` it requires (ISO 32000-2 Table 110) was used; its
    /// glyphs were spaced by the widths their glyph procedures give.
    Type3WidthsMissing,
}

/// Counters for work performed by a renderer or render pool.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RenderStats {
    /// Number of parser construction attempts.
    pub parser_builds: u64,
    /// Number of pixel page interpretations, including tiled requests.
    pub page_interpretations: u64,
    /// Number of render requests accepted for processing.
    pub render_requests: u64,
    /// Number of requests that render only a tile.
    pub tile_requests: u64,
    /// Number of text-layer interpretations.
    pub text_interpretations: u64,
    /// Number of pixel rasterizations.
    pub rasterizations: u64,
}

#[derive(Default)]
struct AtomicRenderStats {
    parser_builds: AtomicU64,
    page_interpretations: AtomicU64,
    render_requests: AtomicU64,
    tile_requests: AtomicU64,
    text_interpretations: AtomicU64,
    rasterizations: AtomicU64,
}

impl AtomicRenderStats {
    fn record_request(&self, req: RenderRequest) {
        let increment = |counter: &AtomicU64| {
            counter.fetch_add(1, Ordering::Relaxed);
        };
        increment(&self.render_requests);
        if req.tile.is_some() {
            increment(&self.tile_requests);
        }
        if req.kind == RequestKind::Text {
            increment(&self.text_interpretations);
        } else {
            increment(&self.page_interpretations);
            increment(&self.rasterizations);
        }
    }
    fn snapshot(&self) -> RenderStats {
        let load = |slot: &AtomicU64| slot.load(Ordering::Relaxed);
        RenderStats {
            render_requests: load(&self.render_requests),
            text_interpretations: load(&self.text_interpretations),
            tile_requests: load(&self.tile_requests),
            parser_builds: load(&self.parser_builds),
            rasterizations: load(&self.rasterizations),
            page_interpretations: load(&self.page_interpretations),
        }
    }
}

pub fn effective_scale(width_pt: f32, height_pt: f32, scale: f32) -> f32 {
    let [w, h] = [width_pt, height_pt].map(|pt| pt.max(1.));
    let maximum = (MAX_SIDE / w.max(h)).min((MAX_PIXELS / (w * h)).sqrt()).max(f32::MIN_POSITIVE);
    if scale > 0. && scale < maximum { scale } else { maximum }
}
pub fn device_pixels(pt: f32, scale: f32) -> u32 {
    let size = pt * scale;
    if !size.is_finite() {
        return 1;
    }
    ((size - 0.01).ceil() as u32).max(1)
}

#[derive(Default)]
struct Output {
    width: u32,
    height: u32,
    rgba: Pixels,
    bgra: Vec<u8>,
    text: Option<Arc<crate::text::PageText>>,
}
type RenderResult = Result<Output, (String, bool)>;
fn raster_options(config: &RenderConfig, req: RenderRequest, w: f32, h: f32) -> Result<RasterOptions, String> {
    let n = req.page.saturating_add(1);
    if !w.is_finite() || !h.is_finite() || w.min(h) < 0.5 {
        return Err(format!("page {n} has an empty or invalid page box ({w}×{h} pt)"));
    }
    let (scale, size, offset) = if let Some(tile) = req.tile {
        let scale = if req.scale.is_finite() { req.scale.clamp(0.01, 400.) } else { 1. };
        (scale, [tile.w, tile.h].map(|s| s.clamp(1, 4096)), [tile.x as f32, tile.y as f32])
    } else {
        let limit = effective_scale(w, h, req.scale);
        if config.reject_oversize && (req.scale != limit || !req.scale.is_finite() || req.scale <= 0.) {
            return Err(format!("requested page {n} raster scale {} exceeds renderer limits (maximum scale {limit})", req.scale));
        }
        (limit, [w, h].map(|side| device_pixels(side, limit).min(MAX_SIDE as u32)), [0.; 2])
    };
    let reading = request_reading(config, &req).params;
    let mut background = [255; 4];
    if let Some(p) = reading {
        background[..3].copy_from_slice(&p.background);
    }
    if config.transparent {
        background.fill(0);
    }
    Ok(RasterOptions {
        scale: [scale; 2],
        size: Some(size),
        offset,
        background,
        color_replacement: reading.map(Into::into),
        ..RasterOptions::default()
    })
}
fn render_page<'a>(pdf: &'a Pdf, cache: &RenderCache<'a>, settings: &InterpreterSettings, config: &RenderConfig, req: RenderRequest) -> RenderResult {
    let n = req.page.saturating_add(1);
    let draw = || {
        let print = req.tag & PRINT_TAG != 0;
        let mut opts = settings.clone();
        let independent = print
            && (config.system_fonts
                || config.print_layers.is_some()
                || !opts.annotation_overrides.is_empty()
                || !opts.appearance_overrides.is_empty());
        if independent {
            if config.system_fonts {
                opts.font_resolver = RenderConfig::default().settings().font_resolver;
            }
            opts.appearance_overrides = Arc::default();
            opts.annotation_overrides = Arc::default();
            if let Some(layers) = &config.print_layers {
                opts.ocg_overrides = layers.clone();
            }
        }
        let missing = || (format!("page {n} does not exist"), false);
        if req.kind == RequestKind::Text {
            let text = crate::text::extract_page(pdf, req.page, &opts).ok_or_else(missing)?;
            return Ok(Output { text: Some(Arc::new(text)), ..Default::default() });
        }
        opts.preview = req.preview;
        opts.view_auto_state &= !print;
        let pages = pdf.pages();
        let page = pages.get(req.page).ok_or_else(missing)?;
        let (w, h) = page.render_dimensions();
        let options = raster_options(config, req, w, h).map_err(|s| (s, false))?;
        let size = shared_raster::dimensions(page, &options).map_err(|e| {
            if matches!(e, shared_raster::Error::OutputLimit) {
                let [x, y] = options.size.unwrap_or_default();
                (format!("page {n} raster size {x}x{y} exceeds renderer pixel limit"), false)
            } else {
                (e.to_string(), false)
            }
        })?;
        let [x, y] = size.map(|v| v as usize);
        let too_large = || (format!("page {n} is too large to render"), false);
        let mut output = Output { width: size[0], height: size[1], ..Default::default() };
        // GPUI owns a Vec<u8>. Render directly into that allocation so the UI
        // never has to copy a full page out of the word-aligned export buffer.
        let buffer = if req.kind == RequestKind::Bgra {
            let len = x.checked_mul(y).and_then(|count| count.checked_mul(4)).ok_or_else(too_large)?;
            output.bgra.try_reserve_exact(len).map_err(|_| too_large())?;
            output.bgra.resize(len, 0);
            output.bgra.as_mut_slice()
        } else {
            output.rgba = Pixels::zeroed(x, y).ok_or_else(too_large)?;
            output.rgba.bytes_mut()
        };
        let fresh = independent.then(RenderCache::new);
        match shared_raster::render_into(page, fresh.as_ref().unwrap_or(cache), &opts, &options, buffer) {
            Ok(_) => {
                for pixel in output.bgra.as_chunks_mut::<4>().0 {
                    pixel.swap(0, 2);
                }
                Ok(output)
            }
            Err(shared_raster::Error::BackendPanic) => Err((format!("renderer crashed on page {n}"), true)),
            Err(e) => Err((e.to_string(), false)),
        }
    };
    catch_unwind(AssertUnwindSafe(draw)).unwrap_or_else(|err| {
        let engine = if req.kind == RequestKind::Text { "text extraction" } else { "renderer" };
        Err((format!("{engine} crashed on page {n}: {}", panic_message(&err)), true))
    })
}

fn finish(request: RenderRequest, start: Stopwatch, result: RenderResult, warnings: Vec<RenderWarning>) -> RenderedPage {
    let (error, Output { width, height, rgba, bgra, text }) = match result {
        Ok(output) => (None, output),
        Err((why, _)) => (Some(why), Output::default()),
    };
    RenderedPage { request, error, width, height, rgba, bgra, text, warnings, millis: start.millis() }
}
fn warning_settings(settings: &InterpreterSettings, warnings: Arc<Mutex<Vec<RenderWarning>>>) -> InterpreterSettings {
    fn put(sink: &Mutex<Vec<RenderWarning>>, value: RenderWarning) {
        let mut list = lock(sink);
        if !list.contains(&value) {
            list.push(value);
        }
    }
    let mut result = settings.clone();
    let standard = Arc::clone(&warnings);
    result.warning_sink = Arc::new(move |w| {
        if matches!(w, InterpreterWarning::ContentTruncated) {
            put(&standard, RenderWarning::ContentTruncated)
        }
    });
    result.extended_warning_sink = Arc::new(move |w| {
        put(
            &warnings,
            match w {
                ExtendedWarning::Type3WidthsMissing => RenderWarning::Type3WidthsMissing,
                ExtendedWarning::MalformedIndexedImage => RenderWarning::MalformedIndexedImage,
                ExtendedWarning::ColorFallback => RenderWarning::ColourFallback,
            },
        )
    });
    result
}
fn take_warnings(warnings: &Mutex<Vec<RenderWarning>>) -> Vec<RenderWarning> {
    let mut sink = lock(warnings);
    std::mem::take(&mut *sink)
}
pub struct PageRenderer {
    bytes: Arc<Vec<u8>>,
    config: RenderConfig,
    settings: InterpreterSettings,
    pdf: Option<Pdf>,
    stats: AtomicRenderStats,
    warnings: Arc<Mutex<Vec<RenderWarning>>>,
}
impl PageRenderer {
    pub fn new(bytes: Arc<Vec<u8>>, config: RenderConfig) -> Self {
        let warnings = Arc::new(Mutex::new(vec![]));
        let settings = warning_settings(&config.settings(), warnings.clone());
        let stats = AtomicRenderStats { parser_builds: AtomicU64::new(1), ..Default::default() };
        Self { pdf: parse(&bytes, config.password.as_deref()), settings, config, bytes, stats, warnings }
    }
    pub fn page_count(&self) -> usize {
        self.pdf.as_ref().map_or(0, |p| p.pages().len())
    }
    pub fn stats(&self) -> RenderStats {
        self.stats.snapshot()
    }
    pub fn filtered_text(&mut self, page: usize, filter: crate::text::TextFilter) -> Result<crate::PageText, String> {
        let Some(doc) = self.pdf.as_ref() else { return Err("the document could not be parsed".to_owned()) };
        self.stats.text_interpretations.fetch_add(1, Ordering::Relaxed);
        match catch_unwind(AssertUnwindSafe(|| crate::text::extract_page_filtered(doc, page, &self.settings, filter))) {
            Ok(result) => result,
            Err(payload) => Err(format!("text extraction failed: {}", panic_message(&payload))),
        }
    }
    pub fn render(&mut self, req: RenderRequest) -> RenderedPage {
        let start = Stopwatch::start();
        lock(&self.warnings).clear();
        let output = if let Some(doc) = &self.pdf {
            self.stats.record_request(req);
            render_page(doc, &RenderCache::new(), &self.settings, &self.config, req)
        } else {
            Err(("the document could not be parsed".to_owned(), false))
        };
        if let Err((_, true)) = &output {
            self.stats.parser_builds.fetch_add(1, Ordering::Relaxed);
            self.pdf = parse(&self.bytes, self.config.password.as_deref());
        }
        finish(req, start, output, take_warnings(&self.warnings))
    }
}
fn parse(bytes: &Arc<Vec<u8>>, password: Option<&str>) -> Option<Pdf> {
    crate::backend::open(Arc::clone(bytes), password).ok()
}
pub(crate) fn panic_message(p: &Box<dyn std::any::Any + Send>) -> String {
    if let Some(s) = p.downcast_ref::<String>() {
        return s.to_owned();
    }
    p.downcast_ref::<&str>().copied().unwrap_or("unknown panic").into()
}
#[cfg(test)]
mod tests;
