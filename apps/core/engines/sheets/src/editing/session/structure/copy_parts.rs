use std::collections::{BTreeMap, HashMap, HashSet};

use opc::{ContentTypes, LazyPackage};
use xml_tree::{El, Local, Node};

use crate::Error;
use crate::editing::{part_name, sheet_names, trees};

pub(super) struct CopiedParts {
    pub parts: BTreeMap<String, Vec<u8>>,
    pub types: Vec<(String, String)>,
}

struct PartCopy {
    source: String,
    destination: String,
    kind: String,
    mime: Option<String>,
}

pub(super) fn clone_parts(
    package: &mut LazyPackage<'_>,
    types: &ContentTypes,
    source: &str,
    destination: &str,
    renamed: &[(&str, &str)],
) -> Result<CopiedParts, Error> {
    let mut plan = vec![PartCopy {
        source: source.to_owned(),
        destination: destination.to_owned(),
        kind: "worksheet".to_owned(),
        mime: None,
    }];
    let mut indexes = HashMap::from([(opc::normalize(source), 0)]);
    let mut used = HashSet::from([opc::normalize(destination)]);
    let mut index = 0;
    while index < plan.len() {
        for rel in package.rels(&plan[index].source)?.list {
            let kind = rel.kind();
            if rel.external && matches!(kind, "image" | "hyperlink") {
                continue;
            }
            if rel.external
                || !matches!(
                    kind,
                    "comments"
                        | "threadedComment"
                        | "vmlDrawing"
                        | "drawing"
                        | "chart"
                        | "chartStyle"
                        | "chartColorStyle"
                        | "image"
                        | "printerSettings"
                )
            {
                return Err(Error::Edit(
                    "This worksheet contains linked parts that cannot yet be copied safely.",
                ));
            }
            let source = part_name(package, &rel.target)
                .ok_or(Error::Edit("A part linked to this worksheet is missing."))?;
            let key = opc::normalize(&source);
            if let Some(&position) = indexes.get(&key) {
                if plan[position].kind != kind {
                    return Err(Error::Edit(
                        "The worksheet references the same part in incompatible ways.",
                    ));
                }
                continue;
            }
            let (base, extension) = source.rsplit_once('.').ok_or(Error::Edit(
                "A linked worksheet part has no file extension.",
            ))?;
            let destination = (1..)
                .map(|serial| format!("{base}-copy-{serial}.{extension}"))
                .find(|path| {
                    package.canonical(path).is_none()
                        && package.canonical(&opc::rels_path(path)).is_none()
                        && used.insert(opc::normalize(path))
                })
                .ok_or(Error::TooLarge)?;
            let mime = types
                .of(&source)
                .or_else(|| standard_content_type(kind))
                .ok_or(Error::Edit("A linked worksheet part has no content type."))?;
            indexes.insert(key, plan.len());
            plan.push(PartCopy {
                source,
                destination,
                kind: kind.to_owned(),
                mime: Some(mime.to_owned()),
            });
        }
        index += 1;
    }

    let mut comment_ids = HashMap::new();
    let mut markup = HashMap::new();
    for part in &plan {
        if matches!(
            part.kind.as_str(),
            "comments" | "threadedComment" | "chart" | "drawing" | "vmlDrawing"
        ) {
            let (tree, _) = trees(package, &part.source)?;
            collect_comment_ids(&tree, &mut comment_ids);
            markup.insert(part.source.as_str(), tree);
        }
    }
    let mut result = CopiedParts {
        parts: BTreeMap::new(),
        types: Vec::new(),
    };
    for part in &plan {
        if let Some(mime) = &part.mime {
            let bytes = if let Some(mut tree) = markup.remove(part.source.as_str()) {
                if carries_unsupported_object(&tree) {
                    return Err(Error::Edit(
                        "This worksheet includes a control or pivot chart that cannot yet be copied safely.",
                    ));
                }
                update_copied_ids(&mut tree, &comment_ids);
                if matches!(part.kind.as_str(), "chart" | "drawing") {
                    sheet_names::rewrite_elements(&mut tree, renamed);
                }
                opc::encode_xml(&tree)
            } else {
                package
                    .read(&part.source)?
                    .ok_or(Error::Edit("A linked worksheet part is missing."))?
            };
            result.parts.insert(part.destination.clone(), bytes);
            result.types.push((part.destination.clone(), mime.clone()));
        }
        let relationships = opc::rels_path(&part.source);
        if package.canonical(&relationships).is_some() {
            let (mut rels_xml, _) = trees(package, &relationships)?;
            let relations = package.rels(&part.source)?;
            for node in rels_xml
                .elements_mut()
                .filter(|el| el.is(Local("Relationship")))
            {
                let rel = node
                    .attr("Id")
                    .and_then(|id| relations.by_id(id))
                    .ok_or(Error::Edit("A worksheet part has an invalid relationship."))?;
                if !rel.external {
                    let original = part_name(package, &rel.target)
                        .ok_or(Error::Edit("A linked worksheet part is missing."))?;
                    let position = indexes.get(&opc::normalize(&original)).ok_or(Error::Edit(
                        "A linked worksheet part cannot be copied safely.",
                    ))?;
                    node.set_attr(
                        "Target",
                        opc::relative(&part.destination, &plan[*position].destination),
                    );
                }
            }
            result.parts.insert(
                opc::rels_path(&part.destination),
                opc::encode_xml(&rels_xml),
            );
        }
    }
    Ok(result)
}

fn standard_content_type(kind: &str) -> Option<&'static str> {
    match kind {
        "comments" => {
            Some("application/vnd.openxmlformats-officedocument.spreadsheetml.comments+xml")
        }
        "threadedComment" => Some("application/vnd.ms-excel.threadedcomments+xml"),
        "drawing" => Some("application/vnd.openxmlformats-officedocument.drawing+xml"),
        "vmlDrawing" => Some("application/vnd.openxmlformats-officedocument.vmlDrawing"),
        "chart" => Some("application/vnd.openxmlformats-officedocument.drawingml.chart+xml"),
        "chartStyle" => Some("application/vnd.ms-office.chartstyle+xml"),
        "chartColorStyle" => Some("application/vnd.ms-office.chartcolorstyle+xml"),
        "printerSettings" => {
            Some("application/vnd.openxmlformats-officedocument.spreadsheetml.printerSettings")
        }
        _ => None,
    }
}

fn carries_unsupported_object(el: &El) -> bool {
    el.is(Local("pivotSource"))
        || (el.is(Local("ClientData")) && el.attr("ObjectType").is_some_and(|kind| kind != "Note"))
        || el.elements().any(carries_unsupported_object)
}

fn attr_local(name: &str) -> &str {
    name.rsplit(':').next().unwrap_or(name)
}

fn collect_comment_ids(el: &El, ids: &mut HashMap<String, String>) {
    for (key, value) in &el.attrs {
        let is_comment_id = match el.local() {
            "comment" => matches!(attr_local(key), "uid" | "guid"),
            "threadedComment" | "mention" => attr_local(key) == "id",
            _ => false,
        };
        if is_comment_id && uuid::Uuid::parse_str(value.trim_matches(['{', '}'])).is_ok() {
            ids.entry(value.to_ascii_lowercase()).or_insert_with(|| {
                format!(
                    "{{{}}}",
                    uuid::Uuid::new_v4().to_string().to_ascii_uppercase()
                )
            });
        }
    }
    for child in el.elements() {
        collect_comment_ids(child, ids);
    }
}

fn update_copied_ids(el: &mut El, ids: &HashMap<String, String>) {
    for (key, value) in &mut el.attrs {
        if matches!(
            attr_local(key),
            "id" | "parentId" | "uid" | "guid" | "mentionId"
        ) && let Some(replacement) = ids.get(&value.to_ascii_lowercase())
        {
            value.clone_from(replacement);
        }
    }
    if el.is(Local("author"))
        && let Some(thread_id) = el.text().strip_prefix("tc=")
        && let Some(replacement) = ids.get(&thread_id.to_ascii_lowercase())
    {
        el.children = vec![Node::Text(format!("tc={replacement}"))];
    }
    for child in el.elements_mut() {
        update_copied_ids(child, ids);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn drawings_charts_and_images_get_independent_parts_and_relative_targets() -> Result<(), Error>
    {
        let sheet = "xl/worksheets/sheet1.xml";
        let duplicate = "xl/worksheets/sheet2.xml";
        let relationship = |kind, target| {
            format!(
                r#"<Relationship Id="rId1" Type="{}{kind}" Target="{target}"/>"#,
                opc::RT_BASE,
            )
        };
        let relations = |contents| {
            format!(
                r#"<Relationships xmlns="{}">{contents}</Relationships>"#,
                opc::NS_RELATIONSHIPS
            )
        };
        let drawing_rels = format!(
            r#"{}<Relationship Id="rId2" Type="{}image" Target="../media/logo.png"/>"#,
            relationship("chart", "../charts/chart.xml"),
            opc::RT_BASE,
        );
        let bytes = opc::zip_entries(&[
            (sheet.to_owned(), b"<worksheet/>".to_vec()),
            (
                opc::rels_path(sheet),
                relations(relationship("drawing", "../drawings/drawing.xml")).into_bytes(),
            ),
            ("xl/drawings/drawing.xml".to_owned(), b"<drawing/>".to_vec()),
            (
                "xl/drawings/_rels/drawing.xml.rels".to_owned(),
                relations(drawing_rels).into_bytes(),
            ),
            (
                "xl/charts/chart.xml".to_owned(),
                b"<chart><f>Sheet1!$A$1</f></chart>".to_vec(),
            ),
            ("xl/media/logo.png".to_owned(), b"image content".to_vec()),
        ])?;
        let types = ContentTypes::parse(br#"<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="png" ContentType="image/png"/></Types>"#);
        let mut package = LazyPackage::open(&bytes, &crate::editing::PACKAGE_LIMITS)?;
        let copied = clone_parts(
            &mut package,
            &types,
            sheet,
            duplicate,
            &[("Sheet1", "Copied Sheet")],
        )?;
        assert_eq!(copied.parts["xl/media/logo-copy-1.png"], b"image content");
        let chart = std::str::from_utf8(&copied.parts["xl/charts/chart-copy-1.xml"]).unwrap();
        assert!(chart.contains("'Copied Sheet'!$A$1"));
        let sheet_rels = opc::Rels::parse(&copied.parts[&opc::rels_path(duplicate)], duplicate);
        assert_eq!(
            sheet_rels.target("rId1"),
            Some("xl/drawings/drawing-copy-1.xml")
        );
        let drawing = "xl/drawings/drawing-copy-1.xml";
        let drawing_rels = opc::Rels::parse(&copied.parts[&opc::rels_path(drawing)], drawing);
        assert_eq!(
            drawing_rels.target("rId1"),
            Some("xl/charts/chart-copy-1.xml")
        );
        assert_eq!(
            drawing_rels.target("rId2"),
            Some("xl/media/logo-copy-1.png")
        );
        Ok(())
    }
}
