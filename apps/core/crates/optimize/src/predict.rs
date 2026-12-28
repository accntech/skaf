//! Select the shortest valid Flate representation of a complete raster.
use craft_pdf::{
    cos::{Dict, Document, Object, Stream},
    filters::{self, Filter, Params},
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum FlatePredictor {
    #[default]
    Off,
    Png,
    Auto,
}
impl FlatePredictor {
    pub const ALL: [Self; 3] = [Self::Off, Self::Png, Self::Auto];
    pub fn name(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::Auto => "auto",
            Self::Png => "png",
        }
    }
    pub fn from_name(value: &str) -> Option<Self> {
        let token = value.trim();
        Self::ALL.into_iter().find(|kind| token.eq_ignore_ascii_case(kind.name()))
    }
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct Layout {
    pub(crate) colors: u32,
    pub(crate) bpc: u32,
    pub(crate) columns: u32,
    pub(crate) rows: u32,
}
impl Layout {
    fn byte_count(self) -> Option<usize> {
        if self.rows == 0 || self.columns == 0 || !(1..256).contains(&self.colors) || !matches!(self.bpc, 1 | 2 | 4 | 8 | 16) {
            return None;
        }
        let pixel_bits = u64::from(self.colors * self.bpc);
        let row_bytes = (pixel_bits * u64::from(self.columns)).div_ceil(8);
        usize::try_from(row_bytes.checked_mul(self.rows.into())?).ok()
    }
    fn encode(self, original: &Dict, pixels: &[u8]) -> Option<Stream> {
        if self.byte_count() != Some(pixels.len()) {
            return None;
        }
        let options = Params {
            predictor: 15,
            colors: self.colors.into(),
            columns: self.columns.into(),
            bits_per_component: self.bpc.into(),
            ..Default::default()
        };
        let bytes = filters::encode(&Filter::Flate, &options, pixels).ok()?;
        let mut params = Dict::new();
        for (field, n) in [("Predictor", 15), ("Columns", self.columns), ("Colors", self.colors), ("BitsPerComponent", self.bpc)] {
            params.set(field.as_bytes().to_vec(), Object::Int(n.into()));
        }
        let mut dict = original.clone();
        dict.remove(b"DL");
        dict.set(b"Filter".to_vec(), Object::name("FlateDecode"));
        dict.set(b"DecodeParms".to_vec(), Object::Dict(params));
        Some(Stream::from_raw(dict, bytes))
    }
}
fn flate_image_under(dict: Dict, pixels: &[u8], layout: Layout, mode: FlatePredictor, limit: Option<usize>) -> Stream {
    // Avoid the plain pass for forced PNG, and never compute it twice for Auto.
    let Some(encoded) = (mode != FlatePredictor::Off).then(|| layout.encode(&dict, pixels)).flatten() else { return Stream::flate(dict, pixels) };
    let size = crate::stored_len(&encoded);
    if let (Some(cap), Some(length)) = (limit, size)
        && length >= cap
    {
        return Stream::flate(dict, pixels);
    }
    if mode == FlatePredictor::Png {
        return encoded;
    }
    let raw = Stream::flate(dict, pixels);
    if size.zip(crate::stored_len(&raw)).is_some_and(|(predicted, plain)| predicted < plain) { encoded } else { raw }
}
pub(crate) fn flate_image(dict: Dict, samples: &[u8], layout: Layout, predictor: FlatePredictor) -> Stream {
    flate_image_under(dict, samples, layout, predictor, None)
}
pub(crate) fn flate_one_bit(dict: Dict, samples: &[u8], (columns, rows): (u32, u32), predictor: FlatePredictor, limit: Option<usize>) -> Stream {
    let mono = Layout { columns, rows, bpc: 1, colors: 1 };
    flate_image_under(dict, samples, mono, predictor, limit)
}
pub(crate) fn flate_unfiltered(doc: &Document, dict: Dict, raw: &[u8], mode: FlatePredictor, limit: Option<usize>) -> Stream {
    if mode != FlatePredictor::Off
        && dict.name(b"Subtype") == Some(b"Image")
        && let Some(shape) = image_layout(doc, &dict)
    {
        return flate_image_under(dict, raw, shape, mode, limit);
    }
    Stream::flate(dict, raw)
}
pub(crate) fn is_predicted(stream: &Stream) -> bool {
    let Some(Object::Dict(options)) = stream.dict.get(b"DecodeParms") else { return false };
    matches!(options.int(b"Predictor"), Some(10..=15)) && stream.dict.name(b"Filter") == Some(b"FlateDecode")
}
pub(crate) fn image_layout(doc: &Document, dict: &Dict) -> Option<Layout> {
    let number = |field: &[u8]| u32::try_from(doc.resolve(dict.get(field)?).as_int()?).ok();
    let columns = number(b"Width")?;
    let rows = number(b"Height")?;
    let mask = dict.get(b"ImageMask").is_some_and(|m| matches!(doc.resolve(m).as_ref(), Object::Bool(true)));
    let (colors, bpc) = if mask { (1, 1) } else { (components(doc, dict.get(b"ColorSpace")?, 4)?, number(b"BitsPerComponent")?) };
    Some(Layout { colors, bpc, columns, rows })
}
pub(super) fn components(doc: &Document, space: &Object, max_icc: u32) -> Option<u32> {
    let space = doc.resolve(space);
    if let Some(device) = space.as_name() {
        return match device {
            b"G" | b"DeviceGray" => Some(1),
            b"RGB" | b"DeviceRGB" => Some(3),
            b"CMYK" | b"DeviceCMYK" => Some(4),
            _ => None,
        };
    }
    let spec = space.as_array()?;
    match doc.resolve(spec.first()?).as_name()? {
        b"I" | b"Indexed" | b"Separation" | b"CalGray" => Some(1),
        b"Lab" | b"CalRGB" => Some(3),
        b"DeviceN" => u32::try_from(doc.resolve(spec.get(1)?).as_array()?.len()).ok().filter(|n| *n != 0),
        b"ICCBased" => {
            let profile = doc.resolve(spec.get(1)?);
            let Object::Stream(s) = profile.as_ref() else { return None };
            u32::try_from(s.dict.int(b"N")?).ok().filter(|n| (1..=max_icc).contains(n))
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn layout(colors: u32, bpc: u32, columns: u32, rows: u32) -> Layout {
        Layout { colors, bpc, columns, rows }
    }

    fn decoded(s: &Stream) -> Vec<u8> {
        let max = s.raw.len().saturating_mul(1000).saturating_add(1 << 16);
        craft_pdf::filters::decode(&s.filters(), &s.raw, max).unwrap()
    }

    /// A smooth ramp over `n` components of `bytes` bytes each, `w` × `h`.
    fn ramp(w: usize, h: usize, n: usize) -> Vec<u8> {
        (0..h).flat_map(|y| (0..w).flat_map(move |x| (0..n).map(move |c| ((x * 3 + y * 2 + c * 40) % 256) as u8))).collect()
    }

    fn noise(len: usize) -> Vec<u8> {
        let mut seed = 0x9E37_79B9_7F4A_7C15u64;
        (0..len)
            .map(|_| {
                seed ^= seed << 13;
                seed ^= seed >> 7;
                seed ^= seed << 17;
                (seed >> 24) as u8
            })
            .collect()
    }

    #[test]
    fn a_smooth_image_gets_smaller_predicted_and_decodes_to_the_same_samples() {
        let rgb = ramp(96, 96, 3);
        let l = layout(3, 8, 96, 96);
        let plain = flate_image(Dict::new(), &rgb, l, FlatePredictor::Off);
        let auto = flate_image(Dict::new(), &rgb, l, FlatePredictor::Auto);
        assert!(is_predicted(&auto) && !is_predicted(&plain));
        assert!(crate::stored_len(&auto) < crate::stored_len(&plain), "{} vs {}", auto.raw.len(), plain.raw.len());
        assert_eq!(decoded(&auto), rgb);
    }

    #[test]
    fn auto_keeps_plain_flate_for_noise_and_png_predicts_it_anyway() {
        let n = noise(64 * 64);
        let l = layout(1, 8, 64, 64);
        let auto = flate_image(Dict::new(), &n, l, FlatePredictor::Auto);
        assert!(!is_predicted(&auto));
        assert_eq!(auto.raw, flate_image(Dict::new(), &n, l, FlatePredictor::Off).raw);
        let png = flate_image(Dict::new(), &n, l, FlatePredictor::Png);
        assert!(is_predicted(&png));
        assert_eq!(decoded(&png), n);
    }

    #[test]
    fn only_a_predicted_stream_at_or_over_the_limit_is_reencoded() {
        let pixels = ramp(16, 16, 1);
        let l = layout(1, 8, 16, 16);
        let unrestricted = flate_image_under(Dict::new(), &pixels, l, FlatePredictor::Png, None);
        assert!(is_predicted(&unrestricted));
        let len = crate::stored_len(&unrestricted).unwrap();
        let fitting = flate_image_under(Dict::new(), &pixels, l, FlatePredictor::Png, Some(len + 1));
        assert!(is_predicted(&fitting));
        assert_eq!(fitting.raw, unrestricted.raw);
        let fallback = flate_image_under(Dict::new(), &pixels, l, FlatePredictor::Png, Some(len));
        assert!(!is_predicted(&fallback));
        assert_eq!(decoded(&fallback), pixels);
    }

    #[test]
    fn every_bit_depth_round_trips_through_the_predictor() {
        for (colors, bpc) in [(1, 1), (1, 2), (1, 4), (3, 8), (4, 8), (1, 16), (3, 16)] {
            let (w, h) = (37u32, 11u32);
            let row = (w * colors * bpc).div_ceil(8) as usize;
            let samples: Vec<u8> = (0..row * h as usize).map(|i| (i * 7 % 251) as u8).collect();
            let s = flate_image(Dict::new(), &samples, layout(colors, bpc, w, h), FlatePredictor::Png);
            assert!(is_predicted(&s), "{colors} × {bpc}");
            assert_eq!(decoded(&s), samples, "{colors} × {bpc}");
        }
    }

    /// Worked by hand from §7.4.4.4's filters and the least-sum-of-residuals choice: a 16-bit grey
    /// image of 2 × 3 samples, two bytes a sample. Row 1 gets Sub (residuals 1 2 2 2 against None's
    /// 1 2 3 4), row 2 Up (it repeats row 1), row 3 Sub again (0 16 0 0, less than Up's or Paeth's).
    #[test]
    fn png_predicted_rows_are_the_filter_types_and_residuals_worked_by_hand() {
        let samples = [0x01, 0x02, 0x03, 0x04, 0x01, 0x02, 0x03, 0x04, 0x00, 0x10, 0x00, 0x10];
        let s = flate_image(Dict::new(), &samples, layout(1, 16, 2, 3), FlatePredictor::Png);
        let inflated = craft_pdf::filters::decode(&[(Filter::Flate, Params::default())], &s.raw, 1 << 10).unwrap();
        assert_eq!(inflated, [1, 0x01, 0x02, 0x02, 0x02, 2, 0, 0, 0, 0, 1, 0x00, 0x10, 0x00, 0x00]);
        let parms = s.dict.get(b"DecodeParms").and_then(Object::as_dict).unwrap();
        let ints = [&b"Predictor"[..], b"Colors", b"BitsPerComponent", b"Columns"].map(|k| parms.int(k));
        assert_eq!(ints, [Some(15), Some(1), Some(16), Some(2)]);
    }

    #[test]
    fn samples_that_dont_fill_their_layout_are_stored_plain() {
        let rgb = ramp(16, 16, 3);
        for l in [layout(3, 8, 16, 15), layout(3, 8, 16, 17), layout(3, 3, 16, 16), layout(0, 8, 16, 16), layout(3, 8, u32::MAX, u32::MAX)] {
            assert!(!is_predicted(&flate_image(Dict::new(), &rgb, l, FlatePredictor::Png)), "{l:?}");
        }
    }
}
