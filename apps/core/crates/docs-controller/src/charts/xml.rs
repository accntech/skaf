//! Keep unknown chart markup intact. All replacements use offsets in the original UTF-8 XML.
use super::*;
use roxmltree::{Document as Xml, Node};
use std::ops::Range;

pub(super) fn parse(s: &str) -> Result<Xml<'_>> {
    Ok(Xml::parse_with_options(
        s,
        roxmltree::ParsingOptions {
            nodes_limit: 600_000,
            ..Default::default()
        },
    )?)
}

pub(super) fn child<'a, 'b>(n: Node<'a, 'b>, name: &str) -> Option<Node<'a, 'b>> {
    n.children()
        .find(|c| c.has_tag_name(name) && c.tag_name().namespace() == n.tag_name().namespace())
}

pub(super) fn attr<'a>(n: Node<'a, '_>, name: &str) -> Option<&'a str> {
    n.attributes().find(|a| a.name() == name).map(|a| a.value())
}

pub(super) fn escape(s: &str) -> String {
    let mut xml = String::with_capacity(s.len());
    let mut begin = 0;
    for (i, byte) in s.bytes().enumerate() {
        let entity = match byte {
            b'&' => "&amp;",
            b'<' => "&lt;",
            b'>' => "&gt;",
            b'"' => "&quot;",
            _ => continue,
        };
        xml.push_str(&s[begin..i]);
        xml.push_str(entity);
        begin = i + 1;
    }
    xml.push_str(&s[begin..]);
    xml
}

pub(super) type Edits = Vec<(Range<usize>, String)>;

pub(super) fn apply(xml: &str, mut changes: Edits) -> Result<String> {
    changes.sort_by_key(|(r, _)| (r.start, r.end));
    let mut out = String::with_capacity(xml.len());
    let mut pos = 0;
    for (r, text) in changes {
        ensure!(
            pos <= r.start && xml.get(r.clone()).is_some(),
            "Conflicting XML edits"
        );
        out.push_str(&xml[pos..r.start]);
        out.push_str(&text);
        pos = r.end;
    }
    out.push_str(&xml[pos..]);
    Ok(out)
}

fn prop<'a>(node: Node<'a, '_>, key: &str) -> Option<&'a str> {
    child(node, key)?.attribute("val")
}

pub(super) fn spec(
    xml: &str,
    book: Option<&workbook::Book>,
    update: Option<&ChartSpec>,
) -> Result<(ChartSpec, Edits, workbook::Changes)> {
    let tree = parse(xml)?;
    let chart = child(tree.root_element(), "chart").context("Missing chart")?;
    let plot = child(chart, "plotArea").context("Missing plot")?;
    let mut groups = plot
        .children()
        .filter(|n| n.is_element() && n.tag_name().name().ends_with("Chart"));
    let group = groups.next().context("Empty plot")?;
    ensure!(groups.next().is_none(), "Combination chart");
    let stacked = prop(group, "grouping") == Some("stacked");
    let kind = match group.tag_name().name() {
        "barChart" | "bar3DChart" => match (prop(group, "barDir") == Some("bar"), stacked) {
            (false, false) => ChartType::Column,
            (false, true) => ChartType::ColumnStacked,
            (true, false) => ChartType::Bar,
            (true, true) => ChartType::BarStacked,
        },
        "pieChart" | "pie3DChart" => ChartType::Pie,
        "areaChart" | "area3DChart" => ChartType::Area,
        "lineChart" | "line3DChart" => ChartType::Line,
        "scatterChart" => ChartType::Scatter,
        "doughnutChart" => ChartType::Doughnut,
        _ => anyhow::bail!("Unsupported chart type"),
    };
    let mut model = ChartSpec::sample(kind);
    model.three_d = group.tag_name().name().ends_with("3DChart");
    ensure!(book.is_some() || model.three_d, "No workbook");
    model.series.clear();
    model.categories.clear();
    model.title = child(chart, "title").map(|title| {
        title
            .descendants()
            .filter(|n| n.has_tag_name("t") || n.has_tag_name("v"))
            .filter_map(|n| n.text())
            .collect()
    });
    model.legend = child(chart, "legend").map(|l| match prop(l, "legendPos") {
        Some("b") => LegendPos::Bottom,
        Some("l") => LegendPos::Left,
        Some("t") => LegendPos::Top,
        _ => LegendPos::Right,
    });
    model.data_labels =
        child(group, "dLbls").is_some_and(|n| matches!(prop(n, "showVal"), Some("1" | "true")));
    for (n, axis) in [
        (child(plot, "catAx"), &mut model.cat_axis),
        (
            plot.children().rfind(|n| n.has_tag_name("valAx")),
            &mut model.val_axis,
        ),
    ] {
        if let Some(n) = n {
            if let Some(scale) = child(n, "scaling") {
                axis.min = prop(scale, "min").and_then(|v| v.parse().ok());
                axis.max = prop(scale, "max").and_then(|v| v.parse().ok());
            }
            if let Some(fmt) =
                child(n, "numFmt").filter(|f| f.attribute("sourceLinked") == Some("0"))
            {
                axis.fmt = fmt.attribute("formatCode").map(str::to_owned);
            }
            axis.gridlines = child(n, "majorGridlines").is_some();
            axis.labels = prop(n, "tickLblPos") != Some("none");
            axis.title = child(n, "title").map(|t| {
                t.descendants()
                    .filter(|p| p.has_tag_name("t"))
                    .filter_map(|p| p.text())
                    .collect()
            });
        }
    }
    let mut edit = ChartEdit {
        book,
        replacements: vec![],
        cells: Default::default(),
        bound: Default::default(),
    };
    for (i, ser) in group
        .children()
        .filter(|n| n.has_tag_name("ser"))
        .enumerate()
    {
        ensure!(i < MAX_SERIES, "Too many series");
        let new = update
            .map(|s| {
                s.series
                    .get(i)
                    .context("Keep the worksheet's existing series.")
            })
            .transpose()?;
        let name = if let Some(tx) = child(ser, "tx") {
            let names = edit.values(tx, new.map(|s| vec![s.name.clone()]))?;
            ensure!(names.len() == 1, "Invalid series name");
            names.into_iter().next().unwrap_or_default()
        } else {
            let name = if book.is_some() {
                format!("Series {}", i + 1)
            } else {
                String::new()
            };
            ensure!(
                new.is_none_or(|s| s.name == name),
                "This series has no linked name."
            );
            name
        };
        let val = child(ser, "val")
            .or_else(|| child(ser, "yVal"))
            .context("Missing values")?;
        let values = edit.values(
            val,
            new.map(|s| {
                s.values
                    .iter()
                    .map(|v| v.map(|x| x.to_string()).unwrap_or_default())
                    .collect()
            }),
        )?;
        ensure!(
            !values.is_empty() && values.len() * (i + 1) <= MAX_CELLS,
            "Invalid chart size"
        );
        let numbers = values
            .iter()
            .map(|s| number(s))
            .collect::<Result<Vec<_>>>()?;
        let categories = if let Some(cat) = child(ser, "cat").or_else(|| child(ser, "xVal")) {
            edit.values(cat, update.map(|s| s.categories.clone()))?
        } else {
            let labels = (1..=values.len())
                .map(|i| i.to_string())
                .collect::<Vec<_>>();
            ensure!(
                update.is_none_or(|s| s.categories == labels),
                "The chart has no linked categories."
            );
            labels
        };
        ensure!(
            categories.len() == values.len() && (i == 0 || model.categories == categories),
            "Series need shared categories"
        );
        model.categories = categories;
        let mut series = ChartSeries::new(kind, name, numbers);
        if let Some(properties) = child(ser, "spPr") {
            series.fill = properties
                .descendants()
                .find(|p| p.has_tag_name("srgbClr"))
                .and_then(|p| p.attribute("val"))
                .and_then(crate::doc::Rgb::parse);
            if let Some(line) = properties.children().find(|p| p.has_tag_name("ln")) {
                series.no_line = child(line, "noFill").is_some();
                series.line_w = line
                    .attribute("w")
                    .and_then(|s| s.parse::<f32>().ok())
                    .map(|v| v / 12700.);
            }
        }
        series.fmt = val
            .descendants()
            .find(|p| p.has_tag_name("formatCode"))
            .and_then(|p| p.text())
            .filter(|s| *s != "General")
            .map(str::to_owned);
        series.smooth = matches!(prop(ser, "smooth"), Some("1" | "true"));
        series.labels = child(ser, "dLbls")
            .and_then(|n| prop(n, "showVal"))
            .map(|v| matches!(v, "1" | "true"));
        model.series.push(series);
    }
    ensure!(
        !model.series.is_empty() && update.is_none_or(|s| s.series.len() == model.series.len()),
        "Keep the worksheet's existing series."
    );
    model.sanitize();
    Ok((model, edit.replacements, edit.cells))
}

fn number(s: &str) -> Result<Option<f64>> {
    if s.is_empty() {
        return Ok(None);
    }
    let v = s
        .parse::<f64>()
        .context("This worksheet range needs numeric values.")?;
    ensure!(v.is_finite(), "Invalid numeric value");
    Ok(Some(v))
}

struct ChartEdit<'a> {
    book: Option<&'a workbook::Book>,
    replacements: Edits,
    cells: workbook::Changes,
    bound: workbook::Changes,
}

impl ChartEdit<'_> {
    fn values(&mut self, root: Node<'_, '_>, new: Option<Vec<String>>) -> Result<Vec<String>> {
        if let Some(v) = child(root, "v") {
            let old = v.text().unwrap_or_default();
            if let Some(next) = new
                && next
                    .first()
                    .is_some_and(|value| *value != crate::doc::chart::clean_text(old))
            {
                let tag = qualified(v, "v");
                self.replacements
                    .push((v.range(), format!("<{tag}>{}</{tag}>", escape(&next[0]))));
            }
            return Ok(vec![old.to_owned()]);
        }
        let source = root
            .children()
            .find(|n| {
                matches!(
                    n.tag_name().name(),
                    "numRef" | "strRef" | "numLit" | "strLit"
                )
            })
            .context("Unknown data source")?;
        let numeric = source.tag_name().name().starts_with("num");
        let cache_name = if numeric { "numCache" } else { "strCache" };
        let formula = child(source, "f").and_then(|f| f.text());
        let cache = if formula.is_some() {
            child(source, cache_name)
        } else {
            Some(source)
        };
        let (values, cells) = if let Some(f) = formula {
            let book = self.book.context("Missing source workbook")?;
            let cells = book.range(f)?;
            let values = cells
                .iter()
                .map(|key| book.value(key))
                .collect::<Result<Vec<_>>>()?;
            (values, cells)
        } else {
            ensure!(
                source.tag_name().name().ends_with("Lit"),
                "Unsupported reference"
            );
            let len = prop(source, "ptCount")
                .context("Missing point count")?
                .parse::<usize>()?;
            ensure!(len <= MAX_POINTS, "Chart exceeds point limit");
            let mut values = vec![String::new(); len];
            for p in source.children().filter(|n| n.has_tag_name("pt")) {
                let i = p
                    .attribute("idx")
                    .context("Missing index")?
                    .parse::<usize>()?;
                *values.get_mut(i).context("Point outside data")? = child(p, "v")
                    .and_then(|v| v.text())
                    .unwrap_or_default()
                    .to_owned();
            }
            (values, vec![])
        };
        ensure!(
            values.iter().all(|s| s.chars().count() <= MAX_TEXT),
            "Chart label too long"
        );
        if let Some(mut next) = new {
            ensure!(
                next.len() == values.len(),
                "Keep the existing worksheet range."
            );
            let mut changed = false;
            for (i, (a, b)) in values.iter().zip(&mut next).enumerate() {
                let unchanged = if numeric {
                    number(a)? == number(b)?
                } else {
                    crate::doc::chart::clean_text(a) == *b
                };
                if unchanged {
                    b.clone_from(a);
                }
                if let Some(key) = cells.get(i) {
                    let desired = workbook::Value {
                        text: if numeric {
                            number(b)?.map(|x| x.to_string()).unwrap_or_default()
                        } else {
                            b.clone()
                        },
                        numeric,
                    };
                    if let Some(previous) = self.bound.insert(key.clone(), desired.clone()) {
                        ensure!(
                            previous == desired,
                            "Two series request different values for the same Excel cell."
                        );
                    }
                }
                if unchanged {
                    continue;
                }
                changed = true;
                if let Some(key) = cells.get(i) {
                    let value = workbook::Value {
                        text: b.clone(),
                        numeric,
                    };
                    if let Some(previous) = self.cells.insert(key.clone(), value.clone()) {
                        ensure!(previous == value, "Conflicting worksheet data.");
                    }
                }
            }
            if changed {
                let q = |local| qualified(source, local);
                let (pt, v, count) = (q("pt"), q("v"), q("ptCount"));
                let mut points = format!("<{count} val=\"{}\"/>", next.len());
                for (i, s) in next.iter().enumerate() {
                    if !s.is_empty() {
                        use std::fmt::Write;
                        write!(points, "<{pt} idx=\"{i}\"><{v}>{}</{v}></{pt}>", escape(s))?;
                    }
                }
                if let Some(cache) = cache {
                    let mut old = cache
                        .children()
                        .filter(|n| n.has_tag_name("pt") || n.has_tag_name("ptCount"));
                    let first = old.next().context("Missing cached data")?;
                    self.replacements.push((first.range(), points));
                    self.replacements
                        .extend(old.map(|n| (n.range(), String::new())));
                } else {
                    let at = child(source, "f").context("Missing reference")?.range().end;
                    let tag = q(cache_name);
                    if numeric {
                        let fmt = q("formatCode");
                        points.insert_str(0, &format!("<{fmt}>General</{fmt}>"));
                    }
                    self.replacements
                        .push((at..at, format!("<{tag}>{points}</{tag}>")));
                }
            }
        }
        Ok(values)
    }
}

pub(super) fn qualified(node: Node<'_, '_>, name: &str) -> String {
    node.tag_name()
        .namespace()
        .and_then(|ns| node.lookup_prefix(ns))
        .map_or_else(|| name.to_owned(), |p| format!("{p}:{name}"))
}

#[cfg(test)]
mod edit_guards {
    use super::*;

    #[test]
    fn edits_require_ordered_unicode_boundaries() {
        let input = "AβC";
        for range in [
            0..2,
            2..3,
            std::ops::Range { start: 3, end: 1 },
            0..usize::MAX,
        ] {
            assert!(apply(input, vec![(range, String::new())]).is_err());
        }
        assert_eq!(
            apply(input, vec![(1..3, escape("α & <\"β\">"))]).unwrap(),
            "Aα &amp; &lt;&quot;β&quot;&gt;C"
        );
    }
}
