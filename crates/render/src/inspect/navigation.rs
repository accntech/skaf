#[cfg(test)]
use super::core::inspect;
use super::core::{load_options, spend};
use super::model::{DestView, LinkTarget, OutlineItem, PageInfo};
use super::{
    Arc, AssertUnwindSafe, BTreeMap, Dictionary, Document, HashMap, HashSet, Inspector, LazyStructure, MAX_LABEL_BYTES, MAX_LABEL_TOTAL_BYTES,
    MAX_LABEL_TREE_DEPTH, MAX_LABEL_TREE_WORK, MAX_PREFIX_BYTES, MAX_PREFIX_TOTAL_BYTES, Object, ObjectId, alpha, catch_unwind, roman,
};

/// `DocInfo::outline` holds the first this many bookmarks in outline order. Opening a document
/// reads only this window; the rest are listed by page through `baya_pdf_organize`.
pub(super) const OUTLINE_WINDOW: usize = 10_000;

/// Deepest level `DocInfo::outline` nests (the top level is 0); deeper bookmarks are left out.
pub(super) const OUTLINE_DEPTH: usize = 32;

#[derive(Default)]
pub(super) struct NameTreeSeen {
    nodes: HashSet<*const Dictionary>,
    objects: HashSet<ObjectId>,
}

pub(super) fn text_string(bytes: &[u8]) -> String {
    if bytes.is_ascii() && bytes.iter().all(|&n| (32..127).contains(&n)) {
        return String::from_utf8_lossy(bytes).into_owned();
    }
    craft_pdf::cos::PdfString::literal(bytes).to_text()
}
pub(crate) fn outline_color(mut values: impl Iterator<Item = Option<f32>>) -> Option<[f32; 3]> {
    let c = [values.next()??, values.next()??, values.next()??].map(|n| n.clamp(0., 1.));
    (values.next().is_none() && c != [0.; 3]).then_some(c)
}

impl<'a> Inspector<'a> {
    pub(super) fn open_dest(&self, action: &Object) -> Option<(usize, DestView)> {
        let raw = self.resolve(action);
        let dest = if let Object::Dictionary(d) = raw {
            if self.name(d, b"S").as_deref() != Some("GoTo") {
                return None;
            }
            d.get(b"D").ok()?
        } else {
            raw
        };
        self.dest(dest, 0).filter(|(n, _)| self.page_ids.get(*n).is_some())
    }
    pub(super) fn page_of(&self, o: &Object) -> Option<usize> {
        if let Ok(key) = o.as_reference() { self.page_index.get(&key).copied() } else { usize::try_from(o.as_i64().ok()?).ok() }
    }
    pub(super) fn dest(&self, dest: &Object, depth: u32) -> Option<(usize, DestView)> {
        let mut cursor = dest;
        for _ in depth..=8 {
            cursor = match self.resolve(cursor) {
                Object::String(key, _) | Object::Name(key) => self.named_dest(key)?,
                Object::Dictionary(d) => d.get(b"D").ok()?,
                Object::Array(items) => {
                    let page = self.page_of(items.first()?)?;
                    let mode = items.get(1).and_then(|x| self.resolve(x).as_name().ok());
                    let values: [Option<f32>; 4] = std::array::from_fn(|i| self.resolve(items.get(i + 2)?).as_float().ok());
                    return Some((page, DestView::from_operands(mode, &values)));
                }
                _ => return None,
            };
        }
        None
    }
    fn named_dest(&self, key: &[u8]) -> Option<&'a Object> {
        self.named.get(key).copied().or_else(|| self.child(self.doc.catalog().ok()?, b"Dests")?.get(key).ok())
    }
    fn lookup(&self, name: &str) -> Option<(usize, DestView)> {
        let exact = self.named_dest(name.as_bytes()).or_else(|| {
            let bytes = name.chars().map(craft_pdf::cos::pdfdoc_byte).collect::<Option<Vec<_>>>()?;
            self.named_dest(&bytes)
        });
        let raw = exact
            .or_else(|| self.named.iter().find_map(|(k, &v)| (text_string(k) == name).then_some(v)))
            .or_else(|| self.child(self.doc.catalog().ok()?, b"Dests")?.iter().find_map(|(k, v)| (text_string(k) == name).then_some(v)))?;
        self.dest(raw, 1).filter(|(i, _)| *i < self.page_ids.len())
    }
    fn names(&self, node: &'a Dictionary, seen: &mut HashSet<*const Dictionary>, depth: u32, mut accept: impl FnMut(&'a Object) -> bool) {
        let mut open = vec![(node, depth)];
        while let Some((d, n)) = open.pop() {
            if n > 32 || !seen.insert(std::ptr::from_ref(d)) {
                continue;
            }
            if let Ok(entries) = d.get(b"Names")
                && accept(entries)
            {
                break;
            }
            if n < 32
                && let Some(kids) = self.list(d, b"Kids")
            {
                open.extend(kids.iter().rev().filter_map(|v| Some((self.dict(v)?, n + 1))));
            }
        }
    }
    pub(super) fn name_tree_raw(
        &self,
        node: &'a Dictionary,
        seen: &mut HashSet<*const Dictionary>,
        depth: u32,
        out: &mut HashMap<Vec<u8>, &'a Object>,
        key_budget: &mut usize,
    ) {
        self.names(node, seen, depth, |entries| {
            if let Object::Array(array) = self.resolve(entries) {
                for [k, v] in array.as_chunks::<2>().0 {
                    let (Object::String(raw, _) | Object::Name(raw)) = self.resolve(k) else { continue };
                    if let Some(rest) = key_budget.checked_sub(raw.len()) {
                        *key_budget = rest;
                        if !out.contains_key(raw) {
                            out.insert(raw.clone(), v);
                        }
                    }
                }
            }
            false
        });
    }
    pub(super) fn name_tree(
        &self,
        node: &'a Dictionary,
        seen: &mut HashSet<*const Dictionary>,
        depth: u32,
        text_budget: &mut usize,
    ) -> Vec<(String, &'a Object)> {
        let mut list = vec![];
        self.names(node, seen, depth, |entries| {
            if let Ok(a) = self.resolve(entries).as_array() {
                list.extend(a.as_chunks::<2>().0.iter().filter_map(|[key, value]| {
                    let key = match self.resolve(key) {
                        Object::String(b, _) => spend(b, text_budget, text_string)?,
                        _ => String::new(),
                    };
                    Some((key, value))
                }));
            }
            false
        });
        list
    }
    pub(super) fn name_tree_find(&self, node: &'a Dictionary, key: &str, seen: &mut NameTreeSeen, depth: u32) -> Option<&'a Object> {
        let mut hit = None;
        let objects = &mut seen.objects;
        self.names(node, &mut seen.nodes, depth, |entries| {
            let mut repeated = |v: &Object| self.resolved_id(v).is_some_and(|id| !objects.insert(id));
            if repeated(entries) {
                return false;
            }
            let Ok(list) = self.resolve(entries).as_array() else { return false };
            hit = list.as_chunks::<2>().0.iter().find_map(|[k, v]| {
                if repeated(k) {
                    return None;
                }
                match self.resolve(k) {
                    Object::String(s, _) => (text_string(s) == key).then_some(v),
                    _ => key.is_empty().then_some(v),
                }
            });
            hit.is_some()
        });
        hit
    }
    fn bookmark(&self, d: &'a Dictionary, remaining: &mut usize) -> OutlineItem {
        let to = |o: &Object| self.dest(o, 0).map(|(p, v)| LinkTarget::Page(p, v));
        let target = d.get(b"Dest").ok().and_then(to).or_else(|| {
            let a = self.child(d, b"A")?;
            if a.has(b"S") { self.action_target(a, remaining) } else { to(a.get(b"D").ok()?) }
        });
        let (page, view, action) = match target {
            Some(LinkTarget::Page(n, v)) => (Some(n), v, None),
            other => (None, DestView::Top, other),
        };
        let bits = d.get(b"F").ok().and_then(|f| self.resolve(f).as_i64().ok()).unwrap_or_default();
        let color = self.list(d, b"C").and_then(|colors| outline_color(colors.iter().map(|c| self.resolve(c).as_float().ok())));
        OutlineItem {
            page,
            view,
            action,
            children: vec![],
            bold: bits & 2 != 0,
            italic: bits & 1 != 0,
            color,
            title: self.field_text(d, b"Title").unwrap_or_default(),
            open: d.get(b"Count").and_then(Object::as_i64).is_ok_and(|v| v > 0),
        }
    }
    pub(super) fn outline_window(&self, first: &'a Object, text_budget: &mut usize) -> (Vec<OutlineItem>, bool) {
        let mut pending = vec![(first, 0usize)];
        let mut open: Vec<OutlineItem> = vec![];
        let mut roots = vec![];
        let mut seen = HashSet::new();
        let mut more = false;
        let mut count = 0;
        let mut close = |path: &mut Vec<OutlineItem>, depth: usize| {
            while path.len() > depth {
                if let Some(item) = path.pop() {
                    match path.last_mut() {
                        Some(parent) => parent.children.push(item),
                        None => roots.push(item),
                    }
                }
            }
        };
        while let Some((item, depth)) = pending.pop() {
            if item.as_reference().is_ok_and(|r| !seen.insert(r)) {
                continue;
            }
            let Some(d) = self.dict(item) else { continue };
            if count == OUTLINE_WINDOW {
                more = true;
                break;
            }
            count += 1;
            close(&mut open, depth);
            open.push(self.bookmark(d, text_budget));
            if let Ok(next) = d.get(b"Next") {
                pending.push((next, depth));
            }
            if let Ok(child) = d.get(b"First") {
                if depth == OUTLINE_DEPTH {
                    more = true;
                } else {
                    pending.push((child, depth + 1));
                }
            }
        }
        close(&mut open, 0);
        (roots, more)
    }

    fn label_value(&self, obj: &'a Object) -> Result<&'a Object, &'static str> {
        let (_, item) = self.doc.dereference(obj).map_err(|_| "a number tree reference is missing or cyclic")?;
        Ok(item)
    }
    fn label_prefix(&self, d: &Dictionary) -> Result<String, &'static str> {
        let Some(obj) = d.get(b"P").ok().map(|o| self.resolve(o)) else { return Ok(String::new()) };
        let v = match obj {
            Object::Name(bytes) | Object::String(bytes, _) if bytes.len() > MAX_PREFIX_BYTES => return Err("a raw prefix exceeds 2050 bytes"),
            Object::String(bytes, _) => text_string(bytes),
            Object::Name(bytes) => String::from_utf8_lossy(bytes).into_owned(),
            _ => String::new(),
        };
        let label = v.trim_matches('\0');
        if label.len() > MAX_LABEL_BYTES {
            return Err("a decoded prefix exceeds 1024 UTF-8 bytes");
        }
        Ok(label.into())
    }
    pub(super) fn page_labels(&self, catalog: &Dictionary, pages: &mut [PageInfo]) -> Result<Vec<String>, &'static str> {
        let mut notes = vec![];
        let Ok(node) = catalog.get(b"PageLabels") else { return Ok(notes) };
        let mut pending = vec![(node, 0usize)];
        let mut visited = HashSet::new();
        let mut ranges = BTreeMap::new();
        let mut remaining = MAX_LABEL_TREE_WORK;
        let mut charge = |n| {
            remaining = remaining.checked_sub(n).ok_or("the number tree has too many entries")?;
            Ok::<(), &'static str>(())
        };
        while let Some((value, depth)) = pending.pop() {
            let Some(d) = self.dict(self.label_value(value)?) else { continue };
            charge(1)?;
            if !visited.insert(std::ptr::from_ref(d)) {
                return Err("the number tree repeats a node or contains a cycle");
            }
            if let Ok(arr) = d.get(b"Nums")
                && let Object::Array(pairs) = self.label_value(arr)?
            {
                charge(pairs.len().div_ceil(2))?;
                for [key, spec] in pairs.as_chunks::<2>().0 {
                    let key = self.label_value(key)?.as_i64().ok().and_then(|n| usize::try_from(n).ok());
                    let data = self.dict(self.label_value(spec)?);
                    if let (Some(i), Some(data)) = (key, data)
                        && ranges.insert(i, data).is_some()
                    {
                        notes.push(format!("a range starts on page {} twice; the later one is used", i.saturating_add(1)));
                    }
                }
            }
            if let Ok(kids) = d.get(b"Kids")
                && let Object::Array(items) = self.label_value(kids)?
            {
                charge(items.len())?;
                if depth >= MAX_LABEL_TREE_DEPTH && !items.is_empty() {
                    return Err("the number tree is too deep");
                }
                pending.extend(items.iter().map(|v| (v, depth + 1)));
            }
        }
        let mut prefix_space = MAX_PREFIX_TOTAL_BYTES;
        let mut output_space = MAX_LABEL_TOTAL_BYTES;
        let mut staged = vec![];
        let mut spans = ranges.into_iter().peekable();
        while let Some((from, spec)) = spans.next() {
            let prefix = self.label_prefix(spec)?;
            prefix_space = prefix_space.checked_sub(prefix.len()).ok_or("decoded prefixes exceed 4 MiB in total")?;
            let end = spans.peek().map_or(pages.len(), |&(start, _)| start.min(pages.len()));
            let counter = spec.get(b"St").ok().and_then(|v| self.resolve(v).as_i64().ok()).unwrap_or(1).max(1) as u64;
            let style = spec.get(b"S").ok().and_then(|v| self.resolve(v).as_name().ok()).unwrap_or_default();
            let space = MAX_LABEL_BYTES - prefix.len();
            let mut warned = false;
            for index in from..end {
                let number = counter.checked_add((index - from) as u64).ok_or("a page number overflows")?;
                let suffix = match style {
                    b"A" | b"a" => alpha(number, space),
                    b"R" | b"r" => roman(number, space),
                    b"D" => Some(number.to_string()),
                    _ => Some(String::new()),
                };
                let Some(mut suffix) = suffix.filter(|s| s.len() <= space) else {
                    if !warned {
                        notes.push(format!(
                            "labels from page {} exceed {MAX_LABEL_BYTES} UTF-8 bytes; those pages show their physical page numbers",
                            from.saturating_add(1)
                        ));
                        warned = true;
                    }
                    continue;
                };
                let len = prefix.len() + suffix.len();
                if len == 0 {
                    continue;
                }
                output_space = output_space.checked_sub(len).ok_or("custom labels exceed 4 MiB in total")?;
                if matches!(style, b"A" | b"R") {
                    suffix.make_ascii_uppercase();
                }
                let mut output = String::with_capacity(len);
                output.push_str(&prefix);
                output.push_str(&suffix);
                staged.push((index, output));
            }
        }
        for (idx, value) in staged {
            pages[idx].label = value;
        }
        Ok(notes)
    }
}
pub fn named_destination(bytes: Arc<Vec<u8>>, password: Option<&str>, name: &str) -> Option<(usize, DestView)> {
    let cached = || {
        let doc = LazyStructure::new(bytes.clone(), password).ok()?;
        let answer = Inspector::new(&doc).lookup(name);
        if doc.failed() { None } else { Some(answer) }
    };
    if let Ok(Some(answer)) = catch_unwind(AssertUnwindSafe(cached)) {
        return answer;
    }
    let backup = || {
        let doc = Document::load_mem_with_options(&bytes, load_options(password)).ok()?;
        Inspector::new(&doc).lookup(name)
    };
    catch_unwind(AssertUnwindSafe(backup)).unwrap_or_default()
}
#[cfg(test)]
mod open_dest_tests {
    use std::sync::Arc;

    use super::{DestView, inspect};

    /// Three 612×792 pages (objects 3, 4, 5); `catalog` is added to the catalog dictionary and
    /// `extra` become objects 6, 7, ….
    fn pdf(catalog: &str, extra: &[String]) -> Vec<u8> {
        let mut objs =
            vec![format!("<< /Type /Catalog /Pages 2 0 R {catalog} >>"), "<< /Type /Pages /Kids [3 0 R 4 0 R 5 0 R] /Count 3 >>".to_string()];
        for _ in 0..3 {
            objs.push("<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] >>".to_string());
        }
        objs.extend(extra.iter().cloned());
        let mut out = b"%PDF-1.7\n".to_vec();
        let mut offsets = Vec::new();
        for (i, o) in objs.iter().enumerate() {
            offsets.push(out.len());
            out.extend_from_slice(format!("{} 0 obj\n{o}\nendobj\n", i + 1).as_bytes());
        }
        let xref = out.len();
        out.extend_from_slice(format!("xref\n0 {}\n0000000000 65535 f \n", objs.len() + 1).as_bytes());
        for o in offsets {
            out.extend_from_slice(format!("{o:010} 00000 n \n").as_bytes());
        }
        out.extend_from_slice(format!("trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n", objs.len() + 1).as_bytes());
        out
    }

    fn open_dest(catalog: &str, extra: &[String]) -> Option<(usize, DestView)> {
        inspect(Arc::new(pdf(catalog, extra)), None).expect("inspects").open_dest
    }

    const XYZ: DestView = DestView::Xyz { left: Some(100.0), top: Some(500.0), zoom: Some(2.0) };

    #[test]
    fn an_explicit_destination_opens_at_its_page_and_position() {
        assert_eq!(open_dest("/OpenAction [5 0 R /XYZ 100 500 2]", &[]), Some((2, XYZ)));
        assert_eq!(open_dest("/OpenAction [4 0 R /FitH 400]", &[]), Some((1, DestView::FitH { top: Some(400.0) })));
        // Indirect, and a zoom of 0 keeps the zoom (Table 149).
        assert_eq!(
            open_dest("/OpenAction 6 0 R", &["[4 0 R /XYZ 0 792 0]".into()]),
            Some((1, DestView::Xyz { left: Some(0.0), top: Some(792.0), zoom: None }))
        );
    }

    #[test]
    fn a_go_to_action_opens_at_its_destination_explicit_or_named() {
        assert_eq!(open_dest("/OpenAction << /S /GoTo /D [5 0 R /XYZ 100 500 2] >>", &[]), Some((2, XYZ)));
        // A name, through the PDF 1.1 catalog /Dests dictionary (§12.3.2.4).
        assert_eq!(open_dest("/OpenAction << /S /GoTo /D /there >> /Dests << /there [5 0 R /XYZ 100 500 2] >>", &[]), Some((2, XYZ)));
        // A byte string, through the /Names /Dests name tree, whose value is a dictionary with /D.
        assert_eq!(
            open_dest(
                "/OpenAction << /S /GoTo /D (there) >> /Names << /Dests 6 0 R >>",
                &["<< /Kids [7 0 R] >>".into(), "<< /Names [(here) [3 0 R /Fit] (there) << /D [5 0 R /XYZ 100 500 2] >>] >>".into()]
            ),
            Some((2, XYZ))
        );
    }

    fn named(catalog: &str, extra: &[String], name: &str) -> Option<(usize, DestView)> {
        super::named_destination(Arc::new(pdf(catalog, extra)), None, name)
    }

    #[test]
    fn a_named_destination_is_looked_up_by_its_name() {
        // A string key of the /Names /Dests name tree, whose value may be a dictionary with /D.
        let tree = "/Names << /Dests 6 0 R >>";
        let nodes = ["<< /Kids [7 0 R] >>".to_string(), "<< /Names [(here) [3 0 R /Fit] (there) << /D [5 0 R /XYZ 100 500 2] >>] >>".to_string()];
        assert_eq!(named(tree, &nodes, "there"), Some((2, XYZ)));
        assert_eq!(named(tree, &nodes, "here"), Some((0, DestView::Fit)));
        // A name key of the PDF 1.1 catalog /Dests dictionary.
        assert_eq!(named("/Dests << /old [4 0 R /FitH 400] >>", &[], "old"), Some((1, DestView::FitH { top: Some(400.0) })));
        // A key written as UTF-16 or in PDFDocEncoding matches the text it reads as.
        assert_eq!(named("/Names << /Dests << /Names [<FEFF0074006800E9> [4 0 R /Fit]] >> >>", &[], "thé"), Some((1, DestView::Fit)));
        assert_eq!(named("/Names << /Dests << /Names [(th\\351) [5 0 R /Fit]] >> >>", &[], "thé"), Some((2, DestView::Fit)));
        // So does a catalog /Dests name written in PDFDocEncoding, as older files have them, but
        // a name written as UTF-8 comes first.
        assert_eq!(named("/Dests << /th#E9 [4 0 R /Fit] >>", &[], "thé"), Some((1, DestView::Fit)));
        assert_eq!(named("/Dests << /th#E9 [4 0 R /Fit] /th#C3#A9 [5 0 R /Fit] >>", &[], "thé"), Some((2, DestView::Fit)));
        // A key whose PDFDocEncoding bytes are also UTF-8 reads as UTF-8 ("é"), yet is found by
        // the text it holds in PDFDocEncoding ("Ã©") too.
        assert_eq!(named("/Dests << /#C3#A9 [4 0 R /Fit] >>", &[], "Ã©"), Some((1, DestView::Fit)));
        assert_eq!(named("/Names << /Dests << /Names [(\\303\\251) [5 0 R /Fit]] >> >>", &[], "Ã©"), Some((2, DestView::Fit)));
        // A name that isn't there, one past the last page, one that names itself, no names at
        // all, and bytes that aren't a PDF.
        assert_eq!(named(tree, &nodes, "missing"), None);
        assert_eq!(named("/Dests << /far [7 /Fit] >>", &[], "far"), None);
        assert_eq!(named("/Dests << /loop /loop >>", &[], "loop"), None);
        assert_eq!(named("", &[], "there"), None);
        assert_eq!(super::named_destination(Arc::new(b"not a pdf".to_vec()), None, "there"), None);
    }

    #[test]
    fn an_open_action_given_as_a_name_or_string_is_looked_up() {
        assert_eq!(open_dest("/OpenAction /there /Dests << /there [4 0 R /Fit] >>", &[]), Some((1, DestView::Fit)));
        assert_eq!(
            open_dest("/OpenAction (there) /Names << /Dests << /Names [(there) [5 0 R /FitV 30]] >> >>", &[]),
            Some((2, DestView::FitV { left: Some(30.0) }))
        );
    }

    #[test]
    fn an_open_action_that_goes_nowhere_here_has_no_destination() {
        for catalog in [
            "",
            "/OpenAction << /S /JavaScript /JS (app.alert(1)) >>",
            // A remote go-to's /D is a page of another file.
            "/OpenAction << /S /GoToR /F (other.pdf) /D [1 /Fit] >>",
            "/OpenAction << /D [4 0 R /Fit] >>",
            // An unknown name, and no name dictionaries at all.
            "/OpenAction << /S /GoTo /D /missing >> /Dests << /there [4 0 R /Fit] >>",
            "/OpenAction /missing",
            // A page number past the end, and a page reference that is no page.
            "/OpenAction [7 /Fit]",
            "/OpenAction [2 0 R /Fit]",
            "/OpenAction 42",
        ] {
            assert_eq!(open_dest(catalog, &[]), None, "{catalog}");
        }
    }

    #[test]
    fn cyclic_and_deep_named_destinations_end() {
        // Names that refer to each other.
        assert_eq!(open_dest("/OpenAction /a /Dests << /a /b /b /a >>", &[]), None);
        assert_eq!(open_dest("/OpenAction /a /Dests << /a << /D /a >> >>", &[]), None);
        // A name tree whose node is its own kid.
        assert_eq!(open_dest("/OpenAction (x) /Names << /Dests 6 0 R >>", &["<< /Kids [6 0 R] >>".into()]), None);
        // A name tree deeper than the depth bound: the leaf past it isn't read.
        let depth = 40;
        let mut nodes: Vec<String> = (0..depth).map(|i| format!("<< /Kids [{} 0 R] >>", 7 + i)).collect();
        nodes.push("<< /Names [(x) [4 0 R /Fit]] >>".into());
        assert_eq!(open_dest("/OpenAction (x) /Names << /Dests 6 0 R >>", &nodes), None);
        // A shallow one is read.
        let shallow = ["<< /Kids [7 0 R] >>".to_string(), "<< /Kids [8 0 R] >>".into(), "<< /Names [(x) [4 0 R /Fit]] >>".into()];
        assert_eq!(open_dest("/OpenAction (x) /Names << /Dests 6 0 R >>", &shallow), Some((1, DestView::Fit)));
    }

    #[test]
    fn a_key_repeated_by_reference_is_charged_each_time_against_the_name_tree_allowance() {
        let big = format!("<{}>", "41".repeat(1 << 20));
        let tree = |repeats: usize| {
            let names = format!("{}(x) [4 0 R /Fit]", "7 0 R [4 0 R /Fit] ".repeat(repeats));
            [format!("<< /Names [{names}] >>"), big.clone()]
        };
        let catalog = "/OpenAction (x) /Names << /Dests 6 0 R >>";
        assert_eq!(open_dest(catalog, &tree(2)), Some((1, DestView::Fit)));
        // 17 MiB of repeats of one reference spend the 16 MiB allowance before the real key.
        assert_eq!(open_dest(catalog, &tree(17)), None);
    }
}
