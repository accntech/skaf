//! Baya PDF optical character recognition. All engines use validated RGBA
//! input and return words in image space. Mapping a word into PDF space
//! retains both basis vectors, including for rotated pages.
#![deny(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::unimplemented, clippy::todo, clippy::unreachable)]
pub mod addon_manifest;
#[cfg(not(target_arch = "wasm32"))]
pub mod addons;
pub mod confidence;
pub mod languages;
pub mod merge;
mod ocrs;
mod pitch;
pub mod preprocess;
#[cfg(not(target_arch = "wasm32"))]
pub mod tesseract;
mod tiles;
pub use baya_pdf_fonts::{TextPlan, helvetica_width};
pub use confidence::{ConfidenceBand, band_for, is_suspect, low_confidence};
pub use merge::{MergeStrategy, StrategyOutcome, mean_confidence, recognize_with_strategy, rover_merge};
pub use ocrs::{
    ALPHABET, DETECTION_MODEL, DETECTION_MODEL_SHA256, LANGUAGES, MODEL_PAIRS, Models, Ocr, OcrsRecognizer, RECOGNITION_MODEL,
    RECOGNITION_MODEL_SHA256,
};
use std::fmt::Write as _;
pub const MAX_SIDE: u32 = 10_000;
pub const MAX_PIXELS: u32 = 64_000_000;

pub fn tesseract_override() -> Option<std::ffi::OsString> {
    std::env::var_os("BAYA_PDF_TESSERACT").or_else(|| std::env::var_os("PDFOX_TESSERACT"))
}

#[derive(Debug, thiserror::Error)]
pub enum OcrError {
    #[error("No text recognition models were found. Reinstall Baya PDF or set BAYA_PDF_MODELS to the models folder.")]
    NoModels,
    #[error("loading {0}: {1}")]
    Load(String, String),
    #[error("text recognition failed: {0}")]
    Recognize(String),
    #[error("the image is empty")]
    EmptyImage,
    #[error("the image is larger than the {MAX_SIDE}-pixel side or {MAX_PIXELS}-pixel limit")]
    ImageTooLarge,
    #[error("the image buffer holds {got} bytes, expected {want} for {width}x{height} RGBA")]
    ImageSize { got: usize, want: usize, width: u32, height: u32 },
    #[error("the tesseract program is not available: {0}")]
    NoTesseract(String),
    #[error("tesseract did not finish within {0} seconds")]
    Timeout(u64),
    #[error("tesseract produced more than {0} bytes of output")]
    OutputTooLarge(u64),
    #[error("tesseract failed: {0}")]
    Process(String),
}
fn checked_len(width: u32, height: u32) -> Result<usize, OcrError> {
    if width.min(height) == 0 {
        return Err(OcrError::EmptyImage);
    }
    if width.max(height) > MAX_SIDE || width * height > MAX_PIXELS {
        return Err(OcrError::ImageTooLarge);
    }
    Ok((width * height * 4) as usize)
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OcrImage {
    width: u32,
    height: u32,
    rgba: Vec<u8>,
}
impl OcrImage {
    pub fn new(width: u32, height: u32, rgba: Vec<u8>) -> Result<Self, OcrError> {
        let want = checked_len(width, height)?;
        let got = rgba.len();
        if want != got {
            return Err(OcrError::ImageSize { width, height, want, got });
        }
        Ok(Self { width, height, rgba })
    }
    pub fn width(&self) -> u32 {
        self.width
    }
    pub fn height(&self) -> u32 {
        self.height
    }
    pub fn min_side(&self) -> u32 {
        self.width.min(self.height)
    }
    pub fn rgba(&self) -> &[u8] {
        &self.rgba
    }
    fn offset(&self, x: i64, y: i64) -> usize {
        let col = x.clamp(0, i64::from(self.width) - 1) as usize;
        let row = y.clamp(0, i64::from(self.height) - 1) as usize;
        (row * self.width as usize + col) * 4
    }
    pub fn byte(&self, x: f64, y: f64, ch: usize) -> u8 {
        if ch > 3 {
            return 255;
        }
        self.rgba[self.offset(x.round() as i64, y.round() as i64) + ch]
    }
    pub fn gray(&self, x: i64, y: i64) -> Option<u8> {
        let pos = self.offset(x, y);
        Some(preprocess::luma(*self.rgba.get(pos..)?.first_chunk::<4>()?))
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Word {
    pub text: String,
    pub rect: [f32; 4],
    pub confidence: Option<f32>,
    pub source: String,
}
impl Word {
    pub fn new(text: impl Into<String>, rect: [f32; 4], source: &str) -> Self {
        Self { text: text.into(), rect, confidence: None, source: source.into() }
    }
    pub fn with_confidence(mut self, value: f32) -> Self {
        self.confidence = (!value.is_nan()).then(|| value.clamp(0., 100.));
        self
    }
}
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Line {
    pub words: Vec<Word>,
}
impl Line {
    pub fn text(&self) -> String {
        let mut s = String::new();
        for (i, w) in self.words.iter().enumerate() {
            if i != 0 {
                s.push(' ')
            }
            s.push_str(&w.text)
        }
        s
    }
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RecognizeOptions {
    pub language: String,
}
impl Default for RecognizeOptions {
    fn default() -> Self {
        Self { language: "en".into() }
    }
}
pub trait Recognizer: Send + Sync {
    fn id(&self) -> &'static str;
    fn available(&self) -> bool;
    fn languages(&self) -> Vec<(String, String)>;
    fn recognize(&self, image: &OcrImage, options: &RecognizeOptions) -> Result<Vec<Line>, OcrError>;
}
#[derive(Clone, Debug, PartialEq)]
pub struct PlacedWord {
    pub text: String,
    pub origin: [f64; 2],
    pub across: [f64; 2],
    pub up: [f64; 2],
    pub confidence: Option<f32>,
    pub source: String,
}
impl PlacedWord {
    pub fn place(word: &Word, to_user: impl Fn(f32, f32) -> [f64; 2]) -> Self {
        let [l, t, r, b] = word.rect;
        let origin = to_user(l, b);
        let delta = |[x, y]: [f64; 2]| [x - origin[0], y - origin[1]];
        Self {
            text: word.text.clone(),
            origin,
            across: delta(to_user(r, b)),
            up: delta(to_user(l, t)),
            source: word.source.clone(),
            confidence: word.confidence,
        }
    }
}

const BOX_EM: f64 = 0.93;
const DESCENT: f64 = 0.21;
const CAP_HEIGHT: f64 = 0.718;
const X_HEIGHT: f64 = 0.523;
fn ink_extent(s: &str) -> (f64, f64) {
    let mut height = 0.0_f64;
    let mut lower = 0.;
    for c in s.chars() {
        if c.is_uppercase() || c.is_ascii_digit() || "bdfhklt".contains(c) {
            height = CAP_HEIGHT
        } else if c.is_lowercase() {
            height = height.max(X_HEIGHT)
        }
        if "gjpqy".contains(c) {
            lower = -DESCENT;
        }
    }
    if height == 0. { (BOX_EM - DESCENT, -DESCENT) } else { (height, lower) }
}
fn num(x: f64) -> String {
    if x.abs() < 0.0000005 {
        return "0".into();
    }
    let mut s = format!("{x:.6}");
    s.truncate(s.trim_end_matches('0').trim_end_matches('.').len());
    s
}
fn resource_key(s: &str) -> String {
    let mut safe = String::with_capacity(s.len());
    for byte in s.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_') {
            safe.push(char::from(byte));
        } else {
            let _ = write!(safe, "#{byte:02X}");
        }
    }
    safe
}
/// Emit both types of text layer through a single mapping from font
/// coordinates to the placed word. Never write invalid PDF numbers.
fn emit(words: &[PlacedWord], plan: &TextPlan, offset: usize, visible: bool) -> Vec<u8> {
    let mut data = if visible { b"/OCR BMC\nq\nBT\n0 Tr\n".to_vec() } else { b"/OCR BMC\nq\nBT\n3 Tr\n/PCHelv 1 Tf\n".to_vec() };
    let mut previous = (!visible).then_some(("PCHelv", 1.));
    for (i, word) in words.iter().enumerate() {
        let [x, y] = word.origin;
        let [dx, dy] = word.across;
        let [ux, uy] = word.up;
        let w = dx.hypot(dy);
        let h = ux.hypot(uy);
        if word.text.is_empty() || w <= 0. || h <= 0. || ![w, h, x, y].into_iter().all(f64::is_finite) {
            continue;
        }
        let encoding = plan.encoding(offset.saturating_add(i));
        let embedded = !encoding.is_empty() && plan.registered(encoding);
        let advance = if embedded { plan.advance_of(encoding) } else { helvetica_width(&word.text, 1.) };
        if advance <= 0. || !advance.is_finite() {
            continue;
        }
        let (top, bottom) = if visible || embedded { (BOX_EM - DESCENT, -DESCENT) } else { ink_extent(&word.text) };
        let size = if visible { h / BOX_EM } else { 1. };
        let yscale = top - bottom;
        let horiz = if visible { w } else { advance };
        let vert = if visible { h } else { yscale };
        let percent = w / advance / size * 100.;
        if visible && (!percent.is_finite() || !size.is_finite()) {
            continue;
        }
        let mut remaining = encoding;
        let mut cursor = 0.;
        loop {
            let (name, bytes) = if embedded {
                let Some(&(face, _)) = remaining.first() else { break };
                let len = remaining.iter().take_while(|pair| pair.0 == face).count();
                let Some(font) = plan.fonts.get(face) else { break };
                let (part, rest) = remaining.split_at(len);
                remaining = rest;
                (font.name.as_str(), part.iter().map(|pair| pair.1).collect::<Vec<u8>>())
            } else {
                ("PCHelv", baya_pdf_fonts::win_ansi(&word.text))
            };
            let matrix = [
                dx / horiz,
                dy / horiz,
                ux / vert,
                uy / vert,
                x + dx * cursor / advance - ux * bottom / yscale,
                y + dy * cursor / advance - uy * bottom / yscale,
            ];
            if !matrix.iter().all(|v| v.is_finite()) {
                break;
            }
            if previous != Some((name, size)) {
                data.extend_from_slice(format!("/{} {} Tf ", resource_key(name), num(size)).as_bytes());
                previous = Some((name, size));
            }
            if visible {
                data.extend_from_slice(format!("{} Tz ", num(percent)).as_bytes())
            }
            for value in matrix {
                data.extend_from_slice(num(value).as_bytes());
                data.push(b' ')
            }
            data.extend_from_slice(b"Tm ");
            data.extend(baya_pdf_fonts::literal(&bytes));
            data.extend_from_slice(b" Tj\n");
            if remaining.is_empty() || !embedded {
                break;
            }
            let n = encoding.len() - remaining.len();
            cursor += plan.advance_of(&encoding[n - bytes.len()..n]);
        }
    }
    data.extend_from_slice(b"ET\nQ\nEMC\n");
    data
}
pub fn visible_text_layer(words: &[PlacedWord], plan: &TextPlan) -> Vec<u8> {
    visible_text_layer_at(words, plan, 0)
}
pub fn visible_text_layer_at(words: &[PlacedWord], plan: &TextPlan, word_offset: usize) -> Vec<u8> {
    emit(words, plan, word_offset, true)
}
pub fn text_layer(words: &[PlacedWord], plan: &TextPlan) -> Vec<u8> {
    emit(words, plan, 0, false)
}

const MAX_JSON_WORDS: usize = 100_000;

/// Bound the number of arrays and scalar slots before allocating the decoded
/// result. JSON syntax, string escapes and numeric types are verified by serde.
fn within_word_budget(json: &str) -> bool {
    let (mut depth, mut lines, mut words, mut separators) = (0usize, 0, 0, 0);
    let mut bytes = json.bytes();
    while let Some(byte) = bytes.next() {
        match byte {
            b'"' => {
                while let Some(c) = bytes.next() {
                    match c {
                        b'"' => break,
                        b'\\' => {
                            bytes.next();
                        }
                        _ => {}
                    }
                }
            }
            b'{' | b'}' => return false,
            b'[' => {
                depth += 1;
                match depth {
                    1 => {}
                    2 => lines += 1,
                    3 => {
                        words += 1;
                        separators = 0;
                    }
                    _ => return false,
                }
                if lines > MAX_JSON_WORDS || words > MAX_JSON_WORDS {
                    return false;
                }
            }
            b']' => {
                if depth == 0 {
                    return false;
                }
                depth -= 1;
            }
            b',' if depth == 3 => {
                separators += 1;
                if separators > 5 {
                    return false;
                }
            }
            _ => {}
        }
    }
    depth == 0
}
pub fn lines_to_json(lines: &[Line]) -> String {
    let mut out = String::from("[");
    for (j, line) in lines.iter().enumerate() {
        if j > 0 {
            out.push(',')
        }
        out.push('[');
        for (i, w) in line.words.iter().enumerate() {
            if i > 0 {
                out.push(',')
            }
            let [x, y, r, b] = w.rect;
            let item = if let Some(c) = w.confidence {
                serde_json::to_string(&(&w.text, x, y, r, b, c))
            } else {
                serde_json::to_string(&(&w.text, x, y, r, b))
            };
            out.push_str(&item.unwrap_or_default());
        }
        out.push(']');
    }
    out.push(']');
    out
}
pub fn lines_from_json(json: &str, source: &str) -> Result<Vec<Line>, OcrError> {
    use serde_json::Value;
    let bad = || OcrError::Recognize("invalid or oversized OCR result".into());
    if json.len() > 64 << 20 || source.len() > 256 || !within_word_budget(json) {
        return Err(bad());
    }
    let records: Vec<Vec<Vec<Value>>> = serde_json::from_str(json).map_err(|_| bad())?;
    if records.len() > MAX_JSON_WORDS {
        return Err(bad());
    }
    let mut remaining = MAX_JSON_WORDS;
    let mut out = Vec::with_capacity(records.len());
    for row in records {
        remaining = remaining.checked_sub(row.len()).ok_or_else(bad)?;
        let mut line = Line { words: Vec::with_capacity(row.len()) };
        for mut raw in row {
            if !matches!(raw.len(), 5 | 6) {
                return Err(bad());
            }
            let Value::String(s) = raw[0].take() else { return Err(bad()) };
            let number = |i: usize| raw[i].as_f64().map(|v| v as f32).filter(|v| v.is_finite()).ok_or_else(bad);
            let mut word = Word::new(s, [number(1)?, number(2)?, number(3)?, number(4)?], source);
            if raw.len() == 6 {
                word = word.with_confidence(number(5)?);
            }
            line.words.push(word)
        }
        out.push(line)
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn places_words_through_the_mapping() {
        // 2 pixels per point, page 612 × 792, y flipped.
        let to_user = |x: f32, y: f32| [x as f64 / 2.0, 792.0 - y as f64 / 2.0];
        let w = PlacedWord::place(&Word::new("Hello", [100.0, 200.0, 300.0, 240.0], "ocrs"), to_user);
        assert_eq!(w.origin, [50.0, 672.0]);
        assert_eq!(w.across, [100.0, 0.0]);
        assert_eq!(w.up, [0.0, 20.0]);
        assert_eq!(w.source, "ocrs");
        assert_eq!(w.confidence, None);
    }

    /// Confidence and source survive placement.
    #[test]
    fn placed_words_carry_confidence_and_source() {
        let to_user = |x: f32, y: f32| [x as f64, y as f64];
        let w = Word::new("Hi", [1.0, 2.0, 3.0, 4.0], "tesseract").with_confidence(87.5);
        let p = PlacedWord::place(&w, to_user);
        assert_eq!(p.confidence, Some(87.5));
        assert_eq!(p.source, "tesseract");
    }

    /// The text layer is Helvetica in WinAnsiEncoding: every character the model can recognise
    /// must be one it can hold, or recognised text would be saved as `?`. A model with a wider
    /// alphabet (Chinese, for example) needs a text layer in another font first.
    #[test]
    fn the_model_alphabet_fits_the_text_layer_font() {
        assert_eq!(baya_pdf_fonts::first_undrawable(ALPHABET), None);
    }

    /// `with_confidence` is clamped to the documented 0–100 scale: negatives (and −inf) are 0,
    /// anything over 100 (and +inf) is 100, in-scale values pass through, and NaN means no
    /// confidence was reported — the same `None` unknown the unreporting engines carry.
    #[test]
    fn with_confidence_clamps_and_treats_nan_as_unknown() {
        let c = |v: f32| Word::new("w", [0.0; 4], "ocrs").with_confidence(v).confidence;
        assert_eq!(c(0.0), Some(0.0));
        assert_eq!(c(50.0), Some(50.0));
        assert_eq!(c(100.0), Some(100.0));
        assert_eq!(c(-1.0), Some(0.0), "negatives clamp to 0");
        assert_eq!(c(f32::NEG_INFINITY), Some(0.0));
        assert_eq!(c(150.0), Some(100.0), "over 100 clamps to 100");
        assert_eq!(c(f32::INFINITY), Some(100.0));
        assert_eq!(c(f32::NAN), None, "NaN is unknown, not a confidence");
        assert_eq!(c(f32::EPSILON), Some(f32::EPSILON), "in-scale values are untouched");
    }

    #[test]
    fn text_layer_is_invisible_text_fitted_to_each_box() {
        let w = PlacedWord { text: "Hi".into(), origin: [10.0, 20.0], across: [30.0, 0.0], up: [0.0, 9.3], confidence: None, source: "ocrs".into() };
        let s = String::from_utf8(text_layer(&[w], &TextPlan::default())).unwrap();
        assert!(s.contains("3 Tr") && s.contains("/PCHelv 1 Tf"), "{s}");
        let width = helvetica_width("Hi", 1.0);
        // "Hi" has no descender: its box spans the cap height, from the baseline up.
        assert!(s.contains(&format!("{} 0 0 {} 10 20 Tm (Hi) Tj", num(30.0 / width), num(9.3 / CAP_HEIGHT))), "{s}");
        assert!(s.starts_with("/OCR BMC") && s.ends_with("EMC\n"));
    }

    /// #3029: the layer's invisible rendering mode and font end with the layer. Every operator
    /// that sets them sits inside a `q … Q` pair that the layer closes itself, so content drawn
    /// after it on the page starts from the graphics state it had before.
    #[test]
    fn the_layer_restores_the_graphics_state_it_changes() {
        let w = PlacedWord { text: "Hi".into(), origin: [10.0, 20.0], across: [30.0, 0.0], up: [0.0, 9.3], confidence: None, source: "ocrs".into() };
        let s = String::from_utf8(text_layer(&[w], &TextPlan::default())).unwrap();
        let mut depth = 0_i32;
        for token in s.split_ascii_whitespace() {
            match token {
                "q" => depth += 1,
                "Q" => depth -= 1,
                "Tr" | "Tf" | "Tm" => assert!(depth > 0, "`{token}` outside q … Q in {s:?}"),
                _ => {}
            }
            assert!(depth >= 0, "unbalanced Q in {s:?}");
        }
        assert_eq!(depth, 0, "the layer leaves a q open: {s:?}");
    }

    /// A word box is tight around the ink, so the text's size and baseline come from the letters:
    /// capitals, lowercase without ascenders, descenders.
    #[test]
    fn the_text_is_as_tall_as_the_scanned_word() {
        assert_eq!(ink_extent("DT"), (CAP_HEIGHT, 0.0));
        assert_eq!(ink_extent("402337"), (CAP_HEIGHT, 0.0));
        assert_eq!(ink_extent("sun"), (X_HEIGHT, 0.0));
        assert_eq!(ink_extent("gap"), (X_HEIGHT, -DESCENT));
        assert_eq!(ink_extent("Gallus.Ze@camtel.cm"), (CAP_HEIGHT, 0.0));
        assert_eq!(ink_extent("Corporation"), (CAP_HEIGHT, -DESCENT));
        assert_eq!(ink_extent("--"), (BOX_EM - DESCENT, -DESCENT));
        let w = PlacedWord { text: "gap".into(), origin: [0.0, 100.0], across: [20.0, 0.0], up: [0.0, 7.3], confidence: None, source: "ocrs".into() };
        let s = String::from_utf8(text_layer(&[w], &TextPlan::default())).unwrap();
        let em = 7.3 / (X_HEIGHT + DESCENT);
        assert!(s.contains(&format!(" 0 0 {} 0 {} Tm (gap) Tj", num(em), num(100.0 + em * DESCENT))), "{s}");
    }

    /// A word whose box is not positive, finite geometry never reaches the content stream:
    /// NaN, infinite and zero-sized boxes are dropped, so the layer never carries non-finite
    /// numbers.
    #[test]
    fn text_layer_refuses_non_finite_and_degenerate_boxes() {
        let word = |across: [f64; 2], up: [f64; 2], origin: [f64; 2]| PlacedWord {
            text: "Hi".into(),
            origin,
            across,
            up,
            confidence: Some(90.0),
            source: "tesseract".into(),
        };
        for (why, w) in [
            ("NaN across", word([f64::NAN, 0.0], [0.0, 9.3], [0.0; 2])),
            ("NaN up", word([30.0, 0.0], [f64::NAN, 1.0], [0.0; 2])),
            ("inf up", word([30.0, 0.0], [0.0, f64::INFINITY], [0.0; 2])),
            ("inf origin", word([30.0, 0.0], [0.0, 9.3], [0.0, f64::INFINITY])),
            ("zero across", word([0.0, 0.0], [0.0, 9.3], [0.0; 2])),
            ("NaN origin", word([30.0, 0.0], [0.0, 9.3], [0.0, f64::NAN])),
        ] {
            let s = String::from_utf8(text_layer(&[w], &TextPlan::default())).unwrap();
            assert_eq!(s, "/OCR BMC\nq\nBT\n3 Tr\n/PCHelv 1 Tf\nET\nQ\nEMC\n", "{why}: {s}");
            assert!(!s.contains("NaN") && !s.contains("inf"), "{why}: {s}");
        }
    }

    /// The editable-text layer draws visible text whose horizontal scaling is an explicit
    /// percentage computed from real Helvetica metrics: `Tz` × natural advance = box width.
    #[test]
    fn visible_text_layer_scales_by_a_percentage_of_real_metrics() {
        let w = PlacedWord { text: "Hi".into(), origin: [10.0, 20.0], across: [40.0, 0.0], up: [0.0, 9.3], confidence: None, source: "ocrs".into() };
        let s = String::from_utf8(visible_text_layer(&[w], &TextPlan::default())).unwrap();
        assert!(s.contains("0 Tr"), "visible, not invisible: {s}");
        let size = 9.3 / BOX_EM;
        let natural = helvetica_width("Hi", size);
        let tz = 40.0 / natural * 100.0;
        assert!(s.contains(&format!("{} Tz", num(tz))), "{s}");
        assert!(s.contains("(Hi) Tj"), "{s}");
        assert!(s.starts_with("/OCR BMC") && s.ends_with("EMC\n"));
    }

    /// Degenerate boxes and words with no measurable width are skipped, never divide by zero.
    #[test]
    fn visible_text_layer_skips_degenerate_words() {
        let word = |across: [f64; 2], up: [f64; 2], text: &str| PlacedWord {
            text: text.into(),
            origin: [0.0; 2],
            across,
            up,
            confidence: None,
            source: "ocrs".into(),
        };
        let words = vec![
            word([0.0, 0.0], [0.0, 9.0], "flat"),
            word([10.0, 0.0], [0.0, 0.0], "short"),
            word([f64::NAN, 0.0], [0.0, 9.0], "nan"),
            word([10.0, 0.0], [0.0, 9.0], ""),
            word([10.0, 0.0], [0.0, 9.0], "Hi"),
        ];
        let s = String::from_utf8(visible_text_layer(&words, &TextPlan::default())).unwrap();
        assert_eq!(s.matches("Tj").count(), 1, "only the one drawable word is written: {s}");
    }

    /// A word whose ORIGIN is not finite never reaches the visible layer either: a NaN or
    /// infinite origin would put "NaN"/"inf" into the content stream.
    #[test]
    fn visible_text_layer_refuses_non_finite_origins() {
        let word =
            |origin: [f64; 2]| PlacedWord { text: "Hi".into(), origin, across: [10.0, 0.0], up: [0.0, 9.0], confidence: None, source: "ocrs".into() };
        for (why, origin) in [("NaN x", [f64::NAN, 100.0]), ("inf y", [10.0, f64::INFINITY]), ("NaN both", [f64::NAN; 2])] {
            let s = String::from_utf8(visible_text_layer(&[word(origin)], &TextPlan::default())).unwrap();
            assert!(!s.contains("NaN") && !s.contains("inf"), "{why}: {s}");
            assert_eq!(s.matches("Tj").count(), 0, "{why}: {s}");
        }
    }

    /// After a Type3 word the text state goes back to Helvetica: the Latin words around a
    /// planned word must not inherit its font.
    #[test]
    fn helvetica_is_restored_after_a_planned_word() {
        if baya_pdf_fonts::CRAFT_FONTS.is_empty() {
            eprintln!("skipping: built without craft-fonts (set CRAFT_FONTS_DIR to run it)");
            return;
        }
        let word = |text: &str| PlacedWord {
            text: text.into(),
            origin: [10.0, 20.0],
            across: [60.0, 0.0],
            up: [0.0, 9.3],
            confidence: None,
            source: "ocrs".into(),
        };
        let words = [word("Hi"), word("日本"), word("Ho")];
        let mut plan = TextPlan::for_words(["Hi", "日本", "Ho"]);
        for (i, font) in plan.fonts.iter_mut().enumerate() {
            font.name = format!("PCOcr{i}");
        }
        let s = String::from_utf8(text_layer(&words, &plan)).unwrap();
        assert!(s.contains("/PCOcr0 1 Tf"), "{s}");
        // The last Helvetica selection comes after the Type3 run, and the Latin word after it
        // is drawn in Helvetica, not left in the planned font.
        assert!(s.rfind("/PCOcr0 1 Tf").unwrap_or(0) < s.rfind("/PCHelv 1 Tf").unwrap_or(usize::MAX), "{s}");
        // The `Q` closes the `q … Q` scope that keeps `3 Tr` from leaking into later content.
        assert!(s.ends_with("Tm (Ho) Tj\nET\nQ\nEMC\n"), "{s}");
        // The visible layer restores Helvetica with the word's size.
        let v = String::from_utf8(visible_text_layer(&words, &plan)).unwrap();
        assert!(v.rfind("/PCOcr0").unwrap_or(0) < v.rfind("/PCHelv").unwrap_or(usize::MAX), "{v}");
        assert!(v.contains("(Ho) Tj"), "{v}");
    }

    /// Words with characters beyond WinAnsi draw in the plan's Type3 font, one run, with the
    /// same exact box fit as the Helvetica words (the matrix x-axis spans across / advance).
    #[test]
    fn planned_words_draw_in_their_font_with_the_same_exact_fit() {
        if baya_pdf_fonts::CRAFT_FONTS.is_empty() {
            eprintln!("skipping: built without craft-fonts (set CRAFT_FONTS_DIR to run it)");
            return;
        }
        let w =
            PlacedWord { text: "日本".into(), origin: [10.0, 20.0], across: [60.0, 0.0], up: [0.0, 9.3], confidence: None, source: "ocrs".into() };
        let mut plan = TextPlan::for_words(["日本"]);
        // The names the registrar (baya_pdf_edit::add_type3_fonts) fills in — this crate
        // cannot reach it, so the test sets them where it reads them.
        for (i, font) in plan.fonts.iter_mut().enumerate() {
            font.name = format!("PCOcr{i}");
        }
        let codes: Vec<u8> = plan.encoding(0).iter().map(|&(_, c)| c).collect();
        assert_eq!(codes.len(), 2, "{codes:?}");
        let total = plan.advance_of(plan.encoding(0));
        let s = String::from_utf8(text_layer(std::slice::from_ref(&w), &plan)).unwrap();
        assert!(s.contains("/PCOcr0 1 Tf"), "{s}");
        assert!(s.contains(&format!("{} 0 0 10 10 22.1 Tm ", num(60.0 / total))), "{s}");
        assert!(s.contains(&format!("Tm {} Tj\n", String::from_utf8_lossy(&baya_pdf_fonts::literal(&codes)))), "{s}");
        // The visible layer: size from the box height, Tz from the Type3's own advance.
        let v = String::from_utf8(visible_text_layer(std::slice::from_ref(&w), &plan)).unwrap();
        let size = 9.3 / BOX_EM;
        assert!(v.contains(&format!("/PCOcr0 {} Tf ", num(size))), "{v}");
        assert!(v.contains(&format!("{} Tz", num(60.0 / (total * size) * 100.0))), "{v}");
    }

    /// Without planned characters (an empty plan: built without craft-fonts, or before the
    /// fonts are registered) the WinAnsi path stands, '?' included.
    #[test]
    fn unplanned_words_fall_back_to_win_ansi_question_marks() {
        let w =
            PlacedWord { text: "日本".into(), origin: [10.0, 20.0], across: [60.0, 0.0], up: [0.0, 9.3], confidence: None, source: "ocrs".into() };
        let s = String::from_utf8(text_layer(&[w], &TextPlan::default())).unwrap();
        assert!(s.contains("(??) Tj"), "{s}");
        assert!(!s.contains("PCOcr"), "{s}");
    }

    /// A character no face has a glyph for becomes the font's '?', still in the run, counted
    /// by the plan.
    #[test]
    fn substitutions_are_written_as_the_font_s_question_mark() {
        if baya_pdf_fonts::CRAFT_FONTS.is_empty() {
            eprintln!("skipping: built without craft-fonts (set CRAFT_FONTS_DIR to run it)");
            return;
        }
        let w = PlacedWord {
            text: "日\u{1f4a9}語".into(),
            origin: [0.0, 0.0],
            across: [60.0, 0.0],
            up: [0.0, 9.3],
            confidence: None,
            source: "ocrs".into(),
        };
        let mut plan = TextPlan::for_words(["日\u{1f4a9}語"]);
        for (i, font) in plan.fonts.iter_mut().enumerate() {
            font.name = format!("PCOcr{i}");
        }
        assert_eq!(plan.missing(), 1, "the emoji has no glyph anywhere");
        assert_eq!(plan.encoding(0).len(), 3, "it still gets an encoding: the font's ?");
        let codes: Vec<u8> = plan.encoding(0).iter().map(|&(_, c)| c).collect();
        let s = String::from_utf8(text_layer(&[w], &plan)).unwrap();
        assert!(s.contains(&format!("Tm {} Tj\n", String::from_utf8_lossy(&baya_pdf_fonts::literal(&codes)))), "{s}");
    }

    #[test]
    fn rotated_pages_keep_the_reading_direction() {
        // A page turned 90°: image x runs up the page.
        let to_user = |x: f32, y: f32| [y as f64, x as f64];
        let w = PlacedWord::place(&Word::new("Up", [0.0, 0.0, 50.0, 10.0], "ocrs"), to_user);
        assert_eq!(w.across, [0.0, 50.0]);
        assert_eq!(w.up, [-10.0, 0.0]);
    }

    /// #103: every release package's layout puts the models where the installed app looks.
    /// Mirrors packaging/{windows/package.ps1,macos/package.sh,linux/package.sh,freebsd/package.sh}.
    #[test]
    fn finds_the_models_in_every_release_package_layout() {
        let base = std::env::temp_dir().join(format!("baya-pdf-ocr-layouts-{}", std::process::id()));
        let layouts = [
            ("windows", "Baya PDF", "Baya PDF/models"),
            ("macos", "Baya PDF.app/Contents/MacOS", "Baya PDF.app/Contents/Resources/models"),
            ("linux-deb-rpm", "usr/bin", "usr/share/baya-pdf/models"),
            ("linux-tar", "baya-pdf-1.0.0-linux-x86_64/bin", "baya-pdf-1.0.0-linux-x86_64/share/baya-pdf/models"),
            ("appimage", "Baya PDF.AppDir/usr/bin", "Baya PDF.AppDir/usr/share/baya-pdf/models"),
            ("flatpak", "app/bin", "app/share/baya-pdf/models"),
            ("freebsd", "usr/local/bin", "usr/local/share/baya-pdf/models"),
        ];
        for (name, exe_dir, models_dir) in layouts {
            let root = base.join(name);
            let (exe_dir, models_dir) = (root.join(exe_dir), root.join(models_dir));
            std::fs::create_dir_all(&exe_dir).unwrap();
            std::fs::create_dir_all(&models_dir).unwrap();
            let found = || Models::dirs_beside_exe(&exe_dir).iter().find_map(|d| Models::in_dir(d));
            assert_eq!(found(), None, "{name}: no models yet");
            for file in [DETECTION_MODEL, RECOGNITION_MODEL] {
                std::fs::write(models_dir.join(file), b"model").unwrap();
            }
            let models = found().unwrap_or_else(|| panic!("{name}: models in {} not found", models_dir.display()));
            assert_eq!(models.detection.canonicalize().unwrap(), models_dir.join(DETECTION_MODEL).canonicalize().unwrap(), "{name}");
        }
        let _ = std::fs::remove_dir_all(&base);
    }

    /// The message tells end users what to do; release builds have no cargo.
    #[test]
    fn the_alphabet_is_the_trained_one() {
        let chars: Vec<char> = ALPHABET.chars().collect();
        assert_eq!(chars.len(), 96);
        // The euro sign follows the ASCII punctuation (class 44; 0 is the CTC blank), not a second E.
        assert_eq!(chars.iter().position(|&c| c == '€'), Some(43));
        assert_eq!(chars.iter().filter(|&&c| c == 'E').count(), 1);
    }

    #[test]
    fn missing_models_message_is_for_end_users() {
        let message = OcrError::NoModels.to_string();
        assert!(!message.contains("cargo") && message.contains("BAYA_PDF_MODELS"), "{message}");
    }

    /// End to end on rendered text, when the models are installed (`cargo xtask models`).
    #[test]
    fn reads_rendered_text() {
        let Some(models) = Models::find() else {
            eprintln!("skipped: OCR models not installed");
            return;
        };
        let ocr = Ocr::load(&models).unwrap();
        let (w, h, px) = test_image::hello();
        let lines = ocr.recognize(&px, w, h).unwrap();
        let text: Vec<String> = lines.iter().map(Line::text).collect();
        assert!(text.iter().any(|t| t.contains("HELL") && t.contains("WOR")), "{text:?}");
        let word = lines.iter().flat_map(|l| &l.words).find(|w| w.text.contains("HELL")).unwrap();
        assert!(word.rect[0] >= 10.0 && word.rect[0] < 60.0, "{word:?}");
    }

    /// A large page with small print: shrunk whole to the detector's input, its letters are too
    /// small to find; in tiles they are found. The words come back in page pixels, once each,
    /// also where they lie in the overlap of two tiles or across a cut.
    #[test]
    fn finds_small_print_on_a_large_page() {
        let Some(models) = Models::find() else {
            eprintln!("skipped: OCR models not installed");
            return;
        };
        let ocr = Ocr::load(&models).unwrap();
        assert_eq!(ocr.detector_input, Some((600, 800)), "the tiling rule assumes the ocrs detector");
        let (w, h, dot) = (2480u32, 3508u32, DOT);
        // An A4 page at 300 dpi is cut at x = 1240 and y = 1754, its tiles overlapping by 99 and
        // 140 pixels around the cuts. The lines lie: in one tile only; across the vertical cut;
        // half in the overlap left of it; across the horizontal cut.
        let at = [(300, 400), (1170, 1000), (1100, 2500), (300, 1748)];
        let px = test_image::hello_on(w, h, dot, &at);
        let lines = ocr.recognize(&px, w, h).unwrap();
        let words: Vec<&Word> = lines.iter().flat_map(|l| &l.words).collect();
        // Two words per line, each once: none lost, none doubled where tiles overlap. The letters
        // are tiny and blocky, so the text itself may be a letter off ("HFLLO").
        assert_eq!(words.len(), 2 * at.len(), "{lines:?}");
        for (x, y) in at {
            let near = |w: &&&Word| (w.rect[0] - x as f32).abs() < 4.0 * dot as f32 && (w.rect[1] - y as f32).abs() < 4.0 * dot as f32;
            assert_eq!(words.iter().filter(near).count(), 1, "no first word at ({x}, {y}): {lines:?}");
        }
        assert!(words.iter().any(|w| w.text == "HELLO"), "{lines:?}");
    }

    /// The letter size of [`finds_small_print_on_a_large_page`], in pixels per dot of a 5×7 letter.
    const DOT: u32 = 2;

    /// The recognised words name their engine.
    #[test]
    fn ocrs_recognizer_names_its_words() {
        let Ok(rec) = OcrsRecognizer::find() else {
            eprintln!("skipped: OCR models not installed");
            return;
        };
        assert_eq!(rec.id(), "ocrs");
        assert!(rec.languages().iter().any(|(c, n)| c == "en" && n == "English"), "{:?}", rec.languages());
        let (w, h, px) = test_image::hello();
        let image = OcrImage::new(w, h, px).unwrap();
        let lines = rec.recognize(&image, &RecognizeOptions::default()).unwrap();
        let words: Vec<&Word> = lines.iter().flat_map(|l| &l.words).collect();
        assert!(!words.is_empty());
        assert!(words.iter().all(|w| w.source == "ocrs"), "{words:?}");
    }

    /// Hostile images are rejected with errors, never panics: zero sides, sides over the cap,
    /// totals over the area cap (even with legal sides), buffers that do not fit, counts that
    /// overflow.
    #[test]
    fn hostile_image_dimensions_are_rejected_not_panicked_at() {
        assert!(matches!(OcrImage::new(0, 10, vec![]), Err(OcrError::EmptyImage)));
        assert!(matches!(OcrImage::new(10, 0, vec![]), Err(OcrError::EmptyImage)));
        assert!(matches!(OcrImage::new(u32::MAX, u32::MAX, vec![]), Err(OcrError::ImageTooLarge)));
        assert!(matches!(OcrImage::new(MAX_SIDE + 1, 1, vec![0; 4]), Err(OcrError::ImageTooLarge)));
        // 10 000 × 7 000 = 70 MP: legal on both sides, over the 64 MP area cap (no allocation
        // is needed to reject it — the buffer is never inspected).
        assert!(matches!(OcrImage::new(MAX_SIDE, 7000, vec![]), Err(OcrError::ImageTooLarge)));
        // 8 000 × 8 000 = exactly the area cap: accepted shape (the short buffer proves the
        // cap check passed), while one more row is refused.
        assert!(matches!(OcrImage::new(8000, 8000, vec![0; 16]), Err(OcrError::ImageSize { .. })));
        assert!(matches!(OcrImage::new(8000, 8001, vec![0; 16]), Err(OcrError::ImageTooLarge)));
        assert!(matches!(OcrImage::new(2, 2, vec![0; 15]), Err(OcrError::ImageSize { .. })));
        let ok = OcrImage::new(2, 2, vec![255; 16]).unwrap();
        assert_eq!((ok.width(), ok.height()), (2, 2));
        assert_eq!(ok.rgba().len(), 16);
        assert_eq!(ok.gray(5, 5), Some(255), "clamped reads stay inside");
        assert_eq!(ok.gray(-1, -1), Some(255));
    }

    /// The web build loads the models from downloaded bytes; they read the same text.
    #[test]
    fn reads_rendered_text_with_models_from_bytes() {
        let Some(models) = Models::find().filter(|m| m.detection.ends_with(DETECTION_MODEL)) else {
            eprintln!("skipped: ONNX OCR models not installed");
            return;
        };
        let ocr = Ocr::from_bytes(std::fs::read(&models.detection).unwrap(), std::fs::read(&models.recognition).unwrap()).unwrap();
        let rec = OcrsRecognizer::from_ocr(ocr);
        assert!(rec.available(), "a recogniser loaded from bytes needs no model files");
        let (w, h, px) = test_image::hello();
        let lines = rec.recognize(&OcrImage::new(w, h, px).unwrap(), &RecognizeOptions::default()).unwrap();
        let text: Vec<String> = lines.iter().map(Line::text).collect();
        assert!(text.iter().any(|t| t.contains("HELL") && t.contains("WOR")), "{text:?}");
    }

    /// The web build's workers send lines back as JSON; they arrive unchanged, credited to the
    /// engine the worker ran.
    #[test]
    fn lines_survive_json() {
        let lines = vec![
            Line {
                words: vec![
                    Word::new("Total \"€250\"", [1.5, 2.0, 30.25, 12.0], "ocrs"),
                    Word::new("due", [32.0, 2.0, 50.0, 12.0], "ocrs").with_confidence(87.5),
                ],
            },
            Line::default(),
            Line { words: vec![Word::new("日本語", [0.0, 20.0, 9.0, 30.0], "ocrs")] },
        ];
        assert_eq!(lines_from_json(&lines_to_json(&lines), "ocrs").unwrap(), lines);
        assert_eq!(lines_from_json(&lines_to_json(&[]), "ocrs").unwrap(), Vec::<Line>::new());
        let other = lines_from_json(&lines_to_json(&lines), "tesseract").unwrap();
        assert!(other.iter().flat_map(|l| &l.words).all(|w| w.source == "tesseract"));
    }

    #[test]
    fn worker_limits_ignore_delimiters_inside_text() {
        let word = Word::new("[]{},,,,,,,\"\\", [0., 0., 1., 1.], "worker");
        let lines = vec![Line { words: vec![word] }];
        assert_eq!(lines_from_json(&lines_to_json(&lines), "worker").unwrap(), lines);
        assert!(!within_word_budget("[[[0,0,0,0,0,0,0]]]"));
        assert!(!within_word_budget(&format!("[{}]", vec!["[]"; MAX_JSON_WORDS + 1].join(","))));
        assert!(lines_from_json("[]", &"x".repeat(257)).is_err());
    }

    /// A result that isn't what a worker sends is an error, not a crash or a guess.
    #[test]
    fn malformed_json_lines_are_an_error() {
        for json in [
            "",
            "{}",
            "[1]",
            "[[1]]",
            "[[[\"a\", 1, 2, 3]]]",
            "[[[\"a\", 1, 2, 3, 4, 5, 6]]]",
            "[[[1, 1, 2, 3, 4]]]",
            "[[[\"a\", \"1\", 2, 3, 4]]]",
            "[[[\"a\", 1e999, 2, 3, 4]]]",
            "[[[\"a\", null, 2, 3, 4]]]",
            "[[[\"a\", 1, 2, 3, 4, null]]]",
            "[[[\"a\", 1, 2, 3, 4, \"90\"]]]",
        ] {
            assert!(matches!(lines_from_json(json, "ocrs"), Err(OcrError::Recognize(_))), "{json}");
        }
        let many = format!("[[{}]]", vec!["[\"a\",0,0,1,1]"; MAX_JSON_WORDS + 1].join(","));
        assert!(lines_from_json(&many, "ocrs").is_err());
        let deep = format!("{}{}", "[".repeat(10_000), "]".repeat(10_000));
        assert!(lines_from_json(&deep, "ocrs").is_err());
    }

    /// A download that isn't a model (an HTML error page, a truncated file) is an error, not a
    /// crash or a hang.
    #[test]
    fn models_from_bad_bytes_are_an_error() {
        for (detection, recognition) in [(Vec::new(), Vec::new()), (b"<!doctype html>".to_vec(), b"RTEN".to_vec()), (vec![0xff; 64], vec![0; 64])] {
            assert!(matches!(Ocr::from_bytes(detection, recognition), Err(OcrError::Load(..))));
        }
    }

    /// The hashes [`Ocr::from_bytes`] checks are the ones `cargo xtask models` verifies.
    #[test]
    fn model_hashes_match_attribution() {
        let manifest = include_str!("../../../ATTRIBUTION.toml");
        for (file, sha256) in [(DETECTION_MODEL, DETECTION_MODEL_SHA256), (RECOGNITION_MODEL, RECOGNITION_MODEL_SHA256)] {
            let entry = manifest
                .split("[[fetched]]")
                .find(|e| e.contains(&format!("file = \"{file}\"")))
                .unwrap_or_else(|| panic!("{file} is not in ATTRIBUTION.toml"));
            assert!(entry.lines().any(|l| l == format!("sha256 = \"{sha256}\"")), "{file}: SHA-256 differs from ATTRIBUTION.toml");
        }
    }

    mod test_image {
        /// "HELLO WORLD" drawn with blocky 5×7 letters, 4 pixels per dot, black on white.
        pub fn hello() -> (u32, u32, Vec<u8>) {
            let (dot, x0, y0) = (4u32, 40u32, 40u32);
            let (w, h) = (x0 * 2 + 11 * 6 * dot, y0 * 2 + 7 * dot);
            (w, h, hello_on(w, h, dot, &[(x0, y0)]))
        }

        /// A white `w` × `h` page with "HELLO WORLD" at each of `at` (top left corner), `dot`
        /// pixels per dot of the letters.
        pub fn hello_on(w: u32, h: u32, dot: u32, at: &[(u32, u32)]) -> Vec<u8> {
            const GLYPHS: &[(char, [&str; 7])] = &[
                ('H', ["X...X", "X...X", "X...X", "XXXXX", "X...X", "X...X", "X...X"]),
                ('E', ["XXXXX", "X....", "X....", "XXXX.", "X....", "X....", "XXXXX"]),
                ('L', ["X....", "X....", "X....", "X....", "X....", "X....", "XXXXX"]),
                ('O', [".XXX.", "X...X", "X...X", "X...X", "X...X", "X...X", ".XXX."]),
                ('W', ["X...X", "X...X", "X...X", "X.X.X", "X.X.X", "XX.XX", "X...X"]),
                ('R', ["XXXX.", "X...X", "X...X", "XXXX.", "X.X..", "X..X.", "X...X"]),
                ('D', ["XXXX.", "X...X", "X...X", "X...X", "X...X", "X...X", "XXXX."]),
            ];
            let text = "HELLO WORLD";
            let mut px = vec![255u8; (w * h * 4) as usize];
            for ((i, c), &(x0, y0)) in at.iter().flat_map(|p| text.chars().enumerate().map(move |c| (c, p))) {
                let Some((_, rows)) = GLYPHS.iter().find(|g| g.0 == c) else { continue };
                for (ry, row) in rows.iter().enumerate() {
                    for (rx, b) in row.bytes().enumerate() {
                        if b != b'X' {
                            continue;
                        }
                        for dy in 0..dot {
                            for dx in 0..dot {
                                let x = x0 + (i as u32 * 6 + rx as u32) * dot + dx;
                                let y = y0 + ry as u32 * dot + dy;
                                let o = ((y * w + x) * 4) as usize;
                                px[o..o + 3].copy_from_slice(&[0, 0, 0]);
                            }
                        }
                    }
                }
            }
            px
        }
    }
}
