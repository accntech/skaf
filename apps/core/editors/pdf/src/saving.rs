//! Map shared export settings to PDF image formats.
pub(crate) use desktop_shell::saving::{Destination, IMAGE_DPI, ImageKind, Settings};
use skaf_pdf_engine::export::ImageFormat;

pub(crate) trait ImageSettings {
    fn record_image(&mut self, format: ImageFormat, dpi: u32) -> bool;
    fn format(&self) -> ImageFormat;
}
impl ImageSettings for Settings {
    fn format(&self) -> ImageFormat {
        match self.image_format {
            ImageKind::Png => ImageFormat::Png,
            ImageKind::Jpeg => ImageFormat::Jpeg {
                quality: self.jpeg_quality.clamp(1, 100),
            },
            ImageKind::Tiff => ImageFormat::Tiff,
        }
    }
    fn record_image(&mut self, format: ImageFormat, dpi: u32) -> bool {
        if !self.remember_export_options {
            return false;
        }
        let (image_format, option_changed) = match format {
            ImageFormat::Png | ImageFormat::PngTransparent => {
                let transparent = format == ImageFormat::PngTransparent;
                let changed = self.png_transparent != transparent;
                self.png_transparent = transparent;
                (ImageKind::Png, changed)
            }
            ImageFormat::Jpeg { quality } => {
                let changed = self.jpeg_quality != quality;
                self.jpeg_quality = quality;
                (ImageKind::Jpeg, changed)
            }
            ImageFormat::Tiff | ImageFormat::TiffUncompressed => {
                let uncompressed = format == ImageFormat::TiffUncompressed;
                let changed = self.tiff_uncompressed != uncompressed;
                self.tiff_uncompressed = uncompressed;
                (ImageKind::Tiff, changed)
            }
        };
        let changed = option_changed || (self.image_format, self.dpi) != (image_format, dpi);
        self.image_format = image_format;
        self.dpi = dpi;
        changed
    }
}
