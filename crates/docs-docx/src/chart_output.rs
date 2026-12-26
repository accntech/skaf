//! Write a DrawingML chart with literal series data.
//! ECMA-376 Part 1, section 21.2.2 defines the chart and axis records.
use skaf_docs_model::Rgb;
use skaf_docs_model::chart::{ChartAxis, ChartSeries, ChartSpec, ChartType, LegendPos, MAX_CELLS, MAX_POINTS, MAX_SERIES, clean_fmt, clean_text};
use skaf_docs_xml::Writer;

// The editor uses these values when it adds a depth axis to a flat chart.
const CATEGORY_AXIS: &str = "500000001";
const VALUE_AXIS: &str = "500000002";

/// Emit the flat representation. The editor adds its native depth and perspective separately.
pub(super) fn write(spec: &ChartSpec) -> Vec<u8> {
    encode(spec, false)
}

/// Word's editable chart profile uses the series fill for both bars and
/// lines. The editor preview instead draws a line and explicit markers.
pub(super) fn package_part(spec: &ChartSpec) -> Vec<u8> {
    encode(spec, true)
}
fn encode(spec: &ChartSpec, package: bool) -> Vec<u8> {
    let points = spec.series.iter().take(MAX_SERIES).map(|series| series.values.len()).fold(spec.categories.len(), usize::max).min(MAX_POINTS);
    let series_count = MAX_CELLS.checked_div(points).unwrap_or(MAX_SERIES).min(MAX_SERIES);
    let categories: Vec<_> = spec.categories.iter().take(points).map(|text| clean_text(text)).collect();
    let scatter = spec.kind == ChartType::Scatter;
    let horizontal = matches!(spec.kind, ChartType::Bar | ChartType::BarStacked);
    let stacked = matches!(spec.kind, ChartType::BarStacked | ChartType::ColumnStacked);
    let axes = !spec.kind.is_round();
    let tag = match spec.kind {
        ChartType::Line => "c:lineChart",
        ChartType::Area => "c:areaChart",
        ChartType::Pie => "c:pieChart",
        ChartType::Doughnut => "c:doughnutChart",
        ChartType::Scatter => "c:scatterChart",
        _ => "c:barChart",
    };
    let mut out = Writer::document();
    out.open(
        "c:chartSpace",
        &[
            ("xmlns:r", "http://schemas.openxmlformats.org/officeDocument/2006/relationships"),
            ("xmlns:c", "http://schemas.openxmlformats.org/drawingml/2006/chart"),
            ("xmlns:a", "http://schemas.openxmlformats.org/drawingml/2006/main"),
        ],
    );
    val(&mut out, "c:roundedCorners", 0);
    out.open("c:chart", &[]);
    let has_title = spec.title.as_deref().is_some_and(|text| title(&mut out, text));
    val(&mut out, "c:autoTitleDeleted", u8::from(!has_title));
    out.open("c:plotArea", &[]);
    out.empty("c:layout", &[]);
    out.open(tag, &[]);
    match spec.kind {
        ChartType::Line | ChartType::Area => val(&mut out, "c:grouping", "standard"),
        ChartType::Scatter => val(&mut out, "c:scatterStyle", "lineMarker"),
        ChartType::Pie | ChartType::Doughnut => {}
        _ => {
            val(&mut out, "c:barDir", if horizontal { "bar" } else { "col" });
            val(&mut out, "c:grouping", if stacked { "stacked" } else { "clustered" });
        }
    }
    val(&mut out, "c:varyColors", u8::from(!axes));
    let xs = scatter.then(|| {
        (0..points)
            .map(|index| {
                categories
                    .get(index)
                    .and_then(|category| category.parse::<f64>().ok())
                    .filter(|value| value.is_finite())
                    .unwrap_or((index + 1) as f64)
            })
            .collect::<Vec<_>>()
    });
    let data = Values { count: points, categories: &categories, xs: xs.as_deref() };
    for (index, series) in spec.series.iter().take(series_count).enumerate() {
        plot_series(&mut out, index, series, spec.kind, &data, package);
    }
    if spec.data_labels {
        labels(&mut out, true);
    }
    match tag {
        "c:barChart" => val(&mut out, "c:gapWidth", 150),
        "c:lineChart" => val(&mut out, "c:marker", 1),
        "c:pieChart" | "c:doughnutChart" => val(&mut out, "c:firstSliceAng", 0),
        _ => {}
    }
    match spec.kind {
        ChartType::ColumnStacked | ChartType::BarStacked => val(&mut out, "c:overlap", 100),
        ChartType::Doughnut => val(&mut out, "c:holeSize", 50),
        _ => {}
    }
    if axes {
        val(&mut out, "c:axId", CATEGORY_AXIS);
        val(&mut out, "c:axId", VALUE_AXIS);
    }
    out.close();
    if axes {
        axis(
            &mut out,
            if scatter { "c:valAx" } else { "c:catAx" },
            &spec.cat_axis,
            CATEGORY_AXIS,
            VALUE_AXIS,
            if horizontal { "l" } else { "b" },
            scatter,
        );
        axis(&mut out, "c:valAx", &spec.val_axis, VALUE_AXIS, CATEGORY_AXIS, if horizontal { "b" } else { "l" }, scatter);
    }
    out.close();
    if let Some(legend) = spec.legend {
        out.open("c:legend", &[]);
        val(
            &mut out,
            "c:legendPos",
            match legend {
                LegendPos::Right => "r",
                LegendPos::Left => "l",
                LegendPos::Top => "t",
                LegendPos::Bottom => "b",
            },
        );
        val(&mut out, "c:overlay", 0);
        out.close();
    }
    val(&mut out, "c:plotVisOnly", 1);
    val(&mut out, "c:dispBlanksAs", "gap");
    out.close();
    out.open("c:spPr", &[]);
    out.open("a:solidFill", &[]);
    val(&mut out, "a:schemeClr", "bg1");
    out.close();
    out.open("a:ln", &[]);
    out.empty("a:noFill", &[]);
    out.close();
    out.close();
    out.close();
    out.into_bytes()
}

fn val(out: &mut Writer, name: &str, value: impl std::fmt::Display) {
    out.tag(name).attr("val", value).empty();
}

fn labels(out: &mut Writer, visible: bool) {
    // The reader checks the full label settings in schema order before allowing edits.
    out.open("c:dLbls", &[]);
    val(out, "c:showLegendKey", 0);
    val(out, "c:showVal", u8::from(visible));
    val(out, "c:showCatName", 0);
    val(out, "c:showSerName", 0);
    val(out, "c:showPercent", 0);
    val(out, "c:showBubbleSize", 0);
    out.close();
}

fn title(out: &mut Writer, label: &str) -> bool {
    let label = clean_text(label);
    if label.is_empty() {
        return false;
    }
    out.open("c:title", &[]);
    out.open("c:tx", &[]);
    out.open("c:rich", &[]);
    out.empty("a:bodyPr", &[]);
    out.empty("a:lstStyle", &[]);
    out.open("a:p", &[]);
    out.open("a:r", &[]);
    out.tag("a:t").text(&label);
    out.close();
    out.close();
    out.close();
    out.close();
    val(out, "c:overlay", 0);
    out.close();
    true
}

fn fill(out: &mut Writer, color: Rgb) {
    out.open("a:solidFill", &[]);
    val(out, "a:srgbClr", color.hex());
    out.close();
}

fn shape_properties(out: &mut Writer, series: &ChartSeries, lines: bool) {
    if series.fill.is_none() && !series.no_fill && !series.no_line && series.line_w.is_none() {
        return;
    }
    out.open("c:spPr", &[]);
    if series.no_fill {
        out.empty("a:noFill", &[]);
    } else if let Some(color) = series.fill.filter(|_| !lines) {
        fill(out, color);
    }
    if series.no_line || series.line_w.is_some() || lines && series.fill.is_some() {
        let width = series.line_w.filter(|width| width.is_finite()).map(|width| (width.clamp(0., 20.) * 12700.).round() as u32);
        out.tag("a:ln").attr_opt("w", width).open();
        if series.no_line {
            out.empty("a:noFill", &[]);
        } else if let Some(color) = series.fill.filter(|_| lines) {
            fill(out, color);
        }
        out.close();
    }
    out.close();
}

struct Values<'a> {
    count: usize,
    categories: &'a [String],
    xs: Option<&'a [f64]>,
}

fn plot_series(out: &mut Writer, index: usize, series: &ChartSeries, kind: ChartType, data: &Values<'_>, package: bool) {
    let lines = matches!(kind, ChartType::Scatter | ChartType::Line);
    out.open("c:ser", &[]);
    val(out, "c:idx", index);
    val(out, "c:order", index);
    out.open("c:tx", &[]);
    out.tag("c:v").text(&clean_text(&series.name));
    out.close();
    shape_properties(out, series, lines && !package);
    if matches!(kind, ChartType::Column | ChartType::ColumnStacked | ChartType::Bar | ChartType::BarStacked) {
        val(out, "c:invertIfNegative", 0);
    }
    if lines && (!package || kind == ChartType::Line || series.markers.is_some()) {
        let has_markers = series.markers.unwrap_or(kind == ChartType::Scatter);
        out.open("c:marker", &[]);
        val(out, "c:symbol", if has_markers { "circle" } else { "none" });
        if !package && has_markers && (series.no_fill || series.fill.is_some()) {
            out.open("c:spPr", &[]);
            if series.no_fill {
                out.empty("a:noFill", &[]);
            } else if let Some(color) = series.fill {
                fill(out, color);
            }
            out.close();
        }
        out.close();
    }
    if let Some(visible) = series.labels {
        labels(out, visible);
    }
    if let Some(xs) = data.xs {
        number_data(out, "c:xVal", data.count, None, xs.iter().copied().map(Some));
    } else {
        out.open("c:cat", &[]);
        out.open("c:strLit", &[]);
        val(out, "c:ptCount", data.count);
        for (index, category) in data.categories.iter().enumerate() {
            point(out, index, category);
        }
        out.close();
        out.close();
    }
    let format = series.fmt.as_deref().map(clean_fmt);
    number_data(out, if kind == ChartType::Scatter { "c:yVal" } else { "c:val" }, data.count, format.as_deref(), series.values.iter().copied());
    if lines {
        val(out, "c:smooth", u8::from(series.smooth));
    }
    out.close();
}

fn point(out: &mut Writer, index: usize, value: &str) {
    out.tag("c:pt").attr("idx", index).open();
    out.tag("c:v").text(value);
    out.close();
}

fn number_data(out: &mut Writer, tag: &str, points: usize, format: Option<&str>, values: impl Iterator<Item = Option<f64>>) {
    out.open(tag, &[]);
    out.open("c:numLit", &[]);
    out.tag("c:formatCode").text(format.filter(|text| !text.is_empty()).unwrap_or("General"));
    val(out, "c:ptCount", points);
    for (index, value) in values.take(points).enumerate() {
        if let Some(value) = value.filter(|value| value.is_finite()) {
            // Bound decimal expansion for tiny fractions and large exponents.
            if value != 0.0 && !(1e-20..1e30).contains(&value.abs()) {
                point(out, index, &format!("{value:e}"));
            } else {
                point(out, index, &value.to_string());
            }
        }
    }
    out.close();
    out.close();
}

fn axis(out: &mut Writer, tag: &str, axis: &ChartAxis, id: &str, cross: &str, side: &str, scatter: bool) {
    out.open(tag, &[]);
    val(out, "c:axId", id);
    out.open("c:scaling", &[]);
    val(out, "c:orientation", "minMax");
    let min = axis.min.filter(|value| value.is_finite());
    let max = axis.max.filter(|value| value.is_finite());
    if !min.zip(max).is_some_and(|(min, max)| min >= max) {
        if let Some(max) = max {
            val(out, "c:max", max);
        }
        if let Some(min) = min {
            val(out, "c:min", min);
        }
    }
    out.close();
    val(out, "c:delete", 0);
    val(out, "c:axPos", side);
    if axis.gridlines {
        out.empty("c:majorGridlines", &[]);
    }
    if let Some(text) = axis.title.as_deref() {
        title(out, text);
    }
    let format = axis.fmt.as_deref().map(clean_fmt);
    if let Some(format) = format.as_deref().filter(|value| !value.is_empty()) {
        out.tag("c:numFmt").attr("formatCode", format).attr("sourceLinked", 0).empty();
    } else {
        out.empty("c:numFmt", &[("formatCode", "General"), ("sourceLinked", "1")]);
    }
    for tick in ["c:majorTickMark", "c:minorTickMark"] {
        val(out, tick, "none");
    }
    val(out, "c:tickLblPos", if axis.labels { "nextTo" } else { "none" });
    if !axis.line {
        out.open("c:spPr", &[]);
        out.open("a:ln", &[]);
        out.empty("a:noFill", &[]);
        out.close();
        out.close();
    }
    val(out, "c:crossAx", cross);
    val(out, "c:crosses", "autoZero");
    if tag == "c:catAx" {
        for (key, value) in [("c:auto", "1"), ("c:lblAlgn", "ctr"), ("c:lblOffset", "100"), ("c:noMultiLvlLbl", "0")] {
            val(out, key, value);
        }
    } else {
        val(out, "c:crossBetween", if scatter { "midCat" } else { "between" });
    }
    out.close();
}

#[cfg(test)]
mod tests {
    use super::*;
    use skaf_docs_xml::{El, Options};

    fn parsed(spec: &ChartSpec) -> El {
        Options::default().strict().parse(&write(spec)).unwrap()
    }

    #[test]
    fn scatter_values_and_labels_keep_missing_slots_and_escape_text() {
        let mut spec = ChartSpec::sample(ChartType::Scatter);
        spec.title = Some("Rain < sun & seeds".into());
        spec.categories = vec!["2.5".into(), String::new(), "9".into()];
        spec.series.truncate(1);
        spec.series[0].values = vec![Some(7.), Some(f64::NAN), Some(3.)];
        spec.series[0].markers = Some(true);
        spec.series[0].fill = Some(Rgb(1, 23, 45));
        spec.series[0].fmt = Some("0.00".into());
        spec.val_axis.min = Some(1.);
        spec.val_axis.max = Some(20.);
        let root = parsed(&spec);
        let plot = root.child("c:chart").and_then(|chart| chart.child("c:plotArea")).unwrap();
        assert_eq!(plot.children("c:valAx").count(), 2);
        let scatter = plot.child("c:scatterChart").and_then(|chart| chart.child("c:ser")).unwrap();
        let xs = scatter.child("c:xVal").and_then(|x| x.child("c:numLit")).unwrap();
        let ys = scatter.child("c:yVal").and_then(|y| y.child("c:numLit")).unwrap();
        assert_eq!(xs.children("c:pt").map(|point| point.child_text("c:v").unwrap().into_owned()).collect::<Vec<_>>(), ["2.5", "2", "9"]);
        assert_eq!(ys.children("c:pt").filter_map(|point| point.attr("idx")).collect::<Vec<_>>(), ["0", "2"]);
        assert_eq!(ys.child("c:ptCount").and_then(|count| count.attr("val")), Some("3"));
        assert_eq!(ys.child("c:formatCode").unwrap().text(), "0.00");
        assert_eq!(root.descendants().find(|el| el.is("a:t")).unwrap().text(), "Rain < sun & seeds");
        assert_eq!(scatter.child("c:marker").and_then(|marker| marker.child("c:symbol")).and_then(|symbol| symbol.attr("val")), Some("circle"));
    }

    #[test]
    fn chart_variants_use_flat_axes_even_when_the_editor_requests_depth() {
        for kind in ChartType::ALL {
            let mut spec = ChartSpec::sample(kind);
            let flat = write(&spec);
            spec.three_d = true;
            assert_eq!(write(&spec), flat);
            let root = parsed(&spec);
            let chart = root.child("c:chart").unwrap();
            let plot = chart.child("c:plotArea").unwrap();
            assert!(chart.child("c:view3D").is_none());
            assert_eq!(plot.children("c:serAx").count(), 0);
            assert_eq!(plot.children("c:catAx").count(), usize::from(!kind.is_round() && kind != ChartType::Scatter));
            for value in plot.children("c:valAx") {
                assert!(matches!(value.child("c:axId").and_then(|id| id.attr("val")), Some(CATEGORY_AXIS | VALUE_AXIS)));
            }
        }
    }

    #[test]
    fn chart_series_and_point_budget_is_applied_before_writing() {
        let mut spec = ChartSpec::sample(ChartType::Column);
        spec.categories.clear();
        spec.series = vec![ChartSeries { values: vec![Some(1.); MAX_POINTS + 1], ..Default::default() }; MAX_SERIES + 1];
        let root = parsed(&spec);
        assert_eq!(root.descendants().filter(|el| el.is("c:ser")).count(), MAX_CELLS / MAX_POINTS);
        assert_eq!(root.descendants().filter(|el| el.is("c:pt")).count(), MAX_CELLS);
    }
}
