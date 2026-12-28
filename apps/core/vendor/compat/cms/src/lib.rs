//! ICC v2 and v4 printer profile conversion. Moxcms handles the profile tags,
//! tone curves and device LUTs. A PCS connection handles absolute colorimetry
//! and black-point compensation between its two per-device transforms.

use moxcms::{
    ColorProfile, DataColorSpace, Layout, Matrix3d, ParsingOptions, ProfileClass, ProfileText,
    RenderingIntent, ToneReprCurve, TransformF32Executor, Vector3, Xyzd,
};
use std::{
    collections::VecDeque,
    fmt,
    sync::{Arc, LazyLock, Mutex},
};

mod lut;

const PROFILE_LIMIT: usize = 32 << 20;
const CACHE_ENTRY_BYTES: usize = 512 << 10;
const CACHE_SIZE: usize = 4;
const D50: [f64; 3] = [0.9642, 1.0, 0.8249];

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum Intent {
    Perceptual = 0,
    #[default]
    RelativeColorimetric = 1,
    Saturation = 2,
    AbsoluteColorimetric = 3,
}

impl Intent {
    pub fn id(self) -> &'static str {
        match self {
            Self::Perceptual => "perceptual",
            Self::RelativeColorimetric => "relative",
            Self::Saturation => "saturation",
            Self::AbsoluteColorimetric => "absolute",
        }
    }

    pub fn from_id(value: &str) -> Option<Self> {
        Self::parse(value)
    }

    pub fn parse(value: &str) -> Option<Self> {
        let mut normalized = [0_u8; 24];
        let mut used = 0;
        for ch in value.bytes().filter(u8::is_ascii_alphanumeric) {
            *normalized.get_mut(used)? = ch.to_ascii_lowercase();
            used += 1;
        }
        match &normalized[..used] {
            b"perceptual" | b"0" => Some(Self::Perceptual),
            b"relative" | b"relativecolorimetric" | b"colorimetric" | b"1" => {
                Some(Self::RelativeColorimetric)
            }
            b"saturation" | b"2" => Some(Self::Saturation),
            b"absolute" | b"absolutecolorimetric" | b"3" => Some(Self::AbsoluteColorimetric),
            _ => None,
        }
    }

    fn device(self) -> RenderingIntent {
        match self {
            Self::Perceptual => RenderingIntent::Perceptual,
            Self::RelativeColorimetric | Self::AbsoluteColorimetric => {
                RenderingIntent::RelativeColorimetric
            }
            Self::Saturation => RenderingIntent::Saturation,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct TransformOptions {
    pub intent: Intent,
    pub bpc: bool,
    pub precise_float: bool,
}

impl Default for TransformOptions {
    fn default() -> Self {
        Self {
            intent: Intent::RelativeColorimetric,
            bpc: true,
            precise_float: true,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ColorSpace {
    Rgb,
    Gray,
    Cmyk,
    Other,
}

impl ColorSpace {
    fn from_mox(space: DataColorSpace) -> Self {
        match space {
            DataColorSpace::Rgb => Self::Rgb,
            DataColorSpace::Gray => Self::Gray,
            DataColorSpace::Cmyk => Self::Cmyk,
            _ => Self::Other,
        }
    }

    fn layout(self) -> Option<(Layout, usize)> {
        match self {
            Self::Rgb => Some((Layout::Rgb, 3)),
            Self::Gray => Some((Layout::Gray, 1)),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum Curve {
    Table(Vec<f32>),
}

#[derive(Debug, Clone)]
pub struct CmsError(String);

impl fmt::Display for CmsError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for CmsError {}

fn err(reason: impl Into<String>) -> CmsError {
    CmsError(reason.into())
}

impl From<moxcms::CmsError> for CmsError {
    fn from(value: moxcms::CmsError) -> Self {
        Self(value.to_string())
    }
}

#[derive(Clone)]
pub struct Profile {
    pub color_space: ColorSpace,
    pub description: String,
    pub gray_trc: Option<Curve>,
    pub black_point: Option<[f64; 3]>,
    original: Arc<Vec<u8>>,
    parsed: Arc<ColorProfile>,
    version: u8,
}

impl fmt::Debug for Profile {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Profile")
            .field("color_space", &self.color_space)
            .field("description", &self.description)
            .finish_non_exhaustive()
    }
}

impl PartialEq for Profile {
    fn eq(&self, other: &Self) -> bool {
        self.color_space == other.color_space
            && self.original == other.original
            && self.description == other.description
            && self.gray_trc == other.gray_trc
            && self.black_point == other.black_point
    }
}

fn description(text: Option<&ProfileText>) -> String {
    match text {
        Some(ProfileText::PlainString(text)) => text.clone(),
        Some(ProfileText::Description(desc)) if !desc.ascii_string.is_empty() => {
            desc.ascii_string.clone()
        }
        Some(ProfileText::Description(desc)) => desc.unicode_string.clone(),
        Some(ProfileText::Localizable(records)) => records
            .iter()
            .find(|record| {
                record.language.eq_ignore_ascii_case("en")
                    && record.country.eq_ignore_ascii_case("US")
            })
            .or_else(|| records.first())
            .map_or_else(String::new, |record| record.value.clone()),
        None => String::new(),
    }
}

fn xyz(value: Xyzd) -> [f64; 3] {
    [value.x, value.y, value.z]
}

fn white(values: [f64; 3]) -> Xyzd {
    let [x, y, z] = values;
    Xyzd { x, y, z }
}

impl Profile {
    pub fn parse(bytes: &[u8]) -> Result<Self, CmsError> {
        if bytes.len() > PROFILE_LIMIT || bytes.len() < 132 || bytes.get(36..40) != Some(b"acsp") {
            return Err(err("invalid ICC profile size or signature"));
        }
        let word = |at| {
            u32::from_be_bytes(bytes[at..at + 4].try_into().expect("validated ICC header")) as usize
        };
        let declared = word(0);
        let extent = if (132..=bytes.len()).contains(&declared) {
            declared
        } else {
            bytes.len()
        };
        let tags = word(128);
        if tags > 1024 || 132 + tags * 12 > extent {
            return Err(err("invalid ICC tag table"));
        }
        let parse_options = ParsingOptions {
            max_profile_size: PROFILE_LIMIT + 1,
            ..Default::default()
        };
        let parsed = ColorProfile::new_from_slice_with_options(&bytes[..extent], parse_options)?;
        Ok(Self {
            color_space: ColorSpace::from_mox(parsed.color_space),
            description: description(parsed.description.as_ref()),
            gray_trc: parsed.gray_trc.as_ref().and_then(|curve| match curve {
                ToneReprCurve::Lut(entries) if entries.len() > 1 => Some(Curve::Table(
                    entries.iter().map(|&v| f32::from(v) / 65535.0).collect(),
                )),
                _ => None,
            }),
            black_point: parsed.black_point.map(xyz),
            original: Arc::new(bytes.to_vec()),
            parsed: Arc::new(parsed),
            version: bytes[8],
        })
    }

    pub fn to_bytes(&self) -> Arc<Vec<u8>> {
        Arc::clone(&self.original)
    }

    /// Re-encode a profile after changing its gray curve or its description.
    pub fn with_encoded_bytes(self) -> Self {
        let mut revised = (*self.parsed).clone();
        revised.description = Some(ProfileText::PlainString(self.description.clone()));
        revised.black_point = self.black_point.map(white);
        if let Some(Curve::Table(entries)) = &self.gray_trc {
            revised.gray_trc = Some(ToneReprCurve::Lut(
                entries
                    .iter()
                    .map(|&f| (f.clamp(0.0, 1.0) * 65535.0).round() as u16)
                    .collect(),
            ));
        }
        revised
            .encode()
            .ok()
            .and_then(|bytes| Self::parse(&bytes).ok())
            .unwrap_or(self)
    }

    pub fn can_be_destination(&self) -> bool {
        if self.color_space.layout().is_none() {
            return false;
        }
        let p = &self.parsed;
        let matrix = match self.color_space {
            ColorSpace::Rgb => {
                p.red_trc.is_some()
                    && p.green_trc.is_some()
                    && p.blue_trc.is_some()
                    && p.rgb_to_xyz_matrix()
                        .determinant()
                        .is_some_and(|d| d.abs() > 1e-10)
            }
            ColorSpace::Gray => p.gray_trc.is_some(),
            _ => false,
        };
        if matrix {
            return true;
        }
        p.lut_b_to_a_perceptual.is_some()
    }

    fn media_white(&self) -> [f64; 3] {
        if self.version < 4 && self.parsed.profile_class == ProfileClass::DisplayDevice {
            return D50;
        }
        self.parsed.media_white_point.map_or(D50, xyz)
    }
}

#[derive(Clone, Copy, Debug)]
pub enum Builtin {
    Srgb,
    SGray,
    AdobeRgbCompat,
    CoatedCmyk,
}

fn builtin(mut p: ColorProfile, name: &str) -> Profile {
    p.media_white_point = Some(white(D50));
    p.description = Some(ProfileText::PlainString(name.to_owned()));
    let bytes = p.encode().expect("built-in ICC profile is encodable");
    Profile::parse(&bytes).expect("built-in ICC profile is readable")
}

impl Builtin {
    pub fn profile(self) -> &'static Profile {
        static SRGB: LazyLock<Profile> =
            LazyLock::new(|| builtin(ColorProfile::new_srgb(), "sRGB"));
        static GRAY: LazyLock<Profile> =
            LazyLock::new(|| builtin(ColorProfile::new_gray_with_gamma(2.2), "sGray"));
        static ADOBE: LazyLock<Profile> =
            LazyLock::new(|| builtin(ColorProfile::new_adobe_rgb(), "Adobe RGB (1998)-compatible"));
        // Production print accepts only RGB and gray profiles. This short test
        // profile exercises that rejection without shipping a press ICC asset.
        static CMYK: LazyLock<Profile> = LazyLock::new(|| {
            let mut p = ColorProfile::default();
            p.color_space = DataColorSpace::Cmyk;
            p.pcs = DataColorSpace::Lab;
            p.profile_class = ProfileClass::OutputDevice;
            builtin(p, "CMYK printer profile")
        });
        match self {
            Self::Srgb => &SRGB,
            Self::SGray => &GRAY,
            Self::AdobeRgbCompat => &ADOBE,
            Self::CoatedCmyk => &CMYK,
        }
    }
}

fn profiles_for_intents(parsed: &ColorProfile) -> ColorProfile {
    let mut p = parsed.clone();
    // ICC's zero-intent table supplies other intents when absent. Keep explicit
    // intent tables wherever the profile provides one.
    if p.lut_a_to_b_colorimetric.is_none() {
        p.lut_a_to_b_colorimetric
            .clone_from(&p.lut_a_to_b_perceptual);
    }
    if p.lut_a_to_b_saturation.is_none() {
        p.lut_a_to_b_saturation.clone_from(&p.lut_a_to_b_perceptual);
    }
    if p.lut_b_to_a_colorimetric.is_none() {
        p.lut_b_to_a_colorimetric
            .clone_from(&p.lut_b_to_a_perceptual);
    }
    if p.lut_b_to_a_saturation.is_none() {
        p.lut_b_to_a_saturation.clone_from(&p.lut_b_to_a_perceptual);
    }
    p
}

fn convert(
    src: &ColorProfile,
    src_layout: Layout,
    dst: &ColorProfile,
    dst_layout: Layout,
    intent: Intent,
) -> Result<Arc<TransformF32Executor>, CmsError> {
    let opts = moxcms::TransformOptions {
        rendering_intent: intent.device(),
        allow_use_cicp_transfer: false,
        prefer_fixed_point: false,
        ..Default::default()
    };
    Ok(src.create_transform_f32(src_layout, dst, dst_layout, opts)?)
}

fn linear_reference() -> &'static ColorProfile {
    static REFERENCE: LazyLock<ColorProfile> = LazyLock::new(|| {
        let mut p = (*Builtin::Srgb.profile().parsed).clone();
        p.red_trc = Some(ToneReprCurve::Lut(Vec::new()));
        p.green_trc = p.red_trc.clone();
        p.blue_trc = p.red_trc.clone();
        p
    });
    &REFERENCE
}

fn lut_for(profile: &ColorProfile, intent: Intent, forward: bool) -> Option<&moxcms::LutWarehouse> {
    let (default, colorimetric, saturation) = if forward {
        (
            &profile.lut_a_to_b_perceptual,
            &profile.lut_a_to_b_colorimetric,
            &profile.lut_a_to_b_saturation,
        )
    } else {
        (
            &profile.lut_b_to_a_perceptual,
            &profile.lut_b_to_a_colorimetric,
            &profile.lut_b_to_a_saturation,
        )
    };
    let selected = match intent.device() {
        RenderingIntent::Perceptual => default,
        RenderingIntent::Saturation => saturation,
        _ => colorimetric,
    };
    selected.as_ref().or(default.as_ref())
}

fn luminance_black(
    profile: &Profile,
    device: &ColorProfile,
    layout: Layout,
    channels: usize,
    intent: Intent,
) -> Result<f64, CmsError> {
    if profile.version >= 4
        && device.lut_a_to_b_perceptual.is_some()
        && matches!(intent, Intent::Perceptual | Intent::Saturation)
    {
        // ICC v4 perceptual reference black (ISO 18619).
        return Ok(0.003137);
    }
    if let Some(payload) = lut_for(device, intent, true) {
        return Ok(lut::Lut::new(payload, device.pcs, true, channels)?
            .black()
            .clamp(0.0, 0.5));
    }
    let linear = linear_reference();
    let transform = convert(device, layout, linear, Layout::Rgb, intent)?;
    let mut result = [0.0; 3];
    transform.transform(&[0.0; 3][..channels], &mut result)?;
    let result = linear.rgb_to_xyz_matrix().mul_vector(Vector3 {
        v: result.map(f64::from),
    });
    let y = result.v[1];
    if !y.is_finite() {
        return Err(err("profile black is not finite"));
    }
    Ok(y.clamp(0.0, 0.5))
}

fn lut_pixel(
    table: &lut::Lut,
    basis: &Matrix3d,
    adjustment: Option<&Adjustment>,
    value: [f32; 3],
) -> [f32; 3] {
    let xyz = basis
        .mul_vector(Vector3 {
            v: value.map(f64::from),
        })
        .v;
    let scaled = match adjustment {
        Some(Adjustment::Shadows { scale, lift }) => {
            std::array::from_fn(|i| xyz[i] * f64::from(*scale) + D50[i] * f64::from(*lift))
        }
        Some(Adjustment::Paper { scale, .. }) => std::array::from_fn(|i| xyz[i] * scale[i]),
        None => xyz,
    };
    table.device_samples(scaled)
}

fn sample_link(
    transform: &TransformF32Executor,
    table: &lut::Lut,
    basis: &Matrix3d,
    adjustment: Option<&Adjustment>,
    channels: usize,
    paper_white: bool,
) -> Result<lut::Grid, CmsError> {
    // Maintain the device-link's existing sampling density. White correction
    // belongs in the cube before interpolation so its neighbouring cell is smooth.
    const SIDE: usize = 33;
    let mut row = [0.0; SIDE * 3];
    let mut linear = [0.0; SIDE * 3];
    let mut values = Vec::with_capacity(SIDE * SIDE * SIDE * channels);
    let fraction = |node| node as f32 / (SIDE - 1) as f32;
    for r in 0..SIDE {
        for g in 0..SIDE {
            for (b, item) in row.as_chunks_mut::<3>().0.iter_mut().enumerate() {
                *item = [fraction(r), fraction(g), fraction(b)];
            }
            transform.transform(&row, &mut linear)?;
            for (b, &color) in linear.as_chunks::<3>().0.iter().enumerate() {
                if paper_white && [r, g, b] == [SIDE - 1; 3] {
                    values.extend(std::iter::repeat_n(u16::MAX, channels));
                } else {
                    let output = lut_pixel(table, basis, adjustment, color);
                    if output[..channels]
                        .iter()
                        .any(|component| !component.is_finite())
                    {
                        return Err(err("invalid ICC lookup table result"));
                    }
                    values.extend(
                        output[..channels]
                            .iter()
                            .map(|v| (v.clamp(0.0, 1.0) * 65535.0).round() as u16),
                    );
                }
            }
        }
    }
    lut::Grid::new(
        moxcms::LutStore::Store16(values),
        vec![SIDE; 3],
        channels,
        true,
    )
}

enum Connection {
    Sampled(lut::Grid),
    DestinationLut {
        source: Arc<TransformF32Executor>,
        table: lut::Lut,
        basis: Matrix3d,
        adjustment: Option<Adjustment>,
    },
    Direct(Arc<TransformF32Executor>),
    Compensated {
        first: Arc<TransformF32Executor>,
        last: Arc<TransformF32Executor>,
        adjustment: Adjustment,
    },
}

enum Adjustment {
    Shadows {
        scale: f32,
        lift: f32,
    },
    Paper {
        matrix: Matrix3d,
        inverse: Matrix3d,
        scale: [f64; 3],
    },
}

pub struct Transform {
    src_channels: usize,
    dst_channels: usize,
    link: Connection,
    preserve_paper_white: bool,
}

impl Transform {
    fn new(src: &Profile, dst: &Profile, options: TransformOptions) -> Result<Self, CmsError> {
        let (src_layout, src_channels) = src
            .color_space
            .layout()
            .ok_or_else(|| err("unsupported source color space"))?;
        let (dst_layout, dst_channels) = dst
            .color_space
            .layout()
            .ok_or_else(|| err("unsupported destination color space"))?;
        let source = profiles_for_intents(&src.parsed);
        let target = profiles_for_intents(&dst.parsed);
        let linear = linear_reference();
        let intent = options.intent;
        let adjust = if intent == Intent::AbsoluteColorimetric {
            let source_white = src.media_white();
            let dest_white = dst.media_white();
            if source_white
                .iter()
                .chain(&dest_white)
                .any(|x| !x.is_finite() || *x <= 0.0)
            {
                return Err(err(
                    "absolute colorimetry requires valid media white points",
                ));
            }
            let scale = std::array::from_fn(|i| source_white[i] / dest_white[i]);
            if scale.iter().all(|v| (v - 1.0).abs() < 1e-6) {
                None
            } else {
                let matrix = linear.rgb_to_xyz_matrix();
                Some(Adjustment::Paper {
                    matrix,
                    inverse: matrix.inverse(),
                    scale,
                })
            }
        } else if options.bpc {
            let source_black = luminance_black(src, &source, src_layout, src_channels, intent)?;
            let target_black = luminance_black(dst, &target, dst_layout, dst_channels, intent)?;
            if (source_black - target_black).abs() < 1e-6 {
                None
            } else {
                let scale = ((1.0 - target_black) / (1.0 - source_black)) as f32;
                Some(Adjustment::Shadows {
                    scale,
                    lift: 1.0 - scale,
                })
            }
        } else {
            None
        };
        let link = if let Some(payload) = lut_for(&target, intent, false) {
            let transformer = convert(&source, src_layout, linear, Layout::Rgb, intent)?;
            let table = lut::Lut::new(payload, target.pcs, false, dst_channels)?;
            let basis = linear.rgb_to_xyz_matrix();
            if table.has_grid() && src_channels == 3 {
                Connection::Sampled(sample_link(
                    transformer.as_ref(),
                    &table,
                    &basis,
                    adjust.as_ref(),
                    dst_channels,
                    intent != Intent::AbsoluteColorimetric,
                )?)
            } else {
                Connection::DestinationLut {
                    source: transformer,
                    table,
                    basis,
                    adjustment: adjust,
                }
            }
        } else if let Some(adjustment) = adjust {
            Connection::Compensated {
                first: convert(&source, src_layout, linear, Layout::Rgb, intent)?,
                last: convert(linear, Layout::Rgb, &target, dst_layout, intent)?,
                adjustment,
            }
        } else {
            Connection::Direct(convert(&source, src_layout, &target, dst_layout, intent)?)
        };
        Ok(Self {
            src_channels,
            dst_channels,
            link,
            preserve_paper_white: intent != Intent::AbsoluteColorimetric,
        })
    }

    pub fn convert_u8(
        &self,
        input: &[u8],
        src_stride: usize,
        output: &mut [u8],
        dst_stride: usize,
        copy_alpha: bool,
    ) -> Result<(), CmsError> {
        if src_stride < self.src_channels
            || dst_stride < self.dst_channels
            || !input.len().is_multiple_of(src_stride)
            || !output.len().is_multiple_of(dst_stride)
            || input.len() / src_stride != output.len() / dst_stride
        {
            return Err(err("pixel buffers do not match the ICC transform"));
        }
        const PIXELS: usize = 512;
        let mut in_samples = [0.0; PIXELS * 3];
        let mut out_samples = [0.0; PIXELS * 3];
        let mut pcs = [0.0; PIXELS * 3];
        for (source, target) in input
            .chunks_exact(src_stride)
            .zip(output.chunks_exact_mut(dst_stride))
        {
            if copy_alpha && src_stride > self.src_channels && dst_stride > self.dst_channels {
                target[self.dst_channels] = source[self.src_channels];
            }
        }
        let mut src_pixels = input.chunks_exact(src_stride);
        let mut dst_pixels = output.chunks_exact_mut(dst_stride);
        while src_pixels.len() > 0 {
            let count = src_pixels.len().min(PIXELS);
            let source = &mut in_samples[..count * self.src_channels];
            let target = &mut out_samples[..count * self.dst_channels];
            for (packed, values) in src_pixels
                .by_ref()
                .take(count)
                .zip(source.chunks_exact_mut(self.src_channels))
            {
                for (&channel, value) in packed.iter().zip(values) {
                    *value = f32::from(channel) / 255.0;
                }
            }
            match &self.link {
                Connection::Sampled(cube) => {
                    for (&value, pixel) in source
                        .as_chunks::<3>()
                        .0
                        .iter()
                        .zip(target.chunks_exact_mut(self.dst_channels))
                    {
                        pixel.copy_from_slice(&cube.lookup(value)[..self.dst_channels]);
                    }
                }

                Connection::DestinationLut {
                    source: transform,
                    table,
                    basis,
                    adjustment,
                } => {
                    let buffer = &mut pcs[..count * 3];
                    transform.transform(source, buffer)?;
                    for (value, pixel) in buffer
                        .as_chunks::<3>()
                        .0
                        .iter()
                        .zip(target.chunks_exact_mut(self.dst_channels))
                    {
                        pixel.copy_from_slice(
                            &lut_pixel(table, basis, adjustment.as_ref(), *value)
                                [..self.dst_channels],
                        );
                    }
                }
                Connection::Direct(link) => link.transform(source, target)?,
                Connection::Compensated {
                    first,
                    last,
                    adjustment,
                } => {
                    let buffer = &mut pcs[..count * 3];
                    first.transform(source, buffer)?;
                    match adjustment {
                        Adjustment::Shadows { scale, lift } => {
                            for value in buffer.iter_mut() {
                                *value = value.mul_add(*scale, *lift);
                            }
                        }
                        Adjustment::Paper {
                            matrix,
                            inverse,
                            scale,
                        } => {
                            for values in buffer.as_chunks_mut::<3>().0 {
                                let xyz = matrix.mul_vector(Vector3 {
                                    v: values.map(f64::from),
                                });
                                let adjusted = std::array::from_fn(|i| xyz.v[i] * scale[i]);
                                let linear = inverse.mul_vector(Vector3 { v: adjusted });
                                *values = linear.v.map(|v| v as f32);
                            }
                        }
                    }
                    last.transform(buffer, target)?;
                }
            }
            if target.iter().any(|sample| !sample.is_finite()) {
                return Err(err("invalid ICC transform result"));
            }
            for ((values, inputs), packed) in target
                .chunks_exact(self.dst_channels)
                .zip(source.chunks_exact(self.src_channels))
                .zip(dst_pixels.by_ref().take(count))
            {
                let white = self.preserve_paper_white && inputs.iter().all(|value| *value == 1.0);
                for (&value, dst) in values.iter().zip(packed) {
                    *dst = if white {
                        255
                    } else {
                        (value.clamp(0.0, 1.0) * 255.0).round() as u8
                    };
                }
            }
        }
        Ok(())
    }
}

struct Cached {
    source: Arc<Vec<u8>>,
    dest: Arc<Vec<u8>>,
    options: TransformOptions,
    transform: Arc<Transform>,
}

pub fn cached(
    src: &Profile,
    dst: &Profile,
    options: TransformOptions,
) -> Result<Arc<Transform>, CmsError> {
    static CACHE: Mutex<VecDeque<Cached>> = Mutex::new(VecDeque::new());
    let find = |entry: &Cached| {
        entry.options == options && entry.source == src.original && entry.dest == dst.original
    };
    if let Ok(mut cache) = CACHE.lock()
        && let Some(index) = cache.iter().position(find)
        && let Some(entry) = cache.remove(index)
    {
        let result = Arc::clone(&entry.transform);
        cache.push_front(entry);
        return Ok(result);
    }
    let transform = Arc::new(Transform::new(src, dst, options)?);
    let cacheable = src.original.len().saturating_add(dst.original.len()) <= CACHE_ENTRY_BYTES
        && !matches!(&transform.link, Connection::DestinationLut { .. });
    if cacheable && let Ok(mut cache) = CACHE.lock() {
        if cache.len() >= CACHE_SIZE {
            cache.pop_back();
        }
        cache.push_front(Cached {
            source: src.to_bytes(),
            dest: dst.to_bytes(),
            options,
            transform: Arc::clone(&transform),
        });
    }
    Ok(transform)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rgba(to: &Profile, pixel: &[u8], intent: Intent, bpc: bool) -> Result<Vec<u8>, CmsError> {
        let options = TransformOptions {
            intent,
            bpc,
            ..Default::default()
        };
        let transform = cached(Builtin::Srgb.profile(), to, options)?;
        let mut out = vec![0; pixel.len()];
        transform.convert_u8(pixel, 4, &mut out, 4, true)?;
        Ok(out)
    }

    #[test]
    fn readable_descriptors_and_unmodified_profiles() -> Result<(), CmsError> {
        let expected = Builtin::AdobeRgbCompat.profile();
        let raw = expected.to_bytes();
        let p = Profile::parse(&raw)?;
        assert_eq!(&*p.to_bytes(), &*raw);
        assert_eq!(p.description, "Adobe RGB (1998)-compatible");
        assert!(p.can_be_destination());
        assert!(Profile::parse(b"profile").is_err());
        let mut malformed = raw.to_vec();
        malformed[128..132].copy_from_slice(&100_000_u32.to_be_bytes());
        assert!(Profile::parse(&malformed).is_err());
        Ok(())
    }

    #[test]
    fn converts_rgb_and_preserves_padding() -> Result<(), CmsError> {
        let p = Builtin::AdobeRgbCompat.profile();
        let input = [0, 255, 0, 128, 255, 255, 255, 255];
        let pixels = rgba(p, &input, Intent::RelativeColorimetric, true)?;
        assert_eq!(&pixels[..], &[144, 255, 60, 128, 255, 255, 255, 255]);
        assert_eq!(
            rgba(
                Builtin::Srgb.profile(),
                &[10, 120, 230, 77],
                Intent::RelativeColorimetric,
                true
            )?,
            [10, 120, 230, 77]
        );
        assert!(
            cached(Builtin::Srgb.profile(), p, TransformOptions::default())?
                .convert_u8(&[1], 4, &mut [0; 4], 4, true)
                .is_err()
        );
        Ok(())
    }

    #[test]
    fn compensated_gray_keeps_dark_tones_apart() -> Result<(), CmsError> {
        let mut p = Builtin::SGray.profile().clone();
        p.gray_trc = Some(Curve::Table(
            (0..=255).map(|v| 0.08 + 0.92 * v as f32 / 255.0).collect(),
        ));
        p.description = "Lifted black grey".into();
        let p = p.with_encoded_bytes();
        assert_eq!(p.description, "Lifted black grey");
        let input = [20, 20, 20, 77, 40, 40, 40, 88, 60, 60, 60, 99];
        for (bpc, expected) in [(false, [0, 0, 0]), (true, [2, 5, 12])] {
            let transform = cached(
                Builtin::Srgb.profile(),
                &p,
                TransformOptions {
                    bpc,
                    ..Default::default()
                },
            )?;
            let mut output = [0; 3];
            transform.convert_u8(&input, 4, &mut output, 1, false)?;
            assert_eq!(output, expected);
        }
        Ok(())
    }

    #[test]
    fn absolute_intent_scales_the_connection_white() -> Result<(), CmsError> {
        let mut p = ColorProfile::new_adobe_rgb();
        p.media_white_point = Some(white([0.9, 0.97, 0.69]));
        let p = Profile::parse(&p.encode()?)?;
        let input = [96, 128, 160, 255, 220, 200, 180, 255];
        assert_eq!(
            rgba(&p, &input, Intent::AbsoluteColorimetric, false)?,
            [107, 127, 171, 255, 220, 198, 196, 255]
        );
        assert_eq!(
            rgba(&p, &input, Intent::RelativeColorimetric, false)?,
            [106, 127, 157, 255, 213, 199, 179, 255]
        );
        Ok(())
    }

    #[test]
    fn rejects_cmyk_and_one_way_destination_profiles() -> Result<(), CmsError> {
        let cmyk = Builtin::CoatedCmyk.profile();
        assert_eq!(cmyk.color_space, ColorSpace::Cmyk);
        assert!(!cmyk.can_be_destination());
        let mut no_inverse = ColorProfile::new_adobe_rgb();
        no_inverse.red_trc = None;
        no_inverse.green_trc = None;
        no_inverse.blue_trc = None;
        no_inverse.lut_a_to_b_perceptual = ColorProfile::new_lab().lut_a_to_b_perceptual;
        let p = Profile::parse(&no_inverse.encode()?)?;
        assert!(!p.can_be_destination());
        Ok(())
    }

    #[test]
    fn lut_profiles_can_share_the_perceptual_table_between_intents() -> Result<(), CmsError> {
        let mut lut = ColorProfile::new_adobe_rgb();
        lut.red_trc = None;
        lut.green_trc = None;
        lut.blue_trc = None;
        lut.profile_class = ProfileClass::OutputDevice;
        let template = ColorProfile::new_lab();
        lut.lut_b_to_a_perceptual = template.lut_b_to_a_perceptual;
        lut.lut_a_to_b_perceptual = template.lut_a_to_b_perceptual;
        for space in [DataColorSpace::Lab, DataColorSpace::Xyz] {
            lut.pcs = space;
            let p = Profile::parse(&lut.encode()?)?;
            assert!(p.can_be_destination());
            let input = [96, 128, 160, 67];
            let common = rgba(&p, &input, Intent::Perceptual, false)?;
            for intent in [Intent::RelativeColorimetric, Intent::Saturation] {
                assert_eq!(rgba(&p, &input, intent, false)?, common);
            }
        }
        Ok(())
    }
    #[test]
    fn printer_cube_blends_paper_white_with_its_neighbours() -> Result<(), CmsError> {
        let mut target = ColorProfile::new_gray_with_gamma(2.2);
        target.gray_trc = None;
        target.profile_class = ProfileClass::OutputDevice;
        target.lut_b_to_a_perceptual = Some(moxcms::LutWarehouse::Multidimensional(
            moxcms::LutMultidimensionalType {
                num_input_channels: 3,
                num_output_channels: 1,
                grid_points: [2, 2, 2, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0],
                clut: Some(moxcms::LutStore::Store16(vec![32768; 8])),
                a_curves: vec![ToneReprCurve::Lut(vec![])],
                b_curves: vec![ToneReprCurve::Lut(vec![]); 3],
                m_curves: Vec::new(),
                matrix: Matrix3d::IDENTITY,
                bias: Vector3::default(),
            },
        ));
        let printer = Profile::parse(&target.encode()?)?;
        let input = [240, 255, 255, 250, 255, 255, 255, 255, 255];
        let mut output = [0; 3];
        let relative = cached(
            Builtin::Srgb.profile(),
            &printer,
            TransformOptions {
                intent: Intent::RelativeColorimetric,
                bpc: false,
                ..Default::default()
            },
        )?;
        relative.convert_u8(&input, 3, &mut output, 1, false)?;
        assert_eq!(output, [128, 175, 255]);
        let absolute = cached(
            Builtin::Srgb.profile(),
            &printer,
            TransformOptions {
                intent: Intent::AbsoluteColorimetric,
                bpc: false,
                ..Default::default()
            },
        )?;
        absolute.convert_u8(&input, 3, &mut output, 1, false)?;
        assert_eq!(output, [128; 3]);
        Ok(())
    }
}
