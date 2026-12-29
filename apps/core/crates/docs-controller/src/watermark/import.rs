//! Recognize Word's explicit VML picture watermark ID before that source metadata is lost.
use super::*;
use roxmltree::{Document as Xml, ParsingOptions};
use std::{
    collections::BTreeMap,
    io::{Cursor, Read},
};
use zip::ZipArchive;

type Package<'a> = ZipArchive<Cursor<&'a [u8]>>;
const VML: &str = "urn:schemas-microsoft-com:vml";
const REL: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
const STRICT_REL: &str = "http://purl.oclc.org/ooxml/officeDocument/relationships";
const PACKAGE_REL: &str = "http://schemas.openxmlformats.org/package/2006/relationships";

pub(crate) fn identify_imported(doc: &mut Document, bytes: &[u8]) {
    if doc.missing_pictures.part_names.is_empty() || !bytes.starts_with(b"PK\x03\x04") {
        return;
    }
    let Ok(mut package) = archive::open_zip(bytes, archive::OFFICE_MAX_ZIP_ENTRIES) else {
        return;
    };
    let mut budget = 16 << 20;
    for id in referenced_headers(doc) {
        if !is_header(doc, id) {
            continue;
        }
        let Some(header) = doc.missing_pictures.part_names.get(&id) else {
            continue;
        };
        let source_media = source_media(&mut package, header, &mut budget);
        let mut positions = Vec::new();
        let story = StoryRef::part(id);
        let mut candidates: BTreeMap<(&str, &str), Vec<Pos>> = BTreeMap::new();
        for path in doc.para_paths(story) {
            for (off, object) in doc
                .para(story, &path)
                .into_iter()
                .flat_map(Paragraph::objects_with_offsets)
            {
                if let InlineObject::Image {
                    media,
                    alt,
                    float,
                    ole: None,
                    ..
                } = object
                    && float.wrap == Wrap::BehindText
                    && float.h_align == Some(FloatAlign::Center)
                    && float.v_align == Some(FloatAlign::Center)
                    && float.outside_cell
                    && let Some(path_name) = doc.missing_pictures.media_parts.get(media)
                {
                    let pos = Pos::new(story, path.clone(), off);
                    if is_picture_watermark(object) && *alt == float.alt.title {
                        // Legacy drawings had an empty description. The reader falls
                        // back to the title, which would change the original XML.
                        positions.push(pos);
                    } else if source_media.contains_key(path_name) {
                        candidates.entry((path_name, alt)).or_default().push(pos);
                    }
                }
            }
        }
        positions.extend(
            candidates
                .into_iter()
                // The same media can also appear as a regular picture. Leave ambiguous ones alone.
                .filter(|&((name, alt), ref found)| {
                    source_media.get(name).and_then(|alts| alts.get(alt)) == Some(&found.len())
                })
                .flat_map(|(_, positions)| positions),
        );
        for pos in positions {
            if let Ok(para) = doc.para_mut(pos.story, &pos.path)
                && let Some(InlineObject::Image { float, alt, .. }) = para.object_at_mut(pos.off)
            {
                float.alt.title = if alt == SYNTHETIC_TITLE {
                    SYNTHETIC_TITLE
                } else {
                    TITLE
                }
                .to_owned();
                if alt == SYNTHETIC_TITLE || alt == TITLE {
                    alt.clear();
                }
                float.alt.decorative = true;
                para.touch();
            }
        }
    }
    alpha::restore(doc);
}

fn source_media(
    package: &mut Package<'_>,
    header: &str,
    budget: &mut u64,
) -> BTreeMap<String, BTreeMap<String, usize>> {
    let mut images = BTreeMap::new();
    let Some(xml) = xml_part(package, header, budget) else {
        return images;
    };
    let Some(tree) = parse(&xml) else {
        return images;
    };
    let ids: Vec<_> = tree
        .descendants()
        .filter(|node| {
            node.has_tag_name((VML, "shape"))
                && node.attribute("id").is_some_and(|id| {
                    id.get(.."WordPictureWatermark".len())
                        .is_some_and(|prefix| prefix.eq_ignore_ascii_case("WordPictureWatermark"))
                })
        })
        .filter_map(|shape| {
            let image = shape
                .children()
                .find(|child| child.has_tag_name((VML, "imagedata")))?;
            let id = [REL, STRICT_REL].into_iter().find_map(|ns| {
                image
                    .attribute((ns, "id"))
                    .or_else(|| image.attribute((ns, "pict")))
            })?;
            let alt = shape
                .attribute("alt")
                .or_else(|| image.attribute(("urn:schemas-microsoft-com:office:office", "title")))
                .unwrap_or_default();
            Some((id, alt))
        })
        .collect();
    if ids.is_empty() {
        return images;
    }
    let (dir, name) = header.rsplit_once('/').unwrap_or(("", header));
    let rel_path = if dir.is_empty() {
        format!("_rels/{name}.rels")
    } else {
        format!("{dir}/_rels/{name}.rels")
    };
    let Some(rels) = xml_part(package, &rel_path, budget) else {
        return images;
    };
    let Some(tree) = parse(&rels) else {
        return images;
    };
    let targets: BTreeMap<_, _> = tree
        .root_element()
        .children()
        .filter_map(|node| {
            if !node.has_tag_name((PACKAGE_REL, "Relationship"))
                || node.attribute("TargetMode") == Some("External")
                || !node
                    .attribute("Type")
                    .is_some_and(|kind| kind.ends_with("/image"))
            {
                return None;
            }
            Some((node.attribute("Id")?, node.attribute("Target")?))
        })
        .collect();
    for (id, alt) in ids {
        if let Some(&target) = targets.get(id)
            && let Some(path) = resolve(dir, target)
        {
            *images
                .entry(path)
                .or_default()
                .entry(alt.to_owned())
                .or_default() += 1;
        }
    }
    images
}

fn resolve(dir: &str, target: &str) -> Option<String> {
    let mut parts: Vec<_> = if target.starts_with('/') {
        Vec::new()
    } else {
        dir.split('/').filter(|p| !p.is_empty()).collect()
    };
    for segment in target.split('/') {
        match segment {
            "" | "." => {}
            ".." => {
                parts.pop()?;
            }
            _ => parts.push(segment),
        }
    }
    Some(parts.join("/"))
}

fn parse(xml: &str) -> Option<Xml<'_>> {
    Xml::parse_with_options(
        xml,
        ParsingOptions {
            nodes_limit: 150_000,
            ..ParsingOptions::default()
        },
    )
    .ok()
}

fn xml_part(package: &mut Package<'_>, part: &str, budget: &mut u64) -> Option<String> {
    let file = package.by_name(part).ok()?;
    let size = file.size();
    if size > 4 << 20 {
        return None;
    }
    *budget = budget.checked_sub(size)?;
    let mut xml = String::new();
    file.take(size + 1).read_to_string(&mut xml).ok()?;
    (xml.len() as u64 == size).then_some(xml)
}
