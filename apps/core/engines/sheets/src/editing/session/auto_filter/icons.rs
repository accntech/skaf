use std::{collections::BTreeSet, ops::RangeInclusive};

use xml_tree::{El, Local};

use super::{Scalar, WorkbookSession};
use crate::editing::{
    grid,
    session::{gridcraft, sheet_position},
    style::CellMerge,
};

#[derive(Debug)]
struct Threshold {
    kind: String,
    source: String,
    inclusive: bool,
}

#[derive(Debug)]
pub(crate) struct IconFormatting {
    ranges: Vec<CellMerge>,
    set: String,
    priority: u32,
    reverse: bool,
    thresholds: Vec<Threshold>,
    custom: Vec<Option<(String, u8)>>,
}

pub(in crate::editing) fn read_icons(sheet: &El) -> Vec<IconFormatting> {
    let groups = sheet.children("x:conditionalFormatting").chain(
        sheet
            .child("x:extLst")
            .into_iter()
            .flat_map(|ext| ext.children("x:ext"))
            .flat_map(|ext| ext.children(Local("conditionalFormattings")))
            .flat_map(|group| group.children(Local("conditionalFormatting"))),
    );
    let mut rules = Vec::new();
    for group in groups.take(4096) {
        let Some(addresses) = group
            .attr("sqref")
            .map(str::to_owned)
            .or_else(|| group.child(Local("sqref")).map(El::deep_text))
        else {
            continue;
        };
        let ranges: Vec<_> = addresses
            .split_ascii_whitespace()
            .take(4096)
            .filter_map(|address| {
                let (a, b) = address.split_once(':').unwrap_or((address, address));
                let (first_row, first_col) = grid::cell_ref(a).ok()?;
                let (last_row, last_col) = grid::cell_ref(b).ok()?;
                (first_row <= last_row && first_col <= last_col).then_some(CellMerge {
                    first_row,
                    first_col,
                    last_row,
                    last_col,
                })
            })
            .collect();
        if ranges.is_empty() {
            continue;
        }
        for rule in group
            .children(Local("cfRule"))
            .filter(|rule| rule.attr("type") == Some("iconSet"))
            .take(256)
        {
            let Some(set) = rule.child(Local("iconSet")) else {
                continue;
            };
            let thresholds: Vec<_> = set
                .children(Local("cfvo"))
                .filter_map(|node| {
                    Some(Threshold {
                        kind: node.attr("type")?.to_owned(),
                        source: node
                            .attr("val")
                            .map(str::to_owned)
                            .or_else(|| node.child(Local("f")).map(El::deep_text))
                            .unwrap_or_default(),
                        inclusive: super::rule::on(node, "gte", true),
                    })
                })
                .take(6)
                .collect();
            if !(2..=5).contains(&thresholds.len()) {
                continue;
            }
            let custom = set
                .children(Local("cfIcon"))
                .take(5)
                .map(|node| {
                    let name = node.attr("iconSet")?;
                    (name != "NoIcons")
                        .then_some((name.to_owned(), node.attr("iconId")?.parse().ok()?))
                })
                .collect();
            rules.push(IconFormatting {
                ranges: ranges.clone(),
                set: set.attr("iconSet").unwrap_or("3TrafficLights1").to_owned(),
                priority: rule
                    .attr("priority")
                    .and_then(|v| v.parse().ok())
                    .unwrap_or(u32::MAX),
                reverse: super::rule::on(set, "reverse", false),
                thresholds,
                custom,
            });
        }
    }
    rules.sort_by_key(|rule| rule.priority);
    rules
}

pub(super) struct IconMatch<'a> {
    format: &'a IconFormatting,
    thresholds: Vec<(f64, bool)>,
}

impl<'a> IconMatch<'a> {
    pub(super) fn at(sets: &[Self], row: u32, col: u32, value: &Scalar) -> Option<(&'a str, u8)> {
        let Scalar::Number(value) = value else {
            return None;
        };
        let set = sets.iter().find(|set| {
            set.format
                .ranges
                .iter()
                .any(|range| range.contains(row, col))
        })?;
        let mut item = set
            .thresholds
            .iter()
            .rposition(|&(threshold, inclusive)| {
                *value > threshold || (inclusive && *value == threshold)
            })
            .unwrap_or(0);
        if set.format.reverse {
            item = set.thresholds.len() - 1 - item;
        }
        if let Some(custom) = set.format.custom.get(item) {
            custom.as_ref().map(|(name, index)| (name.as_str(), *index))
        } else {
            Some((&set.format.set, item as u8))
        }
    }
}

impl WorkbookSession {
    /// Resolve conditional formatting icons for a span within a column.
    pub fn conditional_icons(
        &self,
        sheet: usize,
        col: u32,
        rows: RangeInclusive<u32>,
    ) -> impl Iterator<Item = (u32, &str, u8)> {
        let sheet = self.sheet_at(sheet);
        let sets = self.filter_icons(sheet, |format| {
            format.ranges.iter().any(|range| {
                (range.first_col..=range.last_col).contains(&col)
                    && range.first_row <= *rows.end()
                    && *rows.start() <= range.last_row
            })
        });
        rows.filter_map(move |row| {
            let value = self.model.lookup(&self.changes, (sheet, row, col));
            let (set, index) = IconMatch::at(&sets, row, col, &value)?;
            Some((row, set, index))
        })
    }

    pub(super) fn filter_icons(
        &self,
        sheet: usize,
        includes: impl Fn(&IconFormatting) -> bool,
    ) -> Vec<IconMatch<'_>> {
        self.model
            .icon_formats
            .get(sheet)
            .into_iter()
            .flatten()
            .filter(|format| includes(format))
            .filter_map(|format| {
                let needs_distribution = format.thresholds.iter().any(|threshold| {
                    matches!(
                        threshold.kind.as_str(),
                        "min" | "max" | "autoMin" | "autoMax" | "percent" | "percentile"
                    )
                });
                let mut numbers = Vec::new();
                if needs_distribution {
                    let mut positions = BTreeSet::new();
                    for range in &format.ranges {
                        let scan = (sheet, range.first_row, 0)..=(sheet, range.last_row, u32::MAX);
                        let addresses = self
                            .model
                            .source
                            .range(scan.clone())
                            .map(|(&at, _)| at)
                            .chain(self.changes.edits.range(scan.clone()).map(|(&at, _)| at))
                            .chain(self.changes.spill_values.range(scan).map(|(&at, _)| at));
                        positions
                            .extend(addresses.filter(|&(_, row, col)| range.contains(row, col)));
                    }
                    numbers = positions
                        .into_iter()
                        .filter_map(|at| match self.model.lookup(&self.changes, at) {
                            Scalar::Number(value) => Some(value),
                            _ => None,
                        })
                        .collect();
                    numbers.sort_unstable_by(f64::total_cmp);
                }
                let origin = format.ranges.first()?;
                let thresholds = format
                    .thresholds
                    .iter()
                    .enumerate()
                    .map(|(index, threshold)| {
                        if index == 0 {
                            return Some((f64::NEG_INFINITY, true));
                        }
                        let source = threshold.source.as_str();
                        let number = match threshold.kind.as_str() {
                            "min" | "autoMin" => *numbers.first()?,
                            "max" | "autoMax" => *numbers.last()?,
                            "num" => source.parse().ok()?,
                            "percent" => {
                                let low = numbers.first()?;
                                let high = numbers.last()?;
                                low + (high - low) * source.parse::<f64>().ok()?.clamp(0., 100.)
                                    / 100.
                            }
                            "percentile" => {
                                let place = numbers.len().checked_sub(1)? as f64
                                    * source.parse::<f64>().ok()?.clamp(0., 100.)
                                    / 100.;
                                let a = numbers.get(place.floor() as usize)?;
                                let b = numbers.get(place.ceil() as usize)?;
                                a + (b - a) * place.fract()
                            }
                            "formula" => self.icon_formula(
                                sheet,
                                origin.first_row,
                                origin.first_col,
                                source,
                            )?,
                            _ => return None,
                        };
                        Some((number, threshold.inclusive))
                    })
                    .collect::<Option<_>>()?;
                Some(IconMatch { format, thresholds })
            })
            .collect()
    }

    fn icon_formula(&self, sheet: usize, row: u32, col: u32, source: &str) -> Option<f64> {
        if let Ok(value) = source.parse::<f64>() {
            return Some(value);
        }
        let expression = gridcraft::parse(source)?;
        let order = self.order.as_deref();
        let book = self.model.calculation_book(&self.changes, order);
        match gridcraft::evaluate(
            &expression,
            (sheet_position(order, sheet), row, col),
            &book,
            &self.model.parts.external_links,
            super::super::current_serial(),
            &mut |(sheet, row, col), _| {
                let sheet = order.map_or(sheet, |order| order.by_position[sheet]);
                self.model.lookup(&self.changes, (sheet, row, col))
            },
        ) {
            gridcraft::FormulaResult::Scalar(Scalar::Number(value)) => Some(value),
            _ => None,
        }
    }
}
