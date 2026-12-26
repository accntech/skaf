//! User dictionary files retain their text encoding and the spelling of each existing entry.

use skaf_docs_proof as proof;
use std::{
    collections::HashSet,
    path::Path,
    sync::{Mutex, MutexGuard, PoisonError},
};

/// Maximum size of a dictionary read or saved through a path.
pub const MAX_CUSTOM_FILE_BYTES: u64 = 4_000_000;
/// Maximum number of accepted entries when loading, or physical lines when saving.
pub const MAX_CUSTOM_WORDS: usize = 100_000;

/// Text encodings accepted by the custom dictionary.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DictEncoding {
    Utf16LeBom,
    Utf16BeBom,
    Utf8Bom,
    Utf8,
}

impl DictEncoding {
    const MARKED: [Self; 3] = [Self::Utf16LeBom, Self::Utf16BeBom, Self::Utf8Bom];

    fn marker(self) -> &'static [u8] {
        match self {
            Self::Utf16LeBom => b"\xff\xfe",
            Self::Utf16BeBom => b"\xfe\xff",
            Self::Utf8Bom => b"\xef\xbb\xbf",
            Self::Utf8 => b"",
        }
    }

    fn is_utf16(self) -> bool {
        matches!(self, Self::Utf16LeBom | Self::Utf16BeBom)
    }
}

/// Whether more than half the high bytes of a possible UTF-16LE string are NUL.
pub fn is_bomless_utf16le(bytes: &[u8]) -> bool {
    let zero_high_bytes = bytes.chunks(2).filter(|pair| pair.get(1) == Some(&0)).count();
    bytes.len() >= 4 && zero_high_bytes > bytes.len() / 4
}

/// Detect the encoding to use when saving, including for unmarked UTF-16LE files.
pub fn detect_file_encoding(bytes: &[u8]) -> DictEncoding {
    DictEncoding::MARKED
        .into_iter()
        .find(|kind| bytes.starts_with(kind.marker()))
        .unwrap_or_else(|| if is_bomless_utf16le(bytes) { DictEncoding::Utf16LeBom } else { DictEncoding::Utf8 })
}

/// Decode a dictionary without replacing invalid Unicode with placeholders.
pub fn decode_dictionary_bytes(bytes: &[u8]) -> Result<String, String> {
    let detected = detect_file_encoding(bytes);
    let payload = bytes.strip_prefix(detected.marker()).unwrap_or(bytes);
    match detected {
        DictEncoding::Utf16LeBom => decode_utf16(payload, "UTF-16LE", u16::from_le_bytes),
        DictEncoding::Utf16BeBom => decode_utf16(payload, "UTF-16BE", u16::from_be_bytes),
        // Some legacy files have a UTF-8 marker followed by unmarked UTF-16LE content.
        DictEncoding::Utf8Bom if is_bomless_utf16le(payload) => decode_utf16(payload, "UTF-16LE", u16::from_le_bytes),
        _ => std::str::from_utf8(payload).map(str::to_owned).map_err(|err| format!("malformed UTF-8: {err}")),
    }
}

fn decode_utf16(payload: &[u8], name: &str, read_unit: impl Fn([u8; 2]) -> u16) -> Result<String, String> {
    let (pairs, remainder) = payload.as_chunks::<2>();
    if !remainder.is_empty() {
        return Err(format!("malformed {name}: odd byte length"));
    }
    let mut decoded = String::new();
    for scalar in char::decode_utf16(pairs.iter().copied().map(read_unit)) {
        decoded.push(scalar.map_err(|_| format!("malformed {name}: unpaired surrogate"))?);
    }
    Ok(decoded)
}

fn word_limit(path: &str) -> String {
    format!("{path}: dictionary exceeds limit of {MAX_CUSTOM_WORDS} words")
}

/// Read normalized proofing words in file order. A path enables strict size validation.
pub fn parse_dictionary_words(text: &str, path_for_err: Option<&str>) -> Result<Vec<String>, String> {
    let mut accepted = text.lines().filter_map(proof::custom_word);
    let words = accepted.by_ref().take(MAX_CUSTOM_WORDS).collect();
    if let Some(path) = path_for_err
        && accepted.next().is_some()
    {
        return Err(word_limit(path));
    }
    Ok(words)
}

fn io_name(path: &Path) -> Result<&str, String> {
    path.to_str().ok_or_else(|| format!("{}: dictionary path is not valid UTF-8", path.display()))
}

fn read_optional(path: &Path, name: &str) -> Result<Option<Vec<u8>>, String> {
    crate::file_access::check_read(name)?;
    if cfg!(target_arch = "wasm32") {
        return Ok(None);
    }
    if path.try_exists().map_err(|err| format!("{name}: {err}"))? {
        crate::io::read_file_capped(name, MAX_CUSTOM_FILE_BYTES, "dictionary").map(Some)
    } else {
        Ok(None)
    }
}

fn decode_at(bytes: &[u8], name: &str) -> Result<String, String> {
    decode_dictionary_bytes(bytes).map_err(|err| format!("{name}: {err}"))
}

fn parse_path(path: &Path, required: bool) -> Result<Vec<String>, String> {
    let name = io_name(path)?;
    let bytes = if required {
        crate::io::read_file_capped(name, MAX_CUSTOM_FILE_BYTES, "dictionary")?
    } else {
        let Some(bytes) = read_optional(path, name)? else {
            return Ok(Vec::new());
        };
        bytes
    };
    parse_dictionary_words(&decode_at(&bytes, name)?, Some(name))
}

/// Read custom words from a file, treating an absent file as an empty dictionary.
pub fn read_custom_dictionary_words(path: &Path) -> Result<Vec<String>, String> {
    parse_path(path, false)
}

/// Read custom words from a file that must already exist.
pub fn read_custom_dictionary_words_checked(path: &Path) -> Result<Vec<String>, String> {
    parse_path(path, true)
}

static DICTIONARY_UPDATE: Mutex<()> = Mutex::new(());

fn update_guard() -> MutexGuard<'static, ()> {
    DICTIONARY_UPDATE.lock().unwrap_or_else(PoisonError::into_inner)
}

fn load(path: &Path, replace: bool) -> Result<Vec<String>, String> {
    let _guard = update_guard();
    let words = parse_path(path, replace)?;
    if replace {
        remove_saved_words();
    }
    words.iter().for_each(|word| proof::add_word(word));
    Ok(words)
}

/// Load a file into the current proofing dictionary and return its accepted words.
pub fn load_custom_dictionary(path: &Path) -> Result<Vec<String>, String> {
    load(path, false)
}

/// Replace the current saved words after validating the new dictionary.
pub fn load_custom_dictionary_replacing(path: &Path) -> Result<Vec<String>, String> {
    load(path, true)
}

/// Remove custom words from memory, leaving temporary ignored words alone.
pub fn clear_user_dictionary() {
    let _guard = update_guard();
    remove_saved_words();
}

fn remove_saved_words() {
    for word in proof::user_dictionary() {
        proof::remove_word(&word);
    }
}

struct DictionaryOutput {
    encoding: DictEncoding,
    bytes: Vec<u8>,
}

impl DictionaryOutput {
    fn new(encoding: DictEncoding) -> Self {
        Self { encoding, bytes: encoding.marker().to_vec() }
    }

    fn line(&mut self, content: &str, limit: Option<u64>) -> bool {
        let utf16 = self.encoding.is_utf16();
        if let Some(limit) = limit {
            let line_size = if utf16 { content.encode_utf16().count() as u64 * 2 + 4 } else { content.len() as u64 + 1 };
            if line_size > limit.saturating_sub(self.bytes.len() as u64) {
                return false;
            }
        }
        if utf16 {
            let little = self.encoding == DictEncoding::Utf16LeBom;
            for unit in content.encode_utf16().chain([0x000d, 0x000a]) {
                let pair = if little { unit.to_le_bytes() } else { unit.to_be_bytes() };
                self.bytes.extend_from_slice(&pair);
            }
        } else {
            self.bytes.extend_from_slice(content.as_bytes());
            self.bytes.push(b'\n');
        }
        true
    }
}

/// Encode lines with the appropriate BOM and line endings for the format.
pub fn encode_dictionary_words(words: &[String], encoding: DictEncoding) -> Vec<u8> {
    let mut output = DictionaryOutput::new(encoding);
    for word in words {
        output.line(word, None);
    }
    output.bytes
}

struct RemovalIndex<'a> {
    words: HashSet<String>,
    literal: HashSet<&'a str>,
}

impl<'a> RemovalIndex<'a> {
    fn new(removed: &'a [String]) -> Self {
        let words = removed.iter().filter_map(|word| proof::custom_word(word)).collect();
        let literal = removed.iter().flat_map(|entry| [entry.as_str(), entry.trim()]).collect();
        Self { words, literal }
    }

    fn contains(&self, text: &str, key: Option<&str>) -> bool {
        self.literal.contains(text) || key.is_some_and(|word| self.words.contains(word))
    }
}

struct Merge<'a> {
    name: &'a str,
    output: DictionaryOutput,
    lines: usize,
    imports: HashSet<String>,
}

impl<'a> Merge<'a> {
    fn new(name: &'a str, encoding: DictEncoding) -> Self {
        Self { name, output: DictionaryOutput::new(encoding), lines: 0, imports: HashSet::new() }
    }

    fn emit(&mut self, text: &str) -> Result<(), String> {
        if self.lines == MAX_CUSTOM_WORDS {
            return Err(format!("Dictionary at '{}' exceeds maximum word limit ({MAX_CUSTOM_WORDS})", self.name));
        }
        if !self.output.line(text, Some(MAX_CUSTOM_FILE_BYTES)) {
            return Err(format!("Dictionary at '{}' exceeds maximum file size ({MAX_CUSTOM_FILE_BYTES} bytes)", self.name));
        }
        self.lines += 1;
        Ok(())
    }

    fn include_disk(&mut self, decoded: &str, removed: &RemovalIndex<'_>) -> Result<(), String> {
        if decoded.lines().take(MAX_CUSTOM_WORDS + 1).count() > MAX_CUSTOM_WORDS {
            return Err(word_limit(self.name));
        }
        for raw in decoded.lines() {
            let content = raw.trim_matches('\r');
            let key = proof::custom_word(content);
            if removed.contains(content, key.as_deref()) {
                continue;
            }
            self.emit(content)?;
            self.imports.extend(key);
        }
        Ok(())
    }
}

/// Write the merged user dictionary, preserving the format and surviving existing lines.
pub fn save_custom_dictionary(path: &Path, removed: &[String]) -> Result<(), String> {
    let _guard = update_guard();
    let name = io_name(path)?;
    crate::file_access::check_read(name)?;
    crate::file_access::check_write(name)?;
    let stamp = crate::io::file_stamp(path);
    let before = read_optional(path, name)?;
    if stamp.is_some() != before.is_some() || crate::io::file_stamp(path) != stamp {
        return Err(format!("{name}: dictionary changed while it was being read"));
    }
    let raw = before.as_deref().unwrap_or_default();
    let excluded = RemovalIndex::new(removed);
    let mut merged = Merge::new(name, detect_file_encoding(raw));
    merged.include_disk(&decode_at(raw, name)?, &excluded)?;
    for word in proof::user_dictionary() {
        if !excluded.words.contains(&word) && !merged.imports.contains(&word) {
            merged.emit(&word)?;
        }
    }

    // Comparing bytes catches edits that preserve both file size and modification time.
    if read_optional(path, name)? != before {
        return Err(format!("{name}: dictionary changed while it was being saved"));
    }
    crate::io::write_dictionary_file(name, &merged.output.bytes, stamp)?;
    for word in removed {
        proof::remove_word(word);
    }
    for word in merged.imports {
        proof::add_word(&word);
    }
    Ok(())
}

#[cfg(test)]
pub(crate) use tests::{DICT_TEST_LOCK, TestDir, dict_test_lock};

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    pub(crate) static DICT_TEST_LOCK: Mutex<()> = Mutex::new(());

    pub(crate) fn dict_test_lock() -> MutexGuard<'static, ()> {
        match DICT_TEST_LOCK.lock() {
            Ok(guard) => guard,
            Err(poisoned) => {
                DICT_TEST_LOCK.clear_poison();
                poisoned.into_inner()
            }
        }
    }

    pub(crate) struct TestDir(tempfile::TempDir);

    impl TestDir {
        pub(crate) fn new(prefix: &str) -> Self {
            Self(tempfile::Builder::new().prefix(prefix).tempdir().unwrap())
        }

        pub(crate) fn path(&self) -> &Path {
            self.0.path()
        }
    }

    struct SavedWords {
        _guard: MutexGuard<'static, ()>,
        previous: Vec<String>,
    }

    impl SavedWords {
        fn isolate() -> Self {
            let guard = dict_test_lock();
            let previous = proof::user_dictionary();
            clear_user_dictionary();
            Self { _guard: guard, previous }
        }
    }

    impl Drop for SavedWords {
        fn drop(&mut self) {
            clear_user_dictionary();
            self.previous.iter().for_each(|word| proof::add_word(word));
        }
    }

    #[test]
    fn byte_fixtures_cover_all_encodings_and_surrogate_pairs() {
        let le = b"\xff\xfez\x00=\xd8\x80\xde\x0d\x00\x0a\x00";
        let be = b"\xfe\xff\x00z\xd8=\xde\x80\x00\x0d\x00\x0a";
        let cases: &[(&[u8], DictEncoding, &str)] = &[
            ("z🚀\n".as_bytes(), DictEncoding::Utf8, "z🚀\n"),
            ("\u{feff}z🚀\n".as_bytes(), DictEncoding::Utf8Bom, "z🚀\n"),
            (le, DictEncoding::Utf16LeBom, "z🚀\r\n"),
            (be, DictEncoding::Utf16BeBom, "z🚀\r\n"),
        ];
        for &(raw, encoding, decoded) in cases {
            assert_eq!(detect_file_encoding(raw), encoding);
            assert_eq!(decode_dictionary_bytes(raw).unwrap(), decoded);
            assert_eq!(encode_dictionary_words(&["z🚀".into()], encoding), raw);
        }
        let unmarked = b"A\0s\0t\0e\0r\0";
        assert!(is_bomless_utf16le(unmarked));
        assert!(!is_bomless_utf16le(b"A\0"));
        assert_eq!(detect_file_encoding(unmarked), DictEncoding::Utf16LeBom);
        assert_eq!(decode_dictionary_bytes(unmarked).unwrap(), "Aster");
        assert_eq!(decode_dictionary_bytes(b"\xef\xbb\xbfA\0s\0t\0e\0r\0").unwrap(), "Aster");
    }

    #[test]
    fn rejects_invalid_unicode_instead_of_rewriting_it() {
        for (raw, reason) in [
            (&b"\xff\xfeq"[..], "UTF-16LE: odd"),
            (&b"\xfe\xffq"[..], "UTF-16BE: odd"),
            (&b"\xff\xfe\x00\xd8"[..], "UTF-16LE: unpaired surrogate"),
            (&b"\xfe\xff\xdc\x00"[..], "UTF-16BE: unpaired surrogate"),
            (&b"\xef\xbb\xbf\xf8"[..], "UTF-8"),
        ] {
            assert!(decode_dictionary_bytes(raw).unwrap_err().contains(reason), "{raw:?}");
        }
    }

    #[test]
    fn parsing_counts_only_valid_entries_and_preserves_sequence() {
        assert_eq!(parse_dictionary_words("  VELLUM\r\n\nink mark\nBe\u{301}ryl\nVellum\r", None).unwrap(), ["vellum", "béryl", "vellum"]);

        let limit = "azurite\ninvalid line\n".repeat(MAX_CUSTOM_WORDS);
        assert_eq!(parse_dictionary_words(&limit, Some("lexicon")).unwrap().len(), MAX_CUSTOM_WORDS);
        let overflow = limit + "mica\n";
        assert_eq!(parse_dictionary_words(&overflow, None).unwrap().len(), MAX_CUSTOM_WORDS);
        assert!(parse_dictionary_words(&overflow, Some("lexicon")).unwrap_err().contains("lexicon: dictionary exceeds limit"));
    }

    #[test]
    fn load_appends_or_replaces_only_after_successful_validation() {
        let _saved = SavedWords::isolate();
        let dir = TestDir::new("word-store");
        let path = dir.path().join("entries.dic");
        assert!(read_custom_dictionary_words(&path).unwrap().is_empty());
        assert!(read_custom_dictionary_words_checked(&path).is_err());

        proof::add_word("quartz-root");
        assert!(load_custom_dictionary_replacing(&path).is_err());
        assert_eq!(proof::user_dictionary(), ["quartz-root"]);

        fs::write(&path, "thistle-root\n").unwrap();
        assert_eq!(load_custom_dictionary(&path).unwrap(), ["thistle-root"]);
        assert_eq!(proof::user_dictionary(), ["quartz-root", "thistle-root"]);

        fs::write(&path, [0xff]).unwrap();
        assert!(load_custom_dictionary_replacing(&path).unwrap_err().contains("malformed"));
        assert_eq!(proof::user_dictionary(), ["quartz-root", "thistle-root"]);

        fs::write(&path, "willow-root\n").unwrap();
        assert_eq!(load_custom_dictionary_replacing(&path).unwrap(), ["willow-root"]);
        assert_eq!(proof::user_dictionary(), ["willow-root"]);
        clear_user_dictionary();
        assert!(proof::user_dictionary().is_empty());
    }

    #[test]
    fn save_merges_disk_edits_in_their_original_encoding() {
        let _saved = SavedWords::isolate();
        let dir = TestDir::new("dict-merge");
        let path = dir.path().join("lexicon.dic");
        let wide = "C".repeat(75);
        let on_disk = ["   AmBer  ", " # this is a note", "", &wide, "CrImSoN", "CRIMSON", "keep spacing", "obsolete note"];
        let expected = ["   AmBer  ", " # this is a note", "", &wide, "keep spacing", "zinc-root"];
        for encoding in [DictEncoding::Utf16LeBom, DictEncoding::Utf16BeBom, DictEncoding::Utf8Bom, DictEncoding::Utf8] {
            clear_user_dictionary();
            proof::add_word("amber");
            proof::add_word("crimson");
            proof::add_word("zinc-root");
            fs::write(&path, encode_dictionary_words(&on_disk.map(str::to_owned), encoding)).unwrap();
            save_custom_dictionary(&path, &[" cRiMsOn ".into(), " obsolete note ".into()]).unwrap();
            assert_eq!(fs::read(&path).unwrap(), encode_dictionary_words(&expected.map(str::to_owned), encoding));
            assert_eq!(proof::user_dictionary(), ["amber", "zinc-root"]);
        }

        clear_user_dictionary();
        fs::write(&path, b"T\0e\0a\0l\0\n\0").unwrap();
        assert_eq!(load_custom_dictionary(&path).unwrap(), ["teal"]);
        proof::add_word("vermilion");
        fs::write(&path, b"T\0e\0a\0l\0\n\0N\0e\0w\0\n\0").unwrap();
        save_custom_dictionary(&path, &[]).unwrap();
        let saved = fs::read(&path).unwrap();
        assert!(saved.starts_with(b"\xff\xfe"));
        assert_eq!(decode_dictionary_bytes(&saved).unwrap(), "Teal\r\nNew\r\nvermilion\r\n");
        assert_eq!(proof::user_dictionary(), ["new", "teal", "vermilion"]);
    }

    #[test]
    fn refuses_excess_input_bytes_or_physical_lines_before_saving() {
        let _saved = SavedWords::isolate();
        let dir = TestDir::new("disk-limits");
        let path = dir.path().join("lexicon.dic");
        let file = fs::File::create(&path).unwrap();
        file.set_len(MAX_CUSTOM_FILE_BYTES + 1).unwrap();
        drop(file);
        assert!(read_custom_dictionary_words(&path).is_err());
        assert!(save_custom_dictionary(&path, &[]).is_err());
        assert_eq!(fs::metadata(&path).unwrap().len(), MAX_CUSTOM_FILE_BYTES + 1);

        let mut many_lines = "\n".repeat(MAX_CUSTOM_WORDS);
        fs::write(&path, &many_lines).unwrap();
        proof::add_word("silica-root");
        assert!(save_custom_dictionary(&path, &[]).unwrap_err().contains("maximum word limit"));
        many_lines.push('\n');
        fs::write(&path, &many_lines).unwrap();
        assert!(read_custom_dictionary_words(&path).unwrap().is_empty());
        assert!(save_custom_dictionary(&path, &[]).unwrap_err().contains("dictionary exceeds limit"));
        assert_eq!(fs::read_to_string(&path).unwrap(), many_lines);
    }

    #[test]
    fn stale_save_plan_refuses_modified_and_newly_created_files() {
        let dir = TestDir::new("stale-dict");
        let path = dir.path().join("lexicon.dic");
        let name = path.to_str().unwrap();

        let missing_stamp = crate::io::file_stamp(&path);
        fs::write(&path, "externally created\n").unwrap();
        assert!(crate::io::write_dictionary_file(name, b"planned\n", missing_stamp).is_err());
        assert_eq!(fs::read_to_string(&path).unwrap(), "externally created\n");

        let original_stamp = crate::io::file_stamp(&path);
        assert!(original_stamp.is_some());
        fs::write(&path, "later edit\n").unwrap();
        assert!(crate::io::write_dictionary_file(name, b"planned\n", original_stamp).unwrap_err().contains("changed or removed"));
        assert_eq!(fs::read_to_string(&path).unwrap(), "later edit\n");

        fs::remove_file(&path).unwrap();
        assert!(crate::io::write_dictionary_file(name, b"planned\n", original_stamp).is_err());
        assert!(!path.exists());
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 0);
    }

    #[cfg(unix)]
    #[test]
    fn new_dictionary_save_never_replaces_a_dangling_link() {
        let dir = TestDir::new("dangling-dict");
        let path = dir.path().join("lexicon.dic");
        let target = dir.path().join("absent.dic");
        std::os::unix::fs::symlink(&target, &path).unwrap();

        assert!(save_custom_dictionary(&path, &[]).is_err());
        assert_eq!(fs::read_link(&path).unwrap(), target);
        assert!(!target.exists());
    }

    #[test]
    fn output_limit_leaves_disk_and_memory_untouched() {
        let _saved = SavedWords::isolate();
        let dir = TestDir::new("merge-cap");
        let path = dir.path().join("lexicon.dic");
        let padding = " ".repeat(MAX_CUSTOM_FILE_BYTES as usize - 22);
        let before = format!("external\nremove\n{padding}\n");
        fs::write(&path, &before).unwrap();
        proof::add_word("remove");
        proof::add_word("pending-in-memory");
        assert!(save_custom_dictionary(&path, &["remove".into()]).unwrap_err().contains("exceeds maximum file size"));
        assert_eq!(fs::read_to_string(&path).unwrap(), before);
        assert_eq!(proof::user_dictionary(), ["pending-in-memory", "remove"]);
    }
}
