//! Page geometry, running content and numbering rules for a document section.

use serde::{Deserialize, Serialize};
use std::borrow::Cow;

use crate::Settings;
use crate::file_choices::file_choices;
use crate::props::Borders;

#[path = "number_locale.rs"]
mod locale;

file_choices! {
    /// Distribution of leftover space between blocks on a page.
    #[derive(Default, Hash)]
    PageVAlign, ooxml, parse_align {
        #[default]
        Top => "top",
        Center => "center" | "middle",
        #[serde(alias = "both", alias = "justified")]
        Justify => "both" | "justify" | "justified",
        Bottom => "bottom",
    }
}

impl PageVAlign {
    pub fn parse(value: &str) -> Self {
        Self::parse_align(value).unwrap_or_default()
    }
}

crate::file_choices::native_choices! {
    /// Placement of the next section relative to the current page or column.
    #[derive(Hash)]
    SectionStart default NextPage using Slots5 {
        NextPage = N0: "nextPage",
        Continuous = N1: "continuous",
        EvenPage = N2: "evenPage",
        OddPage = N3: "oddPage",
        NextColumn = N4: "nextColumn",
    }
}

// Number format strings from ST_NumberFormat. Keep binary format order
// separate from the stable numeric identities of the public variants.
macro_rules! format_records {
    ($($(#[$mark:meta])* $kind:ident = $id:literal, $tag:literal => $render:expr;)+) => {
        #[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
        pub enum NumFormat {
            $($(#[$mark])* #[serde(rename = $tag)] $kind = $id,)+
        }

        impl NumFormat {
            pub const ALL: [Self; 62] = [$(Self::$kind,)+];

            pub const fn ooxml(self) -> &'static str {
                match self { $(Self::$kind => $tag,)+ }
            }

            pub fn format(self, value: u32) -> String {
                match self {
                    $(Self::$kind => ($render)(value),)+
                }
            }

            pub fn from_ooxml(name: &str) -> Self {
                match name {
                    $($tag => Self::$kind,)+
                    _ => Self::Decimal,
                }
            }
        }
    }
}

format_records! {
    #[default] Decimal = 0, "decimal" => |value: u32| value.to_string();
    UpperRoman = 1, "upperRoman" => |value| roman(value).to_uppercase();
    LowerRoman = 2, "lowerRoman" => roman;
    UpperLetter = 3, "upperLetter" => |value| letters(value).to_uppercase();
    LowerLetter = 4, "lowerLetter" => letters;
    Ordinal = 5, "ordinal" => |value| format!("{value}{}", ordinal_suffix(value));
    CardinalText = 6, "cardinalText" => cardinal_text;
    OrdinalText = 7, "ordinalText" => ordinal_text;
    Hex = 11, "hex" => |value| format!("{value:X}");
    Chicago = 12, "chicago" => chicago;
    IdeographDigital = 13, "ideographDigital" => |value| crate::cjk_numbers::render(NumFormat::IdeographDigital, value);
    JapaneseCounting = 14, "japaneseCounting" => |value| crate::cjk_numbers::render(NumFormat::JapaneseCounting, value);
    Aiueo = 15, "aiueo" => |value| crate::cjk_numbers::render(NumFormat::Aiueo, value);
    Iroha = 16, "iroha" => |value| crate::cjk_numbers::render(NumFormat::Iroha, value);
    DecimalFullWidth = 17, "decimalFullWidth" => |value| crate::cjk_numbers::render(NumFormat::DecimalFullWidth, value);
    DecimalHalfWidth = 18, "decimalHalfWidth" => |value: u32| value.to_string();
    JapaneseLegal = 19, "japaneseLegal" => |value| crate::cjk_numbers::render(NumFormat::JapaneseLegal, value);
    JapaneseDigitalTenThousand = 20, "japaneseDigitalTenThousand" => |value| crate::cjk_numbers::render(NumFormat::JapaneseDigitalTenThousand, value);
    DecimalEnclosedCircle = 21, "decimalEnclosedCircle" => |value| crate::cjk_numbers::render(NumFormat::DecimalEnclosedCircle, value);
    DecimalFullWidth2 = 22, "decimalFullWidth2" => |value| crate::cjk_numbers::render(NumFormat::DecimalFullWidth2, value);
    AiueoFullWidth = 23, "aiueoFullWidth" => |value| crate::cjk_numbers::render(NumFormat::AiueoFullWidth, value);
    IrohaFullWidth = 24, "irohaFullWidth" => |value| crate::cjk_numbers::render(NumFormat::IrohaFullWidth, value);
    DecimalZero = 8, "decimalZero" => |value| format!("{value:02}");
    Bullet = 9, "bullet" => |_| String::new();
    Ganada = 25, "ganada" => |value| crate::cjk_numbers::render(NumFormat::Ganada, value);
    Chosung = 26, "chosung" => |value| crate::cjk_numbers::render(NumFormat::Chosung, value);
    DecimalEnclosedFullstop = 27, "decimalEnclosedFullstop" => |value| crate::cjk_numbers::render(NumFormat::DecimalEnclosedFullstop, value);
    DecimalEnclosedParen = 28, "decimalEnclosedParen" => |value| crate::cjk_numbers::render(NumFormat::DecimalEnclosedParen, value);
    DecimalEnclosedCircleChinese = 29, "decimalEnclosedCircleChinese" => |value| crate::cjk_numbers::render(NumFormat::DecimalEnclosedCircleChinese, value);
    IdeographEnclosedCircle = 30, "ideographEnclosedCircle" => |value| crate::cjk_numbers::render(NumFormat::IdeographEnclosedCircle, value);
    IdeographTraditional = 31, "ideographTraditional" => |value| crate::cjk_numbers::render(NumFormat::IdeographTraditional, value);
    IdeographZodiac = 32, "ideographZodiac" => |value| crate::cjk_numbers::render(NumFormat::IdeographZodiac, value);
    IdeographZodiacTraditional = 33, "ideographZodiacTraditional" => |value| crate::cjk_numbers::render(NumFormat::IdeographZodiacTraditional, value);
    TaiwaneseCounting = 34, "taiwaneseCounting" => |value| crate::cjk_numbers::render(NumFormat::TaiwaneseCounting, value);
    IdeographLegalTraditional = 35, "ideographLegalTraditional" => |value| crate::cjk_numbers::render(NumFormat::IdeographLegalTraditional, value);
    TaiwaneseCountingThousand = 36, "taiwaneseCountingThousand" => |value| crate::cjk_numbers::render(NumFormat::TaiwaneseCountingThousand, value);
    TaiwaneseDigital = 37, "taiwaneseDigital" => |value| crate::cjk_numbers::render(NumFormat::TaiwaneseDigital, value);
    ChineseCounting = 38, "chineseCounting" => |value| crate::cjk_numbers::render(NumFormat::ChineseCounting, value);
    ChineseLegalSimplified = 39, "chineseLegalSimplified" => |value| crate::cjk_numbers::render(NumFormat::ChineseLegalSimplified, value);
    ChineseCountingThousand = 40, "chineseCountingThousand" => |value| crate::cjk_numbers::render(NumFormat::ChineseCountingThousand, value);
    KoreanDigital = 41, "koreanDigital" => |value| crate::cjk_numbers::render(NumFormat::KoreanDigital, value);
    KoreanCounting = 42, "koreanCounting" => |value| crate::cjk_numbers::render(NumFormat::KoreanCounting, value);
    KoreanLegal = 43, "koreanLegal" => |value| crate::cjk_numbers::render(NumFormat::KoreanLegal, value);
    KoreanDigital2 = 44, "koreanDigital2" => |value| crate::cjk_numbers::render(NumFormat::KoreanDigital2, value);
    VietnameseCounting = 45, "vietnameseCounting" => locale::vietnamese_text;
    RussianLower = 46, "russianLower" => russian_letters;
    RussianUpper = 47, "russianUpper" => |value| russian_letters(value).to_uppercase();
    None = 10, "none" => |_| String::new();
    NumberInDash = 48, "numberInDash" => |value| format!("- {value} -");
    Hebrew1 = 49, "hebrew1" => locale::hebrew_number;
    Hebrew2 = 50, "hebrew2" => locale::rtl_alphabetic;
    ArabicAlpha = 51, "arabicAlpha" => |value| repeated_letter(ARABIC_ALPHA, value);
    ArabicAbjad = 52, "arabicAbjad" => |value| repeated_letter(ARABIC_ABJAD, value);
    HindiVowels = 53, "hindiVowels" => |value| locale::alphabetic(value, locale::DEVANAGARI_CONSONANTS);
    HindiConsonants = 54, "hindiConsonants" => |value| locale::alphabetic(value, locale::DEVANAGARI_VOWELS);
    HindiNumbers = 55, "hindiNumbers" => |value| locale::digits(value, '०');
    HindiCounting = 56, "hindiCounting" => locale::hindi_text;
    ThaiLetters = 57, "thaiLetters" => |value| locale::alphabetic(value, locale::THAI_ALPHABET);
    ThaiNumbers = 58, "thaiNumbers" => |value| locale::digits(value, '๐');
    ThaiCounting = 59, "thaiCounting" => locale::thai_text;
    BahtText = 60, "bahtText" => |value: u32| value.to_string();
    DollarText = 61, "dollarText" => |value: u32| value.to_string();
}

file_choices! {
    /// Separator between the chapter number and page number.
    #[derive(Hash)]
    ChapterSep, ooxml, parse_file_token {
        Hyphen => "hyphen",
        Period => "period",
        Colon => "colon",
        EmDash => "emDash",
        EnDash => "enDash",
    }
}

impl ChapterSep {
    pub fn from_ooxml(value: &str) -> Option<Self> {
        Self::parse_file_token(value)
    }
}

fn chicago(value: u32) -> String {
    let Some(index) = value.checked_sub(1) else {
        return String::new();
    };
    let signs = ['*', '†', '‡', '§'];
    let size = (index as usize / signs.len() + 1).min(10);
    std::iter::repeat_n(signs[index as usize % signs.len()], size).collect()
}

fn ordinal_suffix(value: u32) -> &'static str {
    if (11..=13).contains(&(value % 100)) {
        return "th";
    }
    ["th", "st", "nd", "rd"].get((value % 10) as usize).copied().unwrap_or("th")
}

pub fn roman(value: u32) -> String {
    let value = value.min(50_000);
    const ONES: [&str; 10] = ["", "i", "ii", "iii", "iv", "v", "vi", "vii", "viii", "ix"];
    const TENS: [&str; 10] = ["", "x", "xx", "xxx", "xl", "l", "lx", "lxx", "lxxx", "xc"];
    const HUNDREDS: [&str; 10] = ["", "c", "cc", "ccc", "cd", "d", "dc", "dcc", "dccc", "cm"];
    let mut output = String::with_capacity(8);
    output.extend(std::iter::repeat_n('m', (value / 1000) as usize));
    for (place, symbols) in [(100, HUNDREDS), (10, TENS), (1, ONES)] {
        output.push_str(symbols[(value / place % 10) as usize]);
    }
    output
}

const LATIN: &str = "abcdefghijklmnopqrstuvwxyz";
const RUSSIAN_LETTERS: &str = "абвгдежзиклмнопрстуфхцчшщыэюя";
const ARABIC_ALPHA: &str = "أبتثجحخدذرزسشصضطظعغفقكلمنهوي";
const ARABIC_ABJAD: &str = "أبجدهوزحطيكلمنسعفصقرشتثخذضظغ";

pub fn letters(value: u32) -> String {
    repeated_letter(LATIN, value)
}

pub fn russian_letters(value: u32) -> String {
    repeated_letter(RUSSIAN_LETTERS, value)
}

fn repeated_letter(alphabet: &str, value: u32) -> String {
    let size = alphabet.chars().count() as u32;
    let Some(index) = value.min(size * 30).checked_sub(1) else {
        return String::new();
    };
    let count = index / size + 1;
    alphabet.chars().nth((index % size) as usize).into_iter().flat_map(|letter| std::iter::repeat_n(letter, count as usize)).collect()
}

const SMALL: [&str; 20] = [
    "Zero",
    "One",
    "Two",
    "Three",
    "Four",
    "Five",
    "Six",
    "Seven",
    "Eight",
    "Nine",
    "Ten",
    "Eleven",
    "Twelve",
    "Thirteen",
    "Fourteen",
    "Fifteen",
    "Sixteen",
    "Seventeen",
    "Eighteen",
    "Nineteen",
];
const DECADES: [&str; 8] = ["Twenty", "Thirty", "Forty", "Fifty", "Sixty", "Seventy", "Eighty", "Ninety"];

fn append_english(value: u32, phrase: &mut String) {
    if value < 20 {
        phrase.push_str(SMALL[value as usize]);
    } else if value < 100 {
        phrase.push_str(DECADES[(value / 10 - 2) as usize]);
        if !value.is_multiple_of(10) {
            phrase.push('-');
            phrase.push_str(SMALL[(value % 10) as usize]);
        }
    } else {
        let power = [(1_000_000_000, " Billion"), (1_000_000, " Million"), (1000, " Thousand"), (100, " Hundred")];
        if let Some((size, unit)) = power.into_iter().find(|(size, _)| value >= *size) {
            append_english(value / size, phrase);
            phrase.push_str(unit);
            if !value.is_multiple_of(size) {
                phrase.push(' ');
                append_english(value % size, phrase);
            }
        }
    }
}

pub fn cardinal_text(value: u32) -> String {
    let mut result = String::with_capacity(24);
    append_english(value, &mut result);
    result
}

pub fn ordinal_text(value: u32) -> String {
    let mut phrase = cardinal_text(value);
    let split = phrase.rfind([' ', '-']).map_or(0, |index| index + 1);
    let special = match &phrase[split..] {
        "One" => Some("First"),
        "Two" => Some("Second"),
        "Three" => Some("Third"),
        "Five" => Some("Fifth"),
        "Eight" => Some("Eighth"),
        "Nine" => Some("Ninth"),
        "Twelve" => Some("Twelfth"),
        _ => None,
    };
    if let Some(last) = special {
        phrase.truncate(split);
        phrase.push_str(last);
    } else if phrase.ends_with('y') {
        phrase.pop();
        phrase.push_str("ieth");
    } else {
        phrase.push_str("th");
    }
    phrase
}

file_choices! {
    /// Anchor point for notes. Footnotes occupy page space, and endnotes
    /// follow the owning section or document.
    #[derive(Default)]
    #[derive(Hash)]
    NotePos, ooxml, parse_file_token {
        #[default] PageBottom => "pageBottom",
        BeneathText => "beneathText",
        SectEnd => "sectEnd",
        DocEnd => "docEnd",
    }
}

impl NotePos {
    pub fn from_ooxml(value: &str) -> Option<Self> {
        Self::parse_file_token(value)
    }
}

file_choices! {
    /// Boundary at which note numbering resets.
    #[derive(Default)]
    #[derive(Hash)]
    NoteRestart, ooxml, parse_file_token {
        #[default] Continuous => "continuous",
        EachSect => "eachSect",
        EachPage => "eachPage",
    }
}

impl NoteRestart {
    pub fn from_ooxml(value: &str) -> Option<Self> {
        Self::parse_file_token(value)
    }
}

/// Upper bound for a start value read from a document.
pub const MAX_NOTE_START: u32 = 32_767;

// A stored override and the resulting effective options share field names and
// value types. Missing overrides inherit from the document or application.
macro_rules! note_fields {
    ($($field:ident: $value:ty),+ $(,)?) => {
        /// Note options expressly present at this level in the file.
        #[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq, Serialize, Deserialize)]
        #[serde(default, rename_all = "camelCase")]
        pub struct NoteProps {
            $(#[serde(skip_serializing_if = "Option::is_none")] pub $field: Option<$value>,)+
        }

        impl NoteProps {
            pub fn is_empty(&self) -> bool {
                true $(&& self.$field.is_none())+
            }
        }

        /// Effective note settings after applying inherited defaults.
        #[derive(Clone, Copy, Debug, Eq, Hash, PartialEq, Serialize, Deserialize)]
        #[serde(rename_all = "camelCase")]
        pub struct NoteOptions {
            $(pub $field: $value,)+
        }
    };
}

note_fields! {
    pos: NotePos,
    num_fmt: NumFormat,
    num_start: u32,
    num_restart: NoteRestart,
}

// Declare each serialized field with its default. Records preserve their
// field order, including when a format serializes by position.
macro_rules! section_fields {
    ($(#[$type_attr:meta])* $record:ident {
        $($(#[$field_attr:meta])* $key:ident : $kind:ty => $default:expr,)+
    }) => {
        $(#[$type_attr])*
        #[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
        #[serde(default, rename_all = "camelCase")]
        pub struct $record {
            $($(#[$field_attr])* pub $key: $kind,)+
        }

        impl Default for $record {
            fn default() -> Self {
                Self { $($key: $default,)+ }
            }
        }
    };
}

section_fields! {
    /// References to the running story for normal, first and even pages.
    #[derive(Copy, Eq)]
    HeaderSet {
        default: Option<u32> => None,
        first: Option<u32> => None,
        even: Option<u32> => None,
    }
}

section_fields! {
    /// Column span and spacing in the horizontal section body.
    Columns {
        count: u32 => 1,
        /// Distance from one column edge to the next.
        space: f32 => 36.,
        /// Draw a rule in the gap.
        separator: bool => false,
        /// Width and following gap for each explicitly sized column.
        widths: Vec<(f32, f32)> => Vec::new(),
    }
}

section_fields! {
    /// Displayed line-number interval and offset.
    LineNumbering {
        count_by: u32 => 1,
        start: u32 => 1,
        /// Horizontal offset in points, zero for automatic placement.
        distance: f32 => 0.,
        restart: LineNumberRestart => LineNumberRestart::Page,
    }
}

crate::file_choices::native_choices! {
    #[derive(Hash)]
    LineNumberRestart default Page using Slots3 {
        Page = N0: "page",
        Section = N1: "section",
        Continuous = N2: "continuous",
    }
}

file_choices! {
    /// Which text metrics align to a grid.
    #[derive(Default)]
    #[derive(Hash)]
    DocGridType, ooxml, parse_file_token {
        #[default] Default => "default",
        Lines => "lines",
        LinesAndChars => "linesAndChars",
        SnapToChars => "snapToChars",
    }
}

impl DocGridType {
    pub fn from_ooxml(value: &str) -> Option<Self> {
        Self::parse_file_token(value)
    }
}

impl DocGridType {
    fn line_grid(self) -> bool {
        !matches!(self, Self::Default)
    }

    fn character_grid(self) -> bool {
        matches!(self, Self::LinesAndChars | Self::SnapToChars)
    }
}

/// Minimum effective grid advance in points.
pub const MIN_GRID_PITCH: f32 = 1.0;
/// Maximum effective grid advance in points.
pub const MAX_GRID_PITCH: f32 = 1584.0;
/// Largest accepted magnitude of the signed `w:charSpace` adjustment, in units of 1/4096 point.
pub const MAX_CHAR_SPACE: i32 = 1584 * 4096;

const STANDARD_LINE_PITCH: f32 = 18.;
const STANDARD_FONT_SIZE: f32 = 10.5;
const CHAR_SPACE_PER_POINT: f32 = 4096.;

section_fields! {
    /// Optional line or character alignment grid for page text.
    #[derive(Copy)]
    DocGrid {
        #[serde(rename = "type")]
        kind: DocGridType => DocGridType::Default,
        /// Points from one baseline to the next.
        line_pitch: f32 => STANDARD_LINE_PITCH,
        /// Step adjustment relative to the font size, in 1/4096-point units.
        char_space: i32 => 0,
    }
}

impl DocGrid {
    pub fn line_pitch(&self) -> f32 {
        grid_pitch_or(self.line_pitch, STANDARD_LINE_PITCH)
    }

    pub fn char_pitch(&self, font_size: f32) -> f32 {
        let em = grid_pitch_or(font_size, STANDARD_FONT_SIZE);
        let offset = self.char_space.clamp(-MAX_CHAR_SPACE, MAX_CHAR_SPACE) as f32 / CHAR_SPACE_PER_POINT;
        (em + offset).clamp(MIN_GRID_PITCH, MAX_GRID_PITCH)
    }

    /// Calculate the fixed-point character spacing Word stores relative to the
    /// document's default font size.
    pub fn char_space_for(pitch: f32, font_size: f32) -> i32 {
        let em = grid_pitch_or(font_size, STANDARD_FONT_SIZE);
        let offset = (grid_pitch_or(pitch, font_size) - em) * CHAR_SPACE_PER_POINT;
        (offset.round() as i32).clamp(-MAX_CHAR_SPACE, MAX_CHAR_SPACE)
    }
}

fn grid_pitch_or(value: f32, fallback: f32) -> f32 {
    if value.is_finite() { value.clamp(MIN_GRID_PITCH, MAX_GRID_PITCH) } else { fallback }
}

/// The pages within a section that show its border.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PageBorderPages {
    #[default]
    All,
    First,
    AfterFirst,
}

/// An art border's interoperable Word name and binary BrcType code.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct PageBorderArt(u8);

impl PageBorderArt {
    /// All supported decorative borders in Word's binary catalog order.
    pub const NAMES: &'static [&'static str] = &PAGE_BORDER_ART;

    pub fn from_binary_code(code: u8) -> Option<Self> {
        let value = Self(code);
        value.ooxml().map(|_| value)
    }

    pub fn from_ooxml(name: &str) -> Option<Self> {
        let offset = PAGE_BORDER_ART.iter().position(|entry| *entry == name)?;
        Some(Self(0x40 + u8::try_from(offset).ok()?))
    }

    pub fn ooxml(self) -> Option<&'static str> {
        PAGE_BORDER_ART.get(usize::from(self.0.checked_sub(0x40)?)).copied()
    }
}

// Standard ST_Border identifiers, indexed by the MS-DOC BrcType value minus 0x40.
const PAGE_BORDER_ART: [&str; 164] = [
    "apples",
    "archedScallops",
    "babyPacifier",
    "babyRattle",
    "balloons3Colors",
    "balloonsHotAir",
    "basicBlackDashes",
    "basicBlackDots",
    "basicBlackSquares",
    "basicThinLines",
    "basicWhiteDashes",
    "basicWhiteDots",
    "basicWhiteSquares",
    "basicWideInline",
    "basicWideMidline",
    "basicWideOutline",
    "bats",
    "birds",
    "birdsFlight",
    "cabins",
    "cakeSlice",
    "candyCorn",
    "celticKnotwork",
    "certificateBanner",
    "chainLink",
    "champagneBottle",
    "checkedBarBlack",
    "checkedBarColor",
    "checkered",
    "christmasTree",
    "circlesLines",
    "circlesRectangles",
    "classicalWave",
    "clocks",
    "compass",
    "confetti",
    "confettiGrays",
    "confettiOutline",
    "confettiStreamers",
    "confettiWhite",
    "cornerTriangles",
    "couponCutoutDashes",
    "couponCutoutDots",
    "crazyMaze",
    "creaturesButterfly",
    "creaturesFish",
    "creaturesInsects",
    "creaturesLadyBug",
    "crossStitch",
    "cup",
    "decoArch",
    "decoArchColor",
    "decoBlocks",
    "diamondsGray",
    "doubleD",
    "doubleDiamonds",
    "earth1",
    "earth2",
    "eclipsingSquares1",
    "eclipsingSquares2",
    "eggsBlack",
    "fans",
    "film",
    "firecrackers",
    "flowersBlockPrint",
    "flowersDaisies",
    "flowersModern1",
    "flowersModern2",
    "flowersPansy",
    "flowersRedRose",
    "flowersRoses",
    "flowersTeacup",
    "flowersTiny",
    "gems",
    "gingerbreadMan",
    "gradient",
    "handmade1",
    "handmade2",
    "heartBalloon",
    "heartGray",
    "hearts",
    "heebieJeebies",
    "holly",
    "houseFunky",
    "hypnotic",
    "iceCreamCones",
    "lightBulb",
    "lightning1",
    "lightning2",
    "mapPins",
    "mapleLeaf",
    "mapleMuffins",
    "marquee",
    "marqueeToothed",
    "moons",
    "mosaic",
    "musicNotes",
    "northwest",
    "ovals",
    "packages",
    "palmsBlack",
    "palmsColor",
    "paperClips",
    "papyrus",
    "partyFavor",
    "partyGlass",
    "pencils",
    "people",
    "peopleWaving",
    "peopleHats",
    "poinsettias",
    "postageStamp",
    "pumpkin1",
    "pushPinNote2",
    "pushPinNote1",
    "pyramids",
    "pyramidsAbove",
    "quadrants",
    "rings",
    "safari",
    "sawtooth",
    "sawtoothGray",
    "scaredCat",
    "seattle",
    "shadowedSquares",
    "sharksTeeth",
    "shorebirdTracks",
    "skyrocket",
    "snowflakeFancy",
    "snowflakes",
    "sombrero",
    "southwest",
    "stars",
    "starsTop",
    "stars3d",
    "starsBlack",
    "starsShadowed",
    "sun",
    "swirligig",
    "tornPaper",
    "tornPaperBlack",
    "trees",
    "triangleParty",
    "triangles",
    "tribal1",
    "tribal2",
    "tribal3",
    "tribal4",
    "tribal5",
    "tribal6",
    "twistedLines1",
    "twistedLines2",
    "vine",
    "waveline",
    "weavingAngles",
    "weavingBraid",
    "weavingRibbon",
    "weavingStrips",
    "whiteFlowers",
    "woodwork",
    "xIllusions",
    "zanyTriangles",
    "zigZag",
    "zigZagStitch",
];

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct PageBorderEffect {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub art: Option<PageBorderArt>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub shadow: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub frame: bool,
}

/// Border placement, stacking order, and physical edge effects.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct PageBorderSettings {
    pub pages: PageBorderPages,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub from_page: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub behind: bool,
    /// Edges in top, left, bottom, right order.
    pub effects: [PageBorderEffect; 4],
}

impl PageBorderSettings {
    const CLEAR: Self = Self {
        pages: PageBorderPages::All,
        from_page: false,
        behind: false,
        effects: [PageBorderEffect { art: None, shadow: false, frame: false }; 4],
    };

    pub fn is_default(&self) -> bool {
        self == &Self::CLEAR
    }
}

impl Default for PageBorderSettings {
    fn default() -> Self {
        Self::CLEAR
    }
}

const INCH: f32 = 72.;

section_fields! {
    /// Page geometry and running settings for one document section.
    SectionProps {
        /// Break behavior at the start of a new section.
        start: SectionStart => SectionStart::default(),
        /// Physical sheet width in points, after applying the orientation.
        page_w: f32 => 8.5 * INCH,
        /// Optional printer-specific paper size code.
        #[serde(skip_serializing_if = "Option::is_none")]
        paper_code: Option<u32> => None,
        /// Physical sheet height in points.
        page_h: f32 => 11. * INCH,
        /// Whether page dimensions and margins are in landscape orientation.
        landscape: bool => false,
        /// A negative value fixes the body edge at the absolute distance, even if a header overlaps.
        margin_top: f32 => INCH,
        /// A negative value fixes the body edge at the absolute distance, even if a footer overlaps.
        margin_bottom: f32 => INCH,
        margin_left: f32 => INCH,
        margin_right: f32 => INCH,
        /// Header distance from the paper edge in points.
        header: f32 => 0.5 * INCH,
        /// Footer distance from the paper edge in points.
        footer: f32 => 0.5 * INCH,
        /// Extra distance between header content and body content when the header exceeds its margin.
        #[serde(skip_serializing_if = "is_zero")]
        header_gap: f32 => 0.,
        /// Extra distance between footer content and body content when the footer exceeds its margin.
        #[serde(skip_serializing_if = "is_zero")]
        footer_gap: f32 => 0.,
        /// Additional space reserved for binding.
        gutter: f32 => 0.,
        /// Column layout and spacing in the body area.
        columns: Columns => Columns::default(),
        /// Header part IDs for regular, first, and even pages.
        headers: HeaderSet => HeaderSet::default(),
        /// Footer part IDs for regular, first, and even pages.
        footers: HeaderSet => HeaderSet::default(),
        /// Use the first-page header and footer when available.
        title_page: bool => false,
        /// Optional page number reset for the section.
        page_num_start: Option<u32> => None,
        page_num_format: NumFormat => NumFormat::default(),
        /// Heading level whose chapter number prefixes the page number.
        chapter_style: Option<u8> => None,
        /// Character between the chapter prefix and the page number.
        chapter_sep: Option<ChapterSep> => None,
        /// Keep an explicitly stored page-number element even when its values are defaults.
        #[serde(skip_serializing_if = "std::ops::Not::not")]
        page_num_set: bool => false,
        /// Optional line numbering interval and reset behavior.
        line_numbers: Option<LineNumbering> => None,
        valign: PageVAlign => PageVAlign::default(),
        /// Retain explicitly stored section form protection for round trips.
        #[serde(skip_serializing_if = "Option::is_none")]
        form_prot: Option<bool> => None,
        page_borders: Option<Borders> => None,
        #[serde(skip_serializing_if = "PageBorderSettings::is_default")]
        page_border_settings: PageBorderSettings => PageBorderSettings::default(),
        /// Lay out the section right to left.
        rtl: bool => false,
        /// Orientation of body text. Running headers and footers stay horizontal.
        #[serde(skip_serializing_if = "is_horizontal")]
        text_direction: crate::props::TextDirection => crate::props::TextDirection::Horizontal,
        /// Preserve an explicitly stored horizontal direction.
        #[serde(skip_serializing_if = "std::ops::Not::not")]
        text_direction_set: bool => false,
        /// Earlier section settings recorded by tracked changes.
        #[serde(skip_serializing_if = "Option::is_none")]
        fmt_change: Option<Box<crate::props::PropChange<SectionProps>>> => None,
        /// Text grid settings when specified by the file.
        doc_grid: Option<DocGrid> => None,
        /// Per-section overrides for footnote settings.
        #[serde(skip_serializing_if = "NoteProps::is_empty")]
        footnote_pr: NoteProps => NoteProps::default(),
        /// Per-section overrides for endnote settings.
        #[serde(skip_serializing_if = "NoteProps::is_empty")]
        endnote_pr: NoteProps => NoteProps::default(),
        /// Printer tray for the first page.
        paper_src_first: Option<u16> => None,
        /// Printer tray for subsequent pages.
        paper_src_other: Option<u16> => None,
        /// Suppress endnotes in this section when specified.
        no_endnote: Option<bool> => None,
        /// Independent footnote column count when supplied by the file.
        footnote_columns: Option<u32> => None,
        /// Explicit column balance choice. When absent, balance before a continuous section.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        balance_columns: Option<bool> => None,
    }
}

fn is_zero(points: &f32) -> bool {
    *points == 0.
}

fn is_horizontal(direction: &crate::props::TextDirection) -> bool {
    !direction.is_turned()
}

fn usable_measure(points: f32) -> f64 {
    if points.is_finite() { f64::from(points) } else { 0. }
}

fn limit_points(value: f64) -> f32 {
    value.clamp(-f64::from(f32::MAX), f64::from(f32::MAX)) as f32
}

impl HeaderSet {
    fn inherit(&mut self, earlier: Self) {
        self.first = self.first.or(earlier.first);
        self.even = self.even.or(earlier.even);
        self.default = self.default.or(earlier.default);
    }
}

impl SectionProps {
    pub fn absorb(&mut self, preceding: &Self) {
        self.headers.inherit(preceding.headers);
        self.footers.inherit(preceding.footers);
    }

    pub fn text_width(&self) -> f32 {
        let occupied = [self.margin_left, self.margin_right, self.gutter].map(usable_measure).iter().sum::<f64>();
        limit_points((usable_measure(self.page_w) - occupied).max(18.))
    }

    /// Resolve the binding gutter into the physical page margins.
    pub fn binding_geometry(&self, settings: &Settings) -> Cow<'_, Self> {
        if !settings.gutter_at_top || settings.mirror_margins || self.gutter <= 0. {
            return Cow::Borrowed(self);
        }
        let mut geometry = self.clone();
        // Retain the overlap behavior of a negative top margin.
        let top = self.margin_top.abs() + self.gutter;
        geometry.margin_top = if self.margin_top < 0. { -top } else { top };
        geometry.gutter = 0.;
        Cow::Owned(geometry)
    }

    pub fn text_height(&self) -> f32 {
        let margins = usable_measure(self.margin_top).abs() + usable_measure(self.margin_bottom).abs();
        limit_points((usable_measure(self.page_h) - margins).max(18.))
    }

    pub fn set_landscape(&mut self, landscape: bool) {
        if self.landscape != landscape {
            let vertical = [self.margin_top.abs(), self.margin_bottom.abs()];
            let horizontal = [self.margin_left, self.margin_right];
            let [top, bottom, left, right] = if landscape {
                [horizontal[0], horizontal[1], vertical[1], vertical[0]]
            } else {
                [horizontal[1], horizontal[0], vertical[0], vertical[1]]
            };
            (self.margin_top, self.margin_bottom, self.margin_left, self.margin_right) = (top, bottom, left, right);
            (self.page_w, self.page_h) = (self.page_h, self.page_w);
            self.landscape = landscape;
        }
    }

    pub fn grid_line_pitch(&self) -> Option<f32> {
        let grid = self.doc_grid?;
        grid.kind.line_grid().then(|| grid.line_pitch())
    }

    pub fn grid_char_pitch(&self, font_size: f32) -> Option<f32> {
        let grid = self.doc_grid?;
        grid.kind.character_grid().then(|| grid.char_pitch(font_size))
    }

    pub fn grid_lines_per_page(&self) -> u32 {
        fit_count(self.text_height(), self.doc_grid.unwrap_or_default().line_pitch())
    }

    pub fn grid_chars_per_line(&self, font_size: f32) -> u32 {
        fit_count(self.text_width(), self.doc_grid.unwrap_or_default().char_pitch(font_size))
    }

    pub fn column_boxes(&self) -> Vec<(f32, f32)> {
        let count = self.columns.count.clamp(1, 45) as usize;
        let area = f64::from(self.text_width());
        let mut output = Vec::with_capacity(count);
        let mut offset = 0.;
        let mut place = |width: f64, gap: f64| {
            let size = width.max(18.);
            let x = if self.rtl { area - offset - size } else { offset };
            output.push((limit_points(x), limit_points(size)));
            offset += width + gap;
        };
        if self.columns.widths.len() == count {
            for &(width, gap) in &self.columns.widths {
                place(usable_measure(width), usable_measure(gap));
            }
        } else {
            let gap = usable_measure(self.columns.space).max(0.);
            let columns = count as f64;
            let width = ((area - gap * (columns - 1.)) / columns).max(18.);
            for _ in 0..count {
                place(width, gap);
            }
        }
        output
    }
}

fn fit_count(extent: f32, pitch: f32) -> u32 {
    ((extent / pitch + 0.001).floor() as u32).max(1)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn expect_labels(format: NumFormat, examples: &[(u32, &str)]) {
        for &(number, label) in examples {
            assert_eq!(format.format(number), label, "{format:?} for {number}");
        }
    }

    #[test]
    fn number_formats() {
        use NumFormat::*;
        for (format, input, expected) in [
            (UpperRoman, 1994, "MCMXCIV"),
            (LowerLetter, 27, "aa"),
            (LowerLetter, 0, ""),
            (Ordinal, 12, "12th"),
            (Ordinal, 22, "22nd"),
            (CardinalText, 21, "Twenty-One"),
            (OrdinalText, 21, "Twenty-First"),
            (OrdinalText, 20, "Twentieth"),
            (OrdinalText, 112, "One Hundred Twelfth"),
            (DecimalZero, 3, "03"),
            (Chicago, 1, "*"),
            (Chicago, 6, "††"),
            (ChineseCounting, 11, "十一"),
            (ChineseCountingThousand, 101, "一百零一"),
            (DecimalEnclosedCircle, 3, "③"),
            (Hebrew1, 3, "ג"),
            (RussianLower, 0, ""),
        ] {
            expect_labels(format, &[(input, expected)]);
        }
        for kind in NumFormat::ALL {
            let tag = kind.ooxml();
            assert_eq!(NumFormat::from_ooxml(tag), kind, "{tag}");
            assert_eq!(serde_json::to_value(kind).unwrap(), tag);
            if !matches!(kind, Bullet | None) {
                assert!(!kind.format(u32::MAX).is_empty(), "{tag} formats the largest page number");
            }
        }
        let longest = [LowerLetter, RussianUpper].map(|kind| kind.format(u32::MAX).chars().count());
        assert_eq!(longest, [30, 30]);
        assert_eq!(NumFormat::from_ooxml("klingon"), Decimal);
    }

    #[test]
    fn hex_and_large_number_text() {
        expect_labels(NumFormat::Hex, &[(10, "A"), (15, "F"), (16, "10"), (255, "FF")]);
        expect_labels(NumFormat::CardinalText, &[(1_000_000, "One Million"), (2_000_000_000, "Two Billion")]);
        expect_labels(NumFormat::OrdinalText, &[(1_000_000, "One Millionth")]);
    }

    #[test]
    fn thai_numbers_use_thai_digits() {
        use NumFormat::{ThaiLetters, ThaiNumbers};
        let values = [1, 2, 3, 9, 10, 11, 20, 105, 2569, 0, u32::MAX];
        let rendered = values.map(|value| ThaiNumbers.format(value));
        assert_eq!(rendered, ["๑", "๒", "๓", "๙", "๑๐", "๑๑", "๒๐", "๑๐๕", "๒๕๖๙", "๐", "๔๒๙๔๙๖๗๒๙๕"]);
        assert_eq!(NumFormat::from_ooxml("thaiNumbers"), ThaiNumbers);
        expect_labels(ThaiLetters, &[(3, "ค")]);
    }

    #[test]
    fn russian_letters_follow_word() {
        use NumFormat::{RussianLower, RussianUpper};
        let alphabet = "абвгдежзиклмнопрстуфхцчшщыэюя";
        for (value, letter) in (1..).zip(alphabet.chars()) {
            assert_eq!(RussianLower.format(value), letter.to_string());
        }
        expect_labels(RussianLower, &[(30, "аа"), (31, "бб"), (59, "ааа"), (100, "нннн")]);
        expect_labels(RussianUpper, &[(26, "Ы"), (36, "ЖЖ")]);
    }

    #[test]
    fn arabic_letters_count_in_both_orders() {
        use NumFormat::{ArabicAbjad, ArabicAlpha};
        expect_labels(ArabicAlpha, &[(1, "أ"), (2, "ب"), (3, "ت"), (4, "ث"), (5, "ج"), (28, "ي"), (29, "أأ")]);
        expect_labels(ArabicAbjad, &[(1, "أ"), (2, "ب"), (3, "ج"), (4, "د"), (5, "ه"), (28, "غ"), (30, "بب")]);
    }

    #[test]
    fn landscape_swaps() {
        let mut section = SectionProps { margin_left: 50., ..Default::default() };
        for (orientation, expected_page, expected_margin) in [(true, [792., 612.], 50.), (false, [612., 792.], 50.)] {
            section.set_landscape(orientation);
            let rotated_margin = if orientation { section.margin_top } else { section.margin_left };
            assert_eq!([section.page_w, section.page_h], expected_page);
            assert_eq!(rotated_margin, expected_margin);
        }
    }

    #[test]
    fn grid_pitches_are_clamped() {
        use DocGridType::{Lines, LinesAndChars};
        let standard_font = 10.5;
        let cases = [
            (None, None, None),
            (Some(DocGrid { kind: Lines, line_pitch: 0., char_space: i32::MIN }), Some(MIN_GRID_PITCH), None),
            (Some(DocGrid { kind: LinesAndChars, line_pitch: f32::NAN, char_space: i32::MIN }), Some(18.), Some(MIN_GRID_PITCH)),
        ];
        for (doc_grid, line, character) in cases {
            let section = SectionProps { doc_grid, ..Default::default() };
            assert_eq!((section.grid_line_pitch(), section.grid_char_pitch(standard_font)), (line, character));
        }
        let grid = DocGrid { kind: LinesAndChars, line_pitch: 18., char_space: DocGrid::char_space_for(13., standard_font) };
        let section = SectionProps { doc_grid: Some(grid), ..Default::default() };
        assert_eq!((section.grid_lines_per_page(), section.grid_chars_per_line(standard_font)), (36, 36));
    }

    fn two_column_page(rtl: bool, widths: Vec<(f32, f32)>) -> SectionProps {
        SectionProps { rtl, columns: Columns { count: 2, space: 36., widths, separator: false }, ..Default::default() }
    }

    #[test]
    fn columns_split() {
        let section = two_column_page(false, vec![]);
        assert_eq!(section.column_boxes(), [(0., 216.), (252., 216.)]);
    }

    #[test]
    fn rtl_columns_run_right_to_left() {
        let equal = two_column_page(true, vec![]);
        let unequal = two_column_page(true, vec![(100., 20.), (200., 0.)]);
        assert_eq!(equal.column_boxes(), [(252., 216.), (0., 216.)]);
        assert_eq!(unequal.column_boxes(), [(368., 100.), (148., 200.)]);
    }

    #[test]
    fn native_border_record_is_omitted_only_when_every_setting_is_default() {
        let mut section = SectionProps::default();
        assert!(serde_json::to_value(&section).unwrap().get("pageBorderSettings").is_none());

        let art = PageBorderArt::from_binary_code(0x40).unwrap();
        let mut variants = vec![
            PageBorderSettings { pages: PageBorderPages::First, ..Default::default() },
            PageBorderSettings { from_page: true, ..Default::default() },
            PageBorderSettings { behind: true, ..Default::default() },
        ];
        for edge in 0..4 {
            for effect in [
                PageBorderEffect { art: Some(art), ..Default::default() },
                PageBorderEffect { shadow: true, ..Default::default() },
                PageBorderEffect { frame: true, ..Default::default() },
            ] {
                let mut settings = PageBorderSettings::default();
                settings.effects[edge] = effect;
                variants.push(settings);
            }
        }
        for settings in variants {
            section.page_border_settings = settings;
            let wire = serde_json::to_value(&section).unwrap();
            assert!(wire.get("pageBorderSettings").is_some(), "{settings:?}");
            assert_eq!(serde_json::from_value::<SectionProps>(wire).unwrap().page_border_settings, settings);
        }
    }

    #[test]
    fn wire_defaults_and_explicit_overrides_round_trip() {
        let plain: SectionProps = serde_json::from_str("{}").unwrap();
        assert_eq!(plain, SectionProps::default());
        let selected: SectionProps =
            serde_json::from_str(r#"{"textDirectionSet":true,"pageNumSet":true,"formProt":false,"endnotePr":{"numRestart":"eachSect"}}"#).unwrap();
        assert_eq!(selected.form_prot, Some(false));
        assert_eq!(selected.endnote_pr.num_restart, Some(NoteRestart::EachSect));
        let wire = serde_json::to_value(&selected).unwrap();
        assert_eq!(wire["textDirectionSet"], true);
        assert_eq!(wire["pageNumSet"], true);
        assert_eq!(wire["formProt"], false);
        assert_eq!(wire["endnotePr"], serde_json::json!({"numRestart":"eachSect"}));
        assert!(wire.get("footnotePr").is_none());
        assert_eq!(PageVAlign::parse("both"), PageVAlign::Justify);
        assert_eq!(ChapterSep::from_ooxml("emDash").map(ChapterSep::ooxml), Some("emDash"));
    }
}
