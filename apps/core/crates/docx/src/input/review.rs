//! Convert file annotations into document revisions and comment stories.
use super::{El, formatting, notes, parts};
use document::{Comment, Document, PartKind, Revision, RevisionKind};
use opc::{LazyPackage, Rels, normalize, rels_path};
use std::collections::{HashMap, HashSet};
use xml_tree::{Canonical, Doctype, Options};

#[derive(Default)]
pub(super) struct Review {
    pub palette: super::theme::Palette,
    pub revisions: RevisionPool,
    pub extension_ids: HashSet<String>,
    pub anchors: HashSet<u32>,
    pub next_permission: u32,
    pub field_ranges: bool,
    pub toc_link_styles: HashSet<String>,
    pub numbering: Numbering,
    pub strict_namespace: bool,
    next_comment: u32,
    completed_moves: HashMap<String, u8>,
    pub(super) mark_moves: Moves,
}

#[derive(Default)]
pub(super) enum Numbering {
    #[default]
    Ready,
    NeedsResolution,
}

#[derive(Clone, Default)]
pub(super) struct RevisionPool(std::rc::Rc<std::cell::RefCell<RevisionIndex>>);

#[derive(Default)]
struct RevisionIndex {
    records: Vec<Revision>,
    index: HashMap<RevisionKey, u32>,
}

impl RevisionPool {
    pub(super) fn finish(&self) -> Vec<Revision> {
        std::mem::take(&mut self.0.borrow_mut().records)
    }
}

#[derive(Eq, Hash, PartialEq)]
struct RevisionKey {
    kind: RevisionKind,
    author: String,
    date: String,
    utc: Option<String>,
    move_name: Option<String>,
}

impl Review {
    pub(super) fn with_pool(pool: &RevisionPool) -> Self {
        Self { revisions: pool.clone(), ..Self::default() }
    }

    pub(super) fn revision(&mut self, node: &El, kind: RevisionKind) -> Option<u32> {
        self.revision_move(node, kind, None)
    }

    fn revision_move(&mut self, node: &El, kind: RevisionKind, movement: Option<&str>) -> Option<u32> {
        // Style parts may declare the UTC extension on the change itself.
        if node.attrs.iter().any(|(key, value)| match key.as_str() {
            "w:id" | "w:author" | "w:date" | "w16du:dateUtc" | "mc:Ignorable" | "w:original" => false,
            "xmlns:w16du" => value != "http://schemas.microsoft.com/office/word/2023/wordml/word16du",
            "xmlns:mc" => value != "http://schemas.openxmlformats.org/markup-compatibility/2006",
            _ => true,
        }) {
            return None;
        }
        let id = node.attr("w:id")?.as_bytes();
        if id.len() > 32 || id.strip_prefix(b"-").unwrap_or(id).is_empty() || !id.strip_prefix(b"-").unwrap_or(id).iter().all(u8::is_ascii_digit) {
            return None;
        }
        if node.attr("mc:Ignorable").is_some_and(|ns| ns != "w16du") {
            return None;
        }
        let author = node.attr("w:author")?;
        let date = node.attr("w:date").unwrap_or_default();
        let utc = node.attr("w16du:dateUtc");
        if author.len() > 4096 || date.len() > 128 || utc.is_some_and(|s| s.len() > 128) {
            return None;
        }
        let key = RevisionKey {
            kind,
            author: author.to_owned(),
            date: date.to_owned(),
            utc: utc.map(str::to_owned),
            move_name: movement.map(str::to_owned),
        };
        let mut pool = self.revisions.0.borrow_mut();
        if let Some(&id) = pool.index.get(&key) {
            return Some(id);
        }
        if pool.records.len() == 16_384 {
            return None;
        }
        let id = pool.records.len().try_into().ok()?;
        pool.records.push(Revision {
            kind,
            author: key.author.clone(),
            move_name: key.move_name.clone(),
            timing: From::from((key.date.clone(), key.utc.clone())),
        });
        pool.index.insert(key, id);
        Some(id)
    }
}

#[derive(Clone, Default)]
pub(super) struct Moves([Vec<MoveRange>; 2]);

#[derive(Clone)]
struct MoveRange {
    id: u32,
    name: String,
    author: String,
}

impl Moves {
    pub(super) fn boundary(&mut self, node: &El, review: &mut Review) -> Option<()> {
        if node.elements().next().is_some() {
            return None;
        }
        match node.name.as_str() {
            "w:moveFromRangeStart" | "w:moveToRangeStart" => self.start(node),
            "w:moveFromRangeEnd" | "w:moveToRangeEnd" => {
                let direction = usize::from(node.name == "w:moveToRangeEnd");
                if let Some(id) = node.attr_u32("w:id")
                    && let Some(position) = self.0[direction].iter().rposition(|range| range.id == id)
                {
                    let range = self.0[direction].remove(position);
                    if review.completed_moves.len() < 16_384 || review.completed_moves.contains_key(&range.name) {
                        *review.completed_moves.entry(range.name).or_default() |= 1 << direction;
                    }
                }
                Some(())
            }
            _ => None,
        }
    }

    pub(super) fn start(&mut self, node: &El) -> Option<()> {
        let direction = usize::from(node.name == "w:moveToRangeStart");
        let id = node.attr_u32("w:id")?;
        let name = node.attr("w:name")?;
        let author = node.attr("w:author").unwrap_or_default();
        let active = &mut self.0[direction];
        if active.len() >= 64 || name.is_empty() || name.len() > 255 || author.len() > 4096 {
            return None;
        }
        if !active.iter().any(|entry| entry.id == id) {
            active.push(MoveRange { id, name: name.to_owned(), author: author.to_owned() });
        }
        Some(())
    }

    fn name_for(&self, node: &El) -> Option<&str> {
        let direction = match node.name.as_str() {
            "w:moveFrom" => 0,
            "w:moveTo" => 1,
            _ => return None,
        };
        let range = self.0[direction].last()?;
        (range.author == node.attr("w:author").unwrap_or_default()).then_some(&range.name)
    }
}

impl Review {
    pub(super) fn finalize_moves(&mut self) {
        for revision in &mut self.revisions.0.borrow_mut().records {
            if revision.move_name.as_ref().is_some_and(|name| self.completed_moves.get(name) != Some(&3)) {
                revision.move_name = None;
            }
        }
    }
}

#[derive(Default, Clone, Copy)]
pub(super) struct Change {
    pub insert: Option<u32>,
    pub delete: Option<u32>,
}

impl Change {
    pub(super) fn parse_with_ranges(self, review: &mut Review, node: &El, moves: &Moves) -> Option<Self> {
        self.parse_move(review, node, moves.name_for(node))
    }

    fn parse_move(self, review: &mut Review, node: &El, movement: Option<&str>) -> Option<Self> {
        match node.name.as_str() {
            "w:ins" | "w:moveTo" if self.insert.is_none() => {
                Some(Self { insert: Some(review.revision_move(node, RevisionKind::Insert, movement)?), ..self })
            }
            "w:del" | "w:moveFrom" if self.delete.is_none() => {
                Some(Self { delete: Some(review.revision_move(node, RevisionKind::Delete, movement)?), ..self })
            }
            _ => None,
        }
    }

    pub(super) fn apply(self, props: &mut document::CharProps) {
        props.ins = self.insert;
        props.del = self.delete;
    }
}

pub(super) fn is_comment_rel(kind: &str) -> bool {
    matches!(kind, "comments" | "commentsExtended" | "commentsIds" | "commentsExtensible")
}

fn xml_part(pkg: &mut LazyPackage<'_>, rels: &Rels, kind: &str, max: u64) -> Option<Option<(String, Vec<u8>)>> {
    let mut matches = rels.all(kind);
    let Some(rel) = matches.next() else { return Some(None) };
    if rel.external || matches.next().is_some() {
        return None;
    }
    let path = pkg.canonical(&rel.target)?;
    let xml = pkg.read_limited(&path, max).ok()??;
    Some(Some((path, xml)))
}

pub(super) fn load_comments(
    pkg: &mut LazyPackage<'_>,
    main_rels: &Rels,
    doc: &mut Document,
    cache: &mut parts::Cache,
    remaining: &mut usize,
    review: &mut Review,
) -> Option<()> {
    let Some((path, xml)) = xml_part(pkg, main_rels, "comments", 4 << 20)? else {
        return (review.anchors.is_empty() && main_rels.list.iter().all(|r| !is_comment_rel(r.kind()))).then_some(());
    };
    if review.anchors.is_empty() && !pkg.has(&rels_path(&path)) && super::malformed_auxiliary(&xml) {
        cache.files.insert(normalize(&path));
        return Some(());
    }
    let local_rels = pkg.rels(&path).ok()?;
    if local_rels.list.iter().any(|rel| {
        !(super::chunks::relation(rel) || parts::external_hyperlink(rel) || rel.kind() == "image" || rel.kind() == "chart" && !rel.external)
    }) {
        return None;
    }
    let mut by_paragraph = HashMap::new();
    let ns = Canonical::new(parts::PREFIXES);
    let options = Options { doctype: Doctype::Reject, ..Options::canonical(&ns).strict() };
    let header = options
        .parse_children::<super::Unsupported>(&xml, 1, "w:comments", "w:comment", |comment| {
            add_comment(&comment, doc, &mut by_paragraph, remaining, (review, &local_rels), &mut |image, doc| {
                cache.in_story(&path, |cache| cache.objects(image, pkg, &local_rels, doc))
            })
            .ok_or(super::Unsupported)
        })
        .ok()?;
    if header.name != "w:comments" || !parts::document_attrs(&header) || header.elements().next().is_some() {
        return None;
    }
    super::chunks::mark_files(pkg, &local_rels, &mut cache.files);
    cache.files.insert(normalize(&path));
    cache.files.insert(normalize(&rels_path(&path)));

    let mut durable = HashMap::new();
    for (rel, root) in
        [("commentsExtended", "w15:commentsEx"), ("commentsIds", "w16cid:commentsIds"), ("commentsExtensible", "w16cex:commentsExtensible")]
    {
        let Some((path, xml)) = xml_part(pkg, main_rels, rel, 1 << 20)? else { continue };
        let tree = options.parse(&xml).ok()?;
        if tree.name != root || !parts::document_attrs(&tree) {
            return None;
        }
        let mut seen = HashSet::new();
        for node in tree.elements() {
            let id = match node.name.as_str() {
                "w15:commentEx" if rel == "commentsExtended" => {
                    formatting::leaf(node, &["w15:paraId", "w15:paraIdParent", "w15:done"])?;
                    let id = *by_paragraph.get(&hex_id(node.attr("w15:paraId")?)?)?;
                    let parent = formatting::optional(node.attr("w15:paraIdParent"), |hex| by_paragraph.get(&hex_id(hex)?).copied())?;
                    let record = doc.comments.get_mut(&id)?;
                    record.parent = parent;
                    record.resolved = node.attr("w15:done").map_or(Some(false), |value| super::toggle(Some(value)))?;
                    id
                }
                "w16cid:commentId" if rel == "commentsIds" => {
                    formatting::leaf(node, &["w16cid:paraId", "w16cid:durableId"])?;
                    let id = *by_paragraph.get(&hex_id(node.attr("w16cid:paraId")?)?)?;
                    let value = node.attr("w16cid:durableId")?;
                    if durable.insert(hex_id(value)?, id).is_some() {
                        return None;
                    }
                    doc.comments.get_mut(&id)?.durable_id = Some(value.to_owned());
                    id
                }
                "w16cex:commentExtensible" if rel == "commentsExtensible" => {
                    if node.attrs.iter().any(|(key, _)| !matches!(key.as_str(), "w16cex:durableId" | "w16cex:dateUtc")) {
                        return None;
                    }
                    if node.elements().next().is_some() {
                        let list = single_snapshot(node, "w16cex:extLst")?;
                        let ext = single_snapshot(list, "w16:ext")?;
                        let entity = single_snapshot(ext, "cei:commentEntityInfo")?;
                        if !list.attrs.is_empty() || ext.attrs.len() != 1 || ext.attr("w16:uri") != Some(crate::ENTITY_URI) {
                            return None;
                        }
                        formatting::leaf(entity, &["cei:entityType"])?;
                        let kind = entity.attr("cei:entityType")?.parse::<u8>().ok()?;
                        let key = hex_id(node.attr("w16cex:durableId")?)?;
                        doc.passthrough.insert(format!("{}{key:08X}", crate::ENTITY), std::sync::Arc::new(vec![kind]));
                    }
                    let id = *durable.get(&hex_id(node.attr("w16cex:durableId")?)?)?;
                    let date = node.attr("w16cex:dateUtc");
                    if date.is_some_and(|value| value.len() > 128) {
                        return None;
                    }
                    doc.comments.get_mut(&id)?.date_utc = date.map(str::to_owned);
                    id
                }
                _ => return None,
            };
            if !seen.insert(id) {
                return None;
            }
        }
        cache.files.insert(normalize(&path));
    }
    // A reply may have its own range, or refer to another reply. Check the
    // graph once, iteratively, so deep threads do not consume call stack.
    if review.anchors.iter().any(|id| !doc.comments.contains_key(id)) {
        return None;
    }
    let mut visited = HashMap::with_capacity(doc.comments.len());
    for &id in doc.comments.keys() {
        let mut cursor = Some(id);
        while let Some(current) = cursor {
            match visited.entry(current) {
                std::collections::hash_map::Entry::Occupied(old) if *old.get() == id => return None,
                std::collections::hash_map::Entry::Occupied(_) => break,
                std::collections::hash_map::Entry::Vacant(entry) => {
                    entry.insert(id);
                }
            }
            cursor = doc.comments.get(&current)?.parent;
        }
    }
    Some(())
}

fn hex_id(value: &str) -> Option<u32> {
    (value.len() == 8).then(|| u32::from_str_radix(value, 16).ok())?
}

fn add_comment(
    node: &El,
    doc: &mut Document,
    by_paragraph: &mut HashMap<u32, u32>,
    remaining: &mut usize,
    (review, rels): (&mut Review, &Rels),
    image: &mut impl FnMut(&El, &mut Document) -> Option<Vec<document::InlineObject>>,
) -> Option<()> {
    if doc.comments.len() >= 50_000
        || node.attrs.iter().any(|(key, value)| !matches!(key.as_str(), "w:id" | "w:author" | "w:initials" | "w:date") || value.len() > 4096)
    {
        return None;
    }
    let id = if let Some(id) = node.attr_u32("w:id") {
        id
    } else {
        // Reserve referenced numeric ids, even for ranges later in the story.
        node.attr("w:id")?;
        loop {
            let candidate = u32::MAX - review.next_comment;
            review.next_comment = review.next_comment.checked_add(1)?;
            if !review.anchors.contains(&candidate) && !doc.comments.contains_key(&candidate) {
                break candidate;
            }
        }
    };
    if doc.comments.contains_key(&id) {
        return None;
    }
    if let Some(last) = node.elements().last()
        && let Some(thread) = last.attr("w14:paraId")
        && by_paragraph.insert(hex_id(thread)?, id).is_some()
    {
        return None;
    }
    let blocks = notes::story_blocks(node, remaining, review, rels, |child| image(child, doc))?;
    let part = doc.try_add_part(PartKind::Comment, blocks).ok()?;
    doc.comments.insert(
        id,
        Comment {
            author: node.attr("w:author").unwrap_or_default().to_owned(),
            initials: node.attr("w:initials").unwrap_or_default().to_owned(),
            date: node.attr("w:date").unwrap_or_default().to_owned(),
            part,
            ..Default::default()
        },
    );
    Some(())
}

impl Review {
    pub(super) fn run_properties(&mut self, root: &El, mark: bool) -> Option<document::CharProps> {
        let mut marks = Change::default();
        let mut props = formatting::character_with(root, |node, props| {
            if node.name == "w:rPrChange" && props.fmt_change.is_none() {
                let rev = self.revision(node, RevisionKind::Format)?;
                let old = single_snapshot(node, "w:rPr")?;
                // The previous paragraph mark can have its own revision. Keep
                // those IDs separate from the live mark and stop at one snapshot.
                let mut prior = Change::default();
                let mut before = formatting::character_with(old, |extra, _| {
                    if extra.name == "w:rPrChange" {
                        return Some(());
                    }
                    if !mark || extra.elements().next().is_some() {
                        return None;
                    }
                    prior = prior.parse_move(self, extra, None)?;
                    Some(())
                })?;
                prior.apply(&mut before);
                props.fmt_change = document::props::PropChange::boxed(rev, before);
            } else if mark && node.elements().next().is_none() {
                let movement = self.mark_moves.name_for(node).map(str::to_owned);
                marks = marks.parse_move(self, node, movement.as_deref())?;
            } else {
                return None;
            }
            Some(())
        })?;
        marks.apply(&mut props);
        Some(props)
    }
}

pub(super) fn single_snapshot<'a>(node: &'a El, tag: &str) -> Option<&'a El> {
    let mut children = node.elements();
    let first = children.next()?;
    (first.name == tag && children.next().is_none()).then_some(first)
}
