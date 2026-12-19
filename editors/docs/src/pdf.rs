//! Match the horizontal line metrics used by Word's PDF export on macOS.
//!
//! Krilla describes TrueType subsets with OS/2 typographic metrics. PDF readers
//! use those descriptors to position selection and search boxes. Word uses the
//! horizontal header metrics, which can differ even when all glyphs line up.
//! Only handle PDF bytes we just generated. Leave the shared PDF editor alone.
use anyhow::Result;
use lopdf::{Dictionary, Document};
use skrifa::{FontRef, raw::TableProvider as _};

fn line_metrics(pdf: &Document, descriptor: &Dictionary) -> Option<(i32, i32)> {
    let id = descriptor.get(b"FontFile2").ok()?.as_reference().ok()?;
    let stream = pdf.get_object(id).ok()?.as_stream().ok()?;
    let bytes = stream.get_plain_content_with_limit(64 * 1024 * 1024).ok()?;
    let font = FontRef::new(&bytes).ok()?;
    let units = font.head().ok()?.units_per_em();
    if !(16..=16384).contains(&units) {
        return None;
    }
    let header = font.hhea().ok()?;
    let scale = |n: i16| (f64::from(n) * 1000.0 / f64::from(units)).round() as i32;
    let ascent = scale(header.ascender().to_i16());
    let descent = scale(header.descender().to_i16());
    (ascent > 0 && descent <= 0).then_some((ascent, descent))
}

pub(super) fn word_line_metrics(bytes: Vec<u8>) -> Result<Vec<u8>> {
    let mut pdf = Document::load_mem(&bytes)?;
    let metrics: Vec<_> = pdf
        .objects
        .iter()
        .filter_map(|(&id, obj)| {
            let descriptor = obj.as_dict().ok()?;
            if !descriptor.has_type(b"FontDescriptor") {
                return None;
            }
            Some((id, line_metrics(&pdf, descriptor)?))
        })
        .collect();
    if metrics.is_empty() {
        return Ok(bytes);
    }
    for (id, (ascent, descent)) in metrics {
        let descriptor = pdf.get_object_mut(id)?.as_dict_mut()?;
        descriptor.set("Ascent", ascent);
        descriptor.set("Descent", descent);
    }
    let mut output = Vec::with_capacity(bytes.len());
    pdf.save_to(&mut output)?;
    Ok(output)
}
