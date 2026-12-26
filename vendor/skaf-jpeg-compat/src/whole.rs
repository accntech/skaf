//! Whole-frame JPEG decode with bounded output and explicit color interpretation.
#![forbid(unsafe_code)]

use std::fmt;

use oxiarc_jpeg::{
    BorrowedRawDecoder, DecodeLimits, DecodeOptions, FloatPlane, FrameHeader, ImageInfo, JpegError,
    Scale,
};

use skaf_jpeg_bands::{InverseDct, Tap};

pub const MAX_SHRINK: u8 = 3;

#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum Error {
    Malformed(String),
    Unsupported(String),
    LimitExceeded(String),
}

impl fmt::Display for Error {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Malformed(detail) => write!(formatter, "malformed JPEG: {detail}"),
            Self::Unsupported(detail) => formatter.write_str(detail),
            Self::LimitExceeded(detail) => write!(formatter, "limit exceeded: {detail}"),
        }
    }
}

impl std::error::Error for Error {}

impl From<JpegError> for Error {
    fn from(error: JpegError) -> Self {
        let detail = error.to_string();
        match error {
            JpegError::LimitExceeded(_) => Self::LimitExceeded(detail),
            JpegError::Unsupported(_) => Self::Unsupported(detail),
            _ => Self::Malformed(detail),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub struct Limits {
    pub max_pixels: u64,
    pub max_alloc: u64,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            max_pixels: 1 << 30,
            max_alloc: if cfg!(target_pointer_width = "64") {
                8 << 30
            } else {
                1 << 30
            },
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Samples {
    U8(Vec<u8>),
    U16(Vec<u16>),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Decoded {
    pub width: u32,
    pub height: u32,
    pub components: u8,
    pub samples: Samples,
    pub damaged: bool,
}

pub fn decode(
    bytes: &[u8],
    limits: &Limits,
    adobe_transform: Option<u8>,
) -> Result<Decoded, Error> {
    decode_at_scale(bytes, limits, adobe_transform, Scale::FULL)
}

pub fn decode_reduced(
    bytes: &[u8],
    limits: &Limits,
    adobe_transform: Option<u8>,
    shrink: u8,
) -> Result<Decoded, Error> {
    let scale = match shrink {
        1 => Scale::ONE_HALF,
        2 => Scale::ONE_QUARTER,
        3 => Scale::ONE_EIGHTH,
        _ => return Err(Error::Malformed("shrink must be 1..=3".into())),
    };
    decode_at_scale(bytes, limits, adobe_transform, scale)
}

fn decode_at_scale(
    bytes: &[u8],
    limits: &Limits,
    adobe_transform: Option<u8>,
    scale: Scale,
) -> Result<Decoded, Error> {
    let byte_cap = limits.max_alloc.min(isize::MAX as u64);
    let mut decoder = BorrowedRawDecoder::new(
        bytes,
        DecodeOptions {
            limits: DecodeLimits {
                max_pixels: limits.max_pixels,
                max_scans: u32::MAX, // The borrowed decoder limits aggregate coefficient visits.
                max_coefficient_bytes: byte_cap,
                max_output_bytes: byte_cap,
                ..DecodeLimits::default()
            },
            scale,
            tolerate_truncated: true,
            ..DecodeOptions::default()
        },
    );
    let info = decoder.read_info()?;
    let frame = decoder
        .frame_header()
        .ok_or_else(|| Error::Malformed("no frame header".into()))?;
    if frame.is_lossless() || !matches!(info.precision, 8 | 12) {
        return Err(Error::Unsupported(format!(
            "JPEG process {:02X} with {}-bit sample precision",
            frame.marker, info.precision
        )));
    }
    let color = Color::select(&info, adobe_transform)?;
    let output = u64::from(info.scaled_width)
        * u64::from(info.scaled_height)
        * u64::from(info.num_components);
    check_storage(frame, &info, output, byte_cap)?;
    let output_len = output as usize;
    let channels = usize::from(info.num_components);
    let width = info.scaled_width as usize;
    let height = info.scaled_height as usize;
    let ceiling = (1 << info.precision) - 1;
    let dct = InverseDct::new(usize::from(scale.numerator()), info.precision)
        .map_err(|_| Error::Malformed("unsupported JPEG DCT output geometry".into()))?;
    let reconstruction: oxiarc_jpeg::DctRenderer =
        Box::new(move |coefficients, quantizers, out| {
            let ordered_coefficients = ZIGZAG.map(|index| coefficients[index]);
            let ordered_quantizers = ZIGZAG.map(|index| quantizers[index]);
            dct.block(&ordered_coefficients, &ordered_quantizers, out);
        });
    let map = Upsample::new(frame, width, height, scale)?;
    let mut samples = if info.precision == 8 {
        Samples::U8(reserve(output_len)?)
    } else {
        Samples::U16(reserve(output_len)?)
    };
    let damaged = decoder.decode_float(reconstruction, |planes| {
        map.render(planes, |pixel| {
            let converted = color.convert(pixel, ceiling);
            let values = converted.into_iter().take(channels);
            match &mut samples {
                Samples::U8(output) => output.extend(values.map(|value| value.round() as u8)),
                Samples::U16(output) => output.extend(values.map(|value| {
                    (value * (f32::from(u16::MAX) / f32::from(ceiling))).round() as u16
                })),
            }
        });
    })?;
    Ok(Decoded {
        width: info.scaled_width,
        height: info.scaled_height,
        components: info.num_components,
        samples,
        damaged,
    })
}

fn reserve<T>(len: usize) -> Result<Vec<T>, Error> {
    let mut buffer = Vec::new();
    buffer
        .try_reserve_exact(len)
        .map_err(|_| Error::LimitExceeded("cannot reserve the JPEG output buffer".into()))?;
    Ok(buffer)
}

fn check_storage(
    frame: &FrameHeader,
    info: &ImageInfo,
    output_samples: u64,
    byte_cap: u64,
) -> Result<(), Error> {
    // Every output plane fits in the full-sized MCU grid, even when the
    // selected IDCT reduces the image. Progressive decoding retains four
    // additional bytes for each coefficient in this same padded grid.
    let padded: u64 = frame
        .components
        .iter()
        .map(|component| {
            u64::from(component.blocks_per_line_padded)
                * u64::from(component.blocks_per_column_padded)
                * 64
        })
        .sum();
    let bytes_per_sample = if info.precision == 8 { 1 } else { 2 };
    let output = output_samples * bytes_per_sample;
    let full_output = u64::from(frame.width)
        * u64::from(frame.height)
        * u64::from(info.num_components)
        * bytes_per_sample;
    let planes_and_coefficients = padded * if frame.is_progressive() { 8 } else { 4 };
    let horizontal_maps = frame
        .components
        .iter()
        .filter(|component| component.h != frame.hmax)
        .count() as u64
        * u64::from(frame.width)
        * size_of::<Tap>() as u64;
    let combined = (planes_and_coefficients + horizontal_maps + full_output).max(output);
    if combined > byte_cap {
        return Err(Error::LimitExceeded(format!(
            "{combined} bytes of decoder buffers and output exceed the limit of {byte_cap}"
        )));
    }
    Ok(())
}

#[derive(Clone, Copy, Debug)]
enum Color {
    Gray,
    Rgb,
    Ycbcr,
    InvertedCmyk,
    Ycck,
}

impl Color {
    fn select(info: &ImageInfo, adobe: Option<u8>) -> Result<Self, Error> {
        Ok(match info.components() {
            [_] => Self::Gray,
            [r, g, b] if adobe == Some(0) || [r.id, g.id, b.id] == *b"RGB" => Self::Rgb,
            [_, _, _] => Self::Ycbcr,
            [_, _, _, _] if adobe == Some(2) => Self::Ycck,
            [_, _, _, _] => Self::InvertedCmyk,
            _ => {
                return Err(Error::Unsupported(format!(
                    "{} JPEG components",
                    info.num_components
                )));
            }
        })
    }

    fn convert(self, pixel: [f32; 4], ceiling: u16) -> [f32; 4] {
        let ceiling = f32::from(ceiling);
        let converted = match self {
            Self::Gray | Self::Rgb => pixel,
            Self::InvertedCmyk => pixel.map(|value| ceiling - value),
            Self::Ycbcr | Self::Ycck => {
                // JFIF/T.871 full-range conversion. YCCK stores inverted K,
                // and its converted YCbCr channels already represent ink.
                let [y, cb, cr, k] = pixel;
                let midpoint = (ceiling + 1.) / 2.;
                let cb = cb - midpoint;
                let cr = cr - midpoint;
                [
                    y + 1.402 * cr,
                    y - 0.344_136 * cb - 0.714_136 * cr,
                    y + 1.772 * cb,
                    ceiling - k,
                ]
            }
        };
        converted.map(|value| value.clamp(0., ceiling))
    }
}

// T.81 Annex A.6, spectral stream order.
const ZIGZAG: [usize; 64] = [
    0, 1, 8, 16, 9, 2, 3, 10, 17, 24, 32, 25, 18, 11, 4, 5, 12, 19, 26, 33, 40, 48, 41, 34, 27, 20,
    13, 6, 7, 14, 21, 28, 35, 42, 49, 56, 57, 50, 43, 36, 29, 22, 15, 23, 30, 37, 44, 51, 58, 59,
    52, 45, 38, 31, 39, 46, 53, 60, 61, 54, 47, 55, 62, 63,
];

struct Upsample {
    width: usize,
    height: usize,
    components: usize,
    taps: [Vec<Tap>; 4],
    vertical: [usize; 4],
    max_vertical: usize,
}

impl Upsample {
    fn new(frame: &FrameHeader, width: usize, height: usize, scale: Scale) -> Result<Self, Error> {
        let mut taps = std::array::from_fn(|_| Vec::new());
        let mut vertical = [1; 4];
        let max_horizontal = usize::from(frame.hmax);
        for (index, component) in frame.components.iter().enumerate() {
            let horizontal = usize::from(component.h);
            vertical[index] = usize::from(component.v);
            if horizontal != max_horizontal {
                let component_width =
                    (usize::from(frame.width) * usize::from(scale.numerator()) * horizontal)
                        .div_ceil(8 * max_horizontal);
                taps[index] = reserve(width)?;
                taps[index].extend(
                    (0..width).map(|x| Tap::at(x, component_width, horizontal, max_horizontal)),
                );
            }
        }
        Ok(Self {
            width,
            height,
            components: frame.components.len(),
            taps,
            vertical,
            max_vertical: usize::from(frame.vmax),
        })
    }

    fn render(&self, planes: [Option<FloatPlane<'_>>; 4], mut sink: impl FnMut([f32; 4])) {
        for y in 0..self.height {
            let rows = std::array::from_fn::<_, 4, _>(|index| {
                let plane = planes[index]?;
                let tap = Tap::at(y, plane.height, self.vertical[index], self.max_vertical);
                let row = |index: u16| {
                    let start = usize::from(index) * plane.stride;
                    &plane.samples[start..start + plane.width]
                };
                Some((tap.weight, row(tap.first), row(tap.second)))
            });
            for x in 0..self.width {
                let mut pixel = [0.; 4];
                for (index, row) in rows[..self.components].iter().enumerate() {
                    let (weight, upper, lower) = row.expect("one plane per frame component");
                    pixel[index] = if let Some(tap) = self.taps[index].get(x) {
                        let first = tap.sample(upper);
                        first + (tap.sample(lower) - first) * weight
                    } else {
                        let first = upper[x];
                        first + (lower[x] - first) * weight
                    };
                }
                sink(pixel);
            }
        }
    }
}
