use skaf_docs_reader_model::chart::{ChartSeries, ChartSpec, ChartType, LegendPos};
use skaf_docs_flow::parse_color;
use skaf_docs_xml::{El, Writer};
use std::collections::HashMap;

fn chart_class(kind: ChartType) -> &'static str {
    match kind {
        ChartType::Column | ChartType::ColumnStacked | ChartType::Bar | ChartType::BarStacked => "chart:bar",
        ChartType::Line => "chart:line",
        ChartType::Area => "chart:area",
        ChartType::Pie => "chart:circle",
        ChartType::Doughnut => "chart:ring",
        ChartType::Scatter => "chart:scatter",
    }
}

fn cell_column(index: usize) -> String {
    let mut n = index + 1;
    let mut chars = Vec::new();
    while n != 0 {
        n -= 1;
        chars.push(char::from(b'A' + (n % 26) as u8));
        n /= 26;
    }
    chars.into_iter().rev().collect()
}

fn index_of(range: &str) -> Option<usize> {
    let address = range.rsplit_once('.').map_or(range, |(_, address)| address);
    let bytes = address.trim_start_matches('$').bytes().take_while(u8::is_ascii_alphabetic);
    let mut index = 0usize;
    for byte in bytes.take(6) {
        index = index.checked_mul(26)?.checked_add(usize::from(byte.to_ascii_uppercase() - b'A') + 1)?;
    }
    index.checked_sub(1)
}

pub(super) fn serialize(chart: &ChartSpec, object: bool) -> String {
    let mut out = if object { Writer::document() } else { Writer::new() };
    if object {
        super::writer::root(&mut out, "office:document-content", None);
    } else {
        super::writer::root(&mut out, "office:document", Some("application/vnd.oasis.opendocument.chart"));
    }
    out.open("office:automatic-styles", &[]);
    let stacked = matches!(chart.kind, ChartType::ColumnStacked | ChartType::BarStacked);
    let horizontal = matches!(chart.kind, ChartType::Bar | ChartType::BarStacked);
    out.open("style:style", &[("style:name", "ChartArea"), ("style:family", "chart")]);
    out.tag("style:chart-properties").attr("chart:stacked", stacked).attr("chart:vertical", horizontal).empty();
    out.close();
    for (index, series) in chart.series.iter().enumerate() {
        out.tag("style:style").attr("style:name", format!("ChartSeries{index}")).attr("style:family", "chart").open();
        out.tag("style:chart-properties")
            .attr_opt("chart:symbol-type", series.markers.map(|markers| if markers { "automatic" } else { "none" }))
            .attr_opt("chart:interpolation", series.smooth.then_some("cubic-spline"))
            .empty();
        out.tag("style:graphic-properties")
            .attr_opt("draw:stroke", series.no_line.then_some("none"))
            .attr_opt("draw:fill", series.no_fill.then_some("none"))
            .attr_opt("draw:fill-color", series.fill.map(|color| format!("#{}", color.hex())))
            .attr_opt("svg:stroke-width", series.line_w.map(|line| format!("{line}pt")))
            .empty();
        out.close();
    }
    out.close();
    out.open("office:body", &[]);
    out.open("office:chart", &[]);
    out.tag("chart:chart").attr("chart:class", chart_class(chart.kind)).open();
    if let Some(title) = &chart.title {
        out.open("chart:title", &[]);
        out.leaf("text:p", &[], title);
        out.close();
    }
    if let Some(legend) = chart.legend {
        let pos = match legend {
            LegendPos::Left => "start",
            LegendPos::Right => "end",
            LegendPos::Top => "top",
            LegendPos::Bottom => "bottom",
        };
        out.empty("chart:legend", &[("chart:legend-position", pos)]);
    }
    out.open("chart:plot-area", &[("chart:style-name", "ChartArea"), ("chart:data-source-has-labels", "both")]);
    out.open("chart:axis", &[("chart:dimension", "x"), ("chart:name", "primary-x")]);
    let rows = chart.series.iter().map(|series| series.values.len()).max().unwrap_or(0).max(chart.categories.len());
    let last = rows.saturating_add(1);
    out.tag("chart:categories").attr("table:cell-range-address", format!("local-table.$A$2:.$A${last}")).empty();
    out.close();
    out.empty("chart:axis", &[("chart:dimension", "y"), ("chart:name", "primary-y")]);
    for (index, _) in chart.series.iter().enumerate() {
        let col = cell_column(index + 1);
        out.tag("chart:series")
            .attr("chart:style-name", format!("ChartSeries{index}"))
            .attr("chart:class", chart_class(chart.kind))
            .attr("chart:label-cell-address", format!("local-table.${col}$1"))
            .attr("chart:values-cell-range-address", format!("local-table.${col}$2:.${col}${last}"))
            .open();
        if chart.kind == ChartType::Scatter {
            out.tag("chart:domain").attr("table:cell-range-address", format!("local-table.$A$2:.$A${last}")).empty();
        }
        out.close();
    }
    out.close();
    out.open("table:table", &[("table:name", "local-table")]);
    out.open("table:table-header-rows", &[]);
    out.open("table:table-row", &[]);
    string_cell(&mut out, "");
    for series in &chart.series {
        string_cell(&mut out, &series.name);
    }
    out.close();
    out.close();
    out.open("table:table-rows", &[]);
    for index in 0..rows {
        out.open("table:table-row", &[]);
        let category = chart.categories.get(index).map(String::as_str).unwrap_or_default();
        if chart.kind == ChartType::Scatter
            && let Ok(value) = category.parse::<f64>()
        {
            number_cell(&mut out, Some(value));
        } else {
            string_cell(&mut out, category);
        }
        for series in &chart.series {
            number_cell(&mut out, series.values.get(index).copied().flatten());
        }
        out.close();
    }
    out.close();
    out.close();
    out.close();
    out.close();
    out.close();
    out.close();
    out.finish()
}

fn string_cell(out: &mut Writer, text: &str) {
    out.open("table:table-cell", &[("office:value-type", "string")]);
    out.leaf("text:p", &[], text);
    out.close();
}

fn number_cell(out: &mut Writer, value: Option<f64>) {
    if let Some(value) = value.filter(|number| number.is_finite()) {
        out.tag("table:table-cell").attr("office:value-type", "float").attr("office:value", value).empty();
    } else {
        out.empty("table:table-cell", &[]);
    }
}

pub(super) fn read(root: &El) -> Option<ChartSpec> {
    let chart = root.child("office:body").and_then(|body| body.child("office:chart")).and_then(|body| body.child("chart:chart"))?;
    let options: HashMap<_, _> = root
        .elements()
        .filter(|root| matches!(root.name.as_str(), "office:automatic-styles" | "office:styles"))
        .flat_map(|style| style.children("style:style"))
        .filter_map(|style| Some((style.attr("style:name")?, style)))
        .collect();
    let plot = chart.child("chart:plot-area")?;
    let parameters = plot.attr("chart:style-name").and_then(|name| options.get(name)).and_then(|style| style.child("style:chart-properties"));
    let stacked = parameters.and_then(|style| style.attr("chart:stacked")) == Some("true");
    let horizontal = parameters.and_then(|style| style.attr("chart:vertical")) == Some("true");
    let kind = match chart.attr("chart:class").unwrap_or_default().rsplit(':').next().unwrap_or_default() {
        "bar" if horizontal && stacked => ChartType::BarStacked,
        "bar" if horizontal => ChartType::Bar,
        "bar" if stacked => ChartType::ColumnStacked,
        "bar" => ChartType::Column,
        "line" => ChartType::Line,
        "area" => ChartType::Area,
        "circle" => ChartType::Pie,
        "ring" => ChartType::Doughnut,
        "scatter" => ChartType::Scatter,
        _ => return None,
    };
    let table = chart.child("table:table")?;
    let mut rows = Vec::new();
    for entry in table.elements() {
        if entry.is("table:table-row") {
            rows.push(entry);
        } else if matches!(entry.name.as_str(), "table:table-header-rows" | "table:table-rows" | "table:table-row-group") {
            rows.extend(entry.children("table:table-row"));
        }
    }
    let rows: Vec<Vec<Datum>> = rows
        .into_iter()
        .take(8193)
        .map(|row| {
            let mut cells = Vec::new();
            for cell in row.children("table:table-cell") {
                let count = (cell.attr_u32("table:number-columns-repeated").unwrap_or(1).min(128) as usize).min(128usize.saturating_sub(cells.len()));
                if count == 0 {
                    break;
                }
                let value = cell.attr("office:value").and_then(|value| value.parse::<f64>().ok()).filter(|number| number.is_finite());
                let text = cell.child("text:p").map(|el| el.text().into_owned()).or_else(|| value.map(|n| n.to_string())).unwrap_or_default();
                cells.extend(std::iter::repeat_n(Datum { value, text }, count));
            }
            cells
        })
        .collect();
    let (first, data) = rows.split_first()?;
    let category_index = plot
        .children("chart:axis")
        .find_map(|axis| axis.child("chart:categories"))
        .and_then(|cats| cats.attr("table:cell-range-address"))
        .and_then(index_of)
        .unwrap_or(0);
    let categories = data.iter().map(|row| row.get(category_index).map(|cell| cell.text.clone()).unwrap_or_default()).collect();
    let series: Vec<_> = plot
        .children("chart:series")
        .take(64)
        .enumerate()
        .map(|(index, series)| {
            let column = series.attr("chart:values-cell-range-address").and_then(index_of).unwrap_or(index + 1);
            let label = series.attr("chart:label-cell-address").and_then(index_of).unwrap_or(column);
            let name = first.get(label).map(|value| value.text.clone()).unwrap_or_else(|| format!("Series {}", index + 1));
            let values = data.iter().map(|row| row.get(column).and_then(|cell| cell.value)).collect();
            let style = series.attr("chart:style-name").and_then(|name| options.get(name));
            let graphic = |key| style.and_then(|style| style.child("style:graphic-properties")).and_then(|style| style.attr(key));
            let chart = |key| style.and_then(|style| style.child("style:chart-properties")).and_then(|style| style.attr(key));
            ChartSeries {
                name,
                values,
                fill: graphic("draw:fill-color").and_then(parse_color),
                no_fill: graphic("draw:fill") == Some("none"),
                no_line: graphic("draw:stroke") == Some("none"),
                line_w: graphic("svg:stroke-width").and_then(super::points),
                markers: chart("chart:symbol-type").map(|kind| kind != "none"),
                smooth: chart("chart:interpolation").is_some_and(|kind| kind != "none"),
                ..ChartSeries::default()
            }
        })
        .collect();
    if series.is_empty() {
        return None;
    }
    let title = chart.child("chart:title").map(|title| title.deep_text());
    let legend = chart.child("chart:legend").map(|el| match el.attr("chart:legend-position") {
        Some("start") => LegendPos::Left,
        Some("end") => LegendPos::Right,
        Some("top") => LegendPos::Top,
        _ => LegendPos::Bottom,
    });
    let mut graph = ChartSpec { kind, title, legend, series, categories, ..ChartSpec::default() };
    graph.sanitize();
    Some(graph)
}

#[derive(Clone)]
struct Datum {
    text: String,
    value: Option<f64>,
}
