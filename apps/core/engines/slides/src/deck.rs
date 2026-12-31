use std::collections::BTreeMap;

use opc::{LazyPackage, Rel, Rels};
use xml_tree::{Canonical, El, Node};

use crate::{
    Error, MAX_PACKAGE_BYTES, MAX_SLIDES, OOXML, PACKAGE_LIMITS, PresentationEditor, ShapeBounds,
};

const RELS: Canonical<'static> = Canonical::new(&[("rel", opc::NS_RELATIONSHIPS)]);
const TYPES: Canonical<'static> = Canonical::new(&[("ct", opc::NS_CONTENT_TYPES)]);
const SLIDE_TYPE: &str = "application/vnd.openxmlformats-officedocument.presentationml.slide+xml";
const NOTES_TYPE: &str =
    "application/vnd.openxmlformats-officedocument.presentationml.notesSlide+xml";
const STRICT_P: &str = "http://purl.oclc.org/ooxml/presentationml/main";
const P: &str = "http://schemas.openxmlformats.org/presentationml/2006/main";
const STRICT_R: &str = "http://purl.oclc.org/ooxml/officeDocument/2006/relationships";
const R: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
const STRICT_A: &str = "http://purl.oclc.org/ooxml/drawingml/main";
const A: &str = "http://schemas.openxmlformats.org/drawingml/2006/main";

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SlideLayoutChoice {
    pub part: String,
    pub name: String,
    /// Placeholder rectangles in slide EMUs, excluding slide numbers and footer controls.
    pub placeholders: Vec<ShapeBounds>,
}

struct Deck<'a> {
    bytes: &'a [u8],
    package: LazyPackage<'a>,
    source: crate::Presentation,
    main: String,
    replacements: BTreeMap<String, Vec<u8>>,
    additions: BTreeMap<String, Vec<u8>>,
}

impl<'a> Deck<'a> {
    fn open(bytes: &'a [u8]) -> Result<Self, Error> {
        let source = PresentationEditor::open(bytes)?.into_presentation();
        Ok(Self {
            bytes,
            package: LazyPackage::open(bytes, &PACKAGE_LIMITS)?,
            main: source.main_part.clone().ok_or(Error::Unsupported)?,
            source,
            replacements: BTreeMap::new(),
            additions: BTreeMap::new(),
        })
    }

    fn part(&self, slide: usize) -> Result<String, Error> {
        self.source
            .parts
            .get(slide)
            .cloned()
            .ok_or(Error::SlideIndex(slide))
    }

    fn read(&mut self, part: &str) -> Result<Vec<u8>, Error> {
        self.package
            .read(part)?
            .ok_or(Error::Edit("A required package part is missing."))
    }

    fn xml(&mut self, part: &str, names: &Canonical<'_>) -> Result<(El, El), Error> {
        Ok(opc::editable_xml(part, &self.read(part)?, names)?)
    }

    fn replace(&mut self, part: &str, tree: &El) {
        self.replacements
            .insert(opc::normalize(part), opc::encode_xml(tree));
    }

    fn available_part(&self, neighbor: &str, stem: &str) -> Result<String, Error> {
        let dir = opc::dir_of(neighbor);
        let prefix = if dir.is_empty() {
            String::new()
        } else {
            format!("{dir}/")
        };
        (1..=MAX_SLIDES + 1)
            .map(|index| format!("{prefix}{stem}{index}.xml"))
            .find(|part| {
                !self.package.has(part)
                    && !self.package.has(&opc::rels_path(part))
                    && !self
                        .additions
                        .keys()
                        .any(|other| opc::normalize(other) == opc::normalize(part))
            })
            .ok_or(Error::Edit("No free package name is available."))
    }

    fn finish(self) -> Result<Vec<u8>, Error> {
        let output = opc::rewrite_parts_with_additions(
            self.bytes,
            &PACKAGE_LIMITS,
            self.replacements,
            self.additions,
        )?;
        if output.len() > MAX_PACKAGE_BYTES {
            return Err(Error::TooLarge);
        }
        PresentationEditor::open(&output)?;
        Ok(output)
    }

    fn layout_choices(&mut self, part: &str) -> Result<Vec<SlideLayoutChoice>, Error> {
        let current = relationship(&self.package.rels(part)?, "slideLayout")?
            .target
            .clone();
        let master = relationship(&self.package.rels(&current)?, "slideMaster")?
            .target
            .clone();
        let master_xml = self.package.read_xml(&master, &crate::xml(&OOXML))?;
        let master_tree = master_xml.as_ref().and_then(crate::layout::tree);
        let mut choices = Vec::new();
        for link in self.package.rels(&master)?.list {
            if link.external || link.kind() != "slideLayout" {
                continue;
            }
            let layout = self
                .package
                .read_xml(&link.target, &crate::xml(&OOXML))?
                .filter(|layout| layout.is("p:sldLayout"))
                .ok_or(Error::Edit("The slide master has an invalid layout."))?;
            let name = layout
                .child_attr("p:cSld", "name")
                .or_else(|| layout.attr("matchingName"))
                .filter(|name| !name.is_empty())
                .unwrap_or("Slide layout");
            choices.push(SlideLayoutChoice {
                part: link.target,
                name: name.to_owned(),
                placeholders: placeholder_bounds(&layout, master_tree),
            });
        }
        Ok(choices)
    }

    fn content_types(&mut self, updates: &[(&str, &str)]) -> Result<(), Error> {
        let part = "[Content_Types].xml";
        let (mut original, canonical) = self.xml(part, &TYPES)?;
        if !canonical.is("ct:Types") {
            return Err(Error::Edit("The package content types are invalid."));
        }
        let tag = qualify(original.prefix(), "Override");
        for (path, mime) in updates {
            if let Some(existing) = canonical.children("ct:Override").find(|entry| {
                entry
                    .attr("PartName")
                    .is_some_and(|part| opc::normalize(part) == opc::normalize(path))
            }) {
                if existing.attr("ContentType") != Some(*mime) {
                    return Err(Error::Edit(
                        "The new part name has a conflicting content type.",
                    ));
                }
                continue;
            }
            original.push(
                El::new(&tag)
                    .with_attr("PartName", format!("/{path}"))
                    .with_attr("ContentType", mime),
            );
        }
        self.replace(part, &original);
        Ok(())
    }

    fn insert_entry(&mut self, after: usize, part: &str) -> Result<(), Error> {
        if self.source.parts.len() >= MAX_SLIDES {
            return Err(Error::TooManySlides);
        }
        let main = self.main.clone();
        let rels_part = opc::rels_path(&main);
        let (mut root, spec) = self.xml(&main, &OOXML)?;
        let (mut original_rels, spec_rels) = self.xml(&rels_part, &RELS)?;
        let relationship_id = free_relationship_id(&spec_rels)?;
        let p = presentation_namespace(&root)?;
        let office = office_namespace(p);
        let list = spec
            .child("p:sldIdLst")
            .ok_or(Error::Edit("The slide list is missing."))?;
        let existing: std::collections::HashSet<_> = list
            .children("p:sldId")
            .filter_map(|entry| entry.attr_u32("id"))
            .collect();
        let id = (256..=256 + u32::try_from(MAX_SLIDES).unwrap_or(10_000))
            .find(|id| !existing.contains(id))
            .ok_or(Error::Edit("No free slide ID is available."))?;
        let positions = positions(list, "p:sldId");
        let insert_at = *positions.get(after).ok_or(Error::SlideIndex(after))? + 1;
        if let Some(anchor) = list
            .children("p:sldId")
            .nth(after)
            .and_then(|entry| entry.attr_u32("id"))
        {
            adjust_sections(&mut root, &spec, None, Some((anchor, id, true)));
        }
        let target = paired_child(&mut root, &spec, "p:sldIdLst")?;
        target.children.insert(
            insert_at,
            Node::El(
                El::new("p:sldId")
                    .with_attr("xmlns:p", p)
                    .with_attr("xmlns:r", office)
                    .with_attr("id", id)
                    .with_attr("r:id", &relationship_id),
            ),
        );
        append_relationship(
            &mut original_rels,
            &relationship_id,
            office,
            "slide",
            &opc::relative(&main, part),
        );
        self.replace(&main, &root);
        self.replace(&rels_part, &original_rels);
        Ok(())
    }
}

fn preview_placeholder(shape: &El) -> Option<&El> {
    shape.child("p:nvSpPr")?.child("p:nvPr")?.child("p:ph")
}

fn preview_bounds(shape: &El) -> Option<ShapeBounds> {
    let transform = crate::layout::transform(shape)?;
    let origin = transform.child("a:off")?;
    let size = transform.child("a:ext")?;
    let bounds = ShapeBounds {
        x: origin.attr_i64("x")?,
        y: origin.attr_i64("y")?,
        width: size.attr("cx")?.parse().ok()?,
        height: size.attr("cy")?.parse().ok()?,
    };
    bounds.valid().then_some(bounds)
}

fn placeholder_bounds(layout: &El, master: Option<&El>) -> Vec<ShapeBounds> {
    const MAX_PREVIEW_PLACEHOLDERS: usize = 16;
    let mut bounds = Vec::new();
    for shape in crate::layout::tree(layout)
        .into_iter()
        .flat_map(|tree| tree.children("p:sp"))
    {
        let Some(placeholder) = preview_placeholder(shape) else {
            continue;
        };
        let kind = placeholder.attr("type").unwrap_or("obj");
        if matches!(kind, "dt" | "hdr" | "ftr" | "sldNum") {
            continue;
        }
        let preview = preview_bounds(shape).or_else(|| {
            let owner = master?.children("p:sp").find(|candidate| {
                preview_placeholder(candidate).is_some_and(|candidate| {
                    placeholder.attr("idx").map_or_else(
                        || candidate.attr("type").unwrap_or("obj") == kind,
                        |index| candidate.attr("idx") == Some(index),
                    )
                })
            })?;
            preview_bounds(owner)
        });
        if let Some(preview) = preview
            && !bounds.contains(&preview)
        {
            bounds.push(preview);
            if bounds.len() >= MAX_PREVIEW_PLACEHOLDERS {
                break;
            }
        }
    }
    bounds
}

fn qualify(prefix: &str, local: &str) -> String {
    if prefix.is_empty() {
        local.to_owned()
    } else {
        format!("{prefix}:{local}")
    }
}

fn presentation_namespace(root: &El) -> Result<&'static str, Error> {
    match root
        .ns_decls()
        .find(|(prefix, _)| *prefix == root.prefix())
        .map(|(_, uri)| uri)
    {
        Some(P) => Ok(P),
        Some(STRICT_P) => Ok(STRICT_P),
        _ => Err(Error::Edit("The presentation namespace is invalid.")),
    }
}

fn office_namespace(p: &str) -> &'static str {
    if p == STRICT_P { STRICT_R } else { R }
}

fn positions(root: &El, name: &str) -> Vec<usize> {
    root.children
        .iter()
        .enumerate()
        .filter_map(|(i, node)| matches!(node, Node::El(el) if el.is(name)).then_some(i))
        .collect()
}

fn paired_child<'a>(root: &'a mut El, spec: &El, name: &str) -> Result<&'a mut El, Error> {
    let Some(index) = positions(spec, name).first().copied() else {
        return Err(Error::Edit("A required XML element is missing."));
    };
    match root.children.get_mut(index) {
        Some(Node::El(child)) => Ok(child),
        _ => Err(Error::Edit("The package XML could not be paired.")),
    }
}

fn relationship<'a>(rels: &'a Rels, kind: &str) -> Result<&'a Rel, Error> {
    let mut matches = rels
        .list
        .iter()
        .filter(|link| !link.external && link.kind() == kind);
    let link = matches
        .next()
        .ok_or(Error::Edit("A required relationship is missing."))?;
    if matches.next().is_some() {
        return Err(Error::Edit("A package relationship is ambiguous."));
    }
    Ok(link)
}

fn free_relationship_id(rels: &El) -> Result<String, Error> {
    if !rels.is("rel:Relationships") {
        return Err(Error::Edit("The package relationships are invalid."));
    }
    let ids: std::collections::HashSet<_> = rels
        .children("rel:Relationship")
        .filter_map(|entry| entry.attr("Id"))
        .collect();
    (1..=ids.len() + 1)
        .map(|index| format!("rId{index}"))
        .find(|id| !ids.contains(id.as_str()))
        .ok_or(Error::Edit("No free relationship ID is available."))
}

fn append_relationship(root: &mut El, id: &str, office: &str, kind: &str, target: &str) {
    root.push(
        El::new(qualify(root.prefix(), "Relationship"))
            .with_attr("Id", id)
            .with_attr("Type", format!("{office}/{kind}"))
            .with_attr("Target", target),
    );
}

fn retarget(root: &mut El, spec: &El, id: &str, target: &str) -> Result<(), Error> {
    let index = spec.children.iter().position(|node| {
        matches!(node, Node::El(rel) if rel.is("rel:Relationship") && rel.attr("Id") == Some(id))
    });
    match index.and_then(|i| root.children.get_mut(i)) {
        Some(Node::El(rel)) => {
            rel.set_attr("Target", target);
            Ok(())
        }
        _ => Err(Error::Edit(
            "The package relationship could not be updated.",
        )),
    }
}

fn fresh_relationships() -> El {
    El::new("Relationships").with_attr("xmlns", opc::NS_RELATIONSHIPS)
}

/// Return the layouts attached to the selected slide's master.
pub fn slide_layout_choices(bytes: &[u8], slide: usize) -> Result<Vec<SlideLayoutChoice>, Error> {
    let mut deck = Deck::open(bytes)?;
    deck.layout_choices(&deck.part(slide)?)
}

/// Apply another layout from the current master without deleting slide objects.
pub fn apply_slide_layout(bytes: &[u8], slide: usize, layout_part: &str) -> Result<Vec<u8>, Error> {
    let mut deck = Deck::open(bytes)?;
    let part = deck.part(slide)?;
    if !deck
        .layout_choices(&part)?
        .iter()
        .any(|choice| choice.part == layout_part)
    {
        return Err(Error::Edit(
            "Choose a layout from the current slide master.",
        ));
    }
    let rels = deck.package.rels(&part)?;
    let link = relationship(&rels, "slideLayout")?;
    if link.target == layout_part {
        return Ok(bytes.to_vec());
    }
    let rels_part = opc::rels_path(&part);
    let (mut original, spec) = deck.xml(&rels_part, &RELS)?;
    retarget(
        &mut original,
        &spec,
        &link.id,
        &opc::relative(&part, layout_part),
    )?;
    deck.replace(&rels_part, &original);
    deck.finish()
}

/// Insert an empty slide after the given slide. With no layout argument, use its layout.
pub fn add_slide(bytes: &[u8], after: usize, layout_part: Option<&str>) -> Result<Vec<u8>, Error> {
    let mut deck = Deck::open(bytes)?;
    let previous = deck.part(after)?;
    let previous_rels = deck.package.rels(&previous)?;
    let current = relationship(&previous_rels, "slideLayout")?;
    let layout_part = layout_part.unwrap_or(&current.target);
    if !deck
        .layout_choices(&previous)?
        .iter()
        .any(|choice| choice.part == layout_part)
    {
        return Err(Error::Edit(
            "Choose a layout from the current slide master.",
        ));
    }
    let main = deck.main.clone();
    let (source, _) = deck.xml(&main, &OOXML)?;
    let p = presentation_namespace(&source)?;
    let a = if p == STRICT_P { STRICT_A } else { A };
    let part = deck.available_part(&previous, "slide")?;
    let root = El::new("p:sld")
        .with_attr("xmlns:p", p)
        .with_attr("xmlns:a", a)
        .with_child(
            El::new("p:cSld").with_child(
                El::new("p:spTree")
                    .with_child(
                        El::new("p:nvGrpSpPr")
                            .with_child(El::new("p:cNvPr").with_attr("id", 1).with_attr("name", ""))
                            .with_child(El::new("p:cNvGrpSpPr"))
                            .with_child(El::new("p:nvPr")),
                    )
                    .with_child(El::new("p:grpSpPr")),
            ),
        )
        .with_child(El::new("p:clrMapOvr").with_child(El::new("a:masterClrMapping")));
    let mut rels = fresh_relationships();
    append_relationship(
        &mut rels,
        "rId1",
        office_namespace(p),
        "slideLayout",
        &opc::relative(&part, layout_part),
    );
    deck.additions.insert(part.clone(), opc::encode_xml(&root));
    deck.additions
        .insert(opc::rels_path(&part), opc::encode_xml(&rels));
    deck.content_types(&[(&part, SLIDE_TYPE)])?;
    deck.insert_entry(after, &part)?;
    deck.finish()
}

/// Duplicate a slide and its speaker notes while retaining its artwork relationships.
pub fn duplicate_slide(bytes: &[u8], slide: usize) -> Result<Vec<u8>, Error> {
    let mut deck = Deck::open(bytes)?;
    let original = deck.part(slide)?;
    let copy = deck.available_part(&original, "slide")?;
    let links = deck.package.rels(&original)?;
    // Threaded comments, tags and similar stateful parts can have private
    // links back to this slide. Refuse sharing them between two slides.
    if links.list.iter().any(|link| {
        !link.external
            && matches!(
                link.kind(),
                "comments" | "comment" | "tags" | "threadedComment"
            )
    }) {
        return Err(Error::Edit(
            "Slides with comments or tags cannot be duplicated.",
        ));
    }
    let rels_part = opc::rels_path(&original);
    if deck.package.has(&rels_part) {
        let (mut rels, spec) = deck.xml(&rels_part, &RELS)?;
        if links
            .list
            .iter()
            .any(|link| !link.external && link.kind() == "notesSlide")
        {
            let note_link = relationship(&links, "notesSlide")?;
            let notes = &note_link.target;
            let notes_copy = deck.available_part(notes, "notesSlide")?;
            let notes_links = deck.package.rels(notes)?;
            let backlink = relationship(&notes_links, "slide")?;
            let (mut note_rels, note_spec) = deck.xml(&opc::rels_path(notes), &RELS)?;
            retarget(
                &mut note_rels,
                &note_spec,
                &backlink.id,
                &opc::relative(&notes_copy, &copy),
            )?;
            let content = deck.read(notes)?;
            deck.additions.insert(notes_copy.clone(), content);
            deck.additions
                .insert(opc::rels_path(&notes_copy), opc::encode_xml(&note_rels));
            retarget(
                &mut rels,
                &spec,
                &note_link.id,
                &opc::relative(&copy, &notes_copy),
            )?;
            deck.content_types(&[(&copy, SLIDE_TYPE), (&notes_copy, NOTES_TYPE)])?;
        } else {
            deck.content_types(&[(&copy, SLIDE_TYPE)])?;
        }
        deck.additions
            .insert(opc::rels_path(&copy), opc::encode_xml(&rels));
    } else {
        deck.content_types(&[(&copy, SLIDE_TYPE)])?;
    }
    let content = deck.read(&original)?;
    deck.additions.insert(copy.clone(), content);
    deck.insert_entry(slide, &copy)?;
    deck.finish()
}

/// Move a slide between two zero-based display positions.
pub fn move_slide(bytes: &[u8], from: usize, to: usize) -> Result<Vec<u8>, Error> {
    let mut deck = Deck::open(bytes)?;
    deck.part(from)?;
    deck.part(to)?;
    if from == to {
        return Ok(bytes.to_vec());
    }
    let main = deck.main.clone();
    let (mut root, spec) = deck.xml(&main, &OOXML)?;
    let list = spec
        .child("p:sldIdLst")
        .ok_or(Error::Edit("The slide list is missing."))?;
    let entries = positions(list, "p:sldId");
    let ids: Vec<_> = list
        .children("p:sldId")
        .map(|entry| entry.attr_u32("id"))
        .collect();
    if let (Some(moved), Some(anchor)) = (ids[from], ids[to]) {
        adjust_sections(
            &mut root,
            &spec,
            Some(moved),
            Some((anchor, moved, from < to)),
        );
    }
    let target = paired_child(&mut root, &spec, "p:sldIdLst")?;
    let from = entries[from];
    let to = entries[to];
    let entry = target.children.remove(from);
    target.children.insert(to, entry);
    deck.replace(&main, &root);
    deck.finish()
}

/// Remove a slide from the deck and any custom shows. Keep orphaned package parts.
pub fn delete_slide(bytes: &[u8], slide: usize) -> Result<Vec<u8>, Error> {
    let mut deck = Deck::open(bytes)?;
    deck.part(slide)?;
    if deck.source.parts.len() == 1 {
        return Err(Error::Edit("Keep at least one slide in the presentation."));
    }
    let main = deck.main.clone();
    let (mut root, spec) = deck.xml(&main, &OOXML)?;
    let list = spec
        .child("p:sldIdLst")
        .ok_or(Error::Edit("The slide list is missing."))?;
    let entry = list
        .children("p:sldId")
        .nth(slide)
        .ok_or(Error::SlideIndex(slide))?;
    let rid = entry
        .attr("r:id")
        .ok_or(Error::Edit("The slide has no relationship ID."))?;
    if let Some(id) = entry.attr_u32("id") {
        adjust_sections(&mut root, &spec, Some(id), None);
    }
    remove_custom_show_entry(&mut root, &spec, rid);
    paired_child(&mut root, &spec, "p:sldIdLst")?
        .children
        .remove(positions(list, "p:sldId")[slide]);
    // Leave the old slide relationship in place. Other package parts can
    // still link to the slide, and it no longer participates in slide order.
    deck.replace(&main, &root);
    deck.finish()
}

// Section membership uses stable slide IDs, separately from presentation order.
fn adjust_sections(
    original: &mut El,
    spec: &El,
    remove: Option<u32>,
    insert: Option<(u32, u32, bool)>,
) {
    if spec.is("p14:sldIdLst") {
        let position = |id| {
            spec.children.iter().position(|node| {
                matches!(node, Node::El(entry) if entry.is("p14:sldId") && entry.attr_u32("id") == Some(id))
            })
        };
        let removed = remove.and_then(position);
        if let Some(index) = removed {
            original.children.remove(index);
        }
        if let Some((anchor, id, after)) = insert
            && let Some(index) = position(anchor)
        {
            let index = index + usize::from(after)
                - usize::from(removed.is_some_and(|before| before < index));
            original.children.insert(
                index,
                Node::El(
                    El::new("p14:sldId")
                        .with_attr(
                            "xmlns:p14",
                            "http://schemas.microsoft.com/office/powerpoint/2010/main",
                        )
                        .with_attr("id", id),
                ),
            );
        }
        return;
    }
    for (original, spec) in original.children.iter_mut().zip(&spec.children) {
        if let (Node::El(original), Node::El(spec)) = (original, spec) {
            adjust_sections(original, spec, remove, insert);
        }
    }
}

fn remove_custom_show_entry(original: &mut El, spec: &El, id: &str) {
    for (original, spec) in original.children.iter_mut().zip(&spec.children) {
        let (Node::El(original), Node::El(spec)) = (original, spec) else {
            continue;
        };
        if spec.is("p:sldLst") {
            for (index, node) in spec.children.iter().enumerate().rev() {
                if matches!(node, Node::El(slide) if slide.is("p:sld") && slide.attr("r:id") == Some(id))
                {
                    original.children.remove(index);
                }
            }
        } else {
            remove_custom_show_entry(original, spec, id);
        }
    }
}

const NOTES_MASTER_TYPE: &str =
    "application/vnd.openxmlformats-officedocument.presentationml.notesMaster+xml";

fn notes_part(deck: &mut Deck<'_>, slide: &str) -> Result<Option<String>, Error> {
    let links = deck.package.rels(slide)?;
    if links
        .list
        .iter()
        .any(|link| !link.external && link.kind() == "notesSlide")
    {
        Ok(Some(relationship(&links, "notesSlide")?.target.clone()))
    } else {
        Ok(None)
    }
}

fn notes_body(shape: &El) -> bool {
    shape.is("p:sp")
        && shape
            .child("p:nvSpPr")
            .and_then(|el| el.child("p:nvPr"))
            .and_then(|el| el.child("p:ph"))
            .is_some_and(|ph| ph.attr("type") == Some("body"))
}

/// Read the speaker-notes body, excluding page numbers and master placeholders.
pub fn speaker_notes(bytes: &[u8], slide: usize) -> Result<String, Error> {
    let mut deck = Deck::open(bytes)?;
    let part = deck.part(slide)?;
    let Some(notes) = notes_part(&mut deck, &part)? else {
        return Ok(String::new());
    };
    let (_, root) = deck.xml(&notes, &OOXML)?;
    let body = crate::layout::tree(&root)
        .and_then(|tree| tree.children("p:sp").find(|shape| notes_body(shape)))
        .and_then(|shape| shape.child("p:txBody"));
    let mut budget = crate::Budget::new("Speaker notes", crate::MAX_TEXT);
    let mut paragraphs = Vec::new();
    if let Some(body) = body {
        for para in body.children("a:p") {
            budget
                .charge_len(size_of::<String>())
                .map_err(|_| Error::TextLimit)?;
            paragraphs.push(crate::text(para, crate::Format::PowerPoint, &mut budget)?);
        }
    }
    Ok(paragraphs.join("\n"))
}

fn note_paragraph(line: &str, a: &str) -> El {
    let mut para = El::new("a:p").with_attr("xmlns:a", a);
    if !line.is_empty() {
        para.push(
            El::new("a:r").with_child(
                El::new("a:t")
                    .with_attr("xml:space", "preserve")
                    .with_text(line),
            ),
        );
    }
    para
}

fn new_note_body(id: u32, notes: &str, p: &str, a: &str) -> El {
    let mut body = El::new("p:txBody")
        .with_child(El::new("a:bodyPr"))
        .with_child(El::new("a:lstStyle"));
    for line in notes.split('\n') {
        body.push(note_paragraph(line, a));
    }
    El::new("p:sp")
        .with_attr("xmlns:p", p)
        .with_attr("xmlns:a", a)
        .with_child(
            El::new("p:nvSpPr")
                .with_child(
                    El::new("p:cNvPr")
                        .with_attr("id", id)
                        .with_attr("name", "Notes Placeholder"),
                )
                .with_child(El::new("p:cNvSpPr"))
                .with_child(
                    El::new("p:nvPr").with_child(
                        El::new("p:ph")
                            .with_attr("type", "body")
                            .with_attr("idx", 1),
                    ),
                ),
        )
        .with_child(El::new("p:spPr"))
        .with_child(body)
}

fn empty_tree() -> El {
    El::new("p:spTree")
        .with_child(
            El::new("p:nvGrpSpPr")
                .with_child(El::new("p:cNvPr").with_attr("id", 1).with_attr("name", ""))
                .with_child(El::new("p:cNvGrpSpPr"))
                .with_child(El::new("p:nvPr")),
        )
        .with_child(El::new("p:grpSpPr"))
}

fn patch_notes(root: &mut El, spec: &El, notes: &str, p: &str, a: &str) -> Result<(), Error> {
    let canonical =
        crate::layout::tree(spec).ok_or(Error::Edit("The notes shape tree is missing."))?;
    let body_index = canonical
        .children
        .iter()
        .position(|node| matches!(node, Node::El(el) if notes_body(el)));
    let source = paired_child(root, spec, "p:cSld")?;
    let original = paired_child(
        source,
        spec.child("p:cSld")
            .ok_or(Error::Edit("The notes body is missing."))?,
        "p:spTree",
    )?;
    if let Some(index) = body_index {
        let (Some(Node::El(shape)), Some(Node::El(shape_spec))) = (
            original.children.get_mut(index),
            canonical.children.get(index),
        ) else {
            return Err(Error::Edit("The notes placeholder is invalid."));
        };
        let body = paired_child(shape, shape_spec, "p:txBody")?;
        let spec_body = shape_spec
            .child("p:txBody")
            .ok_or(Error::Edit("The notes text body is missing."))?;
        let paragraphs = positions(spec_body, "a:p");
        let insert_at = paragraphs.first().copied().unwrap_or(body.children.len());
        for index in paragraphs.into_iter().rev() {
            body.children.remove(index);
        }
        body.children.splice(
            insert_at..insert_at,
            notes
                .split('\n')
                .map(|line| Node::El(note_paragraph(line, a))),
        );
    } else {
        let max = canonical
            .descendants()
            .filter(|el| el.is("p:cNvPr"))
            .filter_map(|el| el.attr_u32("id"))
            .max()
            .unwrap_or(1);
        let id = max.checked_add(1).ok_or(Error::Edit(
            "The slide has no free notes shape identifiers.",
        ))?;
        let end = positions(canonical, "p:extLst")
            .first()
            .copied()
            .unwrap_or(original.children.len());
        original
            .children
            .insert(end, Node::El(new_note_body(id, notes, p, a)));
    }
    Ok(())
}

fn notes_master(
    deck: &mut Deck<'_>,
    slide_part: &str,
    p: &str,
    a: &str,
) -> Result<(String, bool), Error> {
    let main = deck.main.clone();
    let links = deck.package.rels(&main)?;
    if let Some(link) = links
        .list
        .iter()
        .find(|link| !link.external && link.kind() == "notesMaster")
    {
        return Ok((link.target.clone(), false));
    }
    let slide_layout = relationship(&deck.package.rels(slide_part)?, "slideLayout")?
        .target
        .clone();
    let slide_master = relationship(&deck.package.rels(&slide_layout)?, "slideMaster")?
        .target
        .clone();
    let theme = relationship(&deck.package.rels(&slide_master)?, "theme")?
        .target
        .clone();
    let dir = opc::dir_of(&main);
    let exemplar = if dir.is_empty() {
        "notesMasters/pivot.xml".to_owned()
    } else {
        format!("{dir}/notesMasters/pivot.xml")
    };
    let part = deck.available_part(&exemplar, "notesMaster")?;
    let office = office_namespace(p);
    let master = El::new("p:notesMaster")
        .with_attr("xmlns:p", p)
        .with_attr("xmlns:a", a)
        .with_child(El::new("p:cSld").with_child(empty_tree()))
        .with_child(
            El::new("p:clrMap")
                .with_attr("bg1", "lt1")
                .with_attr("tx1", "dk1")
                .with_attr("bg2", "lt2")
                .with_attr("tx2", "dk2")
                .with_attr("accent1", "accent1")
                .with_attr("accent2", "accent2")
                .with_attr("accent3", "accent3")
                .with_attr("accent4", "accent4")
                .with_attr("accent5", "accent5")
                .with_attr("accent6", "accent6")
                .with_attr("hlink", "hlink")
                .with_attr("folHlink", "folHlink"),
        );
    deck.additions
        .insert(part.clone(), opc::encode_xml(&master));
    let mut master_rels = fresh_relationships();
    append_relationship(
        &mut master_rels,
        "rId1",
        office,
        "theme",
        &opc::relative(&part, &theme),
    );
    deck.additions
        .insert(opc::rels_path(&part), opc::encode_xml(&master_rels));
    let rels_part = opc::rels_path(&main);
    let (mut main_rels, spec) = deck.xml(&rels_part, &RELS)?;
    let rid = free_relationship_id(&spec)?;
    append_relationship(
        &mut main_rels,
        &rid,
        office,
        "notesMaster",
        &opc::relative(&main, &part),
    );
    deck.replace(&rels_part, &main_rels);

    let (mut root, canonical) = deck.xml(&main, &OOXML)?;
    if canonical.child("p:notesMasterIdLst").is_some() {
        return Err(Error::Edit("The existing notes master is invalid."));
    }
    let at = positions(&canonical, "p:sldMasterIdLst")
        .first()
        .map_or(0, |index| index + 1);
    root.children.insert(
        at,
        Node::El(
            El::new("p:notesMasterIdLst")
                .with_attr("xmlns:p", p)
                .with_attr("xmlns:r", office)
                .with_child(El::new("p:notesMasterId").with_attr("r:id", &rid)),
        ),
    );
    deck.replace(&main, &root);
    Ok((part, true))
}

/// Replace the body of one slide's speaker notes with plain text.
pub fn set_speaker_notes(bytes: &[u8], slide: usize, notes: &str) -> Result<Vec<u8>, Error> {
    if notes.len() > 64 << 10 || !notes.chars().all(xml_tree::is_xml_char) {
        return Err(Error::Edit("Enter valid speaker notes up to 64 KiB."));
    }
    let notes = notes.replace("\r\n", "\n").replace('\r', "\n");
    let mut deck = Deck::open(bytes)?;
    let slide_part = deck.part(slide)?;
    let main = deck.main.clone();
    let (root, _) = deck.xml(&main, &OOXML)?;
    let p = presentation_namespace(&root)?;
    let a = if p == STRICT_P { STRICT_A } else { A };
    if let Some(part) = notes_part(&mut deck, &slide_part)? {
        let (mut root, spec) = deck.xml(&part, &OOXML)?;
        patch_notes(&mut root, &spec, &notes, p, a)?;
        deck.replace(&part, &root);
        return deck.finish();
    }
    if notes.is_empty() {
        return Ok(bytes.to_vec());
    }

    let (master, added_master) = notes_master(&mut deck, &slide_part, p, a)?;
    let dir = opc::dir_of(&main);
    let exemplar = if dir.is_empty() {
        "notesSlides/pivot.xml".to_owned()
    } else {
        format!("{dir}/notesSlides/pivot.xml")
    };
    let part = deck.available_part(&exemplar, "notesSlide")?;
    let notes_tree = empty_tree().with_child(new_note_body(2, &notes, p, a));
    let tree = El::new("p:notes")
        .with_attr("xmlns:p", p)
        .with_attr("xmlns:a", a)
        .with_child(El::new("p:cSld").with_child(notes_tree))
        .with_child(El::new("p:clrMapOvr").with_child(El::new("a:masterClrMapping")));
    deck.additions.insert(part.clone(), opc::encode_xml(&tree));
    let mut rels = fresh_relationships();
    let office = office_namespace(p);
    append_relationship(
        &mut rels,
        "rId1",
        office,
        "notesMaster",
        &opc::relative(&part, &master),
    );
    append_relationship(
        &mut rels,
        "rId2",
        office,
        "slide",
        &opc::relative(&part, &slide_part),
    );
    deck.additions
        .insert(opc::rels_path(&part), opc::encode_xml(&rels));
    let slide_rels = opc::rels_path(&slide_part);
    if deck.package.has(&slide_rels) {
        let (mut rels, spec) = deck.xml(&slide_rels, &RELS)?;
        let id = free_relationship_id(&spec)?;
        append_relationship(
            &mut rels,
            &id,
            office,
            "notesSlide",
            &opc::relative(&slide_part, &part),
        );
        deck.replace(&slide_rels, &rels);
    } else {
        let mut rels = fresh_relationships();
        append_relationship(
            &mut rels,
            "rId1",
            office,
            "notesSlide",
            &opc::relative(&slide_part, &part),
        );
        deck.additions.insert(slide_rels, opc::encode_xml(&rels));
    }
    let mut types = vec![(part.as_str(), NOTES_TYPE)];
    if added_master {
        types.push((master.as_str(), NOTES_MASTER_TYPE));
    }
    deck.content_types(&types)?;
    deck.finish()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gallery_shows_local_and_inherited_placeholder_rectangles() {
        let layout = crate::xml(&OOXML)
            .parse(
                br#"
            <p:sldLayout xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main"
                         xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main">
              <p:cSld><p:spTree>
                <p:sp><p:nvSpPr><p:nvPr><p:ph type="title"/></p:nvPr></p:nvSpPr>
                  <p:spPr><a:xfrm><a:off x="10" y="20"/><a:ext cx="500" cy="100"/></a:xfrm></p:spPr>
                </p:sp>
                <p:sp><p:nvSpPr><p:nvPr><p:ph type="body" idx="1"/></p:nvPr></p:nvSpPr></p:sp>
                <p:sp><p:nvSpPr><p:nvPr><p:ph type="body" idx="1"/></p:nvPr></p:nvSpPr></p:sp>
                <p:sp><p:nvSpPr><p:nvPr><p:ph type="ftr"/></p:nvPr></p:nvSpPr>
                  <p:spPr><a:xfrm><a:off x="10" y="460"/><a:ext cx="50" cy="20"/></a:xfrm></p:spPr>
                </p:sp>
              </p:spTree></p:cSld>
            </p:sldLayout>"#,
            )
            .expect("layout fixture");
        let master = crate::xml(&OOXML).parse(br#"
            <p:sldMaster xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main"
                         xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main">
              <p:cSld><p:spTree>
                <p:sp><p:nvSpPr><p:nvPr><p:ph type="body" idx="1"/></p:nvPr></p:nvSpPr>
                  <p:spPr><a:xfrm><a:off x="10" y="130"/><a:ext cx="450" cy="300"/></a:xfrm></p:spPr>
                </p:sp>
              </p:spTree></p:cSld>
            </p:sldMaster>"#).expect("master fixture");
        let geometry = placeholder_bounds(&layout, crate::layout::tree(&master));
        assert_eq!(
            geometry,
            [
                ShapeBounds {
                    x: 10,
                    y: 20,
                    width: 500,
                    height: 100
                },
                ShapeBounds {
                    x: 10,
                    y: 130,
                    width: 450,
                    height: 300
                },
            ]
        );
    }

    #[test]
    fn changing_layout_retains_the_slide_part_verbatim() -> Result<(), Error> {
        let bytes = crate::new_presentation()?;
        let mut deck = Deck::open(&bytes)?;
        let slide = deck.part(0)?;
        let initial = relationship(&deck.package.rels(&slide)?, "slideLayout")?
            .target
            .clone();
        let master = relationship(&deck.package.rels(&initial)?, "slideMaster")?
            .target
            .clone();
        let alternate = deck.available_part(&initial, "slideLayout")?;
        let (mut layout, spec) = deck.xml(&initial, &OOXML)?;
        paired_child(&mut layout, &spec, "p:cSld")?.set_attr("name", "Alternate");
        deck.additions
            .insert(alternate.clone(), opc::encode_xml(&layout));
        let rels = deck.read(&opc::rels_path(&initial))?;
        deck.additions.insert(opc::rels_path(&alternate), rels);
        let rels_part = opc::rels_path(&master);
        let (mut rels, spec) = deck.xml(&rels_part, &RELS)?;
        let id = free_relationship_id(&spec)?;
        append_relationship(
            &mut rels,
            &id,
            R,
            "slideLayout",
            &opc::relative(&master, &alternate),
        );
        deck.replace(&rels_part, &rels);
        deck.content_types(&[(
            &alternate,
            "application/vnd.openxmlformats-officedocument.presentationml.slideLayout+xml",
        )])?;
        let bytes = deck.finish()?;
        let choices = slide_layout_choices(&bytes, 0)?;
        assert!(
            choices
                .iter()
                .any(|item| item.name == "Alternate" && item.part == alternate)
        );
        let changed = apply_slide_layout(&bytes, 0, &alternate)?;
        let mut before = LazyPackage::open(&bytes, &PACKAGE_LIMITS)?;
        let mut after = LazyPackage::open(&changed, &PACKAGE_LIMITS)?;
        assert_eq!(before.read(&slide)?, after.read(&slide)?);
        assert_eq!(
            relationship(&after.rels(&slide)?, "slideLayout")?.target,
            alternate
        );
        Ok(())
    }

    #[test]
    fn section_membership_changes_with_slide_order() -> Result<(), Error> {
        let bytes = crate::new_presentation()?;
        let bytes = add_slide(&bytes, 0, None)?;
        let mut deck = Deck::open(&bytes)?;
        let part = deck.main.clone();
        let (mut root, _) = deck.xml(&part, &OOXML)?;
        let sections = El::new("p14:sectionLst").with_attr(
            "xmlns:p14",
            "http://schemas.microsoft.com/office/powerpoint/2010/main",
        );
        let section = |name, id| {
            El::new("p14:section").with_attr("name", name).with_child(
                El::new("p14:sldIdLst").with_child(El::new("p14:sldId").with_attr("id", id)),
            )
        };
        root.push(
            El::new("p:extLst").with_child(
                El::new("p:ext").with_child(
                    sections
                        .with_child(section("One", 256))
                        .with_child(section("Two", 257)),
                ),
            ),
        );
        deck.replace(&part, &root);
        let bytes = deck.finish()?;
        let memberships = |bytes: &[u8]| -> Result<Vec<Vec<u32>>, Error> {
            let mut deck = Deck::open(bytes)?;
            let (_, root) = deck.xml(&part, &OOXML)?;
            Ok(root
                .descendants()
                .filter(|el| el.is("p14:sldIdLst"))
                .map(|list| {
                    list.children("p14:sldId")
                        .filter_map(|entry| entry.attr_u32("id"))
                        .collect()
                })
                .collect())
        };
        let bytes = add_slide(&bytes, 0, None)?;
        assert_eq!(memberships(&bytes)?, [vec![256, 258], vec![257]]);
        let bytes = move_slide(&bytes, 0, 2)?;
        assert_eq!(memberships(&bytes)?, [vec![258], vec![257, 256]]);
        let bytes = delete_slide(&bytes, 1)?;
        assert_eq!(memberships(&bytes)?, [vec![258], vec![256]]);
        Ok(())
    }

    #[test]
    fn notes_round_trip_and_duplicate_independently() -> Result<(), Error> {
        let bytes = crate::new_presentation()?;
        assert!(speaker_notes(&bytes, 0)?.is_empty());
        let text = "Start here.\n\nThen show the ridge.";
        let bytes = set_speaker_notes(&bytes, 0, text)?;
        assert_eq!(speaker_notes(&bytes, 0)?, text);
        let bytes = duplicate_slide(&bytes, 0)?;
        assert_eq!(speaker_notes(&bytes, 1)?, text);
        let bytes = set_speaker_notes(&bytes, 1, "New copy notes.")?;
        assert_eq!(speaker_notes(&bytes, 0)?, text);
        assert_eq!(speaker_notes(&bytes, 1)?, "New copy notes.");
        let bytes = set_speaker_notes(&bytes, 0, "")?;
        assert!(speaker_notes(&bytes, 0)?.is_empty());
        Ok(())
    }

    #[test]
    fn deck_operations_keep_slide_content_and_unrelated_parts() -> Result<(), Error> {
        let source = crate::new_presentation()?;
        let mut editor = PresentationEditor::open(&source)?;
        editor.set_paragraph(0, 0, "First")?;
        let bytes = editor.save_bytes()?;
        let choices = slide_layout_choices(&bytes, 0)?;
        assert_eq!(choices.len(), 1);
        assert_eq!(choices[0].name, "Blank");
        let bytes = add_slide(&bytes, 0, Some(&choices[0].part))?;
        let editor = PresentationEditor::open(&bytes)?;
        assert_eq!(editor.presentation().slides()[0].paragraphs[0], "First");
        assert!(editor.presentation().slides()[1].paragraphs.is_empty());
        let bytes = duplicate_slide(&bytes, 0)?;
        let bytes = move_slide(&bytes, 2, 0)?;
        let editor = PresentationEditor::open(&bytes)?;
        assert!(editor.presentation().slides()[0].paragraphs.is_empty());
        assert_eq!(editor.presentation().slides()[2].paragraphs[0], "First");
        let bytes = delete_slide(&bytes, 1)?;
        let edited = PresentationEditor::open(&bytes)?;
        assert_eq!(edited.presentation().slides().len(), 2);
        assert_eq!(edited.presentation().slides()[1].paragraphs[0], "First");
        let mut before = LazyPackage::open(&source, &PACKAGE_LIMITS)?;
        let mut after = LazyPackage::open(&bytes, &PACKAGE_LIMITS)?;
        assert_eq!(
            before.read("docProps/core.xml")?,
            after.read("docProps/core.xml")?
        );
        Ok(())
    }
}
