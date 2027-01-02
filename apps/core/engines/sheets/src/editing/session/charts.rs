//! Create editable Excel charts linked to worksheet ranges.

use std::collections::{BTreeMap, HashSet};

use opc::LazyPackage;
use xml_tree::{El, Local, Node};

use super::DrawingMarker as ChartMarker;
#[cfg(test)]
use super::drawings::write_marker;
use super::drawings::{EMU_PER_PIXEL, read_marker};
use super::{CellKind, CellMerge, DrawingObject, WorkbookSession, grid};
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

const CHART: &str = "http://schemas.openxmlformats.org/drawingml/2006/chart";
const DRAWING: &str = "http://schemas.openxmlformats.org/drawingml/2006/spreadsheetDrawing";
const GRAPHIC: &str = "http://schemas.openxmlformats.org/drawingml/2006/main";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChartKind {
    Column,
    Bar,
    Line,
    Area,
    Pie,
    Doughnut,
    Scatter,
}

impl ChartKind {
    pub const ALL: [Self; 7] = [
        Self::Column,
        Self::Bar,
        Self::Line,
        Self::Area,
        Self::Pie,
        Self::Doughnut,
        Self::Scatter,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Column => "Column",
            Self::Bar => "Bar",
            Self::Line => "Line",
            Self::Area => "Area",
            Self::Pie => "Pie",
            Self::Doughnut => "Doughnut",
            Self::Scatter => "Scatter",
        }
    }

    fn element(self) -> &'static str {
        match self {
            Self::Column | Self::Bar => "barChart",
            Self::Line => "lineChart",
            Self::Area => "areaChart",
            Self::Pie => "pieChart",
            Self::Doughnut => "doughnutChart",
            Self::Scatter => "scatterChart",
        }
    }

    pub fn circular(self) -> bool {
        matches!(self, Self::Pie | Self::Doughnut)
    }
}

#[derive(Debug)]
pub struct ChartData {
    pub labels: Vec<String>,
    pub x_values: Vec<Option<f64>>,
    pub series: Vec<ChartSeries>,
    label_column: Option<u32>,
    first_data_row: u32,
    last_data_row: u32,
    has_header: bool,
}

#[derive(Debug)]
pub struct ChartSeries {
    pub name: String,
    pub values: Vec<Option<f64>>,
    column: u32,
}

/// A worksheet chart backed by direct references to one rectangular source range.
#[derive(Debug)]
pub struct WorksheetChart {
    pub kind: ChartKind,
    pub title: String,
    pub anchor: (u32, u32),
    pub offset: (f32, f32),
    pub size: (f32, f32),
    pub end: Option<ChartMarker>,
    pub(super) drawing_index: usize,
    range: CellMerge,
    has_header: bool,
    labels: bool,
}

impl WorksheetChart {
    pub const MIN_SIZE: (f32, f32) = (120., 90.);
    pub const MAX_SIZE: (f32, f32) = (1600., 1200.);
}

pub(super) fn read_worksheet_charts(
    worksheet: &El,
    package: &mut LazyPackage<'_>,
    path: &str,
    name: &str,
) -> Vec<WorksheetChart> {
    let read = |package: &mut LazyPackage<'_>| -> Option<Vec<_>> {
        let id = worksheet.child("x:drawing")?.attr("r:id")?;
        let rels = package.rels(path).ok()?;
        let drawing = rels
            .by_id(id)
            .filter(|link| !link.external && link.kind() == "drawing")?;
        let root = trees(package, &drawing.target).ok()?.0;
        let links = package.rels(&drawing.target).ok()?;
        Some(
            root.elements()
                .take(64)
                .enumerate()
                .filter_map(|(drawing_index, anchor)| {
                    let start = read_marker(anchor.child(Local("from"))?)?;
                    let end = anchor.child(Local("to")).and_then(read_marker);
                    let size = anchor
                        .child(Local("ext"))
                        .and_then(|extent| {
                            let width =
                                extent.attr("cx")?.parse::<u32>().ok()? as f32 / EMU_PER_PIXEL;
                            let height =
                                extent.attr("cy")?.parse::<u32>().ok()? as f32 / EMU_PER_PIXEL;
                            Some((
                                width.clamp(WorksheetChart::MIN_SIZE.0, WorksheetChart::MAX_SIZE.0),
                                height
                                    .clamp(WorksheetChart::MIN_SIZE.1, WorksheetChart::MAX_SIZE.1),
                            ))
                        })
                        .unwrap_or((560., 280.));
                    let frame = anchor
                        .child(Local("graphicFrame"))?
                        .child(Local("graphic"))?
                        .child(Local("graphicData"))?
                        .child(Local("chart"))?;
                    let id = frame
                        .attrs
                        .iter()
                        .find(|(key, _)| key.rsplit(':').next() == Some("id"))?
                        .1
                        .as_str();
                    let link = links
                        .by_id(id)
                        .filter(|link| !link.external && link.kind() == "chart")?;
                    let chart_xml = trees(package, &link.target).ok()?.0;
                    let chart = chart_xml.child(Local("chart"))?;
                    let mut entry = read_chart(chart, name)?;
                    entry.anchor = start.cell;
                    entry.offset = start.offset;
                    entry.size = size;
                    entry.end = end;
                    entry.drawing_index = drawing_index;
                    Some(entry)
                })
                .collect(),
        )
    };
    read(package).unwrap_or_default()
}

fn read_chart(chart: &El, name: &str) -> Option<WorksheetChart> {
    let plot = chart.child(Local("plotArea"))?;
    let mut types = plot.elements().filter(|layer| {
        ChartKind::ALL
            .iter()
            .any(|kind| layer.is(Local(kind.element())))
    });
    let layer = types.next()?;
    if types.next().is_some() {
        return None;
    }
    let mut kind = ChartKind::ALL
        .into_iter()
        .find(|kind| layer.is(Local(kind.element())))?;
    if kind == ChartKind::Column && layer.child_attr(Local("barDir"), "val") == Some("bar") {
        kind = ChartKind::Bar;
    }
    let read_range = |formula: &El| {
        let formula = formula.deep_text();
        let (owner, range) = formula.rsplit_once('!')?;
        let owner = owner
            .strip_prefix('\'')
            .and_then(|value| value.strip_suffix('\''))
            .map_or_else(|| owner.to_owned(), |value| value.replace("''", "'"));
        if !owner.eq_ignore_ascii_case(name) {
            return None;
        }
        let (start, end) = range.split_once(':').unwrap_or((range, range));
        let start = grid::cell_ref(start).ok()?;
        let end = grid::cell_ref(end).ok()?;
        (start.0 <= end.0 && start.1 == end.1).then_some((start.0, end.0, start.1))
    };
    let references = |series: &El, tag: &str| {
        let node = series.child(Local(tag))?;
        let link = node.elements().find_map(|item| item.child(Local("f")))?;
        read_range(link)
    };
    let mut series = layer.children(Local("ser"));
    let first = series.next()?;
    let values = if kind == ChartKind::Scatter {
        "yVal"
    } else {
        "val"
    };
    let cats = if kind == ChartKind::Scatter {
        "xVal"
    } else {
        "cat"
    };
    let (start, end, col) = references(first, values)?;
    let labels = references(first, cats);
    if labels.is_some_and(|(first, last, label)| first != start || last != end || label + 1 != col)
    {
        return None;
    }
    let header = references(first, "tx")
        .is_some_and(|(row, end, heading)| row == end && row + 1 == start && heading == col);
    let mut last = col;
    for item in series {
        last += 1;
        if last - col >= 12
            || references(item, values) != Some((start, end, last))
            || references(item, cats) != labels
        {
            return None;
        }
    }
    if end - start >= 1000 || (kind == ChartKind::Scatter && labels.is_none()) {
        return None;
    }
    let mut title = String::new();
    if let Some(rich) = chart
        .child(Local("title"))
        .and_then(|node| node.child(Local("tx")))
        .and_then(|node| node.child(Local("rich")))
    {
        for run in rich.elements().flat_map(El::elements) {
            if let Some(text) = run.child(Local("t")) {
                title.push_str(&text.deep_text());
            }
        }
    }
    Some(WorksheetChart {
        kind,
        title,
        anchor: (0, 0),
        offset: (0., 0.),
        size: (0., 0.),
        end: None,
        drawing_index: 0,
        has_header: header,
        labels: labels.is_some(),
        range: CellMerge {
            first_row: start - u32::from(header),
            last_row: end,
            first_col: labels.map_or(col, |(_, _, label)| label),
            last_col: last,
        },
    })
}

impl WorkbookSession {
    pub fn worksheet_charts(&self, sheet: usize) -> &[WorksheetChart] {
        self.model
            .charts
            .get(self.sheet_at(sheet))
            .map_or(&[], Vec::as_slice)
    }

    pub fn worksheet_chart_data(
        &self,
        sheet: usize,
        chart: &WorksheetChart,
    ) -> Result<ChartData, Error> {
        self.chart_data(
            sheet,
            chart.range,
            chart.has_header,
            chart.labels,
            chart.kind,
        )
    }

    pub fn resize_chart(
        &mut self,
        sheet: usize,
        index: usize,
        start: ChartMarker,
        end: ChartMarker,
        size: (f32, f32),
    ) -> Result<bool, Error> {
        self.resize_drawing(sheet, DrawingObject::Chart(index), start, end, size)
    }

    pub fn chart_data(
        &self,
        sheet: usize,
        range: CellMerge,
        has_header: bool,
        first_column_labels: bool,
        kind: ChartKind,
    ) -> Result<ChartData, Error> {
        grid::coordinate(range.first_row, range.first_col)?;
        grid::coordinate(range.last_row, range.last_col)?;
        if range.last_row < range.first_row || range.last_col < range.first_col {
            return Err(Error::Edit("Select a rectangular chart range."));
        }
        let label_column = first_column_labels.then_some(range.first_col);
        if kind == ChartKind::Scatter && label_column.is_none() {
            return Err(Error::Edit(
                "Select the numeric X values in the first column.",
            ));
        }
        let first_data_row = range.first_row + u32::from(has_header);
        let first_series = range.first_col + u32::from(first_column_labels);
        if first_data_row > range.last_row || first_series > range.last_col {
            return Err(Error::Edit(
                "Select at least one row and column of chart values.",
            ));
        }
        if range.last_row - first_data_row >= 1000 || range.last_col - first_series >= 12 {
            return Err(Error::Edit(
                "Charts support up to 1,000 rows and 12 series.",
            ));
        }
        if kind.circular() && first_series != range.last_col {
            return Err(Error::Edit(
                "Select one value column for a pie or doughnut chart.",
            ));
        }
        let read = |row, column| self.cell(sheet, row, column).map(|cell| cell.value);
        let numeric = |row, column| {
            read(row, column).map(|value| {
                value
                    .filter(|value| value.kind == CellKind::Number)
                    .and_then(|value| value.text.parse::<f64>().ok())
                    .filter(|n| n.is_finite())
            })
        };
        let rows = first_data_row..=range.last_row;
        let labels = rows
            .clone()
            .map(|row| {
                if let Some(column) = label_column {
                    return Ok(read(row, column)?.map_or_else(String::new, |value| value.text));
                }
                Ok((row - first_data_row + 1).to_string())
            })
            .collect::<Result<Vec<_>, Error>>()?;
        let x_values = if kind == ChartKind::Scatter {
            rows.clone()
                .map(|row| numeric(row, range.first_col))
                .collect::<Result<Vec<_>, _>>()?
        } else {
            Vec::new()
        };
        let mut series = Vec::new();
        for column in first_series..=range.last_col {
            let name = if has_header {
                read(range.first_row, column)?.map(|value| value.text)
            } else {
                None
            };
            let name = name
                .filter(|name| !name.trim().is_empty())
                .unwrap_or_else(|| format!("Series {}", column - first_series + 1));
            let values = rows
                .clone()
                .map(|row| numeric(row, column))
                .collect::<Result<Vec<_>, _>>()?;
            series.push(ChartSeries {
                name,
                values,
                column,
            });
        }
        let valid = if kind.circular() {
            series[0].values.iter().flatten().all(|&n| n >= 0.)
                && series[0].values.iter().flatten().any(|&n| n > 0.)
        } else if kind == ChartKind::Scatter {
            series.iter().any(|series| {
                series
                    .values
                    .iter()
                    .zip(&x_values)
                    .any(|(y, x)| x.is_some() && y.is_some())
            })
        } else {
            series
                .iter()
                .any(|series| series.values.iter().any(Option::is_some))
        };
        if !valid {
            return Err(Error::Edit(if kind.circular() {
                "Pie and doughnut charts need nonnegative values with at least one positive number."
            } else {
                "Select numeric data for the chart."
            }));
        }
        Ok(ChartData {
            labels,
            x_values,
            series,
            label_column,
            first_data_row,
            last_data_row: range.last_row,
            has_header,
        })
    }

    pub fn create_chart(
        &mut self,
        sheet: usize,
        range: CellMerge,
        title: &str,
        has_header: bool,
        first_column_labels: bool,
        kind: ChartKind,
    ) -> Result<(), Error> {
        self.check_layout_target(self.sheet_at(sheet), range.first_row, range.first_col)?;
        if title.chars().count() > 255 || !title.chars().all(xml_tree::is_xml_char) {
            return Err(Error::Edit(
                "Use up to 255 valid characters for the chart title.",
            ));
        }
        let data = self.chart_data(sheet, range, has_header, first_column_labels, kind)?;
        let name = self
            .sheet_names()
            .get(sheet)
            .ok_or(Error::SheetIndex(sheet))?;
        let element = chart_element(kind, title, name, &data);
        self.install_chart_part(sheet, range, element, "chart")
    }

    pub(super) fn install_chart_part(
        &mut self,
        sheet: usize,
        range: CellMerge,
        element: El,
        part_stem: &str,
    ) -> Result<(), Error> {
        let bytes = self.save_bytes()?;
        let parts = Parts::open(&Workbook::open(&bytes)?)?;
        let sheet_path = parts
            .sheets
            .get(sheet)
            .and_then(Option::as_deref)
            .ok_or(Error::UnsupportedEdit)?;
        let mut package = LazyPackage::open(&bytes, &PACKAGE_LIMITS)?;
        let (mut worksheet, canonical) = trees(&mut package, sheet_path)?;
        if namespace(&worksheet) != Some(TRANSITIONAL) {
            return Err(Error::Edit(
                "Charts can be added to standard Excel XML worksheets.",
            ));
        }
        let mut types = trees(&mut package, CONTENT_TYPES)?.0;
        let root = opc::dir_of(&parts.main);
        let chart_path = free_part(&package, &types, root, "charts", part_stem)?;
        override_type(
            &mut types,
            &chart_path,
            "application/vnd.openxmlformats-officedocument.drawingml.chart+xml",
        );
        let mut replacements = BTreeMap::new();
        let mut additions = BTreeMap::from([(chart_path.clone(), opc::encode_xml(&element))]);
        let existing = if let Some(drawing) = canonical.child("x:drawing") {
            let id = drawing
                .attr("r:id")
                .ok_or(Error::Edit("The worksheet drawing is missing its link."))?;
            let relations = package.rels(sheet_path)?;
            let relation = relations
                .by_id(id)
                .filter(|rel| !rel.external && rel.kind() == "drawing")
                .ok_or(Error::Edit("The worksheet drawing link is invalid."))?;
            Some(relation.target.clone())
        } else {
            None
        };
        let drawing_path = if let Some(path) = existing.as_ref() {
            path.clone()
        } else {
            let target = free_part(&package, &types, root, "drawings", "drawing")?;
            let id = attach_relation(
                &mut package,
                sheet_path,
                &target,
                "drawing",
                &mut replacements,
                &mut additions,
            )?;
            let reference = El::new(qualified(&worksheet, "drawing"))
                .with_attr("xmlns:r", TRANSITIONAL_RELS)
                .with_attr("r:id", id);
            let position = worksheet.children.iter().position(|node| matches!(node, Node::El(el) if matches!(el.local(),
                "legacyDrawing" | "legacyDrawingHF" | "drawingHF" | "picture" | "oleObjects" | "controls"
                    | "webPublishItems" | "tableParts" | "extLst"
            ))).unwrap_or(worksheet.children.len());
            worksheet.children.insert(position, reference.into());
            replacements.insert(opc::normalize(sheet_path), opc::encode_xml(&worksheet));
            override_type(
                &mut types,
                &target,
                "application/vnd.openxmlformats-officedocument.drawing+xml",
            );
            target
        };
        let mut drawing = if existing.is_some() {
            trees(&mut package, &drawing_path)?.0
        } else {
            El::new("xdr:wsDr").with_attr("xmlns:xdr", DRAWING)
        };
        if !drawing.is(Local("wsDr")) {
            return Err(Error::Edit("The worksheet drawing format is unsupported."));
        }
        let id = attach_relation(
            &mut package,
            &drawing_path,
            &chart_path,
            "chart",
            &mut replacements,
            &mut additions,
        )?;
        let next = drawing
            .elements()
            .flat_map(El::elements)
            .flat_map(El::elements)
            .flat_map(El::elements)
            .filter(|el| el.is(Local("cNvPr")))
            .filter_map(|el| el.attr("id")?.parse::<u32>().ok())
            .max()
            .unwrap_or(0)
            .checked_add(1)
            .ok_or(Error::TooLarge)?;
        let chart_row = range
            .first_row
            .saturating_add(next.saturating_sub(1).saturating_mul(15))
            .min(grid::MAX_ROWS - 1);
        let chart_col = (range.last_col + 2).min(grid::MAX_COLUMNS - 1);
        drawing.push(chart_anchor(chart_row, chart_col, next, &id));
        if existing.is_some() {
            replacements.insert(opc::normalize(&drawing_path), opc::encode_xml(&drawing));
        } else {
            additions.insert(drawing_path, opc::encode_xml(&drawing));
        }
        replacements.insert(opc::normalize(CONTENT_TYPES), opc::encode_xml(&types));
        self.install_structural_bytes(opc::rewrite_parts_with_additions(
            &bytes,
            &PACKAGE_LIMITS,
            replacements,
            additions,
        )?)?;
        Ok(())
    }
}

fn free_part(
    package: &LazyPackage<'_>,
    types: &El,
    root: &str,
    dir: &str,
    stem: &str,
) -> Result<String, Error> {
    let used: HashSet<_> = types
        .children(Local("Override"))
        .filter_map(|el| el.attr("PartName"))
        .map(opc::normalize)
        .collect();
    (1..=100_000)
        .map(|id| {
            let file = format!("{dir}/{stem}{id}.xml");
            if root.is_empty() {
                file
            } else {
                format!("{root}/{file}")
            }
        })
        .find(|path| !package.has(path) && !used.contains(&opc::normalize(path)))
        .ok_or(Error::TooLarge)
}

pub(super) fn override_type(types: &mut El, path: &str, mime: &str) {
    types.push(
        El::new(qualified(types, "Override"))
            .with_attr("PartName", format!("/{path}"))
            .with_attr("ContentType", mime),
    );
}

pub(super) fn attach_relation(
    package: &mut LazyPackage<'_>,
    from: &str,
    to: &str,
    kind: &str,
    replacements: &mut BTreeMap<String, Vec<u8>>,
    additions: &mut BTreeMap<String, Vec<u8>>,
) -> Result<String, Error> {
    let path = opc::rels_path(from);
    let existing = package.has(&path);
    let mut root = if existing {
        trees(package, &path)?.0
    } else {
        El::new("Relationships").with_attr("xmlns", opc::NS_RELATIONSHIPS)
    };
    let used: HashSet<_> = root
        .children(Local("Relationship"))
        .filter_map(|el| el.attr("Id"))
        .collect();
    let id = (1..=100_000)
        .map(|n| format!("rIdSkaf{n}"))
        .find(|id| !used.contains(id.as_str()))
        .ok_or(Error::TooLarge)?;
    root.push(
        El::new(qualified(&root, "Relationship"))
            .with_attr("Id", &id)
            .with_attr("Type", format!("{TRANSITIONAL_RELS}/{kind}"))
            .with_attr("Target", opc::relative(from, to)),
    );
    if existing {
        replacements.insert(opc::normalize(&path), opc::encode_xml(&root));
    } else {
        additions.insert(path, opc::encode_xml(&root));
    }
    Ok(id)
}

fn chart_anchor(row: u32, col: u32, object: u32, id: &str) -> El {
    let element = |tag| El::new(format!("xdr:{tag}"));
    element("oneCellAnchor")
        .with_attr("xmlns:xdr", DRAWING)
        .with_child(
            element("from")
                .with_child(element("col").with_text(col.to_string()))
                .with_child(element("colOff").with_text("0"))
                .with_child(element("row").with_text(row.to_string()))
                .with_child(element("rowOff").with_text("0")),
        )
        .with_child(
            element("ext")
                .with_attr("cx", 5_400_000)
                .with_attr("cy", 2_700_000),
        )
        .with_child(
            element("graphicFrame")
                .with_child(
                    element("nvGraphicFramePr")
                        .with_child(
                            element("cNvPr")
                                .with_attr("id", object)
                                .with_attr("name", format!("Chart {object}")),
                        )
                        .with_child(element("cNvGraphicFramePr")),
                )
                .with_child(element("xfrm"))
                .with_child(
                    El::new("a:graphic")
                        .with_attr("xmlns:a", GRAPHIC)
                        .with_child(
                            El::new("a:graphicData").with_attr("uri", CHART).with_child(
                                El::new("c:chart")
                                    .with_attr("xmlns:c", CHART)
                                    .with_attr("xmlns:r", TRANSITIONAL_RELS)
                                    .with_attr("r:id", id),
                            ),
                        ),
                ),
        )
        .with_child(element("clientData"))
}

fn val(tag: &str, value: impl ToString) -> El {
    El::new(tag).with_attr("val", value.to_string())
}

pub(super) fn chart_element(
    kind: ChartKind,
    title: &str,
    sheet_name: &str,
    data: &ChartData,
) -> El {
    let mut plot = El::new("plotArea");
    let mut layer = El::new(kind.element());
    match kind {
        ChartKind::Column | ChartKind::Bar => {
            layer.push(val(
                "barDir",
                if kind == ChartKind::Column {
                    "col"
                } else {
                    "bar"
                },
            ));
            layer.push(val("grouping", "clustered"));
        }
        ChartKind::Line | ChartKind::Area => layer.push(val("grouping", "standard")),
        ChartKind::Pie | ChartKind::Doughnut => layer.push(val("varyColors", 1)),
        ChartKind::Scatter => layer.push(val("scatterStyle", "marker")),
    }
    let sheet = format!("'{}'!", sheet_name.replace('\'', "''"));
    let range = |column| {
        format!(
            "{sheet}{}:{}",
            address(data.first_data_row, column),
            address(data.last_data_row, column)
        )
    };
    for (index, series) in data.series.iter().enumerate() {
        let mut item = El::new("ser")
            .with_child(val("idx", index))
            .with_child(val("order", index));
        if data.has_header {
            let header = format!("{sheet}{}", address(data.first_data_row - 1, series.column));
            item.push(El::new("tx").with_child(text_reference(
                Some(header),
                std::slice::from_ref(&series.name),
            )));
        } else {
            item.push(El::new("tx").with_child(El::new("v").with_text(&series.name)));
        }
        let values = numeric_reference(range(series.column), &series.values);
        if kind == ChartKind::Scatter {
            item.push(
                El::new("marker")
                    .with_child(val("symbol", "circle"))
                    .with_child(val("size", 5)),
            );
            item.push(El::new("xVal").with_child(numeric_reference(
                range(data.label_column.unwrap()),
                &data.x_values,
            )));
            item.push(El::new("yVal").with_child(values));
        } else {
            item.push(
                El::new("cat")
                    .with_child(text_reference(data.label_column.map(range), &data.labels)),
            );
            item.push(El::new("val").with_child(values));
        }
        layer.push(item);
    }
    if kind == ChartKind::Doughnut {
        layer.push(val("holeSize", 55));
    }
    if !kind.circular() {
        layer.push(val("axId", 10));
        layer.push(val("axId", 20));
    }
    plot.push(layer);
    if !kind.circular() {
        let horizontal = kind == ChartKind::Bar;
        plot.push(axis(
            if kind == ChartKind::Scatter {
                "valAx"
            } else {
                "catAx"
            },
            10,
            20,
            if horizontal { "l" } else { "b" },
        ));
        plot.push(axis("valAx", 20, 10, if horizontal { "b" } else { "l" }));
    }
    let mut chart = El::new("chart");
    if !title.trim().is_empty() {
        let text = El::new("rich")
            .with_attr("xmlns:a", GRAPHIC)
            .with_child(El::new("a:bodyPr"))
            .with_child(El::new("a:lstStyle"))
            .with_child(
                El::new("a:p")
                    .with_child(El::new("a:r").with_child(El::new("a:t").with_text(title))),
            );
        chart.push(El::new("title").with_child(El::new("tx").with_child(text)));
    }
    chart.push(plot);
    if data.series.len() > 1 || kind.circular() {
        chart.push(El::new("legend").with_child(val("legendPos", "r")));
    }
    chart.push(val("plotVisOnly", 1));
    chart.push(val("dispBlanksAs", "gap"));
    El::new("chartSpace")
        .with_attr("xmlns", CHART)
        .with_child(chart)
}

fn address(row: u32, col: u32) -> String {
    let plain = grid::reference((row, col));
    let col = plain.trim_end_matches(|character: char| character.is_ascii_digit());
    format!("${col}${}", row + 1)
}

fn axis(tag: &str, id: u32, cross: u32, position: &str) -> El {
    El::new(tag)
        .with_child(val("axId", id))
        .with_child(El::new("scaling").with_child(val("orientation", "minMax")))
        .with_child(val("axPos", position))
        .with_child(val("crossAx", cross))
        .with_child(val("crosses", "autoZero"))
}

fn text_reference(formula: Option<String>, values: &[String]) -> El {
    let mut cache = El::new(if formula.is_some() {
        "strCache"
    } else {
        "strLit"
    })
    .with_child(val("ptCount", values.len()));
    for (index, value) in values.iter().enumerate() {
        cache.push(
            El::new("pt")
                .with_attr("idx", index)
                .with_child(El::new("v").with_text(value)),
        );
    }
    if let Some(formula) = formula {
        El::new("strRef")
            .with_child(El::new("f").with_text(formula))
            .with_child(cache)
    } else {
        cache
    }
}

fn numeric_reference(formula: String, values: &[Option<f64>]) -> El {
    let mut cache = El::new("numCache")
        .with_child(El::new("formatCode").with_text("General"))
        .with_child(val("ptCount", values.len()));
    for (index, value) in values.iter().enumerate() {
        if let Some(value) = value {
            cache.push(
                El::new("pt")
                    .with_attr("idx", index)
                    .with_child(El::new("v").with_text(value.to_string())),
            );
        }
    }
    El::new("numRef")
        .with_child(El::new("f").with_text(formula))
        .with_child(cache)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{CellValue, new_workbook};

    #[test]
    fn resizing_a_two_cell_chart_preserves_its_anchor_type_and_series() -> Result<(), Error> {
        let mut book = WorkbookSession::open(new_workbook()?.into())?;
        book.set_cell(0, 0, 0, CellValue::Number(10.))?;
        book.set_cell(0, 1, 0, CellValue::Number(20.))?;
        let range = CellMerge {
            first_row: 0,
            first_col: 0,
            last_row: 1,
            last_col: 0,
        };
        book.create_chart(0, range, "Unchanged", false, false, ChartKind::Column)?;
        book.create_chart(0, range, "Resized", false, false, ChartKind::Line)?;

        let bytes = book.save_bytes()?;
        let path = "xl/drawings/drawing1.xml";
        let mut package = LazyPackage::open(&bytes, &PACKAGE_LIMITS)?;
        let mut drawing = trees(&mut package, path)?.0;
        let anchor = drawing.elements_mut().nth(1).unwrap();
        anchor.name = qualified(anchor, "twoCellAnchor");
        anchor.set_attr("editAs", "oneCell");
        let mut end = anchor.child(Local("from")).unwrap().clone();
        end.name = qualified(&end, "to");
        let original_end = ChartMarker {
            cell: (30, 12),
            offset: (3., 4.),
        };
        write_marker(&mut end, original_end);
        *anchor.child_mut(Local("ext")).unwrap() = end;
        let source = opc::rewrite_parts(
            &bytes,
            &PACKAGE_LIMITS,
            BTreeMap::from([(path.into(), opc::encode_xml(&drawing))]),
        )?;
        let mut book = WorkbookSession::open(source.into())?;
        assert_eq!(book.worksheet_charts(0)[1].end, Some(original_end));

        let start = ChartMarker {
            cell: (16, 3),
            offset: (7., 5.),
        };
        let end = ChartMarker {
            cell: (34, 14),
            offset: (13., 6.),
        };
        assert!(book.resize_chart(0, 1, start, end, (720., 360.))?);
        let saved = book.save_bytes()?;
        let reopened = WorkbookSession::open(saved.clone().into())?;
        let [first, second] = reopened.worksheet_charts(0) else {
            panic!("Expected two charts")
        };
        assert_eq!(first.title, "Unchanged");
        assert_eq!(first.anchor, (0, 2));
        assert!(first.end.is_none());
        assert_eq!(second.title, "Resized");
        assert_eq!(second.anchor, start.cell);
        assert_eq!(second.offset, start.offset);
        assert_eq!(second.end, Some(end));
        assert_eq!(
            reopened.worksheet_chart_data(0, second)?.series[0].values,
            [Some(10.), Some(20.)]
        );
        let mut package = LazyPackage::open(&saved, &PACKAGE_LIMITS)?;
        let drawing = trees(&mut package, path)?.0;
        let anchor = drawing.child(Local("twoCellAnchor")).unwrap();
        assert_eq!(anchor.attr("editAs"), Some("oneCell"));
        assert!(anchor.child(Local("ext")).is_none());
        Ok(())
    }

    #[test]
    fn chart_types_add_to_one_drawing_and_reopen_with_linked_series() -> Result<(), Error> {
        let mut book = WorkbookSession::open(new_workbook()?.into())?;
        book.rename_sheet(0, "It's a Chart")?;
        book.set_cell(0, 0, 0, CellValue::Text("Month"))?;
        book.set_cell(0, 0, 1, CellValue::Text("Units"))?;
        for row in 1..=3 {
            book.set_cell(0, row, 0, CellValue::Number(f64::from(row)))?;
            book.set_cell(0, row, 1, CellValue::Number(f64::from(row * row)))?;
        }
        let range = CellMerge {
            first_row: 0,
            first_col: 0,
            last_row: 3,
            last_col: 1,
        };
        for kind in ChartKind::ALL {
            book.create_chart(0, range, kind.label(), true, true, kind)?;
        }
        let bytes = book.save_bytes()?;
        let reopened = WorkbookSession::open(bytes.clone().into())?;
        assert_eq!(reopened.cell(0, 3, 1)?.value.unwrap().text, "9");
        assert_eq!(reopened.worksheet_charts(0).len(), ChartKind::ALL.len());
        let chart = &reopened.worksheet_charts(0)[0];
        assert_eq!(chart.title, "Column");
        assert_eq!(
            reopened.worksheet_chart_data(0, chart)?.series[0].values[2],
            Some(9.)
        );
        let mut package = LazyPackage::open(&bytes, &PACKAGE_LIMITS)?;
        let redirects = package.rels("xl/drawings/drawing1.xml")?;
        assert_eq!(redirects.list.len(), ChartKind::ALL.len());
        let drawing = trees(&mut package, "xl/drawings/drawing1.xml")?.0;
        assert_eq!(
            drawing.children(Local("oneCellAnchor")).count(),
            ChartKind::ALL.len()
        );
        for (item, kind) in redirects.list.iter().zip(ChartKind::ALL) {
            let element = trees(&mut package, &item.target)?.0;
            let plot = element
                .child(Local("chart"))
                .unwrap()
                .child(Local("plotArea"))
                .unwrap();
            let layer = plot.child(Local(kind.element())).unwrap();
            let series = layer.child(Local("ser")).unwrap();
            let value = if kind == ChartKind::Scatter {
                "yVal"
            } else {
                "val"
            };
            let formula = series
                .child(Local(value))
                .unwrap()
                .child(Local("numRef"))
                .unwrap()
                .child(Local("f"))
                .unwrap()
                .deep_text();
            assert_eq!(formula, "'It''s a Chart'!$B$2:$B$4");
        }
        if let Some(path) = std::env::var_os("SKAF_SHEET_CHART_XLSX") {
            std::fs::write(path, bytes).expect("capture native XLSX chart evidence");
        }
        Ok(())
    }
}
