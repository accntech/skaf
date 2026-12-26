//! Decode a validated 4 by 4 block. Color interpolation uses byte samples;
//! the one- and two-channel formats retain the finer interpolated values.
use crate::DdsCompression;

fn expand_565(packed: u16) -> [u8; 3] {
    let channel = |value: u16, max: u16| ((value * 255 + max / 2) / max) as u8;
    [
        channel(packed >> 11, 31),
        channel((packed >> 5) & 63, 63),
        channel(packed & 31, 31),
    ]
}

pub(crate) fn color_palette(left: u16, right: u16, force_opaque: bool) -> [[u8; 3]; 4] {
    let a = expand_565(left);
    let b = expand_565(right);
    let interpolate = |first: u16, last: u16| {
        std::array::from_fn(|i| {
            ((u16::from(a[i]) * first + u16::from(b[i]) * last + (first + last) / 2)
                / (first + last)) as u8
        })
    };
    if left > right || force_opaque {
        [a, b, interpolate(2, 1), interpolate(1, 2)]
    } else {
        [a, b, interpolate(1, 1), [0; 3]]
    }
}

fn color(data: &[u8], force_opaque: bool) -> [[u16; 4]; 16] {
    let left = u16::from_le_bytes([data[0], data[1]]);
    let right = u16::from_le_bytes([data[2], data[3]]);
    let palette = color_palette(left, right, force_opaque);
    let mut palette = palette.map(|rgb| {
        [
            u16::from(rgb[0]) * 257,
            u16::from(rgb[1]) * 257,
            u16::from(rgb[2]) * 257,
            u16::MAX,
        ]
    });
    if left <= right && !force_opaque {
        palette[3][3] = 0;
    }
    std::array::from_fn(|i| {
        let codes = data[4 + i / 4];
        let selected = (codes >> ((i % 4) * 2)) & 3;
        palette[usize::from(selected)]
    })
}

pub(crate) fn scalar_palette(first: u8, last: u8, scale: u16) -> [u16; 8] {
    let a = u32::from(first) * u32::from(scale);
    let b = u32::from(last) * u32::from(scale);
    let mut palette = [a, b, 0, 0, 0, 0, 0, 255 * u32::from(scale)];
    let divisor = if a > b { 7 } else { 5 };
    for step in 1..divisor {
        let n = (a * (divisor - step) + b * step + divisor / 2) / divisor;
        palette[(step + 1) as usize] = n;
    }
    palette.map(|value| value as u16)
}

fn indexed(data: &[u8], scale: u16) -> [u16; 16] {
    let palette = scalar_palette(data[0], data[1], scale);
    let mut codes = 0u64;
    for (shift, byte) in data[2..8].iter().copied().enumerate() {
        codes |= u64::from(byte) << (shift * 8);
    }
    std::array::from_fn(|i| palette[((codes >> (i * 3)) & 7) as usize])
}

pub(crate) fn decode_block(kind: DdsCompression, bytes: &[u8]) -> [[u16; 4]; 16] {
    match kind {
        DdsCompression::Bc1 => color(bytes, false),
        DdsCompression::Bc2 => {
            let mut pixels = color(&bytes[8..], true);
            for (i, pixel) in pixels.iter_mut().enumerate() {
                let alpha = (bytes[i / 2] >> ((i % 2) * 4)) & 15;
                pixel[3] = u16::from(alpha) * 4369;
            }
            pixels
        }
        DdsCompression::Bc3 => {
            let mut pixels = color(&bytes[8..], true);
            for (pixel, alpha) in pixels.iter_mut().zip(indexed(bytes, 1)) {
                pixel[3] = alpha * 257;
            }
            pixels
        }
        DdsCompression::Bc4 => indexed(bytes, 257).map(|luma| [luma, luma, luma, u16::MAX]),
        DdsCompression::Bc5 => {
            let x = indexed(bytes, 257);
            let y = indexed(&bytes[8..], 257);
            std::array::from_fn(|i| [x[i], y[i], 0, u16::MAX])
        }
        DdsCompression::None => unreachable!("a linear texture has no BC blocks"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bc1_reserves_the_fourth_selector_in_transparent_mode() {
        let data = [0, 0, 255, 255, 0b11_10_01_00, 0, 0, 0];
        let colors = decode_block(DdsCompression::Bc1, &data);
        assert_eq!(
            colors[..4],
            [
                [0, 0, 0, u16::MAX],
                [u16::MAX; 4],
                [32896, 32896, 32896, u16::MAX],
                [0; 4],
            ]
        );
    }

    #[test]
    fn bc4_can_represent_sub_byte_increments() {
        let data = [6, 11, 2, 0, 0, 0, 0, 0];
        let colors = decode_block(DdsCompression::Bc4, &data);
        assert_eq!(colors[0][0], 7 * 257);
    }
}
