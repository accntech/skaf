use crate::{Error, Limits};
use skaf_jpeg_bands::{BandReader, JpegBands};

pub use skaf_jpeg_bands::Band;

pub struct Bands<'a>(pub(crate) JpegBands<'a>);

impl<'a> Bands<'a> {
    pub fn new(
        bytes: &'a [u8],
        limits: &Limits,
        adobe_transform: Option<u8>,
    ) -> Result<Self, Error> {
        Self::scaled(bytes, limits, adobe_transform, 0)
    }

    pub(crate) fn scaled(
        bytes: &'a [u8],
        limits: &Limits,
        adobe_transform: Option<u8>,
        shrink: u8,
    ) -> Result<Self, Error> {
        let limit = limits.max_alloc.min(isize::MAX as u64) as usize;
        JpegBands::new(bytes, shrink, adobe_transform, limits.max_pixels, limit)
            .map(Self)
            .map_err(map)
    }

    pub fn width(&self) -> u32 {
        self.0.geometry().width as u32
    }

    pub fn height(&self) -> u32 {
        self.0.geometry().height as u32
    }

    pub fn components(&self) -> u8 {
        self.0.geometry().channels as u8
    }

    pub fn bands(&self) -> usize {
        self.0.geometry().bands
    }

    pub fn band_rows(&self) -> u32 {
        self.0.geometry().band_rows as u32
    }

    pub fn band_bytes(&self) -> usize {
        self.width() as usize * self.components() as usize * self.band_rows() as usize
    }

    pub fn halo(&self) -> u32 {
        u32::from(self.0.halo())
    }

    pub fn reader_bytes(&self) -> u64 {
        self.0.reader_bytes() as u64
    }

    pub fn map_bytes(&self) -> u64 {
        self.0.map_bytes() as u64
    }

    pub fn find_seek_points(&mut self) {
        // Band zero is still available if the index does not fit the caller's cap.
        let _ = self.0.find_seek_points();
    }

    pub fn seek_points(&self) -> impl ExactSizeIterator<Item = usize> + '_ {
        self.0.seek_points()
    }

    pub fn reader(&self) -> Reader<'_> {
        Reader(self.0.reader().map_err(map))
    }
}

pub struct Reader<'a>(pub(crate) Result<BandReader<'a>, Error>);

impl Reader<'_> {
    pub fn seek(&mut self, band: usize) -> Result<(), Error> {
        self.0
            .as_mut()
            .map_err(|err| err.clone())?
            .seek(band)
            .map_err(map)
    }

    pub fn damaged(&self) -> bool {
        self.0.as_ref().is_ok_and(BandReader::damaged)
    }

    pub fn next_band(&mut self) -> Result<Option<Band<'_>>, Error> {
        self.0
            .as_mut()
            .map_err(|err| err.clone())?
            .next_band()
            .map_err(map)
    }
}

fn map(error: skaf_jpeg_bands::Error) -> Error {
    use skaf_jpeg_bands::Error::*;
    match error {
        Memory => Error::LimitExceeded("JPEG band reader exceeds its memory or pixel limit".into()),
        Format => {
            Error::Unsupported("JPEG bands require an 8-bit single sequential Huffman scan".into())
        }
        Geometry => Error::Malformed("invalid JPEG band geometry".into()),
        Seek => Error::Malformed("not a JPEG restart seek point".into()),
        MissingLine => Error::Malformed("JPEG band is missing an MCU line".into()),
    }
}
