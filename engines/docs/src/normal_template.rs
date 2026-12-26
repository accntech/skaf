//! User defaults saved in Normal.dotx. The parts property identifies the settings
//! that should override a new document's built-in formatting and regional paper size.
use skaf_docs_model::{Block, CharProps, Document, SectionProps, Settings, StyleSheet, interop::LEGACY_NORMAL_PARTS};
use std::sync::{Arc, RwLock};

pub const MAX_TEMPLATE_BYTES: usize = 8 * 1024 * 1024;
pub const FILE_NAME: &str = "Normal.dotx";
pub const PARTS_PROPERTY: &str = "SkafDocsNormalParts";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Part {
    Styles,
    Theme,
    Page,
}

const COMPONENTS: [(Part, &str); 3] = [(Part::Styles, "styles"), (Part::Theme, "theme"), (Part::Page, "page")];

/// A host can supply persistent storage to a session. A missing template is
/// represented by `None`. Saves replace the entire previous file atomically.
pub trait NormalStore: Send + Sync {
    fn load(&self) -> Result<Option<Vec<u8>>, String>;

    /// Keep storage errors distinct from parse failures. A damaged template
    /// can be replaced, while a temporary read failure must prevent a write.
    fn load_shared(&self) -> Result<Option<Arc<Vec<u8>>>, String> {
        self.load().map(|data| data.map(Arc::new))
    }
    fn save(&self, bytes: &[u8]) -> Result<(), String>;
    fn reset(&self) -> Result<(), String>;
}

/// Readers take a snapshot before cloning the bytes, so a large read does not
/// hold up a writer or prevent other readers from taking their own snapshots.
#[derive(Default)]
pub struct MemoryStore(RwLock<Option<Arc<Vec<u8>>>>);

impl MemoryStore {
    pub fn new() -> Arc<MemoryStore> {
        Arc::default()
    }
    fn snapshot(&self) -> Option<Arc<Vec<u8>>> {
        self.0.read().unwrap_or_else(|error| error.into_inner()).clone()
    }

    fn publish(&self, data: Option<&[u8]>) -> Result<(), String> {
        let owned = data
            .map(|bytes| {
                check_size(bytes, true)?;
                Ok::<_, String>(Arc::new(bytes.to_vec()))
            })
            .transpose()?;
        self.exchange(owned);
        Ok(())
    }

    fn exchange(&self, next: Option<Arc<Vec<u8>>>) {
        let mut slot = self.0.write().unwrap_or_else(|error| error.into_inner());
        let retired = std::mem::replace(&mut *slot, next);
        drop(slot);
        drop(retired);
    }

    pub fn put(&self, bytes: Option<Vec<u8>>) {
        self.exchange(bytes.map(Arc::new));
    }

    pub fn get(&self) -> Option<Vec<u8>> {
        self.snapshot().map(Arc::unwrap_or_clone)
    }
}

impl NormalStore for MemoryStore {
    fn load(&self) -> Result<Option<Vec<u8>>, String> {
        Ok(self.get())
    }

    fn load_shared(&self) -> Result<Option<Arc<Vec<u8>>>, String> {
        Ok(self.snapshot())
    }

    fn save(&self, bytes: &[u8]) -> Result<(), String> {
        self.publish(Some(bytes))
    }
    fn reset(&self) -> Result<(), String> {
        self.publish(None)
    }
}

#[cfg(not(target_arch = "wasm32"))]
pub struct FileStore<Location = std::path::PathBuf>(Location);

#[cfg(not(target_arch = "wasm32"))]
impl FileStore {
    pub fn in_dir(dir: &std::path::Path) -> Arc<FileStore> {
        Arc::new(Self(dir.join(FILE_NAME)))
    }
}

#[cfg(not(target_arch = "wasm32"))]
impl<Location: AsRef<std::path::Path> + Send + Sync> NormalStore for FileStore<Location> {
    fn load(&self) -> Result<Option<Vec<u8>>, String> {
        crate::io::read_app_file(self.path(), MAX_TEMPLATE_BYTES as u64)
    }
    fn save(&self, bytes: &[u8]) -> Result<(), String> {
        self.update(Some(bytes))
    }
    fn reset(&self) -> Result<(), String> {
        self.update(None)
    }
}

#[cfg(not(target_arch = "wasm32"))]
impl<Location: AsRef<std::path::Path>> FileStore<Location> {
    pub fn path(&self) -> &std::path::Path {
        self.0.as_ref()
    }

    fn update(&self, data: Option<&[u8]>) -> Result<(), String> {
        let destination = self.path();
        match data {
            Some(bytes) => {
                check_size(bytes, true)?;
                crate::io::write_app_file(destination, bytes)
            }
            None => crate::io::remove_app_file(destination),
        }
    }
}

fn check_size(bytes: &[u8], writing: bool) -> Result<(), String> {
    if bytes.len() <= MAX_TEMPLATE_BYTES {
        return Ok(());
    }
    let prefix = if writing { "the Normal template would be" } else { "it is" };
    Err(format!("{prefix} larger than {} MB", MAX_TEMPLATE_BYTES / (1024 * 1024)))
}

pub fn empty() -> Document {
    const TITLE: &str = "Normal";
    let mut result = Document::new();
    TITLE.clone_into(&mut result.core.title);
    result
}

fn stores_language(styles: &StyleSheet) -> bool {
    std::iter::once(&styles.default_chr)
        .chain(styles.styles.iter().map(|style| &style.chr))
        .any(|p| p.lang.is_some() || p.lang_ea.is_some() || p.lang_bidi.is_some())
}

fn omit_languages(styles: &mut StyleSheet) {
    for props in std::iter::once(&mut styles.default_chr).chain(styles.styles.iter_mut().map(|style| &mut style.chr)) {
        let CharProps { lang, lang_ea, lang_bidi, .. } = props;
        *lang = None;
        *lang_ea = None;
        *lang_bidi = None;
    }
}

/// Read user defaults with the same bounded package reader as a regular DOCX.
pub fn parse(bytes: &[u8]) -> Result<Document, String> {
    check_size(bytes, false)?;
    if skaf_docs_docx::is_encrypted(bytes) {
        return Err("it is encrypted".to_owned());
    }
    let mut settings = skaf_docs_docx::read(bytes).map_err(|error| error.to_string())?;
    if stores_language(&settings.styles) {
        omit_languages(Arc::make_mut(&mut settings.styles));
    }
    Ok(settings)
}

/// Serialize a Word template. Proofing preferences belong to the session.
pub fn to_bytes(doc: &Document) -> Result<Vec<u8>, String> {
    let mut cleaned;
    let source = if stores_language(&doc.styles) {
        cleaned = doc.clone();
        omit_languages(Arc::make_mut(&mut cleaned.styles));
        &cleaned
    } else {
        doc
    };
    let output = crate::io::save_bytes(FILE_NAME, source)?;
    check_size(&output, true)?;
    Ok(output)
}

/// Read the current parts property first, including when its value is empty.
pub fn parts(doc: &Document) -> Vec<Part> {
    let Some(labels) = doc.custom_prop(PARTS_PROPERTY).or_else(|| doc.custom_prop(LEGACY_NORMAL_PARTS)) else {
        return Vec::new();
    };
    let mut present = [false; 3];
    for label in labels.split_whitespace() {
        if let Some(index) = COMPONENTS.iter().position(|(_, name)| *name == label) {
            present[index] = true;
        }
    }
    COMPONENTS.iter().zip(present).filter_map(|(&(part, _), found)| found.then_some(part)).collect()
}

pub fn mark(doc: &mut Document, part: Part) {
    let mut list = parts(doc);
    if !list.contains(&part) {
        list.push(part);
    }
    let mut labels = String::new();
    for item in list {
        if !labels.is_empty() {
            labels.push(' ');
        }
        if let Some((_, word)) = COMPONENTS.iter().find(|(key, _)| *key == item) {
            labels.push_str(word);
        }
    }
    doc.remove_custom_prop(LEGACY_NORMAL_PARTS);
    doc.set_custom_prop(PARTS_PROPERTY, &labels);
}

pub fn apply_to_blank(doc: &mut Document, template: &Document) {
    apply(doc, template, |blank, source| {
        blank.styles = Arc::clone(&source.styles);
        blank.numbering = Arc::clone(&source.numbering);
    });
}

pub fn apply_to_import(doc: &mut Document, template: &Document) {
    apply(doc, template, |imported, source| {
        crate::cmd::templates::apply_template_styles(imported, source);
    });
}

fn apply(doc: &mut Document, template: &Document, styles: impl FnOnce(&mut Document, &Document)) {
    let active = parts(template);
    if active.contains(&Part::Styles) {
        styles(doc, template);
    }
    if active.contains(&Part::Theme) {
        copy_theme(&mut doc.settings, &template.settings);
    }
    if active.contains(&Part::Page) {
        copy_page(doc, template);
    }
}

/// Keep the transitive list definitions referenced by paragraph styles.
pub(crate) fn drop_unused_lists(template: &mut Document) {
    use std::collections::HashSet;
    if template.numbering.nums.is_empty() && template.numbering.abstracts.is_empty() {
        return;
    }
    let lists: HashSet<_> = template.styles.styles.iter().filter_map(|s| s.para.numbering.map(|v| v.num())).collect();
    let abstracts: HashSet<_> = template.numbering.nums.iter().filter(|n| lists.contains(&n.id)).map(|n| n.abstract_id).collect();
    let nums = &template.numbering;
    if nums.nums.iter().all(|n| lists.contains(&n.id)) && nums.abstracts.iter().all(|a| abstracts.contains(&a.id)) {
        return;
    }
    let nums = Arc::make_mut(&mut template.numbering);
    nums.abstracts.retain(|a| abstracts.contains(&a.id));
    nums.nums.retain(|n| lists.contains(&n.id));
    nums.durable_ids.retain(|id, _| lists.contains(id));
}

pub(crate) fn copy_theme(to: &mut Settings, from: &Settings) {
    to.theme_name.clone_from(&from.theme_name);
    to.theme_colors.clone_from(&from.theme_colors);
    to.minor_font.clone_from(&from.minor_font);
    to.major_font.clone_from(&from.major_font);
}

/// Section-ending paragraphs and the final implicit section all receive the
/// same page setup. Ordinary paragraphs and table contents stay shared.
pub(crate) fn copy_page(to: &mut Document, from: &Document) {
    let source = &from.last_section;
    for block in &mut to.body {
        if block.as_para().is_some_and(|p| p.section.is_some())
            && let Block::Text(paragraph) = Arc::make_mut(block)
            && let Some(section) = paragraph.section.as_deref_mut()
        {
            page_setup_onto(section, source);
        }
    }
    page_setup_onto(&mut to.last_section, source);
    to.settings.mirror_margins = from.settings.mirror_margins;
    to.settings.even_odd_headers = from.settings.even_odd_headers;
}

pub(crate) fn page_setup_onto(sp: &mut SectionProps, src: &SectionProps) {
    (sp.page_w, sp.page_h, sp.landscape) = (src.page_w, src.page_h, src.landscape);
    (sp.margin_left, sp.margin_right) = (src.margin_left, src.margin_right);
    (sp.margin_top, sp.margin_bottom) = (src.margin_top, src.margin_bottom);
    (sp.header, sp.footer, sp.gutter) = (src.header, src.footer, src.gutter);
    (sp.title_page, sp.valign) = (src.title_page, src.valign);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn template_package_preserves_selected_components_and_removes_language() {
        let mut source = empty();
        let sheet = Arc::make_mut(&mut source.styles);
        let font = &mut sheet.default_chr;
        font.size = Some(15.);
        font.font = Some("Garamond".into());
        font.lang = Some("en-AU".into());
        font.lang_ea = Some("ja-JP".into());
        font.lang_bidi = Some("ar-SA".into());
        for style in &mut sheet.styles {
            style.chr.lang = Some("de-DE".into());
        }
        source.last_section.margin_left = 83.;
        for item in [Part::Page, Part::Styles, Part::Page] {
            mark(&mut source, item);
        }
        let data = to_bytes(&source).expect("save defaults");
        assert_eq!(FILE_NAME, "Normal.dotx");
        let mut zip = skaf_docs_archive::Archive::open(&data, skaf_docs_archive::Limits::new(2048, 64 << 20)).expect("package");
        let raw = zip.read("[Content_Types].xml", 1 << 20).expect("read content types").expect("content types");
        let types = std::str::from_utf8(&raw).expect("XML");
        assert!(types.contains("wordprocessingml.template.main+xml"));
        assert!(!types.contains("wordprocessingml.document.main+xml"));
        let template = parse(&data).expect("load defaults");
        assert_eq!(parts(&template), [Part::Styles, Part::Page]);
        assert_eq!(template.last_section.margin_left, 83.);
        let c = &template.styles.default_chr;
        assert_eq!((c.font.as_deref(), c.size), (Some("Garamond"), Some(15.)));
        assert!(!stores_language(&template.styles));
        assert_eq!(source.styles.default_chr.lang.as_deref(), Some("en-AU"));
    }

    #[test]
    fn migrate_old_part_names_without_reactivating_suppressed_defaults() {
        let mut doc = empty();
        doc.set_custom_prop(LEGACY_NORMAL_PARTS, "styles styles unknown");
        assert_eq!(parts(&doc), [Part::Styles]);
        mark(&mut doc, Part::Page);
        let saved = parse(&to_bytes(&doc).expect("write upgraded properties")).expect("read upgraded properties");
        assert!(saved.custom_prop(LEGACY_NORMAL_PARTS).is_none());
        assert_eq!(parts(&saved), [Part::Styles, Part::Page]);
        doc.set_custom_prop(LEGACY_NORMAL_PARTS, "theme");
        doc.set_custom_prop(PARTS_PROPERTY, "");
        assert!(parts(&doc).is_empty());
    }

    #[test]
    fn style_only_defaults_replace_blank_styles_and_leave_regional_paper() {
        let mut defaults = empty();
        defaults.last_section.page_w = 900.;
        Arc::make_mut(&mut defaults.styles).default_chr.font = Some("Charter".to_owned());
        mark(&mut defaults, Part::Styles);
        let mut blank = Document::new();
        blank.last_section.page_w = 612.;
        apply_to_blank(&mut blank, &defaults);
        assert_eq!(blank.styles.default_chr.font.as_deref(), Some("Charter"));
        assert_eq!(blank.last_section.page_w, 612.);
        assert!(Arc::ptr_eq(&blank.styles, &defaults.styles));
    }

    #[test]
    fn reject_invalid_packages_and_preserve_prior_bytes_on_size_errors() {
        let mut truncated = vec![0u8; 304];
        truncated[..4].copy_from_slice(b"PK\x03\x04");
        for damaged in [&[][..], b"plain file", &truncated] {
            assert!(parse(damaged).is_err());
        }
        let bytes = vec![b'x'; MAX_TEMPLATE_BYTES + 1];
        assert!(parse(&bytes).expect_err("oversized").contains("larger"));
        let store = MemoryStore::new();
        store.save(b"previous").expect("seed");
        assert!(store.save(&bytes).is_err());
        assert_eq!(store.get().as_deref(), Some(b"previous".as_slice()));
        store.put(Some(bytes));
        let snapshot = store.load_shared().unwrap().unwrap();
        assert!(Arc::ptr_eq(&snapshot, &store.snapshot().unwrap()));
        assert!(parse(&snapshot).expect_err("oversized backing store").contains("larger"));
        store.reset().expect("clear invalid data");
        assert_eq!(store.load(), Ok(None));
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn file_store_replaces_contents_and_reset_is_idempotent() {
        let dir = tempfile::tempdir().expect("settings directory");
        let store = FileStore::in_dir(&dir.path().join("profile"));
        assert_eq!(store.load().expect("missing template"), None);
        for data in [b"old defaults".as_slice(), b"new"] {
            store.save(data).expect("write template");
            assert_eq!(store.load().expect("read template").as_deref(), Some(data));
        }
        for _ in 0..2 {
            store.reset().expect("remove template");
            assert!(!store.path().exists());
        }
    }
}
