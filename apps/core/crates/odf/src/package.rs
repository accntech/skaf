use archive::{Archive, Compression, Limits, Writer, sanitize_path};
use std::{cell::RefCell, collections::HashSet, fmt::Write};
use xml_tree::{DECL, esc_attr};

pub(crate) const MANIFEST: &str = "META-INF/manifest.xml";
pub(crate) const NS: &str = "urn:oasis:names:tc:opendocument:xmlns:manifest:1.0";
pub(crate) const TOTAL: u64 = 512 << 20;
pub(crate) const PART: u64 = 256 << 20;
const MAX_ENTRIES: u64 = 10_000;
pub struct Package<'a> {
    archive: RefCell<Archive<'a>>,
    names: Box<[Box<str>]>,
}
impl<'a> Package<'a> {
    pub fn open(input: &'a [u8]) -> Result<Self, String> {
        let mut archive = Archive::open(input, Limits::new(MAX_ENTRIES, TOTAL)).map_err(|e| e.to_string())?;
        if archive.has_duplicate_names() || archive.has_traversal_component() || archive.has_overlapping_files().map_err(|e| e.to_string())? {
            return Err("OpenDocument has ambiguous or unsafe archive members".into());
        }
        let names = archive.names().map(|s| s.into_owned().into_boxed_str()).collect();
        Ok(Self { archive: RefCell::new(archive), names })
    }
    pub fn names(&self) -> impl DoubleEndedIterator<Item = &str> + ExactSizeIterator {
        self.names.iter().map(AsRef::as_ref)
    }
    pub fn contains(&self, name: &str) -> bool {
        self.archive.borrow().contains(name)
    }
    pub fn read(&self, name: &str) -> Result<Vec<u8>, String> {
        let max = match name {
            MANIFEST => 16 << 20,
            "mimetype" => 4096,
            _ => PART,
        };
        self.read_bounded(name, max)
    }
    pub(crate) fn read_bounded(&self, name: &str, max: u64) -> Result<Vec<u8>, String> {
        self.archive.borrow_mut().read(name, max).map_err(|e| e.to_string())?.ok_or_else(|| format!("Missing OpenDocument part {name}"))
    }
}
enum Publication {
    Recording,
    Failed(String),
}

pub struct PackageWriter {
    zip: Writer,
    manifest: String,
    names: HashSet<String>,
    publication: Publication,
    left: u64,
}
impl PackageWriter {
    pub fn new(mime: &str) -> Self {
        let mut zip = Writer::new();
        let publication = match zip.add("mimetype", mime.as_bytes(), Compression::Stored) {
            Ok(()) => Publication::Recording,
            Err(error) => Publication::Failed(error.to_string()),
        };
        let manifest = format!(
            r#"{DECL}<manifest:manifest xmlns:manifest="{NS}" manifest:version="1.3"><manifest:file-entry manifest:full-path="/" manifest:version="1.3" manifest:media-type="{}"/>"#,
            esc_attr(mime)
        );
        Self { zip, manifest, names: HashSet::new(), publication, left: TOTAL }
    }
    pub fn add(&mut self, name: &str, kind: &str, data: &[u8]) -> Result<(), String> {
        if let Publication::Failed(err) = &self.publication {
            return Err(err.clone());
        }
        if sanitize_path(name) != Some(name)
            || name.contains(['\\', '\0'])
            || matches!(name, "mimetype" | MANIFEST)
            || !self.names.insert(name.to_owned())
        {
            return Err("Duplicate or invalid OpenDocument file name".into());
        }
        let bytes = data.len() as u64;
        if bytes > PART || bytes > self.left || self.names.len() as u64 > MAX_ENTRIES - 2 {
            return Err("OpenDocument package exceeds storage limits".into());
        }
        self.left -= bytes;
        let _ = write!(self.manifest, r#"<manifest:file-entry manifest:full-path="{}" manifest:media-type="{}"/>"#, esc_attr(name), esc_attr(kind));
        self.zip.add(name, data, Compression::Deflated).map_err(|e| e.to_string())
    }
    pub fn file(&mut self, name: &str, kind: &str, data: &[u8]) {
        if let Err(err) = self.add(name, kind, data) {
            self.publication = Publication::Failed(err);
        }
    }
    pub fn finish(mut self) -> Result<Vec<u8>, String> {
        if let Publication::Failed(err) = self.publication {
            return Err(err);
        }
        self.manifest.push_str("</manifest:manifest>");
        if self.manifest.len() > 16 << 20 || self.manifest.len() as u64 > self.left {
            return Err("OpenDocument manifest exceeds storage limits".into());
        }
        self.zip.add(MANIFEST, self.manifest.as_bytes(), Compression::Deflated).map_err(|e| e.to_string())?;
        self.zip.finish().map_err(|e| e.to_string())
    }
}
