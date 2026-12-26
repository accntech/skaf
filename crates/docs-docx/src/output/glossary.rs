//! Export editable building blocks and retain the original glossary package when unchanged.
use super::*;
use formatting::val;

pub(crate) mod stored;
pub(super) use stored::retains_key;

pub(crate) const MAX_ENTRIES: usize = MAX_PARTS;
pub(crate) const MIME: &str = "application/vnd.openxmlformats-officedocument.wordprocessingml.document.glossary+xml";

fn optional(xml: &mut Xml, tag: &str, value: &str) {
    if !value.is_empty() {
        val(xml, tag, value);
    }
}

pub(super) fn attach<'a>(doc: &'a Document, body: &mut Body<'a>, package: &mut PackageOut) -> bool {
    match stored::emit(doc, body, package) {
        stored::Outcome::Kept(target) => {
            body.links.add("glossaryDocument", &target, false);
            return true;
        }
        stored::Outcome::Unsupported => return false,
        stored::Outcome::Render => {}
    }
    if doc.glossary.is_empty() {
        return true;
    }
    let mut story = new_story(doc);
    story.split_budget = body.split_budget;
    let result = encode_story(doc, &mut story);
    body.split_budget = story.split_budget;
    let Some(bytes) = result else { return false };
    // Emit the edited story alongside the main document. Its relationship
    // targets are now relative to the same directory as the document's.
    if !story.charts.is_empty() || !story.referenced_notes.is_empty() || story.ranges.values().any(|&open| open) {
        return false;
    }
    if !doc.numbering.nums.is_empty() {
        let Some(Some(numbering)) = numbering::numbering(doc) else { return false };
        let path = "word/glossary/numbering.xml";
        story.links.add("numbering", "glossary/numbering.xml", false);
        package.xml_part(path, "application/vnd.openxmlformats-officedocument.wordprocessingml.numbering+xml", numbering);
    }
    for (key, name) in story.images {
        // Keep images owned by the edited glossary under its package directory.
        let Some(data) = doc.media.get(key) else { return false };
        let Some(extension) = name.rsplit('.').next() else { return false };
        let Some(mime) = image_type(extension) else { return false };
        package.binary_shared(&format!("word/glossary/{name}"), mime, data.clone());
    }
    for relation in &mut story.links.items {
        if !relation.external && relation.ty.ends_with("/image") {
            relation.target.insert_str(0, "glossary/");
        }
    }
    body.links.add("glossaryDocument", "glossary.xml", false);
    package.xml_part(stored::GENERATED, MIME, bytes);
    package.rels(stored::GENERATED, &story.links);
    true
}

fn new_story(doc: &Document) -> Body<'_> {
    let mut body = Body::new(doc);
    body.links = RelsOut::default();
    body
}

fn encode_story<'a>(doc: &'a Document, body: &mut Body<'a>) -> Option<Vec<u8>> {
    if doc.glossary.is_empty() || doc.glossary.len() > MAX_ENTRIES {
        return None;
    }
    let mut xml = Xml::document();
    xml.tag("w:glossaryDocument").attrs(stories::NAMESPACES).attrs(controls::NAMESPACES).open();
    xml.open("w:docParts", &[]);
    for entry in &doc.glossary {
        if entry.name.trim().is_empty() || entry.blocks.is_empty() || entry.types.len() > 64 || entry.behaviors.len() > 64 {
            return None;
        }
        xml.open("w:docPart", &[]);
        xml.open("w:docPartPr", &[]);
        val(&mut xml, "w:name", &entry.name);
        optional(&mut xml, "w:style", &entry.style);
        if !entry.category.is_empty() || !entry.gallery.is_empty() {
            xml.open("w:category", &[]);
            val(&mut xml, "w:name", &entry.category);
            val(&mut xml, "w:gallery", &entry.gallery);
            xml.close();
        }
        for (group, item, values) in [("w:types", "w:type", &entry.types), ("w:behaviors", "w:behavior", &entry.behaviors)] {
            if !values.is_empty() {
                xml.open(group, &[]);
                for value in values {
                    val(&mut xml, item, value);
                }
                xml.close();
            }
        }
        optional(&mut xml, "w:description", &entry.description);
        optional(&mut xml, "w:guid", &entry.guid);
        xml.close();
        xml.open("w:docPartBody", &[]);
        if !body.blocks(&mut xml, &entry.blocks, 1) || body.split_budget.is_none() || !body.bookmarks.is_empty() {
            return None;
        }
        xml.close();
        xml.close();
    }
    xml.close();
    xml.close();
    Some(xml.into_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;
    use skaf_docs_model::{BuildingBlock, para_block};

    #[test]
    fn reusable_paragraph_metadata_and_text_survive_template_export() -> std::result::Result<(), Box<dyn std::error::Error>> {
        let mut doc = Document::from_text("Body");
        doc.glossary.push(BuildingBlock {
            name: "Delivery & handling".into(),
            category: "Shipping".into(),
            gallery: "docParts".into(),
            description: "Service < 5 days".into(),
            types: vec!["normal".into()],
            behaviors: vec!["content".into()],
            style: "Normal".into(),
            guid: "{0E913296-F86A-4683-A1C9-157AF164D20E}".into(),
            blocks: vec![para_block(Paragraph::with_text("Ship by courier", CharProps::default()))],
        });
        let bytes = write_as(&doc, Flavor::Template)?.ok_or("expected native building block")?;
        let result = crate::read(&bytes)?;
        let [entry] = result.glossary.as_slice() else { return Err("expected one building block".into()) };
        assert_eq!(entry.blocks[0].as_para().ok_or("not a paragraph")?.text, "Ship by courier");
        assert_eq!(BuildingBlock { blocks: doc.glossary[0].blocks.clone(), ..entry.clone() }, doc.glossary[0]);
        assert_eq!(result.body[0].as_para().ok_or("missing body")?.text, "Body");
        Ok(())
    }
}
