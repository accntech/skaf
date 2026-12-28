//! Pixels-only slice decoding with no compressed stream or metadata copy.
use super::engine::Engine;
use super::planes::{DctRenderer, FloatPlane};
use super::{DecodeOptions, ImageInfo};
use crate::error::{JpegError, Result};
use crate::frame::FrameHeader;

/// Read a complete, borrowed JPEG stream and produce untransformed sample rows.
/// Color interpretation and container metadata remain the caller's responsibility.
pub struct BorrowedRawDecoder<'a> {
    data: &'a [u8],
    engine: Engine,
}

impl<'a> BorrowedRawDecoder<'a> {
    /// Borrow the bytes, force raw component output, and discard metadata.
    pub fn new(data: &'a [u8], mut options: DecodeOptions) -> Self {
        options.raw_components = true;
        Self {
            data,
            engine: Engine::pixels_only(options),
        }
    }

    /// Read headers before allocating any component planes or coefficient grids.
    pub fn read_info(&mut self) -> Result<ImageInfo> {
        if !self.data.starts_with(&[0xff, 0xd8]) {
            return Err(JpegError::malformed("SOI", 0, "missing JPEG start marker"));
        }
        self.engine.read_headers(self.data)
    }

    /// Return the frame header after reading it.
    pub fn frame_header(&self) -> Option<&FrameHeader> {
        self.engine.frame.as_ref()
    }

    /// Decode with caller-supplied DCT reconstruction and deliver the borrowed
    /// component planes in frame order. Chroma processing is up to the caller.
    /// Returns whether the decoder had to recover from a short scan.
    pub fn decode_float(
        mut self,
        reconstruct: DctRenderer,
        sink: impl FnOnce([Option<FloatPlane<'_>>; 4]),
    ) -> Result<bool> {
        let info = self.read_info()?;
        let Self { data, mut engine } = self;
        if matches!(info.process, crate::frame::CodingProcess::Lossless)
            || !matches!(engine.options.scale.numerator(), 1 | 2 | 4 | 8)
        {
            return Err(JpegError::InvalidDecodeParameter {
                parameter: "float reconstruction",
                reason: "requires a DCT process and a 1, 2, 4, or 8 sample block",
            });
        }
        engine.reconstruct = Some(reconstruct);
        engine.decode_scans(data)?;
        sink(core::array::from_fn(|index| {
            engine.planes().float_plane(index)
        }));
        Ok(engine.truncated)
    }
}
