//! Add and remove the standard worksheet background picture relation.

use std::{
    collections::{BTreeMap, HashSet},
    sync::Arc,
};

use opc::LazyPackage;
use xml_tree::{El, Local, Node};

use super::{
    WorkbookSession,
    charts::override_type,
    pictures::{PictureBudget, PictureFormat, image_header, unused_part},
};
use crate::{
    Error, Workbook,
    editing::{
        PACKAGE_LIMITS, Parts, qualified,
        session::clipboard_metadata::table_movement::{
            CONTENT_TYPES, TRANSITIONAL, TRANSITIONAL_RELS, namespace,
        },
        trees,
    },
};

#[derive(Debug)]
pub struct WorksheetBackground {
    pub format: PictureFormat,
    pub bytes: Arc<Vec<u8>>,
    pub size: (u32, u32),
}

impl WorkbookSession {
    pub fn worksheet_background(&self, sheet: usize) -> Option<&WorksheetBackground> {
        self.model.backgrounds.get(self.sheet_at(sheet))?.as_ref()
    }

    pub fn set_worksheet_background(
        &mut self,
        sheet: usize,
        bytes: Option<Vec<u8>>,
    ) -> Result<bool, Error> {
        self.check_layout_target(self.sheet_at(sheet), 0, 0)?;
        let inserting = bytes.is_some();
        let format = bytes
            .as_deref()
            .map(image_header)
            .transpose()?
            .map(|shape| shape.0);
        let source = self.save_bytes()?;
        let parts = Parts::open(&Workbook::open(&source)?)?;
        let sheet_path = parts
            .sheets
            .get(sheet)
            .and_then(Option::as_deref)
            .ok_or(Error::UnsupportedEdit)?;
        let mut package = LazyPackage::open(&source, &PACKAGE_LIMITS)?;
        let (mut xml, canonical) = trees(&mut package, sheet_path)?;
        if namespace(&xml) != Some(TRANSITIONAL) {
            return Err(Error::Edit(
                "Backgrounds can be edited in standard Excel XML worksheets.",
            ));
        }
        let existing = canonical.child("x:picture");
        if existing.is_none() && !inserting {
            return Ok(false);
        }

        let rels_path = opc::rels_path(sheet_path);
        let relations_exist = package.has(&rels_path);
        let mut relationships = if relations_exist {
            trees(&mut package, &rels_path)?.0
        } else {
            El::new("Relationships").with_attr("xmlns", opc::NS_RELATIONSHIPS)
        };
        let old_id = existing.and_then(|node| node.attr("r:id"));
        let mut types = trees(&mut package, CONTENT_TYPES)?.0;
        let mut additions = BTreeMap::new();
        let mut replacements = BTreeMap::new();
        let mut removals = HashSet::new();
        xml.children
            .retain(|node| !matches!(node, Node::El(node) if node.is(Local("picture"))));
        if let Some(old_id) = old_id.filter(|id| !references_id(&xml, id)) {
            let links = package.rels(sheet_path)?;
            if let Some(link) = links
                .by_id(old_id)
                .filter(|link| !link.external && link.kind() == "image")
            {
                let old = opc::normalize(&link.target);
                relationships.children.retain(|node| {
                    !matches!(node, Node::El(el) if el.is(Local("Relationship")) && el.attr("Id") == Some(old_id))
                });
                if opc::file_of(&old).starts_with("skaf-background-")
                    && !relationships.elements().any(|item| {
                        item.attr("Target").is_some_and(|target| {
                            opc::normalize(&opc::resolve(
                                opc::dir_of(sheet_path),
                                &opc::percent_decode(target),
                            )) == old
                        })
                    })
                    && is_unshared(&mut package, &rels_path, &old)
                {
                    removals.insert(old.clone());
                    types.children.retain(|node| !matches!(node, Node::El(item)
                        if item.is(Local("Override")) && item.attr("PartName").is_some_and(|name| opc::normalize(name) == old)));
                }
            }
        }
        if let Some((format, bytes)) = format.zip(bytes) {
            let (extension, mime) = format.package_type();
            let part = unused_part(
                &package,
                &types,
                opc::dir_of(&parts.main),
                "media/skaf-background-",
                extension,
            )?;
            let used: HashSet<_> = relationships
                .children(Local("Relationship"))
                .filter_map(|rel| rel.attr("Id"))
                .collect();
            let id = (1..=100_000)
                .map(|n| format!("rIdSkafBackground{n}"))
                .find(|id| !used.contains(id.as_str()))
                .ok_or(Error::TooLarge)?;
            relationships.push(
                El::new(qualified(&relationships, "Relationship"))
                    .with_attr("Id", &id)
                    .with_attr("Type", format!("{TRANSITIONAL_RELS}/image"))
                    .with_attr("Target", opc::relative(sheet_path, &part)),
            );
            let node = El::new(qualified(&xml, "picture"))
                .with_attr("xmlns:r", TRANSITIONAL_RELS)
                .with_attr("r:id", id);
            let before = xml
                .children
                .iter()
                .position(|node| {
                    matches!(node, Node::El(el) if matches!(el.local(),
                        "oleObjects" | "controls" | "webPublishItems" | "tableParts" | "extLst"
                    ))
                })
                .unwrap_or(xml.children.len());
            xml.children.insert(before, node.into());
            override_type(&mut types, &part, mime);
            additions.insert(part, bytes);
        }
        if relationships.elements().next().is_some() || relations_exist {
            if relations_exist {
                replacements.insert(opc::normalize(&rels_path), opc::encode_xml(&relationships));
            } else {
                additions.insert(rels_path, opc::encode_xml(&relationships));
            }
        }
        replacements.insert(opc::normalize(sheet_path), opc::encode_xml(&xml));
        replacements.insert(opc::normalize(CONTENT_TYPES), opc::encode_xml(&types));
        let mut updated = self.clone();
        updated.install_structural_bytes(opc::rewrite_parts_with_changes(
            &source,
            &PACKAGE_LIMITS,
            replacements,
            additions,
            removals,
        )?)?;
        if inserting && updated.worksheet_background(sheet).is_none() {
            return Err(Error::Edit(
                "This workbook has reached the supported image limit.",
            ));
        }
        *self = updated;
        Ok(true)
    }
}

fn references_id(node: &El, id: &str) -> bool {
    node.attrs
        .iter()
        .any(|(key, value)| key.contains(':') && key.ends_with(":id") && value == id)
        || node.elements().any(|child| references_id(child, id))
}

fn is_unshared(package: &mut LazyPackage<'_>, own_rels: &str, part: &str) -> bool {
    let own_rels = opc::normalize(own_rels);
    let other_relations: Vec<_> = package
        .names()
        .into_iter()
        .filter(|name| name.ends_with(".rels") && *name != own_rels)
        .map(ToOwned::to_owned)
        .collect();
    other_relations.into_iter().all(|source| {
        // Keep the media if any other relationship part cannot be inspected.
        let Some(directory) = source
            .rsplit_once("/_rels/")
            .map(|(directory, _)| directory)
            .or_else(|| source.starts_with("_rels/").then_some(""))
        else {
            return false;
        };
        let Ok(Some(bytes)) = package.read_optional_limited(&source, 2 << 20) else {
            return false;
        };
        let Ok((relationships, _)) = opc::editable_xml(&source, &bytes, &crate::editing::NAMES)
        else {
            return false;
        };
        !relationships.children(Local("Relationship")).any(|link| {
            link.attr("TargetMode") != Some("External")
                && link.attr("Target").is_some_and(|target| {
                    opc::normalize(&opc::resolve(directory, &opc::percent_decode(target))) == part
                })
        })
    })
}

pub(super) fn read_background(
    worksheet: &El,
    package: &mut LazyPackage<'_>,
    path: &str,
    budget: &mut PictureBudget,
) -> Option<WorksheetBackground> {
    let id = worksheet.child("x:picture")?.attr("r:id")?;
    let links = package.rels(path).ok()?;
    let media = links
        .by_id(id)
        .filter(|link| !link.external && link.kind() == "image")?;
    let (format, size, bytes) = budget.read(package, &media.target)?;
    Some(WorksheetBackground {
        format,
        size,
        bytes,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{CellValue, new_workbook};

    #[test]
    fn worksheet_background_is_opaque_media_preserving_data_and_clears_cleanly() -> Result<(), Error>
    {
        let mut book = WorkbookSession::open(new_workbook()?.into())?;
        book.set_cell(0, 1, 1, CellValue::Text("Retained"))?;
        let png = vec![
            137, 80, 78, 71, 13, 10, 26, 10, 0, 0, 0, 13, 73, 72, 68, 82, 0, 0, 0, 32, 0, 0, 0, 16,
            8, 2, 0, 0, 0, 248, 98, 234, 14, 0, 0, 0, 39, 73, 68, 65, 84, 120, 156, 99, 228, 106,
            187, 205, 64, 75, 192, 68, 83, 211, 25, 70, 45, 32, 2, 140, 198, 1, 65, 48, 26, 68, 4,
            193, 104, 16, 17, 4, 67, 63, 136, 0, 252, 145, 1, 139, 186, 169, 213, 130, 0, 0, 0, 0,
            73, 69, 78, 68, 174, 66, 96, 130,
        ];
        assert!(book.set_worksheet_background(0, Some(png.clone()))?);
        let written = book.save_bytes()?;
        if let Some(path) = std::env::var_os("SKAF_SHEET_BACKGROUND_XLSX") {
            std::fs::write(path, &written).expect("capture background workbook");
        }
        let mut reopened = WorkbookSession::open(written.into())?;
        let image = reopened.worksheet_background(0).unwrap();
        assert_eq!(image.size, (32, 16));
        assert_eq!(image.bytes.as_slice(), png);
        assert!(reopened.set_worksheet_background(0, None)?);
        let cleared = reopened.save_bytes()?;
        assert!(
            !LazyPackage::open(&cleared, &PACKAGE_LIMITS)?
                .names()
                .iter()
                .any(|name| name.contains("skaf-background-"))
        );
        let cleared = WorkbookSession::open(cleared.into())?;
        assert!(cleared.worksheet_background(0).is_none());
        assert_eq!(cleared.cell(0, 1, 1)?.value.unwrap().text, "Retained");
        Ok(())
    }
}
