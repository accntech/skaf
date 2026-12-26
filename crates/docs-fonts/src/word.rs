//! Choose an installed family for a Word run, then select the style.
//! A document may store a list of families. Exact matches take precedence
//! over substitutes even if the later family uses a legacy charset suffix.
use crate::{FaceRef, FontDb};
use skrifa::raw::TableProvider;
use std::{
    collections::HashMap,
    sync::{Mutex, PoisonError},
};

#[derive(Debug, Clone)]
pub struct Resolved {
    pub face: FaceRef,
    pub substituted: bool,
    /// The Office family that actually triggered this substitution.
    pub substituted_core: Option<&'static str>,
    pub synth_bold: bool,
    pub synth_italic: bool,
}

type Candidates = &'static [&'static str];
// Generic defaults use the same bundled faces on every platform.
const SANS: Candidates = &["Source Sans 3", "Inter"];
const SERIF: Candidates = &["Source Serif 4"];
const MONO: Candidates = &["JetBrains Mono"];

pub(crate) fn symbol_defaults() -> Candidates {
    if cfg!(target_os = "macos") {
        &["Apple Symbols", "Noto Sans Symbols 2", "Noto Sans Symbols2", "Segoe UI Symbol", "DejaVu Sans", "Source Sans 3"]
    } else if cfg!(windows) {
        &["Segoe UI Symbol", "Noto Sans Symbols 2", "Noto Sans Symbols2", "Apple Symbols", "DejaVu Sans", "Source Sans 3"]
    } else {
        &["Noto Sans Symbols 2", "Noto Sans Symbols2", "Apple Symbols", "Segoe UI Symbol", "DejaVu Sans", "Source Sans 3"]
    }
}

const PALATINO_GROUP: Candidates = &["Palatino Linotype", "Palatino", "Book Antiqua", "TeX Gyre Pagella", "P052", "URW Palladio L", "Palladio"];
const EQUIVALENTS: &[Candidates] = &[
    &["Calibri", "Carlito"],
    &["Cambria", "Caladea"],
    &["Arial", "Liberation Sans", "Helvetica", "Arimo"],
    &["Courier New", "Liberation Mono", "Cousine"],
    &["Times New Roman", "Liberation Serif", "Tinos"],
    PALATINO_GROUP,
    &["TH Sarabun New", "TH SarabunPSK"],
];

pub const CORE_METRIC_FONTS: [&str; 5] = ["Times New Roman", "Arial", "Courier New", "Calibri", "Cambria"];
pub fn core_metric_font(input: &str) -> Option<&'static str> {
    let plain = charset_base_family(input.trim());
    CORE_METRIC_FONTS.into_iter().filter(|family| family.len() == plain.len()).find(|family| family.eq_ignore_ascii_case(plain))
}
fn metric_twins(input: &str) -> impl Iterator<Item = &'static str> + '_ {
    let requested = input.trim();
    let other = move |name: &&str| !name.eq_ignore_ascii_case(requested);
    let group = EQUIVALENTS.iter().copied().find(|group| group.iter().any(|f| !other(f))).unwrap_or_default();
    group.iter().copied().filter(other)
}
fn names(input: &str) -> impl Iterator<Item = &str> + Clone {
    input.split(';').map(str::trim).filter(|s| !s.is_empty())
}
pub fn metric_compatible(input: &str, actual: &str) -> bool {
    let same = |candidate: &str| actual.trim().eq_ignore_ascii_case(candidate);
    names(input).map(charset_base_family).any(|name| same(name) || metric_twins(name).any(same))
}
pub fn charset_base_family(family: &str) -> &str {
    let Some((root, charset)) = family.trim_end().rsplit_once(' ') else { return family };
    let aliases = ["CE", "Cyr", "Tur", "Greek", "Baltic", "(Hebrew)", "(Vietnamese)", "(Arabic)"];
    if !root.is_empty() && aliases.iter().any(|value| value.eq_ignore_ascii_case(charset)) { root.trim_end() } else { family }
}
fn word_name(name: &str) -> &str {
    if name.trim().eq_ignore_ascii_case("Symbol (PCL6)") { "Symbol" } else { charset_base_family(name) }
}
pub fn symbol_font_metrics(input: &str) -> Option<(f64, f64)> {
    for name in names(input) {
        if name.eq_ignore_ascii_case("Wingdings") {
            return Some((0.899, 0.205));
        }
        if name.eq_ignore_ascii_case("Symbol") || name.eq_ignore_ascii_case("Symbol (PCL6)") {
            return Some((1.005, 0.216));
        }
    }
    None
}
pub fn symbol_line(input: &str, resolved: &Resolved) -> Option<(f64, f64)> {
    symbol_font_metrics(input).filter(|_| resolved.substituted || one_em(line_metrics(&resolved.face), resolved.face.units_per_em()))
}
fn one_em(line: (f64, f64), units: f64) -> bool {
    units > 0. && ((line.0 + line.1) / units - 1.).abs() < 0.005
}

#[derive(Copy, Clone, PartialEq, Eq)]
enum ScriptFallback {
    ThaiText,
    ThaiSerif,
    Hebrew,
    Khmer,
    Naskh,
    ArabicUi,
}
impl ScriptFallback {
    fn classify(key: &str) -> Option<Self> {
        use ScriptFallback::*;
        if matches!(key, "angsana new" | "angsanaupc" | "norasi" | "kinnari" | "jasmineupc" | "kodchiangupc" | "dilleniaupc" | "eucrosiaupc")
            || key.contains("thai") && key.contains("serif")
        {
            return Some(ThaiSerif);
        }
        if key.starts_with("th ")
            || key.ends_with("upc")
            || key.contains("thai")
            || matches!(
                key,
                "ayuthaya"
                    | "browallia new"
                    | "cordia new"
                    | "garuda"
                    | "krungthep"
                    | "laksaman"
                    | "leelawadee"
                    | "leelawadee ui"
                    | "leelawadee ui semilight"
                    | "loma"
                    | "purisa"
                    | "sathu"
                    | "sawasdee"
                    | "silom"
                    | "sukhumvit set"
                    | "thonburi"
                    | "tlwg mono"
                    | "tlwg typo"
                    | "tlwg typist"
                    | "umpush"
                    | "waree"
            )
        {
            return Some(ThaiText);
        }
        if key.contains("hebrew") || matches!(key, "david" | "miriam") {
            return Some(Hebrew);
        }
        if key.contains("khmer") || matches!(key, "angkor" | "battambang" | "bokor" | "content" | "dangrek" | "daunpenh" | "limon" | "moolboran") {
            return Some(Khmer);
        }
        if let Some(stem) = key.strip_prefix("ir") {
            match stem.strip_prefix(' ').unwrap_or(stem) {
                "badr" | "lotus" | "mitra" | "nazanin" | "zar" => return Some(Naskh),
                "homa" | "titr" => return Some(ArabicUi),
                _ => (),
            }
        }
        if key.starts_with("iransans") || key.starts_with("iranyekan") {
            return Some(ArabicUi);
        }
        match key.strip_prefix("b ").unwrap_or(key) {
            "nazanin" | "lotus" | "zar" | "mitra" | "badr" | "roya" | "yagut" => return Some(Naskh),
            "homa" | "koodak" | "titr" | "traffic" | "yekan" => return Some(ArabicUi),
            _ => (),
        }
        match key {
            "b compset"
            | "b nazanin bold"
            | "b lotus bold"
            | "traditional arabic"
            | "simplified arabic"
            | "arabic typesetting"
            | "sakkal majalla"
            | "adobe arabic"
            | "andalus"
            | "times new roman (arabic)" => Some(Naskh),
            "b jadid" | "b elham" | "b kamran" | "b davat" | "b ferdosi" | "iran sans" | "iran yekan" | "dana" | "estedad" | "dubai" | "aldhabi"
            | "urdu typesetting" | "arabic transparent" => Some(ArabicUi),
            _ => None,
        }
    }
    fn candidates(self) -> Candidates {
        use ScriptFallback::*;
        match self {
            Naskh => &["Noto Naskh Arabic", "XB Zar", "XB Niloofar", "Amiri", "Vazirmatn", "Noto Sans Arabic", "DejaVu Sans", "Source Serif 4"],
            ArabicUi => &["Vazirmatn", "Sahel", "Shabnam", "Samim", "Noto Sans Arabic", "Noto Naskh Arabic", "DejaVu Sans", "Source Sans 3"],
            Khmer if cfg!(windows) => &["Leelawadee UI", "Khmer UI", "DaunPenh", "MoolBoran", "Noto Sans Khmer"],
            Khmer if cfg!(target_os = "macos") => &["Khmer Sangam MN", "Khmer MN", "Noto Sans Khmer"],
            Khmer => &["Noto Sans Khmer", "Noto Serif Khmer"],
            Hebrew if cfg!(windows) => &["Noto Sans Hebrew", "David", "Miriam", "Segoe UI", "Arial", "Tahoma", "DejaVu Sans", "Source Sans 3"],
            Hebrew if cfg!(target_os = "macos") => &["Helvetica", "Noto Sans Hebrew", "Arial", "Tahoma", "Geeza Pro", "DejaVu Sans", "Source Sans 3"],
            Hebrew => &["Noto Sans Hebrew", "Segoe UI", "Arial", "Tahoma", "DejaVu Sans", "Source Sans 3"],
            ThaiSerif if cfg!(windows) => {
                &["Angsana New", "AngsanaUPC", "Noto Serif Thai", "Cordia New", "Leelawadee UI", "Tahoma", "Noto Sans Thai"]
            }
            ThaiSerif if cfg!(target_os = "macos") => &["Sathu", "Noto Serif Thai", "Thonburi", "Ayuthaya", "Krungthep", "Noto Sans Thai", "Tahoma"],
            ThaiSerif => &["Noto Serif Thai", "Norasi", "Kinnari", "Noto Sans Thai", "Laksaman", "Garuda", "Waree"],
            ThaiText if cfg!(windows) => &["Cordia New", "Leelawadee UI", "Leelawadee", "Tahoma", "Noto Sans Thai", "Browallia New", "Angsana New"],
            ThaiText if cfg!(target_os = "macos") => &["Thonburi", "Ayuthaya", "Sathu", "Krungthep", "Noto Sans Thai", "Tahoma"],
            ThaiText => &["Noto Sans Thai", "Laksaman", "Garuda", "Waree", "Tlwg Typo", "Loma", "Umpush", "Noto Serif Thai"],
        }
    }
}

fn monospaced(family: &str) -> bool {
    fn whole(s: &str) -> bool {
        ["code", "mono", "monospace", "monospaced"].iter().any(|word| word.eq_ignore_ascii_case(s))
    }
    fn joined(s: &str) -> bool {
        // Peel compound weight names before their shorter suffixes.
        let folded = s.to_ascii_lowercase();
        let mut stem = folded.as_str();
        let modifiers = [
            "ultracondensed",
            "extracondensed",
            "semicondensed",
            "extralight",
            "ultralight",
            "semilight",
            "semibold",
            "demibold",
            "extrabold",
            "condensed",
            "medium",
            "oblique",
            "regular",
            "italic",
            "heavy",
            "light",
            "black",
            "thin",
            "bold",
            "pro",
            "pl",
            "nl",
        ];
        while let Some(short) = modifiers.iter().find_map(|suffix| stem.strip_suffix(suffix)).filter(|p| !p.is_empty()) {
            stem = short;
        }
        if let Some(prefix) = stem.strip_suffix("code") {
            return matches!(prefix, "fira" | "source" | "jetbrains" | "cascadia" | "lilex" | "maple" | "intelone");
        }
        stem.ends_with("monospaced") || stem.ends_with("monospace") || stem.ends_with("mono") && !stem.ends_with("kimono")
    }
    family.split(|c: char| !c.is_ascii_alphanumeric()).filter(|piece| !piece.is_empty()).any(|word| {
        let items = word.as_bytes();
        let mut start = 0;
        for i in 1..items.len() {
            if items[i].is_ascii_uppercase() && (!items[i - 1].is_ascii_uppercase() || items.get(i + 1).is_some_and(u8::is_ascii_lowercase)) {
                if whole(&word[start..i]) {
                    return true;
                }
                start = i;
            }
        }
        whole(&word[start..]) || joined(word)
    })
}
fn text_serif(key: &str) -> bool {
    matches!(
        key,
        "cambria"
            | "cambria math"
            | "georgia"
            | "garamond"
            | "constantia"
            | "baskerville old face"
            | "century"
            | "century schoolbook"
            | "bookman old style"
            | "sitka text"
            | "sitka"
            | "aptos serif"
    )
}

fn recommendations(original: &str) -> (Candidates, bool) {
    let lower;
    let key = if original.as_bytes().iter().any(u8::is_ascii_uppercase) {
        lower = original.to_ascii_lowercase();
        lower.as_str()
    } else {
        original
    };
    if let Some(script) = ScriptFallback::classify(key) {
        return (script.candidates(), true);
    }
    let specific: Candidates = match key {
        "symbol" | "webdings" | "wingdings" | "wingdings 2" | "wingdings 3" | "segoe ui symbol" => symbol_defaults(),
        "courier" | "courier new" | "cascadia mono" | "cascadia code" | "lucida console" | "consolas" => MONO,
        "times" | "times new roman" => &["Liberation Serif", "Tinos", "Times", "Source Serif 4"],
        "arial unicode ms" => &["Arial", "Liberation Sans", "Arimo", "Helvetica", "Helvetica Neue", "Source Sans 3"],
        "arial" | "arial nova" | "helvetica" => &["Liberation Sans", "Arimo", "Helvetica", "Helvetica Neue", "Source Sans 3"],
        "book antiqua" | "palatino" | "palatino linotype" => {
            static CHOICES: std::sync::LazyLock<Vec<&str>> = std::sync::LazyLock::new(|| [PALATINO_GROUP, SERIF].concat());
            &CHOICES
        }
        _ if (key == "aptos" || key.starts_with("aptos ")) && !key.contains("mono") && !key.contains("serif") => {
            &["Inter", "Carlito", "Helvetica Neue", "Arial", "Liberation Sans", "Noto Sans", "DejaVu Sans", "Source Sans 3"]
        }
        _ if text_serif(key) => return (SERIF, false),
        _ if monospaced(original) => return (MONO, false),
        _ if key.contains("serif") && !key.contains("sans") => return (SERIF, false),
        _ => return (SANS, false),
    };
    (specific, true)
}
fn substitutes_by_name(input: &str) -> (Candidates, bool) {
    if !input.contains(';') {
        return recommendations(input);
    }
    names(input).map(recommendations).find(|&(group, explicit)| explicit || group != SANS).unwrap_or((SANS, false))
}
fn substitutes(input: &str) -> Candidates {
    substitutes_by_name(input).0
}
pub fn uses_generic_serif_or_monospace_fallback(input: &str) -> bool {
    let alternatives = substitutes(charset_base_family(input));
    [MONO, SERIF].contains(&alternatives)
}
pub fn has_own_substitutes(input: &str) -> bool {
    let family = charset_base_family(input);
    if has_named_substitutes(family) {
        return true;
    }
    family.len() <= "baskerville old face".len() && text_serif(&family.to_ascii_lowercase())
}
pub fn has_installed_substitute(input: &str) -> bool {
    installed(input, FontDb::global)
}
pub fn has_installed_substitute_in(db: &FontDb, input: &str) -> bool {
    installed(input, || db)
}
fn installed<'a>(input: &str, fonts: impl FnOnce() -> &'a FontDb) -> bool {
    let name = charset_base_family(input);
    has_own_substitutes(name) && substitute(fonts(), name).is_some()
}

#[derive(Default, Clone, Copy)]
struct ListClass {
    named: bool,
    thai: bool,
}
type ClassMap = HashMap<(u64, usize), (String, ListClass)>;
fn list_class_cache() -> &'static Mutex<ClassMap> {
    static MAP: std::sync::LazyLock<Mutex<ClassMap>> = std::sync::LazyLock::new(Default::default);
    &MAP
}
fn thai(name: &str) -> bool {
    matches!(ScriptFallback::classify(&name.trim().to_ascii_lowercase()), Some(ScriptFallback::ThaiSerif | ScriptFallback::ThaiText))
}
fn list_class(input: &str) -> ListClass {
    let memo = (input.len() <= LIST_KEY_MAX).then(|| family_list_key(input));
    if let Some(key) = memo
        && let Some((original, class)) = list_class_cache().lock().unwrap_or_else(PoisonError::into_inner).get(&key)
        && original == input
    {
        return *class;
    }
    let mut class = ListClass::default();
    for candidate in names(input) {
        class.thai = class.thai || thai(candidate);
        class.named = class.named || recommendations(charset_base_family(candidate)).1;
        if class.thai && class.named {
            break;
        }
    }
    if let Some(key) = memo {
        let mut index = list_class_cache().lock().unwrap_or_else(PoisonError::into_inner);
        if index.len() >= LIST_CACHE_MAX {
            index.clear();
        }
        index.insert(key, (input.into(), class));
    }
    class
}
pub fn is_thai_family(name: &str) -> bool {
    if name.contains(';') { list_class(name).thai } else { thai(name) }
}
pub fn has_named_substitutes(name: &str) -> bool {
    if name.as_bytes().contains(&b';') {
        return list_class(name).named;
    }
    let (_, explicit) = recommendations(charset_base_family(name));
    explicit
}

fn substitute(db: &FontDb, name: &str) -> Option<&'static str> {
    if let Some(exact) = metric_twins(name).find(|family| db.has_family(family)) {
        return Some(exact);
    }
    let mut sources = substitutes(name).iter().copied().filter(|family| db.has_family(family));
    if !is_thai_family(name) {
        return sources.next();
    }
    let mut available = None;
    let mut native = None;
    for candidate in sources {
        available.get_or_insert(candidate);
        let regular = db.face(candidate, "Regular");
        if !regular.named(candidate) || !regular.covers('น') {
            continue;
        }
        if "Az09".chars().all(|c| regular.covers(c)) {
            return Some(candidate);
        }
        native.get_or_insert(candidate);
    }
    native.or(available)
}
fn style_name(bold: bool, italic: bool) -> &'static str {
    [["Regular", "Italic"], ["Bold", "Bold Italic"]][usize::from(bold)][usize::from(italic)]
}

// A cached lookup must never be the last owner of a removed font. The
// catalog and live layout objects own the data. A stale hit simply misses.
struct CachedFace {
    face: std::sync::Weak<crate::FontFace>,
    bold: bool,
    italic: bool,
    substituted: bool,
    core: Option<&'static str>,
}

impl CachedFace {
    fn new(r: &Resolved) -> Self {
        Self { face: r.face.downgrade(), bold: r.synth_bold, italic: r.synth_italic, substituted: r.substituted, core: r.substituted_core }
    }

    fn get(&self) -> Option<Resolved> {
        Some(Resolved {
            face: FaceRef::upgrade(&self.face)?,
            synth_bold: self.bold,
            synth_italic: self.italic,
            substituted: self.substituted,
            substituted_core: self.core,
        })
    }
}

// Borrow the family name on hits. The four style combinations share a key.
const FAMILY_CACHE_MAX: usize = 4096;
const FAMILY_KEY_MAX: usize = 256;
const LIST_CACHE_MAX: usize = 256;
const LIST_KEY_MAX: usize = 8192;
const MAX_DIRECT_CANDIDATE_PROBES: usize = 32;

fn family_list_key(input: &str) -> (u64, usize) {
    use std::hash::{BuildHasher, RandomState};
    static HASHER: std::sync::LazyLock<RandomState> = std::sync::LazyLock::new(RandomState::new);
    (HASHER.hash_one(input), input.len())
}

#[derive(Debug, Clone)]
struct FamilyChoice {
    name: String,
    substituted: bool,
    source: Option<&'static str>,
}
impl FamilyChoice {
    fn direct(found: &str) -> Self {
        Self { name: found.into(), substituted: false, source: None }
    }
    fn replacement(original: &str, actual: &str) -> Self {
        Self { name: actual.into(), source: core_metric_font(original), substituted: true }
    }
    fn render(&self, db: &FontDb, bold: bool, italic: bool) -> Resolved {
        let face = db.face(&self.name, style_name(bold, italic));
        let synth_italic = italic && !face.italic;
        let synth_bold = bold && face.weight < 600.;
        Resolved { face: FaceRef::of(&face), synth_bold, synth_italic, substituted: self.substituted, substituted_core: self.source }
    }
}

fn select_family(db: &FontDb, input: &str) -> FamilyChoice {
    if !input.contains(';') {
        if db.has_family(input) {
            return FamilyChoice::direct(input);
        }
        let root = word_name(input);
        if root != input && db.has_family(root) {
            return FamilyChoice::direct(root);
        }
        let actual = substitute(db, root).unwrap_or(crate::FALLBACK_FAMILY);
        return FamilyChoice::replacement(root, actual);
    }
    // Borrow one immutable snapshot, also for a private preview database.
    // An exact name can appear far beyond the direct lookup allowance.
    let known = db.family_set();
    let candidates = names(input).filter(|name| name.len() <= FAMILY_KEY_MAX);
    let mut remaining = MAX_DIRECT_CANDIDATE_PROBES;
    let mut available = |name: &str| {
        if known.contains(&name.to_ascii_lowercase()) {
            return true;
        }
        if remaining == 0 {
            return false;
        }
        remaining -= 1;
        db.has_family(name)
    };
    for candidate in candidates.clone() {
        let root = word_name(candidate);
        if available(candidate) {
            return FamilyChoice::direct(candidate);
        }
        if root != candidate && available(root) {
            return FamilyChoice::direct(root);
        }
    }
    let primary = candidates.map(word_name);
    for name in primary.clone() {
        let peer = if thai(name) {
            substitute(db, name)
        } else {
            metric_twins(name).find(|twin| known.contains(&twin.to_ascii_lowercase()) || db.has_family(twin))
        };
        if let Some(actual) = peer {
            return FamilyChoice::replacement(name, actual);
        }
    }
    for name in primary.clone() {
        let (options, explicit) = recommendations(name);
        if (explicit || options != SANS)
            && let Some(actual) = substitute(db, name)
        {
            return FamilyChoice::replacement(name, actual);
        }
    }
    let first = primary.into_iter().next().unwrap_or_default();
    let last = if first.is_empty() { None } else { substitute(db, first) };
    FamilyChoice::replacement(first, last.unwrap_or(crate::FALLBACK_FAMILY))
}

#[derive(Default)]
struct StyleSet {
    choice: Option<FamilyChoice>,
    styles: [Option<CachedFace>; 4],
}
#[derive(Default)]
struct SelectionCache {
    generation: u64,
    families: HashMap<String, StyleSet>,
    lists: HashMap<String, StyleSet>,
}
fn selection_cache() -> std::sync::MutexGuard<'static, SelectionCache> {
    static INSTANCE: std::sync::LazyLock<Mutex<SelectionCache>> = std::sync::LazyLock::new(Default::default);
    INSTANCE.lock().unwrap_or_else(PoisonError::into_inner)
}
impl SelectionCache {
    fn group(&mut self, long: bool) -> &mut HashMap<String, StyleSet> {
        if long { &mut self.lists } else { &mut self.families }
    }
}
pub fn resolve_in(db: &FontDb, input: &str, bold: bool, italic: bool) -> Resolved {
    if !db.is_global() {
        return select_family(db, input).render(db, bold, italic);
    }
    resolve(input, bold, italic)
}
pub(crate) fn resolve_with_db(db: &FontDb, input: &str, bold: bool, italic: bool) -> Resolved {
    select_family(db, input).render(db, bold, italic)
}

pub fn resolve(input: &str, bold: bool, italic: bool) -> Resolved {
    let db = FontDb::global();
    let large = input.len() > FAMILY_KEY_MAX;
    if large && (input.len() > LIST_KEY_MAX || !input.contains(';')) {
        return resolve_with_db(db, input, bold, italic);
    }
    let version = db.generation();
    let index = usize::from(bold) * 2 + usize::from(italic);
    // Font discovery can block. Never hold the selection cache while it runs.
    let prior = {
        let mut cache = selection_cache();
        if cache.generation != version {
            cache.families.clear();
            cache.lists.clear();
            cache.generation = version;
        }
        let row = cache.group(large).get(input);
        if let Some(face) = row.and_then(|set| set.styles[index].as_ref()).and_then(CachedFace::get) {
            return face;
        }
        row.and_then(|set| set.choice.as_ref()).cloned()
    };
    let family = prior.unwrap_or_else(|| select_family(db, input));
    let result = family.render(db, bold, italic);
    let mut cache = selection_cache();
    if version == cache.generation && version == db.generation() {
        let map = cache.group(large);
        let capacity = if large { LIST_CACHE_MAX } else { FAMILY_CACHE_MAX };
        if map.len() >= capacity && !map.contains_key(input) {
            map.clear();
        }
        let entry = map.entry(input.to_owned()).or_default();
        entry.choice = Some(family);
        entry.styles[index] = Some(CachedFace::new(&result));
    }
    result
}

fn hhea_line(top: i16, bottom: i16, gap: i16) -> (f64, f64) {
    let height = i32::from(top) + i32::from(gap).max(0);
    (height.into(), bottom.unsigned_abs().into())
}
fn borrowed_line(requested: &str, em: f64) -> Option<(f64, f64)> {
    let name = requested.trim();
    let scale = em / 2048.;
    if name.eq_ignore_ascii_case("Times") {
        Some((1912. * scale, 443. * scale))
    } else if name.eq_ignore_ascii_case("Courier") {
        Some((1705. * scale, 615. * scale))
    } else {
        None
    }
}

pub fn line_metrics(face: &crate::FontFace) -> (f64, f64) {
    let measure = || {
        if let Some(pair) = borrowed_line(&face.family, face.upem) {
            return Some(pair);
        }
        let font = face.skrifa()?;
        let valid = |(a, d): (f64, f64)| a > 0. && a + d <= 2. * face.upem;
        if let Ok(header) = font.hhea() {
            let pair = hhea_line(header.ascender().to_i16(), header.descender().to_i16(), header.line_gap().to_i16());
            if valid(pair) {
                return Some(pair);
            }
        }
        let metrics = font.os2().ok()?;
        let win = (metrics.us_win_ascent().into(), metrics.us_win_descent().into());
        valid(win).then_some(win)
    };
    *face.line_metrics.get_or_init(|| measure().unwrap_or((face.ascent.max(1.), face.descent.abs())))
}

#[cfg(test)]
mod tests {
    use super::*;
    fn regular(input: &str) -> Resolved {
        resolve(input, false, false)
    }
    fn install(fonts: &FontDb, name: &str) {
        let input = crate::bundled()[0].to_vec();
        assert_eq!(fonts.add_document_fonts(vec![(input, name.into())]), 1);
    }
    #[test]
    fn metrics_in_design_units() {
        for (a, b, gap, total, depth) in
            [(1825, -443, 87, 1912., 443.), (1536, -512, 452, 1988., 512.), (1000, -300, -50, 1000., 300.), (1000, i16::MIN, 0, 1000., 32768.)]
        {
            assert_eq!(hhea_line(a, b, gap), (total, depth));
        }
        for name in ["Courier New", "Hoefler Text", "Times New Roman", "Helvetica", "Palatino", ""] {
            assert!(borrowed_line(name, 2048.).is_none());
        }
        for (name, top, bottom) in [(" Times ", 1912., 443.), ("courier", 1705., 615.)] {
            for em in [1000., 2048.] {
                assert_eq!(borrowed_line(name, em), Some((top * em / 2048., bottom * em / 2048.)));
            }
        }
        assert!(one_em(hhea_line(1436, -612, 0), 2048.));
        for (ascent, descent, em) in [(1005., 216., 1000.), (899., 211., 1000.), (0., 0., 0.)] {
            assert!(!one_em((ascent, descent), em));
        }
    }
    #[test]
    fn repertoire_and_metric_compatibility_are_separate() {
        for &group in EQUIVALENTS {
            for &requested in group {
                for &actual in group {
                    assert!(metric_compatible(requested, actual));
                }
                let selected = regular(requested);
                if selected.substituted && metric_twins(requested).any(|other| FontDb::global().has_family(other)) {
                    assert!(metric_compatible(requested, &selected.face.family));
                }
            }
        }
        assert!(metric_twins("arial").eq(["Liberation Sans", "Helvetica", "Arimo"]));
        for (a, b) in [
            (" arial ", "Liberation Sans"),
            ("Arial CE", "Helvetica"),
            ("Calibri", "Carlito"),
            ("Book Antiqua", "TeX Gyre Pagella"),
            ("Open Sans;Arial", "Liberation Sans"),
            ("Liberation Sans;Arial", "Helvetica"),
            ("TH Sarabun New", "TH SarabunPSK"),
        ] {
            assert!(metric_compatible(a, b), "{a} -> {b}");
        }
        for (a, b) in [
            ("TH SarabunPSK", "Noto Sans Thai"),
            ("Times New Roman", "Times"),
            ("Open Sans", "Carlito"),
            ("Open Sans;Arial", "Carlito"),
            ("Calibri", "Helvetica Neue"),
            ("Arial", "Source Sans 3"),
        ] {
            assert!(!metric_compatible(a, b));
        }
    }
    #[test]
    fn named_families_and_script_suffixes() {
        for (input, base) in [
            ("Times New Roman Cyr", "Times New Roman"),
            ("Arial CYR", "Arial"),
            ("Arial (Hebrew)", "Arial"),
            ("Courier New CE", "Courier New"),
            ("Cyr", "Cyr"),
            ("Calibri", "Calibri"),
        ] {
            assert_eq!(charset_base_family(input), base);
            assert_eq!(substitutes(charset_base_family(input)), substitutes(base));
        }
        for label in ["Times New Roman", "Times New Roman Cyr", "Courier New", "Palatino Linotype", "Symbol", "Arial"] {
            assert!(has_named_substitutes(label));
            assert!(has_own_substitutes(label));
        }
        for label in ["times", "Book Antiqua", "David", "Wingdings", "Georgia", "Cambria"] {
            assert!(has_own_substitutes(label));
        }
        for label in ["Cambria", "Georgia", "Brand Serif", "No Such Brand Font"] {
            assert!(!has_named_substitutes(label));
        }
        for label in ["No Such Brand Font", "NewCenturySchlbk", "", "Brand Serif", "Foo Mono", "Source Code Pro"] {
            assert!(!has_own_substitutes(label));
            assert!(!has_installed_substitute(label));
        }
        let global = FontDb::global();
        for label in ["Times New Roman", "Book Antiqua", "Wingdings", "Courier New"] {
            assert_eq!(has_installed_substitute(label), substitutes(label).iter().any(|name| global.has_family(name)));
        }
    }
    #[test]
    fn office_family_rankings() {
        for family in ["Aptos", "Aptos Display", "Aptos Narrow"] {
            assert_eq!(substitutes(family)[0], "Inter");
            assert!(!metric_compatible(family, "Inter"));
        }
        for family in ["Aptos Mono", "Aptos Serif"] {
            assert_ne!(substitutes(family)[0], "Inter");
        }
        for label in ["Palatino Linotype", "Book Antiqua", "palatino"] {
            assert!(substitutes(label).starts_with(PALATINO_GROUP));
            assert!(substitutes(label).ends_with(SERIF));
        }
        for (name, expected) in [("Georgia", "Source Serif 4"), ("Calibri", "Source Sans 3"), ("Cascadia Code", "JetBrains Mono")] {
            assert_eq!(substitutes(name)[0], expected);
        }
        assert_eq!(metric_twins("Calibri").next(), Some("Carlito"));
        assert_eq!(metric_twins("Cambria").next(), Some("Caladea"));
        for name in ["Arial Unicode MS", "ARIAL UNICODE MS"] {
            let (first, others) = substitutes(name).split_first().unwrap();
            assert_eq!(*first, "Arial");
            assert_eq!(others, substitutes("Arial"));
        }
    }
    #[test]
    fn synthetic_styles_only_fill_gaps() {
        assert!(regular("Skaf Absent Family 852").substituted);
        let serif = resolve("Source Serif 4", true, false);
        assert!(!serif.substituted && !serif.synth_bold);
        let (a, d) = line_metrics(&serif.face);
        assert!(a > 0. && d >= 0.);
        for bold in [true, false] {
            for italic in [true, false] {
                let result = resolve("Inter Medium", bold, italic);
                assert_eq!((&*result.face.family, &*result.face.style), ("Inter", "Medium"));
                assert_eq!((result.substituted, result.synth_bold, result.synth_italic), (false, bold, italic));
            }
        }
        let mono = resolve("JetBrains Mono", true, true);
        assert!(mono.synth_bold && mono.synth_italic);
    }
    #[test]
    fn symbol_aliases_supply_symbol_metrics() {
        let alias = "Symbol (PCL6)";
        let plain = regular("Symbol");
        let chosen = regular(alias);
        assert_eq!(symbol_font_metrics(alias), Some((1.005, 0.216)));
        assert_eq!(symbol_font_metrics("Symbol"), symbol_font_metrics(alias));
        assert!(symbol_font_metrics("Arial").is_none());
        assert!(symbol_line("Arial", &regular("Arial")).is_none());
        if plain.substituted {
            assert_eq!(symbol_line("Symbol", &plain), symbol_font_metrics("Symbol"));
        }
        if FontDb::global().has_family(alias) {
            assert!(!chosen.substituted);
            assert_eq!(chosen.face.id(), FontDb::global().face(alias, "Regular").id());
        } else {
            assert_eq!((chosen.face, chosen.substituted), (plain.face, plain.substituted));
        }
        for family in ["Wingdings", "Wingdings 3", "Wingdings 2", "Webdings", "Symbol"] {
            assert!(substitutes(family).contains(&"Noto Sans Symbols 2"));
        }
    }
    #[test]
    fn match_scripts_before_latin_styles() {
        for label in ["David", "Miriam", "Arial Hebrew", "Calibri Hebrew", "Noto Sans Hebrew", "SomeFont Hebrew"] {
            assert!(substitutes(label).contains(&"Noto Sans Hebrew"));
            if cfg!(windows) {
                assert!(substitutes(label).contains(&"David"));
            }
        }
        for suffix in ["OS Bokor", "OS Battambang", "Mool1", "OS Muol Light"] {
            assert!(substitutes(&format!("Khmer {suffix}")).iter().any(|choice| choice.contains("Khmer")));
        }
        for label in ["B Nazanin", "IRLotus", "Traditional Arabic"] {
            assert_eq!(substitutes(label)[0], "Noto Naskh Arabic");
        }
        for label in ["B Yekan", "IRANSansWeb", "Dana"] {
            assert_eq!(substitutes(label)[0], "Vazirmatn");
        }
    }

    #[test]
    fn thai_family_coverage_and_style() {
        let tags = [
            "TH Sarabun New",
            "TH SarabunPSK",
            "TH Niramit AS",
            "Noto Sans Thai",
            "Leelawadee",
            "Leelawadee UI",
            "Cordia New",
            "Browallia New",
            "Angsana New",
        ];
        let upc = ["Browallia", "Cordia", "Jasmine", "Lily", "Angsana", "Dillenia", "Eucrosia", "Freesia", "Iris", "Kodchiang"]
            .map(|root| format!("{root}UPC"));
        for label in tags.into_iter().chain(upc.iter().map(String::as_str)) {
            let choices = substitutes(label);
            assert!(is_thai_family(label) && choices.iter().any(|s| s.contains("Thai")));
            assert!(choices.iter().all(|&s| !matches!(s, "Caladea" | "Carlito")));
        }
        for label in ["Arial", "Tahoma", "David", "Calibri"] {
            assert!(!is_thai_family(label));
        }
        for (label, expected) in [("Angsana New", "Noto Serif Thai"), ("TH Sarabun New", "Noto Sans Thai")] {
            assert_eq!(substitutes(label).iter().find(|s| s.starts_with("Noto ")), Some(&expected));
        }
        let fonts = FontDb::global();
        for family in ["BrowalliaUPC", "Cordia New", "TH Sarabun New", "Angsana New"] {
            if fonts.has_family(family) {
                continue;
            }
            let found = regular(family);
            if !found.face.covers('น') {
                continue;
            }
            assert!(found.substituted);
            let mixed = substitutes(family).iter().any(|name| {
                if !fonts.has_family(name) {
                    return false;
                }
                let font = fonts.face(name, "Regular");
                font.named(name) && "นD5".chars().all(|c| font.covers(c))
            });
            for c in "[D]น้ำค่ำปั้นฝั่งปู่๑๒๓๔๕๖๗๘๙๐฿1,250.50".chars().filter(|c| mixed || ('ก'..='๿').contains(c))
            {
                assert!(found.face.covers(c), "{family} {c}");
            }
        }
        if fonts.has_family("Thonburi") {
            let font = fonts.face("Thonburi", "Regular");
            let tone = |text: &str| {
                let glyph = *crate::shape(&font, text, &[], std::convert::identity).last().unwrap();
                (glyph.gid, glyph.offset[1])
            };
            assert_ne!(tone("ป่"), tone("ปั่"));
        }
    }
    #[test]
    fn substitution_notice_tracks_the_deciding_candidate() {
        let db = FontDb::test_fonts();
        let choose = |input: &str| {
            let result = resolve_in(&db, input, false, false);
            (result.face.family.clone(), result.substituted, result.substituted_core)
        };
        let exact = choose("Arial;Source Sans 3");
        assert_eq!(exact, ("Source Sans 3".into(), false, None));
        assert_eq!(choose("Arial;Absent"), (exact.0, true, Some("Arial")));
        install(&db, "Caladea");
        assert_eq!(choose("Arial;Cambria"), ("Caladea".into(), true, Some("Cambria")));
        install(&db, "Helvetica");
        assert_eq!(choose("Arial"), ("Helvetica".into(), true, Some("Arial")));
        assert_eq!(core_metric_font(" Arial CE "), Some("Arial"));
        assert_eq!(core_metric_font("Helvetica"), None);
        for family in ["Arial", "Times New Roman"] {
            install(&db, family);
            assert_eq!(choose(family), (family.into(), false, None));
        }
        assert_eq!(choose("Arial;Source Sans 3"), ("Arial".into(), false, None));
    }

    #[test]
    fn fallback_lists_prioritize_exact_then_script_then_metric() {
        let db = FontDb::global();
        if let Some(first) = ["Liberation Sans", "Arial"].into_iter().find(|n| db.has_family(n)) {
            let actual = regular("Liberation Sans;Arial");
            assert_eq!(actual.face.family, first);
            assert!(!actual.substituted);
        }
        let missing = "Skaf Missing Sans";
        if !db.has_family("Times New Roman") {
            let times = regular(&format!("{missing};Times New Roman"));
            assert!(times.substituted);
            assert!(times.face.family.contains("Serif") || matches!(times.face.family.as_str(), "Times" | "Tinos"));
        }
        let serif = regular("NonExistentSansFace123;NonExistentSerifFace123");
        assert!(serif.substituted);
        assert!(
            serif.face.family.contains("Serif")
                || matches!(serif.face.family.as_str(), "Times" | "Times New Roman" | "Tinos" | "Caladea" | "Georgia")
        );
        let local = FontDb::test_fonts();
        install(&local, "Helvetica");
        let alias = substitutes("Cordia New")[0];
        install(&local, alias);
        for thai in ["Cordia New", "NonExistentThaiUPC"] {
            let outcome = resolve_in(&local, &format!("{thai};Arial"), false, false);
            assert!(outcome.substituted);
            assert_eq!(outcome.face.family, alias);
        }
    }
    fn long_list(last: &str, count: usize) -> String {
        let mut names = String::new();
        for index in 0..count {
            names.push_str(&format!("Unknown candidate {index};"));
        }
        names.push_str(last);
        names
    }
    #[test]
    fn list_and_name_caches_have_separate_budgets() {
        let private = FontDb::test_fonts();
        for size in [1, MAX_DIRECT_CANDIDATE_PROBES + 8, 120] {
            let raw = long_list("Source Serif 4", size);
            for db in [FontDb::global(), &private] {
                let lookup = || resolve_in(db, &raw, false, false);
                let chosen = lookup();
                assert!(!chosen.substituted);
                assert_eq!(chosen.face.family, "Source Serif 4");
                assert_eq!(lookup().face, chosen.face);
            }
        }
        let thai = long_list("TH Sarabun New", 200);
        let latin = long_list("Times New Roman", 200);
        assert!(is_thai_family(&thai) && has_named_substitutes(&latin));
        assert!(is_thai_family(&thai) && !is_thai_family(&latin));
        assert!(list_class_cache().lock().unwrap().len() >= 2);
        for id in 0..FAMILY_CACHE_MAX + 50 {
            regular(&format!("Skaf unavailable {id}"));
        }
        regular(&"x".repeat(10000));
        let cache = selection_cache();
        assert!(cache.families.len() <= FAMILY_CACHE_MAX);
        assert!(cache.families.keys().all(|name| name.len() <= FAMILY_KEY_MAX));
        assert!(cache.lists.len() <= LIST_CACHE_MAX);
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn private_catalog_can_resolve_a_late_postscript_alias() {
        use crate::fontdb::tests::sysfonts::renamed_to;
        let root = std::env::temp_dir().join(format!("skaf-postscript-{}-{:?}", std::process::id(), std::thread::current().id()));
        std::fs::create_dir(&root).unwrap();
        let family = "Sysfont Alias";
        let raw = renamed_to("SourceSans3-Regular.ttf", family);
        let alias = "SysfontAliasRegular";
        let mut tables = crate::fontdb::user::tests::tables(&raw);
        let (_, table) = tables.iter_mut().find(|entry| entry.0 == *b"name").unwrap();
        for width in [1, 2] {
            let code = |s: &str| if width == 1 { s.as_bytes().to_vec() } else { s.encode_utf16().flat_map(u16::to_be_bytes).collect() };
            let old = code("SourceSans3-Regular");
            let new = code(alias);
            for offset in 0..=table.len() - old.len() {
                if table[offset..].starts_with(&old) {
                    table[offset..offset + old.len()].copy_from_slice(&new);
                }
            }
        }
        let path = root.join("Alias.ttf");
        std::fs::write(&path, crate::fontdb::mini_font(&tables)).unwrap();
        let db = FontDb::with_font_dirs(vec![root.clone()]);
        assert!(db.has_family(alias));
        assert!(!db.is_loaded(alias));
        assert!(!db.families().iter().any(|f| f.eq_ignore_ascii_case(alias)));
        let result = resolve_in(&db, &long_list(alias, MAX_DIRECT_CANDIDATE_PROBES + 8), false, false);
        std::fs::remove_file(path).unwrap();
        std::fs::remove_dir(root).unwrap();
        assert_eq!(result.face.family, family);
        assert!(!result.substituted);
    }
    #[test]
    fn identify_monospace_names_at_word_and_suffix_boundaries() {
        for name in [
            "Fira Code",
            "Source Code Pro",
            "JetBrains Mono",
            "Noto Sans Mono",
            "Monospace",
            "DejaVuSansMono",
            "SourceCodePro",
            "SFMono-Regular",
            "UbuntuMono",
            "FiraCode",
            "JetBrainsMonoNL",
            "JetBrainsMonoNLBold",
        ] {
            for spelling in [name.into(), name.to_ascii_uppercase(), name.to_ascii_lowercase()] {
                assert!(uses_generic_serif_or_monospace_fallback(&spelling), "{spelling}");
                assert_eq!(substitutes(&spelling), MONO);
            }
        }
        for base in ["jetbrainsmono", "ubuntumono", "sourcecodepro", "robotomono", "cascadiacode", "cascadiamono"] {
            for suffix in [
                "semibold",
                "demibold",
                "extrabold",
                "extralight",
                "ultralight",
                "semilight",
                "extralightitalic",
                "heavy",
                "heavyitalic",
                "condensed",
                "semicondensed",
                "extracondensed",
                "ultracondensed",
                "pl",
                "nl",
                "nlbold",
            ] {
                let key = format!("{base}{suffix}");
                assert_eq!(substitutes(&key), MONO, "{key}");
                assert_eq!(substitutes(&key.to_uppercase()), MONO, "{key}");
            }
        }
        // A fragment like “mono” inside a family name is not a standalone
        // classification, even when producers append an unspaced weight.
        for stem in ["Kimono", "Unicode", "Monotype", "Barcode", "Paperclipcode"] {
            for suffix in ["", "Heavy", "Condensed", "PL", "NL", "Semilight", "Ultralight"] {
                let joined = format!("{stem}{suffix}");
                for spelling in [joined.to_ascii_lowercase(), joined.to_ascii_uppercase()] {
                    assert!(!uses_generic_serif_or_monospace_fallback(&spelling), "{spelling}");
                    assert_eq!(substitutes(&spelling), SANS, "{spelling}");
                }
            }
        }
        for name in [
            "Kimono",
            "Unicode",
            "Monotype",
            "Barcode",
            "Lucida Sans Unicode",
            "Monotype Corsiva",
            "Free 3 of 9 Barcode",
            "lucidasansunicodeextralight",
            "monotypecorsivaultralight",
            "free3of9barcodesemilight",
            "Arial Condensed",
            "Gill Sans Heavy",
            "helveticaneuecondensed",
        ] {
            for spelling in [name.to_lowercase(), name.to_uppercase(), name.to_owned()] {
                assert!(!uses_generic_serif_or_monospace_fallback(&spelling));
                assert_eq!(substitutes(&spelling), SANS, "{spelling}");
            }
        }
    }
}

#[cfg(test)]
mod memory_tests {
    use super::*;

    #[test]
    fn oversized_fallback_lists_are_resolved_without_retaining_input() {
        let names = format!("{};Source Serif 4", "Unknown;".repeat(2048));
        let key = family_list_key(&names);
        let chosen = resolve(&names, false, false);
        assert_eq!(chosen.face.family, "Source Serif 4");
        let _ = list_class(&names);
        assert!(!list_class_cache().lock().unwrap().contains_key(&key));
        let lists = selection_cache();
        assert!(!lists.lists.contains_key(&names));
        assert!(!lists.families.contains_key(&names));
    }

    #[test]
    fn memoizing_styles_does_not_add_a_strong_owner() {
        let local = FontDb::with_font_dirs(Vec::new());
        let choice = resolve_in(&local, "Source Sans 3", true, true);
        let memo = CachedFace::new(&choice);
        assert_eq!(memo.get().unwrap().face, choice.face);
        drop(local);
        drop(choice);
        assert!(memo.get().is_none());
    }
}
