//! Local OCR inference and installation discovery. Validate raster sizes
//! before preparing an input tensor and split only the detection pass.
#[cfg(test)]
use crate::MAX_SIDE;
use crate::{Line, OcrError, OcrImage, RecognizeOptions, Recognizer, Word, checked_len, pitch, tiles};
use ::ocrs::{ImageSource, OcrEngine, OcrEngineParams, OcrInput, TextItem};
use rten_imageproc::{PointF, RectF, RotatedRect};
use sha2::{Digest, Sha256};
use std::{
    borrow::Cow,
    path::{Path, PathBuf},
};

pub const DETECTION_MODEL: &str = "text-detection.onnx";
pub const RECOGNITION_MODEL: &str = "text-recognition.onnx";
pub const MODEL_PAIRS: [(&str, &str); 2] = [(DETECTION_MODEL, RECOGNITION_MODEL), ("text-detection.rten", "text-recognition.rten")];
pub const DETECTION_MODEL_SHA256: &str = "a917b23dbd9524b465df7e922641b3ff2981623df4ded5a0234004ef2fee7cfe";
pub const RECOGNITION_MODEL_SHA256: &str = "86c145c2edb96c8caed5b1ebb8f44d706408922211451c309c625157dd6061c5";
pub const LANGUAGES: &[(&str, &str)] = &[("en", "English")];
pub const ALPHABET: &str =
    concat!(" 0123456789!\"#$%&'()*+,-./:;<=>?@[\\]^_", "\u{60}", "{|}~€", "ABCDEFGHIJKLMNOPQRSTUVWXYZ", "abcdefghijklmnopqrstuvwxyz");

#[derive(Clone, Debug, PartialEq)]
pub struct Models {
    pub detection: PathBuf,
    pub recognition: PathBuf,
}
impl Models {
    pub fn dirs_beside_exe(exe_dir: &Path) -> Vec<PathBuf> {
        let mut paths = vec![exe_dir.join("models")];
        if let Some(root) = exe_dir.parent() {
            paths.push(root.join("Resources/models"));
            paths.push(root.join("share/baya-pdf/models"));
            let legacy = root.join("share/pdfox/models");
            if legacy.is_dir() {
                paths.push(legacy);
            }
        }
        paths
    }
    pub fn search_dirs() -> Vec<PathBuf> {
        let override_dir = std::env::var_os("BAYA_PDF_MODELS")
            .or_else(|| std::env::var_os("PDFOX_MODELS"))
            .filter(|dir| !dir.is_empty());
        let mut result: Vec<_> = override_dir.into_iter().map(PathBuf::from).collect();
        if let Ok(path) = std::env::current_exe()
            && let Some(folder) = path.parent()
        {
            result.extend(Self::dirs_beside_exe(folder));
        }
        result.push(PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../assets/models"));
        result
    }
    pub fn find() -> Option<Self> {
        Self::search_dirs().into_iter().find_map(|dir| Self::in_dir(&dir))
    }
    pub fn in_dir(dir: &Path) -> Option<Self> {
        MODEL_PAIRS
            .into_iter()
            .map(|(a, b)| Self { detection: dir.join(a), recognition: dir.join(b) })
            .find(|set| set.detection.is_file() && set.recognition.is_file())
    }
}
fn pad_line(boxes: &mut [RotatedRect]) -> Option<RectF> {
    let original = rten_imageproc::bounding_rect(boxes.iter())?;
    let count = boxes.len();
    for (j, r) in boxes.iter_mut().enumerate() {
        let pad = if j == 0 || j + 1 == count { 0.2 * r.height() } else { 0. };
        r.resize(r.width() + pad, 1.24 * r.height());
    }
    Some(original)
}
fn clip(rect: [f32; 4], line: Option<RectF>) -> [f32; 4] {
    let Some(edge) = line else { return rect };
    let [l, t, r, b] = rect;
    let (left, top, right, bottom) = (l.max(edge.left()), t.max(edge.top()), r.min(edge.right()), b.min(edge.bottom()));
    if left < right && top < bottom { [left, top, right, bottom] } else { rect }
}
fn failure(err: impl std::fmt::Display) -> OcrError {
    OcrError::Recognize(err.to_string())
}
fn dimensions(model: &rten::Model) -> Option<(u32, u32)> {
    let shape = model.node_info(*model.input_ids().first()?)?.shape()?;
    let [_, _, rten::Dimension::Fixed(h), rten::Dimension::Fixed(w)] = shape.as_slice() else { return None };
    Some((u32::try_from(*w).ok()?, u32::try_from(*h).ok()?))
}
pub struct Ocr {
    engine: OcrEngine,
    pub(crate) detector_input: Option<(u32, u32)>,
}
impl Ocr {
    fn paired(detect: rten::Model, read: rten::Model) -> Result<Self, OcrError> {
        let detector_input = dimensions(&detect);
        let engine = OcrEngine::new(OcrEngineParams {
            alphabet: Some(ALPHABET.into()),
            recognition_model: Some(read),
            detection_model: Some(detect),
            ..Default::default()
        })
        .map_err(|err| OcrError::Load("Baya PDF OCR".into(), err.to_string()))?;
        Ok(Self { engine, detector_input })
    }
    pub fn find() -> Result<Self, OcrError> {
        Self::load(&Models::find().ok_or(OcrError::NoModels)?)
    }
    pub fn load(models: &Models) -> Result<Self, OcrError> {
        fn read(path: &Path) -> Result<rten::Model, OcrError> {
            let label = path.display().to_string();
            let info = path.metadata().map_err(|e| OcrError::Load(label.clone(), e.to_string()))?;
            if !info.is_file() || info.len() > 512 << 20 {
                return Err(OcrError::Load(label, "expected a model file up to 512 MiB".into()));
            }
            rten::Model::load_file(path).map_err(|e| OcrError::Load(label, e.to_string()))
        }
        Self::paired(read(&models.detection)?, read(&models.recognition)?)
    }
    pub fn from_bytes(detection: Vec<u8>, recognition: Vec<u8>) -> Result<Self, OcrError> {
        for (name, data, digest) in
            [(DETECTION_MODEL, &detection, DETECTION_MODEL_SHA256), (RECOGNITION_MODEL, &recognition, RECOGNITION_MODEL_SHA256)]
        {
            if !Sha256::digest(data).iter().enumerate().all(|(i, byte)| u8::from_str_radix(&digest[2 * i..2 * i + 2], 16) == Ok(*byte)) {
                return Err(OcrError::Load(name.into(), "model digest mismatch".into()));
            }
        }
        Self::from_installed_bytes("Baya PDF OCR", detection, recognition)
    }
    pub fn from_installed_bytes(name: &str, detection: Vec<u8>, recognition: Vec<u8>) -> Result<Self, OcrError> {
        let err = |e: rten::LoadError| OcrError::Load(name.to_owned(), e.to_string());
        Self::paired(rten::Model::load(detection).map_err(err)?, rten::Model::load(recognition).map_err(err)?)
    }
    fn input(&self, bytes: &[u8], size: (u32, u32)) -> Result<OcrInput, OcrError> {
        let image = ImageSource::from_bytes(bytes, size).map_err(failure)?;
        self.engine.prepare_input(image).map_err(failure)
    }
    fn locate(&self, input: &OcrInput, bytes: &[u8], channels: usize, w: u32, h: u32) -> Result<Vec<RotatedRect>, OcrError> {
        let single = || self.engine.detect_words(input).map_err(failure);
        let Some(shape) = self.detector_input else { return single() };
        let parts = tiles::tiles(w, h, shape);
        if parts.len() == 1 || !pitch::lines(bytes, w, h, channels, shape).wants_tiles() {
            return single();
        }
        let mut found = vec![];
        for tile in parts {
            let patch = tiles::crop(bytes, w, channels, tile.crop).ok_or_else(|| failure("invalid OCR tile"))?;
            let region = self.input(&patch, (tile.width(), tile.height()))?;
            let boxes = self.engine.detect_words(&region).map_err(failure)?;
            for item in boxes {
                let pt = item.center();
                let (x, y) = (pt.x + tile.crop[0] as f32, pt.y + tile.crop[1] as f32);
                if tile.owns(x, y) {
                    found.push(RotatedRect::new(PointF::from_yx(y, x), item.up_axis(), item.width(), item.height()));
                }
            }
        }
        Ok(found)
    }
    pub fn recognize(&self, pixels: &[u8], width: u32, height: u32) -> Result<Vec<Line>, OcrError> {
        if pixels.is_empty() {
            return Err(OcrError::EmptyImage);
        }
        let want = checked_len(width, height)?;
        let count = want / 4;
        let data = if pixels.len() == want {
            let mut rgb = Vec::with_capacity(count * 3);
            for px in pixels.as_chunks::<4>().0 {
                rgb.extend_from_slice(&px[..3]);
            }
            Cow::Owned(rgb)
        } else if pixels.len() == count || pixels.len() == 3 * count {
            Cow::Borrowed(pixels)
        } else {
            return Err(OcrError::ImageSize { width, height, want, got: pixels.len() });
        };
        let input = self.input(&data, (width, height))?;
        let found = self.locate(&input, &data, data.len() / count, width, height)?;
        drop(data);
        let mut lines = self.engine.find_text_lines(&input, &found);
        let limits: Vec<_> = lines.iter_mut().map(|row| pad_line(row)).collect();
        let results = self.engine.recognize_text(&input, &lines).map_err(failure)?;
        let mut output = Vec::with_capacity(results.len());
        for (line, bounds) in results.into_iter().zip(limits) {
            let Some(read) = line else { continue };
            let mut identified = Line::default();
            for raw in read.words() {
                let s = raw.to_string();
                if s.trim().is_empty() {
                    continue;
                }
                let r = raw.bounding_rect();
                let rect = [r.left(), r.top(), r.right(), r.bottom()].map(|v| v as f32);
                identified.words.push(Word::new(s, clip(rect, bounds), "ocrs"));
            }
            if !identified.words.is_empty() {
                output.push(identified)
            }
        }
        Ok(output)
    }
}
pub struct OcrsRecognizer {
    ocr: Ocr,
    codes: Vec<String>,
}
impl OcrsRecognizer {
    pub fn from_addon(engine: Ocr, languages: &[String]) -> Self {
        Self { ocr: engine, codes: languages.to_vec() }
    }
    pub fn from_ocr(engine: Ocr) -> Self {
        Self::from_addon(engine, &[])
    }
    pub fn load(models: &Models) -> Result<Self, OcrError> {
        Ocr::load(models).map(Self::from_ocr)
    }
    pub fn find() -> Result<Self, OcrError> {
        Ocr::find().map(Self::from_ocr)
    }
}
impl Recognizer for OcrsRecognizer {
    fn id(&self) -> &'static str {
        "ocrs"
    }
    fn available(&self) -> bool {
        true
    }
    fn languages(&self) -> Vec<(String, String)> {
        if self.codes.is_empty() {
            LANGUAGES.iter().map(|&(id, label)| (id.to_owned(), label.to_owned())).collect()
        } else {
            self.codes.iter().map(|s| (s.clone(), s.clone())).collect()
        }
    }
    fn recognize(&self, image: &OcrImage, _options: &RecognizeOptions) -> Result<Vec<Line>, OcrError> {
        self.ocr.recognize(image.rgba(), image.width(), image.height())
    }
}

#[cfg(test)]
mod tests {
    use rten_imageproc::{PointF, Vec2};

    use super::*;

    /// A found line is widened by fractions of its word height: every word above and below, the
    /// first and the last word along the line; the box returned is the line's before.
    #[test]
    fn a_line_is_padded_by_its_word_height() {
        let word = |l: f32, r: f32| RotatedRect::from_rect(RectF::from_tlbr(100.0, l, 140.0, r));
        let mut line = vec![word(10.0, 90.0), word(100.0, 200.0), word(210.0, 260.0)];
        let before = pad_line(&mut line).unwrap();
        assert_eq!([before.left(), before.top(), before.right(), before.bottom()], [10.0, 100.0, 260.0, 140.0]);
        let (across, along) = (2.0 * 0.12 * 40.0, 2.0 * 0.1 * 40.0);
        assert!(line.iter().all(|r| (r.height() - (40.0 + across)).abs() < 1e-3));
        assert!((line[0].width() - (80.0 + along)).abs() < 1e-3 && (line[2].width() - (50.0 + along)).abs() < 1e-3);
        assert!((line[1].width() - 100.0).abs() < 1e-3, "a word inside the line keeps its width");
        // A box on its side (up axis horizontal) keeps its height across the line and its width
        // along it.
        let mut side = vec![RotatedRect::new(PointF::from_yx(0.0, 0.0), Vec2::from_yx(0.0, 1.0), 40.0, 80.0)];
        pad_line(&mut side).unwrap();
        assert!((side[0].height() - (80.0 + 2.0 * 0.12 * 80.0)).abs() < 1e-3 && (side[0].width() - (40.0 + 2.0 * 0.1 * 80.0)).abs() < 1e-3);
        assert!(pad_line(&mut []).is_none());
    }

    #[test]
    fn recognised_words_are_clipped_to_the_line_found() {
        let line = Some(RectF::from_tlbr(100.0, 10.0, 140.0, 260.0));
        assert_eq!(clip([4.0, 94.0, 60.0, 146.0], line), [10.0, 100.0, 60.0, 140.0]);
        // A word wholly in the padding keeps its own box rather than none.
        assert_eq!(clip([262.0, 94.0, 270.0, 146.0], line), [262.0, 94.0, 270.0, 146.0]);
        assert_eq!(clip([1.0, 2.0, 3.0, 4.0], None), [1.0, 2.0, 3.0, 4.0]);
    }

    /// Raw dimensions are untrusted (they come from callers, ultimately from documents): zero
    /// sides, sides or pixel totals over the caps, and products that would overflow the naive
    /// `width * height * 4` are errors, never panics, before anything is touched.
    #[test]
    fn raw_dimensions_are_capped_and_checked_not_panicked_at() {
        assert!(matches!(checked_len(0, 10), Err(OcrError::EmptyImage)));
        assert!(matches!(checked_len(10, 0), Err(OcrError::EmptyImage)));
        assert!(matches!(checked_len(MAX_SIDE + 1, 1), Err(OcrError::ImageTooLarge)));
        // 65536² would wrap u32 in the old `width * height * 4`; the side cap refuses it first.
        assert!(matches!(checked_len(u32::MAX, u32::MAX), Err(OcrError::ImageTooLarge)));
        // Legal sides whose product is over the 64 MP area cap.
        assert!(matches!(checked_len(MAX_SIDE, 7000), Err(OcrError::ImageTooLarge)));
        assert_eq!(checked_len(2, 2).unwrap(), 16);
        // Exactly the area cap fits: 8000 × 8000 = 64 MP.
        assert_eq!(checked_len(8000, 8000).unwrap(), 8000usize * 8000 * 4);
    }

    /// The current ONNX pair wins when an installation also retains both legacy models.
    #[test]
    fn model_discovery_prefers_the_complete_onnx_pair() {
        let dir = tempfile::tempdir().unwrap();
        for file in ["text-detection.onnx", "text-recognition.onnx"] {
            std::fs::write(dir.path().join(file), b"model").unwrap();
        }
        let expected = Some(Models { detection: dir.path().join("text-detection.onnx"), recognition: dir.path().join("text-recognition.onnx") });
        assert_eq!(Models::in_dir(dir.path()), expected, "a complete ONNX pair is sufficient");
        for file in ["text-detection.rten", "text-recognition.rten"] {
            std::fs::write(dir.path().join(file), b"model").unwrap();
        }
        assert_eq!(Models::in_dir(dir.path()), expected, "the complete ONNX pair takes precedence over legacy models");
    }

    /// An interrupted ONNX update still permits an intact legacy pair in the same directory.
    #[test]
    fn model_discovery_falls_back_to_legacy_when_the_onnx_pair_is_incomplete() {
        for current in ["text-detection.onnx", "text-recognition.onnx"] {
            let dir = tempfile::tempdir().unwrap();
            for file in [current, "text-detection.rten", "text-recognition.rten"] {
                std::fs::write(dir.path().join(file), b"model").unwrap();
            }
            assert_eq!(
                Models::in_dir(dir.path()),
                Some(Models { detection: dir.path().join("text-detection.rten"), recognition: dir.path().join("text-recognition.rten") }),
                "{current} alone must not hide a complete legacy pair"
            );
        }
    }

    /// Detection and recognition must come from one complete format pair, never a mixed update.
    #[test]
    fn model_discovery_refuses_mixed_format_pairs() {
        for pair in [["text-detection.onnx", "text-recognition.rten"], ["text-detection.rten", "text-recognition.onnx"]] {
            let dir = tempfile::tempdir().unwrap();
            for file in pair {
                std::fs::write(dir.path().join(file), b"model").unwrap();
            }
            assert_eq!(Models::in_dir(dir.path()), None, "{pair:?} is not a complete model pair");
        }
    }

    /// Existing source builds and BAYA_PDF_MODELS overrides retain their complete RTEN pair.
    #[test]
    fn model_discovery_keeps_legacy_only_installations() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(Models::in_dir(dir.path()), None);
        std::fs::write(dir.path().join("text-detection.rten"), b"model").unwrap();
        assert_eq!(Models::in_dir(dir.path()), None, "one legacy model is incomplete");
        std::fs::write(dir.path().join("text-recognition.rten"), b"model").unwrap();
        assert_eq!(
            Models::in_dir(dir.path()),
            Some(Models { detection: dir.path().join("text-detection.rten"), recognition: dir.path().join("text-recognition.rten") })
        );
    }
}
