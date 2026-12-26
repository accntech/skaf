//! Locale selection, bounded dictionary caching and correction ranking.
use crate::{Options, ProofLang, data, lexicon::Lexicon, registry, user};
use std::{
    borrow::Cow,
    collections::{BTreeSet, HashMap},
    path::PathBuf,
    sync::{Arc, LazyLock, Mutex, PoisonError},
};
use unicode_normalization::UnicodeNormalization;
mod english;
pub(crate) use english::break_mask;
pub use english::en_variants;
mod suggest;
pub use suggest::suggest_in;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum EnglishSource {
    CoreList,
    Embedded,
    Hunspell(PathBuf),
}
#[derive(Clone, Default)]
struct Loaded {
    book: Option<Arc<Lexicon>>,
    source: Option<EnglishSource>,
    bytes: usize,
}
#[derive(Default)]
struct Books {
    generation: u64,
    entries: HashMap<ProofLang, Loaded>,
    overrides: HashMap<ProofLang, Loaded>,
    bytes: usize,
}
// Serialize cold loads without preventing concurrent hits on ready dictionaries.
static LOADING: Mutex<()> = Mutex::new(());
static CACHE: LazyLock<Mutex<Books>> = LazyLock::new(Default::default);
const CACHE_LIMIT: usize = 192 << 20;
fn embedded(lang: ProofLang) -> Option<Loaded> {
    let (aff, dic) = match lang {
        ProofLang::En => (data::EN_US_AFF, data::EN_US_SPELLING),
        ProofLang::EnCa => (data::EN_CA_AFF, data::EN_CA_SPELLING),
        ProofLang::EnGb => (data::EN_GB_AFF, data::EN_GB_SPELLING),
        ProofLang::EnAu => (data::EN_AU_AFF, data::EN_AU_SPELLING),
        _ => return None,
    };
    if aff.is_empty() || dic.is_empty() {
        return None;
    }
    let book = Arc::new(Lexicon::parse(aff, dic).ok()?);
    Some(Loaded { bytes: book.size(), book: Some(book), source: Some(EnglishSource::Embedded) })
}
fn fetch(lang: ProofLang, version: u64) -> Loaded {
    let mut pending = lang.is_english();
    for entry in registry::dictionary_candidates(lang) {
        if pending && !(entry.is_user() || entry.is_pack()) {
            pending = false;
            if let Some(builtin) = embedded(lang) {
                return builtin;
            }
        }
        match entry.read().and_then(|(aff, dic)| Lexicon::parse(&aff, &dic)) {
            Ok(book) if book.size() > CACHE_LIMIT => {
                registry::report_dictionary_error_at(version, lang, &entry.dic, "Dictionary exceeds memory limit")
            }
            Ok(book) => {
                registry::report_dictionary_loaded(version, lang, &entry.dic);
                return Loaded { bytes: book.size(), book: Some(Arc::new(book)), source: Some(EnglishSource::Hunspell(entry.dic)) };
            }
            Err(reason) => registry::report_dictionary_error_at(version, lang, &entry.dic, &reason),
        }
    }
    if pending && let Some(builtin) = embedded(lang) {
        return builtin;
    }
    Loaded { source: lang.is_english().then_some(EnglishSource::CoreList), ..Default::default() }
}

pub(super) fn available(lang: ProofLang) -> bool {
    lang.is_english() || get(lang).book.is_some()
}

fn get(lang: ProofLang) -> Loaded {
    let version = registry::dictionary_generation();
    let mut cache = CACHE.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some(value) = cache.overrides.get(&lang) {
        return value.clone();
    }
    if cache.generation == version {
        if let Some(value) = cache.entries.get(&lang) {
            return value.clone();
        }
    } else {
        cache.entries.clear();
        cache.bytes = 0;
        cache.generation = version;
    }
    drop(cache);
    let _loading = LOADING.lock().unwrap_or_else(PoisonError::into_inner);
    let version = registry::dictionary_generation();
    {
        let cache = CACHE.lock().unwrap_or_else(PoisonError::into_inner);
        if cache.generation == version
            && let Some(hit) = cache.overrides.get(&lang).or_else(|| cache.entries.get(&lang))
        {
            return hit.clone();
        }
    }
    let item = fetch(lang, version);
    let mut cache = CACHE.lock().unwrap_or_else(PoisonError::into_inner);
    if version == registry::dictionary_generation() && cache.generation == version {
        if let Some(value) = cache.overrides.get(&lang).or_else(|| cache.entries.get(&lang)) {
            return value.clone();
        }
        if cache.entries.len() >= 128 || cache.bytes.saturating_add(item.bytes) > CACHE_LIMIT {
            cache.entries.clear();
            cache.bytes = 0;
        }
        if item.bytes <= CACHE_LIMIT {
            cache.bytes += item.bytes;
            cache.entries.insert(lang, item.clone());
        }
    }
    item
}

pub(super) fn install(lang: ProofLang, aff: &str, dic: &str) -> Result<(), String> {
    let book = Lexicon::parse(aff, dic)?;
    let record = Loaded { bytes: book.size(), book: Some(Arc::new(book)), source: None };
    let mut cache = CACHE.lock().unwrap_or_else(PoisonError::into_inner);
    let occupied: usize = cache.overrides.iter().filter(|(key, _)| **key != lang).map(|(_, v)| v.bytes).sum();
    if record.bytes.saturating_add(occupied) > CACHE_LIMIT {
        return Err("Installed dictionary limit reached".into());
    }
    cache.overrides.insert(lang, record);
    drop(cache);
    user::invalidate();
    Ok(())
}
pub fn english_source(lang: ProofLang) -> Option<EnglishSource> {
    if lang.is_english() { get(lang).source } else { None }
}

pub fn missing_dictionary(tag: Option<&str>) -> Option<&'static str> {
    use ProofLang::*;
    let lang = ProofLang::from_tag(tag);
    if lang.is_english() || lang == Other || get(lang).book.is_some() {
        return None;
    }
    Some(match lang {
        De => "de_DE",
        Bg => "bg_BG",
        Pl => "pl_PL",
        Pt => "pt_BR",
        It => "it_IT",
        Id => "id_ID",
        Es => "es_ES",
        EsMx => "es_MX",
        Es419 => "es_419",
        EsUy => "es_UY",
        Cs => "cs_CZ",
        Tr => "tr_TR",
        Ru => "ru_RU",
        Gu => "gu_IN",
        Hi => "hi_IN",
        Hr => "hr_HR",
        Pack(locale) => match locale.as_str() {
            "de-ch" => "de_CH",
            "de-at" => "de_AT",
            "pt-pt" => "pt_PT",
            "fr-fr" => "fr_FR",
            "fr-ca" => "fr_CA",
            "nl-nl" => "nl_NL",
            "ja-jp" => "ja_JP",
            "lt-lt" => "lt_LT",
            "uk-ua" => "uk_UA",
            "zh-cn" => "zh_CN",
            "th-th" => "th_TH",
            _ => "a Hunspell dictionary",
        },
        _ => return None,
    })
}

pub(super) fn message(lang: ProofLang) -> &'static str {
    let tag = lang.pack_locale();
    let code = tag.as_ref().map_or(lang.code(), |locale| locale.primary());
    match code {
        "es" => "Posible error ortográfico",
        "it" => "Possibile errore di ortografia",
        "pl" => "Możliwy błąd pisowni",
        "pt" => "Possível erro de ortografia",
        "tr" => "Olası yazım hatası",
        "hr" => "Moguća pravopisna pogreška",
        "ru" => "Возможная орфографическая ошибка",
        "cs" => "Možná pravopisná chyba",
        "gu" => "શક્ય જોડણી ભૂલ",
        "hi" => "संभावित वर्तनी त्रुटि",
        "id" => "Kemungkinan salah eja",
        "bg" => "Възможна правописна грешка",
        "de" => "Möglicher Rechtschreibfehler",
        "ca" => "Possible error ortogràfic",
        "fr" => "Faute d’orthographe possible",
        "nl" => "Mogelijke spelfout",
        "fi" => "Mahdollinen kirjoitusvirhe",
        "sv" => "Möjligt stavfel",
        "da" => "Mulig stavefejl",
        "no" | "nn" | "nb" => "Mulig stavefeil",
        "uk" => "Можлива орфографічна помилка",
        "el" => "Πιθανό ορθογραφικό λάθος",
        "ro" => "Posibilă greșeală de ortografie",
        "hu" => "Lehetséges helyesírási hiba",
        "sk" => "Možná pravopisná chyba",
        "sl" => "Možna pravopisna napaka",
        _ => "Possible spelling mistake",
    }
}

fn normalized(word: &str) -> Cow<'_, str> {
    let token = word.trim_matches(|c: char| !(c.is_alphanumeric() || unicode_normalization::char::is_combining_mark(c)));
    if token.is_ascii() { Cow::Borrowed(token) } else { Cow::Owned(token.nfc().map(|ch| if ch == '’' { '\'' } else { ch }).collect()) }
}
fn voseo(word: &str, book: &Lexicon) -> bool {
    let stem = ["me", "te", "les", "los", "las", "lo", "la", "nos", "le"].iter().find_map(|ending| word.strip_suffix(ending)).unwrap_or(word);
    for (last, infinitive) in [("ás", "ar"), ("és", "er"), ("ís", "ir"), ("á", "ar"), ("é", "er"), ("í", "ir"), ("a", "ar"), ("e", "er"), ("i", "ir")]
    {
        if (word != stem || !last.is_ascii())
            && let Some(base) = stem.strip_suffix(last)
            && book.check(&format!("{base}{infinitive}"))
        {
            return true;
        }
    }
    false
}
fn allowed(word: &str, lang: ProofLang, opts: &Options, regional: bool) -> bool {
    if lang == ProofLang::Other || word.len() > 512 {
        return true;
    }
    let word = normalized(word);
    if word.chars().nth(1).is_none()
        || !word.chars().any(char::is_alphabetic)
        || opts.ignore_numbers() && word.bytes().any(|b| b.is_ascii_digit())
        || opts.ignore_uppercase() && word.chars().any(char::is_uppercase) && !word.chars().any(char::is_lowercase)
        || lang.is_english() && !word.bytes().any(|ch| ch.is_ascii_alphabetic())
    {
        return true;
    }
    let lower = if word.is_ascii() && !word.as_bytes().iter().any(u8::is_ascii_uppercase) {
        Cow::Borrowed(word.as_ref())
    } else {
        Cow::Owned(word.to_lowercase())
    };
    if user::accepted(&lower) {
        return true;
    }
    if regional && lang.is_english() && lower.split('-').any(|part| en_variants::preferred(part, lang).is_some()) {
        return false;
    }
    let loaded = get(lang);
    if let Some(dict) = &loaded.book {
        if dict.check(&word) {
            return true;
        }
        if lang.is_english() && loaded.source == Some(EnglishSource::Embedded) {
            if english::inflected(&lower, english::supplement) {
                return true;
            }
            if lang == ProofLang::EnAu && get(ProofLang::EnGb).book.is_some_and(|gb| gb.check(&word)) {
                return true;
            }
            if lang == ProofLang::EnGb && lower.contains("iz") && dict.check(&lower.replace("iz", "is")) {
                return true;
            }
        }
        if lower.contains('-') && lower.split('-').filter(|s| !s.is_empty()).all(|part| dict.check(part) || user::accepted(part)) {
            return true;
        }
        if lang == ProofLang::EsUy && voseo(&lower, dict) {
            return true;
        }
        if lang == ProofLang::It
            && let Some((article, rest)) = lower.split_once('\'')
            && matches!(article, "l" | "un" | "all" | "dell" | "nell" | "d" | "dall" | "sull" | "quest" | "quell" | "c")
            && dict.check(rest)
        {
            return true;
        }
        if lang == ProofLang::Tr
            && let Some((proper, _)) = word.split_once('\'')
            && dict.check(proper)
        {
            return true;
        }
        return false;
    }
    if !lang.is_english() {
        return true;
    }
    lower.split('-').filter(|s| !s.is_empty()).all(|s| english::inflected(s, |root| english::root(root) || user::accepted(root)))
}
pub fn is_correct_in_with(word: &str, lang: ProofLang, opts: &Options) -> bool {
    allowed(word, lang, opts, true)
}
pub(crate) fn generic(word: &str, opts: &Options) -> bool {
    allowed(word, ProofLang::En, opts, false)
}
