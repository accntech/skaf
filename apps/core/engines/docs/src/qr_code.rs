//! Generate the bitmap used by QR code previews and document pictures.
use document::para::MAX_QR_TEXT_BYTES;
use image::{GrayImage, ImageFormat, ImageResult, Luma};
use qrcodegen::{QrCode, QrCodeEcc, QrSegment};
use std::io::Cursor;

pub struct Code(QrCode);

impl Code {
    pub fn new(text: &str) -> Result<Self, &'static str> {
        const TOO_LONG: &str = "This text is too long for a QR code. Shorten it and try again.";
        if text.len() > MAX_QR_TEXT_BYTES {
            return Err(TOO_LONG);
        }
        if text.trim().is_empty() {
            return Err("Enter text or a URL.");
        }
        let mut segments = QrSegment::make_segments(text);
        if !text.is_ascii() {
            // Readers can otherwise interpret byte segments as Latin-1.
            segments.insert(0, QrSegment::make_eci(26));
        }
        QrCode::encode_segments(&segments, QrCodeEcc::Medium).map(Self).map_err(|_| TOO_LONG)
    }

    pub fn render(&self, target: u32) -> GrayImage {
        // Keep whole pixels per module and the four-module white quiet zone.
        let modules = self.0.size() as u32 + 8;
        let scale = (target / modules).max(1);
        let side = modules * scale;
        GrayImage::from_fn(side, side, |x, y| {
            let black = self.0.get_module((x / scale) as i32 - 4, (y / scale) as i32 - 4);
            Luma([if black { 0 } else { 255 }])
        })
    }

    pub fn png(&self) -> ImageResult<Vec<u8>> {
        let mut bytes = Cursor::new(Vec::new());
        self.render(768).write_to(&mut bytes, ImageFormat::Png)?;
        Ok(bytes.into_inner())
    }
}
