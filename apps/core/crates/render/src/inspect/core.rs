use super::annotations::{FieldWalk, MAX_ANNOTATION_NAME_INDEX_BYTES, MAX_LINK_ATTACHMENT_TEXT_BYTES};
use super::model::{Attachment, AttachmentSource, PageInfo, Portfolio, PortfolioView, Xfa};
use super::navigation::text_string;
use super::{
    Arc, AssertUnwindSafe, Dictionary, DocInfo, Document, HashMap, HashSet, LazyStructure, LoadOptions, Object, ObjectId, OnceCell, OpenError,
    Structure, catch_unwind,
};
use std::cell::Cell;

/// lopdf decodes object and cross-reference streams while it loads, with no limit unless one is
/// set: a few hundred bytes of nested FlateDecode then inflate to gigabytes. Real object and
/// xref streams are far below this.
const LOAD_STREAM_LIMIT: usize = 256 << 20;

const UNLINKED_UPDATE: &str =
    "This file's last update has no link (/Prev) to its earlier revisions; its pages were found by rebuilding the cross-reference data.";
pub(super) type AnnotationNames = Option<HashMap<Vec<u8>, usize>>;

pub(super) struct Inspector<'a> {
    pub(super) doc: &'a dyn Structure,
    pub(super) page_ids: Vec<ObjectId>,
    pub(super) page_index: HashMap<ObjectId, usize>,
    /// Named destinations (`/Names /Dests` tree), keyed by raw string bytes, built once.
    /// Looking each name up by walking the tree was O(links × names): minutes on manuals.
    pub(super) named: HashMap<Vec<u8>, &'a Object>,
    /// The page of each annotation (the first page that lists it), built when a field's widget
    /// has no `/P`. Searching every page's `/Annots` for each such field was O(fields ×
    /// annotations): a second on a form of 8,000 fields.
    pub(super) annotation_pages: OnceCell<HashMap<ObjectId, usize>>,
    /// Per page, the position in `/Annots` of the first annotation with each `/NM`, built when a
    /// GoToE target names one. Scanning `/Annots` for each link was O(links × annotations).
    pub(super) annotation_names: OnceCell<Vec<OnceCell<AnnotationNames>>>,
    /// What is left of [`MAX_ANNOTATION_NAME_INDEX_BYTES`] for `annotation_names`.
    pub(super) annotation_name_budget: Cell<usize>,
    /// What is left of [`MAX_FIELD_TEXT_BYTES`]: names, values and tooltips of form fields and
    /// layer names, which many entries can share one string of.
    pub(super) field_text: std::cell::Cell<usize>,
    /// Set when a field with an action went unlisted because the text allowance was spent, so the
    /// document still reports JavaScript.
    pub(super) field_actions: std::cell::Cell<bool>,
    /// The first page widget naming each field as its `/Parent`, built when a field has no widget
    /// among its `/Kids`.
    pub(super) parent_widgets: OnceCell<HashMap<ObjectId, ObjectId>>,
}

/// Bytes of field and layer text one inspection reads and keeps together.
pub(super) const MAX_FIELD_TEXT_BYTES: usize = 64 << 20;

pub(super) fn load_options(password: Option<&str>) -> LoadOptions {
    LoadOptions { max_decompressed_size: Some(LOAD_STREAM_LIMIT), password: password.map(String::from), ..Default::default() }
}
fn tree<T>(read: impl FnOnce() -> T) -> Result<T, OpenError> {
    catch_unwind(AssertUnwindSafe(read))
        .map_err(|p| OpenError::Invalid(format!("the page tree could not be read: {}", crate::raster::panic_message(&p))))
}
pub fn check_pages(bytes: Arc<Vec<u8>>, password: Option<&str>, expected: usize) -> Result<(), OpenError> {
    let input = crate::backend::open(bytes, password)?;
    let actual = tree(|| input.pages().len())?;
    if actual == expected { Ok(()) } else { Err(OpenError::Invalid(format!("the edit changed the page count from {expected} to {actual}"))) }
}
pub fn inspect(bytes: Arc<Vec<u8>>, password: Option<&str>) -> Result<DocInfo, OpenError> {
    inspect_input(bytes, password, None)
}

/// Inspect the encoded revision backing an editing document. Use the same
/// bytes for page geometry and metadata, even if the editor has pending edits.
pub fn inspect_opened(source: &craft_pdf::cos::Document, password: Option<&str>) -> Result<DocInfo, OpenError> {
    inspect_input(source.bytes().clone(), password, Some(source))
}

fn inspect_input(bytes: Arc<Vec<u8>>, password: Option<&str>, opened: Option<&craft_pdf::cos::Document>) -> Result<DocInfo, OpenError> {
    use craft_pdf::syntax::page::Rotation;
    let input = crate::backend::open(Arc::clone(&bytes), password)?;
    let mut info = DocInfo { file_size: bytes.len(), pdf_version: version_label(&format!("{:?}", input.version())), ..Default::default() };
    info.pages = tree(|| {
        input
            .pages()
            .iter()
            .zip(1..)
            .map(|(p, n)| {
                let r = p.intersected_crop_box();
                let crop = [r.x0, r.y0, r.x1, r.y1].map(|v| v as f32);
                let rotation = match p.rotation() {
                    Rotation::Horizontal => 90,
                    Rotation::Flipped => 180,
                    Rotation::FlippedHorizontal => 270,
                    Rotation::None => 0,
                };
                let (width, height) = match p.render_dimensions() {
                    (x, y) if x.is_finite() && y.is_finite() && x.min(y) >= 1. => (x, y),
                    _ => (612., 792.),
                };
                PageInfo { width, height, crop, rotation, label: n.to_string() }
            })
            .collect()
    })?;
    if info.pages.is_empty() {
        return Err(OpenError::Invalid("the document has no pages".into()));
    }
    let repaired = input.rebuilt_unlinked_update();
    drop(input);
    inspect_structure(&mut info, |out| {
        let read_lazy = || {
            let lazy = match opened {
                Some(source) => LazyStructure::for_opened(source, password),
                None => LazyStructure::new(bytes.clone(), password),
            }
            .ok()?;
            let view = Inspector::new(&lazy);
            if view.page_ids.len() != out.pages.len() {
                return None;
            }
            let mut stage = DocInfo { pages: out.pages.clone(), ..Default::default() };
            view.fill(&mut stage);
            (!lazy.failed()).then_some(stage)
        };
        if let Ok(Some(complete)) = catch_unwind(AssertUnwindSafe(read_lazy)) {
            *out = complete;
        } else {
            let owned = Document::load_mem_with_options(&bytes, load_options(password)).map_err(|e| e.to_string())?;
            Inspector::new(&owned).fill(out);
        }
        Ok(())
    });
    if repaired {
        info.warnings.push(UNLINKED_UPDATE.to_owned());
    }
    Ok(info)
}
pub(super) fn inspect_structure(info: &mut DocInfo, fill: impl FnOnce(&mut DocInfo) -> Result<(), String>) {
    let mut scratch = DocInfo { file_size: info.file_size, pages: info.pages.clone(), ..Default::default() };
    let warning = match catch_unwind(AssertUnwindSafe(|| fill(&mut scratch))) {
        Ok(Ok(())) => {
            scratch.file_size = info.file_size;
            scratch.pdf_version = std::mem::take(&mut info.pdf_version);
            *info = scratch;
            return;
        }
        Ok(Err(e)) => format!("Some document structure (bookmarks, comments, fields) could not be read: {e}"),
        Err(p) => format!("Document structure inspection crashed and was skipped: {}", crate::raster::panic_message(&p)),
    };
    info.warnings.push(warning);
}

impl<'a> Inspector<'a> {
    pub(super) fn new(doc: &'a dyn Structure) -> Self {
        let page_ids = doc.page_ids();
        let mut view = Self {
            doc,
            page_index: page_ids.iter().copied().zip(0..).collect(),
            page_ids,
            named: HashMap::new(),
            annotation_pages: OnceCell::default(),
            annotation_names: Default::default(),
            annotation_name_budget: Cell::new(MAX_ANNOTATION_NAME_INDEX_BYTES),
            field_text: Cell::new(MAX_FIELD_TEXT_BYTES),
            field_actions: Cell::new(false),
            parent_widgets: OnceCell::default(),
        };
        if let Ok(catalog) = doc.catalog()
            && let Some(names) = view.child(catalog, b"Names")
            && let Some(tree) = view.child(names, b"Dests")
        {
            let mut data = HashMap::new();
            let mut left = MAX_LINK_ATTACHMENT_TEXT_BYTES;
            view.name_tree_raw(tree, &mut HashSet::new(), 0, &mut data, &mut left);
            view.named = data;
        }
        view
    }
    pub(super) fn child(&self, d: &'a Dictionary, key: &[u8]) -> Option<&'a Dictionary> {
        self.dict(d.get(key).ok()?)
    }
    fn yes(&self, d: &Dictionary, k: &[u8]) -> bool {
        d.get(k).is_ok_and(|o| matches!(self.resolve(o), Object::Boolean(true)))
    }
    fn properties(&self, info: &mut DocInfo) {
        let Some(d) = self.child(self.doc.trailer(), b"Info") else { return };
        [info.title, info.author, info.subject, info.keywords, info.creator, info.producer] =
            [b"Title".as_slice(), b"Author", b"Subject", b"Keywords", b"Creator", b"Producer"].map(|k| self.text(d, k));
        for (name, raw) in d.iter() {
            if matches!(
                name.as_slice(),
                b"Title" | b"Author" | b"Subject" | b"Keywords" | b"Creator" | b"Producer" | b"CreationDate" | b"ModDate" | b"Trapped"
            ) {
                continue;
            }
            if let Object::String(bytes, _) = self.resolve(raw) {
                let s = text_string(bytes);
                let part = s.trim_matches(|c: char| c == '\0' || c.is_whitespace());
                if !part.is_empty() {
                    info.custom.push((String::from_utf8_lossy(name).into_owned(), part.to_string()));
                }
                if info.custom.len() >= 256 {
                    break;
                }
            }
        }
    }
    fn read_fields(&self, catalog: &'a Dictionary, info: &mut DocInfo) {
        let form = self.child(catalog, b"AcroForm");
        let fields = form.and_then(|f| self.list(f, b"Fields")).unwrap_or_default();
        let mut walk = FieldWalk::default();
        walk.roots.extend(fields.iter().filter_map(|o| o.as_reference().ok()));
        for root in fields {
            self.field(root, None, &mut info.fields, &mut walk, 0);
        }
        for &page in &self.page_ids {
            let Ok(d) = self.doc.get_dictionary(page) else { continue };
            for entry in self.list(d, b"Annots").unwrap_or_default() {
                let Object::Reference(key) = entry else { continue };
                let Some(widget) = self.dict(entry) else { continue };
                if !widget.has(b"FT") && !widget.has(b"T") && !widget.has(b"Parent") {
                    continue;
                }
                if self.name(widget, b"Subtype").as_deref() == Some("Widget")
                    && let Some(id) = self.unlisted_field(*key, &walk.seen)
                {
                    self.field(&Object::Reference(id), None, &mut info.fields, &mut walk, 0);
                }
            }
        }
        info.has_javascript |= self.field_actions.get() || info.fields.iter().any(|field| field.has_actions);
        if let Some(packet) = form.and_then(|d| d.get(b"XFA").ok()) {
            let policy = self.xfa_dynamic_render(packet);
            let dynamic = self.yes(catalog, b"NeedsRendering")
                || fields.is_empty() && policy.as_deref() != Some("forbidden")
                || policy.as_deref() == Some("required") && !self.signed_form(catalog);
            info.xfa = Some(if dynamic { Xfa::Dynamic } else { Xfa::Static });
        }
    }
    pub(super) fn fill(&self, info: &mut DocInfo) {
        info.encrypted = self.doc.encrypted();
        self.properties(info);
        let Ok(root) = self.doc.catalog() else { return };
        info.tagged = self.child(root, b"MarkInfo").is_some_and(|d| self.yes(d, b"Marked"));
        if let Some(uri) = self.child(root, b"URI")
            && let Ok(base) = uri.get(b"Base")
            && let Object::String(value, _) = self.resolve(base)
            && value.len() <= crate::MAX_URI_BASE_BYTES
        {
            info.uri_base = std::str::from_utf8(value).ok().map(String::from);
        }
        match self.page_labels(root, &mut info.pages) {
            Err(e) => info.warnings.push(format!("Page labels were skipped: {e}; using physical page numbers.")),
            Ok(notes) => {
                for msg in notes {
                    info.warnings.push(format!("Page labels: {msg}."));
                }
            }
        }
        let mut remaining = MAX_LINK_ATTACHMENT_TEXT_BYTES;
        if let Some(outline) = self.child(root, b"Outlines")
            && let Ok(first) = outline.get(b"First")
        {
            (info.outline, info.outline_more) = self.outline_window(first, &mut remaining);
        }
        self.annotations(info, &mut remaining);
        self.transitions(info);
        self.read_fields(root, info);
        self.layers(root, &mut info.layers);
        info.layer_order = self.layer_order(root, &info.layers);
        info.layer_groups = self.layer_groups(root);
        self.fonts(&mut info.fonts);
        if let Some(names) = self.child(root, b"Names") {
            info.has_javascript |= names.has(b"JavaScript");
            if let Some(files) = self.child(names, b"EmbeddedFiles") {
                let entries = self.name_tree(files, &mut HashSet::new(), 0, &mut remaining);
                for (key, spec) in entries {
                    let source = AttachmentSource::Document { key: key.clone() };
                    let file = self.attachment(spec, source, &mut remaining, |left| spend(key.as_bytes(), left, |_| key.clone()));
                    info.attachments.push(file);
                }
            }
        }
        info.portfolio = self.child(root, b"Collection").map(|d| self.portfolio(d, &info.attachments));
        if let Ok(action) = root.get(b"OpenAction") {
            info.open_dest = self.open_dest(action);
            info.has_javascript |= self.dict(action).and_then(|d| self.name(d, b"S")).as_deref() == Some("JavaScript");
        }
    }

    pub(super) fn list(&self, d: &'a Dictionary, k: &[u8]) -> Option<&'a [Object]> {
        self.resolve(d.get(k).ok()?).as_array().ok().map(Vec::as_slice)
    }
    pub(super) fn signed_form(&self, catalog: &'a Dictionary) -> bool {
        let Some(roots) = self.child(catalog, b"AcroForm").and_then(|form| self.list(form, b"Fields")) else { return false };
        let mut stack = vec![(roots.iter().rev(), false)];
        let mut visited = HashSet::new();
        let mut count = 0;
        while let Some((nodes, signed)) = stack.last_mut() {
            let Some(node) = nodes.next() else {
                stack.pop();
                continue;
            };
            let inherited = *signed;
            if count >= 10000 || stack.len() > 33 {
                return true;
            }
            if self.resolved_id(node).is_some_and(|id| !visited.insert(id)) {
                continue;
            }
            count += 1;
            let Some(field) = self.dict(node) else { continue };
            let sig = self.name(field, b"FT").map_or(inherited, |v| v == "Sig");
            if sig && field.get(b"V").is_ok_and(|v| !matches!(self.resolve(v), Object::Null)) {
                return true;
            }
            if let Some(k) = self.list(field, b"Kids") {
                stack.push((k.iter().rev(), sig));
            }
        }
        false
    }
    fn portfolio(&self, d: &Dictionary, attachments: &[Attachment]) -> Portfolio {
        use PortfolioView::*;
        let view = match self.name(d, b"View").as_deref() {
            Some("C") => Custom,
            Some("H") => Hidden,
            Some("T") => Tile,
            _ => Details,
        };
        let initial = d.get(b"D").ok().and_then(|v| self.resolve(v).as_str().ok()).and_then(|s| {
            let chosen = text_string(s);
            attachments.iter().enumerate().find_map(|(i, f)| match &f.source {
                AttachmentSource::Document { key } if key == &chosen => Some(i),
                _ => None,
            })
        });
        Portfolio { view, initial }
    }
    pub(super) fn resolve(&self, o: &'a Object) -> &'a Object {
        if matches!(o, Object::Reference(_))
            && let Ok((_, v)) = self.doc.dereference(o)
        {
            v
        } else {
            o
        }
    }
    pub(super) fn resolved_id(&self, o: &Object) -> Option<ObjectId> {
        self.doc.dereference(o).ok()?.0
    }
    pub(super) fn dict(&self, v: &'a Object) -> Option<&'a Dictionary> {
        let item = self.resolve(v);
        item.as_dict().ok().or_else(|| Some(&item.as_stream().ok()?.dict))
    }
    pub(super) fn text(&self, d: &Dictionary, key: &[u8]) -> Option<String> {
        let value = self.resolve(d.get(key).ok()?);
        let keep = key == b"Contents"
            && self.name(d, b"IT").as_deref() == Some("FreeTextTypeWriter")
            && self.name(d, b"Subtype").as_deref() == Some("FreeText");
        decode_text(value, keep)
    }
    pub(super) fn field_text(&self, d: &Dictionary, key: &[u8]) -> Option<String> {
        self.field_text_within(d, key).ok().flatten()
    }
    fn account<T>(&self, f: impl FnOnce(&mut usize) -> T) -> T {
        let mut balance = self.field_text.get();
        let answer = f(&mut balance);
        self.field_text.set(balance);
        answer
    }
    pub(super) fn field_spend(&self, bytes: &[u8], convert: impl FnOnce(&[u8]) -> String) -> Option<String> {
        self.account(|b| spend(bytes, b, convert))
    }
    pub(super) fn field_charge(&self, n: usize) -> bool {
        self.account(|balance| {
            let ok = n <= *balance;
            *balance = balance.saturating_sub(n);
            ok
        })
    }
    pub(super) fn budgeted_text(&self, d: &Dictionary, key: &[u8], budget: &mut usize) -> Option<String> {
        self.budgeted_text_within(d, key, budget).unwrap_or_default()
    }
    pub(super) fn budgeted_text_within(&self, d: &Dictionary, key: &[u8], budget: &mut usize) -> Result<Option<String>, ()> {
        let Some(item) = d.get(key).ok().map(|v| self.resolve(v)) else { return Ok(None) };
        let raw = match item {
            Object::String(s, _) | Object::Name(s) => s,
            _ => return Ok(None),
        };
        let v = spend(raw, budget, |_| decode_text(item, false).unwrap_or_default()).ok_or(())?;
        Ok(Some(v).filter(|s| !s.is_empty()))
    }
    pub(super) fn field_text_within(&self, d: &Dictionary, key: &[u8]) -> Result<Option<String>, ()> {
        self.account(|b| self.budgeted_text_within(d, key, b))
    }
    pub(super) fn name(&self, d: &Dictionary, key: &[u8]) -> Option<String> {
        let bytes = self.resolve(d.get(key).ok()?).as_name().ok()?;
        Some(String::from_utf8_lossy(bytes).into_owned())
    }
}
fn decode_text(v: &Object, keep: bool) -> Option<String> {
    let raw = match v {
        Object::Name(n) => String::from_utf8_lossy(n).into_owned(),
        Object::String(s, _) => text_string(s),
        _ => return None,
    };
    let s = raw.trim_matches('\0');
    let visible = s.trim();
    if visible.is_empty() {
        return None;
    }
    Some(if keep { s } else { visible }.to_owned())
}
pub(super) fn spend(bytes: &[u8], budget: &mut usize, convert: impl FnOnce(&[u8]) -> String) -> Option<String> {
    let balance = budget.checked_sub(bytes.len())?;
    let s = convert(bytes);
    *budget = balance;
    let extra = s.len().saturating_sub(bytes.len());
    *budget = balance.checked_sub(extra)?;
    Some(s)
}
pub(super) fn limited_pdf_string(bytes: &[u8], mut max_bytes: usize) -> Option<String> {
    spend(bytes, &mut max_bytes, text_string)
}
pub fn pretty_date(s: &str) -> String {
    let Some(stamp) = s.trim_start_matches("D:").get(..12).filter(|v| v.bytes().all(|x| x.is_ascii_digit())) else { return s.to_owned() };
    let mut out = String::with_capacity(16);
    for (i, ch) in stamp.char_indices() {
        match i {
            4 | 6 => out.push('-'),
            8 => out.push(' '),
            10 => out.push(':'),
            _ => (),
        }
        out.push(ch);
    }
    out
}
fn version_label(name: &str) -> String {
    let mut digits = name.chars().filter(char::is_ascii_digit);
    if let (Some(a), Some(b), None) = (digits.next(), digits.next(), digits.next()) { format!("{a}.{b}") } else { name.into() }
}
#[cfg(test)]
mod version_tests {
    #[test]
    fn version_labels_read_as_numbers() {
        assert_eq!(super::version_label("Pdf17"), "1.7");
        assert_eq!(super::version_label("V2_0"), "2.0");
        assert_eq!(super::version_label("Unknown"), "Unknown");
    }
}

#[cfg(test)]
mod open_action_javascript_tests {
    use std::sync::Arc;

    use super::inspect;

    /// One-page PDF whose catalog points its /OpenAction at object 4 (written by the caller).
    fn pdf_with_open_action(action: &[u8]) -> Vec<u8> {
        let objs: Vec<&[u8]> = vec![
            b"<< /Type /Catalog /Pages 2 0 R /OpenAction 4 0 R >>",
            b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>",
            b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] >>",
            action,
        ];
        let mut out = b"%PDF-1.7\n".to_vec();
        let mut offsets = Vec::new();
        for (i, o) in objs.iter().enumerate() {
            offsets.push(out.len());
            out.extend_from_slice(format!("{} 0 obj\n", i + 1).as_bytes());
            out.extend_from_slice(o);
            out.extend_from_slice(b"\nendobj\n");
        }
        let xref = out.len();
        out.extend_from_slice(format!("xref\n0 {}\n0000000000 65535 f \n", objs.len() + 1).as_bytes());
        for o in offsets {
            out.extend_from_slice(format!("{o:010} 00000 n \n").as_bytes());
        }
        out.extend_from_slice(format!("trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n", objs.len() + 1).as_bytes());
        out
    }

    #[test]
    fn open_action_javascript_sets_has_javascript() {
        let bytes = pdf_with_open_action(b"<< /S /JavaScript /JS (app.alert('hi')) >>");
        let info = inspect(Arc::new(bytes), None).expect("inspects");
        assert!(info.has_javascript, "an /OpenAction /JavaScript is JavaScript");
    }

    #[test]
    fn open_action_goto_does_not_set_has_javascript() {
        let bytes = pdf_with_open_action(b"<< /S /GoTo /D [3 0 R /Fit] >>");
        let info = inspect(Arc::new(bytes), None).expect("inspects");
        assert!(!info.has_javascript, "a /GoTo /OpenAction is not JavaScript");
    }
}

#[cfg(test)]
mod unlinked_update_tests {
    use super::*;

    /// An update without `/Prev` cuts the page tree off the chain; the pages come from the
    /// rebuilt table, the page tree's pages in its order, and the file says it was rebuilt.
    #[test]
    fn an_update_without_prev_shows_the_page_tree_and_says_it_was_rebuilt() {
        let info = inspect(Arc::new(testkit::update_without_prev(false)), None).expect("the unlinked file opens");
        assert_eq!(info.pages.len(), 3, "{:?}", info.pages);
        assert_eq!(info.pages.iter().map(|p| p.width).collect::<Vec<_>>(), [200.0, 300.0, 400.0]);
        assert_eq!(info.warnings, [UNLINKED_UPDATE]);
        // The structure is read from the rebuilt table as well: the second page's link.
        assert_eq!(info.links.len(), 1, "{:?}", info.links);
        let linked = inspect(Arc::new(testkit::update_without_prev(true)), None).expect("the linked file opens");
        assert_eq!(linked.pages.len(), 3);
        assert!(linked.warnings.is_empty(), "{:?}", linked.warnings);
        assert_eq!(linked.links.len(), 1);
    }

    /// A hybrid update's `/XRefStm` stream is part of that update, not an earlier section: without
    /// `/Prev` the file is rebuilt as the document model rebuilds it, and with it, it isn't.
    #[test]
    fn a_hybrid_update_without_prev_is_rebuilt_as_the_document_model_rebuilds_it() {
        let bytes = Arc::new(testkit::hybrid_update_without_prev(false));
        let info = inspect(bytes.clone(), None).expect("the unlinked hybrid file opens");
        assert_eq!(info.pages.iter().map(|p| p.width).collect::<Vec<_>>(), [200.0, 300.0, 400.0]);
        assert_eq!(info.warnings, [UNLINKED_UPDATE]);
        assert!(craft_pdf::cos::Document::open(bytes).expect("cos opens it").rebuilt_unlinked_update());
        let bytes = Arc::new(testkit::hybrid_update_without_prev(true));
        let linked = inspect(bytes.clone(), None).expect("the linked hybrid file opens");
        assert_eq!(linked.pages.len(), 3);
        assert!(linked.warnings.is_empty(), "{:?}", linked.warnings);
        assert!(!craft_pdf::cos::Document::open(bytes).expect("cos opens it").rebuilt_unlinked_update());
    }
}
