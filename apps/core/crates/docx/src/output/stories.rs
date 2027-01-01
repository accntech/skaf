use super::*;
use document::{PartKind, para::NoteKind};

pub(super) const NAMESPACES: &[(&str, &str)] =
    &[("xmlns:w", WORD), ("xmlns:m", MATH), ("xmlns:r", RELS), ("xmlns:a", DRAWING), ("xmlns:pic", PICTURE), ("xmlns:wp", PLACEMENT)];

// Headers and footers have independent package name sequences. Missing slots
// can share a generated part across sections without mutating the editor model.
pub(super) struct Headers {
    numbers: BTreeMap<u32, usize>,
    count: usize,
    synthetic: Vec<usize>,
    filled: [bool; 3],
}

impl Headers {
    pub(super) fn new(doc: &Document) -> Self {
        let (mut count, mut footer) = (0, 0);
        let mut numbers = BTreeMap::new();
        for (&id, part) in &doc.parts {
            let counter = match part.kind {
                PartKind::Header => &mut count,
                PartKind::Footer => &mut footer,
                _ => continue,
            };
            *counter += 1;
            numbers.insert(id, *counter);
        }
        Self { numbers, count, synthetic: vec![], filled: [false; 3] }
    }
}

pub(super) struct StoryPart {
    pub name: String,
    pub mime: &'static str,
    pub text: Vec<u8>,
    pub rels: RelsOut,
}

pub(super) fn supported(document: &Document) -> bool {
    if document.comments.len() > review::MAX_COMMENTS || document.parts.len() > MAX_PARTS + review::MAX_COMMENTS {
        return false;
    }
    let mut ordinary = 0;
    let mut comments = 0;
    for part in document.parts.values() {
        match part.kind {
            PartKind::Comment if part.body.is_default() => comments += 1,
            PartKind::TextBox => ordinary += 1,
            PartKind::Header | PartKind::Footer | PartKind::Footnote | PartKind::Endnote if part.body.is_default() => ordinary += 1,
            _ => return false,
        }
    }
    ordinary <= MAX_PARTS && comments <= review::MAX_COMMENTS
}

pub(super) fn emit<'a>(render: &mut Body<'a>, document: &'a Document) -> Option<Vec<StoryPart>> {
    let mut files = Vec::new();
    let mut primary = std::mem::take(&mut render.links);
    for (&id, part) in &document.parts {
        let (parent, suffix, mime) = match part.kind {
            PartKind::Header => ("w:hdr", "header", "application/vnd.openxmlformats-officedocument.wordprocessingml.header+xml"),
            PartKind::Footer => ("w:ftr", "footer", "application/vnd.openxmlformats-officedocument.wordprocessingml.footer+xml"),
            _ => continue,
        };
        let mut xml = Xml::document();
        xml.tag(parent).attrs(NAMESPACES).attrs(controls::NAMESPACES).open();
        let number = *render.headers.numbers.get(&id)?;
        if part.kind == PartKind::Header && crate::watermark::visible(document).is_some() {
            render.pending_mark = Some(number);
        }
        if !render.blocks(&mut xml, &part.blocks, 1) {
            return None;
        }
        if let Some(index) = render.pending_mark.take() {
            xml.open("w:p", &[]);
            crate::watermark::write(&mut xml, document, index);
            xml.close();
        } else {
            finish_blocks(&mut xml, &part.blocks);
        }
        xml.close();
        let target = format!("{suffix}{number}.xml");
        primary.add(suffix, &target, false);
        files.push(StoryPart { name: format!("word/{target}"), mime, text: xml.into_bytes(), rels: std::mem::take(&mut render.links) });
    }

    for &number in &render.headers.synthetic {
        let mut xml = Xml::document();
        xml.open("w:hdr", NAMESPACES);
        xml.open("w:p", &[]);
        crate::watermark::write(&mut xml, document, number);
        xml.close();
        xml.close();
        files.push(StoryPart {
            name: format!("word/header{number}.xml"),
            mime: "application/vnd.openxmlformats-officedocument.wordprocessingml.header+xml",
            text: xml.into_bytes(),
            rels: RelsOut::default(),
        });
    }
    for (kind, note_kind) in [(PartKind::Footnote, NoteKind::Footnote), (PartKind::Endnote, NoteKind::Endnote)] {
        let (root, record, name, relationship, mime) = if kind == PartKind::Footnote {
            (
                "w:footnotes",
                "w:footnote",
                "word/footnotes.xml",
                "footnotes",
                "application/vnd.openxmlformats-officedocument.wordprocessingml.footnotes+xml",
            )
        } else {
            (
                "w:endnotes",
                "w:endnote",
                "word/endnotes.xml",
                "endnotes",
                "application/vnd.openxmlformats-officedocument.wordprocessingml.endnotes+xml",
            )
        };
        let notes: Vec<_> = document.parts.iter().filter(|(_, part)| part.kind == kind).collect();
        let separators = if kind == PartKind::Footnote { &document.footnote_separators } else { &document.endnote_separators };
        if notes.is_empty() && separators.is_empty() {
            continue;
        }
        let mut xml = Xml::document();
        xml.tag(root).attrs(NAMESPACES).attrs(controls::NAMESPACES).open();
        for (id, note, blocks) in [
            (-1_i32, "separator", &separators.separator),
            (0, "continuationSeparator", &separators.continuation_separator),
            (1, "continuationNotice", &separators.continuation_notice),
        ] {
            if id == 1 && blocks.is_none() {
                continue;
            }
            xml.tag(record).attr("w:type", note).attr("w:id", id).open();
            if let Some(blocks) = blocks {
                if !render.blocks(&mut xml, blocks, 1) {
                    return None;
                }
                finish_blocks(&mut xml, blocks);
                xml.close();
                continue;
            }
            xml.open("w:p", &[]);
            xml.open("w:r", &[]);
            xml.empty(if id == -1 { "w:separator" } else { "w:continuationSeparator" }, &[]);
            xml.close();
            xml.close();
            xml.close();
        }
        for (&id, part) in notes {
            xml.tag(record).attr("w:id", note_id(document, note_kind, id)?).open();
            if !part.blocks.first().is_some_and(|block| block.as_para().is_some()) {
                return None;
            }
            // Unreferenced notes are retained as-is. They have no number.
            let mark = if render.referenced_notes.get(&id).is_some_and(|s| s.is_empty()) { super::NoteMark::Pending } else { super::NoteMark::Body };
            render.note = Some(super::NoteExport { kind: note_kind, id, mark });
            if !render.blocks(&mut xml, &part.blocks, 1) {
                return None;
            }
            render.note = None;
            finish_blocks(&mut xml, &part.blocks);
            xml.close();
        }
        xml.close();
        primary.add(relationship, name.strip_prefix("word/")?, false);
        files.push(StoryPart { name: name.into(), mime, text: xml.into_bytes(), rels: std::mem::take(&mut render.links) });
    }
    render.links = primary;
    Some(files)
}

pub(super) fn header_links<'a>(section: &SectionProps, render: &mut Body<'a>) -> Option<Vec<(&'static str, &'static str, String)>> {
    let mut result = Vec::new();
    for (refs, kind, tag, suffix) in
        [(section.headers, PartKind::Header, "w:headerReference", "header"), (section.footers, PartKind::Footer, "w:footerReference", "footer")]
    {
        let slots = [
            ("default", refs.default, true),
            ("first", refs.first, section.title_page),
            ("even", refs.even, render.document.settings.even_odd_headers),
        ];
        for (idx, (reference, id, visible)) in slots.into_iter().enumerate() {
            let number = if let Some(id) = id {
                if render.document.parts.get(&id)?.kind != kind {
                    return None;
                }
                *render.headers.numbers.get(&id)?
            } else if kind == PartKind::Header && !render.headers.filled[idx] && visible && crate::watermark::visible(render.document).is_some() {
                render.headers.count += 1;
                render.headers.synthetic.push(render.headers.count);
                render.headers.count
            } else {
                continue;
            };
            if kind == PartKind::Header {
                render.headers.filled[idx] = true;
            }
            let link = render.links.add(suffix, &format!("{suffix}{number}.xml"), false);
            result.push((tag, reference, link));
        }
    }
    Some(result)
}

fn finish_blocks(xml: &mut Xml, blocks: &document::Blocks) {
    if !blocks.last().is_some_and(|block| block.as_para().is_some()) {
        xml.empty("w:p", &[]);
    }
}

pub(super) fn note_id(doc: &Document, kind: NoteKind, id: u32) -> Option<u32> {
    // The continuation notice, when present, occupies id 1.
    let separators = match kind {
        NoteKind::Footnote => &doc.footnote_separators,
        NoteKind::Endnote => &doc.endnote_separators,
    };
    let number = id.checked_add(u32::from(separators.continuation_notice.is_some()))?;
    (id != 0 && number <= i32::MAX as u32).then_some(number)
}
pub(super) fn mark(xml: &mut Xml, automatic: &str, custom: &str) {
    if custom.is_empty() {
        xml.empty(automatic, &[]);
    } else {
        xml.tag("w:t").attr("xml:space", "preserve").text(custom);
    }
}
