//! Skaf Docs file formats. All filesystem operations live behind the platform
//! adapter. Byte imports also work in the browser and cannot fetch local files.
use document::{Block, Document, InlineObject, SectionProps};
use docx as word;
use formats;
use std::{borrow::Cow, fmt, path::Path, sync::Arc};
use units::Region;

#[cfg(not(target_arch = "wasm32"))]
pub(crate) mod language_packs;
mod native;
#[cfg(not(target_arch = "wasm32"))]
mod safe_save;

#[cfg(target_arch = "wasm32")]
#[path = "io/browser.rs"]
mod platform;
#[cfg(not(target_arch = "wasm32"))]
#[path = "io/storage.rs"]
mod platform;
pub use platform::*;

#[cfg(any(test, not(target_arch = "wasm32")))]
pub(crate) use native::NATIVE_MAX_DEPTH;
#[cfg(test)]
pub(crate) use native::json_depth;
#[cfg(not(target_arch = "wasm32"))]
pub(crate) use native::read_json_file_bounded;
#[cfg(all(test, not(target_arch = "wasm32")))]
pub(crate) use safe_save::backup_file_fingerprint;
#[cfg(not(target_arch = "wasm32"))]
pub(crate) use safe_save::{backup_open_file_fingerprint, recovery_record_events};

const WORD_OPEN: [&str; 6] =
    [WORD_PACKAGES[0].extension(), WORD_PACKAGES[1].extension(), WORD_PACKAGES[2].extension(), WORD_PACKAGES[3].extension(), "doc", "dot"];
// Keep the older multipart extension in the picker for existing saved files.
const NATIVE_OPEN: [&str; 3] = ["xml", "wcraft.json", "json"];
const STANDARD_OPEN: &[&str] = formats::EXTENSIONS;

pub const OPEN_EXTS: &[&str] = &{
    // The interchange readers accept text and XHTML aliases. The native
    // picker has historically advertised just TXT and HTML for those formats.
    const HIDDEN_ALIASES: usize = 2;
    let mut result = [""; WORD_OPEN.len() + STANDARD_OPEN.len() + NATIVE_OPEN.len() - HIDDEN_ALIASES];
    let mut next = 0;
    while next < WORD_OPEN.len() {
        result[next] = WORD_OPEN[next];
        next += 1;
    }
    let mut extension = 0;
    while extension < STANDARD_OPEN.len() {
        let name = STANDARD_OPEN[extension];
        if !matches!(name.as_bytes(), b"text" | b"xhtml") {
            result[next] = name;
            next += 1;
        }
        extension += 1;
    }
    extension = 0;
    while extension < NATIVE_OPEN.len() {
        result[next] = NATIVE_OPEN[extension];
        next += 1;
        extension += 1;
    }
    assert!(next == result.len());
    result
};
#[rustfmt::skip]
pub const SAVE_EXTS:&[&str]=&[
    "docx","docm","dotx","dotm","pdf","txt","md","html",
    "rtf","odt","ott","fodt","tex","png","json","xml",
];

fn extension(name: &str) -> Cow<'_, str> {
    let suffix = name.rsplit_once('.').map(|(_, suffix)| suffix).filter(|suffix| !suffix.contains(['/', '\\'])).unwrap_or_default();
    if suffix.bytes().any(|byte| byte.is_ascii_uppercase()) { Cow::Owned(suffix.to_ascii_lowercase()) } else { Cow::Borrowed(suffix) }
}

pub(crate) fn ext_of(name: &str) -> String {
    extension(name).into_owned()
}

const WORD_PACKAGES: [word::Flavor; 4] = [word::Flavor::Document, word::Flavor::MacroDocument, word::Flavor::Template, word::Flavor::MacroTemplate];

pub fn is_word_package(extension: &str) -> bool {
    WORD_PACKAGES.iter().any(|package| extension.eq_ignore_ascii_case(package.extension()))
}

#[derive(Clone, Copy)]
enum ProtectedFormat {
    Word,
    OpenDocument,
}

impl ProtectedFormat {
    fn from_extension(extension: &str) -> Option<Self> {
        if matches!(extension, "odt" | "ott") { Some(Self::OpenDocument) } else { is_word_package(extension).then_some(Self::Word) }
    }
}

pub fn can_encrypt(name: &str) -> bool {
    ProtectedFormat::from_extension(&extension(name)).is_some()
}

#[derive(Debug, Clone, Eq, PartialEq, Default)]
pub struct ExportOptions {
    pub markup: bool,
    pub comments: bool,
    pub word2003: bool,
    pub flatten_radio_controls: bool,
    pub numeral: layout::NumeralMode,
    pub revisions: layout::display::MarkupOptions,
    pub strict: bool,
    pub word_line_metrics: bool,
    pub modern_odf_encryption: bool,
}

#[derive(Default, Clone, Eq, PartialEq)]
pub struct Password {
    value: zeroize::Zeroizing<String>,
}
impl fmt::Debug for Password {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        out.write_str("Password(***)")
    }
}
impl Password {
    pub fn new(secret: &str) -> Self {
        Self { value: secret.to_owned().into() }
    }
    pub fn as_str(&self) -> &str {
        self.value.as_str()
    }
    pub fn as_mut_string(&mut self) -> &mut String {
        &mut self.value
    }
    pub fn is_empty(&self) -> bool {
        self.as_str().is_empty()
    }
}

pub fn wrong_password(message: &str) -> bool {
    message.contains(word::WRONG_PASSWORD)
}
pub fn needs_password(message: &str) -> bool {
    message.contains(word::PASSWORD_REQUIRED)
}
pub fn decode_text(input: &[u8]) -> String {
    formats::txt::decode(input)
}
pub fn region_page(region: &Region) -> SectionProps {
    let mut page = SectionProps::default();
    (_, page.page_w, page.page_h) = region.paper();
    page
}

fn page_defaults(region: Option<&Region>) -> SectionProps {
    match region {
        Some(region) => region_page(region),
        None => region_page(&Region::default()),
    }
}

type Opened = Result<(Document, bool), String>;

pub fn open_bytes(name: &str, input: &[u8]) -> Result<Document, String> {
    let (document, _) = open_bytes_with(name, input, None)?;
    Ok(document)
}

pub fn open_bytes_with(name: &str, input: &[u8], key: Option<&str>) -> Opened {
    open_prepared(name, input, key, None)
}

pub fn open_bytes_in(name: &str, input: &[u8], key: Option<&str>, region: &Region) -> Opened {
    open_prepared(name, input, key, Some(region))
}

fn open_prepared(name: &str, input: &[u8], key: Option<&str>, region: Option<&Region>) -> Opened {
    let (doc, locked) = Import { name, input, key, page: page_defaults(region) }.parse()?;
    Ok((prepare(doc), locked))
}

pub fn open_docx_copy_preview(input: &[u8]) -> Option<Document> {
    word::read_copy_preview(input, &word_options(None)).map(prepare)
}

pub fn repair_docx_lines(input: &[u8]) -> Option<(Document, usize)> {
    let (doc, removed) = word::read_repairing_lines(input, &word_options(None))?;
    Some((prepare(doc), removed))
}

fn word_options(password: Option<&str>) -> word::ReadOptions<'_> {
    word::ReadOptions::new(password).with_importer(&import_part)
}
pub(crate) fn read_docx(input: &[u8], key: Option<&str>) -> Result<Document, word::DocxError> {
    word::read_with(input, &word_options(key))
}

fn prepare(mut doc: Document) -> Document {
    doc.ensure_nonempty();
    crate::cmd::references::refresh_date_fields(&mut doc);
    let imports = font_payloads(word::embedded_fonts(&doc), 256 * 1024 * 1024);
    if !imports.is_empty() {
        let handle = font_store::FontDb::global().register_embedded_fonts(imports);
        doc.retain_embedded_fonts(handle);
    }
    doc
}

fn font_payloads(fonts: Vec<word::EmbeddedFont>, mut allowance: usize) -> Vec<(Vec<u8>, String)> {
    use font_store as fonts;
    let mut accepted = Vec::new();
    for word::EmbeddedFont { data, name, .. } in fonts {
        if allowance == 0 {
            break;
        }
        if data.len() > fonts::MAX_FONT_FILE_BYTES {
            continue;
        }
        let raw = match fonts::sniff(&data) {
            None => continue,
            Some(kind) if kind.is_web() => match fonts::decode_font_file(&data) {
                Ok(decoded) => decoded,
                Err(_) => continue,
            },
            Some(_) => data,
        };
        if raw.len() > allowance {
            log::warn!("Document font quota reached");
            break;
        }
        allowance -= raw.len();
        accepted.push((raw, name));
    }
    accepted
}

#[derive(PartialEq, Eq, Clone, Copy)]
enum Signature {
    Package,
    Compound,
    RichText,
    Xml,
    Web,
    Archive,
    Unknown,
}
impl Signature {
    fn inspect(data: &[u8]) -> Self {
        if data.starts_with(b"PK\x03\x04") {
            return Self::Package;
        }
        if data.starts_with(b"\xd0\xcf\x11\xe0\xa1\xb1\x1a\xe1") {
            return Self::Compound;
        }
        if data.starts_with(br"{\rtf") {
            return Self::RichText;
        }
        let prefix = data.strip_prefix(b"\xef\xbb\xbf").unwrap_or(data).trim_ascii_start();
        if (matches!(data, [0xfe, 0xff, ..] | [0xff, 0xfe, ..]) || prefix.starts_with(b"<")) && !matches!(word::sniff_xml(data), word::XmlKind::Other)
        {
            return Self::Xml;
        }
        if web_header(data) {
            return Self::Web;
        }
        if formats::mht::is_mht(data) {
            return Self::Archive;
        }
        Self::Unknown
    }
}
fn web_header(input: &[u8]) -> bool {
    let mut header = decode_text(&input[..input.len().min(4096)]);
    header.make_ascii_lowercase();
    let mut remaining = header.trim_start_matches(['\u{feff}', '\n', '\r', ' ', '\t']);
    for _ in 0..64 {
        let close = match remaining.as_bytes() {
            [b'<', b'!', b'-', b'-', ..] => "-->",
            [b'<', b'?', ..] => "?>",
            _ => break,
        };
        let Some((_, rest)) = remaining.split_once(close) else { return false };
        remaining = rest.trim_start();
    }
    ["<html", "<!doctype html"].iter().any(|tag| {
        remaining.strip_prefix(tag).is_some_and(|tail| tail.as_bytes().first().is_none_or(|b| b.is_ascii_whitespace() || b"/>".contains(b)))
    })
}

struct Import<'a> {
    name: &'a str,
    input: &'a [u8],
    key: Option<&'a str>,
    page: SectionProps,
}
impl Import<'_> {
    fn parse(&self) -> Opened {
        use Signature::*;
        let suffix = ext_of(self.name);
        let ext = suffix.as_str();
        let expectation = match ext {
            "doc" | "dot" => Some(Compound),
            "docx" | "dotx" | "docm" | "dotm" => Some(Package),
            "rtf" => Some(RichText),
            _ => None,
        };
        if let Some(expected) = expectation {
            let kind = Signature::inspect(self.input);
            if kind == Compound && word::is_encrypted(self.input) {
                return self.encrypted_word();
            }
            if kind != Unknown && kind != expected {
                return self.detected(ext, kind, true);
            }
            if expected == Compound {
                return self.legacy();
            }
        }
        let doc = match ext {
            "txt" | "text" => formats::txt::import_on(self.input, &self.page),
            "json" => {
                let mut state = native::read_native(self.input).map_err(|e| format!("{}: {e}", self.name))?;
                state.normalize_runs();
                state
            }
            "odt" | "ott" if formats::odt::is_encrypted(self.input) => return self.encrypted_odt(),
            _ => match crate::io_ext::open(ext, self.input, &self.page) {
                Some(result) => result?,
                None => return self.detected(ext, Signature::inspect(self.input), false),
            },
        };
        Ok((doc, false))
    }
    fn encrypted_word(&self) -> Opened {
        read_docx(self.input, self.key).map(|doc| (doc, true)).map_err(|e| e.to_string())
    }
    fn encrypted_odt(&self) -> Opened {
        use formats::odt;
        let key = self.key.ok_or_else(|| format!("ODT: {}", word::PASSWORD_REQUIRED))?;
        let plain = odt::decrypt(self.input, key).map_err(|e| match e {
            odt::CryptError::WrongPassword => format!("ODT: {}", word::WRONG_PASSWORD),
            err => err.to_string(),
        })?;
        let data = zeroize::Zeroizing::new(plain);
        let doc = crate::io_ext::open("odt", &data, &self.page).ok_or("ODT: no reader")??;
        Ok((doc, true))
    }
    fn legacy(&self) -> Opened {
        use docbin::{self as binary, DocbinError};
        let book = binary::read_with_password(self.input, self.key).map_err(|e| match e {
            DocbinError::WrongPassword => word::WRONG_PASSWORD.to_owned(),
            DocbinError::PasswordRequired => word::PASSWORD_REQUIRED.to_owned(),
            other => other.to_string(),
        })?;
        Ok((book, binary::is_encrypted(self.input)))
    }
    fn detected(&self, ext: &str, kind: Signature, web: bool) -> Opened {
        use Signature::*;
        let name = self.name;
        let bytes = self.input;
        let reject = |why: String| format!("{name}: not a document Skaf Docs can open ({why})");
        let result = match kind {
            Compound if word::is_encrypted(bytes) => return self.encrypted_word(),
            Compound => return self.legacy().map_err(|e| if needs_password(&e) || wrong_password(&e) { e } else { reject(e) }),
            Package => read_docx(bytes, None).map_err(|e| reject(e.to_string()))?,
            Xml => word::read_xml(bytes).map_err(|e| format!("{name}: {e}"))?,
            RichText => formats::rtf::import(bytes)?,
            Web | Archive if web => {
                let (format, label) = if kind == Web { ("html", "pages") } else { ("mht", "archives") };
                crate::io_ext::open(format, bytes, &self.page).ok_or_else(|| format!("{name}: can't open web {label}"))??
            }
            _ if formats::txt::is_text(bytes) => formats::txt::import_on(bytes, &self.page),
            _ if ext.is_empty() => return Err(format!("{name}: not a document or text file Skaf Docs can open")),
            _ => return Err(format!("{name} is not a document Skaf can open. Unsupported format `.{ext}`")),
        };
        Ok((result, false))
    }
}

/// Decode alternate content with no network or file resolver. Nested Word
/// packages stay under the DOCX reader's depth and expansion budgets.
fn import_part(part: &word::AltChunk<'_>) -> Option<Document> {
    let mut media = part.content_type.split(';');
    let mime = media.next()?.trim().to_ascii_lowercase();
    let charset = media.find_map(|item| {
        let (key, value) = item.split_once('=')?;
        key.trim().eq_ignore_ascii_case("charset").then(|| value.trim().trim_matches(['"', '\'']))
    });
    let suffix = ext_of(part.part);
    let ext = suffix.as_str();
    let bytes = part.bytes;
    let mut child = if matches!(ext, "mht" | "mhtml")
        || matches!(mime.as_str(), "message/rfc822" | "application/x-mimearchive")
        || mime.starts_with("multipart/")
        || formats::mht::is_mht(bytes)
    {
        formats::mht::import(bytes).ok()?
    } else if ext == "rtf" || mime.contains("rtf") || bytes.starts_with(br"{\rtf") {
        formats::rtf::import(bytes).ok()?
    } else if matches!(ext, "htm" | "html" | "xhtml") || mime.contains("html") {
        formats::html::import_page(&formats::html::decode_as(bytes, charset), &|_| None).ok()?
    } else if mime == "text/plain" || ext == "txt" {
        formats::txt::import(bytes)
    } else if matches!(mime.as_str(), "text/markdown" | "text/x-markdown") || matches!(ext, "md" | "markdown") {
        formats::import("md", bytes)?.ok()?
    } else if matches!(ext, "xml" | "wml") && matches!(word::sniff_xml(bytes), word::XmlKind::WordMl2003) {
        word::read_xml(bytes).ok()?
    } else {
        return None;
    };
    fit_pictures(&mut child);
    Some(child)
}

pub(crate) fn text_width(doc: &Document) -> f32 {
    let mut narrowest = 4000_f32;
    for (_, section) in doc.sections().iter() {
        narrowest = narrowest.min(section.text_width());
    }
    narrowest.max(36.)
}
fn image_scale(image: &InlineObject, limit: f32) -> Option<f32> {
    match image {
        InlineObject::Image { float, w, .. } if float.wrap == document::para::Wrap::Inline && w.is_finite() && *w > limit => Some(limit / w),
        _ => None,
    }
}

pub(crate) fn fit_block_pictures(block: &mut Block, limit: f32) {
    if !limit.is_finite() || limit <= 0.0 {
        return;
    }
    crate::cmd::paste::each_para(block, 0, &mut |para| {
        let mut resized = false;
        for image in &mut para.objects {
            let Some(scale) = image_scale(image, limit) else { continue };
            if let InlineObject::Image { w, h, .. } = image {
                (*w, *h) = (limit, (*h * scale).max(1.0));
                resized = true;
            }
        }
        if resized {
            para.touch();
        }
    });
}

pub(crate) fn fit_pictures(doc: &mut Document) {
    let limit = text_width(doc);
    for block in &mut doc.body {
        if block.as_para().is_some_and(|para| !para.objects.iter().any(|image| image_scale(image, limit).is_some())) {
            continue;
        }
        fit_block_pictures(Arc::make_mut(block), limit);
    }
}

pub fn save_bytes(name: &str, book: &Document) -> Result<Vec<u8>, String> {
    encode(name, &extension(name), book, &ExportOptions::default())
}

pub fn save_bytes_opts(name: &str, book: &Document, options: &ExportOptions) -> Result<Vec<u8>, String> {
    encode(name, &extension(name), book, options)
}

fn encode(name: &str, ext: &str, book: &Document, options: &ExportOptions) -> Result<Vec<u8>, String> {
    match ext {
        "json" => serde_json::to_vec_pretty(book).map_err(|e| e.to_string()),
        "text" | "txt" => {
            let plain = formats::txt::export(book);
            if options.comments && options.markup {
                return Ok(formats::comments::append("txt", book, plain));
            }
            Ok(plain)
        }
        _ => crate::io_ext::save(ext, book, options).ok_or_else(|| format!("{name}: can't save as `.{ext}`"))?,
    }
}

pub fn save_bytes_with(name: &str, book: &Document, password: Option<&str>, options: &ExportOptions) -> Result<Vec<u8>, String> {
    Ok(encode_for_publication(name, book, password, options)?.0)
}

fn encode_for_publication(name: &str, book: &Document, password: Option<&str>, options: &ExportOptions) -> Result<(Vec<u8>, bool), String> {
    let ext = extension(name);
    let output = encode(name, &ext, book, options)?;
    let Some((key, protected)) = password.zip(ProtectedFormat::from_extension(&ext)) else { return Ok((output, false)) };
    let plain = zeroize::Zeroizing::new(output);
    let encrypted = match protected {
        ProtectedFormat::OpenDocument if options.modern_odf_encryption => {
            formats::odt::encrypt_modern(&plain, key).map_err(|error| error.to_string())
        }
        ProtectedFormat::OpenDocument => formats::odt::encrypt(&plain, key).map_err(|error| error.to_string()),
        ProtectedFormat::Word => word::encrypt(&plain, key).map_err(|error| error.to_string()),
    }?;
    Ok((encrypted, true))
}

pub const MAX_READ_FILE: u64 = 2 * 1024 * 1024 * 1024;
pub const OPEN_DOCUMENT_FILE: &str = "Choose another name. This file belongs to an open document";
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FileCheckKind {
    Access,
    Directory,
    Symlink,
    Missing,
    Size,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileCheckError<Diagnostic = String> {
    pub kind: FileCheckKind,
    pub detail: Diagnostic,
}

impl<Diagnostic> FileCheckError<Diagnostic> {
    fn new(kind: FileCheckKind, detail: Diagnostic) -> Self {
        Self { kind, detail }
    }
}

impl<Diagnostic: fmt::Display> fmt::Display for FileCheckError<Diagnostic> {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.detail.fmt(out)
    }
}
#[derive(PartialEq, Eq, Copy, Clone, Debug)]
pub struct FileStamp {
    observed: (u64, Option<std::time::SystemTime>),
}

pub fn wasm_read_file_fallback(path: &str) -> Result<Vec<u8>, String> {
    Err(format!("Select {path} with the file picker. Local files are opened through the browser on the web"))
}
pub fn open_path(path: &Path) -> Result<Document, String> {
    let (document, _) = platform::open_path_with_region(path, None, None)?;
    Ok(document)
}

pub fn open_path_with(path: &Path, key: Option<&str>) -> Opened {
    platform::open_path_with_region(path, key, None)
}

pub fn save_path(path: &Path, book: &Document) -> Result<(), String> {
    let options = ExportOptions::default();
    save_path_checked(path, book, None, &options, None)?;
    Ok(())
}

pub fn save_text_path(path: &Path, text: &str) -> Result<(), String> {
    save_text_path_checked(path, text, None).map(drop)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn decoded_font_limit_preserves_allocations_and_stops_at_first_overrun() {
        let record = |data: &[u8]| word::EmbeddedFont { style: word::FontStyle::Regular, name: "Embedded".into(), data: data.to_vec() };
        let first = record(b"OTTO1234");
        let initial = first.data.as_ptr();
        let inputs = vec![record(b"unknown"), first, record(b"OTTO5678"), record(b"OTTO9012")];
        let accepted = font_payloads(inputs, 16);
        assert_eq!(accepted.len(), 2);
        assert_eq!(accepted[0].0.as_ptr(), initial);
        assert_eq!(accepted[1].0, b"OTTO5678");
    }

    #[test]
    fn alternate_document_formats_import_as_editable_paragraphs() {
        let xml=br#"<w:wordDocument xmlns:w="http://schemas.microsoft.com/office/word/2003/wordml"><w:body><w:p><w:r><w:t>Parcel</w:t></w:r></w:p></w:body></w:wordDocument>"#;
        for (part, content_type, bytes) in [
            ("chunk.bin", "text/markdown; charset=UTF-8", b"## Parcel".as_slice()),
            ("chunk.xml", "application/xml", xml.as_slice()),
            ("other.html", "TEXT/HTML; Charset = 'utf-8'", b"<p>Parcel</p>".as_slice()),
        ] {
            let imported = import_part(&word::AltChunk { part, content_type, bytes }).unwrap();
            assert_eq!(imported.plain_text(document::StoryRef::Body).trim(), "Parcel", "{part}");
        }
        assert!(import_part(&word::AltChunk { part: "invalid.xml", content_type: "application/xml", bytes: b"<misc/>" }).is_none());
    }
    #[test]
    fn password_logging_and_mismatched_content() {
        let secret = Password::new("hidden");
        assert_eq!(format!("{secret:?}"), "Password(***)");
        let body = br"{\rtf1\ansi Note}";
        for label in ["draft.doc", "draft.docx", "draft", "sample.weird"] {
            let doc = open_bytes(label, body).unwrap();
            assert_eq!(doc.plain_text(document::StoryRef::Body).trim(), "Note");
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn local_image_probe_and_repeated_hits_consume_the_same_budget() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("local file");
        std::fs::write(&path, [0; 12]).unwrap();
        let photos = LocalImages::with_limits(folder.path(), 12, 24);
        let first = photos.load("local%20file?cache=4").unwrap();
        assert!(photos.load("%2fetc/profile").is_none());
        assert!(photos.load("%68ttp%3A//example.net/a").is_none());
        let second = photos.load("./local file").unwrap();
        assert!(Arc::ptr_eq(&first, &second));
        assert!(photos.load("local file").is_none());
        let sparse = std::fs::File::create(folder.path().join("sparse")).unwrap();
        sparse.set_len(1 << 24).unwrap();
        let photos = LocalImages::with_limits(folder.path(), 12, 24);
        assert!(photos.load("sparse").is_none());
        assert!(photos.load("local file").is_none());
    }

    #[cfg(unix)]
    #[test]
    fn automation_never_authorizes_a_lossy_substitute_for_a_filename() {
        use std::os::unix::ffi::OsStringExt;
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join(std::ffi::OsString::from_vec(vec![0xff]));
        // Some Unix filesystems require Unicode filenames. Always install
        // the valid substitute and verify denial before any filesystem access.
        std::fs::write(dir.path().join("�"), b"wrong file").unwrap();
        if std::fs::write(&file, b"draft").is_ok() {
            assert_eq!(read_document(&file).unwrap(), b"draft");
        }
        let access = crate::file_access::AutomationRoots::new(Some(dir.path()), None).unwrap();
        let result = crate::file_access::confine(access.as_ref(), || read_document(&file));
        assert_eq!(result.unwrap_err(), "automation path rejected: invalid filename encoding");
    }
}
