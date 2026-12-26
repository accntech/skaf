//! Language identifiers for spelling, grammar and hyphenation.

use std::borrow::Cow;
use std::fmt;

/// Ordered independently of pack discovery so adding a dictionary cannot
/// change language selection for existing documents.
#[derive(Default, Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum EnglishRegion {
    #[default]
    Us,
    Britain,
    Australia,
    Canada,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ProofLang {
    English(EnglishRegion),
    Pl,
    Bg,
    Pt,
    It,
    Hr,
    Tr,
    Ru,
    Cs,
    Id,
    Es,
    EsMx,
    Es419,
    EsUy,
    Gu,
    Hi,
    De,
    Pack(PackLocale),
    Other,
}
impl Default for ProofLang {
    fn default() -> Self {
        Self::En
    }
}

#[allow(non_upper_case_globals, reason = "Preserve the dialect names used by document clients.")]
impl ProofLang {
    pub const En: Self = Self::English(EnglishRegion::Us);
    pub const EnAu: Self = Self::English(EnglishRegion::Australia);
    pub const EnCa: Self = Self::English(EnglishRegion::Canada);
    pub const EnGb: Self = Self::English(EnglishRegion::Britain);
    pub const PROOFED: [Self; 18] = [
        Self::En,
        Self::EnGb,
        Self::EnAu,
        Self::EnCa,
        Self::Pl,
        Self::Pt,
        Self::It,
        Self::Hr,
        Self::Tr,
        Self::Ru,
        Self::Cs,
        Self::Id,
        Self::Es,
        Self::EsMx,
        Self::Es419,
        Self::EsUy,
        Self::Gu,
        Self::Hi,
    ];
    pub const fn code(self) -> &'static str {
        match self {
            Self::English(_) => "en",
            Self::Pl => "pl",
            Self::Bg => "bg",
            Self::Pt => "pt",
            Self::It => "it",
            Self::Hr => "hr",
            Self::Tr => "tr",
            Self::Ru => "ru",
            Self::Cs => "cs",
            Self::Id => "id",
            Self::Es | Self::EsMx | Self::Es419 | Self::EsUy => "es",
            Self::Gu => "gu",
            Self::Hi => "hi",
            Self::De => "de",
            Self::Pack(_) | Self::Other => "",
        }
    }
}

impl ProofLang {
    /// Map document tags and POSIX locale spellings to a proofing dialect.
    pub fn from_tag(tag: Option<&str>) -> Self {
        let Some(tag) = tag.map(str::trim).filter(|tag| !tag.is_empty()) else { return Self::En };
        let base = before_modifier(tag).split(['-', '_']).next().unwrap_or_default();
        if base.len() > 8 {
            return Self::Other;
        }
        let mut language = [0; 8];
        let mut region_code = [0; 3];
        let base = ascii_case(base, &mut language, u8::to_ascii_lowercase).unwrap_or_default();
        let territory = region(tag).and_then(|code| ascii_case(code, &mut region_code, u8::to_ascii_uppercase)).unwrap_or_default();
        match base {
            "en" | "eng" => match territory {
                "AU" => Self::EnAu,
                "CA" => Self::EnCa,
                "GB" | "UK" | "IE" | "NZ" | "ZA" | "IN" | "SG" | "HK" | "MY" | "MT" | "CY" | "GI" | "IM" | "JE" | "GG" | "JM" | "TT" | "BS"
                | "BB" | "BZ" | "KE" | "NG" | "GH" | "PK" | "150" => Self::EnGb,
                _ => Self::En,
            },
            "es" | "spa" => match territory {
                "MX" => Self::EsMx,
                "UY" => Self::EsUy,
                "419" | "005" | "013" | "029" | "AR" | "BO" | "CL" | "CO" | "CR" | "CU" | "DO" | "EC" | "GT" | "HN" | "NI" | "PA" | "PE" | "PR"
                | "PY" | "SV" | "US" | "VE" => Self::Es419,
                _ => Self::Es,
            },
            "pt" | "por" => match territory {
                "PT" | "AO" | "CH" | "CV" | "FR" | "GQ" | "GW" | "LU" | "MO" | "MZ" | "ST" | "TL" => {
                    PackLocale::new("pt-pt").map_or(Self::Pt, Self::Pack)
                }
                _ => Self::Pt,
            },
            "de" | "deu" | "ger" if matches!(territory, "CH" | "LI") => PackLocale::new("de-ch").map_or(Self::De, Self::Pack),
            "de" | "deu" | "ger" => Self::De,
            "pl" | "pol" => Self::Pl,
            "bg" | "bul" => Self::Bg,
            "it" | "ita" => Self::It,
            "hr" | "hrv" => Self::Hr,
            "tr" | "tur" => Self::Tr,
            "ru" | "rus" => Self::Ru,
            "cs" | "ces" | "cze" => Self::Cs,
            "id" | "ind" | "in" => Self::Id,
            "gu" | "guj" => Self::Gu,
            "hi" | "hin" => Self::Hi,
            _ if tag.split_once('@').is_some_and(|(_, modifier)| modifier.eq_ignore_ascii_case("latin")) => {
                let mut ascii = [0; 13];
                let end = base.len();
                ascii[..end].copy_from_slice(base.as_bytes());
                ascii[end..end + 5].copy_from_slice(b"-latn");
                let tag = std::str::from_utf8(&ascii[..end + 5]).ok();
                tag.and_then(PackLocale::new).map_or(Self::Other, Self::Pack)
            }
            _ => PackLocale::new(tag).map_or(Self::Other, Self::Pack),
        }
    }

    pub fn is_english(self) -> bool {
        self.code() == "en"
    }
    pub fn is_spanish(self) -> bool {
        self.code() == "es"
    }

    pub fn tag(self) -> Cow<'static, str> {
        match self.pack_locale() {
            Some(locale) => Cow::Owned(locale.as_str().to_owned()),
            None => Cow::Borrowed(self.code()),
        }
    }

    pub fn pack_locale(self) -> Option<PackLocale> {
        match self {
            Self::Pack(locale) => Some(locale),
            _ => None,
        }
    }

    pub(crate) fn built_in(self) -> Self {
        match self {
            Self::Pack(locale) if locale.primary() == "de" => Self::De,
            Self::Pack(locale) if locale.primary() == "pt" => Self::Pt,
            _ => self,
        }
    }

    pub(crate) fn spelling_locale(self) -> Option<PackLocale> {
        match self {
            Self::Bg => PackLocale::new("bg-bg"),
            Self::De => PackLocale::new("de-de"),
            Self::Pack(locale) => Some(locale),
            _ => None,
        }
    }

    pub fn is_proofed(self) -> bool {
        if self.spelling_locale().is_some() { crate::spelling::available(self) } else { Self::PROOFED.contains(&self) }
    }
}

/// An inline locale identifier that keeps [`ProofLang`] cheap to copy through a layout run.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct PackLocale {
    len: u8,
    ascii: [u8; Self::MAX_LEN],
}

pub(crate) const LITURGICAL_LATIN: &str = "la-x-liturgic";

impl PackLocale {
    pub const MAX_LEN: usize = 15;

    pub fn new(tag: &str) -> Option<Self> {
        let mut pieces = before_modifier(tag.trim()).split(['-', '_']);
        let language = pieces.next()?;
        if !letters(language) || !(2..=8).contains(&language.len()) {
            return None;
        }
        if ["und", "zxx", "mul", "mis"].iter().any(|reserved| language.eq_ignore_ascii_case(reserved)) {
            return None;
        }
        let mut out = Self { len: 0, ascii: [0; Self::MAX_LEN] };
        out.write(language, false);
        if language.eq_ignore_ascii_case("la") {
            let mut exact = pieces.clone();
            if exact.next().is_some_and(|x| x.eq_ignore_ascii_case("x"))
                && exact.next().is_some_and(|edition| edition.eq_ignore_ascii_case("liturgic"))
                && exact.next().is_none()
            {
                out.write("x", true);
                out.write("liturgic", true);
                return Some(out);
            }
        }
        for part in pieces {
            if !(2..=8).contains(&part.len())
                || !part.bytes().all(|b| b.is_ascii_alphanumeric())
                || usize::from(out.len) + 1 + part.len() > Self::MAX_LEN
            {
                break;
            }
            out.write(part, true);
        }
        Some(out)
    }

    fn write(&mut self, text: &str, dash: bool) {
        let mut offset = usize::from(self.len);
        if dash {
            self.ascii[offset] = b'-';
            offset += 1;
        }
        let end = offset + text.len();
        for (cell, byte) in self.ascii[offset..end].iter_mut().zip(text.bytes()) {
            *cell = byte.to_ascii_lowercase();
        }
        self.len = end as u8;
    }

    pub fn as_str(&self) -> &str {
        std::str::from_utf8(&self.ascii[..usize::from(self.len)]).unwrap_or_default()
    }

    pub fn primary(&self) -> &str {
        self.as_str().split_once('-').map_or(self.as_str(), |(language, _)| language)
    }
}

impl fmt::Display for PackLocale {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.pad(self.as_str())
    }
}

#[cfg(test)]
#[test]
fn display_respects_formatter_width_precision_and_fill() {
    let tag = PackLocale::new("sr-Latn-RS").unwrap();
    assert_eq!(tag.to_string(), "sr-latn-rs");
    assert_eq!(format!("{tag:*>12.7}"), "*****sr-latn");
}

impl fmt::Debug for PackLocale {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("PackLocale").field(&self.as_str()).finish()
    }
}

fn ascii_case<'a>(part: &str, buffer: &'a mut [u8], convert: fn(&u8) -> u8) -> Option<&'a str> {
    let bytes = buffer.get_mut(..part.len())?;
    for (out, input) in bytes.iter_mut().zip(part.as_bytes()) {
        *out = convert(input);
    }
    std::str::from_utf8(bytes).ok()
}

fn before_modifier(tag: &str) -> &str {
    tag.split(['.', '@']).next().unwrap_or_default()
}

fn letters(s: &str) -> bool {
    s.bytes().all(|b| b.is_ascii_alphabetic())
}

pub(crate) fn is_region(part: &str) -> bool {
    (part.len() == 2 && letters(part)) || (part.len() == 3 && part.bytes().all(|b| b.is_ascii_digit()))
}

pub(crate) fn is_script(part: &str) -> bool {
    part.len() == 4 && letters(part)
}

pub(crate) fn region(tag: &str) -> Option<&str> {
    before_modifier(tag).split(['-', '_']).skip(1).take_while(|part| part.len() != 1).find(|part| is_region(part))
}

pub(crate) fn default_script(primary: &str) -> Option<&'static str> {
    match primary {
        "sr" | "ru" | "uk" | "be" | "bg" | "mk" | "kk" | "ky" | "tg" | "mn" | "tt" | "ba" | "cv" | "os" | "ce" => Some("cyrl"),
        "bs" | "hr" | "sh" | "az" | "uz" | "tk" | "ms" | "ha" | "ro" | "sq" | "tr" | "ku" | "so" => Some("latn"),
        "zh" => Some("hans"),
        "pa" => Some("guru"),
        _ => None,
    }
}

pub(crate) fn same_script(left: &str, right: &str) -> bool {
    fn script(tag: &str) -> Option<&str> {
        let mut pieces = tag.split(['-', '_']);
        let primary = pieces.next()?;
        pieces.take_while(|part| part.len() != 1).find(|part| is_script(part)).or_else(|| default_script(primary))
    }
    match (script(left), script(right)) {
        (Some(left), Some(right)) => left.eq_ignore_ascii_case(right),
        (None, None) => true,
        _ => false,
    }
}

/// Validate the shape of a document language tag and write its canonical casing.
pub fn normalize_tag(input: &str) -> Option<String> {
    let tag = input.trim();
    if tag.is_empty() || tag.len() > 35 {
        return None;
    }
    let mut pieces = tag.split(['-', '_']);
    let primary = pieces.next()?;
    if !((2..=8).contains(&primary.len()) && letters(primary) || primary.eq_ignore_ascii_case("x") || primary.eq_ignore_ascii_case("i")) {
        return None;
    }
    let mut out = String::with_capacity(tag.len());
    out.push_str(&primary.to_ascii_lowercase());
    let mut extension = primary.len() == 1;
    for piece in pieces {
        if !(1..=8).contains(&piece.len()) || !piece.bytes().all(|b| b.is_ascii_alphanumeric()) {
            return None;
        }
        extension |= piece.len() == 1;
        out.push('-');
        for (index, byte) in piece.bytes().enumerate() {
            let uppercase = !extension && (index == 0 && is_script(piece) || is_region(piece));
            out.push(char::from(if uppercase { byte.to_ascii_uppercase() } else { byte.to_ascii_lowercase() }));
        }
    }
    Some(out)
}

/// Named dialect before a variant's base region, and script-safe language fallbacks.
pub(crate) fn locale_candidates(locale: PackLocale) -> Vec<String> {
    let parts: Vec<_> = locale.as_str().split('-').collect();
    let script = parts.iter().position(|part| is_script(part));
    let minimal = script.map_or(1, |index| index + 1);
    let mut output = Vec::new();
    let mut push_prefixes = |parts: &[&str], minimum: usize| {
        let region = parts.iter().enumerate().skip(1).find_map(|(index, part)| is_region(part).then_some(index));
        for count in (minimum..=parts.len()).rev() {
            let slice = &parts[..count];
            push_unique(&mut output, slice.join("-"));
            if let Some(region) = region.filter(|index| index + 1 < count) {
                let variant = slice.iter().enumerate().filter_map(|(index, &part)| (index != region).then_some(part)).collect::<Vec<_>>().join("-");
                push_unique(&mut output, variant);
            }
        }
    };
    push_prefixes(&parts, minimal);
    let default = default_script(locale.primary());
    if let Some(script) = script {
        if default == parts.get(script).copied() {
            let without: Vec<_> = parts.iter().enumerate().filter_map(|(index, &part)| (index != script).then_some(part)).collect();
            push_prefixes(&without, 1);
        }
    } else if let Some(default) = default {
        push_unique(&mut output, format!("{}-{default}", locale.primary()));
    }
    output
}

fn push_unique(all: &mut Vec<String>, name: String) {
    if !all.contains(&name) {
        all.push(name);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preserves_regional_dialects_without_treating_private_tags_as_regions() {
        for (tag, expected) in
            [("en-Latn-CA", ProofLang::EnCa), ("en_NZ.UTF-8", ProofLang::EnGb), ("es-x-mx", ProofLang::Es), ("es-US", ProofLang::Es419)]
        {
            assert_eq!(ProofLang::from_tag(Some(tag)), expected);
        }
        let portugal = ProofLang::from_tag(Some("por_AO"));
        assert_eq!(portugal.tag(), "pt-pt");
        assert_eq!(portugal.built_in(), ProofLang::Pt);
        assert_eq!(ProofLang::from_tag(Some("de-LI")).tag(), "de-ch");
        assert_eq!(ProofLang::from_tag(Some("und")), ProofLang::Other);
    }

    #[test]
    fn locale_candidates_protect_scripts_and_prefer_variants() {
        assert_eq!(locale_candidates(PackLocale::new("sr-Latn-RS").unwrap()), ["sr-latn-rs", "sr-latn"]);
        assert_eq!(locale_candidates(PackLocale::new("ca-ES-valencia").unwrap()), ["ca-es-valencia", "ca-valencia", "ca-es", "ca"]);
        assert_eq!(PackLocale::new("La_x_liturgic").unwrap().as_str(), LITURGICAL_LATIN);
        assert_eq!(normalize_tag(" zh_hant_TW_u_CO_phonebk ").as_deref(), Some("zh-Hant-TW-u-co-phonebk"));
        assert!(normalize_tag("en--CA").is_none());
    }
}
