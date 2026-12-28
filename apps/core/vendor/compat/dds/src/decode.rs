//! DDS surface inspection and decoding based on Microsoft's DDS programming guide.
//! https://learn.microsoft.com/en-us/windows/win32/direct3ddds/dx-graphics-dds-pguide

use crate::{DdsCompression, DdsError, Layout, block::decode_block};

pub const DEFAULT_MAX_DECODE_BYTES: u64 = 1 << 30;

const CLASSIC_HEADER: usize = 128;
const EXTENDED_HEADER: usize = 148;
const FOURCC: u32 = 4;
const RGB: u32 = 0x40;
const LUMINANCE: u32 = 0x20000;
const ALPHA_PIXELS: u32 = 1;
const PITCH: u32 = 8;
const CUBE_FLAG: u32 = 0x200;
const FACE_FLAGS: u32 = 0xfc00;
const VOLUME_FLAG: u32 = 0x200000;

fn invalid(reason: &str) -> DdsError {
    DdsError::Malformed(reason.into())
}

fn unavailable(reason: &str) -> DdsError {
    DdsError::Unsupported(reason.into())
}

fn word(bytes: &[u8], at: usize) -> Result<u32, DdsError> {
    let field = bytes
        .get(at..at + 4)
        .ok_or_else(|| invalid("incomplete texture header"))?;
    Ok(u32::from_le_bytes([field[0], field[1], field[2], field[3]]))
}

fn extended(bytes: &[u8]) -> Result<bool, DdsError> {
    Ok(word(bytes, 80)? & FOURCC != 0 && bytes.get(84..88) == Some(b"DX10"))
}

/// Inspect the declared subresources without decoding or allocating a texture.
pub fn has_additional_images(bytes: &[u8]) -> Result<bool, DdsError> {
    let multi_depth = word(bytes, 24)? > 1;
    let mipmaps = word(bytes, 28)? > 1;
    let faces = (word(bytes, 112)? & FACE_FLAGS).count_ones();
    let arrays_or_cube = if extended(bytes)? {
        let flags = word(bytes, 136)?;
        let arrays = word(bytes, 140)?;
        flags & 4 != 0 || arrays > 1
    } else {
        false
    };
    Ok(multi_depth || mipmaps || faces > 1 || arrays_or_cube)
}

#[derive(Clone, Copy, Default)]
struct Component {
    mask: u64,
    shift: u32,
    maximum: u64,
}

impl Component {
    const fn read(mask: u64) -> Self {
        if mask == 0 {
            Self {
                mask: 0,
                shift: 0,
                maximum: 0,
            }
        } else {
            let shift = mask.trailing_zeros();
            Self {
                mask,
                shift,
                maximum: mask >> shift,
            }
        }
    }

    fn sample(self, value: u64) -> u16 {
        let raw = (value & self.mask) >> self.shift;
        match self.maximum {
            0 => 0,
            255 => (raw as u16) * 257,
            65_535 => raw as u16,
            max => ((raw * 65_535 + max / 2) / max) as u16,
        }
    }
}

#[derive(Clone, Copy)]
enum Storage {
    Packed {
        bytes: usize,
        layout: Layout,
        fields: [Component; 4],
    },
    Blocks(DdsCompression),
}

impl Storage {
    fn packed(bytes: usize, layout: Layout, masks: [u64; 4]) -> Self {
        Self::Packed {
            bytes,
            layout,
            fields: masks.map(Component::read),
        }
    }

    fn layout(self) -> Layout {
        match self {
            Self::Packed { layout, .. } => layout,
            Self::Blocks(DdsCompression::Bc4) => Layout::Gray,
            Self::Blocks(DdsCompression::Bc5) => Layout::Rgb,
            Self::Blocks(_) => Layout::Rgba,
        }
    }

    fn rows(
        self,
        width: usize,
        height: usize,
        pitch: Option<u32>,
    ) -> Result<(usize, usize), DdsError> {
        let overflow = || invalid("stored image size overflows");
        match self {
            Self::Blocks(kind) => {
                let block_bytes = kind
                    .block_bytes()
                    .ok_or_else(|| invalid("invalid block format"))?;
                Ok((
                    width
                        .div_ceil(4)
                        .checked_mul(block_bytes)
                        .ok_or_else(overflow)?,
                    height.div_ceil(4),
                ))
            }
            Self::Packed { bytes, .. } => {
                let pixels = width.checked_mul(bytes).ok_or_else(overflow)?;
                let stride = pitch.map_or(pixels, |value| value as usize);
                if stride < pixels {
                    return Err(invalid("row pitch is shorter than the pixel data"));
                }
                Ok((stride, height))
            }
        }
    }
}

fn legacy_masks(bytes: &[u8], flags: u32) -> Result<Storage, DdsError> {
    let monochrome = flags & RGB == 0 && flags & LUMINANCE != 0;
    if !monochrome && flags & RGB == 0 {
        return Err(unavailable("unknown legacy pixel format"));
    }
    let bits = word(bytes, 88)?;
    if !matches!(bits, 8 | 16 | 24 | 32) {
        return Err(unavailable("legacy pixel size"));
    }
    let color = u64::from(word(bytes, 92)?);
    let alpha = if flags & ALPHA_PIXELS != 0 {
        u64::from(word(bytes, 104)?)
    } else {
        0
    };
    let (layout, masks) = if monochrome {
        if alpha == 0 {
            (Layout::Gray, [color, 0, 0, 0])
        } else {
            (Layout::GrayA, [color, alpha, 0, 0])
        }
    } else {
        let layout = if alpha == 0 {
            Layout::Rgb
        } else {
            Layout::Rgba
        };
        (
            layout,
            [
                color,
                u64::from(word(bytes, 96)?),
                u64::from(word(bytes, 100)?),
                alpha,
            ],
        )
    };
    for mask in masks {
        let field = Component::read(mask);
        if mask >> bits != 0 || field.maximum & (field.maximum + 1) != 0 {
            return Err(invalid("noncontiguous or out-of-range channel masks"));
        }
    }
    let colors = if monochrome { &masks[..1] } else { &masks[..3] };
    if colors.iter().all(|mask| *mask == 0) {
        return Err(invalid("missing color channel masks"));
    }
    Ok(Storage::packed((bits / 8) as usize, layout, masks))
}

fn rgba16() -> Storage {
    Storage::packed(
        8,
        Layout::Rgba,
        [0xffff, 0xffff_0000, 0xffff_0000_0000, 0xffff_0000_0000_0000],
    )
}

fn from_dxgi(id: u32) -> Result<Storage, DdsError> {
    use DdsCompression::*;
    use Storage::Blocks;
    Ok(match id {
        9 | 11 => rgba16(),
        27..=29 => Storage::packed(4, Layout::Rgba, [255, 0xff00, 0xff0000, 0xff000000]),
        33 | 35 => Storage::packed(4, Layout::Rgb, [0xffff, 0xffff0000, 0, 0]),
        53 | 56 => Storage::packed(2, Layout::Gray, [0xffff, 0, 0, 0]),
        70..=72 => Blocks(Bc1),
        73..=75 => Blocks(Bc2),
        76..=78 => Blocks(Bc3),
        79 | 80 => Blocks(Bc4),
        82 | 83 => Blocks(Bc5),
        87 | 90 | 91 => Storage::packed(4, Layout::Rgba, [0xff0000, 0xff00, 255, 0xff000000]),
        88 | 92 | 93 => Storage::packed(4, Layout::Rgb, [0xff0000, 0xff00, 255, 0]),
        _ => {
            return Err(DdsError::Unsupported(format!(
                "unsupported DXGI format {id}"
            )));
        }
    })
}

fn from_fourcc(code: u32) -> Result<Storage, DdsError> {
    use DdsCompression::*;
    use Storage::Blocks;
    Ok(match &code.to_le_bytes() {
        b"DXT1" => Blocks(Bc1),
        b"DXT3" => Blocks(Bc2),
        b"DXT5" => Blocks(Bc3),
        b"ATI1" | b"BC4U" => Blocks(Bc4),
        b"ATI2" | b"BC5U" => Blocks(Bc5),
        _ if code == 36 => rgba16(),
        _ => {
            return Err(DdsError::Unsupported(format!(
                "unsupported FourCC {code:#x}"
            )));
        }
    })
}

/// A borrowed view of one surface and any smaller levels that follow it.
pub struct Texture<'a> {
    data: &'a [u8],
    storage: Storage,
    width: u32,
    height: u32,
    levels: u32,
    pitch: Option<u32>,
}

impl<'a> Texture<'a> {
    pub fn parse(bytes: &'a [u8]) -> Result<Self, DdsError> {
        if bytes.len() < CLASSIC_HEADER || !bytes.starts_with(b"DDS ") || word(bytes, 4)? != 124 {
            return Err(invalid("invalid or incomplete DDS header"));
        }
        let height = word(bytes, 12)?;
        let width = word(bytes, 16)?;
        if width == 0 || height == 0 {
            return Err(invalid("zero-sized texture"));
        }
        let caps = word(bytes, 112)?;
        if caps & (VOLUME_FLAG | CUBE_FLAG) != 0 {
            return Err(unavailable(
                "volume and cube textures require a multiframe reader",
            ));
        }
        let flags = word(bytes, 80)?;
        let mut offset = CLASSIC_HEADER;
        let storage = if extended(bytes)? {
            offset = EXTENDED_HEADER;
            if bytes.len() < offset {
                return Err(invalid("incomplete DX10 header"));
            }
            if word(bytes, 132)? != 3 || word(bytes, 136)? & 4 != 0 || word(bytes, 140)? > 1 {
                return Err(unavailable(
                    "only single-layer two-dimensional textures are supported",
                ));
            }
            let storage = from_dxgi(word(bytes, 128)?)?;
            if storage.layout() == Layout::Rgba
                && !matches!(storage, Storage::Blocks(DdsCompression::Bc1))
                && word(bytes, 144)? & 7 == 2
            {
                return Err(unavailable("premultiplied texture alpha"));
            }
            storage
        } else if flags & FOURCC != 0 {
            from_fourcc(word(bytes, 84)?)?
        } else {
            legacy_masks(bytes, flags)?
        };
        let levels = word(bytes, 28)?.clamp(1, width.max(height).ilog2() + 1);
        let pitch = (word(bytes, 8)? & PITCH != 0).then_some(word(bytes, 20)?);
        Ok(Self {
            data: &bytes[offset..],
            storage,
            width,
            height,
            levels,
            pitch,
        })
    }

    pub fn width(&self) -> u32 {
        self.width
    }

    pub fn height(&self) -> u32 {
        self.height
    }

    pub fn layout(&self) -> Layout {
        self.storage.layout()
    }

    pub fn levels(&self) -> u32 {
        self.levels
    }

    pub fn bits_per_channel(&self) -> u32 {
        match self.storage {
            Storage::Packed { fields, .. } => fields
                .iter()
                .map(|field| field.mask.count_ones())
                .max()
                .unwrap_or(0),
            Storage::Blocks(_) => 8,
        }
    }

    pub fn compression(&self) -> DdsCompression {
        match self.storage {
            Storage::Packed { .. } => DdsCompression::None,
            Storage::Blocks(kind) => kind,
        }
    }

    pub fn mip_level(&self, index: u32) -> Result<Self, DdsError> {
        if index >= self.levels {
            return Err(invalid("mip index exceeds the level count"));
        }
        let mut level = Self { ..*self };
        for _ in 0..index {
            let (stride, rows) =
                self.storage
                    .rows(level.width as usize, level.height as usize, level.pitch)?;
            let size = stride
                .checked_mul(rows)
                .ok_or_else(|| invalid("mip size overflows"))?;
            level.data = level
                .data
                .get(size..)
                .ok_or_else(|| invalid("incomplete mip level"))?;
            level.width = (level.width / 2).max(1);
            level.height = (level.height / 2).max(1);
            level.levels -= 1;
            level.pitch = None;
        }
        Ok(level)
    }

    pub fn decode(&self) -> Result<Vec<u8>, DdsError> {
        self.decode_with_limit(DEFAULT_MAX_DECODE_BYTES)
    }

    pub fn decode_with_limit(&self, max_bytes: u64) -> Result<Vec<u8>, DdsError> {
        self.read_pixels(max_bytes, |sample| ((u32::from(sample) + 128) / 257) as u8)
    }

    pub fn decode16(&self) -> Result<Vec<u16>, DdsError> {
        self.decode16_with_limit(DEFAULT_MAX_DECODE_BYTES)
    }

    pub fn decode16_with_limit(&self, max_bytes: u64) -> Result<Vec<u16>, DdsError> {
        self.read_pixels(max_bytes, |sample| sample)
    }

    fn read_pixels<T: Copy + Default + Send>(
        &self,
        max_bytes: u64,
        sample: impl Fn(u16) -> T + Sync,
    ) -> Result<Vec<T>, DdsError> {
        let (width, height) = (self.width as usize, self.height as usize);
        let channels = self.layout().channels();
        let overflow = || invalid("output size overflows");
        let row = width.checked_mul(channels).ok_or_else(overflow)?;
        let count = row.checked_mul(height).ok_or_else(overflow)?;
        let required = count.checked_mul(size_of::<T>()).ok_or_else(overflow)?;
        if required as u64 > max_bytes {
            return Err(DdsError::LimitExceeded {
                required,
                limit: max_bytes,
            });
        }
        let (stride, rows) = self.storage.rows(width, height, self.pitch)?;
        let stored = stride.checked_mul(rows).ok_or_else(overflow)?;
        let data = self
            .data
            .get(..stored)
            .ok_or_else(|| invalid("incomplete pixel payload"))?;
        let mut output = Vec::new();
        output
            .try_reserve_exact(count)
            .map_err(|_| DdsError::Alloc(required))?;
        output.resize(count, T::default());
        match self.storage {
            Storage::Packed { bytes, fields, .. } => {
                for (source, dest) in data.chunks_exact(stride).zip(output.chunks_exact_mut(row)) {
                    for (word, pixel) in source
                        .chunks_exact(bytes)
                        .zip(dest.chunks_exact_mut(channels))
                    {
                        let mut le = [0_u8; 8];
                        le[..bytes].copy_from_slice(word);
                        let packed = u64::from_le_bytes(le);
                        for (component, field) in pixel.iter_mut().zip(fields) {
                            *component = sample(field.sample(packed));
                        }
                    }
                }
            }
            Storage::Blocks(kind) => {
                let block_bytes = kind
                    .block_bytes()
                    .ok_or_else(|| invalid("invalid block encoding"))?;
                let row_group = row * height.min(4);
                let decode_row = |(blocks, destination): (&[u8], &mut [T])| {
                    for (bx, block) in blocks.chunks_exact(block_bytes).enumerate() {
                        let pixels = decode_block(kind, block);
                        let left = bx * 4;
                        let count = (width - left).min(4);
                        for (dy, dest) in destination.chunks_exact_mut(row).enumerate() {
                            let begin = left * channels;
                            let texels =
                                dest[begin..begin + count * channels].chunks_exact_mut(channels);
                            for (dx, texel) in texels.enumerate() {
                                for (component, decoded) in
                                    texel.iter_mut().zip(pixels[dy * 4 + dx])
                                {
                                    *component = sample(decoded);
                                }
                            }
                        }
                    }
                };
                #[cfg(feature = "parallel")]
                if rows > 8 {
                    use rayon::prelude::*;
                    data.par_chunks_exact(stride)
                        .zip(output.par_chunks_mut(row_group))
                        .for_each(decode_row);
                    return Ok(output);
                }
                data.chunks_exact(stride)
                    .zip(output.chunks_mut(row_group))
                    .for_each(decode_row);
            }
        }
        Ok(output)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn set_word(bytes: &mut [u8], at: usize, value: u32) {
        bytes[at..at + 4].copy_from_slice(&value.to_le_bytes());
    }

    fn header(width: u32, height: u32, mips: u32, extension: Option<u32>) -> Vec<u8> {
        let mut bytes = vec![
            0;
            if extension.is_some() {
                EXTENDED_HEADER
            } else {
                CLASSIC_HEADER
            }
        ];
        bytes[..4].copy_from_slice(b"DDS ");
        for (at, value) in [
            (4, 124),
            (8, 0x1007),
            (12, height),
            (16, width),
            (28, mips),
            (76, 32),
        ] {
            set_word(&mut bytes, at, value);
        }
        if let Some(format) = extension {
            set_word(&mut bytes, 80, FOURCC);
            bytes[84..88].copy_from_slice(b"DX10");
            set_word(&mut bytes, 128, format);
            set_word(&mut bytes, 132, 3);
            set_word(&mut bytes, 140, 1);
        } else {
            set_word(&mut bytes, 80, LUMINANCE);
            set_word(&mut bytes, 88, 8);
            set_word(&mut bytes, 92, 255);
        }
        bytes
    }

    #[test]
    fn wide_rows_honor_pitch_and_later_levels_are_tightly_packed() -> Result<(), DdsError> {
        let mut bytes = header(3, 2, 2, Some(56));
        set_word(&mut bytes, 8, PITCH);
        set_word(&mut bytes, 20, 8);
        for value in [1_u16, 259, 517, 0xffff, 1027, 65534, 0, 0xffff, 1025] {
            bytes.extend_from_slice(&value.to_le_bytes());
        }
        let t = Texture::parse(&bytes)?;
        assert_eq!(t.bits_per_channel(), 16);
        assert!(has_additional_images(&bytes)?);
        assert_eq!(t.decode16()?, [1, 259, 517, 1027, 65534, 0]);
        assert_eq!(t.mip_level(1)?.decode16()?, [1025]);
        Ok(())
    }

    #[test]
    fn checks_output_budget_before_touching_payload() -> Result<(), DdsError> {
        let bytes = header(32_768, 65_536, 1, None);
        let t = Texture::parse(&bytes)?;
        assert!(matches!(t.decode(), Err(DdsError::LimitExceeded { .. })));
        assert!(matches!(
            t.decode_with_limit(u64::MAX),
            Err(DdsError::Malformed(_))
        ));
        Ok(())
    }

    #[test]
    fn bc1_partial_blocks_land_on_correct_pixels() -> Result<(), DdsError> {
        let mut bytes = header(5, 3, 1, Some(71));
        bytes.extend_from_slice(&[0, 0xf8, 0, 0, 0, 0, 0, 0, 0x1f, 0, 0, 0, 0, 0, 0, 0]);
        let t = Texture::parse(&bytes)?;
        assert_eq!(
            t.decode()?,
            [255, 0, 0, 255]
                .repeat(4)
                .into_iter()
                .chain([0, 0, 255, 255])
                .collect::<Vec<_>>()
                .repeat(3)
        );
        Ok(())
    }

    #[test]
    fn inspection_preserves_subresource_detection_for_unsupported_formats() -> Result<(), DdsError>
    {
        let mut bytes = header(5, 3, 1, Some(98));
        set_word(&mut bytes, 140, 2);
        assert!(has_additional_images(&bytes)?);
        assert!(matches!(
            Texture::parse(&bytes),
            Err(DdsError::Unsupported(_))
        ));
        set_word(&mut bytes, 140, 1);
        assert!(!has_additional_images(&bytes)?);
        Ok(())
    }
}
