//! Resolve a document language hint against the scripts actually present in one sentence.
const HINTS: [&str; 8] = ["ru", "el", "ar", "he", "th", "ko", "ja", "zh"];

pub fn detect_language(text: &str) -> Option<&'static str> {
    if text.is_ascii() {
        return None;
    }
    let mut scores = [0; HINTS.len()];
    let mut letters = 0usize;
    let mut uk = false;
    for ch in text.chars() {
        if !ch.is_alphabetic() {
            continue;
        }
        letters += 1;
        let bucket = match ch as u32 {
            0x370..=0x3ff | 0x1f00..=0x1fff => 1,
            0x400..=0x52f | 0x1c80..=0x1c8f | 0x2de0..=0x2dff | 0xa640..=0xa69f => {
                uk |= "ҐЄІЇґєїі".contains(ch);
                0
            }
            0x590..=0x5ff | 0xfb1d..=0xfb4f => 3,
            0x600..=0x6ff | 0x750..=0x77f | 0x8a0..=0x8ff | 0xfb50..=0xfdff | 0xfe70..=0xfeff => 2,
            0xe00..=0xe7f => 4,
            0x1100..=0x11ff | 0x3130..=0x318f | 0xac00..=0xd7af => 5,
            0x3040..=0x30ff | 0x31f0..=0x31ff => 6,
            0x3400..=0x4dbf | 0x4e00..=0x9fff | 0xf900..=0xfaff | 0x20000..=0x2ffff => 7,
            _ => continue,
        };
        scores[bucket] += 1usize;
    }
    if scores[6] != 0 {
        scores[6] += std::mem::take(&mut scores[7]);
    }
    // A fifth of all letters is enough evidence. Prefer earlier hints on ties.
    let threshold = letters.div_ceil(5).max(1);
    let (&tag, _) = HINTS.iter().zip(scores).rev().filter(|(_, n)| *n >= threshold).max_by_key(|(_, n)| *n)?;
    Some(if uk && tag == "ru" { "uk" } else { tag })
}

pub(super) fn tag(input: &str) -> Option<&str> {
    let s = input.trim();
    let bytes = s.as_bytes();
    if bytes.len() > 12 || !bytes.first()?.is_ascii_alphabetic() {
        return None;
    }
    bytes.iter().all(|b| *b == b'-' || b.is_ascii_alphanumeric()).then_some(s)
}

fn compatible(hint: &str, candidate: &str) -> bool {
    let primary = candidate.split_once('-').map_or(candidate, |(part, _)| part);
    let options: &[&str] = match hint {
        "uk" | "ru" => &["be", "bg", "kk", "ky", "mk", "mn", "ru", "sr", "tg", "uk"],
        "ar" => &["ar", "fa", "ku", "ps", "sd", "ug", "ur"],
        "he" => &["he", "yi"],
        "zh" => &["ja", "ko", "zh"],
        _ => return primary.eq_ignore_ascii_case(hint),
    };
    options.iter().any(|code| primary.eq_ignore_ascii_case(code))
}

pub fn speech_language(text: &str, explicit: Option<&str>, bidi: Option<&str>) -> Option<String> {
    let run = explicit.and_then(tag);
    let detected = detect_language(text);
    match detected {
        None => run,
        Some(hint) => {
            let rtl = if matches!(hint, "he" | "ar") { bidi.and_then(tag) } else { None };
            rtl.filter(|s| compatible(hint, s)).or_else(|| run.filter(|s| compatible(hint, s))).or(detected)
        }
    }
    .map(String::from)
}

#[cfg(any(unix, windows, test))]
pub(super) fn primary_tag(input: &str) -> Option<String> {
    let language = tag(input)?.split('-').next()?;
    (matches!(language.len(), 2 | 3) && language.bytes().all(|b| b.is_ascii_alphabetic())).then(|| language.to_ascii_lowercase())
}

#[cfg(any(all(unix, not(target_os = "macos")), test))]
pub(super) fn dispatcher_language(input: Option<&str>) -> Option<String> {
    let s = input.and_then(tag)?;
    let mut key = primary_tag(s)?;
    for part in s.split('-').skip(1).take(2) {
        if matches!(part.len(), 2) && part.bytes().all(|c| c.is_ascii_alphabetic()) || part.len() == 3 && part.bytes().all(|c| c.is_ascii_digit()) {
            key.push('-');
            key.extend(part.chars().map(|c| c.to_ascii_uppercase()));
            break;
        }
    }
    Some(key)
}

#[cfg(any(all(unix, not(target_os = "macos")), test))]
pub(super) fn espeak_args(speed: &str, lang: Option<&str>) -> Vec<String> {
    let mut result = Vec::with_capacity(5);
    result.extend(["-s".into(), speed.into()]);
    if let Some(code) = lang.and_then(primary_tag).filter(|s| s != "en") {
        result.extend(["-v".into(), code]);
    }
    result.push("--stdin".into());
    result
}

#[cfg(any(target_os = "macos", test))]
fn installed(list: &str) -> impl Iterator<Item = (String, &str)> {
    list.lines().filter_map(|line| {
        let mut tokens = line.split('#').next()?.split_whitespace();
        let mut name = String::from(tokens.next()?);
        for token in tokens {
            if let Some((code, region)) = token.split_once('_')
                && matches!(code.len(), 2 | 3)
                && code.bytes().all(|b| b.is_ascii_lowercase())
                && !region.is_empty()
                && !region.starts_with('_')
            {
                return Some((name, token));
            }
            name.push(' ');
            name.push_str(token);
        }
        None
    })
}

#[cfg(any(target_os = "macos", test))]
struct VoiceCatalog {
    // The system lists voices in preference order within each locale.
    // Parse the command output once and keep only the names and locales.
    voices: Vec<(String, String)>,
    default_language: String,
}

#[cfg(any(target_os = "macos", test))]
impl VoiceCatalog {
    fn new(list: &str, default_language: String) -> Self {
        let voices = installed(list)
            .filter(|(name, _)| {
                !matches!(
                    name.as_str(),
                    "Albert"
                        | "Bahh"
                        | "Bad News"
                        | "Good News"
                        | "Bells"
                        | "Boing"
                        | "Bubbles"
                        | "Cellos"
                        | "Deranged"
                        | "Hysterical"
                        | "Jester"
                        | "Organ"
                        | "Pipe Organ"
                        | "Superstar"
                        | "Trinoids"
                        | "Whisper"
                        | "Wobble"
                        | "Zarvox"
                )
            })
            .map(|(name, id)| (name, id.to_owned()))
            .collect();
        Self { voices, default_language }
    }

    fn preference(&self, input: &str) -> Option<String> {
        let wanted = primary_tag(input)?;
        if wanted.eq_ignore_ascii_case(&self.default_language) {
            return None;
        }
        let spelling = input.trim().bytes();
        let mut fallback = None;
        for (voice, id) in &self.voices {
            if !id.split_once('_').is_some_and(|(code, _)| code == wanted) {
                continue;
            }
            let exact = id.len() == spelling.len()
                && id.bytes().zip(spelling.clone()).all(|(a, b)| a.eq_ignore_ascii_case(&(if b == b'-' { b'_' } else { b })));
            if exact {
                return Some(voice.clone());
            }
            fallback.get_or_insert(voice);
        }
        fallback.cloned()
    }
}

#[cfg(test)]
pub(super) fn mac_voice(input: &str, list: &str, default: &str) -> Option<String> {
    VoiceCatalog::new(list, default.to_owned()).preference(input)
}

#[cfg(any(target_os = "macos", test))]
pub(super) fn mac_default_language(selected: Option<&str>, list: &str, locale: Option<&str>) -> String {
    if let Some(name) = selected.map(str::trim)
        && let Some((_, id)) = installed(list).find(|(n, _)| n == name)
        && let Some((code, _)) = id.split_once('_')
    {
        return code.to_owned();
    }
    locale.and_then(|s| s.split(['.', '-', '_', '@']).next()).and_then(primary_tag).unwrap_or_else(|| String::from("en"))
}

#[cfg(any(target_os = "macos", test))]
struct VoiceSnapshot {
    catalog: std::sync::Arc<VoiceCatalog>,
    refresh: std::time::Instant,
}

#[cfg(any(target_os = "macos", test))]
struct VoiceCache {
    snapshot: std::sync::RwLock<Option<VoiceSnapshot>>,
    producer: std::sync::Mutex<()>,
}

#[cfg(any(target_os = "macos", test))]
impl VoiceCache {
    const fn empty() -> Self {
        Self { snapshot: std::sync::RwLock::new(None), producer: std::sync::Mutex::new(()) }
    }

    fn fresh(&self, now: std::time::Instant) -> Option<std::sync::Arc<VoiceCatalog>> {
        self.snapshot
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .as_ref()
            .filter(|voice| now < voice.refresh)
            .map(|voice| voice.catalog.clone())
    }
}

#[cfg(any(target_os = "macos", test))]
fn cached_catalog(
    cache: &VoiceCache,
    now: std::time::Instant,
    discover: impl FnOnce() -> Option<VoiceCatalog>,
) -> Option<std::sync::Arc<VoiceCatalog>> {
    use std::{
        sync::{Arc, PoisonError, TryLockError},
        time::Duration,
    };
    if let Some(current) = cache.fresh(now) {
        return Some(current);
    }
    // One caller queries macOS. Readers can still use the previous list.
    // Only callers without any known voices need to wait for discovery.
    let _producer = match cache.producer.try_lock() {
        Ok(guard) => guard,
        Err(TryLockError::Poisoned(error)) => error.into_inner(),
        Err(TryLockError::WouldBlock) => {
            if let Some(current) = cache.snapshot.read().unwrap_or_else(PoisonError::into_inner).as_ref() {
                return Some(current.catalog.clone());
            }
            cache.producer.lock().unwrap_or_else(PoisonError::into_inner)
        }
    };
    if let Some(current) = cache.fresh(now) {
        return Some(current);
    }
    let found = discover();
    let mut guard = cache.snapshot.write().unwrap_or_else(PoisonError::into_inner);
    match found {
        Some(new) => {
            let catalog = Arc::new(new);
            *guard = Some(VoiceSnapshot { catalog: catalog.clone(), refresh: now + Duration::from_secs(300) });
            Some(catalog)
        }
        None => {
            let slot = guard.as_mut()?;
            slot.refresh = now + Duration::from_secs(10);
            Some(slot.catalog.clone())
        }
    }
}

#[cfg(target_os = "macos")]
pub(super) fn preferred_voice(input: &str) -> Option<String> {
    static CACHE: VoiceCache = VoiceCache::empty();
    let catalog = cached_catalog(&CACHE, std::time::Instant::now(), || {
        let read = |path: &str, args: &[&str]| {
            let data = std::process::Command::new(path).args(args).output().ok()?;
            data.status.success().then(|| String::from_utf8_lossy(&data.stdout).trim().to_owned())
        };
        let voices = read("/usr/bin/say", &["-v", "?"])?;
        let name = read("/usr/bin/defaults", &["read", "com.apple.speech.voice.prefs", "SelectedVoiceName"]);
        let locale = read("/usr/bin/defaults", &["read", "-g", "AppleLocale"]).or_else(|| std::env::var("LANG").ok());
        let language = mac_default_language(name.as_deref(), &voices, locale.as_deref());
        Some(VoiceCatalog::new(&voices, language))
    })?;
    catalog.preference(input)
}

#[test]
fn a_voice_list_can_recover_and_release_the_previous_snapshot() {
    use std::{
        sync::Arc,
        time::{Duration, Instant},
    };
    let cache = VoiceCache::empty();
    let time = Instant::now();
    assert!(cached_catalog(&cache, time, || None).is_none());
    let previous = cached_catalog(&cache, time, || Some(VoiceCatalog::new("A en_US", "en".into()))).unwrap();
    let retained = Arc::downgrade(&previous);
    drop(previous);
    let later = time + Duration::from_secs(301);
    let stale = cached_catalog(&cache, later, || {
        let concurrent = cached_catalog(&cache, later, || panic!("duplicate refresh")).unwrap();
        assert_eq!(concurrent.default_language, "en");
        None
    })
    .unwrap();
    assert_eq!(stale.default_language, "en");
    drop(stale);
    let new = cached_catalog(&cache, later + Duration::from_secs(11), || Some(VoiceCatalog::new("B es_ES", "es".into()))).unwrap();
    assert_eq!(new.default_language, "es");
    assert!(retained.upgrade().is_none());
}
