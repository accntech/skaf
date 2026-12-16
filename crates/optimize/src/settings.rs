//! Baya PDF optimization policies shared by the CLI and session engine.
use crate::FlatePredictor;

#[derive(Debug, Clone, Copy, Default, Eq, PartialEq)]
pub enum Compatibility {
    #[default]
    Retain,
    Pdf1_4,
    Pdf1_5,
    Pdf1_6,
    Pdf1_7,
    Pdf2_0,
}
impl Compatibility {
    pub const ALL: [Self; 6] = [Self::Retain, Self::Pdf1_4, Self::Pdf1_5, Self::Pdf1_6, Self::Pdf1_7, Self::Pdf2_0];
    pub fn version(self) -> Option<&'static str> {
        Some(match self {
            Self::Retain => return None,
            Self::Pdf1_4 => "1.4",
            Self::Pdf1_5 => "1.5",
            Self::Pdf1_6 => "1.6",
            Self::Pdf1_7 => "1.7",
            Self::Pdf2_0 => "2.0",
        })
    }
    pub fn name(self) -> &'static str {
        self.version().unwrap_or("retain")
    }
    pub fn from_name(input: &str) -> Option<Self> {
        let input = input.trim();
        let value = match input.split_once(' ') {
            Some((tag, v)) if tag.eq_ignore_ascii_case("pdf") => v,
            _ => input,
        };
        Self::ALL.into_iter().find(|candidate| value.eq_ignore_ascii_case(candidate.name()))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Compression {
    Jpeg(u8),
    Flate,
    Retain,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MonoCompression {
    CcittG4,
    Jbig2,
    Retain,
}

pub const QUALITIES: [(&str, u8); 5] = [("Minimum", 25), ("Low", 45), ("Medium", 60), ("High", 80), ("Maximum", 95)];

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MonoSettings {
    pub downsample: bool,
    pub target_ppi: f64,
    pub above_ppi: f64,
    pub compression: MonoCompression,
}
impl MonoSettings {
    pub const REDUCE: Self = Self { compression: MonoCompression::CcittG4, downsample: true, above_ppi: 450., target_ppi: 300. };
}
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ImageSettings {
    pub downsample: bool,
    pub target_ppi: f64,
    pub above_ppi: f64,
    pub compression: Compression,
}
impl ImageSettings {
    const fn photo(ppi: f64, quality: u8) -> Self {
        Self { compression: Compression::Jpeg(quality), target_ppi: ppi, above_ppi: ppi * 1.5, downsample: true }
    }
    pub const REDUCE: Self = Self::photo(150., 60);
    pub const MOBILE: Self = Self::photo(96., 80);
}
#[derive(Debug, Clone, PartialEq)]
pub struct Settings {
    pub compatibility: Compatibility,
    /// Maximum number of simultaneous image transforms. Baya PDF caps this at eight.
    pub workers: Option<usize>,
    pub merge_fragments: bool,
    pub color: ImageSettings,
    pub gray: ImageSettings,
    pub mono: MonoSettings,
    pub flate_predictor: FlatePredictor,
    pub discard_thumbnails: bool,
    pub discard_alternate_images: bool,
    pub discard_tags: bool,
    pub discard_search_index: bool,
    pub discard_print_settings: bool,
    pub discard_form_actions: bool,
    pub flate_unencoded: bool,
    pub object_streams: bool,
    pub lzw_to_flate: bool,
    pub remove_invalid_links: bool,
    pub remove_unreferenced_dests: bool,
    pub discard_external_refs: bool,
}
impl Settings {
    pub fn effective_object_streams(&self) -> bool {
        !matches!(self.compatibility, Compatibility::Pdf1_4) && self.object_streams
    }
}
impl Default for Settings {
    fn default() -> Self {
        Preset::Standard.settings()
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Preset {
    Standard,
    Mobile,
}
impl Preset {
    pub const ALL: [Self; 2] = [Self::Standard, Self::Mobile];
    pub fn name(self) -> &'static str {
        match self {
            Self::Standard => "standard",
            Self::Mobile => "mobile",
        }
    }
    pub fn from_name(value: &str) -> Option<Self> {
        match value {
            "mobile" => Some(Self::Mobile),
            "standard" => Some(Self::Standard),
            _ => None,
        }
    }
    pub fn settings(self) -> Settings {
        let photo = match self {
            Self::Standard => ImageSettings::REDUCE,
            Self::Mobile => ImageSettings::MOBILE,
        };
        Settings {
            color: photo,
            gray: photo,
            mono: MonoSettings::REDUCE,
            workers: None,
            merge_fragments: true,
            compatibility: Compatibility::Retain,
            object_streams: true,
            flate_predictor: FlatePredictor::Off,
            flate_unencoded: true,
            lzw_to_flate: true,
            remove_invalid_links: true,
            remove_unreferenced_dests: true,
            discard_external_refs: false,
            discard_tags: false,
            discard_thumbnails: true,
            discard_alternate_images: true,
            discard_search_index: false,
            discard_print_settings: false,
            discard_form_actions: false,
        }
    }
    pub fn of(settings: &Settings) -> Option<Self> {
        Self::ALL.into_iter().find(|profile| &profile.settings() == settings)
    }
}
