//! User-supplied entries and transient exceptions have different lifetimes.
use std::{
    collections::BTreeSet,
    sync::{
        RwLock,
        atomic::{AtomicU64, Ordering},
    },
};
use unicode_normalization::UnicodeNormalization;

pub const MAX_CUSTOM_WORD_CHARS: usize = 64;
const CAPACITY: usize = 100_000;
#[derive(Default)]
struct Words {
    saved: BTreeSet<String>,
    ignored: BTreeSet<String>,
}
struct Dictionary {
    words: RwLock<Words>,
    revision: AtomicU64,
}

static DICTIONARY: Dictionary =
    Dictionary { words: RwLock::new(Words { saved: BTreeSet::new(), ignored: BTreeSet::new() }), revision: AtomicU64::new(0) };

pub fn custom_word(input: &str) -> Option<String> {
    let token = input.trim();
    if token.is_empty()
        || token.len() > 4 * MAX_CUSTOM_WORD_CHARS
        || token.chars().count() > MAX_CUSTOM_WORD_CHARS
        || token.chars().any(|ch| ch.is_whitespace() || ch.is_control() || ch == char::REPLACEMENT_CHARACTER)
    {
        return None;
    }
    Some(token.to_lowercase().nfc().collect())
}

fn modify(word: &str, action: impl FnOnce(&mut Words, String) -> bool) -> bool {
    let Some(key) = custom_word(word) else {
        return false;
    };
    let mut lock = DICTIONARY.words.write().unwrap_or_else(std::sync::PoisonError::into_inner);
    let changed = action(&mut lock, key);
    if changed {
        invalidate();
    }
    changed
}
pub fn add_word(word: &str) {
    modify(word, |entries, key| entries.saved.len() < CAPACITY && entries.saved.insert(key));
}
pub fn remove_word(word: &str) -> bool {
    modify(word, |entries, key| entries.saved.remove(&key))
}
pub fn ignore_word(word: &str) {
    modify(word, |entries, key| entries.ignored.len() < CAPACITY && entries.ignored.insert(key));
}
pub fn user_dictionary() -> Vec<String> {
    DICTIONARY.words.read().unwrap_or_else(std::sync::PoisonError::into_inner).saved.iter().cloned().collect()
}
pub(crate) fn accepted(key: &str) -> bool {
    let store = DICTIONARY.words.read().unwrap_or_else(std::sync::PoisonError::into_inner);
    store.saved.contains(key) || store.ignored.contains(key)
}
pub(crate) fn generation() -> u64 {
    DICTIONARY.revision.load(Ordering::Acquire)
}

pub(crate) fn invalidate() {
    DICTIONARY.revision.fetch_add(1, Ordering::Release);
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn canonical_forms_share_one_entry() {
        add_word("  To\u{308}FF-Test  ");
        assert!(accepted("töff-test"));
        assert!(remove_word("töff-test"));
        assert!(!accepted("töff-test"));
        for bad in [" ", "x\0z", "a b", "�", &"a".repeat(65)] {
            assert!(custom_word(bad).is_none());
        }
    }
}
