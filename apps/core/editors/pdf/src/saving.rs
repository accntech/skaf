use serde::{Deserialize, Serialize};
use skaf_pdf_engine::export::ImageFormat;
use std::path::{Path, PathBuf};

pub(crate) const IMAGE_DPI: std::ops::RangeInclusive<u32> = 18..=1200;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum ImageKind {
    #[default]
    Png,
    Jpeg,
    Tiff,
}

impl ImageKind {
    pub(super) fn format(self, jpeg_quality: u8) -> ImageFormat {
        match self {
            Self::Png => ImageFormat::Png,
            Self::Jpeg => ImageFormat::Jpeg {
                quality: jpeg_quality.clamp(1, 100),
            },
            Self::Tiff => ImageFormat::Tiff,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Destination {
    #[default]
    Ask,
    DocumentFolder,
    LastUsed,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct Settings {
    pub image_format: ImageKind,
    pub dpi: u32,
    pub jpeg_quality: u8,
    pub png_transparent: bool,
    pub tiff_uncompressed: bool,
    pub remember_export_options: bool,
    pub reveal_export: bool,
    pub destination: Destination,
    pub last_folder: Option<PathBuf>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            image_format: ImageKind::Png,
            dpi: 144,
            jpeg_quality: 90,
            png_transparent: false,
            tiff_uncompressed: false,
            remember_export_options: false,
            reveal_export: false,
            destination: Destination::Ask,
            last_folder: None,
        }
    }
}

impl Settings {
    pub(crate) fn folder(&self, document: Option<&Path>) -> Option<PathBuf> {
        let path = match self.destination {
            Destination::Ask => None,
            Destination::DocumentFolder => document.and_then(Path::parent),
            Destination::LastUsed => self.last_folder.as_deref(),
        };
        path.filter(|path| path.is_dir()).map(Path::to_path_buf)
    }

    pub(crate) fn record_folder(&mut self, path: Option<&Path>) -> bool {
        let Some(path) = path.filter(|path| !path.as_os_str().is_empty()) else {
            return false;
        };
        if self.destination != Destination::LastUsed || self.last_folder.as_deref() == Some(path) {
            return false;
        }
        self.last_folder = Some(path.to_path_buf());
        true
    }

    pub(super) fn record_image(&mut self, format: ImageFormat, dpi: u32) -> bool {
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
