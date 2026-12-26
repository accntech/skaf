//! Read reusable building blocks without exposing the package's other stories.
use super::{BlockReader, El, formatting, inline, parts, review::Review};
use crate::output::glossary::{MIME, stored};
use skaf_docs_model::{BuildingBlock, Document};
use skaf_docs_opc::{ContentTypes, LazyPackage, Rels, normalize, rels_path};
use skaf_docs_xml::{Canonical, Doctype, Options};
use std::collections::{HashMap, HashSet, VecDeque};

pub(super) use stored::RELATION;

const XML_LIMIT: u64 = 2 << 20;
const RELS_LIMIT: u64 = 128 << 10;

pub(super) fn load(
    pkg: &mut LazyPackage<'_>,
    document_links: &Rels,
    types: Option<&ContentTypes>,
    remaining: &mut usize,
    cache: &mut parts::Cache,
    doc: &mut Document,
    review: &mut Review,
) -> Option<()> {
    let Some(link) = document_links.all("glossaryDocument").find(|link| link.ty == RELATION && !link.external) else { return Some(()) };
    if !stored::part_path(&link.target) {
        return Some(());
    }
    // An unused glossary part cannot be mistaken for main-document content.
    // Claim only isolated names, and keep the graph reached from the root.
    for name in pkg.names().into_iter().filter(|n| stored::part_path(n) || stored::rels_part(n).is_some()) {
        cache.files.insert(name.to_owned());
    }
    let Some(types) = types else { return Some(()) };
    let Some(path) = pkg.canonical(&link.target).filter(|p| stored::part_path(p) && types.of(p) == Some(MIME)) else { return Some(()) };
    let Some(data) = pkg.read_limited(&path, XML_LIMIT).ok()? else { return Some(()) };
    let ns = Canonical::new(parts::PREFIXES);
    let limits = skaf_docs_xml::Limits { max_depth: 128, max_input: XML_LIMIT as usize, ..Default::default() };
    let options = Options { doctype: Doctype::Reject, ..Options::canonical(&ns).strict().with_limits(limits) };
    let Ok(root) = options.parse(&data) else { return Some(()) };
    if root.name != "w:glossaryDocument" {
        return Some(());
    }
    let owner = rels_path(&path);
    let (rels, root_links) = load_links(pkg, &path)?;
    let mut entries = Vec::new();
    if let Some(blocks) = root.children("w:docParts").next() {
        for entry in blocks.children("w:docPart").take(crate::output::glossary::MAX_ENTRIES) {
            let anchors = std::mem::take(&mut review.anchors);
            let field_ranges = review.field_ranges;
            let decoded =
                decode(entry, remaining, review, &rels, &mut |object| cache.in_story(&path, |cache| cache.objects(object, pkg, &rels, doc)));
            // The main review graph never adopts glossary comment identifiers.
            let annotated = !review.anchors.is_empty();
            review.anchors = anchors;
            review.field_ranges = field_ranges;
            if !annotated && let Some(decoded) = decoded {
                entries.push(decoded);
            }
        }
    }
    super::table::resolve_default_margins(&doc.styles, entries.iter_mut().flat_map(|entry| &mut entry.blocks));
    doc.glossary = entries;
    materialize_numbering(pkg, &rels, doc)?;
    let mut files = vec![(path.clone(), MIME.to_owned(), data)];
    let mut saved_links = Vec::new();
    if let Some(bytes) = root_links {
        saved_links.push((owner, bytes));
    }
    let mut seen = HashSet::from([normalize(&path)]);
    let mut next = VecDeque::new();
    enqueue(&rels, &mut next);
    let mut total = files[0].2.len();
    while let Some(target) = next.pop_front() {
        let Some(target) = pkg.canonical(&target).filter(|p| stored::part_path(p) || stored::media_path(p)) else { continue };
        if !seen.insert(normalize(&target)) {
            continue;
        }
        if files.len() >= stored::MAX_FILES {
            return None;
        }
        let mime = types.of(&target).filter(|m| stored::mime_allowed(m))?;
        if stored::media_path(&target) {
            if !mime.starts_with("image/") || pkg.has(&rels_path(&target)) {
                return None;
            }
            cache.files.insert(normalize(&target));
        }
        let bytes = pkg.read_limited(&target, stored::MAX_PART).ok()??;
        total = total.checked_add(bytes.len())?;
        if total > 16 << 20 {
            return None;
        }
        let (rels, related) = load_links(pkg, &target)?;
        enqueue(&rels, &mut next);
        if let Some(bytes) = related {
            saved_links.push((rels_path(&target), bytes));
        }
        files.push((target, mime.to_owned(), bytes));
    }
    stored::record(doc, &path, files, saved_links)
}

fn load_links(pkg: &mut LazyPackage<'_>, path: &str) -> Option<(Rels, Option<Vec<u8>>)> {
    let Some(bytes) = pkg.read_limited(&rels_path(path), RELS_LIMIT).ok()? else { return Some((Rels::default(), None)) };
    let (rels, safe, unchanged) = stored::links(&bytes, path, |target| pkg.has(target))?;
    Some((
        rels,
        if unchanged {
            Some(bytes)
        } else if safe.is_empty() {
            None
        } else {
            Some(safe.to_xml())
        },
    ))
}

fn enqueue(rels: &Rels, paths: &mut VecDeque<String>) {
    paths.extend(
        rels.list
            .iter()
            .filter(|link| !link.external && (stored::part_path(&link.target) || stored::media_path(&link.target)))
            .map(|link| link.target.clone()),
    );
}

fn materialize_numbering(pkg: &mut LazyPackage<'_>, rels: &Rels, doc: &mut Document) -> Option<()> {
    let Some(part) = rels.all("numbering").find(|r| !r.external && stored::part_path(&r.target)) else { return Some(()) };
    let Some(bytes) = pkg.read_limited(&part.target, 2 << 20).ok()? else { return Some(()) };
    let mut local = super::numbering::decode(&bytes)?;
    let main = std::sync::Arc::make_mut(&mut doc.numbering);
    // Preserve local IDs when their definitions agree. Assign a new ID only
    // where the same ID in the main story has a different definition.
    let mut next_abstract = 0;
    let mut next_list = 1;
    let mut abstracts = HashMap::new();
    let mut lists = HashMap::new();
    let mut occupied_abstracts: HashMap<_, _> = main.abstracts.iter().enumerate().map(|(i, item)| (item.id, i)).collect();
    let mut occupied_lists: HashMap<_, _> = main.nums.iter().enumerate().map(|(i, item)| (item.id, i)).collect();
    for mut item in local.abstracts.drain(..) {
        let old = item.id;
        if let Some(&index) = occupied_abstracts.get(&old) {
            if main.abstracts[index] == item {
                continue;
            }
            while occupied_abstracts.contains_key(&next_abstract) {
                next_abstract += 1;
            }
            item.id = next_abstract;
            abstracts.insert(old, item.id);
        }
        occupied_abstracts.insert(item.id, main.abstracts.len());
        main.abstracts.push(item);
    }
    for mut item in local.nums {
        let old = item.id;
        let durable_id = local.durable_ids.get(&old).copied();
        if let Some(&new) = abstracts.get(&item.abstract_id) {
            item.abstract_id = new;
        }
        if let Some(&index) = occupied_lists.get(&old) {
            if main.nums[index] == item && main.durable_ids.get(&old).copied() == durable_id {
                continue;
            }
            while occupied_lists.contains_key(&next_list) {
                next_list += 1;
            }
            item.id = next_list;
            lists.insert(old, item.id);
        }
        if let Some(durable_id) = durable_id {
            main.durable_ids.insert(item.id, durable_id);
        }
        occupied_lists.insert(item.id, main.nums.len());
        main.nums.push(item);
    }
    if !lists.is_empty() {
        for block in doc.glossary.iter_mut().flat_map(|entry| &mut entry.blocks) {
            skaf_docs_model::walk::each_para_mut(std::sync::Arc::make_mut(block), 0, &mut |para| {
                if let Some(num) = &mut para.props.numbering
                    && let Some(&new) = lists.get(&num.num())
                {
                    num.set_definition(new);
                }
            });
        }
    }
    Some(())
}

fn decode(
    entry: &El,
    remaining: &mut usize,
    review: &mut Review,
    rels: &Rels,
    objects: &mut impl FnMut(&El) -> Option<Vec<skaf_docs_model::InlineObject>>,
) -> Option<BuildingBlock> {
    let properties = entry.children("w:docPartPr").next()?;
    let body = entry.children("w:docPartBody").next()?;
    let name = property(properties, "w:name");
    if name.trim().is_empty() {
        return None;
    }
    let category = properties.children("w:category").next();
    let mut value = BuildingBlock {
        name,
        style: property(properties, "w:style"),
        description: property(properties, "w:description"),
        guid: property(properties, "w:guid"),
        category: category.map(|c| property(c, "w:name")).unwrap_or_default(),
        gallery: category.map(|c| property(c, "w:gallery")).unwrap_or_default(),
        types: choices(properties, "w:types", "w:type", &["none", "normal", "autoExp", "toolbar", "speller", "formFld", "bbPlcHdr"]),
        behaviors: choices(properties, "w:behaviors", "w:behavior", &["content", "p", "pg"]),
        blocks: Vec::new(),
    };
    let mut story = inline::Story::default();
    let mut blocks = BlockReader {
        cap_at: None,
        blocks: Vec::new(),
        sections: Vec::new(),
        allow_sections: false,
        remaining,
        review,
        paragraph: |node: &El, review: &mut Review| story.paragraph(node, objects, review, rels),
    };
    for mut node in body.elements().cloned() {
        blocks.block(&mut node, 0)?;
    }
    value.blocks = blocks.blocks;
    (story.finished() && !value.blocks.is_empty()).then_some(value)
}

fn property(node: &El, tag: &str) -> String {
    node.children(tag).next().and_then(formatting::value).filter(|s| s.len() <= 4096).unwrap_or_default().to_owned()
}

fn choices(root: &El, group: &str, tag: &str, allowed: &[&str]) -> Vec<String> {
    root.children(group)
        .next()
        .into_iter()
        .flat_map(|group| group.children(tag))
        .filter_map(formatting::value)
        .filter(|value| allowed.contains(value))
        .take(64)
        .map(str::to_owned)
        .collect()
}
