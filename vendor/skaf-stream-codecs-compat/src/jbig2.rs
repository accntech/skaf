//! Lossless embedded JBIG2 encoding following ITU-T T.88.
mod arithmetic;
mod symbol;
pub use symbol::{SharedJbig2, encode as encode_jbig2, encode_shared as encode_jbig2_shared};

use fax::{Color, VecWriter, encoder::Encoder};

use crate::{CodecError, jbig2_decode::MAX_JBIG2_PIXELS};

type Result<T> = std::result::Result<T, CodecError>;

pub const MAX_JBIG2_COLUMNS: u32 = 65_535;
const FAX_STRIP_WIDTH: u32 = 16_384;

fn segment_limit() -> CodecError {
    CodecError::Unsupported("JBIG2 segment exceeds its representable length".into())
}

fn image(data: &[u8], w: u32, h: u32) -> Result<(&[u8], usize)> {
    if w == 0
        || h == 0
        || w > MAX_JBIG2_COLUMNS
        || h > MAX_JBIG2_COLUMNS
        || u64::from(w) * u64::from(h) > MAX_JBIG2_PIXELS
    {
        return Err(CodecError::Unsupported(format!(
            "JBIG2 dimensions {w} × {h} are outside the supported range"
        )));
    }
    let stride = (w as usize).div_ceil(8);
    Ok((
        data.get(..stride * h as usize)
            .ok_or_else(|| CodecError::Corrupt {
                filter: "JBIG2Decode",
                detail: "not enough bytes for the declared rows".into(),
            })?,
        stride,
    ))
}

fn number(out: &mut Vec<u8>, value: u32) {
    out.extend_from_slice(&value.to_be_bytes());
}

fn segment(out: &mut Vec<u8>, sequence: u32, kind: u8, page: u8, payload: &[u8]) -> Result<()> {
    let length = u32::try_from(payload.len()).map_err(|_| segment_limit())?;
    number(out, sequence);
    out.extend_from_slice(&[kind, 0, page]); // No dependencies, one-byte page number.
    number(out, length);
    out.extend_from_slice(payload);
    Ok(())
}

fn page_with_number(out: &mut Vec<u8>, w: u32, h: u32, id: u32) -> Result<()> {
    let mut body = [0; 19];
    body[..4].copy_from_slice(&w.to_be_bytes());
    body[4..8].copy_from_slice(&h.to_be_bytes());
    body[16] = 1; // Eventually lossless, default white page, OR composition.
    segment(out, id, 48, 1, &body)
}

pub fn encode_jbig2_generic(data: &[u8], w: u32, h: u32) -> Result<Vec<u8>> {
    let arithmetic = encode_arithmetic_generic(data, w, h)?;
    let mmr = encode_mmr_generic(data, w, h)?;
    Ok(if arithmetic.len() <= mmr.len() {
        arithmetic
    } else {
        mmr
    })
}

fn encode_mmr_generic(data: &[u8], w: u32, h: u32) -> Result<Vec<u8>> {
    let (samples, stride) = image(data, w, h)?;
    let mut out = Vec::new();
    page_with_number(&mut out, w, h, 1)?;
    for (index, x) in (0..w).step_by(FAX_STRIP_WIDTH as usize).enumerate() {
        let width = (w - x).min(FAX_STRIP_WIDTH);
        let mut fax = Encoder::new(VecWriter::new());
        for row in samples.chunks_exact(stride) {
            let colors = (x..x + width).map(|i| {
                let bit = 0x80 >> (i % 8);
                if row[i as usize / 8] & bit == 0 {
                    Color::Black
                } else {
                    Color::White
                }
            });
            fax.encode_line(colors, width as u16)
                .expect("VecWriter is infallible");
        }
        let coded = fax.finish().expect("VecWriter is infallible").finish();
        let mut body = Vec::with_capacity(18 + coded.len());
        for value in [width, h, x, 0] {
            number(&mut body, value);
        }
        body.extend_from_slice(&[0, 1]); // OR region composition and MMR coding.
        body.extend_from_slice(&coded);
        segment(&mut out, 2 + index as u32, 39, 1, &body)?;
    }
    Ok(out)
}

/// The four default adaptive locations of T.88 template 0, as signed offsets.
const TEMPLATE_ZERO: [u8; 8] = [3, 255, 253, 255, 2, 254, 254, 254];

/// Encode a bitmap into the caller's probability contexts. A symbol dictionary
/// reuses these contexts across its symbols. A standalone region starts fresh.
fn encode_bitmap(
    coder: &mut arithmetic::Encoder,
    contexts: &mut [u8],
    packed: &[u8],
    width: u32,
    height: u32,
    one_is_black: bool,
) {
    let width = width as usize;
    let height = height as usize;
    let stride = width.div_ceil(8);
    let rows = |y: usize| packed.get(y * stride..(y + 1) * stride);
    let pel = |row: Option<&[u8]>, x: usize| {
        row.is_some_and(|line| x < width && ((line[x / 8] & (128 >> (x % 8)) != 0) == one_is_black))
    };
    for y in 0..height {
        let line = rows(y);
        let above = y.checked_sub(1).and_then(rows);
        let older = y.checked_sub(2).and_then(rows);
        let mut near = 0;
        let mut middle = (0..=3).fold(0, |bits, x| (bits << 1) | usize::from(pel(above, x)));
        let mut far = (0..=2).fold(0, |bits, x| (bits << 1) | usize::from(pel(older, x)));
        for x in 0..width {
            let index = (far << 11) | (middle << 4) | near;
            let black = pel(line, x);
            coder.encode(&mut contexts[index], black);
            near = ((near << 1) | usize::from(black)) & 15;
            middle = ((middle << 1) | usize::from(pel(above, x + 4))) & 127;
            far = ((far << 1) | usize::from(pel(older, x + 3))) & 31;
        }
    }
}

fn encode_arithmetic_generic(data: &[u8], w: u32, h: u32) -> Result<Vec<u8>> {
    let (samples, _) = image(data, w, h)?;
    let mut coder = arithmetic::Encoder::new();
    encode_bitmap(&mut coder, &mut vec![0; 1 << 16], samples, w, h, false);
    let coded = coder.finish();
    let mut body = Vec::with_capacity(26 + coded.len());
    for value in [w, h, 0, 0] {
        number(&mut body, value);
    }
    body.extend_from_slice(&[0, 0]); // OR composition, arithmetic template 0.
    body.extend_from_slice(&TEMPLATE_ZERO);
    body.extend_from_slice(&coded);
    let mut out = Vec::new();
    page_with_number(&mut out, w, h, 1)?;
    segment(&mut out, 2, 39, 1, &body)?;
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::jbig2_decode::decode_jbig2_within;

    #[test]
    fn embedded_generic_regions_keep_pdf_polarity_and_ignore_tail_padding() {
        for (w, h) in [
            (1u32, 1u32),
            (5, 11),
            (16, 2),
            (23, 49),
            (16_383, 4),
            (65_535, 4),
            (1, 65_535),
        ] {
            let stride = (w as usize).div_ceil(8);
            let mut data = (0..stride * h as usize)
                .map(|i| ((i * 37) ^ (i / 3)) as u8)
                .collect::<Vec<_>>();
            data.extend([0, 0]);
            let coded = encode_jbig2_generic(&data, w, h).unwrap();
            let decoded =
                decode_jbig2_within(&coded, None, w, h, stride * h as usize, &mut { u64::MAX })
                    .unwrap();
            assert_eq!(decoded.len(), stride * h as usize);
            for (input, back) in data.chunks_exact(stride).zip(decoded.chunks_exact(stride)) {
                for x in 0..w as usize {
                    let mask = 0x80 >> (x % 8);
                    assert_eq!(input[x / 8] & mask, back[x / 8] & mask, "{w}x{h}, x={x}");
                }
            }
        }
    }

    #[test]
    fn size_checks_precede_encoding() {
        assert!(matches!(
            encode_jbig2_generic(&[0], 0, 1),
            Err(CodecError::Unsupported(_))
        ));
        assert!(matches!(
            encode_jbig2_generic(&[0], 65535, 65535),
            Err(CodecError::Unsupported(_))
        ));
        assert!(matches!(
            encode_jbig2_generic(&[0], 8, 2),
            Err(CodecError::Corrupt {
                filter: "JBIG2Decode",
                ..
            })
        ));
    }
}
