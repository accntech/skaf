//! Shared output options and folder selection.
use serde::{Deserialize, Serialize};

use std::path::{Path, PathBuf};

pub const IMAGE_DPI: std::ops::RangeInclusive<u32> = 18..=1200;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ImageKind {
    #[default]
    Png,
    Jpeg,
    Tiff,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Destination {
    #[default]
    Ask,
    DocumentFolder,
    LastUsed,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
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
    pub fn folder(&self, document: Option<&Path>) -> Option<PathBuf> {
        let path = match self.destination {
            Destination::Ask => None,
            Destination::DocumentFolder => document.and_then(Path::parent),
            Destination::LastUsed => self.last_folder.as_deref(),
        };
        path.filter(|path| path.is_dir()).map(Path::to_path_buf)
    }

    pub fn record_folder(&mut self, path: Option<&Path>) -> bool {
        let Some(path) = path.filter(|path| !path.as_os_str().is_empty()) else {
            return false;
        };
        if self.destination != Destination::LastUsed || self.last_folder.as_deref() == Some(path) {
            return false;
        }
        self.last_folder = Some(path.to_path_buf());
        true
    }
}
