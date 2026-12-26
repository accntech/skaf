use std::io::{self, Cursor, Read, Seek, SeekFrom};

use image::{DynamicImage, GrayAlphaImage, GrayImage, RgbImage, RgbaImage};
use tiff::decoder::{Decoder, DecodingResult, Limits};
use tiff::tags::Tag;
use tiff::{ColorType, TiffError};

use super::{Refusal, headers, too_large};

/// The TIFF decoder can read packed grayscale levels, which have the same storage
/// as palette indices. Present palette metadata as grayscale while borrowing the
/// compressed image intact, then expand those indices using its actual color map.
/// The same view exposes Lab and WhiteIsZero multiband samples as raw channels.
struct Samples<'a> {
    cursor: Cursor<&'a [u8]>,
    patch: Option<(usize, [u8; 2])>,
}

impl Read for Samples<'_> {
    fn read(&mut self, output: &mut [u8]) -> io::Result<usize> {
        let start = self.cursor.position() as usize;
        let count = self.cursor.read(output)?;
        if let Some((at, bytes)) = self.patch {
            for (index, value) in bytes.into_iter().enumerate() {
                if let Some(offset) = (at + index).checked_sub(start).filter(|&i| i < count) {
                    output[offset] = value;
                }
            }
        }
        Ok(count)
    }
}

impl Seek for Samples<'_> {
    fn seek(&mut self, position: SeekFrom) -> io::Result<u64> {
        self.cursor.seek(position)
    }
}

pub(super) fn decode(bytes: &[u8], width: u32, height: u32, budget: u64) -> Result<DynamicImage, Refusal> {
    let too_large = || too_large(width, height);
    let error = |error| match error {
        TiffError::LimitsExceeded => too_large(),
        other => Refusal::Broken(other.to_string()),
    };
    let metadata = headers::tiff(bytes).ok_or_else(|| Refusal::Broken("invalid TIFF directory".into()))?;
    let redirect = match metadata.photo {
        3 => Some(1u16),
        8 | 9 => Some(2),
        0 if metadata.samples > 1 => Some(1),
        _ => None,
    };
    let patch =
        redirect.zip(metadata.photometric_field).map(|(value, (at, little))| (at, if little { value.to_le_bytes() } else { value.to_be_bytes() }));
    let input = Samples { cursor: Cursor::new(bytes), patch };
    let mut decoder = Decoder::new(input).map_err(error)?;
    if decoder.dimensions().map_err(error)? != (width, height) {
        return Err(Refusal::Broken("inconsistent TIFF dimensions".into()));
    }
    let kind = decoder.colortype().map_err(error)?;
    let required = decoder.image_buffer_layout().map_err(error)?;
    let rest = budget.checked_sub(required.complete_len as u64).ok_or_else(too_large)?;
    let packed = crate::rgba_bytes(width, height).ok_or_else(too_large)?;
    if rest < packed {
        return Err(too_large());
    }
    let mut limits = Limits::default();
    limits.decoding_buffer_size = required.complete_len;
    limits.intermediate_buffer_size = usize::try_from(rest).unwrap_or(usize::MAX);
    limits.ifd_value_size = limits.ifd_value_size.min(limits.intermediate_buffer_size);
    let palette = if metadata.photo == 3 {
        let colors = 1usize
            .checked_shl(u32::from(kind.bit_depth()))
            .filter(|&count| count <= 65_536)
            .ok_or_else(|| Refusal::Broken("invalid TIFF palette depth".into()))?;
        let palette_bytes = metadata.palette_bytes();
        if palette_bytes > rest {
            return Err(too_large());
        }
        let mut metadata_limits = limits.clone();
        metadata_limits.decoding_buffer_size = palette_bytes as usize;
        metadata_limits.ifd_value_size = palette_bytes as usize;
        decoder = decoder.with_limits(metadata_limits);
        let table = decoder.get_tag_u16_vec(Tag::ColorMap).map_err(error)?;
        if table.len() != colors * 3 {
            return Err(Refusal::Broken("invalid TIFF color map".into()));
        }
        limits.intermediate_buffer_size = limits.intermediate_buffer_size.saturating_sub(table.len() * size_of::<u16>());
        Some((table, colors))
    } else {
        None
    };
    decoder = decoder.with_limits(limits);

    let mut result = DecodingResult::U8(Vec::new());
    let layout = decoder.read_image_to_buffer(&mut result).map_err(error)?;
    if result.as_buffer(0).as_bytes().len() < layout.complete_len {
        return Err(too_large());
    }
    let gray = metadata.photo <= 1;
    let invert = metadata.photo == 0 && redirect.is_some();
    let lab = matches!(metadata.photo, 8 | 9);
    let invalid = || Refusal::Broken("invalid TIFF pixel layout".into());
    match (result, kind, layout.planes, palette) {
        (DecodingResult::U8(data), ColorType::Gray(8), 1, None) => unpack(width, height, data, 1),
        (DecodingResult::U8(data), ColorType::GrayA(8) | ColorType::Multiband { bit_depth: 8, num_samples: 2 }, 1, None) if gray && !invert => {
            unpack(width, height, data, 2)
        }
        (DecodingResult::U8(data), ColorType::RGB(8), 1, None) if !lab => unpack(width, height, data, 3),
        (DecodingResult::U8(data), ColorType::RGBA(8), 1, None) if !lab => unpack(width, height, data, 4),
        (DecodingResult::U8(data), ColorType::Gray(1 | 2 | 4 | 8), 1, palette) => {
            let bits = usize::from(kind.bit_depth());
            let stride = layout.row_stride.ok_or_else(invalid)?.get();
            let channels = if palette.is_some() { 3 } else { 1 };
            let pixels = packed / 4;
            let mut output = Vec::with_capacity(usize::try_from(pixels * channels).map_err(|_| too_large())?);
            let mask = 255u8 >> (8 - bits);
            for row in data.chunks_exact(stride).take(height as usize) {
                for x in 0..width as usize {
                    let at = x * bits;
                    let packed = *row.get(at / 8).ok_or_else(invalid)?;
                    let v = (packed >> (8 - bits - at % 8)) & mask;
                    if let Some((colors, count)) = palette.as_ref() {
                        let index = usize::from(v);
                        output.extend([hi(colors[index]), hi(colors[count + index]), hi(colors[2 * count + index])]);
                    } else {
                        output.push(v * (255 / mask));
                    }
                }
            }
            unpack(width, height, output, channels as usize)
        }
        (DecodingResult::U16(data), ColorType::Gray(16), 1, Some((table, count))) => {
            let rgba = data
                .into_iter()
                .flat_map(|i| {
                    let i = usize::from(i);
                    [hi(table[i]), hi(table[count + i]), hi(table[2 * count + i]), 255]
                })
                .collect();
            unpack(width, height, rgba, 4)
        }
        (data, kind, planes, None) => {
            let channels = usize::from(kind.num_samples());
            let pixels = usize::try_from(packed / 4).map_err(|_| too_large())?;
            let final_channels = match (&data, kind) {
                (DecodingResult::U8(_), ColorType::Multiband { num_samples: 2, .. }) if gray => 2,
                (DecodingResult::U8(_), ColorType::Multiband { .. }) if gray => 1,
                (DecodingResult::U8(_), ColorType::RGB(_) | ColorType::YCbCr(_)) if !lab => 3,
                _ => 4,
            };
            let mut output = Vec::with_capacity(pixels.checked_mul(final_channels).ok_or_else(too_large)?);
            let float_byte = |v: f64| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
            let native = |index: usize| match &data {
                DecodingResult::U8(values) => values.get(index).copied(),
                DecodingResult::U16(values) => values.get(index).copied().map(hi),
                DecodingResult::U32(values) => values.get(index).map(|&v| float_byte(f64::from(v) / f64::from(u32::MAX))),
                DecodingResult::U64(values) => values.get(index).map(|&v| float_byte(v as f64 / u64::MAX as f64)),
                DecodingResult::F16(values) => values.get(index).map(|v| float_byte(v.to_f64())),
                DecodingResult::F32(values) => values.get(index).map(|&v| float_byte(f64::from(v))),
                DecodingResult::F64(values) => values.get(index).map(|&v| float_byte(v)),
                _ => None,
            };
            for pixel in 0..pixels {
                let index = |c: usize| if planes == 1 { pixel * channels + c } else { c * pixels + pixel };
                let sample = |c| native(index(c)).ok_or_else(invalid);
                if lab {
                    let from_lab_u8 = |v| if metadata.photo == 8 { f64::from(v as i8) } else { f64::from(v) - 128.0 };
                    let from_lab_u16 = |v| if metadata.photo == 8 { f64::from(v as i16) / 256.0 } else { f64::from(v) / 256.0 - 128.0 };
                    let normalized = match &data {
                        DecodingResult::U16(values) => values
                            .get(index(0))
                            .zip(values.get(index(1)))
                            .zip(values.get(index(2)))
                            .map(|((&l, &a), &b)| (f64::from(l) / 655.35, from_lab_u16(a), from_lab_u16(b)))
                            .ok_or_else(invalid)?,
                        _ => (f64::from(sample(0)?) / 2.55, from_lab_u8(sample(1)?), from_lab_u8(sample(2)?)),
                    };
                    let rgb = lab_to_rgb(normalized);
                    output.extend([rgb[0], rgb[1], rgb[2], if channels == 4 { sample(3)? } else { 255 }]);
                    continue;
                }
                let color = match kind {
                    ColorType::Gray(_) => [sample(0)?, sample(0)?, sample(0)?, 255],
                    ColorType::GrayA(_) | ColorType::Multiband { .. } if gray => {
                        let value = sample(0)?;
                        let y = if invert { 255 - value } else { value };
                        let alpha = if channels == 2 { sample(1)? } else { 255 };
                        if final_channels < 3 {
                            output.extend_from_slice(&[y, alpha][..final_channels]);
                            continue;
                        }
                        [y, y, y, alpha]
                    }
                    ColorType::RGB(_) => [sample(0)?, sample(1)?, sample(2)?, 255],
                    ColorType::RGBA(_) => [sample(0)?, sample(1)?, sample(2)?, sample(3)?],
                    ColorType::CMYK(_) | ColorType::CMYKA(_) => {
                        let k = u16::from(255 - sample(3)?);
                        let ink = |v| ((u16::from(255 - v) * k + 127) / 255) as u8;
                        let alpha = if channels == 5 { sample(4)? } else { 255 };
                        [ink(sample(0)?), ink(sample(1)?), ink(sample(2)?), alpha]
                    }
                    ColorType::YCbCr(_) => {
                        let y = f32::from(sample(0)?);
                        let cb = f32::from(sample(1)?) - 128.0;
                        let cr = f32::from(sample(2)?) - 128.0;
                        let s = |v: f32| v.round().clamp(0.0, 255.0) as u8;
                        [s(y + 1.402 * cr), s(y - 0.344_136 * cb - 0.714_136 * cr), s(y + 1.772 * cb), 255]
                    }
                    _ => return Err(invalid()),
                };
                output.extend_from_slice(&color[..final_channels]);
            }
            unpack(width, height, output, final_channels)
        }
        _ => Err(invalid()),
    }
}

fn unpack(width: u32, height: u32, data: Vec<u8>, channels: usize) -> Result<DynamicImage, Refusal> {
    match channels {
        1 => GrayImage::from_raw(width, height, data).map(DynamicImage::ImageLuma8),
        2 => GrayAlphaImage::from_raw(width, height, data).map(DynamicImage::ImageLumaA8),
        3 => RgbImage::from_raw(width, height, data).map(DynamicImage::ImageRgb8),
        _ => RgbaImage::from_raw(width, height, data).map(DynamicImage::ImageRgba8),
    }
    .ok_or_else(|| Refusal::Broken("invalid TIFF pixel layout".into()))
}

/// CIE Lab to D50 XYZ, then chromatically adapted linear sRGB.
fn lab_to_rgb((l, a, b): (f64, f64, f64)) -> [u8; 3] {
    let lab_curve = |v: f64| {
        let delta = 6.0 / 29.0;
        if v > delta { v.powi(3) } else { 3.0 * delta * delta * (v - 4.0 / 29.0) }
    };
    let y = (l + 16.0) / 116.0;
    let (x, y, z) = (0.96422 * lab_curve(y + a / 500.0), lab_curve(y), 0.82521 * lab_curve(y - b / 200.0));
    let srgb = |linear: f64| {
        let gamma = if linear <= 0.003_130_8 { linear * 12.92 } else { 1.055 * linear.powf(1.0 / 2.4) - 0.055 };
        (gamma.clamp(0.0, 1.0) * 255.0).round() as u8
    };
    [
        srgb(3.133_856_1 * x - 1.616_866_7 * y - 0.490_614_6 * z),
        srgb(-0.978_768_4 * x + 1.916_141_5 * y + 0.033_454_0 * z),
        srgb(0.071_945_3 * x - 0.228_991_4 * y + 1.405_242_7 * z),
    ]
}

fn hi(value: u16) -> u8 {
    ((u32::from(value) + 128) / 257) as u8
}
