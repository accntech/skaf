//! Word encloses text using a field instruction with two differently sized
//! runs. Its visible text comes from the instruction, without a cached result.
use super::{CharProps, Xml, field_marker, formatting};
use skaf_docs_model::eq::{EncloseShape, EncloseStyle, Enclosure, fits_enclosure};

pub(super) fn write(xml: &mut Xml, original: &CharProps, enclosure: &Enclosure, base_size: f32, locked: bool, dirty: bool) -> bool {
    if !base_size.is_finite() || !fits_enclosure(&enclosure.text) {
        return false;
    }
    let instruction = enclosure.word_instr();
    let Some((shape, content)) = instruction.split_once(',') else { return false };
    let size = base_size.clamp(1.0, 1638.0);
    let enlargement = match enclosure.shape() {
        EncloseShape::Circle => 1.4,
        EncloseShape::Square => 1.3,
        EncloseShape::Triangle => 1.75,
        EncloseShape::Diamond => 1.7,
    };
    let (symbol_size, content_size) = match enclosure.style() {
        EncloseStyle::Shrink => (size, size * 0.68),
        EncloseStyle::Enlarge => (size * enlargement, size),
    };
    let styled = |size: f32| CharProps { size: Some(size.clamp(1.0, 1638.0)), ..original.clone() };

    xml.open("w:r", &[]);
    if !formatting::character(xml, original, false) {
        return false;
    }
    xml.tag("w:fldChar")
        .attr("w:fldCharType", "begin")
        .attr_opt("w:fldLock", locked.then_some("true"))
        .attr_opt("w:dirty", dirty.then_some("true"))
        .empty();
    xml.close();

    let prefix = format!(" {shape}");
    let result = match enclosure.style() {
        EncloseStyle::Enlarge => format!(",{content}"),
        EncloseStyle::Shrink => {
            let Some(text) = content.strip_suffix(')') else { return false };
            let raised = (size * 0.15).round().max(1.0);
            format!(",\\s\\up {raised:.0}({text}))")
        }
    };
    for (segment, props) in [(&prefix, styled(symbol_size)), (&result, styled(content_size))] {
        xml.open("w:r", &[]);
        if !formatting::character(xml, &props, false) {
            return false;
        }
        xml.tag("w:instrText").attr("xml:space", "preserve").text(segment);
        xml.close();
    }
    field_marker(xml, "end");
    true
}
