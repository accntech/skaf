//! Select and encode fonts for PDFs made from plain text.

use craft_pdf::cos::{Dict, Document, ObjRef, Object};
use baya_pdf_fonts::pdf::Metrics;

use crate::CreateError;

fn bundled() -> Option<&'static baya_pdf_fonts::EmbeddedFace> {
    baya_pdf_fonts::document_latin_fonts(false).into_iter().next()
}

pub(crate) fn drawn_as(c: char) -> char {
    match c {
        '\u{ad}' => '-',
        c => c,
    }
}

pub(crate) fn first_missing(text: &str) -> Option<(usize, char)> {
    let font = bundled();
    let mut normalized = String::new();
    let skip = |c| matches!(c, '\t' | '\r' | '\u{c}');
    let supported = |characters: &str| {
        !characters.chars().any(char::is_control) && font.is_some_and(|face| baya_pdf_fonts::embedding::covers(face.bytes, characters))
    };
    for (line, text) in text.split('\n').enumerate() {
        normalized.clear();
        normalized.extend(text.chars().filter(|c| !skip(*c)).map(drawn_as));
        if !supported(&normalized) {
            for ch in text.chars().filter(|c| !skip(*c)) {
                if !supported(drawn_as(ch).encode_utf8(&mut [0; 4])) {
                    return Some((line + 1, ch));
                }
            }
        }
    }
    None
}

pub(crate) fn undrawable_message(line: usize, c: char) -> String {
    let scalar = u32::from(c);
    let display = c.escape_debug();
    format!(
        "neither Helvetica nor the bundled Inter face can draw \"{display}\" (U+{scalar:04X}) in the text (line {line}); only Latin, Greek and Cyrillic letters can be written there for now"
    )
}

pub(crate) enum TextFont {
    Standard(ObjRef),
    Bundled { reference: ObjRef, metrics: Box<Metrics> },
}

impl TextFont {
    pub(crate) fn helvetica(doc: &mut Document) -> Self {
        let mut standard = Dict::new();
        for (key, value) in [(&b"Type"[..], "Font"), (b"Subtype", "Type1"), (b"BaseFont", "Helvetica"), (b"Encoding", "WinAnsiEncoding")] {
            standard.set(key.to_vec(), Object::name(value));
        }
        Self::Standard(doc.add(standard))
    }

    pub(crate) fn inter(doc: &mut Document) -> Result<Self, CreateError> {
        let regular = bundled().ok_or_else(|| CreateError::Invalid("this build has no bundled Latin, Greek and Cyrillic face".into()))?;
        let mut slots = Dict::new();
        let key = baya_pdf_fonts::embedding::embed(doc, &mut slots, regular.bytes, regular.family).map_err(CreateError::Invalid)?;
        let reference = slots.reference(key.as_bytes()).ok_or_else(|| CreateError::Invalid("the bundled face could not be added".into()))?;
        let object = doc.get(reference);
        let dictionary = object.as_dict().ok_or_else(|| CreateError::Invalid("the bundled face could not be read".into()))?;
        Ok(Self::Bundled { reference, metrics: Box::new(Metrics::from_dict(doc, dictionary)) })
    }

    pub(crate) fn font(&self) -> ObjRef {
        match *self {
            Self::Standard(reference) | Self::Bundled { reference, .. } => reference,
        }
    }

    pub(crate) fn width(&self, text: &str, size: f64) -> f64 {
        match self {
            Self::Standard(_) => baya_pdf_fonts::helvetica_width(text, size),
            Self::Bundled { metrics, .. } => {
                let Some(data) = metrics.encode(text) else { return 0.0 };
                let units: f64 = metrics.codes(&data).into_iter().map(|(code, _)| metrics.width(code)).sum();
                size * units
            }
        }
    }

    pub(crate) fn show(&self, line: &str) -> Result<Vec<u8>, CreateError> {
        let Self::Bundled { metrics, .. } = self else {
            return Ok(baya_pdf_fonts::literal(&baya_pdf_fonts::win_ansi(line)));
        };
        let data =
            metrics.encode(line).ok_or_else(|| CreateError::Invalid(format!("the bundled Inter face can't draw \"{}\"", line.escape_debug())))?;
        const HEX: &[u8; 16] = b"0123456789ABCDEF";
        let mut encoded = Vec::with_capacity(data.len() * 2 + 2);
        encoded.push(b'<');
        encoded.extend(data.into_iter().flat_map(|byte| [HEX[usize::from(byte >> 4)], HEX[usize::from(byte & 15)]]));
        encoded.push(b'>');
        Ok(encoded)
    }
}
