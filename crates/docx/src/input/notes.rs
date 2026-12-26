//! Convert note IDs to document part IDs and retain each separator story.
use super::{El, InlineObject, chunks, formatting, inline, parts, review::Review, table};
use document::{Blocks, Document, NoteSeparators, Paragraph, PartKind, para::NoteKind, para_block};
use opc::{LazyPackage, Rels, normalize, rels_path};
use std::{collections::HashMap, sync::Arc};
use xml_tree::{Canonical, Doctype, Options};

pub(super) type References = HashMap<(NoteKind, u32), u32>;

pub(super) fn lookup(node: &El, notes: &References) -> Option<InlineObject> {
    formatting::leaf(node, &["w:id", "w:customMarkFollows"])?;
    let kind = match node.name.as_str() {
        "w:footnoteReference" => NoteKind::Footnote,
        "w:endnoteReference" => NoteKind::Endnote,
        _ => return None,
    };
    let id = *notes.get(&(kind, node.attr_u32("w:id")?))?;
    Some(InlineObject::NoteRef { kind, id, custom: String::new() })
}

pub(super) fn load(
    pkg: &mut LazyPackage<'_>,
    main: &Rels,
    doc: &mut Document,
    cache: &mut parts::Cache,
    remaining: &mut usize,
    review: &mut Review,
) -> Option<References> {
    let mut references = References::new();
    for (relation, root, record_name, part_kind, kind) in [
        ("footnotes", "w:footnotes", "w:footnote", PartKind::Footnote, NoteKind::Footnote),
        ("endnotes", "w:endnotes", "w:endnote", PartKind::Endnote, NoteKind::Endnote),
    ] {
        let mut matching = main.list.iter().filter(|rel| rel.kind() == relation);
        let Some(rel) = matching.next() else { continue };
        if matching.next().is_some() || rel.external {
            return None;
        }
        let part = pkg.canonical(&rel.target)?;
        let xml = pkg.read_limited(&part, 4 << 20).ok()??;
        let rels = pkg.rels(&part).ok()?;
        if rels.list.iter().any(|rel| !parts::external_hyperlink(rel) && !chunks::relation(rel) && !matches!(rel.kind(), "image")) {
            return None;
        }
        let part_name: Arc<str> = Arc::from(part.as_str());
        let mut record_count = 0;
        let mut separators = NoteSeparators::default();
        let ns = Canonical::new(parts::PREFIXES);
        let mut options = Options::canonical(&ns).strict();
        options.doctype = Doctype::Reject;
        let tree = options
            .parse_children::<super::Unsupported>(&xml, 1, root, record_name, |note| {
                record_count += 1;
                if record_count > 4096 {
                    return Err(super::Unsupported);
                }
                read_note(&note, (part_kind, kind, &part_name), doc, &mut references, &mut separators, remaining, (review, &rels, pkg, cache))
                    .ok_or(super::Unsupported)?;
                Ok(())
            })
            .ok()?;
        if tree.name != root || !parts::document_attrs(&tree) || tree.elements().next().is_some() {
            return None;
        }
        match kind {
            NoteKind::Footnote => doc.footnote_separators = separators,
            NoteKind::Endnote => doc.endnote_separators = separators,
        }
        chunks::mark_files(pkg, &rels, &mut cache.files);
        cache.files.insert(normalize(&rels_path(&part)));
        cache.files.insert(normalize(&part));
    }
    Some(references)
}

fn read_note(
    note: &El,
    (part_kind, kind, part_name): (PartKind, NoteKind, &Arc<str>),
    doc: &mut Document,
    references: &mut References,
    separators: &mut NoteSeparators,
    remaining: &mut usize,
    (review, rels, pkg, cache): (&mut Review, &Rels, &mut LazyPackage<'_>, &mut parts::Cache),
) -> Option<()> {
    if note.attrs.iter().any(|(k, _)| !matches!(k.as_str(), "w:id" | "w:type")) {
        return None;
    }
    let mark = match kind {
        NoteKind::Footnote => "w:footnoteRef",
        NoteKind::Endnote => "w:endnoteRef",
    };
    let note_type = note.attr("w:type").unwrap_or("normal");
    if note_type == "normal" {
        let source_id = note.attr_u32("w:id")?;
        if references.contains_key(&(kind, source_id)) {
            return None;
        }
        let id = doc.try_add_part(part_kind, Vec::new()).ok()?;
        let blocks = story_blocks(note, remaining, review, rels, |node| {
            if matches!(node.name.as_str(), "w:drawing" | "w:pict" | "mc:AlternateContent") {
                return cache.objects(node, pkg, rels, doc);
            }
            if node.name != mark {
                return matches!(node.name.as_str(), "w:footnoteRef" | "w:endnoteRef").then(Vec::new);
            }
            formatting::leaf(node, &[])?;
            Some(vec![InlineObject::NoteRef { kind, id, custom: String::new() }])
        })?;
        doc.parts.get_mut(&id)?.blocks = blocks;
        references.insert((kind, source_id), id);
        doc.missing_pictures.part_names.insert(id, Arc::clone(part_name));
    } else {
        let target = match note_type {
            "separator" => &mut separators.separator,
            "continuationSeparator" => &mut separators.continuation_separator,
            "continuationNotice" => &mut separators.continuation_notice,
            _ => return None,
        };
        if target.is_some() {
            return None;
        }
        *target = Some(story_blocks(note, remaining, review, rels, |node| {
            if matches!(node.name.as_str(), "w:drawing" | "w:pict" | "mc:AlternateContent") {
                return cache.objects(node, pkg, rels, doc);
            }
            let continuation = match node.name.as_str() {
                "w:separator" => false,
                "w:continuationSeparator" => true,
                _ => return None,
            };
            formatting::leaf(node, &[])?;
            Some(vec![InlineObject::note_separator(continuation)])
        })?);
    }
    Some(())
}

pub(super) fn story_blocks(
    note: &El,
    remaining: &mut usize,
    review: &mut Review,
    rels: &Rels,
    mut special: impl FnMut(&El) -> Option<Vec<InlineObject>>,
) -> Option<Blocks> {
    let mut story = inline::Story::default();
    let mut paragraph = |node: &El, review: &mut Review| story.paragraph(node, &mut special, review, rels);
    let mut blocks = Vec::new();
    for node in note.elements() {
        match node.name.as_str() {
            "w:altChunk" => {
                *remaining = remaining.checked_sub(1)?;
                blocks.extend(chunks::stage(node, rels));
            }
            "w:bookmarkStart" | "w:bookmarkEnd" | "w:permStart" | "w:permEnd" => {
                *remaining = remaining.checked_sub(1)?;
                blocks.push(chunks::boundary(paragraph(&super::range_wrapper(node.clone()), review)?));
            }
            "w:p" => {
                *remaining = remaining.checked_sub(1)?;
                blocks.push(para_block(paragraph(node, review)?));
            }
            "w:tbl" => blocks.push(table::decode(node, remaining, 0, review, &mut paragraph)?),
            "w:sdt" | "w:customXml" => {
                let mut wrapper = node.clone();
                super::table_markup::expand(&mut wrapper, 0)?;
                let mut decoder = super::BlockReader {
                    blocks: std::mem::take(&mut blocks),
                    sections: Vec::new(),
                    allow_sections: false,
                    cap_at: None,
                    remaining,
                    review,
                    paragraph: &mut paragraph,
                };
                decoder.block(&mut wrapper, 0)?;
                blocks = decoder.blocks;
            }
            _ => return None,
        }
    }
    if !story.finished() {
        return None;
    }
    if blocks.last().is_none_or(|last| last.as_table().is_some()) {
        blocks.push(para_block(Paragraph::new()));
    }
    Some(blocks)
}
