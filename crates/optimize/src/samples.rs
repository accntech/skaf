//! Decode editable pixels with explicit size, colour and polarity checks.
use crate::images;
use craft_pdf::cos::{Document, ImageBudget, Object, Stream};

#[derive(Clone, Debug, PartialEq)]
pub struct Samples {
    pub width: u32,
    pub height: u32,
    pub components: usize,
    pub data: Vec<u8>,
    pub jpeg: bool,
    pub bilevel: bool,
    pub inverted: bool,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq, thiserror::Error)]
pub enum NotDecoded {
    #[error("a stencil supplies transparency, not image samples")]
    StencilMask,
    #[error("the image colour space must be greyscale or RGB for editing")]
    ColourSpace,
    #[error("unsupported bit depth {0}, expected one-bit greyscale or eight-bit samples")]
    BitDepth(i64),
    #[error("the Decode array changes the sample values")]
    Decode,
    #[error("Baya PDF cannot edit samples through this image filter")]
    Filter,
    #[error("the JPEG colour transform is ambiguous")]
    Ambiguous,
    #[error("the image exceeds 80 million pixels")]
    TooLarge,
    #[error("the image could not be decoded or is shorter than its declared dimensions require")]
    Corrupt,
}
fn checked_area(w: u32, h: u32) -> Result<usize, NotDecoded> {
    let pixels = u64::from(w) * u64::from(h);
    if pixels == 0 {
        return Err(NotDecoded::Corrupt);
    }
    if pixels > images::MAX_PIXELS {
        return Err(NotDecoded::TooLarge);
    }
    usize::try_from(pixels).map_err(|_| NotDecoded::TooLarge)
}
pub fn decode_samples(doc: &Document, image: &Stream, budget: &mut ImageBudget) -> Result<Samples, NotDecoded> {
    use NotDecoded::*;
    let d = &image.dict;
    let field = |name: &[u8]| d.get(name).map(|value| doc.resolve(value));
    if matches!(field(b"ImageMask").as_deref(), Some(Object::Bool(true))) {
        return Err(StencilMask);
    }
    let jpeg = images::is_dct(image).ok_or(Filter)?;
    let components = d.get(b"ColorSpace").and_then(|v| images::components(doc, v)).ok_or(ColourSpace)?;
    let bits = field(b"BitsPerComponent").and_then(|v| v.as_int()).unwrap_or_default();
    let bilevel = bits == 1 && components == 1;
    if !bilevel && bits != 8 {
        return Err(BitDepth(bits));
    }
    let dim = |key: &[u8]| u32::try_from(field(key).and_then(|n| n.as_int()).ok_or(Corrupt)?).map_err(|_| Corrupt);
    let (width, height) = (dim(b"Width")?, dim(b"Height")?);
    let area = checked_area(width, height)?;
    if bilevel && jpeg {
        return Err(Corrupt);
    }
    let mut inverted = false;
    if let Some(decode) = d.get(b"Decode")
        && !images::is_identity_decode(doc, decode, components)
    {
        let range = doc.resolve(decode);
        let [low, high] = range.as_array().ok_or(Decode)?.as_slice() else { return Err(Decode) };
        if !bilevel || doc.resolve(low).as_f64() != Some(1.) || doc.resolve(high).as_f64() != Some(0.) {
            return Err(Decode);
        }
        inverted = true;
    }
    if jpeg && components == 3 && images::ycc_encoded(doc, image).is_none() {
        return Err(Ambiguous);
    }
    let data = if bilevel {
        let columns = width as usize;
        let pitch = columns.div_ceil(8);
        let expected = pitch * height as usize;
        let max = images::allowance(expected, height).ok_or(TooLarge)?;
        let packed = budget.decode_filters(doc, image, max).map_err(|_| Corrupt)?;
        let mut pixels = Vec::with_capacity(area);
        let flip = if inverted { 255 } else { 0 };
        for line in packed.get(..expected).ok_or(Corrupt)?.chunks_exact(pitch) {
            for (i, byte) in line.iter().enumerate() {
                let value = byte ^ flip;
                for shift in 0..8.min(columns - i * 8) {
                    pixels.push(((value << shift) >> 7) * 255);
                }
            }
        }
        pixels
    } else {
        images::pixels(doc, image, components, budget).ok_or(Corrupt)?
    };
    if data.len() != area.checked_mul(components).ok_or(TooLarge)? {
        return Err(Corrupt);
    }
    Ok(Samples { width, height, components, data, jpeg, bilevel, inverted })
}
pub fn encode_samples(old: &Stream, samples: &Samples, quality: u8) -> Option<Stream> {
    let (n, w, h) = (samples.components, samples.width, samples.height);
    if !matches!(n, 1 | 3) || samples.data.len() != checked_area(w, h).ok()?.checked_mul(n)? {
        return None;
    }
    let mut dict = old.dict.clone();
    for obsolete in ["Length", "DL", "DecodeParms", "Filter"] {
        dict.remove(obsolete.as_bytes());
    }
    dict.set("BitsPerComponent", Object::Int(if samples.bilevel { 1 } else { 8 }));
    if samples.bilevel {
        if n != 1 {
            return None;
        }
        let mut packed = Vec::with_capacity((w as usize).div_ceil(8) * h as usize);
        for line in samples.data.chunks_exact(w as usize) {
            for group in line.chunks(8) {
                let mut block = 0u8;
                for (offset, &grey) in group.iter().enumerate() {
                    block |= u8::from((grey >= 128) ^ samples.inverted) << (7 - offset);
                }
                packed.push(block);
            }
        }
        return Some(Stream::flate(dict, &packed));
    }
    if !samples.jpeg {
        return Some(Stream::flate(dict, &samples.data));
    }
    dict.set("Filter", Object::name("DCTDecode"));
    Some(Stream::from_raw(dict, images::jpeg(&samples.data, n, w, h, quality)?))
}

#[cfg(test)]
mod tests {
    use super::*;
    use craft_pdf::cos::Dict;

    fn image(dict: &[(&str, Object)], raw: Vec<u8>) -> Stream {
        let mut d = Dict::new();
        d.set(b"Type".to_vec(), Object::name("XObject"));
        d.set(b"Subtype".to_vec(), Object::name("Image"));
        for (k, v) in dict {
            d.set(k.as_bytes().to_vec(), v.clone());
        }
        Stream::from_raw(d, raw)
    }

    fn doc() -> Document {
        let pdf = b"%PDF-1.7\n1 0 obj\n<< /Type /Catalog /Pages 2 0 R >>\nendobj\n2 0 obj\n<< /Type /Pages /Kids [] /Count 0 >>\nendobj\ntrailer\n<< /Root 1 0 R >>\n%%EOF\n";
        Document::open(std::sync::Arc::new(pdf.to_vec())).unwrap()
    }

    #[test]
    fn grey_samples_round_trip_losslessly_and_keep_the_other_entries() {
        let px: Vec<u8> = (0..12 * 5).map(|i| (i * 4) as u8).collect();
        let s = image(
            &[
                ("Width", Object::Int(12)),
                ("Height", Object::Int(5)),
                ("ColorSpace", Object::name("DeviceGray")),
                ("BitsPerComponent", Object::Int(8)),
                ("Interpolate", Object::Bool(true)),
            ],
            px.clone(),
        );
        let got = decode_samples(&doc(), &s, &mut ImageBudget::with_work(u64::MAX)).unwrap();
        assert_eq!((got.width, got.height, got.components, got.jpeg, got.bilevel), (12, 5, 1, false, false));
        assert_eq!(got.data, px);
        let back = encode_samples(&s, &got, 90).unwrap();
        assert_eq!(back.dict.name(b"Filter"), Some(&b"FlateDecode"[..]));
        assert_eq!(back.dict.get(b"Interpolate"), Some(&Object::Bool(true)));
        assert_eq!(decode_samples(&doc(), &back, &mut ImageBudget::with_work(u64::MAX)).unwrap().data, px);
    }

    #[test]
    fn bilevel_samples_keep_their_decode_array_and_bits() {
        // 10 × 2: first row black on the left half, second row all white; [1 0] makes 1 black.
        let raw = vec![0b1111_1000, 0b0000_0000, 0, 0];
        let s = image(
            &[
                ("Width", Object::Int(10)),
                ("Height", Object::Int(2)),
                ("ColorSpace", Object::name("DeviceGray")),
                ("BitsPerComponent", Object::Int(1)),
                ("Decode", Object::Array(vec![Object::Int(1), Object::Int(0)])),
            ],
            raw.clone(),
        );
        let got = decode_samples(&doc(), &s, &mut ImageBudget::with_work(u64::MAX)).unwrap();
        assert!(got.bilevel);
        assert_eq!(&got.data[..10], &[0, 0, 0, 0, 0, 255, 255, 255, 255, 255]);
        assert!(got.data[10..].iter().all(|&v| v == 255));
        assert!(got.inverted);
        let back = encode_samples(&s, &got, 90).unwrap();
        assert_eq!(back.dict.int(b"BitsPerComponent"), Some(1));
        assert!(back.dict.get(b"Decode").is_some());
        assert_eq!(back.decoded().unwrap(), raw);
    }

    #[test]
    fn bilevel_decode_parms_by_reference_decode_like_direct_ones() {
        // 10 × 2 with a TIFF predictor: each 1 bit flips the pixel from the one to its left.
        let packed = vec![0b1000_0000, 0b0000_0000, 0b0100_0000, 0b0000_0000];
        let parms = || {
            let mut p = craft_pdf::cos::Dict::new();
            for (k, v) in [("Predictor", 2), ("Colors", 1), ("BitsPerComponent", 1), ("Columns", 10)] {
                p.set(k.as_bytes().to_vec(), Object::Int(v));
            }
            Object::Dict(p)
        };
        let dict = [
            ("Width", Object::Int(10)),
            ("Height", Object::Int(2)),
            ("ColorSpace", Object::name("DeviceGray")),
            ("BitsPerComponent", Object::Int(1)),
        ];
        let mut d = doc();
        let mut direct = Stream::flate(image(&dict, vec![]).dict, &packed);
        direct.dict.set(b"DecodeParms".to_vec(), parms());
        let mut indirect = direct.clone();
        let r = d.add(parms());
        indirect.dict.set(b"DecodeParms".to_vec(), Object::Ref(r));
        let a = decode_samples(&d, &direct, &mut ImageBudget::with_work(u64::MAX)).unwrap();
        let b = decode_samples(&d, &indirect, &mut ImageBudget::with_work(u64::MAX)).unwrap();
        // Row 1: white from x = 0 on; row 2: black at x = 0, white from x = 1 on.
        assert_eq!(&a.data[..10], &[255; 10]);
        assert_eq!(&a.data[10..], &[0, 255, 255, 255, 255, 255, 255, 255, 255, 255]);
        assert_eq!(b, a);
    }

    #[test]
    fn what_is_not_supported_says_why_and_never_panics() {
        let base = |extra: &[(&str, Object)], raw: Vec<u8>| {
            let mut d: Vec<(&str, Object)> = vec![
                ("Width", Object::Int(4)),
                ("Height", Object::Int(4)),
                ("ColorSpace", Object::name("DeviceGray")),
                ("BitsPerComponent", Object::Int(8)),
            ];
            d.extend(extra.iter().cloned());
            decode_samples(&doc(), &image(&d, raw), &mut ImageBudget::with_work(u64::MAX))
        };
        assert_eq!(base(&[("ColorSpace", Object::name("DeviceCMYK"))], vec![0; 64]), Err(NotDecoded::ColourSpace));
        assert_eq!(base(&[("BitsPerComponent", Object::Int(4))], vec![0; 8]), Err(NotDecoded::BitDepth(4)));
        assert_eq!(base(&[("Filter", Object::name("JBIG2Decode"))], vec![0; 8]), Err(NotDecoded::Filter));
        // JPEG 2000 may leave the colour space and bit depth to its data: the format is the reason.
        let jpx = |dict: &[(&str, Object)]| decode_samples(&doc(), &image(dict, vec![0; 8]), &mut ImageBudget::with_work(u64::MAX));
        let size = [("Width", Object::Int(4)), ("Height", Object::Int(4)), ("Filter", Object::name("JPXDecode"))];
        assert_eq!(jpx(&size), Err(NotDecoded::Filter));
        assert_eq!(jpx(&[size[0].clone(), size[1].clone(), size[2].clone(), ("ColorSpace", Object::name("DeviceRGB"))]), Err(NotDecoded::Filter));
        assert_eq!(base(&[("ImageMask", Object::Bool(true))], vec![0; 8]), Err(NotDecoded::StencilMask));
        assert_eq!(base(&[("Decode", Object::Array(vec![Object::Int(1), Object::Int(0)]))], vec![0; 16]), Err(NotDecoded::Decode));
        // Too short, a huge size, a broken JPEG, no size at all.
        assert_eq!(base(&[], vec![0; 5]), Err(NotDecoded::Corrupt));
        assert_eq!(base(&[("Width", Object::Int(1 << 30)), ("Height", Object::Int(1 << 30))], vec![0; 16]), Err(NotDecoded::TooLarge));
        assert_eq!(base(&[("Filter", Object::name("DCTDecode"))], vec![0xFF, 0xD8, 1, 2, 3]), Err(NotDecoded::Corrupt));
        assert_eq!(base(&[("Width", Object::Int(-3))], vec![0; 16]), Err(NotDecoded::Corrupt));
        // Samples that don't fit the image are refused when written back.
        let s = image(&[("Width", Object::Int(4)), ("Height", Object::Int(4))], vec![0; 16]);
        let wrong = Samples { width: 4, height: 4, components: 1, data: vec![0; 15], jpeg: false, bilevel: false, inverted: false };
        assert!(encode_samples(&s, &wrong, 90).is_none());
    }
}
