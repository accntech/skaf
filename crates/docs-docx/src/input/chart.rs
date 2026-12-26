//! Decode Skaf Docs charts and the cached preview of a retained chart.
use skaf_docs_model::{
    Rgb,
    chart::{ChartAxis, ChartSeries, ChartSpec, ChartType, LegendPos, MAX_CELLS, MAX_POINTS, MAX_SERIES},
};
use skaf_docs_xml::{Canonical, Doctype, El, Options};

pub(super) const NS: &str = "http://schemas.openxmlformats.org/drawingml/2006/chart";
pub(super) const STRICT_NS: &str = "http://purl.oclc.org/ooxml/drawingml/chart";

fn tree(xml: &[u8]) -> Option<El> {
    let canonical = Canonical::new(super::parts::PREFIXES);
    let options = Options { doctype: Doctype::Reject, ..Options::canonical(&canonical).strict() };
    let root = options.parse(xml).ok()?;
    root.is("c:chartSpace").then_some(root)
}

pub(super) fn parse(xml: &[u8]) -> Option<ChartSpec> {
    let result = profile(&tree(xml)?)?;
    // Rebuild only the profile whose bytes the local writer can reproduce.
    (crate::chart_output::package_part(&result) == xml).then_some(result)
}

fn profile(root: &El) -> Option<ChartSpec> {
    let chart = root.child("c:chart")?;
    let plot = chart.child("c:plotArea")?;
    let (series_tag, kind) = plot.elements().find_map(|node| chart_type(node).map(|kind| (node, kind)))?;
    let (series, categories) = series_data(series_tag, kind)?;
    let (cat_axis, val_axis) = if kind.is_round() {
        (ChartAxis::default(), ChartAxis::default())
    } else {
        let ids: Vec<_> = series_tag.children("c:axId").take(3).filter_map(|node| node.attr("val")).collect();
        let [cat, val] = ids.try_into().ok()?;
        (axis(plot, cat)?, axis(plot, val)?)
    };
    Some(ChartSpec {
        kind,
        categories,
        series,
        title: title(chart)?,
        legend: match chart.child("c:legend") {
            Some(legend) => Some(match wire(legend, "c:legendPos")? {
                "r" => LegendPos::Right,
                "l" => LegendPos::Left,
                "t" => LegendPos::Top,
                "b" => LegendPos::Bottom,
                _ => return None,
            }),
            None => None,
        },
        data_labels: checked_flag(series_tag.child("c:dLbls").and_then(|labels| wire(labels, "c:showVal")), false)?,
        cat_axis,
        val_axis,
        ..ChartSpec::default()
    })
}

fn wire<'a>(node: &'a El, tag: &str) -> Option<&'a str> {
    node.child(tag)?.attr("val")
}

fn chart_type(node: &El) -> Option<ChartType> {
    Some(match node.name.as_str() {
        "c:barChart" => match (wire(node, "c:barDir")?, wire(node, "c:grouping")?) {
            ("bar", "clustered") => ChartType::Bar,
            ("bar", "stacked") => ChartType::BarStacked,
            ("col", "clustered") => ChartType::Column,
            ("col", "stacked") => ChartType::ColumnStacked,
            _ => return None,
        },
        "c:lineChart" => ChartType::Line,
        "c:areaChart" => ChartType::Area,
        "c:pieChart" => ChartType::Pie,
        "c:doughnutChart" => ChartType::Doughnut,
        "c:scatterChart" => ChartType::Scatter,
        _ => return None,
    })
}

fn checked_flag(value: Option<&str>, default: bool) -> Option<bool> {
    match value {
        None => Some(default),
        Some(value) => super::toggle(Some(value)),
    }
}

fn title(node: &El) -> Option<Option<String>> {
    let Some(title) = node.child("c:title") else { return Some(None) };
    let value = title.child("c:tx")?.child("c:rich")?.child("a:p")?.child("a:r")?.child("a:t")?.text();
    bounded_text(value.as_ref(), 4 * skaf_docs_model::chart::MAX_TEXT).map(Some)
}

fn bounded_text(text: &str, bound: usize) -> Option<String> {
    (text.len() <= bound).then(|| text.to_owned())
}

fn series_data(chart: &El, kind: ChartType) -> Option<(Vec<ChartSeries>, Vec<String>)> {
    let mut categories = None;
    let mut series = Vec::new();
    let mut total = 0;
    let scatter = kind == ChartType::Scatter;
    for record in chart.children("c:ser") {
        if series.len() == MAX_SERIES {
            return None;
        }
        let name = record.child("c:tx")?.child("c:v")?.text();
        let name = bounded_text(name.as_ref(), 4 * skaf_docs_model::chart::MAX_TEXT)?;
        let values = record.child(if scatter { "c:yVal" } else { "c:val" })?.child("c:numLit")?;
        let points: usize = wire(values, "c:ptCount")?.parse().ok()?;
        if points > MAX_POINTS || total + points > MAX_CELLS {
            return None;
        }
        total += points;
        let data = values.child("c:formatCode")?.text();
        let fmt = if data == "General" { None } else { Some(bounded_text(data.as_ref(), 4 * skaf_docs_model::chart::MAX_FMT)?) };
        let mut row = ChartSeries { name, values: points_values(values, points, number)?, fmt, ..Default::default() };
        let labels = if let Some(labels) = record.child("c:dLbls") { Some(checked_flag(wire(labels, "c:showVal"), false)?) } else { None };
        row.labels = labels;
        row.smooth = checked_flag(wire(record, "c:smooth"), false)?;
        if let Some(marker) = record.child("c:marker") {
            // Line charts write a "none" symbol for both an unset
            // marker and one turned off. Reopen that shared form as
            // the default. Scatter has separate encodings for each.
            row.markers = match wire(marker, "c:symbol")? {
                "circle" => Some(true),
                "none" if kind == ChartType::Line => None,
                "none" => Some(false),
                _ => return None,
            };
        }
        if let Some(shape) = record.child("c:spPr") {
            row.no_fill = shape.child("a:noFill").is_some();
            row.fill = color(shape)?;
            if let Some(line) = shape.child("a:ln") {
                row.no_line = line.child("a:noFill").is_some();
                row.line_w = super::formatting::optional(line.attr("w"), |width| super::formatting::measure(width, 12700., 0, 254_000))?;
            }
        }
        let labels = if scatter {
            let x = record.child("c:xVal")?.child("c:numLit")?;
            points_values(x, points, number)?.into_iter().map(|x| x.map_or_else(String::new, |value| value.to_string())).collect::<Vec<_>>()
        } else {
            let cat = record.child("c:cat")?.child("c:strLit")?;
            let mut labels = points_values(cat, points, |name| bounded_text(name, 4 * skaf_docs_model::chart::MAX_TEXT))?;
            while labels.last().is_some_and(Option::is_none) {
                labels.pop();
            }
            labels.into_iter().collect::<Option<Vec<_>>>()?
        };
        if categories.as_ref().is_some_and(|previous| previous != &labels) {
            return None;
        }
        categories = Some(labels);
        series.push(row);
    }
    Some((series, categories.unwrap_or_default()))
}

fn number(value: &str) -> Option<f64> {
    if value.len() > 48 {
        return None;
    }
    let value: f64 = value.parse().ok()?;
    value.is_finite().then_some(value)
}

fn points_values<T>(record: &El, count: usize, convert: impl Fn(&str) -> Option<T>) -> Option<Vec<Option<T>>> {
    if wire(record, "c:ptCount")?.parse::<usize>().ok()? != count {
        return None;
    }
    let mut values: Vec<Option<T>> = std::iter::repeat_with(|| None).take(count).collect();
    for point in record.children("c:pt") {
        let index: usize = point.attr("idx")?.parse().ok()?;
        let slot = values.get_mut(index)?;
        if slot.is_some() {
            return None;
        }
        *slot = Some(convert(&point.child("c:v")?.text())?);
    }
    Some(values)
}

fn color(node: &El) -> Option<Option<Rgb>> {
    match node.child("a:solidFill") {
        Some(fill) => Some(Some(Rgb::parse(wire(fill, "a:srgbClr")?)?)),
        None => Some(None),
    }
}

fn axis(plot: &El, id: &str) -> Option<ChartAxis> {
    let node = plot.elements().find(|el| matches!(el.name.as_str(), "c:valAx" | "c:catAx") && wire(el, "c:axId") == Some(id))?;
    let scaling = node.child("c:scaling")?;
    let fmt = node.child("c:numFmt")?.attr("formatCode")?;
    let fmt = if fmt == "General" && node.child("c:numFmt")?.attr("sourceLinked") == Some("1") {
        None
    } else {
        Some(bounded_text(fmt, 4 * skaf_docs_model::chart::MAX_FMT)?)
    };
    Some(ChartAxis {
        title: title(node)?,
        min: super::formatting::optional(wire(scaling, "c:min"), number)?,
        max: super::formatting::optional(wire(scaling, "c:max"), number)?,
        fmt,
        labels: wire(node, "c:tickLblPos")? != "none",
        line: node.child("c:spPr").and_then(|shape| shape.child("a:ln")).and_then(|line| line.child("a:noFill")).is_none(),
        gridlines: node.child("c:majorGridlines").is_some(),
    })
}

/// Preview a retained chart from the caches that accompany spreadsheet
/// references. The original DrawingML and workbook still own the editable data.
pub(super) fn linked_preview(data: &[u8]) -> Option<(ChartSpec, crate::diagrams::Plot)> {
    let root = tree(data)?;
    if let Some(spec) = profile(&root) {
        return Some((spec, crate::diagrams::Plot::Standard));
    }
    let chart = root.child("c:chart")?;
    let plot = chart.child("c:plotArea")?;
    let (record, kind, three_d) = plot.elements().find_map(preview_kind)?;
    let mut budget = MAX_CELLS;
    let mut spec = ChartSpec {
        kind,
        three_d,
        title: title(chart).flatten(),
        legend: chart.child("c:legend").map(|legend| match wire(legend, "c:legendPos") {
            Some("l") => LegendPos::Left,
            Some("t") => LegendPos::Top,
            Some("b") => LegendPos::Bottom,
            _ => LegendPos::Right,
        }),
        data_labels: checked_flag(record.child("c:dLbls").and_then(|labels| wire(labels, "c:showVal")), false)?,
        ..ChartSpec::default()
    };
    for series in record.children("c:ser") {
        if spec.series.len() == MAX_SERIES {
            return None;
        }
        let scatter = kind == ChartType::Scatter;
        let values = series.child(if scatter { "c:yVal" } else { "c:val" })?;
        let values = cache(values, "c:numLit", "c:numRef", "c:numCache")?;
        let numbers = read_cached(values, |text| number(text.trim()).filter(|value| value.abs() <= 1e100), &mut budget)?;
        if numbers.is_empty() {
            return None;
        }
        let format = values.child("c:formatCode").map(El::text).and_then(|text| format_code(&text));
        let name = match series.child("c:tx") {
            Some(tx) => label(tx, &mut budget)?,
            None => String::new(),
        };
        let mut row = ChartSeries::new(kind, name, numbers);
        row.fmt = format;
        if let Some(labels) = series.child("c:dLbls") {
            row.labels = Some(checked_flag(wire(labels, "c:showVal"), false)?);
        }
        row.smooth = checked_flag(wire(series, "c:smooth"), false)?;
        if let Some(shape) = series.child("c:spPr") {
            row.no_fill = shape.child("a:noFill").is_some();
            row.fill = color(shape).flatten();
            if let Some(line) = shape.child("a:ln") {
                row.no_line = line.child("a:noFill").is_some();
                row.line_w = line.attr("w").and_then(|w| super::formatting::measure(w, 12700., 0, 254_000));
            }
        }
        if let Some(categories) = series.child(if scatter { "c:xVal" } else { "c:cat" }) {
            let array = string_cache(categories).or_else(|| cache(categories, "c:numLit", "c:numRef", "c:numCache"));
            if let Some(array) = array {
                let labels = read_cached(array, |label| bounded_text(label, 4 * skaf_docs_model::chart::MAX_TEXT), &mut budget)?;
                if spec.categories.len() < labels.len() {
                    spec.categories.resize(labels.len(), String::new());
                }
                for (slot, value) in spec.categories.iter_mut().zip(labels) {
                    if slot.is_empty()
                        && let Some(value) = value
                    {
                        *slot = value;
                    }
                }
            }
        }
        spec.series.push(row);
    }
    if spec.series.is_empty() {
        return None;
    }
    let mut ids = record.children("c:axId").filter_map(|id| id.attr("val"));
    if let Some(id) = ids.next().and_then(|id| preview_axis(plot, id)) {
        spec.cat_axis = id;
    }
    if let Some(id) = ids.next().and_then(|id| preview_axis(plot, id)) {
        spec.val_axis = id;
    }
    if wire(record, "c:grouping") == Some("percentStacked") {
        normalize_stack(&mut spec);
        spec.val_axis.fmt.get_or_insert_with(|| "0%".into());
    }
    let style = match record.name.as_str() {
        "c:radarChart" => crate::diagrams::Plot::Radar { markers: wire(record, "c:radarStyle") == Some("marker") },
        "c:stockChart" if (3..=4).contains(&spec.series.len()) => crate::diagrams::Plot::Stock,
        "c:stockChart" => return None,
        _ => crate::diagrams::Plot::Standard,
    };
    Some((spec, style))
}

fn preview_kind(node: &El) -> Option<(&El, ChartType, bool)> {
    use ChartType::*;
    let group = wire(node, "c:grouping");
    let stacked = matches!(group, Some("stacked" | "percentStacked"));
    let three_d = node.name.ends_with("3DChart");
    let kind = match node.name.as_str() {
        "c:barChart" | "c:bar3DChart" => match (wire(node, "c:barDir"), stacked) {
            (Some("bar"), false) => Bar,
            (Some("bar"), true) => BarStacked,
            (None | Some("col"), false) => Column,
            (None | Some("col"), true) => ColumnStacked,
            _ => return None,
        },
        "c:line3DChart" | "c:radarChart" | "c:stockChart" => Line,
        "c:pie3DChart" => Pie,
        "c:area3DChart" => Area,
        _ => chart_type(node)?,
    };
    Some((node, kind, three_d))
}

fn cache<'a>(parent: &'a El, literal: &str, reference: &str, cached: &str) -> Option<&'a El> {
    parent.child(literal).or_else(|| parent.child(reference)?.child(cached))
}

fn string_cache(parent: &El) -> Option<&El> {
    cache(parent, "c:strLit", "c:strRef", "c:strCache")
}

fn format_code(code: &str) -> Option<String> {
    (!code.is_empty() && code != "General").then(|| bounded_text(code, 4 * skaf_docs_model::chart::MAX_FMT)).flatten()
}

fn label(parent: &El, budget: &mut usize) -> Option<String> {
    let max = 4 * skaf_docs_model::chart::MAX_TEXT;
    if let Some(value) = parent.child("c:v") {
        return bounded_text(&value.text(), max);
    }
    if let Some(cache) = string_cache(parent) {
        return Some(read_cached(cache, |text| bounded_text(text, max), budget)?.into_iter().flatten().next().unwrap_or_default());
    }
    Some(String::new())
}

fn read_cached<T>(cache: &El, cast: impl Fn(&str) -> Option<T>, budget: &mut usize) -> Option<Vec<Option<T>>> {
    let count = if let Some(explicit) = wire(cache, "c:ptCount") {
        explicit.parse::<usize>().ok()?
    } else {
        cache
            .children("c:pt")
            .take(MAX_POINTS + 1)
            .map(|point| point.attr_u32("idx").map(|index| index as usize))
            .try_fold(0usize, |len, index| Some(len.max(index?.checked_add(1)?)))?
    };
    if count > MAX_POINTS {
        return None;
    }
    *budget = budget.checked_sub(count)?;
    let mut values: Vec<Option<T>> = std::iter::repeat_with(|| None).take(count).collect();
    for node in cache.children("c:pt") {
        let index = node.attr_u32("idx")? as usize;
        let slot = values.get_mut(index)?;
        if slot.is_some() {
            return None;
        }
        *slot = Some(cast(&node.child("c:v")?.text())?);
    }
    Some(values)
}

fn preview_axis(plot: &El, id: &str) -> Option<ChartAxis> {
    let node = plot.elements().find(|el| matches!(el.name.as_str(), "c:valAx" | "c:catAx" | "c:dateAx") && wire(el, "c:axId") == Some(id))?;
    let scaling = node.child("c:scaling");
    let bound = |name| scaling.and_then(|scale| wire(scale, name)).and_then(number);
    let visible = !checked_flag(wire(node, "c:delete"), false)?;
    Some(ChartAxis {
        title: title(node).flatten(),
        min: bound("c:min"),
        max: bound("c:max"),
        fmt: node.child("c:numFmt").and_then(|fmt| fmt.attr("formatCode")).and_then(format_code),
        labels: visible && wire(node, "c:tickLblPos") != Some("none"),
        line: visible && node.child("c:spPr").and_then(|shape| shape.child("a:ln")).and_then(|line| line.child("a:noFill")).is_none(),
        gridlines: node.child("c:majorGridlines").is_some(),
    })
}

fn normalize_stack(spec: &mut ChartSpec) {
    // Each category has independent totals above and below its baseline.
    let mut totals: Vec<[f64; 2]> = Vec::new();
    for series in &spec.series {
        if series.values.len() > totals.len() {
            totals.resize(series.values.len(), [0.; 2]);
        }
        for (sum, cell) in totals.iter_mut().zip(&series.values) {
            let Some(n) = *cell else { continue };
            sum[usize::from(n < 0.)] += n.abs();
        }
    }
    for series in &mut spec.series {
        for (sum, cell) in totals.iter().zip(&mut series.values) {
            let Some(n) = cell else { continue };
            let divisor = sum[usize::from(*n < 0.)];
            if divisor > 0. {
                *n /= divisor;
            }
        }
    }
}

#[cfg(test)]
mod tests;
