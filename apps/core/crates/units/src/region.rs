//! Regional defaults for new pages and measurement fields. Paper and
//! measurement rules use Unicode CLDR supplemental measurementData.
//! The decimal policy covers the application's supported locale conventions.
use crate::Unit;

#[derive(serde::Deserialize, serde::Serialize, Eq, PartialEq, Clone, Debug)]
pub struct Region {
    pub language: String,
    pub territory: String,
    /// Explicit paper preference from the platform.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub letter: Option<bool>,
    /// Explicit ruler preference from the platform.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub inches: Option<bool>,
}

impl Default for Region {
    fn default() -> Self {
        Self::new("en", "US")
    }
}

fn core(input: &str) -> &str {
    let input = input.trim();
    &input[..input.find(['.', '@']).unwrap_or(input.len())]
}

fn territory(part: &str) -> bool {
    match part.len() {
        3 => part.bytes().all(|b| b.is_ascii_digit()),
        2 => part.bytes().all(|b| b.is_ascii_alphabetic()),
        _ => false,
    }
}

fn letter(code: &str) -> bool {
    matches!(code, "US" | "CA" | "MX" | "PH" | "BZ" | "CL" | "CO" | "CR" | "GT" | "NI" | "PA" | "PR" | "SV" | "VE")
}
fn imperial(code: &str) -> bool {
    matches!(code, "US" | "LR" | "MM")
}

impl Region {
    fn new(lang: &str, area: &str) -> Self {
        Self { language: lang.to_ascii_lowercase(), territory: area.to_ascii_uppercase(), letter: None, inches: None }
    }

    /// Accept both Unix locale names and language tags. A singleton
    /// introduces an extension, whose fields cannot be country codes.
    pub fn from_tag(input: &str) -> Self {
        let mut parts = core(input).split(['_', '-']);
        let lang = parts.next().unwrap_or_default();
        if !matches!(lang.len(), 2 | 3) || !lang.bytes().all(|b| b.is_ascii_alphabetic()) {
            return Self::default();
        }
        for field in parts {
            if field.len() == 1 {
                break;
            }
            if territory(field) {
                return Self::new(lang, field);
            }
        }
        if lang.eq_ignore_ascii_case("en") { Self::default() } else { Self::new(lang, "") }
    }

    pub fn with_territory(mut self, area: &str) -> Self {
        let next = area.trim();
        if territory(next) {
            self.territory = next.to_ascii_uppercase();
        }
        self
    }

    pub fn with_paper_and_measurement(mut self, paper: Option<&str>, measurement: Option<&str>) -> Self {
        self.letter = paper.map(|s| Self::from_tag(s).uses_letter()).or(self.letter);
        self.inches = measurement.map(|s| Self::from_tag(s).units() == Unit::Inches).or(self.inches);
        self
    }

    pub fn from_locale_vars(get: impl Fn(&str) -> Option<String>, platform: impl FnOnce() -> Option<String>) -> Self {
        let locale = |key: &str| {
            get(key).filter(|text| {
                let name = core(text);
                !["", "C", "POSIX"].iter().any(|tag| name.eq_ignore_ascii_case(tag))
            })
        };
        for key in ["SKAF_DOCS_REGION", "LC_ALL"] {
            if let Some(value) = locale(key) {
                return Self::from_tag(&value);
            }
        }
        let numeric = ["LC_NUMERIC", "LANG"].into_iter().find_map(locale).or_else(platform);
        let mut result = numeric.as_deref().map(Self::from_tag).unwrap_or_default();
        result.letter = locale("LC_PAPER").map(|s| Self::from_tag(&s).uses_letter());
        result.inches = locale("LC_MEASUREMENT").map(|s| Self::from_tag(&s).units() == Unit::Inches);
        result
    }

    pub fn uses_letter(&self) -> bool {
        match self.letter {
            Some(preference) => preference,
            None => letter(&self.territory),
        }
    }
    pub fn paper(&self) -> (&'static str, f32, f32) {
        match self.uses_letter() {
            true => ("Letter", 612., 792.),
            false => ("A4", 595.28, 841.89),
        }
    }

    pub fn units(&self) -> Unit {
        match self.inches.unwrap_or_else(|| imperial(&self.territory)) {
            true => Unit::Inches,
            false => Unit::Centimeters,
        }
    }

    pub fn decimal(&self) -> char {
        match (self.language.as_str(), self.territory.as_str()) {
            ("de", "CH" | "LI") | ("it", "CH") | ("es", "419" | "CU" | "DO" | "GT" | "HN" | "MX" | "NI" | "PA" | "PE" | "PR" | "SV" | "US") => '.',
            (
                "en",
                "AR" | "AT" | "BE" | "BG" | "BO" | "BR" | "CL" | "CO" | "CZ" | "DE" | "DK" | "EC" | "EE" | "ES" | "FI" | "FR" | "GR" | "HR" | "HU"
                | "ID" | "IS" | "IT" | "LT" | "LU" | "LV" | "NL" | "NO" | "PL" | "PT" | "PY" | "RO" | "RS" | "RU" | "SE" | "SI" | "SK" | "TR" | "UA"
                | "UY" | "VE" | "VN" | "ZA",
            ) => ',',
            (
                "af" | "az" | "be" | "bg" | "bs" | "ca" | "cs" | "da" | "de" | "el" | "es" | "et" | "eu" | "fi" | "fo" | "fr" | "gl" | "hr" | "hu"
                | "hy" | "id" | "is" | "it" | "ka" | "kk" | "ky" | "lb" | "lt" | "lv" | "mk" | "nb" | "nl" | "nn" | "no" | "pl" | "pt" | "ro" | "ru"
                | "sk" | "sl" | "sq" | "sr" | "sv" | "tr" | "uk" | "uz" | "vi",
                _,
            ) => ',',
            _ => '.',
        }
    }

    pub fn format(&self, unit: Unit, pt: f32) -> String {
        let mut label = String::with_capacity(16);
        self.append_measure(&mut label, unit, pt);
        label
    }

    /// Add multiple dimensions to one display buffer without intermediate labels.
    pub fn append_measure(&self, label: &mut String, unit: Unit, pt: f32) {
        unit.append_measure(label, pt, self.decimal());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn appending_dimensions_preserves_the_prefix_and_negative_zero_rule() {
        let region = Region::from_tag("de-DE");
        let mut output = String::from("paper ");
        region.append_measure(&mut output, Unit::Points, -0.001);
        output.push_str(" × ");
        region.append_measure(&mut output, Unit::Points, 12.50);
        assert_eq!(output, "paper 0 pt × 12,5 pt");
    }

    #[test]
    fn language_script_territory_and_extension_boundaries() {
        for (input, lang, country) in [
            ("pl-PL", "pl", "PL"),
            ("de_AT.UTF-8@euro", "de", "AT"),
            ("ZH-Hans-cn", "zh", "CN"),
            ("es-419", "es", "419"),
            ("en-u-ms-metric", "en", "US"),
            ("fr", "fr", ""),
            ("fr-x-CA", "fr", ""),
        ] {
            let parsed = Region::from_tag(input);
            assert_eq!((parsed.language.as_str(), parsed.territory.as_str()), (lang, country));
        }
        for value in ["", "C", "POSIX", "x", "--", "1234", "ünïcode-ÄÄ", &"a".repeat(10_000)] {
            assert_eq!(Region::from_tag(value), Region::default());
        }
        assert_eq!(Region::default().with_territory(" de ").with_territory("Germany").territory, "DE");
    }

    #[test]
    fn page_and_decimal_preferences_are_independent() {
        use Unit::{Centimeters as Cm, Inches as Inch};
        for (tag, paper, ruler, decimal) in [
            ("pl-PL", "A4", Cm, ','),
            ("en-US", "Letter", Inch, '.'),
            ("fr-CA", "Letter", Cm, ','),
            ("en-DE", "A4", Cm, ','),
            ("en-GB", "A4", Cm, '.'),
            ("de-CH", "A4", Cm, '.'),
            ("es-MX", "Letter", Cm, '.'),
            ("ja-JP", "A4", Cm, '.'),
            ("en-LR", "A4", Inch, '.'),
        ] {
            let settings = Region::from_tag(tag);
            assert_eq!((settings.paper().0, settings.units(), settings.decimal()), (paper, ruler, decimal));
        }
        let mixed = Region::from_tag("pl_PL.UTF-8").with_paper_and_measurement(Some("en_US"), None);
        assert!(mixed.uses_letter());
        assert_eq!(mixed.format(mixed.units(), 72.), "2,54 cm");
        let us = Region::default();
        assert_eq!(us.format(Inch, 90.), "1.25\"");
        let european = us.with_paper_and_measurement(Some("de_DE"), Some("de_DE"));
        assert_eq!((european.paper().0, european.units(), european.decimal()), ("A4", Cm, '.'));
        assert!(european.with_paper_and_measurement(Some(""), Some("junk")).uses_letter());
    }

    #[test]
    fn application_override_precedes_global_and_category_defaults() {
        let read = |vars: &[(&str, &str)]| Region::from_locale_vars(|key| vars.iter().find_map(|(k, v)| (*k == key).then(|| v.to_string())), || None);
        let vars = [("LANG", "it_IT.UTF-8"), ("LC_ALL", "en_US"), ("SKAF_DOCS_REGION", "de-DE")];
        assert_eq!(read(&[]), Region::default());
        assert_eq!(read(&vars[..1]).paper().0, "A4");
        assert_eq!(read(&vars[..2]), Region::default());
        assert_eq!(read(&vars).territory, "DE");
        let categories = [("LANG", "en_US.UTF-8"), ("LC_PAPER", "it_IT")];
        assert_eq!(read(&categories[..1]).paper().0, "Letter");
        assert_eq!(read(&categories).paper().0, "A4");
        let fallback = Region::from_locale_vars(|_| Some("C.UTF-8".into()), || Some("it-IT".into()));
        assert_eq!(fallback.territory, "IT");
    }
}
