//! WordprocessingML writer for documents within the supported record set.
//! Reject unsupported records before returning any bytes, so the caller can
//! hand the document to a writer that preserves its remaining features.

use crate::{DocxError, Flavor};
use document::{
    Block, CharProps, Document, InlineObject, Paragraph, SectionProps, StyleKind, Table, TextColor,
    para::{COLUMN_BREAK, LINE_BREAK, OBJ, PAGE_BREAK},
    section::SectionStart,
};
use opc::{PackageOut, RelsOut};
use std::collections::{BTreeMap, HashSet};
use xml_tree::Writer as Xml;

pub(crate) mod bibliography;
mod controls;
mod direction;
mod drawing;
mod enclosure;
mod formatting;
pub(crate) mod glossary;
mod layout;
pub(crate) mod numbering;
mod retained;
mod review;
mod stories;
mod theme;

const WORD: &str = "http://schemas.openxmlformats.org/wordprocessingml/2006/main";
const MATH: &str = "http://schemas.openxmlformats.org/officeDocument/2006/math";
const RELS: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
const PICTURE: &str = "http://schemas.openxmlformats.org/drawingml/2006/picture";
const DRAWING: &str = "http://schemas.openxmlformats.org/drawingml/2006/main";
const PLACEMENT: &str = "http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing";
const CORE: &str = "http://schemas.openxmlformats.org/package/2006/metadata/core-properties";
pub(super) const MAX_BLOCK_DEPTH: usize = 24;
const MAX_PARTS: usize = 4096;

type Result<T> = std::result::Result<T, DocxError>;

/// Return a new package only when all records have a local rendering path.
pub(crate) fn write_as(document: &Document, flavor: Flavor) -> Result<Option<Vec<u8>>> {
    generate(document, flavor, document::APPLICATION_NAME)
}

pub(super) fn generate(document: &Document, flavor: Flavor, producer: &str) -> Result<Option<Vec<u8>>> {
    if document.kept.get().is_some() || !stories::supported(document) || document.media.len() > MAX_PARTS {
        return Ok(None);
    }

    let Some(mut retained) = retained::Inventory::parse(document) else {
        return Ok(None);
    };
    let mut settings_links = RelsOut::default();
    let Some(settings) = layout::settings(document, &mut settings_links) else {
        return Ok(None);
    };
    let Some(numbering) = numbering::numbering(document) else {
        return Ok(None);
    };
    let mut xml = Xml::document();
    let mut document_tag = xml.tag("w:document").attrs(stories::NAMESPACES);
    let note_columns = document.last_section.footnote_columns.is_some()
        || document.body.iter().any(|b| b.as_para().and_then(|p| p.section.as_ref()).is_some_and(|s| s.footnote_columns.is_some()));
    let contains_controls = controls::present(&document.body, 0);
    if note_columns {
        if contains_controls {
            document_tag = document_tag.attrs(&controls::NAMESPACES[3..5]);
        }
        document_tag
            .attrs(&controls::NAMESPACES[..3])
            .attr("xmlns:wp14", "http://schemas.microsoft.com/office/word/2010/wordprocessingDrawing")
            .attr("xmlns:w16du", "http://schemas.microsoft.com/office/word/2023/wordml/word16du")
            .attr("mc:Ignorable", if contains_controls { "w14 w15 wp14 w16du w16sdtfl w16sdtdh" } else { "w14 w15 wp14 w16du" })
            .open();
    } else if contains_controls {
        document_tag.attrs(controls::NAMESPACES).open();
    } else {
        if document.passthrough.keys().any(|key| crate::ink::key(key) || crate::linked_chart::key(key)) {
            document_tag = document_tag.attr("xmlns:mc", "http://schemas.openxmlformats.org/markup-compatibility/2006");
        }
        document_tag.open();
    }
    let mut render = Body::new(document);
    render.linked.index = std::mem::take(&mut retained.charts);
    if let Some(picture) = &document.settings.page_picture {
        let Some(id) = drawing::ink::image_id(&mut render, &picture.image.media) else { return Ok(None) };
        if !matches!(picture.fill_type.as_str(), "tile" | "frame") {
            return Ok(None);
        }
        let color = document.settings.page_color.map(|c| c.hex()).unwrap_or_else(|| "auto".into());
        xml.open("w:background", &[("w:color", &color)]);
        xml.open(
            "v:background",
            &[
                ("xmlns:v", "urn:schemas-microsoft-com:vml"),
                ("xmlns:o", "urn:schemas-microsoft-com:office:office"),
                ("id", "_x0000_s1025"),
                ("o:bwmode", "white"),
            ],
        );
        xml.empty("v:fill", &[("type", &picture.fill_type), ("r:id", &id), ("o:title", &picture.image.title)]);
        xml.close();
        xml.close();
    } else if let Some(bg) = document.settings.page_color {
        xml.tag("w:background").attr("w:color", bg.hex()).empty();
    }
    xml.open("w:body", &[]);
    let toc_body = crate::input::toc::use_entry_ranges(&document.body);

    if !render.blocks(&mut xml, toc_body.as_deref().unwrap_or(&document.body), 0)
        || !render.section(&mut xml, &document.last_section)
        || !render.bookmarks.is_empty()
    {
        return render.unsupported();
    }
    xml.close();
    xml.close();
    let Some(story_parts) = stories::emit(&mut render, document) else {
        return render.unsupported();
    };
    let mut package = PackageOut::default();
    if !glossary::attach(document, &mut render, &mut package)
        || review::comments(&mut render, &mut package).is_none()
        || render.fields.depth() != 0
        || render.ranges.values().any(|&open| open)
    {
        return render.unsupported();
    }
    let Some(styles) = layout::styles(&mut render) else {
        return render.unsupported();
    };
    package.xml_part("word/document.xml", flavor.main_content_type(), xml.into_bytes());
    package.rels("word/settings.xml", &settings_links);
    crate::mail_merge::write_recipients(document, &mut package);
    package.xml_part("word/settings.xml", "application/vnd.openxmlformats-officedocument.wordprocessingml.settings+xml", settings);
    package.xml_part("word/styles.xml", "application/vnd.openxmlformats-officedocument.wordprocessingml.styles+xml", styles);
    package.xml_part("docProps/core.xml", "application/vnd.openxmlformats-package.core-properties+xml", core(document));
    let app = if let Some(records) = document.passthrough.get(document::interop::APP_KEPT) {
        let Some(merged) = retained::application(records, document.settings.remove_personal_info, producer) else {
            return Ok(None);
        };
        merged
    } else {
        application(producer)
    };
    package.xml_part("docProps/app.xml", "application/vnd.openxmlformats-officedocument.extended-properties+xml", app);
    if let Some(numbering) = numbering {
        let mut links = RelsOut::default();
        for media in document.numbering.bullets.values().filter_map(|b| b.media.as_deref()) {
            if !drawing::register_image(&mut render, media) {
                return Ok(None);
            }
            let Some(path) = render.images.get(media) else {
                return Ok(None);
            };
            links.add("image", path, false);
        }
        if !links.items.is_empty() {
            package.rels("word/numbering.xml", &links);
        }
        package.xml_part("word/numbering.xml", "application/vnd.openxmlformats-officedocument.wordprocessingml.numbering+xml", numbering);
        render.links.add("numbering", "numbering.xml", false);
    }
    if let Some(state) = document.fit_state.as_ref() {
        crate::fit::write(&mut package, &mut render.links, state)?;
    }
    if theme::attach(document, &mut package, &mut render.links, contains_controls).is_none()
        || bibliography::attach(document, &mut package, &mut render.links).is_none()
    {
        return Ok(None);
    }
    render.linked.emit(&mut package);
    std::mem::take(&mut render.drawing_state.diagrams).emit(&mut package);
    let mut chart_budget = 64usize << 20;
    for (i, spec) in &render.charts {
        let part = crate::chart_output::package_part(spec);
        chart_budget = chart_budget.checked_sub(part.len()).ok_or_else(|| DocxError::Limit("Chart XML exceeds 64 MiB".into()))?;
        package.xml_part(&format!("word/charts/chart{}.xml", i), "application/vnd.openxmlformats-officedocument.drawingml.chart+xml", part);
    }

    for part in story_parts {
        package.rels(&part.name, &part.rels);
        package.xml_part(&part.name, part.mime, part.text);
    }
    for (index, data) in render.inks.iter().enumerate() {
        package.typed_shared(&format!("word/ink/ink{}.xml", index + 1), crate::ink::MIME, (*data).clone());
    }
    for (&key, &index) in &render.oles {
        let Some(data) = document.passthrough.get(key) else { return Ok(None) };
        let Some((_, ext, mime)) = crate::input::parts::ole::descriptor(key) else { return Ok(None) };
        package.typed_shared(&format!("word/embeddings/skafObject{index}.{ext}"), mime, data.clone());
    }
    for (key, name) in render.images {
        let Some(bytes) = document.media.get(key) else {
            return Ok(None);
        };
        let Some(mime) = image_type(name.rsplit('.').next().unwrap_or_default()) else {
            return Ok(None);
        };
        package.binary_shared(&format!("word/{name}"), mime, bytes.clone());
    }
    let mut root = RelsOut::default();
    root.add("officeDocument", "word/document.xml", false);
    root.add("http://schemas.openxmlformats.org/package/2006/relationships/metadata/core-properties", "docProps/core.xml", false);
    root.add("extended-properties", "docProps/app.xml", false);
    if !document.custom_props.is_empty() {
        let Some(properties) = custom_properties(document) else {
            return Ok(None);
        };
        package.xml_part("docProps/custom.xml", "application/vnd.openxmlformats-officedocument.custom-properties+xml", properties);
        root.add("custom-properties", "docProps/custom.xml", false);
    }
    retained.emit(document, flavor, &mut package, &mut render.links, &mut root);
    if producer != document::APPLICATION_NAME
        || contains_controls
        || !document.parts.is_empty()
        || !document.numbering.nums.is_empty()
        || !document.settings.roman_fonts.is_empty()
    {
        controls::attach_fonts(document, &mut package, &mut render.links);
    }
    package.rels("word/document.xml", &render.links);
    package.rels("", &root);
    let order = if contains_controls { controls::PACKAGE_ORDER } else { &[] };
    package.finish_with_order(order).map(Some).map_err(|error| DocxError::Zip(error.to_string()))
}

fn application(producer: &str) -> Vec<u8> {
    let mut xml = Xml::document();
    xml.open("Properties", &[("xmlns", "http://schemas.openxmlformats.org/officeDocument/2006/extended-properties")]);
    xml.tag("Application").text(producer);
    xml.close();
    xml.into_bytes()
}

fn core(document: &Document) -> Vec<u8> {
    let mut xml = Xml::document();
    xml.open(
        "cp:coreProperties",
        &[
            ("xmlns:cp", CORE),
            ("xmlns:dc", "http://purl.org/dc/elements/1.1/"),
            ("xmlns:dcterms", "http://purl.org/dc/terms/"),
            ("xmlns:xsi", "http://www.w3.org/2001/XMLSchema-instance"),
        ],
    );
    let metadata = &document.core;
    for (name, text) in [
        ("dc:title", &metadata.title),
        ("dc:subject", &metadata.subject),
        ("dc:creator", &metadata.creator),
        ("cp:keywords", &metadata.keywords),
        ("dc:description", &metadata.description),
        ("dc:language", &metadata.language),
        ("cp:contentStatus", &metadata.content_status),
        ("cp:category", &metadata.category),
        ("cp:lastModifiedBy", &metadata.last_modified_by),
    ] {
        if document.settings.remove_personal_info && matches!(name, "dc:creator" | "cp:lastModifiedBy") {
            continue;
        }
        if !text.is_empty() {
            xml.tag(name).text(text);
        }
    }
    if !document.settings.remove_date_time && !metadata.last_printed.is_empty() {
        xml.tag("cp:lastPrinted").text(&metadata.last_printed);
    }
    for (name, date) in [("dcterms:created", &metadata.created), ("dcterms:modified", &metadata.modified)] {
        if !document.settings.remove_date_time && !date.is_empty() {
            xml.tag(name).attr("xsi:type", "dcterms:W3CDTF").text(date);
        }
    }
    if metadata.revision > 0 {
        xml.tag("cp:revision").text(&metadata.revision.to_string());
    }
    xml.close();
    xml.into_bytes()
}

fn image_type(ext: &str) -> Option<&'static str> {
    Some(match ext {
        "png" => "image/png",
        "webp" => "image/webp",
        "bin" => "application/octet-stream",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "bmp" => "image/bmp",
        "tif" | "tiff" => "image/tiff",
        "svg" => "image/svg+xml",
        "emf" => "image/x-emf",
        "wmf" => "image/x-wmf",
        _ => return None,
    })
}

enum RunLink {
    Plain,
    Open,
}

impl RunLink {
    fn close(self, xml: &mut Xml) {
        if let Self::Open = self {
            xml.close();
        }
    }
}

#[derive(Clone, Copy)]
enum MoveScope {
    Closed,
    Paragraph { revision: u32, id: u32 },
    Run { revision: u32, id: u32 },
}

impl MoveScope {
    fn revision(self) -> Option<u32> {
        match self {
            Self::Closed => None,
            Self::Paragraph { revision, .. } | Self::Run { revision, .. } => Some(revision),
        }
    }
}

#[derive(Clone, Copy)]
enum NoteMark {
    Pending,
    Body,
}

struct NoteExport {
    kind: document::para::NoteKind,
    id: u32,
    mark: NoteMark,
}

impl NoteExport {
    fn start_paragraph(&mut self) -> Option<(document::para::NoteKind, u32)> {
        matches!(std::mem::replace(&mut self.mark, NoteMark::Body), NoteMark::Pending).then_some((self.kind, self.id))
    }
}

#[derive(Default)]
struct FieldScopes {
    inherited: u8,
    local: u8,
}

struct ParentFieldScope(u8);

impl FieldScopes {
    fn depth(&self) -> u8 {
        self.inherited + self.local
    }

    fn enter(&mut self) -> ParentFieldScope {
        let parent = ParentFieldScope(self.inherited);
        self.inherited = self.depth();
        self.local = 0;
        parent
    }

    fn leave(&mut self, parent: ParentFieldScope) -> bool {
        let closed = self.local == 0;
        self.local = self.depth() - parent.0;
        self.inherited = parent.0;
        closed
    }

    fn can_open(&self) -> bool {
        self.depth() < 32
    }

    fn open(&mut self) {
        self.local += 1;
    }

    fn close(&mut self) -> bool {
        let Some(remaining) = self.local.checked_sub(1) else { return false };
        self.local = remaining;
        true
    }
}

struct Body<'a> {
    headers: stories::Headers,
    pending_mark: Option<usize>,
    document: &'a Document,
    links: RelsOut,
    images: BTreeMap<&'a str, String>,
    image_paths: HashSet<String>,
    bookmarks: BTreeMap<&'a str, usize>,
    next_bookmark: usize,
    ranges: BTreeMap<u32, bool>,
    fields: FieldScopes,
    split_budget: Option<usize>,
    edit_count: u32,
    annotation_style: Option<&'a str>,
    inks: Vec<&'a std::sync::Arc<Vec<u8>>>,
    ink_bytes: usize,
    oles: BTreeMap<&'a str, usize>,
    ole_bytes: usize,
    linked: crate::linked_chart::Saved,
    charts: Vec<(usize, &'a document::chart::ChartSpec)>,
    drawings: u32,
    drawing_state: drawing::State,
    referenced_notes: BTreeMap<u32, &'a str>,
    note: Option<NoteExport>,
}

impl<'a> Body<'a> {
    fn new(document: &'a Document) -> Self {
        let mut links = RelsOut::default();
        links.add("styles", "styles.xml", false);
        links.add("settings", "settings.xml", false);
        Self {
            document,
            headers: stories::Headers::new(document),
            pending_mark: None,
            links,
            images: BTreeMap::new(),
            image_paths: HashSet::new(),
            bookmarks: BTreeMap::new(),
            next_bookmark: 0,
            ranges: BTreeMap::new(),
            fields: FieldScopes::default(),
            split_budget: Some(64 << 20),
            edit_count: 0,
            annotation_style: None,
            inks: Vec::new(),
            ink_bytes: 0,
            oles: BTreeMap::new(),
            ole_bytes: 0,
            linked: Default::default(),
            charts: Vec::new(),
            drawings: 0,
            drawing_state: drawing::State::default(),
            referenced_notes: BTreeMap::new(),
            note: None,
        }
    }

    fn unsupported(&self) -> Result<Option<Vec<u8>>> {
        // An exceeded output budget must not retry the same input through
        // an unbounded writer.
        if self.split_budget.is_none() {
            return Err(DocxError::Limit("Directional run expansion exceeds 64 MiB".into()));
        }
        Ok(None)
    }

    fn blocks(&mut self, xml: &mut Xml, blocks: &'a [std::sync::Arc<Block>], depth: usize) -> bool {
        if depth > MAX_BLOCK_DEPTH {
            return false;
        }
        let parent_fields = self.fields.enter();
        let mut outer = controls::Stack::default();
        let plan = controls::placements(blocks.iter().map(std::sync::Arc::as_ref));
        let empty = controls::Placement::default();
        for (index, block) in blocks.iter().enumerate() {
            let position = plan.get(&index).unwrap_or(&empty);
            if position.opens.iter().any(|control| !outer.start(xml, control)) {
                return false;
            }
            let supported = match block.as_ref() {
                Block::Text(p) => self.write_paragraph(xml, p, depth, None, position),
                Block::Grid(t) => self.table(xml, t, depth),
            } && outer.finish(xml, position.closes);
            if !supported {
                return false;
            }
        }
        self.fields.leave(parent_fields) && outer.vacant()
    }

    fn section(&mut self, xml: &mut Xml, properties: &SectionProps) -> bool {
        let Some(links) = stories::header_links(properties, self) else {
            return false;
        };
        layout::section(xml, properties, &links, Some(self))
    }

    fn paragraph_with_id(&mut self, xml: &mut Xml, para: &'a Paragraph, depth: usize, id: Option<&str>) -> bool {
        let placement = controls::single_paragraph(para);
        let mut outer = controls::Stack::default();
        placement.opens.iter().all(|control| outer.start(xml, control))
            && self.write_paragraph(xml, para, depth, id, &placement)
            && outer.finish(xml, placement.closes)
            && outer.vacant()
    }

    fn write_paragraph(&mut self, xml: &mut Xml, para: &'a Paragraph, depth: usize, id: Option<&str>, placement: &controls::Placement<'_>) -> bool {
        let mut inline = controls::Stack::default();
        let mut markers = placement.markers.iter();
        if para.section.is_some() && depth != 0 {
            return false;
        }
        let mut leading = 0;
        let mut rest;
        let props = if let Some(lines) = para.props.drop_cap {
            if depth != 0 || para.props.frame.is_some() {
                return false;
            }
            let Some(letter) = para.text.chars().next().filter(|c| *c != document::para::OBJ && !c.is_control()) else { return false };
            leading = letter.len_utf8();
            let mut face = para.props_of_char(0).clone();
            if face.ins.is_some() || face.del.is_some() {
                return false;
            }
            if let Some(font) = &para.props.drop_cap_font {
                face.font = Some(font.clone());
            }
            xml.open("w:p", &[]);
            xml.open("w:pPr", &[]);
            xml.tag("w:framePr")
                .attr("w:dropCap", if para.props.drop_cap_margin == Some(true) { "margin" } else { "drop" })
                .attr("w:lines", lines.clamp(1, 10))
                .attr_opt("w:hSpace", para.props.drop_cap_distance.map(formatting::twips))
                .attr("w:hAnchor", "text")
                .attr("w:vAnchor", "text")
                .attr("w:wrap", "around")
                .empty();
            xml.close();
            let mut tags = &[][..];
            if crate::smart_tags::transition(xml, &mut tags, face.smart_tags.as_deref().map(Vec::as_slice).unwrap_or_default()).is_none()
                || !self.text(xml, &face, &para.text[..leading], false)
                || crate::smart_tags::transition(xml, &mut tags, &[]).is_none()
            {
                return false;
            }
            xml.close();
            rest = para.props.clone();
            rest.drop_cap = None;
            rest.drop_cap_font = None;
            rest.drop_cap_distance = None;
            rest.drop_cap_margin = None;
            &rest
        } else {
            &para.props
        };
        xml.tag("w:p").attr_opt("w14:paraId", id).open();
        if !para.props.is_empty() || !para.mark.is_empty() || para.section.is_some() {
            xml.open("w:pPr", &[]);
            if !formatting::para_record_with(xml, props, false, Some(self)) {
                return false;
            }
            if !para.mark.is_empty() && !self.reviewed_run(xml, &para.mark, false) {
                return false;
            }
            if let Some(section) = para.section.as_deref()
                && !self.section(xml, section)
            {
                return false;
            }
            if !self.paragraph_history(xml, para.props.fmt_change.as_deref(), false) {
                return false;
            }
            xml.close();
        }
        use document::RevisionKind;
        let moves = [RevisionKind::Insert, RevisionKind::Delete];
        let end_tags = ["w:moveToRangeEnd", "w:moveFromRangeEnd"];
        let revisions = &self.document.revisions;
        let moving = |index: Option<u32>| index.filter(|&index| revisions.get(index as usize).is_some_and(|revision| revision.move_name.is_some()));
        let mut active_moves = [MoveScope::Closed; 2];
        for (direction, marked) in [moving(para.mark.ins), moving(para.mark.del)].into_iter().enumerate() {
            if let Some(index) = marked {
                let Some(id) = self.move_range(xml, index, moves[direction]) else { return false };
                active_moves[direction] = MoveScope::Paragraph { revision: index, id };
            }
        }
        if depth == 1
            && let Some(number) = self.pending_mark.take()
        {
            crate::watermark::write(xml, self.document, number);
        }
        // A new note may only contain text. Emit its number once, unless the
        // editor already retained a number from an imported document.
        if let Some((kind, id)) = self.note.as_mut().and_then(NoteExport::start_paragraph)
            && !para.objects.iter().any(|object| matches!(object, InlineObject::NoteRef{kind:k,id:i,..} if (*k,*i)==(kind,id)))
        {
            xml.open("w:r", &[]);
            xml.open("w:rPr", &[]);
            xml.empty("w:vertAlign", &[("w:val", "superscript")]);
            xml.close();
            let mark = if kind == document::para::NoteKind::Footnote { "w:footnoteRef" } else { "w:endnoteRef" };
            stories::mark(xml, mark, self.referenced_notes.get(&id).copied().unwrap_or(""));
            xml.close();
        }
        // Limit the temporary level arrays built for a single paragraph.
        if para.text.len() > 2 << 20 && document::bidi::has_rtl(&para.text) {
            return false;
        }
        let direction = direction::Directions::resolve(self.document, para);
        let mut objects = para.objects.iter();
        let mut end = 0;
        let mut open_tags = &[][..];
        for (mut range, fmt) in para.run_ranges() {
            end = range.end;
            if end <= leading {
                continue;
            }
            range.start = range.start.max(leading);
            let mut position = range.start;
            let Some(text) = para.text.get(range) else {
                return false;
            };
            let member = [moving(fmt.ins), moving(fmt.del)];
            let (inserted, deleted) = (fmt.ins.is_some(), fmt.del.is_some());
            let smart_tags = fmt.smart_tags.as_deref().map(Vec::as_slice).unwrap_or_default();
            let temporary_tags = inserted || deleted || !smart_tags.is_empty() && text.contains(OBJ);
            if (temporary_tags || member.iter().zip(active_moves).any(|(&current, active)| current != active.revision()))
                && crate::smart_tags::transition(xml, &mut open_tags, &[]).is_none()
            {
                return false;
            }
            for (direction, (current, active)) in member.into_iter().zip(active_moves.iter_mut()).enumerate() {
                match *active {
                    MoveScope::Paragraph { revision, .. } => {
                        if current.is_some_and(|index| index != revision) {
                            return false;
                        }
                    }
                    MoveScope::Closed | MoveScope::Run { .. } if current == active.revision() => {}
                    MoveScope::Closed | MoveScope::Run { .. } => {
                        if let MoveScope::Run { id, .. } = *active {
                            xml.tag(end_tags[direction]).attr("w:id", id).empty();
                        }
                        *active = if let Some(revision) = current {
                            let Some(id) = self.move_range(xml, revision, moves[direction]) else { return false };
                            MoveScope::Run { revision, id }
                        } else {
                            MoveScope::Closed
                        };
                    }
                }
            }
            let deleted_text = deleted && member[1].is_none();
            let clean;
            let fmt = if fmt.ins.is_some() || fmt.del.is_some() {
                if let Some(index) = fmt.ins
                    && !self.change(xml, index, RevisionKind::Insert)
                {
                    return false;
                }
                if let Some(index) = fmt.del
                    && !self.change(xml, index, RevisionKind::Delete)
                {
                    return false;
                }
                clean = CharProps { ins: None, del: None, ..fmt.clone() };
                &clean
            } else {
                fmt
            };
            if !temporary_tags && crate::smart_tags::transition(xml, &mut open_tags, smart_tags).is_none() {
                return false;
            }
            for (i, span) in text.split(OBJ).enumerate() {
                if i != 0 {
                    let Some(object) = objects.next() else { return false };
                    if fmt.link.is_some() && !object.is_drawing() && !matches!(object, InlineObject::Field { .. }) {
                        return false;
                    }
                    match object {
                        InlineObject::ControlStart { control } if !inserted && !deleted => {
                            let Some((offset, marker)) = markers.next() else { return false };
                            if *offset != position || matches!(marker, controls::Marker::Inline) && !inline.start(xml, control) {
                                return false;
                            }
                        }
                        InlineObject::ControlEnd if !inserted && !deleted => {
                            let Some((offset, marker)) = markers.next() else { return false };
                            if *offset != position || matches!(marker, controls::Marker::Inline) && !inline.finish(xml, 1) {
                                return false;
                            }
                        }
                        _ if !self.object(xml, fmt, object, deleted_text, para.props.style.as_deref()) => return false,
                        _ => {}
                    }
                    position += OBJ.len_utf8();
                }
                let next = position + span.len();
                if temporary_tags && !span.is_empty() && crate::smart_tags::transition(xml, &mut open_tags, smart_tags).is_none() {
                    return false;
                }
                let ok = match &direction {
                    Some(map) => map.emit(self, xml, fmt, position..next, deleted_text),
                    None => self.text(xml, fmt, span, deleted_text),
                };
                if !ok || temporary_tags && crate::smart_tags::transition(xml, &mut open_tags, &[]).is_none() {
                    return false;
                }
                position = next;
            }
            if deleted {
                xml.close();
            }
            if inserted {
                xml.close();
            }
        }
        if end != para.text.len() || objects.next().is_some() || !inline.vacant() {
            return false;
        }
        if crate::smart_tags::transition(xml, &mut open_tags, &[]).is_none() {
            return false;
        }
        for (tag, scope) in end_tags.into_iter().zip(active_moves) {
            if let MoveScope::Run { id, .. } = scope {
                xml.tag(tag).attr("w:id", id).empty();
            }
        }
        xml.close();
        for (tag, scope) in end_tags.into_iter().zip(active_moves) {
            if let MoveScope::Paragraph { id, .. } = scope {
                xml.tag(tag).attr("w:id", id).empty();
            }
        }
        true
    }

    fn open_link(&mut self, xml: &mut Xml, fmt: &CharProps) -> Option<RunLink> {
        if let Some(target) = fmt.link.as_deref() {
            if !document::link::is_safe_href(target) {
                return None;
            }
            let tag = xml.tag("w:hyperlink");
            let tag = if let Some(name) = target.strip_prefix('#') {
                tag.attr("w:anchor", name)
            } else {
                tag.attr("r:id", self.links.add("hyperlink", target, true))
            };
            let history = match fmt.link_history {
                Some(document::props::LinkHistory::Off) => Some("0"),
                Some(document::props::LinkHistory::Omitted) => None,
                None => Some("1"),
            };
            let target_frame = fmt.link_target_frame.as_deref().map(String::as_str);
            if target_frame.is_some_and(|name| name.len() > 255 || name.chars().any(char::is_control)) {
                return None;
            }
            tag.attr_opt("w:tooltip", fmt.link_tooltip.as_deref())
                .attr_opt("w:docLocation", fmt.link_location.as_deref())
                .attr_opt("w:history", history)
                .attr_opt("w:tgtFrame", target_frame)
                .open();
            Some(RunLink::Open)
        } else {
            Some(RunLink::Plain)
        }
    }

    fn text(&mut self, xml: &mut Xml, fmt: &CharProps, text: &str, deleted: bool) -> bool {
        if text.is_empty() {
            return true;
        }
        // The XML text encoder drops invalid scalar values. Structural
        // control characters are handled as explicit break and tab elements.
        let Some(linked) = self.open_link(xml, fmt) else { return false };
        xml.open("w:r", &[]);
        if !self.reviewed_run(xml, fmt, true) {
            return false;
        }
        if let Some(font) = fmt.sym_font.as_deref() {
            if text.len() > 65536 {
                return false;
            }
            let valid = !font.trim().is_empty() && font.len() <= 255 && !font.chars().any(|c| c.is_control() || matches!(c, '\u{ffff}' | '\u{fffe}'));
            for code in text.chars() {
                match code {
                    '\t' => xml.empty("w:tab", &[]),
                    LINE_BREAK => xml.empty("w:br", &[]),
                    PAGE_BREAK => xml.empty("w:br", &[("w:type", "page")]),
                    COLUMN_BREAK => xml.empty("w:br", &[("w:type", "column")]),
                    '\u{fffe}' | '\u{ffff}' => (),
                    c if c.is_control() => (),
                    c if valid && u32::from(c) <= 0xffff => {
                        xml.tag("w:sym").attr("w:font", font).attr("w:char", format_args!("{:04X}", u32::from(c))).empty()
                    }
                    c if valid => xml
                        .tag("w16se:symEx")
                        .attr("xmlns:w16se", "http://schemas.microsoft.com/office/word/2015/wordml/symex")
                        .attr("xmlns:mc", "http://schemas.openxmlformats.org/markup-compatibility/2006")
                        .attr("mc:Ignorable", "w16se")
                        .attr("w16se:font", font)
                        .attr("w16se:char", format_args!("{:08X}", u32::from(c)))
                        .empty(),
                    c => text_node(xml, deleted, c.encode_utf8(&mut [0; 4])),
                }
            }
            xml.close();
            linked.close(xml);
            return true;
        }
        let mut start = 0;
        for (position, ch) in text.char_indices().filter(|(_, ch)| matches!(*ch, '\t' | LINE_BREAK | PAGE_BREAK | COLUMN_BREAK)) {
            text_node(xml, deleted, &text[start..position]);
            match ch {
                '\t' => xml.empty("w:tab", &[]),
                LINE_BREAK => xml.tag("w:br").attr_opt("w:clear", fmt.break_clear.map(|v| v.ooxml())).empty(),
                PAGE_BREAK => xml.empty("w:br", &[("w:type", "page")]),
                COLUMN_BREAK => xml.empty("w:br", &[("w:type", "column")]),
                _ => {}
            }
            start = position + ch.len_utf8();
        }
        text_node(xml, deleted, &text[start..]);
        xml.close();
        linked.close(xml);
        true
    }

    fn object(&mut self, xml: &mut Xml, fmt: &CharProps, object: &'a InlineObject, deleted: bool, para_style: Option<&str>) -> bool {
        match object {
            InlineObject::NoteRef { id, .. } if !self.document.parts.contains_key(id) => return true,
            InlineObject::CommentStart { id } | InlineObject::CommentEnd { id } if !self.document.comments.contains_key(id) => return true,
            InlineObject::Image { media, ole: None, w, h, .. }
                if !self.document.media.contains_key(media) && (!w.is_finite() || !h.is_finite() || *w < 0. || *h < 0.) =>
            {
                return true;
            }
            InlineObject::CommentStart { id } => return self.anchor(xml, *id, true),
            InlineObject::CommentEnd { id } => return self.anchor(xml, *id, false),
            InlineObject::PermStart { id, group, editor } => {
                if deleted {
                    return false;
                }
                xml.tag("w:permStart")
                    .attr("w:id", id)
                    .attr_opt("w:edGrp", (!group.is_empty()).then_some(group))
                    .attr_opt("w:ed", (!editor.is_empty()).then_some(editor))
                    .empty();
            }
            InlineObject::PermEnd { id } => {
                if deleted {
                    return false;
                }
                xml.tag("w:permEnd").attr("w:id", id).empty();
            }
            InlineObject::BookmarkStart { name } => {
                if name.is_empty() || name.len() > 255 || self.bookmarks.contains_key(name.as_str()) {
                    return false;
                }
                let id = self.next_bookmark;
                self.next_bookmark += 1;
                self.bookmarks.insert(name, id);
                xml.tag("w:bookmarkStart").attr("w:id", id).attr("w:name", name).empty();
            }
            InlineObject::BookmarkEnd { name } => {
                let Some(id) = self.bookmarks.remove(name.as_str()) else {
                    return false;
                };
                xml.tag("w:bookmarkEnd").attr("w:id", id).empty();
            }
            InlineObject::FieldStart { instr, locked, dirty, form } if !deleted && self.fields.can_open() && !instr.trim().is_empty() => {
                let Some(legacy) = field_form(instr, form) else { return false };
                if !field_start(xml, fmt, instr, (*locked, *dirty, false), false, legacy.as_deref()) {
                    return false;
                }
                self.fields.open();
                field_marker(xml, "separate");
            }
            InlineObject::FieldEnd if !deleted && self.fields.close() => {
                field_marker(xml, "end");
            }
            InlineObject::Field { instr, result, locked, dirty, code: false, form }
                if !deleted
                    && form.is_empty()
                    && fmt.link.is_none()
                    && instr.split_ascii_whitespace().next().is_some_and(|name| name.eq_ignore_ascii_case("EQ")) =>
            {
                let Some(enclosure) = document::eq::Enclosure::parse(instr) else { return false };
                if !result.is_empty() && *result != enclosure.text {
                    return false;
                }
                let base = self.document.styles.resolve_char(para_style, fmt).size;
                return enclosure::write(xml, fmt, &enclosure, base, *locked, *dirty);
            }
            InlineObject::Field { instr, result, locked, dirty, code, form }
                if instr
                    .split_ascii_whitespace()
                    .next()
                    .is_some_and(|word| !word.eq_ignore_ascii_case("ADDIN") && !word.eq_ignore_ascii_case("EQ")) =>
            {
                let Some(linked) = self.open_link(xml, fmt) else { return false };
                let clean;
                let character = if matches!(linked, RunLink::Open) {
                    clean = CharProps { link: None, link_history: None, link_location: None, link_tooltip: None, ..fmt.clone() };
                    &clean
                } else {
                    fmt
                };
                let Some(legacy) = field_form(instr, form) else { return false };
                if !field_start(xml, character, instr, (*locked, *dirty, *code), deleted, legacy.as_deref()) {
                    return false;
                }
                if legacy.is_none() || !result.is_empty() {
                    field_marker(xml, "separate");
                    if !self.text(xml, character, result, deleted) {
                        return false;
                    }
                }
                field_marker(xml, "end");
                linked.close(xml);
            }
            InlineObject::NoteRef { kind, id, custom } => 'the_note: {
                use document::{PartKind, para::NoteKind};
                let (mark, reference, part) = match kind {
                    NoteKind::Footnote => ("w:footnoteRef", "w:footnoteReference", PartKind::Footnote),
                    NoteKind::Endnote => ("w:endnoteRef", "w:endnoteReference", PartKind::Endnote),
                };
                xml.open("w:r", &[]);
                let mut marker = fmt.clone();
                if marker.style.is_none() {
                    marker.vert_align.get_or_insert(document::props::VertAlign::Superscript);
                }
                if !formatting::character(xml, &marker, false) {
                    return false;
                }
                if self.note.as_ref().is_some_and(|note| (note.kind, note.id) == (*kind, *id)) {
                    stories::mark(xml, mark, custom);
                    xml.close();
                    break 'the_note;
                }
                if self.note.is_some() || !self.document.parts.get(id).is_some_and(|p| p.kind == part) {
                    return false;
                }
                if self.referenced_notes.insert(*id, custom).is_some_and(|prior| prior != custom) {
                    return false;
                }
                let Some(number) = stories::note_id(self.document, *kind, *id) else {
                    return false;
                };
                xml.tag(reference).attr("w:id", number).attr_opt("w:customMarkFollows", (!custom.is_empty()).then_some(1)).empty();
                if !custom.is_empty() {
                    xml.tag("w:t").attr("xml:space", "preserve").text(custom);
                }
                xml.close();
            }
            InlineObject::Opaque { .. } if object.as_note_separator().is_some() => {
                xml.open("w:r", &[]);
                if !formatting::character(xml, fmt, false) {
                    return false;
                }
                xml.empty(if object.as_note_separator() == Some(true) { "w:continuationSeparator" } else { "w:separator" }, &[]);
                xml.close();
            }
            InlineObject::Opaque { format, xml: raw, text } if format == "docx" && raw.len() <= 64 << 10 => {
                let opts = xml_tree::Options { doctype: xml_tree::Doctype::Reject, ..xml_tree::Options::default().strict() };
                if let Ok(root) = opts.parse(raw.as_bytes()) {
                    let Some(value) = root.child("w:t") else { return false };
                    if root.name != "w:r"
                        || root.elements().nth(1).is_some()
                        || !root.attrs.is_empty()
                        || value.elements().next().is_some()
                        || value.text() != text.as_str()
                    {
                        return false;
                    }
                }
                return self.text(xml, fmt, text, deleted);
            }
            InlineObject::PositionalTab { align, relative_to, leader } => {
                xml.open("w:r", &[]);
                if !formatting::character(xml, fmt, false) {
                    return false;
                }
                xml.tag("w:ptab")
                    .attr("w:relativeTo", relative_to.ooxml())
                    .attr("w:alignment", align.ooxml())
                    .attr("w:leader", formatting::leader_token(*leader))
                    .empty();
                xml.close();
            }
            InlineObject::Ruby { base, ruby, align, size, raise, base_size, lang, props } if !deleted => {
                xml.open("w:r", &[]);
                xml.open("w:ruby", &[]);
                xml.open("w:rubyPr", &[]);
                formatting::val(xml, "w:rubyAlign", align.ooxml());
                for (name, points) in [("w:hps", size), ("w:hpsRaise", raise), ("w:hpsBaseText", base_size)] {
                    if !points.is_finite() {
                        return false;
                    }
                    formatting::val(xml, name, formatting::half_points(*points));
                }
                if !lang.is_empty() {
                    formatting::val(xml, "w:lid", lang);
                }
                xml.close();
                for (tag, style, value) in [("w:rt", props.as_ref(), ruby), ("w:rubyBase", fmt, base)] {
                    xml.open(tag, &[]);
                    if !self.text(xml, style, value, false) {
                        return false;
                    }
                    xml.close();
                }
                xml.close();
                xml.close();
            }
            InlineObject::Equation { linear, display, math } => {
                let color = match fmt.color {
                    Some(TextColor(Some(color))) => Some(color),
                    _ => None,
                };
                xml.raw(&equations::omml::write_str(linear, *display, math, color));
            }
            InlineObject::Graphic { graphic, .. }
                if !deleted && graphic.kind == document::graphic::GraphicKind::Chart && (graphic.source.is_some() || graphic.chart.is_none()) =>
            {
                if drawing::linked::write(self, xml, object, fmt).is_none() {
                    return false;
                }
            }
            InlineObject::Graphic { w, h, alt, float, graphic }
                if fmt.link.is_none()
                    && *float == Default::default()
                    && graphic.kind == document::graphic::GraphicKind::Chart
                    && graphic.source.is_none()
                    && graphic.smart_art.is_none() =>
            {
                let Some(spec) = graphic.chart.as_deref() else { return false };
                if !self.chart(xml, fmt, spec, (*w, *h), alt) {
                    return false;
                }
            }
            object if object.is_drawing() => {
                if !drawing::write(self, xml, fmt, object) {
                    return false;
                }
            }
            _ => return false,
        }
        true
    }

    fn chart(&mut self, xml: &mut Xml, fmt: &CharProps, spec: &'a document::chart::ChartSpec, (w, h): (f32, f32), alt: &str) -> bool {
        const CHART: &str = "http://schemas.openxmlformats.org/drawingml/2006/chart";
        if spec.three_d || self.charts.len() >= MAX_PARTS || ![w, h].iter().all(|size| size.is_finite() && *size > 0. && *size <= 1584.) {
            return false;
        }
        let index = self.charts.len() + self.linked.count() + 1;
        self.charts.push((index, spec));
        let link = self.links.add("chart", &format!("charts/chart{}.xml", index), false);
        self.drawings = self.drawings.saturating_add(1);
        xml.open("w:r", &[]);
        if !formatting::character(xml, fmt, false) {
            return false;
        }
        xml.open("w:drawing", &[]);
        xml.open("wp:inline", &[]);
        xml.tag("wp:extent").attr("cx", (w * 12700.).round() as u32).attr("cy", (h * 12700.).round() as u32).empty();
        xml.tag("wp:docPr").attr("id", self.drawings).attr("name", format_args!("Chart {}", self.drawings)).attr("descr", alt).empty();
        xml.open("a:graphic", &[]);
        xml.open("a:graphicData", &[("uri", CHART)]);
        xml.tag("c:chart").attr("xmlns:c", CHART).attr("r:id", link).empty();
        for _ in 0..5 {
            xml.close();
        }
        true
    }

    fn table(&mut self, xml: &mut Xml, table: &'a Table, depth: usize) -> bool {
        xml.open("w:tbl", &[]);
        if !layout::table_props(xml, &table.props, self) {
            return false;
        }
        xml.open("w:tblGrid", &[]);
        for width in &table.grid {
            xml.tag("w:gridCol").attr("w:w", formatting::twips(*width)).empty();
        }
        xml.close();
        let mut rows = controls::Stack::default();
        for row in &table.rows {
            if !rows.before(xml, row.boundary.markers()) {
                return false;
            }
            let mut tag = xml.tag("w:tr");
            if let Some(ids) = &row.props.office_ids {
                if ids[4].is_some() || ids[5].is_some() {
                    tag = tag.attr("xmlns:w14", "http://schemas.microsoft.com/office/word/2010/wordml");
                }
                for (key, id) in crate::ROW_IDS.iter().zip(ids.iter()) {
                    if let Some(value) = id {
                        tag = tag.attr(key, format_args!("{value:08X}"))
                    }
                }
            }
            tag.open();
            if let Some(exceptions) = &row.props.exceptions
                && !layout::row_exceptions(xml, exceptions, self)
            {
                return false;
            }
            if !layout::row(xml, &row.props, Some(self)) {
                return false;
            }
            let mut cells = controls::Stack::default();
            for cell in &row.cells {
                if !cells.before(xml, cell.boundary.markers()) {
                    return false;
                }
                xml.open("w:tc", &[]);
                if !layout::cell(xml, &cell.props, Some(self)) || !self.blocks(xml, &cell.blocks, depth + 1) {
                    return false;
                }
                if !cell.blocks.last().is_some_and(|b| b.as_para().is_some()) {
                    xml.empty("w:p", &[]);
                }
                xml.close();
                if !cells.finish(xml, cell.boundary.markers().end_markers.raw()) {
                    return false;
                }
            }
            if !cells.vacant() {
                return false;
            }
            xml.close();
            if !rows.finish(xml, row.boundary.markers().end_markers.raw()) {
                return false;
            }
        }
        xml.close();
        rows.vacant()
    }
}

fn field_marker(xml: &mut Xml, kind: &str) {
    xml.open("w:r", &[]);
    xml.empty("w:fldChar", &[("w:fldCharType", kind)]);
    xml.close();
}

fn field_form(instruction: &str, form: &str) -> Option<Option<String>> {
    if form.is_empty() {
        Some(None)
    } else if crate::input::legacy_form::instruction(instruction) {
        crate::input::legacy_form::write(form).map(Some)
    } else {
        None
    }
}

fn field_start(
    xml: &mut Xml,
    props: &CharProps,
    code: &str,
    (locked, dirty, show_code): (bool, bool, bool),
    deleted: bool,
    legacy: Option<&str>,
) -> bool {
    if code.len() > 64 * 1024 || code.contains(['\0', '\r', '\n']) {
        return false;
    }
    xml.open("w:r", &[]);
    if !formatting::character(xml, props, false) {
        return false;
    }
    let tag = xml
        .tag("w:fldChar")
        .attr("w:fldCharType", "begin")
        .attr_opt("w:fldLock", locked.then_some("true"))
        .attr_opt("w:dirty", dirty.then_some("true"));
    // A binary field can override the global field-code view. Scope
    // the optional extension to this marker so other readers can ignore it.
    let tag = if show_code {
        tag.attr("xmlns:mc", "http://schemas.openxmlformats.org/markup-compatibility/2006")
            .attr("xmlns:skaf", "urn:skaf-docs:field-view")
            .attr("mc:Ignorable", "skaf")
            .attr("skaf:showCode", "1")
    } else {
        tag
    };
    if let Some(form) = legacy {
        tag.open();
        xml.raw(form);
        xml.close();
    } else {
        tag.empty();
    }
    xml.close();
    xml.open("w:r", &[]);
    xml.tag(if deleted { "w:delInstrText" } else { "w:instrText" }).attr("xml:space", "preserve").text(code);
    xml.close();
    true
}

fn text_node(xml: &mut Xml, deleted: bool, text: &str) {
    if !text.is_empty() {
        xml.tag(if deleted { "w:delText" } else { "w:t" }).attr("xml:space", "preserve").text(text);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_local_writer_reopens_text_styles_and_table_cells() -> std::result::Result<(), Box<dyn std::error::Error>> {
        use document::{Align, ParaProps, para_block};
        let mut source = Document::from_text("Unchanged <value> & body");
        source.core.title = String::from("Transitions");
        let Some(Block::Text(para)) = source.body.first_mut().map(std::sync::Arc::make_mut) else {
            return Err("missing paragraph".into());
        };
        para.props = ParaProps { align: Some(Align::Center), ..Default::default() };
        para.push_text(" and styled", &CharProps { italic: Some(true), ..Default::default() });
        let mut table = Table::new(1, 2, 180.0);
        table.rows[0].cells[0].blocks = vec![para_block(Paragraph::with_text("West", CharProps::default()))];
        table.rows[0].cells[1].blocks = vec![para_block(Paragraph::with_text("East", CharProps::default()))];
        source.body.push(std::sync::Arc::new(Block::Grid(table)));
        let bytes = write_as(&source, Flavor::Document)?.ok_or("supported document used the retained codec")?;
        let reopened = crate::read(&bytes)?;
        let paragraph = reopened.body[0].as_para().ok_or("lost paragraph")?;
        assert_eq!(paragraph.text, "Unchanged <value> & body and styled");
        assert_eq!(paragraph.props.align, Some(Align::Center));
        assert!(paragraph.runs.iter().any(|run| run.props.italic == Some(true)));
        let table = reopened.body[1].as_table().ok_or("lost table")?;
        assert_eq!(table.grid, [90.0, 90.0]);
        assert_eq!(reopened.core.title, "Transitions");
        Ok(())
    }

    #[test]
    fn unknown_payloads_do_not_take_the_local_path() -> Result<()> {
        let mut document = Document::new();
        document.passthrough.insert("customXml/item1.xml".to_owned(), std::sync::Arc::new(b"<value/>".to_vec()));
        assert!(write_as(&document, Flavor::Document)?.is_none());
        for flavor in [Flavor::MacroDocument, Flavor::MacroTemplate] {
            let bytes = write_as(&Document::new(), flavor)?.expect("macro-enabled container without VBA");
            let mut package = opc::LazyPackage::open(&bytes, &opc::Limits::new(64, 1 << 20, 4 << 20)).unwrap();
            assert!(!package.has("word/vbaProject.bin"));
            let types = package.read("[Content_Types].xml").unwrap().unwrap();
            assert_eq!(opc::ContentTypes::parse(&types).of("word/document.xml"), Some(flavor.main_content_type()));
        }
        Ok(())
    }
}

#[cfg(test)]
mod numbering_contract {
    use super::*;
    use document::{ListKind, props::NumRef};
    use std::{error::Error, sync::Arc};

    #[test]
    fn numbered_paragraphs_reopen_with_the_same_list_and_counter() -> std::result::Result<(), Box<dyn Error>> {
        let mut doc = Document::from_text("First\nSecond");
        let id = Arc::make_mut(&mut doc.numbering).add_list(ListKind::Numbered);
        Arc::make_mut(&mut doc.numbering).nums[0].start_overrides.push((0, 4));
        for block in &mut doc.body {
            let Block::Text(p) = Arc::make_mut(block) else {
                return Err("missing text paragraph".into());
            };
            p.props.numbering = Some(NumRef::new(id, 0));
        }
        let package = write_as(&doc, Flavor::Document)?.ok_or("list took retained writer path")?;
        let reopened = crate::read(&package)?;
        let first = reopened.body[0].as_para().and_then(|p| p.props.numbering).ok_or("missing list")?;
        let value = document::numbering::Counters::default().next_label(&reopened.numbering, first.num(), first.level()).map(|(caption, _)| caption);
        assert_eq!(value.as_deref(), Some("4."));
        Ok(())
    }
}

#[cfg(test)]
mod story_contract {
    use super::*;
    use document::{PartKind, para::NoteKind, para_block};
    use std::{error::Error, sync::Arc};

    #[test]
    fn the_local_package_connects_a_header_and_footnote_to_their_stories() -> std::result::Result<(), Box<dyn Error>> {
        let mut source = Document::from_text("Body");
        source.last_section.headers.default =
            Some(source.add_part(PartKind::Header, vec![para_block(Paragraph::with_text("Head", CharProps::default()))]));
        let note = source.add_part(PartKind::Footnote, vec![para_block(Paragraph::with_text("Note", CharProps::default()))]);
        if let Block::Text(p) = Arc::make_mut(&mut source.body[0]) {
            p.push_object(InlineObject::NoteRef { kind: NoteKind::Footnote, id: note, custom: String::new() }, &CharProps::default());
        }
        let package = write_as(&source, Flavor::Document)?.ok_or("stories used retained writer path")?;
        let reopened = crate::read(&package)?;
        assert!(reopened.last_section.headers.default.and_then(|id| reopened.parts.get(&id)).is_some_and(|p| p.kind == PartKind::Header));
        let p = reopened.body[0].as_para().ok_or("missing body paragraph")?;
        let Some(InlineObject::NoteRef { id, kind: NoteKind::Footnote, .. }) = p.objects.first() else {
            return Err("missing footnote marker".into());
        };
        let paragraph = reopened.parts.get(id).and_then(|part| part.blocks.first()).and_then(|block| block.as_para()).ok_or("missing note story")?;
        assert_eq!(paragraph.plain_text(), "Note");
        assert!(matches!(paragraph.objects.as_slice(), [InlineObject::NoteRef { id: n,.. }] if n==id));
        assert_eq!(paragraph.runs[0].props.vert_align, Some(document::props::VertAlign::Superscript));
        Ok(())
    }
}

/// An exact match lets the direct importer reuse the built-in styles. A
/// modified style sheet always goes through the general styles reader.
pub(super) fn builtin_styles() -> Option<&'static [u8]> {
    static STYLES: std::sync::LazyLock<Option<Box<[u8]>>> = std::sync::LazyLock::new(|| {
        let document = Document::new();
        layout::styles(&mut Body::new(&document)).map(Vec::into_boxed_slice)
    });
    STYLES.as_deref()
}

/// Scalar values have a fixed XML vocabulary. Opaque variants require the
/// original namespace context and are handled by the preservation writer.
fn custom_properties(document: &Document) -> Option<Vec<u8>> {
    if document.custom_props.len() > MAX_PARTS {
        return None;
    }
    let mut xml = Xml::document();
    xml.open(
        "Properties",
        &[
            ("xmlns", "http://schemas.openxmlformats.org/officeDocument/2006/custom-properties"),
            ("xmlns:vt", "http://schemas.openxmlformats.org/officeDocument/2006/docPropsVTypes"),
        ],
    );
    for (position, property) in document.custom_props.iter().enumerate() {
        if property.odf_user_field || property.name.is_empty() {
            return None;
        }
        let element = match property.kind.as_str() {
            "raw" => "",
            "lpwstr" => "vt:lpwstr",
            "lpstr" => "vt:lpstr",
            "bstr" => "vt:bstr",
            "filetime" => "vt:filetime",
            "bool" => "vt:bool",
            "i4" => "vt:i4",
            "i8" => "vt:i8",
            "r8" => "vt:r8",
            "r4" => "vt:r4",
            "date" => "vt:date",
            _ => return None,
        };
        xml.tag("property")
            .attr("fmtid", "{D5CDD505-2E9C-101B-9397-08002B2CF9AE}")
            .attr("pid", position + 2)
            .attr("name", &property.name)
            .attr_opt("linkTarget", property.link_target.as_ref())
            .open();
        if element.is_empty() {
            if property.value.len() > 1 << 20 {
                return None;
            }
            let parsed = xml_tree::Options { doctype: xml_tree::Doctype::Reject, ..xml_tree::Options::default().strict() }
                .parse(property.value.as_bytes())
                .ok()?;
            xml.raw(&crate::input::property_vector(&parsed)?);
        } else {
            xml.tag(element).text(&property.value);
        }
        xml.close();
    }
    xml.close();
    Some(xml.into_bytes())
}

#[cfg(test)]
mod chart_contract {
    use super::*;
    use document::{
        chart::{ChartSpec, ChartType},
        graphic::Graphic,
        para_block,
    };
    use std::sync::Arc;

    /// Compare preview geometry within 0.001 points and compare discrete properties exactly.
    fn assert_chart_preview(
        actual: &[document::graphic::GraphicItem],
        expected: &[document::graphic::GraphicItem],
        kind: document::chart::ChartType,
    ) {
        use document::graphic::{GraphicItem, PathSeg};

        fn near(value: f32, reference: f32) -> bool {
            (value - reference).abs() <= 0.001
        }

        fn near_array<const N: usize>(value: &[f32; N], reference: &[f32; N]) -> bool {
            value.iter().zip(reference).all(|(&actual, &expected)| near(actual, expected))
        }

        fn same_segment(value: &PathSeg, reference: &PathSeg) -> bool {
            match (*value, *reference) {
                (PathSeg::Move(x, y), PathSeg::Move(a, b)) | (PathSeg::Line(x, y), PathSeg::Line(a, b)) => near_array(&[x, y], &[a, b]),
                (PathSeg::Cubic(x1, y1, x2, y2, x3, y3), PathSeg::Cubic(a1, b1, a2, b2, a3, b3)) => {
                    near_array(&[x1, y1, x2, y2, x3, y3], &[a1, b1, a2, b2, a3, b3])
                }
                (PathSeg::Close, PathSeg::Close) => true,
                _ => false,
            }
        }

        assert_eq!(actual.len(), expected.len(), "{kind:?} item count");
        for (i, (item, reference)) in actual.iter().zip(expected).enumerate() {
            let same = match (item, reference) {
                (
                    GraphicItem::Shape { rect, kind, fill, stroke, stroke_width, alpha },
                    GraphicItem::Shape { rect: before, kind: k, fill: f, stroke: s, stroke_width: w, alpha: a },
                ) => kind == k && fill == f && stroke == s && near(*alpha, *a) && near(*stroke_width, *w) && near_array(rect, before),
                (GraphicItem::Path { segs, fill, stroke, stroke_width }, GraphicItem::Path { segs: before, fill: f, stroke: s, stroke_width: w }) => {
                    fill == f
                        && stroke == s
                        && near(*stroke_width, *w)
                        && segs.len() == before.len()
                        && segs.iter().zip(before).all(|(actual, expected)| same_segment(actual, expected))
                }
                (
                    GraphicItem::Text { rect, text, size, color, bold, align, font, angle },
                    GraphicItem::Text { rect: before, text: t, size: z, color: c, bold: b, align: a, font: f, angle: d },
                ) => {
                    text == t && color == c && bold == b && align == a && font == f && near(*size, *z) && near(*angle, *d) && near_array(rect, before)
                }
                (GraphicItem::Image { rect, media }, GraphicItem::Image { rect: before, media: m }) => media == m && near_array(rect, before),
                _ => false,
            };
            assert!(same, "{kind:?} item {i}\nactual: {item:?}\nexpected: {reference:?}");
        }
    }

    #[test]
    fn chart_and_series_label_settings_reopen_as_editable_data() -> std::result::Result<(), Box<dyn std::error::Error>> {
        let mut spec = ChartSpec::sample(ChartType::Column);
        spec.data_labels = true;
        spec.series[0].labels = Some(false);
        spec.series[1].labels = Some(true);
        let chart = Arc::new(spec);
        let graphic = Graphic { chart: Some(chart.clone()), ..Default::default() };
        let mut paragraph = Paragraph::default();
        paragraph.push_object(
            InlineObject::Graphic { w: 240., h: 144., alt: String::new(), float: Default::default(), graphic: Arc::new(graphic) },
            &CharProps::default(),
        );
        let mut doc = Document::new();
        doc.body = vec![para_block(paragraph)];
        let file = write_as(&doc, Flavor::Document)?.ok_or("unexpected fallback")?;
        let reopened = crate::read(&file)?;
        let [InlineObject::Graphic { graphic, .. }] = reopened.body[0].as_para().ok_or("missing paragraph")?.objects.as_slice() else {
            return Err("missing chart".into());
        };
        let actual = graphic.chart.as_ref().ok_or("chart lost its editable data")?;
        assert!(actual.data_labels);
        assert_eq!(actual.series, chart.series);
        Ok(())
    }

    #[test]
    fn native_chart_packages_open_with_data_and_descriptions() -> std::result::Result<(), Box<dyn std::error::Error>> {
        let mut doc = Document::new();
        let mut paragraph = Paragraph::default();
        for kind in ChartType::ALL {
            let value = Graphic { chart: Some(Arc::new(ChartSpec::sample(kind))), ..Default::default() };
            paragraph.push_object(
                InlineObject::Graphic { w: 240., h: 144., alt: kind.label().into(), float: Default::default(), graphic: Arc::new(value) },
                &CharProps::default(),
            );
        }
        doc.body = vec![para_block(paragraph)];
        let file = write_as(&doc, Flavor::Document)?.ok_or("unexpected fallback")?;
        let saved = crate::read(&file)?;
        let package = opc::Package::open(&file, &opc::Limits::new(128, 4 << 20, 32 << 20))?;
        let objects = &saved.body[0].as_para().ok_or("missing paragraph")?.objects;
        assert_eq!(objects.len(), ChartType::ALL.len());
        for (i, (object, kind)) in objects.iter().zip(ChartType::ALL).enumerate() {
            let InlineObject::Graphic { graphic, alt, .. } = object else { return Err("missing chart".into()) };
            let original = ChartSpec::sample(kind);
            let preview = crate::chart_items(&original, &doc.settings.theme_colors, 240., 144.);
            assert_eq!(alt, kind.label());
            assert_eq!(graphic.chart.as_deref(), Some(&original));
            assert_chart_preview(&graphic.items, &preview, kind);
            assert_eq!(graphic.kind, Graphic::default().kind);
            let saved_xml = package.get(&format!("word/charts/chart{}.xml", i + 1)).ok_or("missing chart part")?;
            assert_eq!(saved_xml, crate::chart_output::package_part(&ChartSpec::sample(kind)));
        }
        Ok(())
    }
}
