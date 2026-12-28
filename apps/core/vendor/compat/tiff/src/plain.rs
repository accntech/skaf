//! Write uncompressed TIFF samples with four unsigned 16-bit channels.
use std::io::Cursor;
use tiff::encoder::{TiffEncoder, colortype::RGBA16};

#[derive(Debug)]
pub enum Error {
    InvalidInput,
    Tiff(tiff::TiffError),
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::InvalidInput => f.write_str("invalid dimensions or RGBA16 sample count"),
            Self::Tiff(error) => error.fmt(f),
        }
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::InvalidInput => None,
            Self::Tiff(error) => Some(error),
        }
    }
}

impl From<tiff::TiffError> for Error {
    fn from(error: tiff::TiffError) -> Self {
        Self::Tiff(error)
    }
}

pub fn encode_rgba16(width: u32, height: u32, samples: &[u16]) -> Result<Vec<u8>, Error> {
    let expected = usize::try_from(width)
        .ok()
        .zip(usize::try_from(height).ok())
        .and_then(|(w, h)| w.checked_mul(h)?.checked_mul(4));
    if width == 0 || height == 0 || expected != Some(samples.len()) {
        return Err(Error::InvalidInput);
    }
    let mut output = Cursor::new(Vec::new());
    TiffEncoder::new(&mut output)?.write_image::<RGBA16>(width, height, samples)?;
    Ok(output.into_inner())
}

#[cfg(test)]
mod tests {
    use super::*;
    use tiff::decoder::{Decoder, DecodingResult};

    #[test]
    fn rgba16_keeps_all_samples_and_checks_dimensions() {
        let samples = [1, 2, 3, 5_000, 701, 802, 903, u16::MAX];
        let bytes = encode_rgba16(2, 1, &samples).unwrap();
        let mut reader = Decoder::new(Cursor::new(bytes)).unwrap();
        assert_eq!(reader.dimensions().unwrap(), (2, 1));
        assert!(
            matches!(reader.read_image().unwrap(), DecodingResult::U16(values) if values == samples)
        );
        assert!(encode_rgba16(0, 1, &[]).is_err());
        assert!(encode_rgba16(1, 1, &[0; 5]).is_err());
        assert!(encode_rgba16(u32::MAX, u32::MAX, &[]).is_err());
    }
}
