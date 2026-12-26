//! Document metadata and settings shared by the format readers, editors and layout engine.
use super::{Deserialize, Rgb, Serialize, math, section, styles};

crate::native_record::native_record! {
    /// Citation source as entered by the author. Bibliography fields keep their
    /// original text, including partial dates and names that have no Western name order.
    #[derive(Debug, Default, Clone, PartialEq)]
    #[serde(default)]
    Source {
        (cfg(feature = "reader-schema"))
        "translator" => translator: String => String::is_empty,
        /// Identifier referenced by a CITATION field.
        "tag" => tag: String,
        "kind" => kind: String,
        /// Personal names and the alternate organization attribution.
        "author" => author: String,
        "corporate" => corporate: String,
        "title" => title: String,
        "year" => year: String,
        /// Publication details have separate fields so importing one cannot overwrite another.
        "publisher" => publisher: String,
        "city" => city: String,
        "journal" => journal: String,
        "volume" => volume: String,
        "pages" => pages: String,
        "url" => url: String,
        "editor" => editor: String,
        "edition" => edition: String,
        "issue" => issue: String,
        /// Month, day and access date can be given even without a complete publication date.
        "month" => month: String,
        "day" => day: String,
        "accessed" => accessed: String,
        "doi" => doi: String,
    }
}

#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct CustomProp {
    pub name: String,
    /// Variant type of the stored value. The raw variant carries unparsed XML.
    pub kind: String,
    pub value: String,
    /// The name of an associated bookmark.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub link_target: Option<String>,
    /// Preserve the user's choice to store this value as an OpenDocument user field.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub odf_user_field: bool,
}

#[derive(Debug, Default, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct CoreProps {
    #[serde(skip_serializing_if = "String::is_empty")]
    pub content_status: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub language: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub last_printed: String,
    pub title: String,
    pub subject: String,
    pub creator: String,
    pub keywords: String,
    pub description: String,
    pub category: String,
    /// The last editor may differ from the creator.
    pub last_modified_by: String,
    pub created: String,
    pub modified: String,
    pub revision: u32,
}

/// Points per grid interval and the width of the default hyphenation zone.
pub const DEFAULT_GRID: f32 = 72.0 / 8.0;
pub const DEFAULT_HYPHENATION_ZONE: f32 = 72.0 / 4.0;
pub const COMPAT_MODE_CURRENT: u32 = 15;
pub const LEGACY_COMPAT_MODE: u32 = 12;

/// Theme slots use the OOXML sequence of dark and light pairs, six accents and two hyperlink colors.
pub const THEME_COLORS: [Rgb; 12] = {
    const fn rgb(value: u32) -> Rgb {
        let [_, r, g, b] = value.to_be_bytes();
        Rgb(r, g, b)
    }
    [
        rgb(0x000000),
        rgb(0xffffff),
        rgb(0x0e2841),
        rgb(0xe8e8e8),
        rgb(0x156082),
        rgb(0xe97132),
        rgb(0x196b24),
        rgb(0x0f9ed5),
        rgb(0xa02b93),
        rgb(0x4ea72e),
        rgb(0x467886),
        rgb(0x96607d),
    ]
};

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct OdfLayout {
    /// Set when the ODF reader measures tab stops relative to the paragraph indent.
    pub tabs_from_indent: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ZoomFit {
    OnePage,
    PageWidth,
    TextWidth,
}

/// A fixed scale or a fit rule with its last saved scale.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(from = "SavedZoom", into = "SavedZoom")]
pub enum Zoom {
    Fixed(u32),
    Fit { mode: ZoomFit, saved_percent: u32 },
}

impl Zoom {
    pub const fn new(percent: u32, fit: Option<ZoomFit>) -> Self {
        match fit {
            Some(mode) => Self::Fit { mode, saved_percent: percent },
            None => Self::Fixed(percent),
        }
    }

    pub const fn percent(self) -> u32 {
        match self {
            Self::Fixed(percent) | Self::Fit { saved_percent: percent, .. } => percent,
        }
    }

    pub const fn fit(self) -> Option<ZoomFit> {
        match self {
            Self::Fixed(_) => None,
            Self::Fit { mode, .. } => Some(mode),
        }
    }
}

#[derive(Clone, Copy, Serialize, Deserialize)]
#[serde(rename = "Zoom")]
struct SavedZoom {
    percent: u32,
    fit: Option<ZoomFit>,
}

impl From<SavedZoom> for Zoom {
    fn from(saved: SavedZoom) -> Self {
        Self::new(saved.percent, saved.fit)
    }
}

impl From<Zoom> for SavedZoom {
    fn from(value: Zoom) -> Self {
        Self { percent: value.percent(), fit: value.fit() }
    }
}

#[derive(Debug, Default, Clone, PartialEq)]
pub struct PagePicture {
    pub image: ImageCaption,
    pub fill_type: String,
}

/// A media key with its display title.
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct ImageCaption {
    pub media: String,
    pub title: String,
}

impl From<(String, String)> for ImageCaption {
    fn from((media, title): (String, String)) -> Self {
        Self { media, title }
    }
}

mod pagepicture_wire {
    use super::*;

    #[derive(serde::Deserialize)]
    #[serde(rename = "PagePicture", default)]
    struct Input {
        #[serde(rename = "media")]
        media: String,
        #[serde(rename = "fill_type")]
        fill_type: String,
        #[serde(rename = "title")]
        title: String,
    }

    impl Default for Input {
        fn default() -> Self {
            let value = PagePicture::default();
            Self { media: value.image.media, fill_type: value.fill_type, title: value.image.title }
        }
    }

    impl<'de> serde::Deserialize<'de> for PagePicture {
        fn deserialize<D: serde::Deserializer<'de>>(input: D) -> Result<Self, D::Error> {
            let record = Input::deserialize(input)?;
            Ok(PagePicture { image: From::from((record.media, record.title)), fill_type: record.fill_type })
        }
    }

    impl serde::Serialize for PagePicture {
        fn serialize<S: serde::Serializer>(&self, output: S) -> Result<S::Ok, S::Error> {
            use serde::ser::SerializeStruct;
            let media_value = &self.image.media;
            let fill_type_value = &self.fill_type;
            let title_value = &self.image.title;
            let mut fields = output.serialize_struct("PagePicture", 3)?;
            fields.serialize_field("media", media_value)?;
            fields.serialize_field("fill_type", fill_type_value)?;
            fields.serialize_field("title", title_value)?;
            fields.end()
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Watermark {
    pub typography: WatermarkText,
    pub ink: WatermarkInk,
    pub placement: WatermarkPlacement,
}

/// Rotation preset and explicit frame dimensions.
#[derive(Clone, Debug, PartialEq, Copy, Default)]
pub struct WatermarkPlacement {
    pub diagonal: bool,
    pub size: Option<[f32; 2]>,
}

impl From<(bool, Option<[f32; 2]>)> for WatermarkPlacement {
    fn from((diagonal, size): (bool, Option<[f32; 2]>)) -> Self {
        Self { diagonal, size }
    }
}

/// Watermark color and opacity preset.
#[derive(Clone, Debug, PartialEq, Copy)]
pub struct WatermarkInk {
    pub color: Rgb,
    pub semitransparent: bool,
}

impl From<(Rgb, bool)> for WatermarkInk {
    fn from((color, semitransparent): (Rgb, bool)) -> Self {
        Self { color, semitransparent }
    }
}

/// Watermark message and the family used to shape it.
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct WatermarkText {
    pub text: String,
    pub font: String,
}

impl From<(String, String)> for WatermarkText {
    fn from((text, font): (String, String)) -> Self {
        Self { text, font }
    }
}

mod watermark_wire {
    use super::*;

    #[derive(serde::Deserialize)]
    #[serde(rename = "Watermark", default)]
    struct Input {
        #[serde(rename = "text")]
        text: String,
        #[serde(rename = "font")]
        font: String,
        #[serde(rename = "color")]
        color: Rgb,
        #[serde(rename = "diagonal")]
        diagonal: bool,
        #[serde(rename = "semitransparent")]
        semitransparent: bool,
        #[serde(rename = "size")]
        size: Option<[f32; 2]>,
    }

    impl Default for Input {
        fn default() -> Self {
            let value = Watermark::default();
            Self {
                text: value.typography.text,
                font: value.typography.font,
                color: value.ink.color,
                diagonal: value.placement.diagonal,
                semitransparent: value.ink.semitransparent,
                size: value.placement.size,
            }
        }
    }

    impl<'de> serde::Deserialize<'de> for Watermark {
        fn deserialize<D: serde::Deserializer<'de>>(input: D) -> Result<Self, D::Error> {
            let record = Input::deserialize(input)?;
            Ok(Watermark {
                typography: From::from((record.text, record.font)),
                ink: From::from((record.color, record.semitransparent)),
                placement: From::from((record.diagonal, record.size)),
            })
        }
    }

    impl serde::Serialize for Watermark {
        fn serialize<S: serde::Serializer>(&self, output: S) -> Result<S::Ok, S::Error> {
            use serde::ser::SerializeStruct;
            let text_value = &self.typography.text;
            let font_value = &self.typography.font;
            let color_value = &self.ink.color;
            let diagonal_value = &self.placement.diagonal;
            let semitransparent_value = &self.ink.semitransparent;
            let size_value = &self.placement.size;
            let mut fields = output.serialize_struct("Watermark", 5 + usize::from(!Option::is_none(size_value)))?;
            fields.serialize_field("text", text_value)?;
            fields.serialize_field("font", font_value)?;
            fields.serialize_field("color", color_value)?;
            fields.serialize_field("diagonal", diagonal_value)?;
            fields.serialize_field("semitransparent", semitransparent_value)?;
            if !Option::is_none(size_value) {
                fields.serialize_field("size", size_value)?;
            } else {
                fields.skip_field("size")?;
            }
            fields.end()
        }
    }
}

impl Default for Watermark {
    fn default() -> Self {
        Self {
            typography: From::from((String::from("DRAFT"), String::from(styles::BODY_FONT))),
            ink: From::from((Rgb(192, 192, 192), true)),
            placement: From::from((true, None)),
        }
    }
}

impl Watermark {
    pub fn frame(&self, page_w: f32, page_h: f32) -> [f32; 2] {
        const PAGE_MAX: f32 = 4000.0;
        if let Some(size) = self.placement.size
            && size.iter().all(|&v| v.is_finite() && v > 0.0)
        {
            return size.map(|points| points.min(PAGE_MAX));
        }

        let page_extent = |v: f32| if v.is_finite() { v.clamp(72.0, PAGE_MAX) } else { 72.0 };
        let w = page_extent(page_w);
        let projected = if self.placement.diagonal {
            let h = page_extent(page_h);
            (w * w + h * h).sqrt()
        } else {
            w
        };
        let width = (projected / 2.0).min(PAGE_MAX / 2.0);
        // A fixed upper bound also limits the cost of sizing extremely long watermarks.
        let letters = self.typography.text.chars().take(200).count().max(1);
        let height = width / (0.55 * letters as f32);
        [width, height.clamp(12.0, 400.0)]
    }
}

// The default attached to a field applies both to newly created documents and
// when reading snapshots that predate the field. Keep them together so adding
// a setting cannot change just one of those paths.
macro_rules! document_settings {
    ($($(#[$meta:meta])* $name:ident : $ty:ty = $initial:expr),+ $(,)?) => {
        #[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
        #[serde(default, rename_all = "camelCase")]
        pub struct Settings {
            $($(#[$meta])* pub $name: $ty,)+
        }

        impl Default for Settings {
            fn default() -> Self {
                Self { $($name: $initial,)+ }
            }
        }
    }
}

document_settings! {
    track_changes: bool = false,
    /// A tracked move can be represented with its linked source and destination.
    track_moves: bool = true,
    default_tab: f32 = 36.0,
    even_odd_headers: bool = false,
    mirror_margins: bool = false,
    gutter_at_top: bool = false,
    auto_hyphenation: bool = false,
    hyphenation_zone: f32 = DEFAULT_HYPHENATION_ZONE,
    hyphenate_caps: bool = true,
    /// Zero permits any number of successive hyphenated lines.
    consecutive_hyphen_limit: u32 = 0,
    page_color: Option<Rgb> = None,
    page_picture: Option<PagePicture> = None,
    watermark: Option<Watermark> = None,
    major_font: String = String::from(styles::HEADING_FONT),
    minor_font: String = String::from(styles::BODY_FONT),
    #[serde(skip_serializing_if = "Option::is_none")]
    theme_ea_script: Option<String> = None,
    theme_colors: Vec<Rgb> = Vec::from(THEME_COLORS),
    /// Stable theme identifier used by the editor's design command.
    theme_name: String = String::from("Skaf Docs"),
    footnote_format: section::NumFormat = section::NumFormat::Decimal,
    endnote_format: section::NumFormat = section::NumFormat::LowerRoman,
    #[serde(skip_serializing_if = "section::NoteProps::is_empty")]
    footnote_pr: section::NoteProps = Default::default(),
    #[serde(skip_serializing_if = "section::NoteProps::is_empty")]
    endnote_pr: section::NoteProps = Default::default(),
    protection: Option<String> = None,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    protect_formatting: bool = false,
    /// The ordered name/value pairs carried in the original protection record.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    protect_hash: Vec<(String, String)> = Vec::new(),
    /// An explicit null selects legacy rules. A missing snapshot key uses the constructor default.
    compat_mode: Option<u32> = Some(COMPAT_MODE_CURRENT),
    #[serde(skip_serializing_if = "Vec::is_empty")]
    roman_fonts: Vec<String> = Vec::new(),
    #[serde(skip_serializing_if = "Vec::is_empty")]
    modern_fonts: Vec<String> = Vec::new(),
    #[serde(skip_serializing_if = "Vec::is_empty")]
    font_alt_names: Vec<(String,String)> = Vec::new(),
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    sum_paragraph_spacing: bool = false,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    do_not_expand_shift_return: bool = false,
    allow_space_of_same_style_in_table: bool = false,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    do_not_suppress_indentation: bool = false,
    grid_h: f32 = DEFAULT_GRID,
    grid_v: f32 = DEFAULT_GRID,
    #[serde(skip_serializing_if = "Option::is_none")]
    math: Option<math::MathProps> = None,
    #[serde(skip_serializing_if = "Option::is_none")]
    bib_style: Option<String> = None,
    #[serde(skip_serializing_if = "Option::is_none")]
    attached_template: Option<String> = None,
    link_styles: bool = false,
    #[serde(skip_serializing_if = "Option::is_none")]
    zoom: Option<Zoom> = None,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    remove_personal_info: bool = false,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    remove_date_time: bool = false,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    hide_spelling_errors: bool = false,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    hide_grammar_errors: bool = false,
    #[serde(skip_serializing_if = "Option::is_none")]
    odf: Option<OdfLayout> = None,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    adjust_line_height_in_table: bool = false,
}

impl Settings {
    /// Resolve the compatibility rules applied during layout and editing.
    pub fn effective_compat_mode(&self) -> u32 {
        self.compat_mode.unwrap_or(LEGACY_COMPAT_MODE)
    }
}

#[cfg(test)]
mod settings_contract {
    use super::*;

    #[test]
    fn null_and_absent_compatibility_modes_have_different_meanings() {
        let defaults: Settings = serde_json::from_str("{}").unwrap();
        assert_eq!(defaults.effective_compat_mode(), COMPAT_MODE_CURRENT);
        let explicit: Settings = serde_json::from_str(r#"{"compatMode":null,"removeDateTime":true}"#).unwrap();
        assert_eq!(explicit.effective_compat_mode(), LEGACY_COMPAT_MODE);
        let json = serde_json::to_value(explicit).unwrap();
        assert!(json.get("compatMode").unwrap().is_null());
        assert_eq!(json["removeDateTime"], true);
        assert!(json.get("removePersonalInfo").is_none());
    }

    #[test]
    fn watermark_frames_validate_both_axes_before_using_an_explicit_size() {
        let mut mark = {
            let mut mark = Watermark::default();
            mark.placement.size = Some([0.3, 9000.0]);
            mark.placement.diagonal = false;
            mark
        };
        assert_eq!(mark.frame(f32::NAN, f32::INFINITY), [0.3, 4000.0]);
        mark.placement.size = Some([200.0, f32::NEG_INFINITY]);
        mark.typography.text = "語".repeat(202);
        assert_eq!(mark.frame(144.0, 900.0), [72.0, 12.0]);
        mark.typography.text.clear();
        assert_eq!(mark.frame(-100.0, 900.0), [36.0, 36.0 / 0.55]);
    }

    #[test]
    fn bibliography_readers_preserve_the_optional_translator_when_supported() {
        let source: Source = serde_json::from_str(r#"{"translator":"N. Example","tag":"b-12"}"#).unwrap();
        let value = serde_json::to_value(source).unwrap();
        assert_eq!(value["tag"], "b-12");
        assert_eq!(value.get("translator").and_then(|v| v.as_str()), cfg!(feature = "reader-schema").then_some("N. Example"));
        assert!(serde_json::to_value(Source::default()).unwrap().get("translator").is_none());
    }
}
