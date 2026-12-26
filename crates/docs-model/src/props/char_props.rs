//! Run formatting. Each absent option inherits its value from the enclosing style.
use super::{Border, BreakClear, LinkHistory, Rgb, Shading, ShadingThemeColor, TextColor};
use crate::wordart::TextEffects;
use serde::{Deserialize, Serialize};
use std::sync::Arc;

pub const DEFAULT_FONT_SIZE: f32 = 11.0;

// Specify the serialized field order once. The East Asian font pair, tracked
// changes and composite drawing effects each need their own inheritance rule.
macro_rules! character_record {
    ($($key:ident: $kind:ty $(=> $rule:ident)?),+ $(,)?) => {
        #[derive(Debug, Default, Clone, PartialEq, Serialize, Deserialize)]
        #[serde(default, rename_all="camelCase")]
        pub struct CharProps {
            $(#[serde(skip_serializing_if="Option::is_none")] pub $key: Option<$kind>,)+
        }
        impl CharProps {
            pub fn is_empty(&self) -> bool {
                $(self.$key.is_none())&&+
            }

            pub fn overlay(&mut self, patch:&Self) {
                self.merge(patch, true);
            }

            #[doc(hidden)]
            pub fn apply_style(&mut self, patch: &Self) {
                self.merge(patch, false);
            }

            #[doc(hidden)]
            pub fn formatting_difference(mut self, before: &Self) -> Self {
                $(if before.$key == self.$key { self.$key = None; })+
                self
            }

            fn merge(&mut self, patch: &Self, changes: bool) {
                if patch.font_ea.is_some() {
                    self.font_ea_theme = patch.font_ea_theme;
                }
                if patch.shading.is_some() || patch.shading_detail.is_some() {
                    self.shading = patch.shading;
                    self.shading_detail.clone_from(&patch.shading_detail);
                }
                $(character_record!(@apply self, patch, changes, $key $($rule)?);)+
            }

            pub fn minus(mut self, base:&Self) -> Self {
                if self.font_ea == base.font_ea && self.font_ea_theme == base.font_ea_theme {
                    self.font_ea = None;
                    self.font_ea_theme = None;
                } else if self.font_ea.is_none() && self.font_ea_theme == base.font_ea_theme {
                    self.font_ea_theme = None;
                }
                if self.shading == base.shading && self.shading_detail == base.shading_detail {
                    self.shading = None;
                    self.shading_detail = None;
                }
                $(character_record!(@subtract self, base, $key $($rule)?);)+
                self
            }
        }
    };
    (@apply $dst:ident, $src:ident, $changes:ident, $key:ident effects) => {
        if let Some(value) = &$src.$key {
            $dst.$key.get_or_insert_with(Default::default).overlay(value);
        }
    };
    (@apply $dst:ident, $src:ident, $changes:ident, $key:ident shading) => {};
    (@apply $dst:ident, $src:ident, $changes:ident, $key:ident history) => {
        if $changes && $src.$key.is_some() { $dst.$key.clone_from(&$src.$key); }
    };
    (@apply $dst:ident, $src:ident, $changes:ident, $key:ident $($rule:ident)?) => {
        if $src.$key.is_some() { $dst.$key.clone_from(&$src.$key); }
    };
    (@subtract $dst:ident, $src:ident, $key:ident $rule:ident) => {};
    (@subtract $dst:ident, $src:ident, $key:ident) => {
        if $dst.$key == $src.$key { $dst.$key = None; }
    };
}

character_record! {
    style: String, font: String, sym_font: String,
    size: f32, bold: bool, italic: bool, underline: Underline, underline_color: Rgb,
    strike: bool, double_strike: bool, color: TextColor, highlight: Highlight,
    shading: Rgb => shading,
    border: Border, vert_align: VertAlign, caps: bool, small_caps: bool,
    hidden: bool, web_hidden: bool, snap_to_grid: bool, spacing: f32,
    scale: f32, position: f32, kern: f32, emphasis: EmphasisMark, ligatures: Ligatures,
    outline: bool, shadow: bool, emboss: bool, engrave: bool,
    text_effects: Box<TextEffects> => effects,
    lang: String, no_proof: bool, rtl: bool, cs: bool, font_cs: String,
    font_ea: String => paired, font_ea_theme: ThemeFont => paired,
    size_cs: f32, bold_cs: bool, italic_cs: bool, lang_bidi: String, lang_ea: String,
    east_asian_layout: EastAsianLayout, link: String, ins: u32, del: u32,
    fmt_change: Box<PropChange<CharProps>> => history,
    font_cs_theme: ThemeFont, font_ascii_theme: ThemeFont, font_hansi_theme: ThemeFont,
    link_location: String, link_tooltip: Arc<str>, link_history: LinkHistory,
    link_target_frame: Arc<String>,
    break_clear: BreakClear,
    smart_tags: Arc<Vec<Arc<SmartTag>>>,
    // Append fields here to keep existing positional editor commands valid.
    shading_detail: Arc<RunShading> => shading, spec_vanish: bool,
    numeral_form: NumeralForm, numeral_spacing: NumeralSpacing, contextual_alternates: bool,
}

/// A run's original shading alongside its resolved foreground and background.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RunShading {
    pub mask: Shading,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub foreground_theme: Option<ShadingThemeColor>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub background_theme: Option<ShadingThemeColor>,
}

/// OpenType numeral variants from the Word run formatting record.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum NumeralForm {
    Default,
    Lining,
    OldStyle,
}

impl NumeralForm {
    pub const fn ooxml(self) -> &'static str {
        match self {
            Self::Default => "default",
            Self::Lining => "lining",
            Self::OldStyle => "oldStyle",
        }
    }

    pub fn from_ooxml(value: &str) -> Option<Self> {
        match value {
            "default" => Some(Self::Default),
            "lining" => Some(Self::Lining),
            "oldStyle" => Some(Self::OldStyle),
            _ => None,
        }
    }
}

/// Font-default, fixed, or variable advances for numeral glyphs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum NumeralSpacing {
    Default,
    Tabular,
    Proportional,
}

impl NumeralSpacing {
    pub const fn ooxml(self) -> &'static str {
        match self {
            Self::Default => "default",
            Self::Tabular => "tabular",
            Self::Proportional => "proportional",
        }
    }

    pub fn from_ooxml(value: &str) -> Option<Self> {
        match value {
            "default" => Some(Self::Default),
            "tabular" => Some(Self::Tabular),
            "proportional" => Some(Self::Proportional),
            _ => None,
        }
    }
}

/// Recognized text metadata from a Word smart tag. Stored as data, never run.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SmartTag {
    pub namespace: Option<String>,
    pub name: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub properties: Vec<SmartTagProperty>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SmartTagProperty {
    pub namespace: Option<String>,
    pub name: String,
    pub value: String,
}

impl CharProps {
    pub fn set_shading(&mut self, color: Option<Rgb>) {
        self.shading = color;
        self.shading_detail = None;
    }

    pub fn overlaid(mut self, updates: &Self) -> Self {
        self.overlay(updates);
        self
    }

    pub fn shown_font(&self) -> Option<&str> {
        match self.sym_font.as_deref() {
            Some(name) if !name.trim().is_empty() => Some(name),
            _ => self.font.as_deref(),
        }
    }

    pub fn without_symbol(self) -> Self {
        Self { sym_font: None, ..self }
    }

    pub fn unlinked(&self) -> Self {
        let mut result = Self { link: None, link_history: None, link_location: None, link_tooltip: None, link_target_frame: None, ..self.clone() };
        if self.link.is_some() && matches!(self.style.as_deref(), Some("Hyperlink")) {
            result.style = None;
        }
        result
    }

    /// Preserve the meaning of symbols, breaks, links and revisions when resetting style.
    pub fn cleared(&self) -> Self {
        Self {
            sym_font: self.sym_font.clone(),
            break_clear: self.break_clear,
            ins: self.ins,
            del: self.del,
            fmt_change: self.fmt_change.clone(),
            link_history: self.link_history,
            link_location: self.link_location.clone(),
            link_tooltip: self.link_tooltip.clone(),
            link_target_frame: self.link_target_frame.clone(),
            link: self.link.clone(),
            smart_tags: self.smart_tags.clone(),
            ..Self::default()
        }
    }

    pub fn formatting(&self) -> Self {
        Self {
            ins: None,
            del: None,
            fmt_change: None,
            link: None,
            link_location: None,
            link_history: None,
            link_tooltip: None,
            link_target_frame: None,
            smart_tags: None,
            ..self.clone()
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct PropChange<T> {
    pub edit: Prior<T>,
}

/// A saved value and its reference into the revision table.
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct Prior<T> {
    pub revision: u32,
    pub previous: T,
}

impl<T> From<(u32, T)> for Prior<T> {
    fn from((revision, previous): (u32, T)) -> Self {
        Self { revision, previous }
    }
}

mod propchange_wire {
    use super::*;

    #[derive(serde::Deserialize)]
    #[serde(rename = "PropChange")]
    struct Input<T> {
        #[serde(rename = "rev")]
        rev: u32,
        #[serde(rename = "old")]
        old: T,
    }

    impl<'de, T: serde::Deserialize<'de>> serde::Deserialize<'de> for PropChange<T> {
        fn deserialize<D: serde::Deserializer<'de>>(input: D) -> Result<Self, D::Error> {
            let record = Input::deserialize(input)?;
            Ok(PropChange { edit: From::from((record.rev, record.old)) })
        }
    }

    impl<T: serde::Serialize> serde::Serialize for PropChange<T> {
        fn serialize<S: serde::Serializer>(&self, output: S) -> Result<S::Ok, S::Error> {
            use serde::ser::SerializeStruct;
            let rev_value = &self.edit.revision;
            let old_value = &self.edit.previous;
            let mut fields = output.serialize_struct("PropChange", 2)?;
            fields.serialize_field("rev", rev_value)?;
            fields.serialize_field("old", old_value)?;
            fields.end()
        }
    }
}
impl<T> PropChange<T> {
    pub fn boxed(rev: u32, old: T) -> Option<Box<Self>> {
        Box::new(Self { edit: From::from((rev, old)) }).into()
    }
}

#[derive(Default, Debug, Clone, PartialEq, Eq)]
pub struct NumChange {
    pub edit: Prior<String>,
}

mod numchange_wire {
    use super::*;

    #[derive(serde::Deserialize)]
    #[serde(rename = "NumChange", default)]
    struct Input {
        #[serde(rename = "rev")]
        rev: u32,
        #[serde(rename = "original")]
        original: String,
    }

    impl Default for Input {
        fn default() -> Self {
            let value = NumChange::default();
            Self { rev: value.edit.revision, original: value.edit.previous }
        }
    }

    impl<'de> serde::Deserialize<'de> for NumChange {
        fn deserialize<D: serde::Deserializer<'de>>(input: D) -> Result<Self, D::Error> {
            let record = Input::deserialize(input)?;
            Ok(NumChange { edit: From::from((record.rev, record.original)) })
        }
    }

    impl serde::Serialize for NumChange {
        fn serialize<S: serde::Serializer>(&self, output: S) -> Result<S::Ok, S::Error> {
            use serde::ser::SerializeStruct;
            let rev_value = &self.edit.revision;
            let original_value = &self.edit.previous;
            let mut fields = output.serialize_struct("NumChange", 2)?;
            fields.serialize_field("rev", rev_value)?;
            fields.serialize_field("original", original_value)?;
            fields.end()
        }
    }
}

#[derive(Default, Debug, Clone, PartialEq, Eq)]
pub struct EastAsianLayout {
    pub id: Option<i32>,
    pub combine_form: CombineForm,
    pub vertical_form: VerticalForm,
}

/// Vertical glyph layout and its optional compression policy.
#[derive(Clone, Debug, PartialEq, Copy, Eq, Default)]
pub struct VerticalForm {
    pub vert: Option<bool>,
    pub vert_compress: Option<bool>,
}

impl From<(Option<bool>, Option<bool>)> for VerticalForm {
    fn from((vert, vert_compress): (Option<bool>, Option<bool>)) -> Self {
        Self { vert, vert_compress }
    }
}

/// Latin text layout within a CJK line.
#[derive(Clone, Debug, PartialEq, Copy, Eq, Default)]
pub struct CombineForm {
    pub combine: Option<bool>,
    pub combine_brackets: Option<CombineBrackets>,
}

impl From<(Option<bool>, Option<CombineBrackets>)> for CombineForm {
    fn from((combine, combine_brackets): (Option<bool>, Option<CombineBrackets>)) -> Self {
        Self { combine, combine_brackets }
    }
}

mod eastasianlayout_wire {
    use super::*;

    #[derive(serde::Deserialize)]
    #[serde(rename = "EastAsianLayout", default)]
    struct Input {
        #[serde(rename = "id")]
        id: Option<i32>,
        #[serde(rename = "combine")]
        combine: Option<bool>,
        #[serde(rename = "combineBrackets")]
        combine_brackets: Option<CombineBrackets>,
        #[serde(rename = "vert")]
        vert: Option<bool>,
        #[serde(rename = "vertCompress")]
        vert_compress: Option<bool>,
    }

    impl Default for Input {
        fn default() -> Self {
            let value = EastAsianLayout::default();
            Self {
                id: value.id,
                combine: value.combine_form.combine,
                combine_brackets: value.combine_form.combine_brackets,
                vert: value.vertical_form.vert,
                vert_compress: value.vertical_form.vert_compress,
            }
        }
    }

    impl<'de> serde::Deserialize<'de> for EastAsianLayout {
        fn deserialize<D: serde::Deserializer<'de>>(input: D) -> Result<Self, D::Error> {
            let record = Input::deserialize(input)?;
            Ok(EastAsianLayout {
                id: record.id,
                combine_form: From::from((record.combine, record.combine_brackets)),
                vertical_form: From::from((record.vert, record.vert_compress)),
            })
        }
    }

    impl serde::Serialize for EastAsianLayout {
        fn serialize<S: serde::Serializer>(&self, output: S) -> Result<S::Ok, S::Error> {
            use serde::ser::SerializeStruct;
            let id_value = &self.id;
            let combine_value = &self.combine_form.combine;
            let combine_brackets_value = &self.combine_form.combine_brackets;
            let vert_value = &self.vertical_form.vert;
            let vert_compress_value = &self.vertical_form.vert_compress;
            let mut fields = output.serialize_struct(
                "EastAsianLayout",
                usize::from(!Option::is_none(id_value))
                    + usize::from(!Option::is_none(combine_value))
                    + usize::from(!Option::is_none(combine_brackets_value))
                    + usize::from(!Option::is_none(vert_value))
                    + usize::from(!Option::is_none(vert_compress_value)),
            )?;
            if !Option::is_none(id_value) {
                fields.serialize_field("id", id_value)?;
            } else {
                fields.skip_field("id")?;
            }
            if !Option::is_none(combine_value) {
                fields.serialize_field("combine", combine_value)?;
            } else {
                fields.skip_field("combine")?;
            }
            if !Option::is_none(combine_brackets_value) {
                fields.serialize_field("combineBrackets", combine_brackets_value)?;
            } else {
                fields.skip_field("combineBrackets")?;
            }
            if !Option::is_none(vert_value) {
                fields.serialize_field("vert", vert_value)?;
            } else {
                fields.skip_field("vert")?;
            }
            if !Option::is_none(vert_compress_value) {
                fields.serialize_field("vertCompress", vert_compress_value)?;
            } else {
                fields.skip_field("vertCompress")?;
            }
            fields.end()
        }
    }
}

#[derive(Default, Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Ligatures {
    #[serde(default)]
    pub standard: bool,
    #[serde(default)]
    pub contextual: bool,
    #[serde(default)]
    pub historical: bool,
    #[serde(default)]
    pub discretional: bool,
}

impl Ligatures {
    // Bit positions correspond to OpenType liga, clig, hlig and dlig.
    const NAMES: [&'static str; 16] = [
        "none",
        "standard",
        "contextual",
        "standardContextual",
        "historical",
        "standardHistorical",
        "contextualHistorical",
        "standardContextualHistorical",
        "discretional",
        "standardDiscretional",
        "contextualDiscretional",
        "standardContextualDiscretional",
        "historicalDiscretional",
        "standardHistoricalDiscretional",
        "contextualHistoricalDiscretional",
        "all",
    ];
    fn decode(mask: usize) -> Self {
        let [standard, contextual, historical, discretional] = [1, 2, 4, 8].map(|bit| mask & bit != 0);
        Self { standard, contextual, historical, discretional }
    }
    pub fn all() -> impl Iterator<Item = Self> {
        (0..Self::NAMES.len()).map(Self::decode)
    }
    pub fn from_ooxml(name: &str) -> Option<Self> {
        if matches!(name, "none" | "all") {
            return Some(Self::decode(if name == "all" { 15 } else { 0 }));
        }
        let mut rest = name;
        let mut mask = 0;
        for (bit, lower, capitalized) in
            [(1, "standard", "Standard"), (2, "contextual", "Contextual"), (4, "historical", "Historical"), (8, "discretional", "Discretional")]
        {
            let token = if mask == 0 { lower } else { capitalized };
            if let Some(tail) = rest.strip_prefix(token) {
                rest = tail;
                mask |= bit;
            }
        }
        (rest.is_empty() && mask > 0 && mask < 15).then(|| Self::decode(mask))
    }
    pub fn ooxml(self) -> String {
        let mask = self.standard as usize + 2 * self.contextual as usize + 4 * self.historical as usize + 8 * self.discretional as usize;
        Self::NAMES[mask].to_owned()
    }
}

crate::file_choices::native_choices! {
    #[derive(Hash)]
    VertAlign default Baseline using Slots3 {
        Baseline = N0: "baseline",
        Superscript = N1: "superscript",
        Subscript = N2: "subscript",
    }
}

macro_rules! tokens {
    ($(#[$derive:meta])* $name:ident, $count:literal, $($(#[$attr:meta])* $value:ident = $label:literal),+ $(,)?) => {
        $(#[$derive])*
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
        #[serde(rename_all="camelCase")]
        pub enum $name { $($(#[$attr])* $value),+ }
        impl $name {
            pub const ALL:[Self;$count]=[$(Self::$value),+];
            pub const fn ooxml(self)->&'static str {match self {$(Self::$value => $label),+}}
            fn lookup(raw:&str)->Option<Self> {match raw {$($label => Some(Self::$value),)+ _=>None}}
        }
    };
}
tokens!(CombineBrackets, 5, None = "none", Round = "round", Square = "square", Angle = "angle", Curly = "curly");
impl CombineBrackets {
    pub fn from_ooxml(name: &str) -> Option<Self> {
        Self::lookup(name)
    }
}
tokens!(
    #[derive(Default)]
    EmphasisMark,
    5,
    #[default]
    None = "none",
    Dot = "dot",
    Comma = "comma",
    Circle = "circle",
    UnderDot = "underDot"
);
impl EmphasisMark {
    pub fn from_ooxml(name: &str) -> Self {
        Self::lookup(name.trim()).unwrap_or_default()
    }
}
tokens!(
    ThemeFont,
    8,
    MajorEastAsia = "majorEastAsia",
    MajorBidi = "majorBidi",
    MajorAscii = "majorAscii",
    MajorHAnsi = "majorHAnsi",
    MinorEastAsia = "minorEastAsia",
    MinorBidi = "minorBidi",
    MinorAscii = "minorAscii",
    MinorHAnsi = "minorHAnsi",
);
impl ThemeFont {
    pub fn parse(raw: &str) -> Option<Self> {
        Self::lookup(raw)
    }
    pub fn as_str(self) -> &'static str {
        self.ooxml()
    }
    pub fn is_major(self) -> bool {
        self.as_str().starts_with("major")
    }
    pub fn is_latin(self) -> bool {
        self.as_str().ends_with("Ascii") || self.as_str().ends_with("HAnsi")
    }
}

crate::file_choices::file_choices! {
    /// Underlines recognized in WordprocessingML, including legacy aliases.
    #[derive(Default, Hash)]
    Underline, ooxml, decode_underline {
        #[default]
        None => "none",
        Single => "single",
        Words => "words",
        Double => "double",
        Thick => "thick",
        Dotted => "dotted" | "dottedHeavy",
        #[serde(alias = "dashHeavy")]
        Dash => "dash" | "dashLong",
        #[serde(rename = "dashedHeavy")]
        DashHeavy => "dashedHeavy" | "dashHeavy" | "dashLongHeavy" | "thickDash",
        DotDash => "dotDash" | "dashDotHeavy",
        DotDotDash => "dotDotDash" | "dashDotDotHeavy",
        Wave => "wave" | "wavyHeavy",
        DoubleWave => "wavyDouble",
    }
}

impl Underline {
    /// Styles offered by the editor. Heavy dashes also round-trip in imported documents.
    pub const ALL: [Self; 11] = [
        Self::None,
        Self::Single,
        Self::Words,
        Self::Double,
        Self::Thick,
        Self::Dotted,
        Self::Dash,
        Self::DotDash,
        Self::DotDotDash,
        Self::Wave,
        Self::DoubleWave,
    ];

    pub fn from_ooxml(raw: &str) -> Self {
        Self::decode_underline(raw).unwrap_or(Self::Single)
    }
}

macro_rules! palette {
    ($($(#[$attr:meta])* $variant:ident: $xml:literal, $caption:literal, $color:expr);+ $(;)?)=>{
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
        #[derive(Default)]
        #[serde(rename_all="camelCase")]
        pub enum Highlight { $($(#[$attr])* $variant),+ }
        impl Highlight {
            pub const ALL:[Self;17]=[$(Self::$variant),+];
            pub fn name(self)->&'static str {match self {$(Self::$variant=>$caption),+}}
            pub fn rgb(self)->Option<Rgb> {match self {$(Self::$variant=>$color),+}}
            pub fn ooxml(self)->&'static str {match self {$(Self::$variant=>$xml),+}}
            pub fn from_ooxml(raw:&str)->Self {match raw {$($xml=>Self::$variant,)+_=>Self::None}}
        }
    }
}
palette! {
    #[default] None: "none","No Color",None;
    Yellow: "yellow","Yellow",Some(Rgb(255,255,0));
    BrightGreen: "green","Bright Green",Some(Rgb(0,255,0));
    Turquoise: "cyan","Turquoise",Some(Rgb(0,255,255));
    Pink: "magenta","Pink",Some(Rgb(255,0,255));
    Blue: "blue","Blue",Some(Rgb(0,0,255));
    Red: "red","Red",Some(Rgb(255,0,0));
    DarkBlue: "darkBlue","Dark Blue",Some(Rgb(0,0,128));
    Teal: "darkCyan","Teal",Some(Rgb(0,128,128));
    Green: "darkGreen","Green",Some(Rgb(0,128,0));
    Violet: "darkMagenta","Violet",Some(Rgb(128,0,128));
    DarkRed: "darkRed","Dark Red",Some(Rgb(128,0,0));
    DarkYellow: "darkYellow","Dark Yellow",Some(Rgb(128,128,0));
    Gray50: "darkGray","Gray-50%",Some(Rgb(128,128,128));
    Gray25: "lightGray","Gray-25%",Some(Rgb(192,192,192));
    Black: "black","Black",Some(Rgb(0,0,0));
    White: "white","White",Some(Rgb(255,255,255));
}
