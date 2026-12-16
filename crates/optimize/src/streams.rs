//! Lossless stream rewrites. Preserve the unprocessed tail of a filter chain.
use super::{FlatePredictor, OptimizeError, Report, Settings, Stage, predict};
use craft_pdf::{
    cos::{Document, ImageBudget, MAX_PAGE_DECODED, ObjRef, Object, Stream, serialize},
    filters::{self, Filter, Params},
};
pub(crate) fn stored_len(stream: &Stream) -> Option<usize> {
    let length = stream.raw.len();
    let mut attrs = stream.dict.clone();
    attrs.set("Length", Object::Int(length.try_into().ok()?));
    let mut encoded = Vec::with_capacity(128);
    serialize(&Object::Dict(attrs), &mut encoded);
    length.checked_add(encoded.len())
}
/// A stream is visited once even when all three policies are on.
pub(super) fn rewrite(
    doc: &mut Document,
    options: &Settings,
    budget: &mut ImageBudget,
    report: &mut Report,
    progress: &mut dyn FnMut(Stage) -> bool,
) -> Result<(), OptimizeError> {
    if !(options.flate_unencoded || options.lzw_to_flate || options.discard_alternate_images) {
        return Ok(());
    }
    for (index, num) in doc.object_numbers().into_iter().enumerate() {
        let key = ObjRef { num, generation: doc.generation(num) };
        let object = doc.get(key);
        let Object::Stream(original) = object.as_ref() else { continue };
        let is_lzw = options.lzw_to_flate && has_lzw(original);
        if (is_lzw || (index > 0 && index % 256 == 0)) && !progress(Stage::CleanUp) {
            return Err(OptimizeError::Cancelled);
        }
        let mut updated = None;
        if options.discard_alternate_images && original.dict.name(b"Subtype") == Some(b"Image") && original.dict.contains(b"Alternates") {
            let mut copy = original.clone();
            copy.dict.remove(b"Alternates");
            updated = Some(copy);
            report.alternate_images += 1;
        }
        let current = updated.as_ref().unwrap_or(original);
        if is_lzw && let Some(replacement) = lzw_to_flate(current, MAX_PAGE_DECODED, budget) {
            updated = Some(replacement);
            report.lzw_streams += 1;
        } else if options.flate_unencoded
            && let Some(shorter) = compact(doc, current, options.flate_predictor)
        {
            report.streams_compressed += 1;
            report.images_predicted += usize::from(predict::is_predicted(&shorter));
            updated = Some(shorter);
        }
        if let Some(stream) = updated {
            doc.set(key, Object::Stream(stream));
        }
    }
    Ok(())
}

fn compact(doc: &Document, input: &Stream, mode: FlatePredictor) -> Option<Stream> {
    let attrs = &input.dict;
    if input.raw.len() < 64 || attrs.contains(b"F") || matches!(attrs.name(b"Type"), Some(b"XRef" | b"Metadata")) {
        return None;
    }
    let before = stored_len(input)?;
    let mut dict = attrs.clone();
    dict.remove(b"Length");
    let next = match attrs.get(b"Filter") {
        None => predict::flate_unfiltered(doc, dict, &input.raw, mode, Some(before)),
        Some(Object::Array(chain))
            if !attrs.contains(b"DecodeParms") && attrs.name(b"Type") != Some(b"ObjStm") && attrs.name(b"Subtype") != Some(b"Image") =>
        {
            let (first, rest) = chain.split_first()?;
            if !matches!(first.as_name()?, b"ASCII85Decode" | b"ASCIIHexDecode")
                || rest.is_empty()
                || rest.iter().any(|f| matches!(f.as_name(), None | Some(b"Crypt")))
            {
                return None;
            }
            let decoded = input.decoded_first_filter_strict(input.raw.len()).ok()?;
            dict.set("Filter", Object::Array(rest.to_vec()));
            Stream::from_raw(dict, decoded)
        }
        _ => return None,
    };
    (stored_len(&next)? < before).then_some(next)
}
fn name_is_lzw(object: &Object) -> bool {
    matches!(object.as_name(), Some(b"LZW" | b"LZWDecode"))
}
fn has_lzw(stream: &Stream) -> bool {
    match stream.dict.get(b"Filter") {
        Some(Object::Array(list)) => list.iter().any(name_is_lzw),
        Some(name) => name_is_lzw(name),
        None => false,
    }
}
pub(super) const LZW_REWRITE_WORK: u64 = 8;
pub(super) fn lzw_to_flate(input: &Stream, limit: usize, budget: &mut ImageBudget) -> Option<Stream> {
    if input.dict.contains(b"F") || matches!(input.dict.name(b"Type"), Some(b"ObjStm" | b"XRef")) {
        return None;
    }
    let filters = match input.dict.get(b"Filter")? {
        Object::Array(chain) => chain.as_slice(),
        single => std::slice::from_ref(single),
    };
    if filters.len() > 256 || filters.iter().any(|v| matches!(v.as_name(), None | Some(b"Crypt"))) {
        return None;
    }
    let last = filters.iter().rposition(name_is_lzw)?;
    let params = match input.dict.get(b"DecodeParms") {
        None | Some(Object::Null) => &[][..],
        Some(Object::Array(items)) if items.len() == filters.len() => items.as_slice(),
        Some(single @ Object::Dict(_)) if filters.len() == 1 => std::slice::from_ref(single),
        _ => return None,
    };
    for (i, entry) in params.iter().enumerate() {
        match entry {
            Object::Null => (),
            Object::Dict(d) if i > last || d.iter().all(|(_, value)| matches!(value, Object::Int(_))) => (),
            _ => return None,
        }
    }
    let chain = input.filters();
    let leading = chain.get(..=last)?;
    if leading.last()?.0 != Filter::Lzw {
        return None;
    }
    let plain = budget.decode_chain(leading, &input.raw, limit).ok()?;
    if !budget.spend((plain.len() as u64).saturating_mul(LZW_REWRITE_WORK)) {
        return None;
    }
    let codec = Params { early_change: 1, ..leading.last()?.1.clone() };
    let bytes = filters::encode(&Filter::Flate, &codec, &plain).ok()?;
    let mut first = Object::Null;
    if codec.predictor > 1
        && let Some(Object::Dict(values)) = params.get(last)
    {
        let mut predicted = values.clone();
        predicted.remove(b"EarlyChange");
        first = Object::Dict(predicted);
    }
    let max = plain.len().checked_mul(2)?.checked_add(1)?;
    if filters::decode(&[(Filter::Flate, codec)], &bytes, max).ok()? != plain {
        return None;
    }
    let mut output = input.dict.clone();
    output.remove(b"Length");
    output.remove(b"DecodeParms");
    let suffix = &filters[last + 1..];
    let mut names = vec![Object::name("FlateDecode")];
    names.extend_from_slice(suffix);
    let mut args = vec![first];
    if !params.is_empty() {
        args.extend_from_slice(&params[last + 1..]);
    }
    let as_pdf = |mut list: Vec<Object>| if suffix.is_empty() { list.remove(0) } else { Object::Array(list) };
    output.set("Filter", as_pdf(names));
    if args.iter().any(|param| !matches!(param, Object::Null)) {
        output.set("DecodeParms", as_pdf(args));
    }
    Some(Stream::from_raw(output, bytes))
}
