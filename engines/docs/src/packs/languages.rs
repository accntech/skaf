//! Language data for the proofing status bar and Options.
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::{Arc, PoisonError, RwLock};

use serde::Serialize;
use skaf_docs_model::StoryRef;
use skaf_docs_proof::{self as proof, ProofLang, lang::normalize_tag};

use super::{MAX_DOC_LANGUAGES, MAX_LOCALE_LEN, MAX_PARAGRAPHS_SCANNED, Pack, backend, catalog, fetched, index_generation, installed};
use crate::Session;

const DEFAULT_TAG: &str = "en-US";

pub fn pack_for_tag<'a>(tag: &str, packs: &'a [Pack]) -> Option<&'a Pack> {
    pack_candidates(tag).iter().find_map(|locale| packs.iter().find(|pack| pack.locale == *locale))
}

pub fn is_region(subtag: &str) -> bool {
    let bytes = subtag.as_bytes();
    match bytes.len() {
        2 => bytes.iter().all(u8::is_ascii_alphabetic),
        3 => bytes.iter().all(u8::is_ascii_digit),
        _ => false,
    }
}

pub fn without_region(tag: &str) -> String {
    tag.split(['-', '_']).enumerate().filter_map(|(i, part)| (i == 0 || !is_region(part)).then_some(part)).collect::<Vec<_>>().join("-")
}

pub(super) fn pack_candidates(tag: &str) -> Vec<String> {
    let trimmed = tag.trim();
    if trimmed.len() > MAX_LOCALE_LEN {
        return Vec::new();
    }
    let lang = ProofLang::from_tag(Some(trimmed));
    if lang == ProofLang::Other || lang.is_english() {
        return Vec::new();
    }

    // Accept an incomplete suffix, as in locale tags arriving from the document model.
    let mut fields = Vec::with_capacity(5);
    for field in trimmed.split(['-', '_']) {
        if field.is_empty() || field.len() > 8 || !field.bytes().all(|b| b.is_ascii_alphanumeric()) {
            break;
        }
        fields.push(field);
    }
    let region = fields.iter().enumerate().skip(1).find_map(|(i, part)| is_region(part).then_some(i));
    let mut choices = Vec::with_capacity(fields.len() + 2);
    while !fields.is_empty() {
        choices.push(fields.join("-").to_ascii_lowercase());
        if let Some(region) = region.filter(|&r| r + 1 < fields.len()) {
            let mut variant = String::with_capacity(trimmed.len());
            for (i, part) in fields.iter().enumerate().filter(|(i, _)| *i != region) {
                if i > 0 {
                    variant.push('-');
                }
                variant.push_str(part);
            }
            variant.make_ascii_lowercase();
            choices.push(variant);
        }
        fields.pop();
    }
    choices
}

pub fn document_languages(s: &Session) -> Vec<String> {
    let mut seen = HashSet::new();
    let mut ordered = Vec::new();
    let mut remaining = MAX_PARAGRAPHS_SCANNED;
    s.doc.any_paragraph(StoryRef::Body, |paragraph| {
        if remaining == 0 {
            return true;
        }
        remaining -= 1;

        let style = paragraph.props.style.as_deref();
        paragraph.run_ranges().any(|(range, props)| {
            let printable = paragraph.text.get(range).is_some_and(|text| text.chars().any(char::is_alphabetic));
            if !printable {
                return false;
            }
            let resolved = s.doc.styles.resolve_char(style, props);
            if resolved.no_proof {
                return false;
            }
            let tag = resolved.lang.unwrap_or_else(|| DEFAULT_TAG.into());
            if !seen.contains(&tag) {
                ordered.push(tag.clone());
                seen.insert(tag);
            }
            ordered.len() == MAX_DOC_LANGUAGES
        })
    });
    ordered
}

pub fn proofable(tag: &str) -> bool {
    ProofLang::from_tag(Some(tag)) != ProofLang::Other
}

struct LocaleLookup {
    revision: u64,
    tag: String,
    has_pack: bool,
}

static LAST_LOCALE: RwLock<Option<LocaleLookup>> = RwLock::new(None);

fn has_pack_for_tag(tag: &str) -> bool {
    if tag.len() > MAX_LOCALE_LEN {
        return false;
    }
    let revision = index_generation();
    {
        let entry = LAST_LOCALE.read().unwrap_or_else(PoisonError::into_inner);
        if let Some(entry) = entry.as_ref().filter(|entry| entry.revision == revision && entry.tag.eq_ignore_ascii_case(tag)) {
            return entry.has_pack;
        }
    }
    let has_pack = pack_for_tag(tag, &catalog()).is_some();
    if index_generation() == revision {
        *LAST_LOCALE.write().unwrap_or_else(PoisonError::into_inner) = Some(LocaleLookup { revision, tag: tag.to_owned(), has_pack });
    }
    has_pack
}

pub fn missing_dictionary(tag: Option<&str>) -> Option<&'static str> {
    let found = proof::missing_dictionary(tag)?;
    if ProofLang::from_tag(tag).pack_locale().is_some() && !tag.is_some_and(has_pack_for_tag) {
        return None;
    }
    Some(found)
}

pub fn caret_language(s: &Session) -> Option<String> {
    let para_style = s.doc.para_at(&s.sel.drag.end).and_then(|p| p.props.style.as_deref());
    let resolved = s.doc.styles.resolve_char(para_style, &s.typing_props());
    (!resolved.no_proof).then(|| resolved.lang.unwrap_or_else(|| DEFAULT_TAG.to_owned()))
}

pub fn wanted_languages(s: &Session) -> Vec<String> {
    let mut tags = document_languages(s);
    if let Some(caret) = caret_language(s).filter(|tag| !tags.contains(tag)) {
        tags.push(caret);
    }
    tags
}

pub fn missing(s: &Session) -> Vec<Pack> {
    let packs = catalog();
    if packs.is_empty() {
        return Vec::new();
    }
    let installed_packs = installed();
    let mut emitted: HashSet<&str> = installed_packs.iter().map(|pack| pack.locale.as_str()).collect();
    wanted_languages(s).iter().filter_map(|tag| pack_for_tag(tag, &packs)).filter(|pack| emitted.insert(pack.locale.as_str())).cloned().collect()
}

/// Source of proofing shown in Options.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Proofing {
    Dictionary(Dictionary),
    Download(Download),
    Unavailable,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Dictionary {
    Bundled,
    Installed,
    User,
    System,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Download {
    Spelling,
    GrammarAvailable,
}

#[allow(non_upper_case_globals)]
impl Proofing {
    pub const BuiltIn: Self = Self::Dictionary(Dictionary::Bundled);
    pub const Installed: Self = Self::Dictionary(Dictionary::Installed);
    pub const OwnDictionary: Self = Self::Dictionary(Dictionary::User);
    pub const SystemDictionary: Self = Self::Dictionary(Dictionary::System);
    pub const Install: Self = Self::Download(Download::Spelling);
    pub const GrammarBuiltIn: Self = Self::Download(Download::GrammarAvailable);
    pub const NotAvailable: Self = Self::Unavailable;

    fn for_tag(lang: ProofLang, own: bool, installed: bool, system: bool, offered: bool) -> Self {
        match (lang, own, installed, system, offered) {
            (_, _, _, _, _) if lang.is_english() => Self::BuiltIn,
            (_, true, _, _, _) => Self::OwnDictionary,
            (_, _, true, _, _) => Self::Installed,
            (_, _, _, true, _) => Self::SystemDictionary,
            (ProofLang::Pack(_), _, _, _, true) => Self::Install,
            (_, _, _, _, true) => Self::GrammarBuiltIn,
            _ => Self::NotAvailable,
        }
    }

    fn key(self) -> (u32, &'static str) {
        match self {
            Self::BuiltIn => (0, "built_in"),
            Self::Installed => (1, "installed"),
            Self::OwnDictionary => (2, "own_dictionary"),
            Self::SystemDictionary => (3, "system_dictionary"),
            Self::Install => (4, "install"),
            Self::GrammarBuiltIn => (5, "grammar_built_in"),
            Self::NotAvailable => (6, "not_available"),
        }
    }
}

impl Serialize for Proofing {
    fn serialize<S: serde::Serializer>(&self, out: S) -> Result<S::Ok, S::Error> {
        let (index, key) = self.key();
        out.serialize_unit_variant("Proofing", index, key)
    }
}

/// One language row. Tags grouped into the same pack share the row.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct LanguageRow<Tags = Vec<String>, Locale = String> {
    pub tags: Tags,
    pub pack: Option<Locale>,
    #[serde(flatten)]
    pub availability: Availability,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct Availability {
    pub installed: bool,
    pub size: u64,
    pub proofing: Proofing,
    pub default: bool,
}

impl<Tags, Locale> std::ops::Deref for LanguageRow<Tags, Locale> {
    type Target = Availability;

    fn deref(&self) -> &Self::Target {
        &self.availability
    }
}

impl<Tags, Locale> std::ops::DerefMut for LanguageRow<Tags, Locale> {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.availability
    }
}

impl<Tag: AsRef<str>> LanguageRow<Vec<Tag>> {
    pub fn is_tag(&self, tag: &str) -> bool {
        self.tags.iter().any(|candidate| candidate.as_ref().eq_ignore_ascii_case(tag))
    }
}

impl LanguageRow {
    fn primary_tag(&self) -> &str {
        self.tags.first().map(String::as_str).or(self.pack.as_deref()).unwrap_or_default()
    }
}

fn from_locale(locale: Option<String>, packages: &HashMap<&str, PackStatus>) -> LanguageRow {
    let state = locale.as_deref().and_then(|name| packages.get(name)).copied().unwrap_or_default();
    LanguageRow {
        tags: Vec::new(),
        pack: locale,
        availability: Availability {
            installed: state.installed,
            size: state.size.unwrap_or_default(),
            proofing: Proofing::NotAvailable,
            default: false,
        },
    }
}

#[derive(Clone, Copy, Default)]
struct PackStatus {
    installed: bool,
    size: Option<u64>,
}

pub fn your_languages(s: &Session) -> Vec<LanguageRow> {
    let report = std::cell::OnceCell::new();
    your_languages_with(s, s.prefs.dictionaries_folder.as_deref(), &|tag| {
        let lang = ProofLang::from_tag(Some(tag));
        report
            .get_or_init(dictionaries_found)
            .iter()
            .find(|entry| entry.lang == lang)
            .map_or_else(|| proof::pack_dictionary_file(lang), |entry| entry.file.clone())
    })
}

pub fn your_languages_with(s: &Session, folder: Option<&str>, dictionary: &dyn Fn(&str) -> Option<PathBuf>) -> Vec<LanguageRow> {
    let available = catalog();
    let installed = installed();
    let mut packages: HashMap<&str, PackStatus> =
        available.iter().map(|pack| (pack.locale.as_str(), PackStatus { installed: false, size: Some(pack.size) })).collect();
    for pack in &installed {
        packages.entry(&pack.locale).or_default().installed = true;
    }
    let default =
        s.prefs.default_language.as_deref().or(s.editing_lang.as_deref()).or(s.doc.styles.default_chr.lang.as_deref()).unwrap_or(DEFAULT_TAG);

    let mut pack_rows = HashMap::new();
    let mut seen = HashSet::new();
    let mut rows: Vec<LanguageRow> = Vec::new();
    let languages = std::iter::once(default.to_owned()).chain(std::iter::once(DEFAULT_TAG.to_owned())).chain(document_languages(s));
    for tag in languages {
        if tag.len() > MAX_LOCALE_LEN || !proofable(&tag) || !seen.insert(tag.to_ascii_lowercase()) {
            continue;
        }
        let locale = pack_candidates(&tag).into_iter().find(|name| packages.contains_key(name.as_str()));
        let next = rows.len();
        let index = locale.as_deref().map_or(next, |name| *pack_rows.entry(name.to_owned()).or_insert(next));
        if next == index {
            rows.push(from_locale(locale, &packages));
        }
        rows[index].default |= tag.eq_ignore_ascii_case(default);
        rows[index].tags.push(tag);
    }
    for pack in &installed {
        if !pack_rows.contains_key(&pack.locale) {
            rows.push(from_locale(Some(pack.locale.clone()), &packages));
        }
    }
    let folder = folder.map(str::trim).filter(|path| !path.is_empty());
    for row in &mut rows {
        let tag = row.primary_tag();
        let lang = ProofLang::from_tag(Some(tag));
        row.proofing = if lang.is_english() {
            Proofing::BuiltIn
        } else {
            let file = dictionary(tag);
            let from_folder = file.as_ref().is_some_and(|path| folder.is_some_and(|folder| path.starts_with(folder)));
            let offered = row.pack.as_deref().and_then(|locale| packages.get(locale)).is_some_and(|state| state.size.is_some());
            Proofing::for_tag(lang, from_folder, row.installed, file.is_some(), offered)
        };
    }
    rows
}

/// Dictionary file and any read error for one proofing language.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DictionaryFound {
    pub lang: ProofLang,
    pub file: Option<PathBuf>,
    pub error: Option<String>,
}

type DictionaryReport = (u64, Arc<[DictionaryFound]>);
static DICTIONARY_REPORT: RwLock<Option<DictionaryReport>> = RwLock::new(None);

pub fn dictionaries_found() -> Arc<[DictionaryFound]> {
    let revision = proof::dictionary_generation();
    {
        let cached = DICTIONARY_REPORT.read().unwrap_or_else(PoisonError::into_inner);
        if let Some((_, report)) = cached.as_ref().filter(|(cached, _)| *cached == revision) {
            return Arc::clone(report);
        }
    }
    let report: Arc<[DictionaryFound]> = proof::installed_dictionaries()
        .into_iter()
        .map(|(lang, file)| DictionaryFound { lang, file, error: proof::dictionary_load_error(lang) })
        .collect();
    if proof::dictionary_generation() == revision {
        let mut cached = DICTIONARY_REPORT.write().unwrap_or_else(PoisonError::into_inner);
        if let Some((_, other)) = cached.as_ref().filter(|(cached, _)| *cached == revision) {
            return Arc::clone(other);
        }
        *cached = Some((revision, Arc::clone(&report)));
    }
    report
}

pub fn unlisted(s: &Session) -> Vec<String> {
    if backend().is_none() || fetched() || !catalog().is_empty() {
        return Vec::new();
    }
    let installed = installed();
    let locales: HashSet<_> = installed.iter().map(|pack| pack.locale.as_str()).collect();
    let mut languages = HashSet::new();
    wanted_languages(s)
        .into_iter()
        .filter(|tag| {
            if normalize_tag(tag).is_none() {
                return false;
            }
            let lang = ProofLang::from_tag(Some(tag));
            !lang.is_english()
                && lang != ProofLang::Other
                && !pack_candidates(tag).iter().any(|locale| locales.contains(locale.as_str()))
                && proof::missing_dictionary(Some(tag)).is_some()
                && languages.insert(lang)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn candidates_put_regionless_variants_before_the_region() {
        assert_eq!(pack_candidates("ca_ES_VALENCIA"), ["ca-es-valencia", "ca-valencia", "ca-es", "ca"]);
        assert_eq!(pack_candidates("sr_Latn_RS"), ["sr-latn-rs", "sr-latn", "sr"]);
        assert_eq!(pack_candidates("nl--"), ["nl"]);
        assert!(pack_candidates("en-AU").is_empty());
    }
}
