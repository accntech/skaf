//! Rebuild relationships from the editor's retained-part inventory. Paths
//! from a loaded model never become arbitrary ZIP entries or filesystem I/O.
use super::*;
use document::interop::{APP_KEPT, CUSTOM_XML_ROOTS, EMBEDDED_PARTS, THEME_FONTS, UNMODELLED_ROOTS, VBA_RELATED};
use opc::{RelOut, normalize, relative};
use std::collections::{HashMap, VecDeque};

const PROJECT: &str = "word/vbaProject.bin";
const PROJECT_TYPE: &str = "application/vnd.ms-office.vbaProject";
const VBA: &str = "http://schemas.microsoft.com/office/2006/relationships/vbaProject";
const MAIN: &str = "word/document.xml";

struct Part<'a> {
    mime: &'a str,
    saved: String,
    children: RelsOut,
    referenced: bool,
    macro_only: bool,
}

#[derive(Default)]
pub(super) struct Inventory<'a> {
    pub charts: crate::linked_chart::ChartIndex,
    supplements: Vec<crate::supplement::Part<'a>>,
    files: BTreeMap<&'a str, Part<'a>>,
    roots: Vec<(bool, &'a str, &'a str)>,
    names: HashSet<String>,
}

// OpenDocument attachments are carried by an editable ODT image record.
// The DOCX writer projects the image preview, leaving these saved records in memory.
fn odf_member(key: &str) -> bool {
    let Some((id, member)) = key.strip_prefix("odf-object/").and_then(|tail| tail.split_once('/')) else { return false };
    id.parse::<u16>().is_ok_and(|value| value < 1_000) && (member == "replacement" || member.parse::<u16>().is_ok_and(|value| value < 256))
}

fn safe_token(s: &str) -> bool {
    !s.is_empty() && s.len() <= 1024 && !s.chars().any(char::is_control)
}

fn safe_path(path: &str, macro_only: bool) -> bool {
    if !safe_token(path) || path.contains(['\\', '%', '#', '?']) {
        return false;
    }
    let key = normalize(path);
    if path.split('/').any(|p| p.is_empty() || p == "." || p == ".." || p.eq_ignore_ascii_case("_rels") || p.ends_with([' ', '.']))
        || path.split('/').next().is_none_or(|p| p.contains(':'))
        || key.ends_with(".rels")
        || key == "[content_types].xml"
    {
        return false;
    }
    if macro_only && !key.starts_with("word/") {
        return false;
    }
    if !macro_only && key.contains("vba") {
        return false;
    }
    if matches!(key.as_str(), "docprops/core.xml" | "docprops/app.xml" | "docprops/custom.xml" | "customxml/skafdocsfit.xml") {
        return false;
    }
    if let Some(local) = key.strip_prefix("word/")
        && (matches!(local, "document.xml" | "settings.xml" | "styles.xml" | "numbering.xml" | "footnotes.xml" | "endnotes.xml" | "vbaproject.bin")
            || ["comments", "header", "footer", "media/", "charts/", "theme/"].iter().any(|prefix| local.starts_with(prefix)))
    {
        return false;
    }
    true
}

fn target(source: &str, destination: &str) -> String {
    let path = relative(source, destination);
    if path.split('/').next().is_some_and(|first| first.contains(':')) { format!("./{path}") } else { path }
}

fn rows<'a>(doc: &'a Document, key: &str) -> Option<std::str::Lines<'a>> {
    let Some(data) = doc.passthrough.get(key) else { return Some("".lines()) };
    if data.len() > 2 << 20 {
        return None;
    }
    Some(std::str::from_utf8(data).ok()?.lines())
}

fn fields<const N: usize>(line: &str) -> Option<[&str; N]> {
    let mut tokens = line.split('\t');
    let parts = std::array::from_fn(|_| tokens.next().unwrap_or_default());
    (tokens.next().is_none() && parts.iter().all(|v| safe_token(v))).then_some(parts)
}

impl<'a> Inventory<'a> {
    fn register(&mut self, doc: &Document, name: &'a str, mime: &'a str, macro_only: bool) -> Option<()> {
        if let Some(part) = self.files.get(name) {
            return (part.macro_only == macro_only && part.mime == mime).then_some(());
        }
        if self.files.len() >= MAX_PARTS || !safe_path(name, macro_only) || !self.names.insert(normalize(name)) || !doc.passthrough.contains_key(name)
        {
            return None;
        }
        if !macro_only && mime.to_ascii_lowercase().contains("vba") {
            return None;
        }
        self.files.insert(name, Part { saved: name.to_owned(), mime, children: Default::default(), referenced: macro_only, macro_only });
        Some(())
    }

    pub(super) fn parse(doc: &'a Document) -> Option<Self> {
        let mut result = Self::default();
        if doc.passthrough.is_empty() {
            return Some(result);
        }
        if doc.passthrough.len() > MAX_PARTS + 4 {
            return None;
        }
        let mut shadowed = HashSet::new();
        if let Some(project) = doc.passthrough.get(PROJECT) {
            if project.is_empty() || project.len() > 24 << 20 {
                return None;
            }
            let mut children = RelsOut::default();
            for (i, line) in rows(doc, VBA_RELATED)?.enumerate() {
                if i >= 64 {
                    return None;
                }
                let [ty, name, mime] = fields(line)?;
                // Older packages can list the main document and its own styles
                // as VBA sidecars. Those records must never replace generated parts.
                if matches!(normalize(name).as_str(), "word/document.xml" | "word/styles.xml" | "word/settings.xml" | "word/numbering.xml") {
                    shadowed.insert(name);
                    continue;
                }
                result.register(doc, name, mime, true)?;
                if doc.passthrough.get(name)?.len() > 8 << 20 {
                    return None;
                }
                children.items.push(RelOut { id: format!("rId{}", i + 1), ty: ty.to_owned(), target: target(PROJECT, name), external: false });
            }
            result.files.insert(PROJECT, Part { saved: PROJECT.into(), mime: PROJECT_TYPE, children, referenced: true, macro_only: true });
        } else if doc.passthrough.contains_key(VBA_RELATED) {
            return None;
        }

        // Read the directory first. Records can appear in any order.
        let entries = rows(doc, EMBEDDED_PARTS)?;
        result.charts = crate::linked_chart::ChartIndex::read(doc, entries.clone())?;
        for line in entries.clone() {
            if result.charts.owns_row(line) {
                continue;
            }
            if line.starts_with("P\t") {
                let [_, path, mime] = fields(line)?;
                result.register(doc, path, mime, false)?;
            }
        }
        // Reserve generated names before building any edges. Lookups use the
        // input key while outgoing targets use the allocated name.
        let bibliography = !doc.sources.is_empty() || doc.settings.bib_style.is_some();
        let mut relocated = HashSet::new();
        for row in rows(doc, CUSTOM_XML_ROOTS)? {
            let [_, _, dest] = fields(row)?;
            let key = normalize(dest);
            if !key.starts_with("customxml/") && !key.starts_with("word/embeddings/") {
                relocated.insert(dest);
            }
        }
        let mut next = 1;
        for (name, part) in &mut result.files {
            let (stem, mut serial) = if relocated.contains(name) {
                ("word/embeddings/part".to_owned(), next)
            } else if bibliography && matches!(normalize(name).as_str(), "customxml/item1.xml" | "customxml/itemprops1.xml") {
                (name[..name.len() - 4].to_owned(), 2)
            } else {
                continue;
            };
            loop {
                let path = if serial == 1 { format!("{stem}.xml") } else { format!("{stem}_{serial}.xml") };
                serial += 1;
                if result.names.insert(normalize(&path)) {
                    part.saved = path;
                    break;
                }
            }
            if relocated.contains(name) {
                next = serial;
            }
        }
        let mut ids = HashSet::new();
        let mut graph: HashMap<&str, Vec<&str>> = HashMap::new();
        for line in entries.filter(|s| !s.starts_with("P\t") && !result.charts.owns_row(s)) {
            let ["R", source, id, ty, to, mode] = fields(line)? else { return None };
            if ids.len() >= MAX_PARTS || !ids.insert((source, id)) {
                return None;
            }
            let external = match mode {
                "I" if !result.files.get(to)?.macro_only => {
                    graph.entry(source).or_default().push(to);
                    false
                }
                "E" if document::link::is_safe_href(to) => true,
                _ => return None,
            };
            let destination = if external { to.to_owned() } else { target(&result.files.get(source)?.saved, &result.files.get(to)?.saved) };
            let owner = result.files.get_mut(source)?;
            if owner.macro_only {
                return None;
            }
            owner.children.items.push(RelOut { id: id.into(), ty: ty.into(), target: destination, external });
        }
        let mut queue = VecDeque::new();
        let mut unique = HashSet::new();
        for key in [CUSTOM_XML_ROOTS, UNMODELLED_ROOTS] {
            for line in rows(doc, key)? {
                let [scope, ty, dest] = fields(line)?;
                if !matches!(scope, "D" | "P") || ty.to_ascii_lowercase().contains("vba") || result.files.get(dest)?.macro_only {
                    return None;
                }
                if unique.insert((scope, ty, dest)) {
                    if unique.len() > MAX_PARTS {
                        return None;
                    }
                    result.roots.push((scope == "D", ty, dest));
                    queue.push_back(dest);
                }
            }
        }
        if let Some(&path) = result.files.keys().find(|path| path.eq_ignore_ascii_case("word/fontTable.xml"))
            && !result.roots.iter().any(|(_, _, dest)| *dest == path)
        {
            result.roots.push((true, "http://schemas.openxmlformats.org/officeDocument/2006/relationships/fontTable", path));
            queue.push_back(path);
        }
        while let Some(path) = queue.pop_front() {
            let part = result.files.get_mut(path)?;
            if !part.referenced {
                part.referenced = true;
                if let Some(next) = graph.get(path) {
                    queue.extend(next.iter().copied());
                }
            }
        }
        result.supplements = crate::supplement::prepare(doc)?;
        for (name, _, _) in &result.supplements {
            if !result.names.insert(normalize(name)) {
                return None;
            }
        }
        // Unresolved records can belong to body drawings or a feature outside
        // this codec. Do not discard them or write them without an owning link.
        if result.files.values().any(|f| !f.referenced)
            || doc.passthrough.keys().any(|k| {
                !matches!(
                    k.as_str(),
                    document::interop::SETTINGS_ORIG
                        | crate::setting_parts::SOURCE
                        | super::bibliography::STORE_ID
                        | super::bibliography::APA6
                        | THEME_FONTS
                        | APP_KEPT
                        | VBA_RELATED
                        | EMBEDDED_PARTS
                        | CUSTOM_XML_ROOTS
                        | UNMODELLED_ROOTS
                ) && !result.files.contains_key(k.as_str())
                    && !shadowed.contains(k.as_str())
                    && !k
                        .strip_prefix(crate::ENTITY)
                        .is_some_and(|id| id.len() == 8 && id.bytes().all(|b| b.is_ascii_hexdigit()) && doc.passthrough[k].len() == 1)
                    && !crate::supplement::is_key(k)
                    && !odf_member(k)
                    && !crate::input::parts::ole::owned_path(k)
                    && !crate::ink::key(k)
                    && !result.charts.parts.contains(k)
                    && !crate::linked_chart::key(k)
                    && !super::glossary::retains_key(doc, k)
            })
        {
            return None;
        }
        Some(result)
    }

    pub(super) fn emit(self, doc: &Document, flavor: Flavor, package: &mut PackageOut, main: &mut RelsOut, root: &mut RelsOut) {
        if flavor.macros() && self.files.contains_key(PROJECT) {
            main.add(VBA, "vbaProject.bin", false);
        }
        for (path, mime, bytes) in self.supplements {
            package.typed_shared(path, mime, bytes);
        }
        for (body, ty, name) in self.roots {
            let parent = if body { &mut *main } else { &mut *root };
            let relative = target(if body { MAIN } else { "" }, &self.files[name].saved);
            parent.items.push(RelOut { id: format!("rId{}", parent.items.len() + 1), ty: ty.to_owned(), target: relative, external: false });
        }
        for (path, part) in self.files {
            if part.macro_only && !flavor.macros() {
                continue;
            }
            package.typed_shared(&part.saved, part.mime, doc.passthrough[path].clone());
            package.rels(&part.saved, &part.children);
        }
    }
}

pub(super) fn application(data: &[u8], private: bool, producer: &str) -> Option<Vec<u8>> {
    if data.len() > 32 * 1024 {
        return None;
    }
    let mut xml = Xml::document();
    xml.open("Properties", &[("xmlns", "http://schemas.openxmlformats.org/officeDocument/2006/extended-properties")]);
    let mut used = crate::metadata::ExtendedKeys::default();
    for line in std::str::from_utf8(data).ok()?.lines() {
        let (key, value) = line.split_once('\t')?;
        if value.len() > 2048 || !used.accept(key)? {
            return None;
        }
        if !private || !matches!(key, "Company" | "Manager") {
            xml.tag(key).text(value);
        }
    }
    xml.tag("Application").text(producer);
    xml.close();
    Some(xml.into_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    #[test]
    fn extended_properties_reject_duplicate_and_unknown_keys_and_honor_privacy() {
        assert!(application(b"Template\tone\nTemplate\ttwo", false, "Docs").is_none());
        assert!(application(b"Application\tother", false, "Docs").is_none());
        let data = b"Manager\tAlice\nCompany\tExample\nTemplate\tA & B";
        let private = String::from_utf8(application(data, true, "Docs").unwrap()).unwrap();
        assert!(!private.contains("Alice") && !private.contains("Example"));
        assert!(private.contains("A &amp; B"));
        let full = String::from_utf8(application(data, false, "Docs").unwrap()).unwrap();
        assert!(full.contains("Alice") && full.contains("Example"));
    }

    fn keep(doc: &mut Document, name: &str, bytes: &[u8]) {
        doc.passthrough.insert(name.to_owned(), Arc::new(bytes.to_vec()));
    }

    #[test]
    fn cyclic_stores_write_once_and_do_not_take_over_owned_paths() {
        let mut doc = Document::from_text("Store");
        let a = "customXml/a.xml";
        let b = "customXml/b.xml";
        for path in [a, b] {
            keep(&mut doc, path, b"<example/>");
        }
        keep(&mut doc, CUSTOM_XML_ROOTS, format!("D\t{RELS}/customXml\t{a}\n").as_bytes());
        let graph = format!("P\t{a}\tapplication/xml\nP\t{b}\tapplication/xml\nR\t{a}\tfromA\turn:edge\t{b}\tI\nR\t{b}\tfromB\turn:edge\t{a}\tI\n");
        keep(&mut doc, EMBEDDED_PARTS, graph.as_bytes());
        let bytes = write_as(&doc, Flavor::Document).unwrap().unwrap();
        let mut pkg = opc::LazyPackage::open(&bytes, &opc::Limits::new(64, 1 << 20, 4 << 20)).unwrap();
        assert_eq!(pkg.rels(a).unwrap().target("fromA"), Some(b));
        assert_eq!(pkg.rels(b).unwrap().target("fromB"), Some(a));
        for path in ["customXml/../other.xml", "word/Styles.xml", "word/%2E%2E/m.xml", "/docProps/app.xml", "x/_rels/p.xml.rels", "word\\z.xml"] {
            assert!(!safe_path(path, false));
        }
        keep(&mut doc, EMBEDDED_PARTS, format!("{graph}R\t{a}\tfromA\turn:other\t{b}\tI\n").as_bytes());
        assert!(Inventory::parse(&doc).is_none());
    }
    #[test]
    fn retained_project_is_only_written_for_macro_enabled_types() {
        let mut doc = Document::from_text("A");
        keep(&mut doc, PROJECT, b"project marker");
        keep(&mut doc, "word/sig:legacy.bin", b"signature marker");
        keep(&mut doc, VBA_RELATED, b"urn:related\tword/sig:legacy.bin\tapplication/octet-stream\n");
        for flavor in [Flavor::Document, Flavor::Template, Flavor::MacroTemplate, Flavor::MacroDocument] {
            let data = write_as(&doc, flavor).unwrap().unwrap();
            let mut pkg = opc::LazyPackage::open(&data, &opc::Limits::new(64, 1 << 20, 4 << 20)).unwrap();
            assert_eq!(pkg.has(PROJECT), flavor.macros());
            assert_eq!(pkg.has("word/sig:legacy.bin"), flavor.macros());
            assert_eq!(pkg.rels(MAIN).unwrap().first("vbaProject").is_some(), flavor.macros());
            if flavor.macros() {
                assert_eq!(pkg.read(PROJECT).unwrap().unwrap(), b"project marker");
                assert_eq!(pkg.rels(PROJECT).unwrap().list[0].target, "word/sig:legacy.bin");
            }
        }
    }
}
