use chrono::{Local, Locale, NaiveDate};
use serde::Deserialize;
use serde_json::{Value, json};

use super::input;

const LANGUAGES: &[(&str, &str, &str)] = &[
    ("en", "English", "en_US"),
    ("ja", "日本語", "ja_JP"),
    ("zh-hans", "简体中文", "zh_CN"),
    ("zh-hant", "繁體中文", "zh_TW"),
    ("cs", "Čeština", "cs_CZ"),
    ("pt-br", "Português (Brasil)", "pt_BR"),
    ("de", "Deutsch", "de_DE"),
    ("es", "Español", "es_ES"),
    ("fr", "Français", "fr_FR"),
    ("ru", "Русский", "ru_RU"),
    ("kk", "Қазақша", "kk_KZ"),
    ("bg", "Български", "bg_BG"),
    ("te", "తెలుగు", "te_IN"),
    ("hu", "Magyar", "hu_HU"),
    ("uk", "Українська", "uk_UA"),
    ("it", "Italiano", "it_IT"),
    ("ar", "العربية", "ar_EG"),
    ("ckb", "کوردیی ناوەندی", "ckb_IQ"),
    ("fa", "فارسی", "fa_IR"),
    ("pl", "Polski", "pl_PL"),
    ("sl", "Slovenščina", "sl_SI"),
    ("bs", "Bosanski", "bs_BA"),
    ("el", "Ελληνικά", "el_GR"),
    ("tr", "Türkçe", "tr_TR"),
    ("lt", "Lietuvių", "lt_LT"),
    ("id", "Bahasa Indonesia", "id_ID"),
    ("vi", "Tiếng Việt", "vi_VN"),
    ("fi", "Suomi", "fi_FI"),
    ("sq", "Shqip", "sq_AL"),
    ("th", "ไทย", "th_TH"),
    ("ca", "Català", "ca_ES"),
    ("ro", "Română", "ro_RO"),
    ("lo", "ພາສາລາວ", "lo_LA"),
    ("hi", "हिन्दी", "hi_IN"),
    ("ko", "한국어", "ko_KR"),
    ("nb", "Norsk bokmål", "nb_NO"),
];
const PRESETS: &[&str] = &[
    "m/d/yyyy",
    "mm/dd/yyyy",
    "d/m/yyyy",
    "dd/mm/yyyy",
    "dd.mm.yyyy",
    "yyyy-mm-dd",
    "yyyy.mm.dd.",
    "yyyy/mm/dd",
    "yyyy/m/d",
    "d mmm yyyy",
    "d mmmm yyyy",
    "mmm d, yyyy",
    "mmmm d, yyyy",
    "dddd, mmmm d, yyyy",
];

pub(super) struct DateStyle {
    pattern: String,
    language: String,
}
impl Default for DateStyle {
    fn default() -> Self {
        Self {
            pattern: PRESETS[0].into(),
            language: "auto".into(),
        }
    }
}
fn date(date: NaiveDate, pattern: &str, language: &str) -> Result<String, String> {
    let locale = if language == "auto" {
        Locale::en_US
    } else {
        let name = LANGUAGES
            .iter()
            .find(|row| row.0 == language)
            .ok_or("unrecognized date language")?
            .2;
        name.parse().map_err(|_| "date language not installed")?
    };
    if !(1..=64).contains(&pattern.chars().count()) {
        return Err("invalid date format length".into());
    }
    let mut chars = pattern.chars().peekable();
    let mut rendered = String::new();
    let mut has_date = false;
    while let Some(c) = chars.next() {
        if c == '\\' {
            rendered.push(chars.next().ok_or("incomplete escape")?);
            continue;
        }
        if "HhMst".contains(c) {
            return Err("time codes are not valid in a date".into());
        }
        if !"ymd".contains(c) {
            rendered.push(c);
            continue;
        }
        has_date = true;
        let mut n = 1;
        while chars.next_if_eq(&c).is_some() {
            n += 1
        }
        let code = match (c, n) {
            ('y', 2) => "%y",
            ('y', 4) => "%Y",
            ('m', 1) => "%-m",
            ('m', 2) => "%m",
            ('m', 3) => "%b",
            ('m', 4) => "%B",
            ('d', 1) => "%-d",
            ('d', 2) => "%d",
            ('d', 3) => "%a",
            ('d', 4) => "%A",
            _ => return Err("unrecognized date code".into()),
        };
        rendered.push_str(&date.format_localized(code, locale).to_string());
    }
    if !has_date {
        return Err("no date codes in format".into());
    }
    Ok(rendered)
}
impl DateStyle {
    pub(super) fn today(&self, args: &Value) -> Result<String, String> {
        date(
            Local::now().date_naive(),
            args["format"].as_str().unwrap_or(&self.pattern),
            args["language"].as_str().unwrap_or(&self.language),
        )
    }
    pub(super) fn configure(&mut self, args: Value) -> Result<Value, String> {
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Request {
            format: Option<String>,
            language: Option<String>,
        }
        let today = self.today(&args)?;
        let req: Request = input("fill_sign_date_format", args)?;
        if let Some(format) = req.format {
            self.pattern = format
        }
        if let Some(language) = req.language {
            self.language = language
        }
        let languages = LANGUAGES
            .iter()
            .map(|(code, name, _)| json!({"code":code,"name":name}))
            .collect::<Vec<_>>();
        Ok(
            json!({"format":self.pattern,"language":self.language,"languages":languages,"today":today,"presets":PRESETS,"unwritable":""}),
        )
    }
}
