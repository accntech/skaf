//! Parse bounded UTF-8 manifests for OCR model data.
use std::collections::HashSet;

/// The manifest's file name inside an add-on folder.
pub const MANIFEST_FILE: &str = "baya-pdf-ocr-model.txt";

/// Largest manifest accepted, in bytes.
pub const MAX_MANIFEST_BYTES: usize = 16 * 1024;

const MAX_NAME: usize = 64;
const MAX_ENGINE: usize = 32;
const MAX_LABEL: usize = 200;
const MAX_SHORT: usize = 64;
const MAX_FILE_PATH: usize = 260;

/// A parsed add-on manifest.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OcrModelManifest {
    /// The add-on's unique id.
    pub name: String,
    /// The engine whose data the folder holds (`ocrs`, `tesseract`, or a token a later build may know).
    pub engine: String,
    /// Human-readable label.
    pub label: Option<String>,
    /// Language tags, as written.
    pub languages: Vec<String>,
    /// The add-on's own version string.
    pub version: Option<String>,
    /// Licence identifier, as written.
    pub licence: Option<String>,
    /// Files to verify before the model is used, in manifest order.
    pub files: Vec<FileDigest>,
    /// Keys this build does not know, in file order.
    pub unknown_keys: Vec<String>,
}

/// One `sha256 = FILE HEX` line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileDigest {
    /// Path relative to the add-on folder, `/`-separated; never absolute, never containing `..`,
    /// never a Windows device name.
    pub file: String,
    /// The expected SHA-256.
    pub sha256: [u8; 32],
}

/// Why a manifest did not parse.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum ManifestError {
    /// The bytes are not UTF-8.
    #[error("the manifest is not UTF-8 text")]
    NotUtf8,
    /// Larger than [`MAX_MANIFEST_BYTES`].
    #[error("the manifest is {len} bytes, over the {MAX_MANIFEST_BYTES}-byte limit")]
    TooLarge {
        /// Its size.
        len: usize,
    },
    /// A line is malformed; `line` is 1-based.
    #[error("line {line}: {reason}")]
    Line {
        /// 1-based line number.
        line: usize,
        /// What is wrong with it.
        reason: String,
    },
    /// A required key is absent.
    #[error("the manifest has no `{0}` line")]
    Missing(&'static str),
}

pub fn parse_manifest_bytes(bytes: &[u8]) -> Result<OcrModelManifest, ManifestError> {
    check_size(bytes.len())?;
    parse_manifest(std::str::from_utf8(bytes).map_err(|_| ManifestError::NotUtf8)?)
}

fn check_size(len: usize) -> Result<(), ManifestError> {
    if len <= MAX_MANIFEST_BYTES { Ok(()) } else { Err(ManifestError::TooLarge { len }) }
}

pub fn parse_manifest(text: &str) -> Result<OcrModelManifest, ManifestError> {
    check_size(text.len())?;
    let mut output = OcrModelManifest {
        name: String::new(),
        engine: String::new(),
        label: None,
        languages: Vec::new(),
        version: None,
        licence: None,
        files: Vec::new(),
        unknown_keys: Vec::new(),
    };
    let mut assigned = 0u8;
    let mut digests = HashSet::new();
    for (i, raw) in text.trim_start_matches('\u{feff}').lines().enumerate() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with(['#', ';']) {
            continue;
        }
        let fail = |reason| ManifestError::Line { line: i + 1, reason };
        let (key, value) = line.split_once('=').ok_or_else(|| fail(format!("{line:?} is not `key = value`")))?;
        let key = key.trim();
        if key.is_empty() {
            return Err(fail(format!("{line:?} has no key")));
        }
        let value = value.trim();
        let value = value.strip_prefix('"').and_then(|tail| tail.strip_suffix('"')).unwrap_or(value);
        if value.is_empty() {
            return Err(fail(format!("{key} has no value")));
        }
        let key = if key == "license" { "licence" } else { key };
        let known = ["name", "engine", "label", "languages", "version", "licence"];
        if key == "sha256" {
            let (file, hex) = value.rsplit_once(char::is_whitespace).ok_or_else(|| fail(format!("sha256 is {value:?}; use `FILE HEX`")))?;
            let file = file.trim();
            if !safe_relative(file) {
                return Err(fail(format!(
                    "sha256 file {file:?} must be a relative path inside the add-on folder, `/`-separated, with no device names"
                )));
            }
            let digest = decode_digest(hex).ok_or_else(|| fail(format!("sha256 for {file:?}: {hex:?} is not 64 hex digits")))?;
            if !digests.insert(file) {
                return Err(fail(format!("sha256 for {file:?} is given twice")));
            }
            output.files.push(FileDigest { file: file.to_owned(), sha256: digest });
            continue;
        }
        let Some(column) = known.iter().position(|&v| v == key) else {
            output.unknown_keys.push(key.to_owned());
            continue;
        };
        let bit = 1 << column;
        if assigned & bit != 0 {
            return Err(fail(format!("{key} is set twice")));
        }
        assigned |= bit;
        match column {
            0 => output.name = checked_name(value).map_err(fail)?,
            1 if value.len() <= MAX_ENGINE && value.bytes().all(|b| matches!(b,b'a'..=b'z'|b'0'..=b'9'|b'_'|b'-')) => {
                output.engine = value.to_owned()
            }
            1 => return Err(fail(format!("engine is {value:?}; use 1-{MAX_ENGINE} lower-case letters, digits, `_` or `-`"))),
            2 => output.label = Some(valid_text(key, value, MAX_LABEL).map_err(fail)?),
            3 => {
                for tag in value.split(|c: char| c == ',' || c.is_whitespace()).filter(|tag| !tag.is_empty()) {
                    output.languages.push(valid_text("a language tag", tag, MAX_SHORT).map_err(fail)?);
                }
            }
            4 => output.version = Some(valid_text(key, value, MAX_SHORT).map_err(fail)?),
            5 => output.licence = Some(valid_text(key, value, MAX_SHORT).map_err(fail)?),
            _ => {}
        }
    }
    if output.name.is_empty() {
        return Err(ManifestError::Missing("name"));
    }
    if output.engine.is_empty() {
        return Err(ManifestError::Missing("engine"));
    }
    Ok(output)
}

fn valid_text(field: &str, value: &str, limit: usize) -> Result<String, String> {
    if value.chars().take(limit + 1).enumerate().any(|(i, c)| i == limit || c.is_control()) {
        Err(format!("{field} must be at most {limit} characters with no control characters"))
    } else {
        Ok(value.into())
    }
}

pub fn checked_name(value: &str) -> Result<String, String> {
    let bytes = value.as_bytes();
    if bytes.len() <= MAX_NAME
        && bytes.first().is_some_and(u8::is_ascii_alphanumeric)
        && bytes.iter().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
    {
        Ok(value.into())
    } else {
        Err(format!("name is {value:?}; use 1-{MAX_NAME} letters, digits, `.`, `_` or `-`, starting with a letter or digit"))
    }
}

pub(crate) fn safe_relative(path: &str) -> bool {
    if path.len() > MAX_FILE_PATH || path.contains(['\\', ':']) || path.chars().any(char::is_control) {
        return false;
    }
    path.split('/').all(|component| {
        if component.is_empty() || component.ends_with(['.', ' ']) {
            return false;
        }
        let head = component.split_once('.').map_or(component, |(head, _)| head).trim_end_matches(' ');
        if ["con", "prn", "aux", "nul"].iter().any(|reserved| head.eq_ignore_ascii_case(reserved)) {
            return false;
        }
        if let Some((prefix, suffix)) = head.split_at_checked(3) {
            return !(["com", "lpt"].iter().any(|p| prefix.eq_ignore_ascii_case(p))
                && (matches!(suffix, "¹" | "²" | "³") || matches!(suffix.as_bytes(), [b'0'..=b'9'])));
        }
        true
    })
}

fn decode_digest(hex: &str) -> Option<[u8; 32]> {
    let bytes: &[u8; 64] = hex.as_bytes().try_into().ok()?;
    let nibble = |c| match c {
        b'0'..=b'9' => Some(c - b'0'),
        b'a'..=b'f' => Some(c - b'a' + 10),
        b'A'..=b'F' => Some(c - b'A' + 10),
        _ => None,
    };
    let mut digest = [0; 32];
    for (i, pair) in bytes.as_chunks::<2>().0.iter().enumerate() {
        digest[i] = nibble(pair[0])? * 16 + nibble(pair[1])?;
    }
    Some(digest)
}

pub fn to_hex(digest: &[u8; 32]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut value = String::with_capacity(64);
    for &byte in digest {
        value.push(char::from(HEX[usize::from(byte >> 4)]));
        value.push(char::from(HEX[usize::from(byte & 15)]));
    }
    value
}

#[cfg(test)]
mod tests {
    use super::*;

    const HEX: &str = "d2a7720d45a54257208b1e13e36a8479894cb74155a5efe29462512d42f49da9";

    #[test]
    fn every_key_parses() {
        let m = parse_manifest(&format!(
            "\u{feff}# c\n; c\n\nname = tess-ja.v5\nengine=tesseract\nlabel = \"Japanese\"\n\
             languages = ja, en zh\nversion = 5.0\nlicense = Apache-2.0\n\
             sha256 = det.onnx {HEX}\nsha256 = sub dir/rec model.onnx {}\nfuture = x\n",
            HEX.to_uppercase()
        ))
        .unwrap();
        assert_eq!(m.name, "tess-ja.v5");
        assert_eq!(m.label.as_deref(), Some("Japanese"));
        assert_eq!(m.languages, ["ja", "en", "zh"]);
        assert_eq!(m.licence.as_deref(), Some("Apache-2.0"));
        assert_eq!(m.files.len(), 2);
        assert_eq!(m.files[1].file, "sub dir/rec model.onnx");
        assert_eq!(to_hex(&m.files[0].sha256), HEX);
        assert_eq!(m.files[0].sha256, m.files[1].sha256);
        assert_eq!(m.unknown_keys, ["future"]);
    }

    #[test]
    fn name_and_engine_are_required() {
        assert_eq!(parse_manifest("engine = ocrs"), Err(ManifestError::Missing("name")));
        assert_eq!(parse_manifest("name = x"), Err(ManifestError::Missing("engine")));
    }

    #[test]
    fn mistakes_name_the_line() {
        for (text, needle) in [
            ("name = a\nname = b", "line 2: name is set twice"),
            ("licence = a\nlicense = b", "line 2: licence is set twice"),
            ("name = -x", "line 1: name is"),
            ("name = a/b", "line 1: name is"),
            ("engine = Ocrs", "line 1: engine is"),
            ("words", "is not `key = value`"),
            (
                "name = a
engine = ocrs
 = x",
                "line 3: \"= x\" has no key",
            ),
            ("label =", "label has no value"),
            ("sha256 = det.onnx", "use `FILE HEX`"),
            ("sha256 = det.onnx abc", "not 64 hex digits"),
            (&format!("sha256 = det.onnx {}g", &HEX[1..]), "not 64 hex digits"),
            (&format!("sha256 = ../x {HEX}"), "relative path"),
            (&format!("sha256 = /x {HEX}"), "relative path"),
            (&format!("sha256 = C:x {HEX}"), "relative path"),
            (&format!("sha256 = a\\b {HEX}"), "relative path"),
            (&format!("sha256 = a//b {HEX}"), "relative path"),
            (&format!("sha256 = x {HEX}\nsha256 = x {HEX}"), "line 2: sha256 for \"x\" is given twice"),
            (&format!("sha256 = a./b {HEX}"), "relative path"),
        ] {
            let err = parse_manifest(text).unwrap_err().to_string();
            assert!(err.contains(needle), "{text:?} -> {err}");
        }
    }

    #[test]
    fn program_keys_are_only_unknown_keys() {
        let m = parse_manifest("name = t\nengine = tesseract\nkind = program\nprogram = tesseract.exe\ndata = share\n").unwrap();
        assert_eq!(m.unknown_keys, ["kind", "program", "data"]);
    }

    #[test]
    fn windows_device_names_are_refused_on_every_system() {
        for path in ["con", "NUL", "nul.onnx", "models/Aux.txt", "com1", "LPT9.bin", "com\u{b9}", "prn /x"] {
            let err = parse_manifest(&format!("name = n\nengine = e\nsha256 = {path} {HEX}\n")).unwrap_err().to_string();
            assert!(err.contains("device names"), "{path:?} -> {err}");
        }
        for path in ["console.onnx", "com10", "lpt", "nullable/x", "auxiliary.bin", "con-ja/m.onnx"] {
            assert!(parse_manifest(&format!("name = n\nengine = e\nsha256 = {path} {HEX}\n")).is_ok(), "{path:?}");
        }
    }

    #[test]
    fn oversize_and_non_utf8_are_refused() {
        let big = vec![b'#'; MAX_MANIFEST_BYTES + 1];
        assert!(matches!(parse_manifest_bytes(&big), Err(ManifestError::TooLarge { .. })));
        assert_eq!(parse_manifest_bytes(b"name = \xff"), Err(ManifestError::NotUtf8));
    }
}
