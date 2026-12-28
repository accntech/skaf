use std::collections::{BTreeSet, HashMap};

use lopdf::{Dictionary, Document, Object, ObjectId, dictionary};

const MAX_PAGES: usize = 1_000_000;

pub(crate) fn subset(source: &Document, selection: &[u32]) -> Result<Document, String> {
    let mut output = Assembly::new();
    output.add_pages(source, selection)?;
    output.copy_document_info(source)?;
    let lookup = source.get_pages();
    let selected: HashMap<_, _> = selection
        .iter()
        .copied()
        .zip(output.order.iter().copied())
        .rev()
        .filter_map(|(page, target)| lookup.get(&page).map(|&id| (id, target)))
        .collect();
    output.outline = subset_outline(source, &selected);
    output.finish()
}

pub(crate) fn assemble(
    inputs: impl IntoIterator<Item = (Document, Vec<u32>, Option<String>)>,
) -> Result<Document, String> {
    let mut output = Assembly::new();
    for (source, pages, label) in inputs {
        if let Some(first) = output.add_pages(&source, &pages)?
            && let Some(label) = label
        {
            output.add_bookmark(label, first);
        }
    }
    output.finish()
}

pub(crate) fn positive_number(value: &str) -> Result<u32, String> {
    value
        .parse()
        .ok()
        .filter(|number| *number > 0)
        .ok_or_else(|| format!("bad page number {value:?}"))
}

pub(crate) fn page_numbers(spec: &str, bound: Option<u32>) -> Result<Vec<u32>, String> {
    let mut pages = Vec::new();
    for word in spec.split(',').map(str::trim) {
        let (first, last) = match word.split_once('-') {
            Some((first, last)) => match (positive_number(first), positive_number(last)) {
                (Ok(first), Ok(last)) => (first, last),
                _ => return Err(format!("bad page number {word:?}")),
            },
            None => {
                let only = positive_number(word)?;
                (only, only)
            }
        };
        if first > last {
            return Err(format!("range {word:?} must list the lower page first"));
        }
        if let Some(count) = bound.filter(|count| last > *count) {
            return Err(format!("page {} does not exist", first.max(count + 1)));
        }
        let length = (last - first) as usize + 1;
        if length > MAX_PAGES - pages.len() {
            return Err(format!("page selection exceeds {MAX_PAGES} entries"));
        }
        pages.extend(first..=last);
    }
    Ok(pages)
}

pub(crate) struct Assembly {
    output: Document,
    pages_root: ObjectId,
    order: Vec<ObjectId>,
    outline: Vec<(String, ObjectId)>,
}

impl Assembly {
    pub(crate) fn new() -> Self {
        let mut output = Document::with_version("1.7");
        let pages_root = output.new_object_id();
        Self {
            output,
            pages_root,
            order: Vec::new(),
            outline: Vec::new(),
        }
    }

    pub(crate) fn add_bookmark(&mut self, label: String, page: ObjectId) {
        self.outline.push((label, page));
    }

    pub(crate) fn add_pages(
        &mut self,
        source: &Document,
        selection: &[u32],
    ) -> Result<Option<ObjectId>, String> {
        ensure_catalog_supported(source)?;
        if selection.len() > MAX_PAGES - self.order.len() {
            return Err(format!("output exceeds {MAX_PAGES} pages"));
        }
        let lookup = source.get_pages();
        let mut mapping = HashMap::new();
        let mut batch = Vec::with_capacity(selection.len());
        for number in selection {
            let source_id = *lookup
                .get(number)
                .ok_or_else(|| format!("page {number} does not exist"))?;
            let target_id = self.output.new_object_id();
            mapping.entry(source_id).or_insert(target_id);
            batch.push((source_id, target_id));
            self.order.push(target_id);
        }
        let all_pages: BTreeSet<_> = lookup.into_values().collect();
        let mut copier = ObjectCopier {
            source,
            target: &mut self.output,
            mapping,
            excluded_pages: all_pages,
        };
        for &(old, new) in &batch {
            let mut page = effective_page(source, old)?;
            page.remove(b"Parent");
            page.remove(b"StructParents");
            let mut page = copier
                .object(Object::Dictionary(page), 0)?
                .as_dict()
                .map_err(|error| error.to_string())?
                .clone();
            page.set("Parent", self.pages_root);
            copier.target.objects.insert(new, Object::Dictionary(page));
        }
        Ok(batch.first().map(|&(_, id)| id))
    }

    fn copy_document_info(&mut self, source: &Document) -> Result<(), String> {
        if let Ok(value) = source.trailer.get(b"Info") {
            let mut copier = ObjectCopier {
                source,
                target: &mut self.output,
                mapping: HashMap::new(),
                excluded_pages: BTreeSet::new(),
            };
            let value = copier.object(value.clone(), 0)?;
            self.output.trailer.set("Info", value);
        }
        Ok(())
    }

    pub(crate) fn finish(mut self) -> Result<Document, String> {
        if self.order.is_empty() {
            return Err("the input PDF has no pages".to_owned());
        }
        let page_count = self.order.len() as i64;
        let kids: Vec<Object> = self.order.into_iter().map(Object::Reference).collect();
        self.output.objects.insert(
            self.pages_root,
            Object::Dictionary(dictionary! {
                "Type" => "Pages", "Kids" => kids, "Count" => page_count,
            }),
        );
        let mut catalog = dictionary! { "Type" => "Catalog", "Pages" => self.pages_root };
        if !self.outline.is_empty() {
            let outline_root = self.output.new_object_id();
            let ids: Vec<_> = self
                .outline
                .iter()
                .map(|_| self.output.new_object_id())
                .collect();
            let count = ids.len();
            for (index, (title, page)) in self.outline.into_iter().enumerate() {
                let mut item = dictionary! {
                    "Title" => lopdf::text_string(&title),
                    "Parent" => outline_root,
                    "Dest" => vec![Object::Reference(page), Object::Name(b"Fit".to_vec())],
                };
                if index > 0 {
                    item.set("Prev", ids[index - 1]);
                }
                if index + 1 < count {
                    item.set("Next", ids[index + 1]);
                }
                self.output
                    .objects
                    .insert(ids[index], Object::Dictionary(item));
            }
            self.output.objects.insert(outline_root, Object::Dictionary(dictionary! {
                "Type" => "Outlines", "First" => ids[0], "Last" => ids[count - 1], "Count" => count as i64,
            }));
            catalog.set("Outlines", outline_root);
        }
        let catalog_id = self.output.add_object(catalog);
        self.output.trailer.set("Root", catalog_id);
        Ok(self.output)
    }
}

fn ensure_catalog_supported(source: &Document) -> Result<(), String> {
    let catalog = source
        .catalog()
        .map_err(|error| format!("PDF catalog: {error}"))?;
    if has_value(catalog, b"AcroForm", source) {
        let form = catalog
            .get_deref(b"AcroForm", source)
            .and_then(Object::as_dict);
        let has_fields = match form {
            Ok(form) => {
                has_value(form, b"XFA", source)
                    || match form.get_deref(b"Fields", source) {
                        Ok(Object::Array(fields)) => !fields.is_empty(),
                        Ok(Object::Null) => false,
                        _ => form.has(b"Fields"),
                    }
            }
            Err(_) => true,
        };
        if has_fields {
            return Err("page assembly cannot yet preserve forms or XFA".to_owned());
        }
    }
    let marked = catalog
        .get_deref(b"MarkInfo", source)
        .and_then(Object::as_dict)
        .is_ok_and(|info| matches!(info.get_deref(b"Marked", source), Ok(Object::Boolean(true))));
    if has_value(catalog, b"StructTreeRoot", source) || marked {
        return Err("page assembly cannot yet preserve tagged PDF structure".to_owned());
    }
    let has_name_tree = catalog
        .get_deref(b"Names", source)
        .and_then(Object::as_dict)
        .is_ok_and(|names| has_value(names, b"Dests", source));
    if has_value(catalog, b"Dests", source) || has_name_tree {
        return Err("page assembly cannot yet preserve named destinations".to_owned());
    }
    Ok(())
}

fn has_value(dictionary: &Dictionary, key: &[u8], source: &Document) -> bool {
    dictionary.has(key) && !matches!(dictionary.get_deref(key, source), Ok(Object::Null))
}

fn subset_outline(
    source: &Document,
    selected: &HashMap<ObjectId, ObjectId>,
) -> Vec<(String, ObjectId)> {
    let first = source
        .catalog()
        .ok()
        .and_then(|catalog| catalog.get_deref(b"Outlines", source).ok()?.as_dict().ok())
        .and_then(|outlines| outlines.get(b"First").ok()?.as_reference().ok());
    let mut items = Vec::new();
    let mut next = first;
    let mut seen = BTreeSet::new();
    while let Some(id) = next.filter(|id| seen.insert(*id)) {
        let Ok(item) = source.get_dictionary(id) else {
            break;
        };
        let target = item
            .get_deref(b"Dest", source)
            .ok()
            .and_then(|dest| dest.as_array().ok()?.first()?.as_reference().ok())
            .and_then(|page| selected.get(&page));
        if let Some(&target) = target
            && let Ok(title) = item
                .get_deref(b"Title", source)
                .and_then(lopdf::decode_text_string)
        {
            items.push((title, target));
        }
        next = item
            .get(b"Next")
            .ok()
            .and_then(|next| next.as_reference().ok());
    }
    items
}

pub(crate) fn transfer_pages(
    destination: &mut Document,
    source: &Document,
    selection: &[u32],
    pages_root: ObjectId,
) -> Result<Vec<ObjectId>, String> {
    let maximum_insertions = source
        .objects
        .len()
        .checked_add(selection.len())
        .and_then(|count| u32::try_from(count).ok())
        .ok_or("source PDF object count exceeds the limit")?;
    destination
        .max_id
        .checked_add(maximum_insertions)
        .ok_or("PDF object ID limit exceeded")?;
    let pages = source.get_pages();
    for number in selection {
        let id = *pages
            .get(number)
            .ok_or_else(|| format!("page {number} does not exist"))?;
        if source
            .get_dictionary(id)
            .map_err(|error| error.to_string())?
            .has(b"Annots")
        {
            return Err("inserting pages with annotations or form fields is not supported".into());
        }
    }
    let mut output = Document::new();
    output.max_id = destination.max_id;
    let mut assembly = Assembly {
        output,
        pages_root,
        order: Vec::new(),
        outline: Vec::new(),
    };
    assembly.add_pages(source, selection)?;
    for &page in &assembly.order {
        let dictionary = assembly
            .output
            .get_dictionary_mut(page)
            .map_err(|error| error.to_string())?;
        if !dictionary.has(b"CropBox") {
            let media = dictionary
                .get(b"MediaBox")
                .map_err(|_| String::from("source page has no media box"))?
                .clone();
            dictionary.set("CropBox", media);
        }
        if !dictionary.has(b"Rotate") {
            dictionary.set("Rotate", 0);
        }
        if !dictionary.has(b"Resources") {
            dictionary.set("Resources", Dictionary::new());
        }
    }
    destination.max_id = assembly.output.max_id;
    destination.objects.extend(assembly.output.objects);
    Ok(assembly.order)
}

pub(crate) fn extract_pages(source: &Document, selection: &[u32]) -> Result<Document, String> {
    subset(source, selection)
}

fn effective_page(source: &Document, id: ObjectId) -> Result<Dictionary, String> {
    let dictionary_at = |id| {
        source
            .get_dictionary(id)
            .map_err(|error| format!("page tree: {error}"))
    };
    let mut page = dictionary_at(id)?.clone();
    let mut cursor = id;
    for _ in 0..64 {
        let node = dictionary_at(cursor)?;
        for key in [b"MediaBox".as_slice(), b"CropBox", b"Rotate", b"Resources"] {
            if !page.has(key)
                && let Ok(value) = node.get(key)
            {
                page.set(key, value.clone());
            }
        }
        let Ok(parent) = node.get(b"Parent") else {
            return Ok(page);
        };
        cursor = parent
            .as_reference()
            .map_err(|error| format!("page parent: {error}"))?;
    }
    Err("page tree exceeds the supported depth".to_owned())
}

struct ObjectCopier<'a> {
    source: &'a Document,
    target: &'a mut Document,
    mapping: HashMap<ObjectId, ObjectId>,
    excluded_pages: BTreeSet<ObjectId>,
}

impl ObjectCopier<'_> {
    fn object(&mut self, value: Object, depth: usize) -> Result<Object, String> {
        if depth > 128 {
            return Err("PDF object graph exceeds the supported depth".to_owned());
        }
        match value {
            Object::Reference(source) => {
                if let Some(&target) = self.mapping.get(&source) {
                    return Ok(Object::Reference(target));
                }
                if self.excluded_pages.contains(&source) {
                    return Ok(Object::Null);
                }
                let content = self
                    .source
                    .get_object(source)
                    .map_err(|error| format!("PDF object {source:?}: {error}"))?
                    .clone();
                let target = self.target.new_object_id();
                self.mapping.insert(source, target);
                let content = self.object(content, depth + 1)?;
                self.target.objects.insert(target, content);
                Ok(Object::Reference(target))
            }
            Object::Dictionary(dict) => self.dictionary(dict, depth).map(Object::Dictionary),
            Object::Array(values) => values
                .into_iter()
                .map(|value| self.object(value, depth + 1))
                .collect::<Result<Vec<_>, _>>()
                .map(Object::Array),
            Object::Stream(mut stream) => {
                stream.dict = self.dictionary(stream.dict, depth)?;
                Ok(Object::Stream(stream))
            }
            other => Ok(other),
        }
    }

    fn dictionary(&mut self, dict: Dictionary, depth: usize) -> Result<Dictionary, String> {
        dict.into_iter()
            .map(|(key, value)| self.object(value, depth + 1).map(|value| (key, value)))
            .collect()
    }
}
