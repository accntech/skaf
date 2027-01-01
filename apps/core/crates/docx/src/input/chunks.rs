//! Import alternate content only after the enclosing package has passed validation.
use super::El;
use crate::{AltChunk, ContentOptions};
use document::{Block, Blocks, Document, InlineObject, Paragraph, para::OBJ, para_block};
use opc::{ContentTypes, LazyPackage, Rel, Rels, normalize};
use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
};

const CHUNK: &str = "skaf:docx-alternate-part";
const BOUNDARY: &str = "skaf:docx-story-boundary";
const MAX_DEPTH: usize = 4;
const MAX_CHUNK_BYTES: u64 = 16 << 20;
const MAX_EXPANDED_BYTES: usize = 64 << 20;

pub(super) struct Budget {
    left: usize,
    pub(super) xml_left: u64,
    expanded_left: usize,
}

impl Default for Budget {
    fn default() -> Self {
        Self { left: 256, xml_left: 64 << 20, expanded_left: MAX_EXPANDED_BYTES }
    }
}

pub(super) fn relation(rel: &Rel) -> bool {
    matches!(
        rel.ty.as_str(),
        "http://schemas.openxmlformats.org/officeDocument/2006/relationships/aFChunk"
            | "http://purl.oclc.org/ooxml/officeDocument/relationships/aFChunk"
    )
}

pub(super) fn mark_files(pkg: &LazyPackage<'_>, rels: &Rels, files: &mut HashSet<String>) {
    for link in rels.list.iter().filter(|rel| relation(rel) && !rel.external) {
        if let Some(path) = pkg.canonical(&link.target) {
            files.insert(normalize(&path));
        }
    }
}

/// The marker never leaves the native decoder. Keep only the target and format
/// preference so the XML tree can be released before any importer runs.
pub(super) fn stage(node: &El, rels: &Rels) -> Option<Arc<Block>> {
    let link = rels.by_id(node.attr("r:id")?)?;
    if !relation(link) || link.external || link.target.len() > 2048 {
        return None;
    }
    let preference = match node.child("w:altChunkPr").and_then(|properties| properties.child("w:matchSrc")) {
        Some(flag) => super::formatting::flag(flag)?,
        None => false,
    };
    let mut p = Paragraph::new();
    p.push_object(
        InlineObject::Opaque { format: CHUNK.into(), xml: link.target.clone(), text: if preference { "1".into() } else { String::new() } },
        &Default::default(),
    );
    Some(para_block(p))
}

pub(super) fn boundary(mut p: Paragraph) -> Arc<Block> {
    p.push_object(InlineObject::Opaque { format: BOUNDARY.into(), xml: String::new(), text: String::new() }, &Default::default());
    para_block(p)
}

enum Marker<'a> {
    Chunk { path: &'a str, keep_style: bool },
    Boundary(&'a [InlineObject]),
}

fn marker(block: &Block) -> Option<Marker<'_>> {
    let p = block.as_para()?;
    match p.objects.as_slice() {
        [InlineObject::Opaque { format, xml, text }] if format == CHUNK => Some(Marker::Chunk { path: xml, keep_style: text == "1" }),
        [ranges @ .., InlineObject::Opaque { format, .. }] if format == BOUNDARY => Some(Marker::Boundary(ranges)),
        _ => None,
    }
}

struct Imports<'a, 'b, 'c> {
    options: &'a ContentOptions<'b>,
    depth: usize,
    budget: &'a mut Budget,
    pkg: &'a mut LazyPackage<'c>,
    types: Option<&'a ContentTypes>,
    resources: HashMap<String, Vec<u8>>,
    perms: u32,
}

impl Imports<'_, '_, '_> {
    fn read(&mut self, doc: &mut Document, target: &str, keep_style: bool) -> Option<Blocks> {
        if self.depth == MAX_DEPTH || self.budget.left == 0 {
            return None;
        }
        self.budget.left -= 1;
        let path = self.pkg.canonical(target)?;
        let content_type = self.types.and_then(|types| types.of(&path)).unwrap_or("");
        let word = path.rsplit_once('.').is_some_and(|(_, ext)| ["docx", "docm", "dotx", "dotm"].iter().any(|word| ext.eq_ignore_ascii_case(word)))
            || [crate::Flavor::Document, crate::Flavor::MacroDocument, crate::Flavor::Template, crate::Flavor::MacroTemplate]
                .iter()
                .any(|kind| kind.main_content_type() == content_type)
            || content_type == "application/vnd.openxmlformats-officedocument.wordprocessingml.document";
        if !word && self.options.chunks.is_none() {
            return None;
        }
        if !self.resources.contains_key(&path) {
            let before = self.pkg.spent();
            let bytes = self.pkg.read_optional_limited(&path, MAX_CHUNK_BYTES.min(self.budget.xml_left)).ok().flatten();
            self.budget.xml_left = self.budget.xml_left.saturating_sub(self.pkg.spent() - before);
            self.resources.insert(path.clone(), bytes.unwrap_or_default());
        }
        let bytes = self.resources.get(&path)?.as_slice();
        if bytes.is_empty() {
            return None;
        }
        let mut child = if word {
            super::read_document(bytes, self.options, self.depth + 1, self.budget)?
        } else {
            self.options.chunks?(&AltChunk { part: &path, content_type, bytes })?
        };
        let cost = measure(&child, self.budget.expanded_left)?;
        self.budget.expanded_left -= cost;
        let diagnostics = &mut child.missing_pictures;
        let unlisted = diagnostics.total.saturating_sub(diagnostics.list.len() as u64);
        doc.missing_pictures.add_unlisted(&path, unlisted);
        doc.missing_pictures.truncated |= diagnostics.truncated;
        for mut picture in diagnostics.list.drain(..) {
            picture.qualify_story(&path);
            doc.missing_pictures.push(picture);
        }
        Some(doc.adopt_blocks(child, keep_style, &mut self.perms).into_iter().map(Arc::new).collect())
    }

    fn story(&mut self, doc: &mut Document, original: Blocks) -> Blocks {
        if !original.iter().any(|b| marker(b).is_some()) {
            return original;
        }
        let mut blocks: Blocks = Vec::with_capacity(original.len());
        let mut anchors = BoundaryRoute::Clear;
        for block in original {
            match marker(&block) {
                Some(Marker::Boundary(ranges)) => {
                    for range in ranges {
                        anchors.route(range, &mut blocks);
                    }
                }
                Some(Marker::Chunk { path, keep_style }) => {
                    if let Some(mut imported) = self.read(doc, path, keep_style) {
                        if let Some(first) = imported.first_mut() {
                            anchors.enter(first);
                        }
                        blocks.append(&mut imported);
                    }
                }
                None => {
                    let mut block = block;
                    anchors.enter(&mut block);
                    blocks.push(block);
                }
            }
        }
        anchors.finish(&mut blocks);
        if blocks.last().is_none_or(|b| b.as_table().is_some()) {
            blocks.push(para_block(Paragraph::new()));
        }
        blocks
    }
}

enum BoundaryRoute {
    Clear,
    WaitingForBlock(Vec<InlineObject>),
}

impl BoundaryRoute {
    fn route(&mut self, range: &InlineObject, blocks: &mut Blocks) {
        match self {
            Self::WaitingForBlock(pending) => pending.push(range.clone()),
            Self::Clear => {
                if matches!(range, InlineObject::BookmarkEnd { .. } | InlineObject::PermEnd { .. })
                    && let Some(previous) = blocks.last_mut().and_then(|block| edge_paragraph(block, true))
                {
                    previous.push_object(range.clone(), &Default::default());
                } else {
                    *self = Self::WaitingForBlock(vec![range.clone()]);
                }
            }
        }
    }

    fn enter(&mut self, block: &mut Arc<Block>) {
        if let Self::WaitingForBlock(pending) = self {
            insert_boundary(block, pending);
            if pending.is_empty() {
                *self = Self::Clear;
            }
        }
    }

    fn finish(self, blocks: &mut Blocks) {
        if let Self::WaitingForBlock(pending) = self {
            let mut last = Paragraph::new();
            let p = blocks.last_mut().and_then(|block| edge_paragraph(block, true)).unwrap_or(&mut last);
            for range in pending {
                p.push_object(range, &Default::default());
            }
            if !last.objects.is_empty() {
                blocks.push(para_block(last));
            }
        }
    }
}

pub(super) fn expand(
    doc: &mut Document,
    types: Option<&ContentTypes>,
    pkg: &mut LazyPackage<'_>,
    options: &ContentOptions<'_>,
    depth: usize,
    budget: &mut Budget,
    perms: u32,
) {
    let mut importer = Imports { options, depth, budget, pkg, types, resources: HashMap::new(), perms };
    let body = std::mem::take(&mut doc.body);
    doc.body = importer.story(doc, body);

    // Only visit the original part IDs. Nested Word chunks have already
    // expanded their own stories before adoption.
    let stories: Vec<_> = doc.parts.iter().filter(|(_, part)| part.blocks.iter().any(|b| marker(b).is_some())).map(|(&id, _)| id).collect();
    for id in stories {
        let Some(part) = doc.parts.get_mut(&id) else { continue };
        let blocks = std::mem::take(&mut part.blocks);
        let blocks = importer.story(doc, blocks);
        if let Some(part) = doc.parts.get_mut(&id) {
            part.blocks = blocks;
        }
    }
}

pub(super) fn insert_boundary(block: &mut Arc<Block>, pending: &mut Vec<InlineObject>) {
    if !pending.is_empty()
        && let Some(p) = edge_paragraph(block, false)
    {
        // Build the prefix once so a chain of markers moves the text and runs
        // only once.
        let mut prefix = Paragraph::new();
        for range in pending.drain(..) {
            prefix.push_object(range, &Default::default());
        }
        let mut suffix = std::mem::take(p);
        std::mem::swap(&mut prefix.props, &mut suffix.props);
        std::mem::swap(&mut prefix.mark, &mut suffix.mark);
        prefix.append(suffix);
        *p = prefix;
    }
}

pub(super) fn edge_paragraph(mut block: &mut Arc<Block>, last: bool) -> Option<&mut Paragraph> {
    for _ in 0..=document::table::MAX_TABLE_DEPTH {
        match Arc::make_mut(block) {
            Block::Text(p) => return Some(p),
            Block::Grid(t) => {
                let row = if last { t.rows.last_mut()? } else { t.rows.first_mut()? };
                let cell = if last { row.cells.last_mut()? } else { row.cells.first_mut()? };
                block = if last { cell.blocks.last_mut()? } else { cell.blocks.first_mut()? };
            }
        }
    }
    None
}

// Charge clones and style adoption by the decoded content, including media.
// Using a running limit also bounds repeated expansion of a highly compressed part.
fn measure(doc: &Document, mut left: usize) -> Option<usize> {
    let start = left;
    for bytes in doc.media.values() {
        left = left.checked_sub(bytes.len())?;
    }
    let mut visit: Vec<_> = std::iter::once(&doc.body).chain(doc.parts.values().map(|part| &part.blocks)).map(|b| (b.as_slice(), 0)).collect();
    while let Some((blocks, depth)) = visit.pop() {
        left = left.checked_sub(blocks.len().checked_mul(128)?)?;
        for block in blocks {
            match block.as_ref() {
                Block::Text(p) => {
                    left = left.checked_sub(p.text.len())?;
                    left = left.checked_sub(p.runs.len().checked_mul(128)?)?;
                    left = left.checked_sub(p.objects.len().checked_mul(128)?)?;
                    if p.text.matches(OBJ).count() != p.objects.len() {
                        return None;
                    }
                }
                Block::Grid(t) if depth < document::table::MAX_TABLE_DEPTH => {
                    for cell in t.rows.iter().flat_map(|row| &row.cells) {
                        left = left.checked_sub(128)?;
                        visit.push((cell.blocks.as_slice(), depth + 1));
                    }
                }
                Block::Grid(_) => return None,
            }
        }
    }
    Some(start - left)
}
