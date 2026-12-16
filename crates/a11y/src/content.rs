//! Page operations, font encodings, and metadata checks.
use crate::{Finding, MAX_FINDINGS, Rule};
use Rule::*;
use craft_pdf::cos::{
    DecodeBudget, Dict, Document, ObjRef, Object,
    content::{Op, ops},
};
use baya_pdf_model::Page;
use std::{
    collections::{BTreeMap, BTreeSet, HashSet},
    sync::Arc,
};

#[derive(Default)]
pub(crate) struct Scan {
    pub has_text: bool,
    images: bool,
    pub incomplete: BTreeSet<usize>,
    gaps: BTreeMap<usize, usize>,
    typefaces: BTreeMap<usize, BTreeSet<ObjRef>>,
}
fn lookup(doc: &Document, dict: &Dict, key: &[u8]) -> Option<Arc<Object>> {
    let mut value = doc.resolve(dict.get(key)?);
    for _ in 0..32 {
        match value.as_ref() {
            Object::Ref(r) => value = doc.get(*r),
            _ => return Some(value),
        }
    }
    None
}
fn dict(value: &Option<Arc<Object>>) -> Option<&Dict> {
    value.as_deref()?.as_dict()
}
fn flag(doc: &Document, d: &Dict, group: &[u8], key: &[u8]) -> bool {
    let parent = lookup(doc, d, group);
    let child = dict(&parent).and_then(|d| lookup(doc, d, key));
    matches!(child.as_deref(), Some(Object::Bool(true)))
}

impl Scan {
    pub fn run(doc: &Document, pages: &[Page], selected: &[usize]) -> Self {
        let mut scan = Self::default();
        for &p in selected {
            let Some(page) = pages.get(p) else { continue };
            let mut pass = PageScan { doc, page: p, output: &mut scan, path: Vec::new(), budget: DecodeBudget::page() };
            let bytes = crate::alt::page_content_within(doc, &page.dict, &mut pass.budget);
            let resources = lookup(doc, &page.dict, b"Resources");
            pass.parse(&bytes, dict(&resources).unwrap_or(&Dict::new()), false);
            if pass.budget.remaining() == 0 {
                pass.incomplete();
            }
        }
        scan
    }
}
struct PageScan<'a> {
    doc: &'a Document,
    page: usize,
    output: &'a mut Scan,
    path: Vec<ObjRef>,
    budget: DecodeBudget,
}
fn covers(doc: &Document, op: &Op, props: Option<&Dict>) -> bool {
    if op.name(0) == Some(b"Artifact") {
        return true;
    }
    if op.op != b"BDC" {
        return false;
    }
    match op.operands.get(1) {
        Some(Object::Dict(d)) => d.contains(b"MCID"),
        Some(Object::Name(key)) => props.and_then(|p| lookup(doc, p, key)).is_some_and(|v| v.as_dict().is_some_and(|d| d.contains(b"MCID"))),
        _ => false,
    }
}
impl PageScan<'_> {
    fn incomplete(&mut self) {
        self.output.incomplete.insert(self.page);
    }
    fn parse(&mut self, bytes: &[u8], res: &Dict, inherited: bool) {
        let doc = self.doc;
        let fonts = lookup(doc, res, b"Font");
        let images = lookup(doc, res, b"XObject");
        let properties = lookup(doc, res, b"Properties");
        let mut depth = 0usize;
        let mut marked = None;
        let mut missing = 0;
        for op in ops(bytes) {
            let inside = inherited || marked.is_some();
            let resource = |table: &Option<Arc<Object>>| dict(table)?.reference(op.name(0)?);
            match op.op.as_slice() {
                b"BMC" | b"BDC" => {
                    depth += 1;
                    if !inside && covers(doc, &op, dict(&properties)) {
                        marked = Some(depth);
                    }
                    continue;
                }
                b"EMC" => {
                    if marked == Some(depth) {
                        marked = None;
                    }
                    depth = depth.saturating_sub(1);
                    continue;
                }
                b"Tf" => {
                    if let Some(font) = resource(&fonts) {
                        self.output.typefaces.entry(self.page).or_default().insert(font);
                    }
                    continue;
                }
                b"'" | b"\"" | b"TJ" | b"Tj" => self.output.has_text = true,
                b"BI" => self.output.images = true,
                b"Do" => {
                    let Some(key) = resource(&images) else { continue };
                    let value = doc.get(key);
                    let Object::Stream(s) = value.as_ref() else { continue };
                    match s.dict.name(b"Subtype") {
                        Some(b"Image") => self.output.images = true,
                        Some(b"Form") => {
                            if self.path.len() >= 12 || self.path.contains(&key) || !self.budget.enter_form() {
                                self.incomplete();
                                continue;
                            }
                            let Ok(bytes) = self.budget.decode(s) else {
                                self.incomplete();
                                continue;
                            };
                            let inner = lookup(doc, &s.dict, b"Resources");
                            self.path.push(key);
                            self.parse(&bytes, dict(&inner).unwrap_or(res), inside);
                            self.path.pop();
                            continue;
                        }
                        _ => continue,
                    }
                }
                b"b" | b"B" | b"b*" | b"B*" | b"f" | b"F" | b"f*" | b"S" | b"s" | b"sh" => (),
                _ => continue,
            }
            if !inside {
                missing += 1;
            }
        }
        if missing != 0 {
            *self.output.gaps.entry(self.page).or_default() += missing;
        }
    }
}

fn label(doc: &Document, d: &Dict, key: &[u8]) -> Option<String> {
    let value = lookup(doc, d, key)?;
    let mut text = value.as_string()?.to_text();
    if text.trim().is_empty() {
        return None;
    }
    if text.len() != text.trim().len() {
        text = text.trim().into();
    }
    Some(text)
}
pub(crate) fn document_rule(doc: &Document, rule: Rule, pages: &[Page], scan: &Scan) -> Vec<Finding> {
    let root = doc.root().map(|r| doc.get(r));
    let empty = Dict::new();
    let catalog = dict(&root).unwrap_or(&empty);
    let mut out = Vec::new();
    let mut fail = |condition, sentence| {
        if condition {
            out.push(Finding::plain(None, sentence))
        }
    };
    match rule {
        PermissionFlag => {
            fail(doc.permissions().is_some_and(|p| p.bits & 512 == 0), "The security settings don't allow screen readers to read the text")
        }
        ImageOnly => fail(scan.images && !scan.has_text, "No page has text: the document appears to be images of pages"),
        TaggedPdf => {
            fail(!catalog.contains(b"StructTreeRoot"), "The document has no tags (structure tree)");
            fail(!flag(doc, catalog, b"MarkInfo", b"Marked"), "The document isn't marked as tagged (MarkInfo Marked)");
        }
        PrimaryLanguage => fail(label(doc, catalog, b"Lang").is_none(), "No document language is set"),
        Title => {
            let info = lookup(doc, doc.trailer(), b"Info");
            fail(dict(&info).and_then(|meta| label(doc, meta, b"Title")).is_none(), "The document has no title");
            fail(
                !flag(doc, catalog, b"ViewerPreferences", b"DisplayDocTitle"),
                "The window shows the file name, not the title (Initial View > Show)",
            );
        }
        Bookmarks if pages.len() > 20 => {
            let outline = lookup(doc, catalog, b"Outlines");
            if !dict(&outline).is_some_and(|tree| tree.contains(b"First")) {
                out.push(Finding::worded(None, "{n} pages and no bookmarks", vec![("{n}", pages.len().to_string())]));
            }
        }
        _ => (),
    }
    out
}

fn bounds(doc: &Document, d: &Dict) -> Option<[f64; 4]> {
    let array = lookup(doc, d, b"Rect")?;
    let coords = array.as_array()?;
    let mut r = [0.; 4];
    if coords.len() != r.len() {
        return None;
    }
    for (v, o) in r.iter_mut().zip(coords) {
        *v = doc.resolve(o).as_f64().filter(|n| n.is_finite())?;
    }
    for axis in 0..2 {
        if r[axis] == r[axis + 2] {
            return None;
        }
        if r[axis] > r[axis + 2] {
            r.swap(axis, axis + 2);
        }
    }
    Some(r)
}
fn field_path(doc: &Document, mut node: ObjRef) -> String {
    let mut seen = HashSet::new();
    let mut parts = Vec::new();
    while seen.len() < 64 && seen.insert(node) {
        let value = doc.get(node);
        let Some(field) = value.as_dict() else { break };
        if let Some(name) = label(doc, field, b"T") {
            parts.push(name);
        }
        let Some(parent) = field.reference(b"Parent") else { break };
        node = parent;
    }
    parts.reverse();
    parts.join(".")
}

type Results = BTreeMap<Rule, (Vec<Finding>, usize)>;
struct Checks<'a> {
    enabled: &'a BTreeSet<Rule>,
    rows: Results,
}
impl Checks<'_> {
    fn add(&mut self, rule: Rule, make: impl FnOnce() -> Finding) {
        if !self.enabled.contains(&rule) {
            return;
        }
        let (items, total) = self.rows.entry(rule).or_default();
        *total += 1;
        if items.len() < MAX_FINDINGS {
            items.push(make());
        }
    }
    fn annotations(&mut self, doc: &Document, pages: &[Page], selection: &[usize], tagged: bool) {
        if ![TaggedAnnotations, TaggedMultimedia, TaggedFormFields, TabOrder, FieldDescriptions].into_iter().any(|r| self.enabled.contains(&r)) {
            return;
        }
        let mut described = HashSet::new();
        for &idx in selection {
            let Some(page) = pages.get(idx) else { continue };
            let Some(objects) = lookup(doc, &page.dict, b"Annots") else { continue };
            let Some(list) = objects.as_array() else { continue };
            let mut tabs = page.dict.name(b"Tabs") != Some(b"S");
            let page_number = || ("{p}", (idx + 1).to_string());
            for r in list.iter().filter_map(Object::as_ref) {
                let value = doc.get(r);
                let Some(item) = value.as_dict() else { continue };
                let kind = item.name(b"Subtype").unwrap_or(b"Unknown");
                if kind == b"Popup" {
                    continue;
                }
                if tabs {
                    self.add(TabOrder, || Finding::worded(Some(idx), "Page {p} doesn't tab in structure order", vec![page_number()]));
                    tabs = false;
                }
                let category = match kind {
                    b"PrinterMark" => continue,
                    b"Widget" => TaggedFormFields,
                    b"Screen" | b"3D" | b"Movie" | b"Sound" | b"RichMedia" => TaggedMultimedia,
                    _ => TaggedAnnotations,
                };
                if !tagged || !item.contains(b"StructParent") {
                    self.add(category, || {
                        let mut args = vec![page_number()];
                        let text = if category == TaggedFormFields {
                            "Form field on page {p} isn't tagged"
                        } else {
                            args.push(("{}", String::from_utf8_lossy(kind).into_owned()));
                            "{} annotation on page {p} isn't tagged"
                        };
                        let mut f = Finding::worded(Some(idx), text, args);
                        f.bbox = bounds(doc, item);
                        f
                    });
                }
                if category != TaggedFormFields || !self.enabled.contains(&FieldDescriptions) {
                    continue;
                }
                let Some(key) = (if item.contains(b"T") { Some(r) } else { item.reference(b"Parent") }) else { continue };
                if !described.insert(key) {
                    continue;
                }
                if doc.get(key).as_dict().and_then(|d| label(doc, d, b"TU")).is_none() {
                    self.add(FieldDescriptions, || {
                        let mut f = Finding::worded(
                            Some(idx),
                            "Field \"{}\" on page {p} has no description (tooltip)",
                            vec![("{}", field_path(doc, key)), page_number()],
                        );
                        f.bbox = bounds(doc, item);
                        f
                    });
                }
            }
        }
    }
}
pub(super) fn check_pages(doc: &Document, enabled: &BTreeSet<Rule>, pages: &[Page], list: &[usize], scan: &Scan, tagged: bool) -> Results {
    let mut checks = Checks { enabled, rows: BTreeMap::new() };
    checks.annotations(doc, pages, list, tagged);
    if !tagged && !scan.gaps.is_empty() {
        checks.add(TaggedContent, || Finding::plain(None, "The document isn't tagged, so none of its content is"));
    } else {
        for (&p, &count) in &scan.gaps {
            checks.add(TaggedContent, || {
                let text = match count {
                    1 => "Page {p}: {n} untagged content item",
                    _ => "Page {p}: {n} untagged content items",
                };
                Finding::worded(Some(p), text, vec![("{p}", (p + 1).to_string()), ("{n}", count.to_string())])
            });
        }
    }
    if enabled.contains(&CharacterEncoding) {
        let mut seen = HashSet::new();
        for (&p, refs) in &scan.typefaces {
            for &key in refs {
                if !seen.insert(key) {
                    continue;
                }
                let value = doc.get(key);
                let Some(font) = value.as_dict() else { continue };
                if unicode(doc, font) {
                    continue;
                }
                checks.add(CharacterEncoding, || {
                    let page = ("{p}", (p + 1).to_string());
                    if let Some(name) = font.name(b"BaseFont") {
                        Finding::worded(
                            Some(p),
                            "Font {} on page {p} doesn't map its characters to Unicode",
                            vec![("{}", String::from_utf8_lossy(name).into_owned()), page],
                        )
                    } else {
                        Finding::worded(Some(p), "Font (unnamed) on page {p} doesn't map its characters to Unicode", vec![page])
                    }
                });
            }
        }
    }
    checks.rows
}
#[cfg(test)]
pub(super) fn page_rule(doc: &Document, rule: Rule, pages: &[Page], list: &[usize], scan: &Scan, tagged: bool) -> Vec<Finding> {
    check_pages(doc, &BTreeSet::from([rule]), pages, list, scan, tagged).remove(&rule).unwrap_or_default().0
}
fn known_cmap(name: &[u8]) -> bool {
    let Ok(name) = std::str::from_utf8(name) else { return false };
    if matches!(name, "H" | "V" | "83pv-RKSJ-H" | "90pv-RKSJ-H" | "KSCpc-EUC-H" | "UniAKR-UTF8-H" | "UniAKR-UTF16-H" | "UniAKR-UTF32-H") {
        return true;
    }
    let Some((prefix, "H" | "V")) = name.rsplit_once('-') else { return false };
    const FAMILIES: &[&str] = &[
        "GB-EUC",
        "GBpc-EUC",
        "GBK-EUC",
        "GBKp-EUC",
        "GBK2K",
        "UniGB-UCS2",
        "UniGB-UTF16",
        "B5pc",
        "HKscs-B5",
        "ETen-B5",
        "ETenms-B5",
        "CNS-EUC",
        "UniCNS-UCS2",
        "UniCNS-UTF16",
        "90ms-RKSJ",
        "90msp-RKSJ",
        "Add-RKSJ",
        "EUC",
        "Ext-RKSJ",
        "UniJIS-UCS2",
        "UniJIS-UCS2-HW",
        "UniJIS-UTF16",
        "KSC-EUC",
        "KSCms-UHC",
        "KSCms-UHC-HW",
        "UniKS-UCS2",
        "UniKS-UTF16",
    ];
    FAMILIES.contains(&prefix)
}
fn collection(doc: &Document, d: &Dict) -> Option<bool> {
    let children = lookup(doc, d, b"DescendantFonts")?;
    let child = doc.resolve(children.as_array()?.first()?);
    let info = lookup(doc, child.as_dict()?, b"CIDSystemInfo")?;
    let data = info.as_dict()?;
    let registry = lookup(doc, data, b"Registry")?;
    let order = lookup(doc, data, b"Ordering")?;
    Some(registry.as_string()?.bytes == b"Adobe" && matches!(order.as_string()?.bytes.as_slice(), b"Japan1" | b"GB1" | b"CNS1" | b"Korea1" | b"KR"))
}
fn unicode(doc: &Document, d: &Dict) -> bool {
    if d.contains(b"ToUnicode") {
        return true;
    }
    let encoding = lookup(doc, d, b"Encoding");
    match d.name(b"Subtype") {
        Some(b"Type0") => encoding.as_deref().and_then(Object::as_name).is_some_and(known_cmap) || collection(doc, d) == Some(true),
        Some(b"Type3") => encoding.is_some(),
        _ if matches!(encoding.as_deref(), Some(Object::Name(_) | Object::Dict(_))) => true,
        _ => {
            let desc = lookup(doc, d, b"FontDescriptor");
            let symbolic = dict(&desc).and_then(|d| d.int(b"Flags")).is_some_and(|n| n & 4 != 0);
            !symbolic || matches!(d.name(b"BaseFont"), Some(b"Symbol" | b"ZapfDingbats"))
        }
    }
}
