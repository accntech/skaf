use std::collections::BTreeMap;

use opc::LazyPackage;
use xml_tree::El;

use super::{WorkbookSession, grid};
use crate::editing::{Coord, style::CellMerge};

mod create;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CellHyperlink {
    External(String),
    Location(String),
}

pub enum HyperlinkDestination<'a> {
    External(&'a str),
    Cell(usize, u32, u32),
}

#[derive(Debug, Default)]
pub(super) struct SheetHyperlinks {
    cells: BTreeMap<Coord, CellHyperlink>,
    ranges: Vec<(Coord, Coord, CellHyperlink)>,
}

impl SheetHyperlinks {
    pub(super) fn read(tree: &El, package: &mut LazyPackage<'_>, part: &str) -> Self {
        let mut result = Self::default();
        let Some(links) = tree.child("x:hyperlinks") else {
            return result;
        };
        let rels = package.rels(part).ok();
        for link in links.children("x:hyperlink") {
            let Some(reference) = link.attr("ref") else {
                continue;
            };
            let (first, last) = reference.split_once(':').unwrap_or((reference, reference));
            let (Ok(first), Ok(last)) = (grid::cell_ref(first), grid::cell_ref(last)) else {
                continue;
            };
            let location = link
                .attr("location")
                .filter(|location| !location.is_empty());
            let destination = if let Some(id) = link.attr("r:id") {
                let Some(rel) = rels.as_ref().and_then(|rels| rels.by_id(id)).filter(|rel| {
                    rel.external && rel.kind() == "hyperlink" && web_url(&rel.target)
                }) else {
                    continue;
                };
                let url = match location {
                    Some(location) if !rel.target.contains('#') => {
                        format!("{}#{location}", rel.target)
                    }
                    _ => rel.target.clone(),
                };
                if !web_url(&url) {
                    continue;
                }
                CellHyperlink::External(url)
            } else if let Some(location) = location {
                CellHyperlink::Location(location.to_owned())
            } else {
                continue;
            };
            if first == last {
                result.cells.insert(first, destination);
            } else {
                result.ranges.push((first, last, destination));
            }
        }
        result
    }
}

fn web_url(url: &str) -> bool {
    let Some((scheme, target)) = url.split_once(':') else {
        return false;
    };
    !url.chars().any(char::is_whitespace)
        && !url.chars().any(char::is_control)
        && ((scheme.eq_ignore_ascii_case("https") || scheme.eq_ignore_ascii_case("http"))
            && target
                .strip_prefix("//")
                .is_some_and(|host| !host.is_empty())
            || scheme.eq_ignore_ascii_case("mailto") && !target.is_empty())
}

impl WorkbookSession {
    pub fn has_cell_hyperlinks_in(&self, sheet: usize, range: CellMerge) -> bool {
        let Some(links) = self.model.hyperlinks.get(self.sheet_at(sheet)) else {
            return false;
        };
        links
            .cells
            .range((range.first_row, 0)..=(range.last_row, u32::MAX))
            .any(|(&(row, col), _)| range.contains(row, col))
            || links.ranges.iter().any(|&(first, last, _)| {
                range.overlaps(CellMerge {
                    first_row: first.0,
                    first_col: first.1,
                    last_row: last.0,
                    last_col: last.1,
                })
            })
    }

    pub fn cell_hyperlink(&self, sheet: usize, row: u32, column: u32) -> Option<&CellHyperlink> {
        let links = self.model.hyperlinks.get(self.sheet_at(sheet))?;
        links.cells.get(&(row, column)).or_else(|| {
            links.ranges.iter().find_map(|(first, last, link)| {
                ((first.0..=last.0).contains(&row) && (first.1..=last.1).contains(&column))
                    .then_some(link)
            })
        })
    }

    pub fn hyperlink_destination(
        &self,
        sheet: usize,
        row: u32,
        column: u32,
    ) -> Option<HyperlinkDestination<'_>> {
        match self.cell_hyperlink(sheet, row, column)? {
            CellHyperlink::External(url) => Some(HyperlinkDestination::External(url)),
            CellHyperlink::Location(location) => {
                let location = location.strip_prefix('#').unwrap_or(location);
                if let Some((name, addr)) = location.rsplit_once('!') {
                    let name = name
                        .strip_prefix('\'')
                        .and_then(|name| name.strip_suffix('\''))
                        .map(|name| name.replace("''", "'"))
                        .unwrap_or_else(|| name.to_owned());
                    let sheet = self
                        .model
                        .names
                        .iter()
                        .position(|candidate| candidate.eq_ignore_ascii_case(&name))?;
                    let sheet = self.position_of(sheet);
                    let (row, column) =
                        grid::cell_ref(&addr.split(':').next()?.replace('$', "")).ok()?;
                    return Some(HyperlinkDestination::Cell(sheet, row, column));
                }
                if let Ok((row, column)) = grid::cell_ref(&location.replace('$', "")) {
                    return Some(HyperlinkDestination::Cell(sheet, row, column));
                }
                let range = self
                    .named_ranges()
                    .iter()
                    .filter(|range| range.name.eq_ignore_ascii_case(location))
                    .find(|range| range.scope.is_none() || range.scope == Some(sheet))?;
                let (sheet, row, column) = range.first_cell;
                Some(HyperlinkDestination::Cell(sheet, row, column))
            }
        }
    }
}
