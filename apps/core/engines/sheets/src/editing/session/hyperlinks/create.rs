use std::{
    collections::{BTreeMap, HashSet},
    net::Ipv6Addr,
};

use xml_tree::{El, Local, Node};

use super::{CellHyperlink, HyperlinkDestination, WorkbookSession, grid, web_url};
use crate::{
    Error, Workbook,
    editing::{
        CellValue, PACKAGE_LIMITS, Parts, qualified,
        session::{
            CellState,
            clipboard_metadata::{
                hyperlink_move::hyperlink_list,
                table_movement::{STRICT, STRICT_RELS, TRANSITIONAL, TRANSITIONAL_RELS, namespace},
            },
        },
        trees,
    },
};
use opc::LazyPackage;

impl WorkbookSession {
    /// Set a hyperlink for one cell. An empty cell receives a visible label.
    ///
    /// Existing values, formulas, and cell styles are preserved. A hyperlink
    /// spanning multiple cells can only be replaced after its full range is removed.
    pub fn set_cell_hyperlink(
        &mut self,
        sheet: usize,
        row: u32,
        column: u32,
        destination: HyperlinkDestination<'_>,
    ) -> Result<bool, Error> {
        self.check_layout_target(self.sheet_at(sheet), row, column)?;
        let mut label = String::new();
        let external = match &destination {
            HyperlinkDestination::External(url) => {
                if !valid_new_web_target(url) {
                    return Err(Error::Edit(
                        "Enter a complete web address or a mailto address with a recipient.",
                    ));
                }
                label.push_str(url);
                Some(*url)
            }
            HyperlinkDestination::Cell(target, target_row, target_column) => {
                grid::coordinate(*target_row, *target_column)?;
                let sheet = self
                    .sheet_names()
                    .get(*target)
                    .ok_or(Error::SheetIndex(*target))?;
                if !self.has_cell_grid(*target) {
                    return Err(Error::Edit(
                        "The link destination must be a worksheet cell.",
                    ));
                }
                label = format!(
                    "'{}'!{}",
                    sheet.replace('\'', "''"),
                    grid::reference((*target_row, *target_column))
                );
                None
            }
        };

        let mut draft = self.clone();
        let blank = draft.cell(sheet, row, column)?.state == CellState::Blank;
        if blank {
            draft.set_cell(sheet, row, column, CellValue::Text(&label))?;
        }
        let unchanged = !blank
            && match (external, self.cell_hyperlink(sheet, row, column)) {
                (Some(url), Some(CellHyperlink::External(old))) => url == old,
                (None, Some(CellHyperlink::Location(old))) => old == &label,
                _ => false,
            };
        let bytes = draft.save_bytes()?;
        let parts = Parts::open(&Workbook::open(&bytes)?)?;
        let path = parts
            .sheets
            .get(sheet)
            .and_then(Option::as_deref)
            .ok_or(Error::UnsupportedEdit)?;
        let mut package = LazyPackage::open(&bytes, &PACKAGE_LIMITS)?;
        let (mut worksheet, _) = trees(&mut package, path)?;
        let range = grid::reference((row, column));
        let old_ids = remove_single_cell_links(&mut worksheet, (row, column))?;
        if unchanged {
            return Ok(false);
        }
        let link_namespace = match namespace(&worksheet) {
            Some(TRANSITIONAL) => TRANSITIONAL_RELS,
            Some(STRICT) => STRICT_RELS,
            _ => {
                return Err(Error::Edit(
                    "This worksheet uses an unsupported Excel XML namespace.",
                ));
            }
        };
        let relation_path = opc::rels_path(path);
        let has_relations = package.has(&relation_path);
        let mut link = El::new(qualified(hyperlink_list(&mut worksheet)?, "hyperlink"))
            .with_attr("ref", range);
        let mut replacements = BTreeMap::new();
        let mut additions = BTreeMap::new();
        if external.is_some() || !old_ids.is_empty() {
            let mut relations = if has_relations {
                trees(&mut package, &relation_path)?.0
            } else {
                El::new("Relationships").with_attr("xmlns", opc::NS_RELATIONSHIPS)
            };
            let old_count = relations.children.len();
            relations.children.retain(|node| {
                !matches!(node, Node::El(relation) if relation.is(Local("Relationship"))
                    && relation.attr("Type").is_some_and(|kind| kind.ends_with("/hyperlink"))
                    && relation.attr("Id").is_some_and(|id| old_ids.contains(id) && !references(&worksheet, id)))
            });
            if let Some(url) = external {
                let ids: HashSet<_> = relations
                    .children(Local("Relationship"))
                    .filter_map(|relation| relation.attr("Id"))
                    .collect();
                let id = (1..=u32::MAX)
                    .map(|n| format!("rIdSkafHyperlink{n}"))
                    .find(|id| !ids.contains(id.as_str()))
                    .ok_or(Error::TooLarge)?;
                relations.push(
                    El::new(qualified(&relations, "Relationship"))
                        .with_attr("Id", &id)
                        .with_attr("Target", url)
                        .with_attr("TargetMode", "External")
                        .with_attr("Type", format!("{link_namespace}/hyperlink")),
                );
                link.set_attr("xmlns:skafLink", link_namespace);
                link.set_attr("skafLink:id", id);
            }
            if external.is_some() || relations.children.len() != old_count {
                if has_relations {
                    replacements
                        .insert(opc::normalize(&relation_path), opc::encode_xml(&relations));
                } else {
                    additions.insert(relation_path, opc::encode_xml(&relations));
                }
            }
        }
        if external.is_none() {
            link.set_attr("location", label);
        }
        hyperlink_list(&mut worksheet)?.push(link);
        replacements.insert(opc::normalize(path), opc::encode_xml(&worksheet));
        let edited =
            opc::rewrite_parts_with_additions(&bytes, &PACKAGE_LIMITS, replacements, additions)?;
        self.install_structural_bytes(edited)?;
        Ok(true)
    }
}

fn remove_single_cell_links(
    worksheet: &mut El,
    (row, column): (u32, u32),
) -> Result<HashSet<String>, Error> {
    let Some(links) = worksheet.child_mut(Local("hyperlinks")) else {
        return Ok(HashSet::new());
    };
    let mut relationship_ids = HashSet::new();
    let mut retained = Vec::with_capacity(links.children.len());
    for node in std::mem::take(&mut links.children) {
        let Node::El(link) = &node else {
            retained.push(node);
            continue;
        };
        let Some((first, last)) = link
            .is(Local("hyperlink"))
            .then(|| link.attr("ref"))
            .flatten()
            .and_then(cell_range)
        else {
            retained.push(node);
            continue;
        };
        if !(first.0..=last.0).contains(&row) || !(first.1..=last.1).contains(&column) {
            retained.push(node);
            continue;
        }
        if first != last {
            return Err(Error::Edit(
                "This cell belongs to a hyperlink that spans multiple cells.",
            ));
        }
        if let Some((_, id)) = link.attrs.iter().find(|(key, _)| key.ends_with(":id")) {
            relationship_ids.insert(id.clone());
        }
    }
    links.children = retained;
    Ok(relationship_ids)
}

fn cell_range(reference: &str) -> Option<((u32, u32), (u32, u32))> {
    let (first, last) = reference.split_once(':').unwrap_or((reference, reference));
    let first = grid::cell_ref(first).ok()?;
    let last = grid::cell_ref(last).ok()?;
    Some((
        (first.0.min(last.0), first.1.min(last.1)),
        (first.0.max(last.0), first.1.max(last.1)),
    ))
}

fn references(element: &El, id: &str) -> bool {
    element
        .attrs
        .iter()
        .any(|(key, value)| key.contains(':') && value == id)
        || element.elements().any(|child| references(child, id))
}

fn valid_new_web_target(url: &str) -> bool {
    if !web_url(url) || url.len() > 8192 || url.contains(['\\', '<', '>', '"', '^', '`', '{', '}', '|'])
        || url.chars().any(|c| matches!(c, '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2060}'..='\u{2069}' | '\u{feff}'))
    {
        return false;
    }
    let Some((scheme, tail)) = url.split_once(':') else {
        return false;
    };
    if scheme.eq_ignore_ascii_case("mailto") {
        // Mailto query parameters are outside the supported authoring format.
        return !tail.contains(['?', '#', '/', '%'])
            && tail.rsplit_once('@').is_some_and(|(recipient, host)| {
                recipient.split('.').all(|part| {
                    !part.is_empty()
                        && part
                            .chars()
                            .all(|c| c.is_alphanumeric() || "!$&'*+-=_~".contains(c))
                }) && valid_host(host)
            });
    }
    if tail.match_indices('%').any(|(offset, _)| {
        !tail
            .as_bytes()
            .get(offset + 1..offset + 3)
            .is_some_and(|digits| digits.iter().all(u8::is_ascii_hexdigit))
    }) {
        return false;
    }
    let Some(authority) = tail
        .strip_prefix("//")
        .and_then(|tail| tail.split(['/', '?', '#']).next())
    else {
        return false;
    };
    if authority.starts_with('[') {
        return authority[1..].split_once(']').is_some_and(|(host, tail)| {
            host.parse::<Ipv6Addr>().is_ok()
                && (tail.is_empty() || tail.strip_prefix(':').is_some_and(valid_port))
        });
    }
    authority.rsplit_once(':').map_or_else(
        || valid_host(authority),
        |(host, port)| valid_host(host) && valid_port(port),
    )
}

fn valid_port(port: &str) -> bool {
    !port.is_empty() && port.bytes().all(|b| b.is_ascii_digit()) && port.parse::<u16>().is_ok()
}

fn valid_host(host: &str) -> bool {
    host.strip_suffix('.')
        .unwrap_or(host)
        .split('.')
        .all(|label| {
            !label.is_empty()
                && !label.starts_with('-')
                && !label.ends_with('-')
                && label.chars().all(|c| c.is_alphanumeric() || c == '-')
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::editing::style::CellStyle;

    #[test]
    fn adds_and_replaces_links_without_changing_existing_cells() -> Result<(), Error> {
        let mut book = WorkbookSession::open(crate::new_workbook()?.into())?;
        let target_sheet = book.add_sheet()?;
        book.rename_sheet(target_sheet, "Owner's data")?;
        book.set_cell(0, 0, 0, CellValue::Text("Existing text"))?;
        book.set_cell_styles(
            0,
            vec![(
                0,
                0,
                CellStyle {
                    fill: Some(0xffc000),
                    ..CellStyle::default()
                },
            )],
        )?;
        book.set_cell(0, 0, 2, CellValue::Formula("1+2"))?;
        let web = "https://example.invalid/path?one=1&two=2";
        let email = "mailto:team@example.invalid";
        assert!(book.set_cell_hyperlink(0, 0, 0, HyperlinkDestination::External(web))?);
        assert!(!book.set_cell_hyperlink(0, 0, 0, HyperlinkDestination::External(web))?);
        assert!(book.set_cell_hyperlink(0, 0, 1, HyperlinkDestination::External(email))?);
        assert!(book.set_cell_hyperlink(
            0,
            0,
            2,
            HyperlinkDestination::Cell(target_sheet, 1, 2),
        )?);

        let mut book = WorkbookSession::open(book.save_bytes()?.into())?;
        assert_eq!(book.cell(0, 0, 0)?.value.unwrap().text, "Existing text");
        assert_eq!(book.cell_style(0, 0, 0).unwrap().fill, Some(0xffc000));
        assert_eq!(book.cell(0, 0, 1)?.value.unwrap().text, email);
        assert_eq!(book.cell(0, 0, 2)?.formula.as_deref(), Some("1+2"));
        assert!(matches!(
            book.hyperlink_destination(0, 0, 0),
            Some(HyperlinkDestination::External(url)) if url == web
        ));
        assert!(matches!(
            book.hyperlink_destination(0, 0, 2),
            Some(HyperlinkDestination::Cell(sheet, 1, 2)) if sheet == target_sheet
        ));
        assert!(book.set_cell_hyperlink(
            0,
            0,
            0,
            HyperlinkDestination::Cell(target_sheet, 2, 3)
        )?);
        let reopened = WorkbookSession::open(book.save_bytes()?.into())?;
        assert!(matches!(
            reopened.hyperlink_destination(0, 0, 0),
            Some(HyperlinkDestination::Cell(sheet, 2, 3)) if sheet == target_sheet
        ));
        assert!(matches!(
            reopened.hyperlink_destination(0, 0, 1),
            Some(HyperlinkDestination::External(url)) if url == email
        ));
        Ok(())
    }

    #[test]
    fn refuses_invalid_targets_and_existing_hyperlink_ranges() -> Result<(), Error> {
        let mut book = WorkbookSession::open(crate::new_workbook()?.into())?;
        for url in [
            "javascript:alert(1)",
            "file:///etc/hosts",
            "https:///path",
            "https://example.invalid:99999/",
            "https://someone@example.invalid/",
            "https://example.invalid/%XY",
            "https://example..invalid/",
            "mailto:team@example.invalid?subject=Hello",
            "mailto:team",
            "mailto:tea(m@example.invalid",
        ] {
            assert!(
                book.set_cell_hyperlink(0, 0, 0, HyperlinkDestination::External(url))
                    .is_err(),
                "{url}"
            );
        }
        assert_eq!(book.cell(0, 0, 0)?.state, CellState::Blank);
        assert!(book.cell_hyperlink(0, 0, 0).is_none());

        let bytes = book.save_bytes()?;
        let parts = Parts::open(&Workbook::open(&bytes)?)?;
        let path = parts.sheets[0].as_deref().unwrap();
        let mut package = LazyPackage::open(&bytes, &PACKAGE_LIMITS)?;
        let (mut worksheet, _) = trees(&mut package, path)?;
        let links = hyperlink_list(&mut worksheet)?;
        links.push(
            El::new(qualified(links, "hyperlink"))
                .with_attr("ref", "A1:B2")
                .with_attr("location", "C3"),
        );
        let bytes = opc::rewrite_parts(
            &bytes,
            &PACKAGE_LIMITS,
            [(opc::normalize(path), opc::encode_xml(&worksheet))].into(),
        )?;
        let mut book = WorkbookSession::open(bytes.into())?;
        assert!(
            book.set_cell_hyperlink(0, 1, 1, HyperlinkDestination::Cell(0, 0, 0))
                .is_err()
        );
        assert!(matches!(
            book.hyperlink_destination(0, 1, 1),
            Some(HyperlinkDestination::Cell(0, 2, 2))
        ));
        Ok(())
    }
}
