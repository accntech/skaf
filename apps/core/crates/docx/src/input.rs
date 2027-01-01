//! Decode basic Word packages directly into editor blocks. Limit the
//! live XML tree to one top-level block. Reject unknown markup before returning any
//! blocks, so richer documents can be reopened by the full reader.
use document::{Blocks, Document, InlineObject, Paragraph, para_block};
use opc::{LazyPackage, Limits};
use xml_tree::{Canonical, Doctype, El, Node, Options};

const MAIN: &str = "word/document.xml";
const NS: &str = "http://schemas.openxmlformats.org/wordprocessingml/2006/main";
mod chart;
mod chunks;
mod controls;
mod formatting;
pub(crate) use controls::control_run;
mod glossary;
mod inline;
pub(crate) mod legacy_form;
mod metadata;
pub(super) use metadata::property_vector;
mod notes;
pub(crate) mod numbering;
mod page;
pub(crate) mod parts;
mod review;
mod signature;
mod stores;
mod styles;
mod table;
mod table_markup;
mod theme;
pub(super) use theme::language_script;
pub(super) mod toc;
mod vba;
const NUMBERING: &str = "word/numbering.xml";
const FONTS: &str = "word/fontTable.xml";
const STYLES: &str = "word/styles.xml";
const SETTINGS: &str = "word/settings.xml";
const CORE: &str = "docProps/core.xml";
const APP: &str = "docProps/app.xml";
const ALLOWED: &[&str] = &[MAIN, "[Content_Types].xml", "_rels/.rels", "word/_rels/document.xml.rels", STYLES, SETTINGS, CORE, APP, NUMBERING];
const MAX_PARAGRAPHS: usize = 250_000;

#[cfg(test)]
pub(super) fn read(input: &[u8]) -> Option<Document> {
    read_with_options(input, &Default::default())
}

pub(super) fn read_with_options(input: &[u8], options: &crate::ContentOptions<'_>) -> Option<Document> {
    read_document(input, options, 0, &mut chunks::Budget::default())
}

pub(super) fn read_copy_preview(input: &[u8], options: &crate::ContentOptions<'_>) -> Option<Document> {
    read_document_impl(input, options, 0, &mut chunks::Budget::default(), Mode::CopyPreview).map(|(doc, _)| doc)
}

pub(super) fn read_repairing_lines(input: &[u8], options: &crate::ContentOptions<'_>) -> Option<(Document, usize)> {
    let (doc, removed) = read_document_impl(input, options, 0, &mut chunks::Budget::default(), Mode::RepairLines)?;
    (removed > 0).then_some((doc, removed))
}

fn read_document(input: &[u8], options: &crate::ContentOptions<'_>, depth: usize, budget: &mut chunks::Budget) -> Option<Document> {
    read_document_impl(input, options, depth, budget, Mode::Edit).map(|(doc, _)| doc)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    Edit,
    CopyPreview,
    RepairLines,
}

struct DecodedPackage {
    doc: Document,
    types: Option<opc::ContentTypes>,
    permissions: u32,
    removed_lines: usize,
}

fn read_document_impl(
    input: &[u8],
    options: &crate::ContentOptions<'_>,
    depth: usize,
    budget: &mut chunks::Budget,
    mode: Mode,
) -> Option<(Document, usize)> {
    // The archive layer checks the central directory, including ZIP64
    // and legal end-of-directory comments, before allocating entries.
    if !input.starts_with(b"PK\x03\x04") {
        return None;
    }
    let mut pkg = LazyPackage::open(input, &Limits::new(512, 32 << 20, budget.xml_left)).ok()?;
    let decoded = decode_package(&mut pkg, mode);
    budget.xml_left = budget.xml_left.saturating_sub(pkg.spent());
    let DecodedPackage { mut doc, types, permissions, removed_lines } = decoded?;
    chunks::expand(&mut doc, types.as_ref(), &mut pkg, options, depth, budget, permissions);
    Some((doc, removed_lines))
}

// A damaged optional stream is not a reason to lose an intact main story.
// Unsupported features, XML resource limits and prohibited declarations
// must still stop this reader, even for an optional part.
fn malformed_auxiliary(xml: &[u8]) -> bool {
    use xml_tree::Error;
    matches!(
        Options { doctype: Doctype::Reject, ..Options::default().strict() }.parse(xml),
        Err(Error::NoRoot | Error::Encoding(_) | Error::Syntax { .. })
    )
}

fn decode_package(pkg: &mut LazyPackage<'_>, mode: Mode) -> Option<DecodedPackage> {
    let copy_preview = mode == Mode::CopyPreview;
    if !pkg.has(MAIN) {
        return None;
    }
    let mut roots = stores::Roots::default();
    let mut custom_properties = false;
    let mut signature_origin = false;
    if pkg.has("_rels/.rels") {
        let rels = pkg.rels("").ok()?;
        if rels.list.iter().filter(|r| r.kind() == "officeDocument").count() != 1 {
            return None;
        }
        for r in &rels.list {
            if roots.accept(r, false)? {
                continue;
            }
            if r.kind() == "custom-properties" && !r.external && r.target.eq_ignore_ascii_case(metadata::CUSTOM_PROPERTIES) && !custom_properties {
                custom_properties = true;
                continue;
            }
            // An edit creates an unsigned derivative. A byte-for-byte copy
            // of the signed source remains the responsibility of Storage.
            if !r.external
                && r.ty == "http://schemas.openxmlformats.org/package/2006/relationships/digital-signature/origin"
                && r.target.starts_with("_xmlsignatures/")
            {
                if !copy_preview {
                    if signature_origin
                        || r.target != signature::ORIGIN
                        || r.target_raw.strip_prefix('/').unwrap_or(&r.target_raw) != signature::ORIGIN
                    {
                        return None;
                    }
                    signature_origin = true;
                }
                continue;
            }
            if r.external
                || !matches!(
                    (r.kind(), r.target.as_str()),
                    ("officeDocument", MAIN) | ("core-properties", CORE) | ("extended-properties" | "extendedProperties", APP)
                )
            {
                return None;
            }
        }
    }
    let types = pkg.read_limited("[Content_Types].xml", 128 << 10).ok()?.map(|bytes| opc::ContentTypes::parse(&bytes));
    let mut cache = parts::Cache::default();
    if mode == Mode::RepairLines {
        cache.repair_lines = Some(0);
    }
    if signature_origin {
        signature::claim(pkg, types.as_ref()?, &mut cache.files)?;
    }
    let rels = pkg.rels(MAIN).ok()?;
    let mut fit_part = None;
    for r in &rels.list {
        if chunks::relation(r)
            || (r.kind() == "image" && r.external)
            || parts::external_hyperlink(r)
            || r.ty == glossary::RELATION
            || matches!(r.ty.as_str(), parts::ole::REL | parts::ole::PACKAGE)
            || r.ty == vba::RELATION
            || (!r.external && review::is_comment_rel(r.kind()))
        {
            continue;
        }
        if r.kind() == "customXml" && !r.external && metadata::is_fit_part(&r.target) && fit_part.is_none() {
            fit_part = Some(r.target.as_str());
            continue;
        }
        if !r.external && r.kind() == "customXml" && types.as_ref().and_then(|ct| ct.of(&r.target)) == Some(crate::ink::MIME) {
            if let Some(path) = pkg.canonical(&r.target) {
                if pkg.has(&opc::rels_path(&path)) {
                    return None;
                }
                cache.files.insert(opc::normalize(&path));
                cache.ink_files.insert(path);
            }
            continue;
        }
        if !r.external && r.kind() == "styles" && r.target != STYLES {
            let path = pkg.canonical(&r.target)?;
            if pkg.has(&opc::rels_path(&path)) {
                return None;
            }
            let data = pkg.read_limited(&path, 2 << 20).ok()??;
            let other = Options { doctype: Doctype::Reject, ..Options::default().strict() }.parse(&data).ok()?;
            if other.name != "w:styles" || other.elements().next().is_some() {
                return None;
            }
            cache.files.insert(opc::normalize(&path));
            continue;
        }
        if r.ty.starts_with("urn:") && !r.external {
            continue;
        }
        if roots.accept(r, true)? {
            continue;
        }
        if r.external
            || !matches!(
                (r.kind(), r.target.as_str()),
                ("styles", STYLES)
                    | ("settings", SETTINGS)
                    | ("numbering", NUMBERING)
                    | (
                        "image"
                            | "header"
                            | "footer"
                            | "footnotes"
                            | "endnotes"
                            | "theme"
                            | "chart"
                            | "chartEx"
                            | "diagramData"
                            | "diagramLayout"
                            | "diagramQuickStyle"
                            | "diagramColors",
                        _
                    )
            )
        {
            return None;
        }
    }
    for (name, kind) in [(STYLES, "styles"), (SETTINGS, "settings"), (NUMBERING, "numbering")] {
        if pkg.has(name) != rels.list.iter().any(|r| r.kind() == kind && r.target == name) {
            return None;
        }
    }
    let mut review = review::Review::with_pool(&cache.revision_pool);
    let flavor = if let Some(types) = &types {
        [crate::Flavor::Document, crate::Flavor::Template, crate::Flavor::MacroDocument, crate::Flavor::MacroTemplate]
            .into_iter()
            .find(|flavor| types.of(MAIN) == Some(flavor.main_content_type()))
            .or_else(|| matches!(types.of(MAIN), None | Some("application/xml")).then_some(crate::Flavor::Document))?
    } else {
        crate::Flavor::Document
    };
    let xml = pkg.read(MAIN).ok()??;
    // The strict namespace is declared in the root before any body content.
    const STRICT: &[u8] = b"http://purl.oclc.org/ooxml/wordprocessingml/main";
    review.strict_namespace = xml[..xml.len().min(16 << 10)].windows(STRICT.len()).any(|window| window == STRICT);
    let mut doc = Document::new();
    chunks::mark_files(pkg, &rels, &mut cache.files);
    if rels.first("vbaProject").is_some() {
        vba::load(pkg, &rels, types.as_ref()?, flavor.macros(), &mut cache.files, &mut doc)?;
    }
    if let Some(app) = pkg.read_limited(APP, 256 << 10).ok()?
        && let Some(properties) = metadata::extended_properties(&app)?
    {
        doc.passthrough.insert(document::interop::APP_KEPT.to_owned(), std::sync::Arc::new(properties));
    }

    if custom_properties {
        let xml = pkg.read_limited(metadata::CUSTOM_PROPERTIES, metadata::MAX_CUSTOM_BYTES).ok()??;
        doc.custom_props = metadata::custom_properties(&xml)?;
        cache.files.insert(opc::normalize(metadata::CUSTOM_PROPERTIES));
    }
    if let Some(part) = fit_part {
        let xml = pkg.read_limited(part, metadata::MAX_FIT_BYTES).ok()??;
        doc.fit_state = Some(metadata::fit_state(part, &xml)?);
        cache.files.insert(opc::normalize(part));
    }
    let mut themes = rels.all("theme");
    let theme = if let Some(relation) = themes.next() {
        if themes.next().is_some() || pkg.has(&opc::rels_path(&relation.target)) {
            return None;
        }
        let path = pkg.canonical(&relation.target)?;
        let xml = pkg.read_limited(&path, 1 << 20).ok()??;
        cache.files.insert(opc::normalize(&path));
        let mut theme = theme::decode(&xml)?;
        doc.settings.theme_colors = theme.colors.to_vec();
        cache.drawing_theme = theme.drawing_format.take();
        Some(theme)
    } else {
        None
    };
    let settings_data = pkg.read_limited(SETTINGS, 256 << 10).ok()?;
    review.palette = theme::Palette::new(theme.as_ref(), settings_data.as_deref())?;
    let (styles, builtin_style_sheet) = match pkg.read_limited(STYLES, 4 << 20).ok()? {
        Some(xml) if xml == crate::output::builtin_styles()? => (None, true),
        Some(xml) => match styles::decode_with_mode(&xml, &mut review, copy_preview) {
            Some(data) => (Some(data), false),
            None if malformed_auxiliary(&xml) => (None, false),
            None => return None,
        },
        None => (None, false),
    };
    if let Some((styles, _)) = &styles {
        review.toc_link_styles.extend(
            styles
                .styles
                .iter()
                .filter(|style| style.kind == document::StyleKind::Character && style.name.eq_ignore_ascii_case("Hyperlink"))
                .map(|style| style.id.clone()),
        );
    }
    let mut remaining = MAX_PARAGRAPHS;
    let notes = std::sync::Arc::new(notes::load(pkg, &rels, &mut doc, &mut cache, &mut remaining, &mut review)?);
    cache.note_references = std::sync::Arc::clone(&notes);
    let StoryBlocks { root, blocks: mut body, sections: section_breaks } =
        blocks(&xml, (2, "w:body"), &mut remaining, &mut review, &rels, &mut |object| {
            if matches!(object.name.as_str(), "w:contentPart" | "w:drawing" | "w:pict" | "w:object" | "mc:AlternateContent") {
                cache.objects(object, pkg, &rels, &mut doc)
            } else if matches!(object.name.as_str(), "w:footnoteRef" | "w:endnoteRef") && object.elements().next().is_none() {
                Some(Vec::new())
            } else {
                notes::lookup(object, &notes).map(|note| vec![note])
            }
        })?;
    for r in rels.list.iter().filter(|r| r.ty.starts_with("urn:") && !r.external) {
        if review.extension_ids.contains(&r.id) {
            if pkg.has(&opc::rels_path(&r.target)) {
                return None;
            }
            cache.files.insert(opc::normalize(&r.target));
        } else {
            roots.accept(r, true)?;
        }
    }
    roots.load(pkg, types.as_ref(), &mut doc, &mut cache.files)?;
    if root.name != "w:document" || !parts::document_attrs(&root) {
        return None;
    }
    let mut children = root.elements();
    let mut body_node = children.next()?;
    if body_node.name == "w:background" {
        if let Some(value) = body_node.attr("w:color").filter(|s| *s != "auto") {
            doc.settings.page_color = Some(document::Rgb::parse(value)?);
        }
        if body_node.elements().next().is_some() {
            let bg = body_node.child("v:background")?;
            let fill = bg.child("v:fill")?;
            if body_node.elements().nth(1).is_some() || bg.elements().nth(1).is_some() {
                return None;
            }
            let link = rels.by_id(fill.attr("r:id")?)?;
            if link.external || link.kind() != "image" {
                return None;
            }
            let media = cache.load_image(pkg, &link.target, &mut doc)?;
            let fill_type = fill.attr("type").unwrap_or("tile");
            if !matches!(fill_type, "tile" | "frame") {
                return None;
            }
            doc.settings.page_picture = Some(document::PagePicture {
                image: From::from((media, fill.attr("o:title").unwrap_or_default().into())),
                fill_type: fill_type.into(),
            });
        } else {
            formatting::leaf(body_node, &["w:color"])?;
        }
        body_node = children.next()?;
    }
    // Some producers concatenate bodies. The streaming reader has already
    // appended their paragraphs in order. Only the final body can carry
    // document section settings. Reject any other unconsumed markup.
    for next in children {
        if body_node.name != "w:body" || !body_node.attrs.is_empty() || body_node.elements().next().is_some() {
            return None;
        }
        body_node = next;
    }
    if body_node.name != "w:body" || !body_node.attrs.is_empty() {
        return None;
    }
    for (index, section) in section_breaks {
        let mut props = document::SectionProps::default();
        page::section_with_parts(&section, &mut props, &mut |kind, id| {
            cache.load_story(pkg, &rels, &mut doc, (kind, id), &mut remaining, &mut review)
        })?;
        page::section_revision(&section, &mut props, &mut review)?;
        let document::Block::Text(para) = std::sync::Arc::make_mut(body.get_mut(index)?) else {
            return None;
        };
        para.section = Some(Box::new(props));
    }
    let mut children = body_node.elements();
    if let Some(section) = children.next() {
        // Missing header/footer parts are common after document repair.
        let mut repaired;
        let missing = |node: &Node| matches!(node,Node::El(el) if matches!(el.name.as_str(),"w:headerReference"|"w:footerReference") && el.attr("r:id").and_then(|id|rels.by_id(id)).is_some_and(|r|!r.external && matches!(r.kind(),"header"|"footer") && !pkg.has(&r.target)));
        let section = if section.children.iter().any(missing) {
            repaired = section.clone();
            repaired.children.retain(|node| !missing(node));
            &repaired
        } else {
            section
        };
        let mut section_props = doc.last_section.clone();
        page::section_with_parts(section, &mut section_props, &mut |kind, id| {
            cache.load_story(pkg, &rels, &mut doc, (kind, id), &mut remaining, &mut review)
        })?;
        page::section_revision(section, &mut section_props, &mut review)?;
        doc.last_section = section_props;
    }
    review::load_comments(pkg, &rels, &mut doc, &mut cache, &mut remaining, &mut review)?;
    let settings_links = pkg.rels(SETTINGS).ok()?;
    if settings_links.list.iter().any(|link| link.external && !matches!(link.kind(), "attachedTemplate" | "mailMergeSource")) {
        return None;
    }
    if let Some(part) = crate::mail_merge::load_recipients(&mut doc, pkg, settings_data.as_deref(), &settings_links, types.as_ref())? {
        cache.files.insert(opc::normalize(&part));
    }
    if pkg.has(SETTINGS) {
        cache.files.insert(opc::normalize(&opc::rels_path(SETTINGS)));
    }
    cache.known_unused_images(pkg, &rels, types.as_ref());
    cache.known_unused_stories(pkg, &rels);
    if children.next().is_some() {
        return None;
    }
    doc.settings.compat_mode = None;
    doc.missing_pictures.main = MAIN.into();
    if body.last().is_none_or(|block| block.as_table().is_some()) {
        body.push(para_block(Paragraph::new()));
    }
    doc.body = body;
    if let Some(xml) = pkg.read_limited(NUMBERING, 4 << 20).ok()? {
        let relationships = pkg.rels(NUMBERING).ok()?;
        if relationships.list.iter().any(|edge| edge.external || edge.kind() != "image") {
            return None;
        }
        let definitions = numbering::decode_with_images(&xml, review.palette, |id| {
            let edge = relationships.by_id(id)?;
            cache.load_image(pkg, &edge.target, &mut doc)
        })?;
        cache.files.insert(opc::normalize(&opc::rels_path(NUMBERING)));
        doc.numbering = std::sync::Arc::new(definitions);
    }
    if let Some((styles, aliases)) = styles {
        doc.styles = std::sync::Arc::new(styles);
        styles::remap_blocks(&mut doc.body, &aliases);
        for part in doc.parts.values_mut() {
            styles::remap_blocks(&mut part.blocks, &aliases);
        }
        if !aliases.is_empty() {
            let numbers = std::sync::Arc::make_mut(&mut doc.numbering);
            for level in numbers.abstracts.iter_mut().flat_map(|list| &mut list.levels) {
                styles::remap(&mut level.style, &aliases);
            }
            for (_, level) in numbers.nums.iter_mut().flat_map(|list| &mut list.level_overrides) {
                styles::remap(&mut level.style, &aliases);
            }
        }
    }
    // Fresh Skaf packages use model defaults for omitted table insets.
    // External files without a table style use Word's inherited table rules.
    if !builtin_style_sheet {
        table::resolve_default_margins(&doc.styles, doc.body.iter_mut().chain(doc.parts.values_mut().flat_map(|part| &mut part.blocks)));
    }
    glossary::load(pkg, &rels, types.as_ref(), &mut remaining, &mut cache, &mut doc, &mut review)?;
    // Only an editor that keeps the source bytes for unchanged copies
    // may request a preview with unclaimed package parts.
    if !copy_preview && !cache.all_files_known(pkg, ALLOWED) {
        crate::supplement::collect(pkg, &cache.files, ALLOWED, &mut doc)?;
    }
    let theme_bidi = match settings_data {
        Some(settings) => page::settings(&settings, &mut doc, &settings_links, copy_preview)?,
        None => None,
    };
    if !page::section_margins_fit(&doc) {
        return None;
    }
    if let Some(props) = pkg.read_limited(CORE, 256 << 10).ok()? {
        page::properties(&props, &mut doc)?;
    }
    if matches!(review.numbering, review::Numbering::NeedsResolution) {
        styles::resolve_numbers(&mut doc);
    }
    cache.finish_charts(&mut doc)?;
    cache.finish_drawing_chains(&mut doc);
    if review.field_ranges {
        toc::use_title_markers(&mut doc);
    }
    review.finalize_moves();
    doc.revisions = review.revisions.finish();
    if let Some(theme) = theme {
        theme.apply(&mut doc, theme_bidi.as_deref())?;
    }
    Some(DecodedPackage { doc, types, permissions: review.next_permission, removed_lines: cache.repair_lines.unwrap_or_default() })
}
#[derive(Debug)]
struct Unsupported;
impl From<xml_tree::Error> for Unsupported {
    fn from(_: xml_tree::Error) -> Self {
        Self
    }
}
struct StoryBlocks {
    root: El,
    blocks: Blocks,
    sections: Vec<(usize, El)>,
}

fn blocks(
    xml: &[u8],
    (depth, owner): (usize, &str),
    remaining: &mut usize,
    review: &mut review::Review,
    rels: &opc::Rels,
    picture: &mut impl FnMut(&El) -> Option<Vec<InlineObject>>,
) -> Option<StoryBlocks> {
    let palette = review.palette;
    let story = std::cell::RefCell::new(inline::Story::default());
    let mut parse = BlockReader {
        blocks: Vec::new(),
        sections: Vec::new(),
        allow_sections: owner == "w:body",
        cap_at: None,
        remaining,
        review,
        paragraph: |node: &El, review: &mut review::Review| story.borrow_mut().paragraph(node, picture, review, rels),
    };
    let ns = Canonical { attr_value: Some(&table_markup::requirement), ..Canonical::new(parts::PREFIXES) };
    let mut options = Options::canonical(&ns).strict();
    options.doctype = Doctype::Reject;
    let mut root = options
        .parse_matching_children::<Unsupported>(
            xml,
            depth,
            owner,
            |name| {
                matches!(
                    name,
                    "w:moveToRangeStart"
                        | "w:moveFromRangeStart"
                        | "w:moveToRangeEnd"
                        | "w:moveFromRangeEnd"
                        | "m:oMath"
                        | "m:oMathPara"
                        | "w:customXml"
                        | "w:p"
                        | "w:tbl"
                        | "w:sdt"
                        | "w:altChunk"
                        | "w:commentRangeStart"
                        | "w:commentRangeEnd"
                        | "w:bookmarkStart"
                        | "w:bookmarkEnd"
                        | "w:permStart"
                        | "w:permEnd"
                )
            },
            |mut node| match node.name.as_str() {
                "w:p" if matches!(owner, "w:hdr" | "w:ftr") => {
                    // A header cannot create sections or recursively select another header.
                    take_section(&mut node);
                    palette.resolve(&mut node);
                    parse.block(&mut node, 0).ok_or(Unsupported)
                }
                "w:moveToRangeStart" | "w:moveFromRangeStart" | "w:moveToRangeEnd" | "w:moveFromRangeEnd" => {
                    story.borrow_mut().move_range(&node, parse.review).ok_or(Unsupported)
                }
                "w:altChunk" => {
                    *parse.remaining = parse.remaining.checked_sub(1).ok_or(Unsupported)?;
                    parse.blocks.extend(chunks::stage(&node, rels));
                    Ok(())
                }
                "w:commentRangeStart" | "w:commentRangeEnd" | "w:bookmarkStart" | "w:bookmarkEnd" | "w:permStart" | "w:permEnd" => {
                    *parse.remaining = parse.remaining.checked_sub(1).ok_or(Unsupported)?;
                    if let Some(document::Block::Text(last)) = parse.blocks.last_mut().and_then(std::sync::Arc::get_mut) {
                        story.borrow_mut().finish_instructions(last).ok_or(Unsupported)?;
                    }
                    let p = (parse.paragraph)(&range_wrapper(node), parse.review).ok_or(Unsupported)?;
                    parse.blocks.push(chunks::boundary(p));
                    Ok(())
                }
                _ => {
                    if matches!(node.name.as_str(), "w:tbl" | "w:customXml" | "w:sdt") {
                        table_markup::expand(&mut node, 0).ok_or(Unsupported)?;
                    }
                    palette.resolve(&mut node);
                    parse.block(&mut node, 0).ok_or(Unsupported)
                }
            },
        )
        .ok()?;
    palette.resolve(&mut root);
    let BlockReader { mut blocks, sections, .. } = parse;
    let mut story = story.into_inner();
    if let Some(document::Block::Text(last)) = blocks.last_mut().and_then(std::sync::Arc::get_mut) {
        story.finish_instructions(last)?;
    }
    story.finished().then_some(StoryBlocks { root, blocks, sections })
}

struct BlockReader<'a, F> {
    blocks: Blocks,
    sections: Vec<(usize, El)>,
    allow_sections: bool,
    cap_at: Option<usize>,
    remaining: &'a mut usize,
    review: &'a mut review::Review,
    paragraph: F,
}

impl<F: FnMut(&El, &mut review::Review) -> Option<Paragraph>> BlockReader<'_, F> {
    fn block(&mut self, node: &mut El, depth: usize) -> Option<()> {
        match node.name.as_str() {
            "w:bookmarkStart" | "w:bookmarkEnd" | "w:permStart" | "w:permEnd" if depth > 0 => {
                *self.remaining = self.remaining.checked_sub(1)?;
                let wrapped = range_wrapper(std::mem::replace(node, El::new("w:p")));
                self.blocks.push(para_block((self.paragraph)(&wrapped, self.review)?));
            }
            "w:customXml" if node.attrs.is_empty() && depth < controls::MAX_DEPTH => {
                for child in node.elements_mut() {
                    self.block(child, depth + 1)?;
                }
            }
            "m:oMath" | "m:oMathPara" => {
                *self.remaining = self.remaining.checked_sub(1)?;
                let wrapped = range_wrapper(std::mem::replace(node, El::new("w:p")));
                self.blocks.push(para_block((self.paragraph)(&wrapped, self.review)?));
            }
            "w:tbl" => {
                let (before, after) = table::take_edge_markers(node)?;
                self.table_boundaries(before)?;
                self.blocks.push(table::decode(node, self.remaining, 0, self.review, &mut self.paragraph)?);
                self.table_boundaries(after)?;
            }
            "w:p" => {
                let section = take_section(node);
                *self.remaining = self.remaining.checked_sub(1)?;
                let mut paragraph = (self.paragraph)(node, self.review)?;
                let previous_cap = self.cap_at.take();
                if depth == 0 && paragraph.props.drop_cap.is_some() {
                    self.cap_at = Some(self.blocks.len() + 1);
                }
                if depth == 0
                    && previous_cap == Some(self.blocks.len())
                    && paragraph.props.drop_cap.is_none()
                    && paragraph.props.frame.is_none()
                    && self.sections.last().is_none_or(|(idx, _)| *idx + 1 != self.blocks.len())
                    && self.blocks.last().and_then(|b| b.as_para()).is_some_and(|p| {
                        p.props.drop_cap.is_some()
                            && p.objects.is_empty()
                            && !p.text.is_empty()
                            && p.text.len() <= 256
                            && p.props.style.is_none()
                            && p.mark.is_empty()
                    })
                {
                    let document::Block::Text(mut cap) = std::sync::Arc::unwrap_or_clone(self.blocks.pop()?) else {
                        return None;
                    };
                    let base = paragraph.runs.first().and_then(|r| r.props.font.clone());
                    let first = cap.runs.first().and_then(|r| r.props.font.clone());
                    if base != first {
                        paragraph.props.drop_cap_font = first.clone();
                        for run in &mut cap.runs {
                            if run.props.font == first {
                                run.props.font.clone_from(&base);
                            }
                        }
                    }
                    paragraph.props.drop_cap = cap.props.drop_cap;
                    paragraph.props.drop_cap_distance = cap.props.drop_cap_distance;
                    paragraph.props.drop_cap_margin = cap.props.drop_cap_margin;
                    cap.props = std::mem::take(&mut paragraph.props);
                    cap.mark = std::mem::take(&mut paragraph.mark);
                    cap.append(paragraph);
                    paragraph = cap;
                }
                if let Some(section) = section {
                    if !self.allow_sections || self.sections.len() == 4096 {
                        return None;
                    }
                    self.sections.push((self.blocks.len(), section));
                }
                self.blocks.push(para_block(paragraph));
            }
            "w:sdt" if depth < controls::MAX_DEPTH => {
                // A block control with no content still needs an editable insertion point.
                if node.child("w:sdtContent").is_none() && node.child("w:sdtPr").is_some() {
                    node.children.push(Node::El(El::new("w:sdtContent")));
                }
                let (mut control, _) = controls::read(node, true)?;
                let content = node.children.iter_mut().find_map(|child| match child {
                    Node::El(el) if el.name == "w:sdtContent" => Some(el),
                    _ => None,
                })?;
                let at = self.blocks.len();
                for child in &mut content.children {
                    match child {
                        Node::El(el) => self.block(el, depth + 1)?,
                        Node::Text(text) if text.trim().is_empty() => (),
                        Node::Comment(_) | Node::Pi { .. } => (),
                        _ => return None,
                    }
                }
                if self.blocks.len() == at {
                    *self.remaining = self.remaining.checked_sub(1)?;
                    self.blocks.push(para_block(Paragraph::default()));
                }
                if control.showing_placeholder
                    && let Some(para) = self.blocks.get(at)?.as_para()
                {
                    control.placeholder_text = controls::placeholder(&para.text);
                }
                let has_section = self.sections.last().is_some_and(|(index, _)| *index >= at);
                let section_heading = has_section && self.sections.last().is_some_and(|(index, _)| *index == at);
                if !toc::absorbs_control(&control, &self.blocks[at..], has_section, section_heading && self.allow_sections) {
                    controls::wrap_blocks(&mut self.blocks, at, control)?;
                }
            }
            _ => return None,
        }
        Some(())
    }

    fn table_boundaries(&mut self, records: Vec<Node>) -> Option<()> {
        if records.is_empty() {
            return Some(());
        }
        *self.remaining = self.remaining.checked_sub(records.len())?;
        let paragraph = El { children: records, ..El::new("w:p") };
        self.blocks.push(chunks::boundary((self.paragraph)(&paragraph, self.review)?));
        Some(())
    }
}

fn range_wrapper(node: El) -> El {
    let mut paragraph = El::new("w:p");
    paragraph.children.push(Node::El(node));
    paragraph
}

fn take_section(para: &mut El) -> Option<El> {
    let Some(Node::El(properties)) = para.children.iter_mut().find(|node| matches!(node, Node::El(_))) else {
        return None;
    };
    if properties.name != "w:pPr" {
        return None;
    }
    let index = properties.children.iter().position(|node| matches!(node, Node::El(el) if el.name == "w:sectPr"))?;
    let Node::El(section) = properties.children.remove(index) else {
        return None;
    };
    Some(section)
}

pub(super) fn latent_styles(node: &El) -> Option<String> {
    if node.name != "w:latentStyles"
        || node.attrs.iter().any(|(name, _)| {
            !matches!(name.as_str(), "w:count" | "w:defLockedState" | "w:defUIPriority" | "w:defSemiHidden" | "w:defUnhideWhenUsed" | "w:defQFormat")
        })
    {
        return None;
    }
    for (index, item) in node.elements().enumerate() {
        if index >= 4096 || item.name != "w:lsdException" {
            return None;
        }
        formatting::leaf(item, &["w:name", "w:locked", "w:uiPriority", "w:semiHidden", "w:unhideWhenUsed", "w:qFormat"])?;
        item.attr("w:name")?;
    }
    let fragment = node.to_xml();
    (fragment.len() <= 512 << 10).then_some(fragment)
}

fn toggle(v: Option<&str>) -> Option<bool> {
    match v {
        None | Some("1" | "true" | "on") => Some(true),
        Some("0" | "false" | "off") => Some(false),
        _ => None,
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use archive::{Compression, Writer};
    fn package(body: &str) -> Vec<u8> {
        let mut w = Writer::new();
        let xml = format!(r#"<w:document xmlns:w="{NS}"><w:body>{body}</w:body></w:document>"#);
        w.add(MAIN, xml.as_bytes(), Compression::Deflated).unwrap();
        w.finish().unwrap()
    }

    #[test]
    fn an_empty_grid_is_inferred_only_once() {
        let data = |grid: &str| package(&format!("<w:tbl>{grid}<w:tr><w:tc><w:p/></w:tc><w:tc><w:p/></w:tc></w:tr></w:tbl>"));
        let doc = read(&data("<w:tblGrid/>")).unwrap();
        assert_eq!(doc.body[0].as_table().unwrap().grid.len(), 2);
        assert!(read(&data("<w:tblGrid/><w:tblGrid/>")).is_none());
    }

    #[test]
    fn prior_mark_retains_its_own_revision_after_editing() {
        let bytes = package(
            r#"<w:p><w:pPr><w:rPr><w:del w:id="1" w:author="Editor"/>
            <w:rPrChange w:id="2" w:author="Reviewer"><w:rPr><w:ins w:id="3" w:author="Author"/>
            <w:b/></w:rPr></w:rPrChange></w:rPr></w:pPr><w:r><w:t>Draft</w:t></w:r></w:p>"#,
        );
        let mut doc = read(&bytes).unwrap();
        doc.body.extend(Document::from_text("Next").body);
        for _ in 0..2 {
            let mark = &doc.body[0].as_para().unwrap().mark;
            assert_eq!(doc.revisions[mark.del.unwrap() as usize].author, "Editor");
            assert!(mark.ins.is_none());
            let change = mark.fmt_change.as_ref().unwrap();
            assert_eq!(doc.revisions[change.edit.revision as usize].author, "Reviewer");
            assert_eq!(doc.revisions[change.edit.previous.ins.unwrap() as usize].author, "Author");
            assert!(change.edit.previous.del.is_none());
            assert_eq!(change.edit.previous.bold, Some(true));
            let out = crate::output::write_as(&doc, crate::Flavor::Document).unwrap().unwrap();
            doc = read(&out).unwrap();
        }
    }

    #[test]
    fn invalid_prior_mark_does_not_become_editable() {
        for inner in [
            r#"<w:ins w:id="1" w:author="A"/><w:ins w:id="2" w:author="B"/>"#,
            r#"<w:del w:id="2" w:author="B"><w:r/></w:del>"#,
            r#"<w:ins w:id="3"/>"#,
        ] {
            let bytes = package(&format!(
                r#"<w:p><w:pPr><w:rPr><w:rPrChange w:id="0" w:author="A"><w:rPr>{inner}</w:rPr></w:rPrChange></w:rPr></w:pPr></w:p>"#
            ));
            assert!(read(&bytes).is_none());
        }
    }

    #[test]
    fn revised_style_keeps_utc_and_original_format() {
        use document::{Revision, RevisionKind, props::PropChange};
        let mut document = Document::from_text("Heading");
        let style = std::sync::Arc::make_mut(&mut document.styles).get_mut("Heading1").unwrap();
        style.chr_change = PropChange::boxed(0, style.chr.clone());
        style.chr.bold = Some(true);
        document.revisions.push(Revision::made_at(RevisionKind::Format, "Jamie", "2026-04-10T08:00:00", "2026-04-10T15:00:00Z"));
        let bytes = crate::output::write_as(&document, crate::Flavor::Document).unwrap().unwrap();
        let loaded = read(&bytes).unwrap();
        let heading = loaded.styles.get("Heading1").unwrap();
        assert_eq!(heading.chr.bold, Some(true));
        assert_eq!(heading.chr_change, document.styles.get("Heading1").unwrap().chr_change);
        assert_eq!(loaded.revisions, document.revisions);
    }

    #[test]
    fn drop_cap_joins_only_its_immediate_paragraph() {
        let data = package(
            r#"<w:p><w:pPr><w:framePr w:dropCap="drop" w:lines="2"/></w:pPr><w:r><w:t>O</w:t></w:r></w:p><w:p><w:r><w:t>ne</w:t></w:r></w:p><w:p><w:r><w:t>Two</w:t></w:r></w:p>"#,
        );
        let mut doc = read(&data).unwrap();
        for _ in 0..2 {
            assert_eq!(doc.body.len(), 2);
            assert_eq!(doc.body[0].as_para().unwrap().text, "One");
            assert_eq!(doc.body[1].as_para().unwrap().text, "Two");
            doc = read(&crate::output::write_as(&doc, crate::Flavor::Document).unwrap().unwrap()).unwrap();
        }
    }

    #[test]
    fn paragraph_distances_keep_the_full_unsigned_range() {
        let bytes = package(r#"<w:p><w:pPr><w:spacing w:before="65535" w:after="1in"/><w:ind w:left="32768" w:hanging="65534"/></w:pPr></w:p>"#);
        let doc = read(&bytes).unwrap();
        let bytes = crate::output::write_as(&doc, crate::Flavor::Document).unwrap().unwrap();
        let reopened = read(&bytes).unwrap();
        for d in [&doc, &reopened] {
            let props = &d.body[0].as_para().unwrap().props;
            assert_eq!((props.space_before, props.space_after), (Some(3276.75), Some(72.)));
            assert_eq!((props.indent_left, props.indent_first), (Some(-1638.4), Some(-3276.7)));
        }
        for invalid in ["NaNpt", "infcm", "1e80mm", "-5", "0文"] {
            let xml = format!(r#"<w:p><w:pPr><w:spacing w:before="{invalid}"/></w:pPr></w:p>"#);
            assert!(read(&package(&xml)).is_none());
        }
    }

    #[test]
    fn formula_revision_keeps_both_sides_of_the_edit() {
        let bytes = package(
            r#"<w:p><w:r><w:fldChar w:fldCharType="begin"/><w:instrText>=2+3</w:instrText><w:fldChar w:fldCharType="separate"/><w:t>USD </w:t></w:r><w:del w:id="42" w:author="Edit"><w:r><w:delText>4</w:delText></w:r></w:del><w:ins w:id="43" w:author="Edit"><w:r><w:t>5</w:t></w:r></w:ins><w:r><w:fldChar w:fldCharType="end"/></w:r></w:p>"#,
        );
        let mut doc = read(&bytes).expect("native formula import");
        for _ in 0..2 {
            let p = doc.body[0].as_para().unwrap();
            assert!(matches!(p.objects.as_slice(),[InlineObject::FieldStart{instr,..},InlineObject::FieldEnd] if instr=="=2+3"));
            assert_eq!(p.text.replace(document::para::OBJ, ""), "USD 45");
            assert!(p.props_of_char(p.text.find('4').unwrap()).del.is_some());
            assert!(p.props_of_char(p.text.find('5').unwrap()).ins.is_some());
            let bytes = crate::output::write_as(&doc, crate::Flavor::Document).unwrap().expect("native formula export");
            doc = read(&bytes).expect("native formula reopen");
        }
    }

    #[test]
    fn picture_corrections_do_not_change_the_embedded_bytes() {
        use document::{CharProps, StoryRef, picfx::PicFx};
        let mut doc = Document::new();
        let media = doc.add_media(vec![1, 2, 3, 4], "png");
        let fx = PicFx::new(-25000, 33000, 76000);
        let p = doc.para_mut(StoryRef::Body, &document::Path::top(0)).unwrap();
        p.push_object(
            InlineObject::Image { media: media.clone(), w: 12., h: 6., fx, float: Default::default(), crop: [0.; 4], alt: String::new(), ole: None },
            &CharProps::default(),
        );
        let bytes = crate::output::write_as(&doc, crate::Flavor::Document).unwrap().expect("native picture export");
        let copy = read(&bytes).expect("native picture reopen");
        assert_eq!(copy.media[&media].as_slice(), [1, 2, 3, 4]);
        assert!(matches!(&copy.body[0].as_para().unwrap().objects[0],InlineObject::Image{fx:got,..} if *got==fx));
    }

    #[test]
    fn native_reader_keeps_nested_control_boundaries_and_section_breaks() {
        use document::{ControlKind, StoryRef, section::SectionStart};

        let bytes = package(
            r#"<w:sdt><w:sdtPr><w:id w:val="1"/><w:alias w:val="Block"/></w:sdtPr><w:sdtContent>
                <w:p><w:sdt><w:sdtPr><w:id w:val="2"/><w:text w:multiLine="1"/></w:sdtPr><w:sdtContent>
                    <w:r><w:t>Nested name</w:t></w:r>
                </w:sdtContent></w:sdt></w:p>
                <w:p><w:pPr><w:sectPr><w:type w:val="continuous"/><w:pgMar w:left="1000"/></w:sectPr></w:pPr><w:r><w:t>End of section</w:t></w:r></w:p>
            </w:sdtContent></w:sdt><w:p><w:r><w:t>Outside</w:t></w:r></w:p>"#,
        );
        let direct = read(&bytes).expect("native importer");
        assert_eq!(direct.plain_text(StoryRef::Body), "Nested name\nEnd of section\nOutside");
        let sections = direct.sections();
        assert_eq!(sections[0].1.start, SectionStart::Continuous);
        assert_eq!(sections[0].1.margin_left, 50.0);
        let controls = direct.control_ranges(StoryRef::Body);
        assert_eq!(controls.len(), 2);
        let outer = controls.iter().find(|range| range.control.id == Some(1)).unwrap();
        let inner = controls.iter().find(|range| range.control.id == Some(2)).unwrap();
        assert!(outer.control.block);
        assert_eq!(inner.control.kind, ControlKind::Text { multi_line: true });
        assert_eq!(direct.control_text(outer), "Nested name\nEnd of section");
        assert_eq!(direct.control_text(inner), "Nested name");
    }
    #[test]
    fn native_chart_packages_remain_editable() {
        use document::{
            CharProps,
            chart::{ChartSpec, ChartType},
            graphic::Graphic,
        };
        use std::sync::Arc;

        let mut doc = Document::new();
        let mut paragraph = Paragraph::new();
        let graphic = Arc::new(Graphic { chart: Some(Arc::new(ChartSpec::sample(ChartType::Line))), ..Default::default() });
        paragraph.push_object(
            InlineObject::Graphic { graphic, w: 240., h: 180., alt: "Trip counts".into(), float: Default::default() },
            &CharProps::default(),
        );
        doc.body = vec![para_block(paragraph)];
        let bytes = crate::output::write_as(&doc, crate::Flavor::Document).unwrap().expect("native export");
        let saved = read(&bytes).expect("native import");
        let InlineObject::Graphic { graphic, .. } = &saved.body[0].as_para().unwrap().objects[0] else { panic!("chart disappeared") };
        assert_eq!(graphic.chart.as_ref().unwrap().kind, ChartType::Line);
        assert!(!graphic.items.is_empty());
        assert!(graphic.source.is_none());
        assert!(crate::output::write_as(&saved, crate::Flavor::Document).unwrap().is_some());
    }
    fn stable_package(model: &Document) {
        let saved = crate::write(model).expect("write normalized package");
        let next = read(&saved).expect("reopen normalized package");
        assert_eq!(model, &next);
    }

    #[test]
    fn direct_review_and_hyperlinks_match_existing_editor_state() {
        use document::{CharProps, Comment, PartKind, Revision, RevisionKind, props::LinkHistory};
        let mut doc = Document::new();
        doc.settings.track_changes = true;
        doc.revisions = vec![
            Revision::made_at(RevisionKind::Insert, "Alice", "2026-03-01T12:15:00", "2026-03-01T20:15:00Z"),
            Revision::new(RevisionKind::Delete, "Bob", "2026-03-02T20:15:00Z"),
        ];
        let mut para = Paragraph::new();
        para.push_object(InlineObject::CommentStart { id: 0 }, &CharProps::default());
        para.push_text(
            "new text",
            &CharProps {
                ins: Some(0),
                link: Some("https://example.org/docs#top".into()),
                link_tooltip: Some("Open docs".into()),
                link_location: Some("Chapter 2".into()),
                link_history: Some(LinkHistory::Off),
                ..Default::default()
            },
        );
        para.push_text("older text", &CharProps { ins: Some(0), del: Some(1), ..Default::default() });
        para.push_object(InlineObject::CommentEnd { id: 0 }, &CharProps::default());
        doc.body = vec![para_block(para)];
        for (id, parent, text) in [(0, None, "Read this"), (1, Some(0), "Reviewed")] {
            let part = doc.add_part(PartKind::Comment, vec![para_block(Paragraph::with_text(text, CharProps::default()))]);
            doc.comments.insert(
                id,
                Comment {
                    part,
                    parent,
                    author: "Alex".into(),
                    date_utc: Some("2026-03-02T12:15:00Z".into()),
                    resolved: parent.is_none(),
                    durable_id: Some(format!("{:08X}", id + 1)),
                    ..Default::default()
                },
            );
        }
        let bytes = crate::output::write_as(&doc, crate::Flavor::Document).unwrap().expect("native export");
        let local = read(&bytes).expect("native import");
        assert!(local.settings.track_changes);
        assert_eq!(local.revisions, doc.revisions);
        assert_eq!(local.body, doc.body);
        assert_eq!(local.comments, doc.comments);
        assert_eq!(local.parts, doc.parts);
        stable_package(&local);
    }

    #[test]
    fn core_properties_and_default_page_settings_round_trip() {
        let mut input = Document::from_text("News & events\nCalendar");
        input.core.title = "Autumn <edition>".into();
        input.core.creator = "Office".into();
        input.last_section.margin_left = 53.;
        let bytes = crate::write(&input).unwrap();
        let local = read(&bytes).expect("ordinary Skaf files should use direct import");
        assert_eq!(local.core, input.core);
        assert_eq!(local.body, input.body);
        assert_eq!(local.last_section, input.last_section);
        stable_package(&local);
    }
    #[test]
    fn header_and_body_share_one_image_after_import() {
        use document::{Block, CharProps, PartKind};
        use std::sync::Arc;

        let mut source = Document::from_text("Photo");
        let id = source.add_part(PartKind::Header, vec![para_block(Paragraph::with_text("Header", CharProps::default()))]);
        source.last_section.headers.default = Some(id);
        let bytes = b"\x89PNG\r\n\x1a\nplaceholder";
        let key = source.add_media(bytes.to_vec(), "png");
        let photo = InlineObject::Image {
            media: key,
            w: 72.,
            h: 36.,
            alt: "A picture".into(),
            float: Default::default(),
            crop: [0.; 4],
            fx: Default::default(),
            ole: None,
        };
        let Block::Text(body) = Arc::make_mut(&mut source.body[0]) else { panic!("body paragraph") };
        body.push_object(photo.clone(), &CharProps::default());
        let Block::Text(header) = Arc::make_mut(&mut source.parts.get_mut(&id).unwrap().blocks[0]) else { panic!("header paragraph") };
        header.push_object(photo, &CharProps::default());
        let package = crate::write(&source).unwrap();
        let direct = read(&package).expect("supported image and header should open directly");
        assert_eq!(direct.parts, source.parts);
        assert_eq!(direct.body, source.body);
        assert_eq!(direct.last_section, source.last_section);
        assert_eq!(direct.media.len(), 1);
        stable_package(&direct);
    }
    #[test]
    fn a_custom_paragraph_style_and_list_reopen_together() {
        use document::{Block, ParaProps, Style, numbering::ListKind, props::NumRef};
        use std::sync::Arc;
        let mut source = Document::from_text("An item");
        Arc::make_mut(&mut source.styles).upsert(Style {
            id: "ListTitle".into(),
            name: "List title".into(),
            based_on: Some("Normal".into()),
            para: ParaProps { space_after: Some(6.), ..Default::default() },
            ..Default::default()
        });
        let num = Arc::make_mut(&mut source.numbering).add_list(ListKind::Bullet);
        let Block::Text(body) = Arc::make_mut(&mut source.body[0]) else { panic!("body paragraph") };
        body.props.style = Some("ListTitle".into());
        body.props.numbering = Some(NumRef::new(num, 0));
        let package = crate::write(&source).unwrap();
        let direct = read(&package).expect("custom style and list should open directly");
        assert_eq!(direct.body, source.body);
        assert_eq!(direct.styles.get("ListTitle"), source.styles.get("ListTitle"));
        assert_eq!(direct.numbering, source.numbering);
        stable_package(&direct);
    }
    #[test]
    fn footnote_text_and_reference_keep_their_part_id() {
        use document::{Block, CharProps, PartKind, para::NoteKind};
        use std::sync::Arc;

        let mut source = Document::from_text("With a footnote.");
        let id = source.add_part(PartKind::Footnote, vec![para_block(Paragraph::with_text("Footnote", CharProps::default()))]);
        let Block::Text(body) = Arc::make_mut(&mut source.body[0]) else { panic!("body paragraph") };
        body.push_object(InlineObject::NoteRef { kind: NoteKind::Footnote, id, custom: String::new() }, &CharProps::default());
        let package = crate::write(&source).unwrap();
        let direct = read(&package).expect("supported notes should open directly");
        let note = &direct.parts[&id];
        assert_eq!(note.kind, PartKind::Footnote);
        let paragraph = note.blocks[0].as_para().unwrap();
        assert_eq!(paragraph.text, "\u{fffc}Footnote");
        assert_eq!(direct.body[0].as_para().unwrap().objects, source.body[0].as_para().unwrap().objects);
        stable_package(&direct);
    }
    #[test]
    fn fit_history_and_scalar_custom_properties_reopen_directly() {
        use document::{CustomProp, FitState};

        let mut source = Document::from_text("Proposal");
        source.fit_state =
            Some(FitState { cum_delta: 1.5, cum_space: 0.92, original_font_locations: [("header<&>1".into(), 14.)].into(), ..FitState::default() });
        for (name, kind, value, target) in [
            ("Owner & editor", "lpwstr", "A < B & C", Some("Owner")),
            ("Approved", "bool", "true", None),
            ("Priority", "i4", "27", None),
            ("Units", "r8", "1.25", None),
        ] {
            source.custom_props.push(CustomProp {
                name: name.into(),
                kind: kind.into(),
                value: value.into(),
                link_target: target.map(str::to_owned),
                ..Default::default()
            });
        }
        let bytes = crate::output::write_as(&source, crate::Flavor::Document).unwrap().expect("local writer");
        let direct = read(&bytes).expect("fit data and scalar properties should open directly");
        assert_eq!(direct.custom_props, source.custom_props);
        assert_eq!(direct.fit_state, source.fit_state);
        stable_package(&direct);
        assert!(direct.passthrough.is_empty());
    }

    #[test]
    fn typed_custom_vectors_round_trip_and_extended_fit_items_take_the_fallback() {
        use opc::{PackageOut, RelsOut};

        let main = format!(r#"<w:document xmlns:w="{NS}"><w:body><w:p><w:r><w:t>Text</w:t></w:r></w:p></w:body></w:document>"#);
        let mut root = RelsOut::default();
        root.add("officeDocument", MAIN, false);
        root.add("custom-properties", metadata::CUSTOM_PROPERTIES, false);
        let mut package = PackageOut::default();
        package.xml_part(MAIN, crate::Flavor::Document.main_content_type(), main.as_bytes().to_vec());
        package.rels("", &root);
        package.xml_part(metadata::CUSTOM_PROPERTIES, "application/vnd.openxmlformats-officedocument.custom-properties+xml",
            br#"<Properties xmlns="http://schemas.openxmlformats.org/officeDocument/2006/custom-properties" xmlns:vt="http://schemas.openxmlformats.org/officeDocument/2006/docPropsVTypes"><property fmtid="{D5CDD505-2E9C-101B-9397-08002B2CF9AE}" pid="2" name="Data"><vt:vector size="1" baseType="lpwstr"><vt:lpwstr>Value</vt:lpwstr></vt:vector></property></Properties>"#.to_vec(),
        );
        let bytes = package.finish().unwrap();
        let mut imported = read(&bytes).unwrap();
        assert_eq!(imported.custom_props[0].kind, "raw");
        let saved = crate::output::write_as(&imported, crate::Flavor::Document).unwrap().unwrap();
        assert_eq!(read(&saved).unwrap().custom_props, imported.custom_props);
        for malformed in [
            r#"<vt:vector size="2" baseType="lpwstr"><vt:lpwstr>x</vt:lpwstr></vt:vector>"#,
            r#"<vt:vector size="1" baseType="lpwstr"><other/></vt:vector>"#,
            r#"<!DOCTYPE x><vt:vector size="0" baseType="lpwstr"/>"#,
        ] {
            imported.custom_props[0].value = malformed.to_owned();
            assert!(crate::output::write_as(&imported, crate::Flavor::Document).unwrap().is_none());
        }

        let mut root = RelsOut::default();
        root.add("officeDocument", MAIN, false);
        let mut relationships = RelsOut::default();
        relationships.add("customXml", &format!("../{}", metadata::FIT), false);
        let mut package = PackageOut::default();
        package.xml_part(MAIN, crate::Flavor::Document.main_content_type(), main.as_bytes().to_vec());
        package.rels("", &root);
        package.rels(MAIN, &relationships);
        package.xml_part(
            metadata::FIT,
            "application/xml",
            br#"<skafDocsFit xmlns="urn:skaf-docs:fit" kind="skaf-docs-fit-v1"><fitState>{}</fitState><future/></skafDocsFit>"#.to_vec(),
        );
        assert!(read(&package.finish().unwrap()).is_none());
    }
    #[test]
    fn table_between_paragraphs_keeps_unicode_and_header_flags() {
        use document::{Block, Cell, Table};
        let mut d = Document::from_text("Before\nAfter");
        let mut t = Table::new(2, 2, 180.);
        t.rows[0].cells[0] = Cell::with_text("A & B");
        t.rows[1].cells[1] = Cell::with_text("Δ");
        t.rows[0].props.header = true;
        d.body.insert(1, std::sync::Arc::new(Block::Grid(t)));
        let bytes = crate::write(&d).unwrap();
        let ours = read(&bytes).expect("simple tables should import directly");
        assert_eq!(ours.body, d.body);
        stable_package(&ours);
    }
    #[test]
    fn styled_runs_tabs_and_unicode_survive_a_second_import() {
        for body in [
            "<w:p/>",
            "<w:p><w:r><w:t>Hello</w:t></w:r><w:r><w:t>世界</w:t></w:r></w:p><w:p/>",
            r#"<w:p><w:pPr><w:keepNext/><w:jc w:val="center"/></w:pPr><w:r><w:rPr><w:b/><w:i w:val="false"/><w:color w:val="112233"/><w:sz w:val="28"/><w:u w:val="double"/></w:rPr><w:t>Title &amp; more</w:t></w:r></w:p>"#,
            r#"<w:p><w:r><w:t xml:space="preserve"> A </w:t><w:tab/><w:t>B</w:t><w:br/><w:softHyphen/><w:noBreakHyphen/></w:r></w:p>"#,
            r#"<w:p><w:pPr><w:rPr><w:i/></w:rPr></w:pPr><w:r><w:rPr><w:bCs/><w:iCs/><w:szCs w:val="26"/><w:strike/><w:rtl/><w:noProof/><w:vanish/></w:rPr><w:t>שלום</w:t></w:r></w:p>"#,
        ] {
            let bytes = package(body);
            let local = read(&bytes).unwrap();
            let saved = crate::write(&local).unwrap();
            let second = read(&saved).unwrap();
            assert_eq!(local.body, second.body, "{body}");
            assert_eq!(local.last_section, second.last_section);
            assert_eq!(local.missing_pictures.main, second.missing_pictures.main);
            assert_eq!(local.styles, second.styles);
        }
    }
    #[test]
    fn unsupported_markup_never_returns_partial_text() {
        for suffix in ["<w:sectPr><w:headerReference/></w:sectPr>", "<w:p><w:r><w:drawing/></w:r></w:p>", "<w:tbl/>", "<w:p><w:fldSimple/></w:p>"] {
            assert!(read(&package(&format!("<w:p><w:r><w:t>Before</w:t></w:r></w:p>{suffix}"))).is_none());
        }
    }
}

#[cfg(test)]
mod header_tests {
    use super::*;

    #[test]
    fn header_and_footer_accept_known_drawing_extensions() {
        let relationships = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
        for (kind, root) in [("header", "hdr"), ("footer", "ftr")] {
            let part = format!("word/{kind}1.xml");
            let xml = format!(
                r#"<w:document xmlns:w="{NS}" xmlns:r="{relationships}"><w:body><w:p/><w:sectPr><w:{kind}Reference w:type="default" r:id="band"/></w:sectPr></w:body></w:document>"#
            );
            let rels = format!(
                r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="band" Type="{relationships}/{kind}" Target="{kind}1.xml"/></Relationships>"#
            );
            let package = |ext: &str| {
                let band = format!(
                    r#"<w:{root} xmlns:w="{NS}" xmlns:mc="http://schemas.openxmlformats.org/markup-compatibility/2006" xmlns:w14="http://schemas.microsoft.com/office/word/2010/wordml" xmlns:wp14="http://schemas.microsoft.com/office/word/2010/wordprocessingDrawing" mc:Ignorable="w14 {ext}"><w:p><w:r><w:t>Budget</w:t></w:r></w:p></w:{root}>"#
                );
                opc::zip_entries(&[
                    (MAIN.into(), xml.as_bytes().to_vec()),
                    ("word/_rels/document.xml.rels".into(), rels.as_bytes().to_vec()),
                    (part.clone(), band.into_bytes()),
                ])
                .unwrap()
            };
            let doc = read_with_options(&package("wp14"), &Default::default()).unwrap();
            let saved = crate::output::write_as(&doc, crate::Flavor::Document).unwrap().unwrap();
            let back = read_with_options(&saved, &Default::default()).unwrap();
            assert!(back.parts.values().any(|story| story.blocks.iter().any(|b| b.as_para().is_some_and(|p| p.text == "Budget"))));
            assert!(read_with_options(&package("unexpected"), &Default::default()).is_none());
        }
    }
}
