//! JPEG codec used by the Skaf document and image pipelines.
mod bands;
mod header;
mod stream_defaults;
mod whole;

pub use bands::{Band, Bands, Reader};
pub use header::{FrameKind, adobe_transform, finer_than_first, frame};
pub use skaf_jpeg_remux::{
    ChromaSubsampling, EncodeError, encode_baseline, encode_baseline_low_memory,
    optimize_baseline_scan,
};
pub use stream_defaults::with_avi1_default_huffman;
pub use whole::{Decoded, Error, Limits, MAX_SHRINK, Samples};

pub fn decode(
    bytes: &[u8],
    limits: &Limits,
    adobe_transform: Option<u8>,
) -> Result<Decoded, Error> {
    if let Some(decoded) = decode_by_bands(bytes, limits, adobe_transform, 0)? {
        return Ok(decoded);
    }
    whole::decode(bytes, limits, adobe_transform)
}

pub fn decode_reduced(
    bytes: &[u8],
    limits: &Limits,
    adobe_transform: Option<u8>,
    shrink: u8,
) -> Result<Decoded, Error> {
    if !(1..=MAX_SHRINK).contains(&shrink) {
        return Err(Error::Malformed("shrink must be 1..=3".into()));
    }
    if let Some(decoded) = decode_by_bands(bytes, limits, adobe_transform, shrink)? {
        return Ok(decoded);
    }
    whole::decode_reduced(bytes, limits, adobe_transform, shrink)
}

fn decode_by_bands(
    bytes: &[u8],
    limits: &Limits,
    adobe_transform: Option<u8>,
    shrink: u8,
) -> Result<Option<Decoded>, Error> {
    let Some(frame) = header::inspect(bytes).frame else {
        return Ok(None);
    };
    if frame.kind.precision != 8 || !matches!(frame.kind.marker, 0xc0 | 0xc1) {
        return Ok(None);
    }
    let full_samples =
        u64::from(frame.width) * u64::from(frame.height) * u64::from(frame.components);
    let mut scratch_limits = *limits;
    let memory = scratch_limits.max_alloc.min(isize::MAX as u64);
    if full_samples > memory {
        return Err(Error::LimitExceeded(
            "JPEG decoded samples exceed their memory limit".into(),
        ));
    }
    let ratio = 1 << shrink;
    let width = u32::from(frame.width).div_ceil(ratio);
    let height = u32::from(frame.height).div_ceil(ratio);
    let len = u64::from(width) * u64::from(height) * u64::from(frame.components);
    scratch_limits.max_alloc = memory - len;
    let image = match Bands::scaled(bytes, &scratch_limits, adobe_transform, shrink) {
        Ok(image) => image,
        Err(Error::Unsupported(_)) => return Ok(None),
        Err(err) => return Err(err),
    };
    let mut samples = Vec::new();
    samples
        .try_reserve_exact(len as usize)
        .map_err(|_| Error::LimitExceeded("cannot reserve JPEG samples".into()))?;
    let mut reader = image.reader();
    if let Ok(active) = &mut reader.0 {
        active.set_restart_recovery(false);
    }
    while let Some(band) = reader.next_band()? {
        samples.extend_from_slice(band.samples);
    }
    Ok(Some(Decoded {
        width,
        height,
        components: frame.components,
        damaged: reader.damaged(),
        samples: Samples::U8(samples),
    }))
}

pub fn reduced_estimate(
    bytes: &[u8],
    limits: &Limits,
    shrink: u8,
) -> Result<(u32, u32, usize), Error> {
    use oxiarc_jpeg::{BorrowedRawDecoder, DecodeLimits, DecodeOptions};
    if !(1..=MAX_SHRINK).contains(&shrink) {
        return Err(Error::Malformed("shrink must be 1..=3".into()));
    }
    let mut decoder = BorrowedRawDecoder::new(
        bytes,
        DecodeOptions {
            limits: DecodeLimits {
                max_pixels: limits.max_pixels,
                ..DecodeLimits::default()
            },
            ..DecodeOptions::default()
        },
    );
    decoder.read_info()?;
    let frame = decoder
        .frame_header()
        .ok_or_else(|| Error::Malformed("no JPEG frame header".into()))?;
    if frame.is_lossless() || !matches!(frame.precision, 8 | 12) {
        return Err(Error::Unsupported(
            "JPEG reduction requires an 8- or 12-bit DCT frame".into(),
        ));
    }
    let ratio = 1 << shrink;
    let width = u32::from(frame.width).div_ceil(ratio);
    let height = u32::from(frame.height).div_ceil(ratio);
    let channels = frame.components.len();
    let output = (width as usize)
        .saturating_mul(height as usize)
        .saturating_mul(channels * 4 + 4);
    let coefficients = if frame.is_progressive() {
        frame.components.iter().fold(0usize, |sum, plane| {
            let blocks = (plane.blocks_per_line_padded as usize)
                .saturating_mul(plane.blocks_per_column_padded as usize);
            sum.saturating_add(blocks.saturating_mul(256))
        })
    } else {
        0
    };
    Ok((width, height, output.saturating_add(coefficients)))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct UnsupportedComponents(pub u8);

pub fn to_rgba8(samples: &[u8], components: u8) -> Result<Vec<u8>, UnsupportedComponents> {
    if !matches!(components, 1 | 3 | 4) {
        return Err(UnsupportedComponents(components));
    }
    let channel_count = usize::from(components);
    let mut output = Vec::with_capacity((samples.len() / channel_count).saturating_mul(4));
    for pixel in samples.chunks_exact(channel_count) {
        let rgb = match *pixel {
            [gray] => [gray; 3],
            [red, green, blue] => [red, green, blue],
            [c, m, y, k] => [c, m, y].map(|ink| {
                let white = u16::from(255 - ink) * u16::from(255 - k);
                (white / 255) as u8
            }),
            _ => return Err(UnsupportedComponents(components)),
        };
        output.extend_from_slice(&[rgb[0], rgb[1], rgb[2], 255]);
    }
    Ok(output)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bounded_bands_and_whole_decode_agree_on_reduced_images() {
        const WIDTH: usize = 23;
        const HEIGHT: usize = 67;
        let pixels: Vec<u8> = (0..WIDTH * HEIGHT * 3)
            .map(|position| ((position % 237) * 17) as u8)
            .collect();
        let metadata = [(0xe1, b"Skaf fixture".to_vec())];
        let jpeg = encode_baseline_low_memory(
            &pixels,
            WIDTH,
            HEIGHT,
            3,
            86,
            ChromaSubsampling::S420,
            &metadata,
        )
        .unwrap();
        assert_eq!(
            jpeg,
            encode_baseline(
                &pixels,
                WIDTH,
                HEIGHT,
                3,
                86,
                ChromaSubsampling::S420,
                &metadata
            )
            .unwrap(),
        );
        let limits = Limits::default();
        assert_eq!(frame(&jpeg).unwrap().precision, 8);
        assert!(matches!(
            with_avi1_default_huffman(&jpeg),
            std::borrow::Cow::Borrowed(_)
        ));
        for scale in 1..=MAX_SHRINK {
            let banded = Bands::scaled(&jpeg, &limits, None, scale).unwrap();
            let whole = decode_reduced(&jpeg, &limits, None, scale).unwrap();
            let mut reader = banded.reader();
            let mut joined = Vec::new();
            while let Some(line) = reader.next_band().unwrap() {
                joined.extend_from_slice(line.samples);
            }
            let (w, h, size) = reduced_estimate(&jpeg, &limits, scale).unwrap();
            assert_eq!((whole.width, whole.height), (w, h));
            assert_eq!(whole.samples, Samples::U8(joined));
            assert!(!whole.damaged && size > 0);
        }
    }
}
