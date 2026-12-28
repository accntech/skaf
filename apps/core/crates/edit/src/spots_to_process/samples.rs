//! The sampled side: images (ISO 32000-1 §8.9.5), `Indexed` lookup tables (§8.6.6.3) and axial
//! and radial shadings (§8.7.4.5.3, §8.7.4.5.4), each mapped through the space's tint transform.

use std::collections::HashMap;

use craft_pdf::cos::{Dict, ObjRef, Object, PdfString, Stream};

use super::tint::Func;
use super::{Conversion, Spaces, SpotsConverted, device_cmyk, real};

/// Linear pieces a converted shading's colour is made of.
pub const SHADING_SEGMENTS: usize = 64;
/// Largest converted image, in output bytes.
const MAX_OUTPUT: usize = 256 << 20;
/// Largest lookup table read.
const MAX_TABLE: usize = 256 * 32;
/// Distinct sample values remembered while converting one image.
const MAX_CACHE: usize = 1 << 16;

fn int(spaces: &Spaces<'_>, d: &Dict, key: &[u8]) -> Option<i64> {
    d.get(key).and_then(|o| spaces.doc.resolve(o).as_int())
}

fn numbers(spaces: &Spaces<'_>, o: Option<&Object>) -> Option<Vec<f64>> {
    let o = spaces.doc.resolve(o?);
    o.as_array().map(|a| a.iter().filter_map(|v| spaces.doc.resolve(v).as_f64()).collect())
}

fn to_byte(v: f64) -> u8 {
    (v.clamp(0.0, 1.0) * 255.0).round() as u8
}

/// An image drawn in a converted space, as 8-bit `DeviceCMYK`; `None` when its space does not
/// convert or it is refused.
pub(super) fn image(spaces: &mut Spaces<'_>, at: ObjRef, s: &Stream, report: &mut SpotsConverted) -> Option<Stream> {
    let id = spaces.lookup(s.dict.get(b"ColorSpace")?, Some(at), report)?;
    let conversion = &spaces.conversions[id];
    let pixels = || -> Result<Vec<u8>, String> {
        if s.dict.get(b"Mask").is_some_and(|x| spaces.doc.resolve(x).as_array().is_some()) {
            return Err("has a colour-key mask given in its spot tints".into());
        }
        if s.dict.get(b"SMask").is_some_and(|x| spaces.doc.resolve(x).as_dict().is_some_and(|d| d.contains(b"Matte"))) {
            return Err("has a soft mask with a matte given in its spot tints".into());
        }
        let dim = |k: &[u8]| int(spaces, &s.dict, k).ok_or("has no readable size or bits per component");
        let dims = [dim(b"Width")?, dim(b"Height")?, dim(b"BitsPerComponent")?];
        let [w, h, bits] = dims.map(|n| usize::try_from(n).unwrap_or(0));
        if w == 0 || h == 0 || !matches!(bits, 1 | 2 | 4 | 8 | 16) {
            return Err("has a size or bits per component that is not valid".into());
        }
        if w > MAX_OUTPUT / 4 / h {
            return Err(format!("would be larger than {} MiB as CMYK", MAX_OUTPUT >> 20));
        }
        let bytes = s.decoded_within(MAX_OUTPUT).map_err(|_| "data is not decoded here (a picture codec, or damaged data)")?;
        let decode = numbers(spaces, s.dict.get(b"Decode")).filter(|v| v.len() == 2 * conversion.n).unwrap_or_default();
        convert_samples(conversion, &bytes, (w, h, bits as u32), &decode)
            .ok_or_else(|| "data is shorter than its size, or its tint transform fails".into())
    };
    match pixels() {
        Err(why) => {
            report.refuse(Some(at), conversion.ink(), format!("the image {why}"));
            None
        }
        Ok(data) => {
            let mut dict = s.dict.clone();
            for key in [b"Decode".as_slice(), b"DecodeParms", b"DL", b"Filter", b"Length"] {
                dict.remove(key);
            }
            dict.set(b"BitsPerComponent".to_vec(), Object::Int(8));
            dict.set(b"ColorSpace".to_vec(), device_cmyk());
            spaces.used.insert(id);
            Some(Stream::flate(dict, &data))
        }
    }
}

/// The image's samples as 8-bit CMYK.
fn convert_samples(conv: &Conversion, data: &[u8], (w, h, bpc): (usize, usize, u32), decode: &[f64]) -> Option<Vec<u8>> {
    let channels = conv.n;
    if channels == 0 || w == 0 || h == 0 || !matches!(bpc, 1 | 2 | 4 | 8 | 16) {
        return None;
    }
    let stride = w.checked_mul(channels)?.checked_mul(bpc as usize)?.div_ceil(8);
    let rows = data.get(..stride.checked_mul(h)?)?.chunks_exact(stride);
    let denominator = f64::from((1u32 << bpc) - 1);
    let scales: Vec<_> = (0..channels)
        .map(|i| {
            let low = decode.get(2 * i).copied().unwrap_or(0.);
            (low, decode.get(2 * i + 1).copied().unwrap_or(1.) - low)
        })
        .collect();
    let mut cache = HashMap::<Vec<u16>, [u8; 4]>::new();
    let mut packed = vec![0; channels];
    let mut decoded = vec![0.; channels];
    let mut result = Vec::with_capacity(w.checked_mul(h)?.checked_mul(4)?.min(MAX_OUTPUT));
    for row in rows {
        let mut bit = 0;
        for _ in 0..w {
            for v in &mut packed {
                *v = sample(row, bit, bpc)?;
                bit += bpc as usize;
            }
            if let Some(ready) = cache.get(&packed) {
                result.extend_from_slice(ready);
                continue;
            }
            for ((dst, &sample), &(low, span)) in decoded.iter_mut().zip(&packed).zip(&scales) {
                *dst = low + f64::from(sample) * span / denominator;
            }
            let pixel = conv.cmyk(&decoded)?.map(to_byte);
            result.extend(pixel);
            if cache.len() == MAX_CACHE {
                cache.clear();
            }
            cache.insert(packed.clone(), pixel);
        }
    }
    Some(result)
}

/// The `bpc`-bit sample starting `bit` bits into `line`.
fn sample(line: &[u8], bit: usize, bpc: u32) -> Option<u16> {
    let rest = line.get(bit >> 3..)?;
    match (bpc, rest) {
        (16, [hi, lo, ..]) => Some(u16::from_be_bytes([*hi, *lo])),
        (8, [v, ..]) => Some(u16::from(*v)),
        (1 | 2 | 4, [v, ..]) => {
            let offset = (bit & 7) as u32;
            let shift = 8u32.checked_sub(offset + bpc)?;
            Some((u16::from(*v) >> shift) & ((1u16 << bpc) - 1))
        }
        _ => None,
    }
}

/// `[/Indexed base hival lookup]` over a converted base, as `[/Indexed /DeviceCMYK hival
/// lookup']`; `None` for any other array.
pub(super) fn indexed(spaces: &mut Spaces<'_>, items: &[Object], at: Option<ObjRef>, report: &mut SpotsConverted) -> Option<Object> {
    let [family, base, high, lookup, ..] = items else {
        return None;
    };
    if spaces.doc.resolve(family).as_name() != Some(b"Indexed") {
        return None;
    }
    let id = spaces.lookup(base, at, report)?;
    let conversion = spaces.conversions.get(id)?;
    let make = || {
        let count = usize::from(u8::try_from(spaces.doc.resolve(high).as_int()?).ok()?) + 1;
        let required = count.checked_mul(conversion.n)?;
        let source = spaces.doc.resolve(lookup);
        let storage;
        let bytes = match &*source {
            Object::String(s) => s.bytes.get(..required)?,
            Object::Stream(s) => {
                storage = s.decoded_within(MAX_TABLE).ok()?;
                storage.get(..required)?
            }
            _ => return None,
        };
        if conversion.n == 0 {
            return None;
        }
        let mut table = Vec::with_capacity(count * 4);
        let mut tints = vec![0.; conversion.n];
        for pixel in bytes.chunks_exact(conversion.n) {
            for (dest, sample) in tints.iter_mut().zip(pixel) {
                *dest = f64::from(*sample) / 255.;
            }
            table.extend(conversion.cmyk(&tints)?.map(to_byte));
        }
        Some(Object::Array(vec![Object::Name(b"Indexed".into()), device_cmyk(), high.clone(), Object::String(PdfString { bytes: table, hex: true })]))
    };
    match make() {
        Some(value) => {
            spaces.used.insert(id);
            Some(value)
        }
        None => {
            report.refuse(at, conversion.ink(), "its indexed lookup table is short or its tint transform fails".into());
            None
        }
    }
}

/// Convert an axial or radial shading in place; true when it changed.
pub(super) fn shading(spaces: &mut Spaces<'_>, d: &mut Dict, at: Option<ObjRef>, report: &mut SpotsConverted) -> bool {
    let Some(id) = d.get(b"ColorSpace").and_then(|v| spaces.lookup(v, at, report)) else { return false };
    let conversion = &spaces.conversions[id];
    let function = || -> Result<Object, String> {
        let kind = int(spaces, d, b"ShadingType").unwrap_or_default();
        if !matches!(kind, 2 | 3) {
            return Err(format!("a type {kind} shading paints in it; only axial and radial shadings are converted"));
        }
        let argument = d.get(b"Function").ok_or("a shading's function cannot be read: it has no function")?;
        let resolved = spaces.doc.resolve(argument);
        let inputs = resolved.as_array().map(Vec::as_slice).unwrap_or_else(|| std::slice::from_ref(argument));
        let fs = inputs
            .iter()
            .map(|v| Func::load(spaces.doc, v))
            .collect::<Result<Vec<_>, _>>()
            .map_err(|why| format!("a shading's function cannot be read: {why}"))?;
        let domain = numbers(spaces, d.get(b"Domain"));
        let [lo, hi, ..] = domain.as_deref().unwrap_or(&[0., 1.]) else {
            return Err("a shading's domain cannot be read".into());
        };
        if !(lo.is_finite() && hi.is_finite() && hi > lo) {
            return Err("a shading's domain is not an increasing range".into());
        }
        stitch(&fs, conversion, (*lo, *hi)).ok_or_else(|| "a shading's function cannot be evaluated".into())
    };
    let stitched = match function() {
        Ok(v) => v,
        Err(why) => {
            report.refuse(at, conversion.ink(), why);
            return false;
        }
    };
    if let Some(background) = numbers(spaces, d.get(b"Background")) {
        if let Some(colour) = conversion.cmyk(&background) {
            d.set(b"Background".to_vec(), Object::Array(colour.into_iter().map(real).collect()));
        } else {
            d.remove(b"Background");
        }
    }
    d.set(b"Function".to_vec(), stitched);
    d.set(b"ColorSpace".to_vec(), device_cmyk());
    spaces.used.insert(id);
    true
}

/// The shading's colour at `t`: one n-output function, or n one-output functions (§8.7.4.5.3).
fn colour_at(functions: &[Func], n: usize, t: f64) -> Option<Vec<f64>> {
    match functions {
        [one] => one.eval(&[t]).filter(|out| out.len() == n),
        channels if channels.len() == n => channels.iter().map(|f| f.eval(&[t])?.first().copied()).collect(),
        _ => None,
    }
}

/// A stitching function (§7.10.4) of [`SHADING_SEGMENTS`] linear pieces over `t0..t1`, through
/// the shading's colour mapped to CMYK.
fn stitch(functions: &[Func], conv: &Conversion, (t0, t1): (f64, f64)) -> Option<Object> {
    let array = |v: &[f64]| Object::Array(v.iter().copied().map(real).collect());
    let evaluate = |t| conv.cmyk(&colour_at(functions, conv.n, t)?);
    let mut previous = evaluate(t0)?;
    let mut parts = Vec::with_capacity(SHADING_SEGMENTS);
    let mut bounds = Vec::with_capacity(SHADING_SEGMENTS - 1);
    let mut encode = Vec::with_capacity(SHADING_SEGMENTS * 2);
    for step in 1..=SHADING_SEGMENTS {
        let t = t0 + (t1 - t0) * step as f64 / SHADING_SEGMENTS as f64;
        let next = evaluate(t)?;
        let mut linear = Dict::new();
        for (key, value) in [
            (b"Domain".as_slice(), array(&[0., 1.])),
            (b"FunctionType", Object::Int(2)),
            (b"N", Object::Int(1)),
            (b"C0", array(&previous)),
            (b"C1", array(&next)),
        ] {
            linear.set(key.to_vec(), value);
        }
        parts.push(Object::Dict(linear));
        if step < SHADING_SEGMENTS {
            bounds.push(Object::Real(t));
        }
        encode.extend([real(0.), real(1.)]);
        previous = next;
    }
    let mut result = Dict::new();
    for (key, value) in [
        (b"FunctionType".as_slice(), Object::Int(3)),
        (b"Domain", Object::Array(vec![Object::Real(t0), Object::Real(t1)])),
        (b"Functions", Object::Array(parts)),
        (b"Bounds", Object::Array(bounds)),
        (b"Encode", Object::Array(encode)),
    ] {
        result.set(key.to_vec(), value);
    }
    Some(Object::Dict(result))
}
