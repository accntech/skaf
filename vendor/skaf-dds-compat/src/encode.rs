//! Encode two-dimensional DDS textures with classic masks or the DXGI extension.
use std::borrow::Cow;

use crate::{
    DdsCompression as Compression, DdsError, DdsOptions, Layout,
    block::{color_palette, scalar_palette},
};

type Result<T> = std::result::Result<T, DdsError>;

#[derive(Clone, Copy)]
enum Storage {
    R8(Layout),
    R16(Layout),
    Blocks(Compression),
}

impl Storage {
    fn choose(layout: Layout, compression: Compression, wide: bool) -> Result<Self> {
        match compression {
            Compression::None => Ok(if wide {
                Self::R16(layout)
            } else {
                Self::R8(layout)
            }),
            Compression::Bc1 | Compression::Bc2 | Compression::Bc3 if layout == Layout::Rgba => {
                Ok(Self::Blocks(compression))
            }
            Compression::Bc4 if layout == Layout::Gray => Ok(Self::Blocks(compression)),
            Compression::Bc5 if layout == Layout::Rgb => Ok(Self::Blocks(compression)),
            _ => Err(invalid("pixel layout is incompatible with the compression")),
        }
    }

    fn block_bytes(self) -> Option<usize> {
        match self {
            Self::Blocks(Compression::Bc1 | Compression::Bc4) => Some(8),
            Self::Blocks(_) => Some(16),
            _ => None,
        }
    }

    fn dxgi(self) -> Option<u32> {
        match self {
            Self::R16(Layout::Gray) => Some(56),
            Self::R16(Layout::GrayA) => Some(35),
            Self::R16(Layout::Rgb | Layout::Rgba) => Some(11),
            Self::Blocks(Compression::Bc4) => Some(80),
            Self::Blocks(Compression::Bc5) => Some(83),
            _ => None,
        }
    }

    fn stride(self) -> usize {
        let stored_channels = |l: Layout| if l == Layout::Rgb { 4 } else { l.channels() };
        match self {
            Self::R8(l) => stored_channels(l),
            Self::R16(l) => 2 * stored_channels(l),
            Self::Blocks(_) => 0,
        }
    }

    fn size(self, w: usize, h: usize) -> Option<usize> {
        if let Some(block_bytes) = self.block_bytes() {
            w.div_ceil(4)
                .checked_mul(h.div_ceil(4))?
                .checked_mul(block_bytes)
        } else {
            w.checked_mul(h)?.checked_mul(self.stride())
        }
    }

    fn header(self, (width, height): (u32, u32), levels: u32, dest: &mut Vec<u8>) -> Result<()> {
        let linear = self.block_bytes().is_some();
        let extended = self.dxgi();
        dest.resize(if extended.is_some() { 148 } else { 128 }, 0);
        dest[..4].copy_from_slice(b"DDS ");
        let mut write =
            |byte, value: u32| dest[byte..byte + 4].copy_from_slice(&value.to_le_bytes());
        write(4, 124);
        write(
            8,
            0x1007 | if linear { 0x80000 } else { 8 } | if levels > 1 { 0x20000 } else { 0 },
        );
        write(12, height);
        write(16, width);
        let n = self
            .size(width as usize, if linear { height as usize } else { 1 })
            .and_then(|x| u32::try_from(x).ok())
            .ok_or_else(|| invalid("DDS pitch or linear size exceeds the header limit"))?;
        write(20, n);
        write(28, levels);
        write(76, 32);
        write(108, 0x1000 | if levels > 1 { 0x400008 } else { 0 });
        if let Some(format) = extended {
            write(80, 4);
            write(84, u32::from_le_bytes(*b"DX10"));
            write(128, format);
            write(132, 3); // D3D10_RESOURCE_DIMENSION_TEXTURE2D
            write(140, 1); // One array element
        } else if let Self::R8(layout) = self {
            let (flags, masks) = match layout {
                Layout::Gray => (0x20000, [0xff, 0, 0, 0]),
                Layout::GrayA => (0x20001, [0xff, 0, 0, 0xff00]),
                Layout::Rgb => (0x40, [0xff0000, 0xff00, 0xff, 0]),
                Layout::Rgba => (0x41, [0xff0000, 0xff00, 0xff, 0xff000000]),
            };
            write(80, flags);
            write(88, self.stride() as u32 * 8);
            for (i, mask) in masks.into_iter().enumerate() {
                write(92 + 4 * i, mask);
            }
        } else {
            let fourcc = match self {
                Self::Blocks(Compression::Bc1) => *b"DXT1",
                Self::Blocks(Compression::Bc2) => *b"DXT3",
                Self::Blocks(Compression::Bc3) => *b"DXT5",
                _ => return Err(invalid("DDS storage has no format identifier")),
            };
            write(80, 4);
            write(84, u32::from_le_bytes(fourcc));
        }
        Ok(())
    }
}

fn invalid(message: &str) -> DdsError {
    DdsError::Encode(message.into())
}

fn allocate<T>(elements: usize) -> Result<Vec<T>> {
    let mut data = Vec::new();
    data.try_reserve_exact(elements)
        .map_err(|_| DdsError::Alloc(elements.saturating_mul(size_of::<T>())))?;
    Ok(data)
}

trait Sample: Copy + Sync {
    const MAX: u32;
    fn as_u32(self) -> u32;
    fn of(value: u32) -> Self;
    fn narrow(value: u32) -> u8 {
        ((value * 255 + Self::MAX / 2) / Self::MAX) as u8
    }
}

impl Sample for u8 {
    const MAX: u32 = 255;
    fn as_u32(self) -> u32 {
        u32::from(self)
    }
    fn of(value: u32) -> Self {
        value as Self
    }
}
impl Sample for u16 {
    const MAX: u32 = 65_535;
    fn as_u32(self) -> u32 {
        u32::from(self)
    }
    fn of(value: u32) -> Self {
        value as Self
    }
}

fn check(width: u32, height: u32, layout: Layout, count: usize) -> Result<()> {
    if width == 0 || height == 0 {
        return Err(invalid("texture dimensions must be nonzero"));
    }
    let expected = (width as usize)
        .checked_mul(height as usize)
        .and_then(|a| a.checked_mul(layout.channels()));
    if expected != Some(count) {
        return Err(invalid("pixel count does not match the texture dimensions"));
    }
    Ok(())
}

pub fn encode(
    width: u32,
    height: u32,
    layout: Layout,
    pixels: &[u8],
    options: DdsOptions,
) -> Result<Vec<u8>> {
    check(width, height, layout, pixels.len())?;
    let storage = Storage::choose(layout, options.compression, false)?;
    encode_levels(
        width,
        height,
        layout.channels(),
        pixels,
        storage,
        options.mipmaps,
    )
}

pub fn encode16(
    width: u32,
    height: u32,
    layout: Layout,
    pixels: &[u16],
    options: DdsOptions,
) -> Result<Vec<u8>> {
    check(width, height, layout, pixels.len())?;
    let storage = Storage::choose(layout, options.compression, true)?;
    if matches!(
        storage,
        Storage::Blocks(Compression::Bc1 | Compression::Bc2 | Compression::Bc3)
    ) {
        let mut converted = allocate(pixels.len())?;
        converted.extend(pixels.iter().map(|&v| u16::narrow(v.as_u32())));
        return encode_levels(
            width,
            height,
            layout.channels(),
            &converted,
            storage,
            options.mipmaps,
        );
    }
    encode_levels(
        width,
        height,
        layout.channels(),
        pixels,
        storage,
        options.mipmaps,
    )
}

fn smaller(w: usize, h: usize) -> (usize, usize) {
    ((w / 2).max(1), (h / 2).max(1))
}

fn encode_levels<T: Sample>(
    width: u32,
    height: u32,
    channels: usize,
    pixels: &[T],
    storage: Storage,
    mipmaps: bool,
) -> Result<Vec<u8>> {
    let mut w = width as usize;
    let mut h = height as usize;
    let mut count = 1;
    let mut length = if storage.dxgi().is_some() {
        148usize
    } else {
        128
    };
    loop {
        length = storage
            .size(w, h)
            .and_then(|n| length.checked_add(n))
            .ok_or_else(|| invalid("texture output size overflow"))?;
        if !mipmaps || (w, h) == (1, 1) {
            break;
        }
        count += 1;
        (w, h) = smaller(w, h);
    }
    let mut output = allocate(length)?;
    storage.header((width, height), count, &mut output)?;
    let mut level = Cow::Borrowed(pixels);
    (w, h) = (width as usize, height as usize);
    for index in 0..count {
        match storage {
            Storage::R8(_) => {
                for pix in level.chunks_exact(channels) {
                    if channels >= 3 {
                        output.extend([
                            pix[2].as_u32() as u8,
                            pix[1].as_u32() as u8,
                            pix[0].as_u32() as u8,
                            pix.get(3).map_or(255, |v| v.as_u32() as u8),
                        ]);
                    } else {
                        output.extend(pix.iter().map(|v| v.as_u32() as u8));
                    }
                }
            }
            Storage::R16(_) => {
                for pix in level.chunks_exact(channels) {
                    for sample in pix {
                        output.extend_from_slice(&(sample.as_u32() as u16).to_le_bytes());
                    }
                    if channels == 3 {
                        output.extend_from_slice(&u16::MAX.to_le_bytes());
                    }
                }
            }
            Storage::Blocks(compression) => {
                blocks(&level, (w, h), channels, compression, &mut output)
            }
        }
        if index + 1 < count {
            let next = smaller(w, h);
            level = Cow::Owned(downsample(&level, (w, h), next, channels)?);
            (w, h) = next;
        }
    }
    debug_assert_eq!(output.len(), length);
    Ok(output)
}

fn downsample<T: Sample>(
    input: &[T],
    (w, h): (usize, usize),
    (nw, nh): (usize, usize),
    channels: usize,
) -> Result<Vec<T>> {
    let mut output = allocate(nw * nh * channels)?;
    for y in 0..nh {
        let y0 = 2 * y;
        let y1 = if y + 1 == nh { h } else { y0 + 2 };
        for x in 0..nw {
            let x0 = 2 * x;
            let x1 = if x + 1 == nw { w } else { x0 + 2 };
            let count = ((y1 - y0) * (x1 - x0)) as u32;
            let mut sums = [0u32; 4];
            for j in y0..y1 {
                for i in x0..x1 {
                    let offset = (j * w + i) * channels;
                    for (sum, value) in sums.iter_mut().zip(&input[offset..offset + channels]) {
                        *sum += value.as_u32();
                    }
                }
            }
            output.extend(
                sums[..channels]
                    .iter()
                    .map(|sum| T::of((*sum + count / 2) / count)),
            );
        }
    }
    Ok(output)
}

fn blocks<T: Sample>(
    pixels: &[T],
    (w, h): (usize, usize),
    channels: usize,
    format: Compression,
    output: &mut Vec<u8>,
) {
    let block_width = w.div_ceil(4);
    let size = Storage::Blocks(format)
        .block_bytes()
        .expect("block storage");
    let start = output.len();
    output.resize(start + block_width * h.div_ceil(4) * size, 0);
    let write = |(number, dest): (usize, &mut [u8])| {
        let (x, y) = ((number % block_width) * 4, (number / block_width) * 4);
        let texels: [[u32; 4]; 16] = std::array::from_fn(|i| {
            let offset = ((y + i / 4).min(h - 1) * w + (x + i % 4).min(w - 1)) * channels;
            let mut pixel = [0, 0, 0, T::MAX];
            for (component, sample) in pixel.iter_mut().zip(&pixels[offset..offset + channels]) {
                *component = sample.as_u32();
            }
            pixel
        });
        match format {
            Compression::Bc1 | Compression::Bc2 | Compression::Bc3 => {
                let rgba = texels.map(|p| p.map(T::narrow));
                if format == Compression::Bc2 {
                    let packed = rgba.iter().enumerate().fold(0u64, |bits, (i, p)| {
                        bits | (u64::from((u16::from(p[3]) + 8) / 17) << (i * 4))
                    });
                    dest[..8].copy_from_slice(&packed.to_le_bytes());
                } else if format == Compression::Bc3 {
                    dest[..8].copy_from_slice(&scalar(texels.map(|p| p[3]), T::MAX, false));
                }
                dest[size - 8..].copy_from_slice(&colour(&rgba, format == Compression::Bc1));
            }
            Compression::Bc4 | Compression::Bc5 => {
                dest[..8].copy_from_slice(&scalar(texels.map(|p| p[0]), T::MAX, true));
                if format == Compression::Bc5 {
                    dest[8..].copy_from_slice(&scalar(texels.map(|p| p[1]), T::MAX, true));
                }
            }
            Compression::None => unreachable!("raw textures have no block payload"),
        }
    };
    #[cfg(feature = "parallel")]
    {
        use rayon::prelude::*;
        if output.len() - start >= 8192 {
            output[start..]
                .par_chunks_exact_mut(size)
                .enumerate()
                .for_each(write);
            return;
        }
    }
    output[start..]
        .chunks_exact_mut(size)
        .enumerate()
        .for_each(write);
}

fn scalar(samples: [u32; 16], max: u32, wide_palette: bool) -> [u8; 8] {
    let narrow = |sample: u32| ((sample * 255 + max / 2) / max) as u8;
    let (low, high) = samples
        .iter()
        .copied()
        .fold((max, 0), |(l, h), v| (l.min(v), h.max(v)));
    let (min, max_value) = (narrow(low), narrow(high));
    let mut best = (u64::MAX, 0u64);
    let mut trial = |a: u8, b: u8| {
        let scale = if wide_palette { 257 } else { 1 };
        let palette = scalar_palette(a, b, scale);
        let mut wire = u64::from(a) | (u64::from(b) << 8);
        let mut error = 0u64;
        for (i, sample) in samples.iter().enumerate() {
            let mut nearest = (u32::MAX, 0);
            for (index, value) in palette.iter().enumerate() {
                let delta = u32::from(*value).abs_diff(*sample * (u32::from(scale) * 255 / max));
                if delta < nearest.0 {
                    nearest = (delta, index);
                }
            }
            error += u64::from(nearest.0).pow(2);
            wire |= (nearest.1 as u64) << (16 + 3 * i);
        }
        if error < best.0 {
            best = (error, wire);
        }
    };
    trial(max_value, min);
    trial(min, max_value);
    if min != max_value {
        let interior_low = samples
            .iter()
            .copied()
            .filter(|&v| v != 0)
            .min()
            .map_or(min, narrow);
        let interior_high = samples
            .iter()
            .copied()
            .filter(|&v| v != max)
            .max()
            .map_or(max_value, narrow);
        trial(interior_low, interior_high);
    }
    best.1.to_le_bytes()
}

fn pack(rgb: [f32; 3]) -> u16 {
    let q = |i: usize, top: f32| (rgb[i].clamp(0.0, 255.0) * top / 255.0).round() as u16;
    (q(0, 31.0) << 11) | (q(1, 63.0) << 5) | q(2, 31.0)
}

fn assignment(input: &[[u8; 4]; 16], a: u16, b: u16, cutout: bool) -> (u32, u32) {
    let colours = color_palette(a, b, !cutout);
    let mut score = 0;
    let mut indices = 0;
    for (i, pixel) in input.iter().enumerate() {
        let index = if cutout && pixel[3] < 128 {
            3
        } else {
            let mut best = (u32::MAX, 0);
            for (slot, colour) in colours[..if cutout { 3 } else { 4 }].iter().enumerate() {
                let cost = colour
                    .iter()
                    .zip(pixel)
                    .map(|(&a, &b)| u32::from(a.abs_diff(b)).pow(2))
                    .sum();
                if cost < best.0 {
                    best = (cost, slot);
                }
            }
            score += best.0;
            best.1
        };
        indices |= (index as u32) << (i * 2);
    }
    (score, indices)
}

fn colour(input: &[[u8; 4]; 16], bc1: bool) -> [u8; 8] {
    let cutout = bc1 && input.iter().any(|p| p[3] < 128);
    let keep = |pixel: &&[u8; 4]| !cutout || pixel[3] >= 128;
    let active = input.iter().filter(keep);
    let Some(first) = active.clone().next() else {
        return [0, 0, 0, 0, 255, 255, 255, 255];
    };
    let rgb = |p: &[u8; 4]| [f32::from(p[0]), f32::from(p[1]), f32::from(p[2])];
    let mut mean = [0.0; 3];
    let count = active.clone().count() as f32;
    for p in active.clone() {
        for (sum, value) in mean.iter_mut().zip(rgb(p)) {
            *sum += value / count;
        }
    }
    let mut cov = [[0.0; 3]; 3];
    for p in active.clone() {
        let centered: [f32; 3] = std::array::from_fn(|i| f32::from(p[i]) - mean[i]);
        for (i, row) in cov.iter_mut().enumerate() {
            for (j, cell) in row.iter_mut().enumerate() {
                *cell += centered[i] * centered[j];
            }
        }
    }
    // Project onto the block's principal color axis, then refine each endpoint
    // with a least-squares fit against the selected palette entries.
    let init = (0..3)
        .max_by(|&a, &b| cov[a][a].total_cmp(&cov[b][b]))
        .unwrap_or(0);
    let mut axis = [0.0; 3];
    axis[init] = 1.0;
    for _ in 0..6 {
        let next: [f32; 3] =
            std::array::from_fn(|i| cov[i].iter().zip(axis).map(|(a, b)| a * b).sum());
        let norm = next.into_iter().fold(0.0_f32, |n, v| n.max(v.abs()));
        if norm == 0.0 {
            break;
        }
        axis = next.map(|x| x / norm);
    }
    let project = |p: &[u8; 4]| {
        rgb(p)
            .into_iter()
            .zip(axis)
            .map(|(x, y)| x * y)
            .sum::<f32>()
    };
    let value = project(first);
    let (mut low, mut high) = (value, value);
    for p in active {
        let value = project(p);
        low = low.min(value);
        high = high.max(value);
    }
    let divisor: f32 = axis.iter().map(|a| a * a).sum();
    let origin: f32 = mean.into_iter().zip(axis).map(|(x, y)| x * y).sum();
    let endpoint =
        |position| std::array::from_fn(|i| mean[i] + axis[i] * (position - origin) / divisor);
    let order = |a: u16, b: u16| {
        if cutout {
            (a.min(b), a.max(b))
        } else if a == b && bc1 {
            if a == 0 { (1, 0) } else { (a, a - 1) }
        } else {
            (a.max(b), a.min(b))
        }
    };
    let (mut a, mut b) = order(pack(endpoint(high)), pack(endpoint(low)));
    let (mut score, mut indices) = assignment(input, a, b, cutout);
    for _ in 0..2 {
        let (mut xx, mut xy, mut yy) = (0.0, 0.0, 0.0);
        let (mut xp, mut yp) = ([0.0; 3], [0.0; 3]);
        let weights = if cutout {
            [1.0, 0.0, 0.5, 0.0]
        } else {
            [1.0, 0.0, 2.0 / 3.0, 1.0 / 3.0]
        };
        for (i, p) in input.iter().enumerate().filter(|(_, p)| keep(p)) {
            let x = weights[((indices >> (i * 2)) & 3) as usize];
            let y = 1.0 - x;
            xx += x * x;
            xy += x * y;
            yy += y * y;
            for (c, v) in rgb(p).into_iter().enumerate() {
                xp[c] += x * v;
                yp[c] += y * v;
            }
        }
        let det = xx * yy - xy * xy;
        if det <= 0.01 {
            break;
        }
        let aa = pack(std::array::from_fn(|i| (xp[i] * yy - yp[i] * xy) / det));
        let bb = pack(std::array::from_fn(|i| (yp[i] * xx - xp[i] * xy) / det));
        let (aa, bb) = order(aa, bb);
        let (ss, ii) = assignment(input, aa, bb, cutout);
        if ss >= score {
            break;
        }
        (a, b, score, indices) = (aa, bb, ss, ii);
    }
    let mut out = [0; 8];
    out[..2].copy_from_slice(&a.to_le_bytes());
    out[2..4].copy_from_slice(&b.to_le_bytes());
    out[4..].copy_from_slice(&indices.to_le_bytes());
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Texture;

    #[test]
    fn wide_and_classic_mips_include_odd_edge_samples() {
        let options = DdsOptions {
            compression: Compression::None,
            mipmaps: true,
        };
        let wide = (0..15).map(|i| i * 1000).collect::<Vec<u16>>();
        let bytes = encode16(5, 3, Layout::Gray, &wide, options).unwrap();
        let texture = Texture::parse(&bytes).unwrap();
        assert_eq!(texture.levels(), 3);
        assert_eq!(texture.decode16().unwrap(), wide);
        assert_eq!(
            texture.mip_level(1).unwrap().decode16().unwrap(),
            [5500, 8000]
        );
        assert_eq!(texture.mip_level(2).unwrap().decode16().unwrap(), [6750]);

        let narrow = (0..15).collect::<Vec<u8>>();
        let bytes = encode(5, 3, Layout::Gray, &narrow, options).unwrap();
        let texture = Texture::parse(&bytes).unwrap();
        assert_eq!(texture.decode().unwrap(), narrow);
        assert_eq!(texture.mip_level(1).unwrap().decode().unwrap(), [6, 8]);
    }

    #[test]
    fn all_block_modes_roundtrip_incomplete_blocks_and_full_mip_chains() {
        for (compression, layout, texel, expected) in [
            (
                Compression::Bc1,
                Layout::Rgba,
                &[255, 0, 255, 0][..],
                &[0, 0, 0, 0][..],
            ),
            (
                Compression::Bc2,
                Layout::Rgba,
                &[255, 0, 255, 170],
                &[255, 0, 255, 170],
            ),
            (
                Compression::Bc3,
                Layout::Rgba,
                &[255, 0, 255, 170],
                &[255, 0, 255, 170],
            ),
            (Compression::Bc4, Layout::Gray, &[37], &[37]),
            (Compression::Bc5, Layout::Rgb, &[37, 67, 97], &[37, 67, 0]),
        ] {
            let options = DdsOptions {
                compression,
                mipmaps: true,
            };
            let bytes = encode(5, 3, layout, &texel.repeat(15), options).unwrap();
            let texture = Texture::parse(&bytes).unwrap();
            assert_eq!(texture.levels(), 3);
            assert_eq!(texture.compression(), compression);
            assert_eq!(texture.decode().unwrap(), expected.repeat(15));
            assert_eq!(texture.mip_level(2).unwrap().decode().unwrap(), expected);
        }
    }
}
