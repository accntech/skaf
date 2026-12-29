//! Emit native DrawingML chart groups, including a depth axis for line and area charts.
use super::*;
use skaf_docs_engine::cmd::chart::chart_xml;

pub(super) fn part(spec: &ChartSpec) -> Result<Vec<u8>> {
    ensure!(
        spec.three_d && spec.kind.supports_3d(),
        "Unsupported 3D chart"
    );
    let flat = String::from_utf8(chart_xml(spec))?;
    let tree = xml::parse(&flat)?;
    let chart = xml::child(tree.root_element(), "chart").context("No chart")?;
    let plot = xml::child(chart, "plotArea").context("No plot")?;
    let group = plot
        .children()
        .find(|n| n.tag_name().name().ends_with("Chart"))
        .context("No series")?;
    let name = group.tag_name().name();
    let group3d = name.replace("Chart", "3DChart");
    let mut edits = vec![];
    let start = plot.range().start;
    let view = if spec.kind == ChartType::Pie {
        r#"<c:view3D><c:rotX val="30"/><c:rotY val="0"/><c:rAngAx val="0"/><c:perspective val="30"/></c:view3D>"#
    } else {
        r#"<c:view3D><c:rotX val="20"/><c:rotY val="15"/><c:rAngAx val="1"/></c:view3D>"#
    };
    edits.push((start..start, view.to_owned()));
    for n in group.children().filter(|n| {
        matches!(
            n.tag_name().name(),
            "marker" | "overlap" | "firstSliceAng" | "smooth"
        )
    }) {
        edits.push((n.range(), String::new()));
    }
    if matches!(spec.kind, ChartType::Line | ChartType::Area) {
        let last = group
            .children()
            .rfind(|n| n.has_tag_name("axId"))
            .context("Missing value axis")?
            .range()
            .end;
        let end = xml::child(plot, "valAx")
            .context("Missing axis")?
            .range()
            .end;
        edits.push((last..last, r#"<c:axId val="500000003"/>"#.to_owned()));
        edits.push((end..end,r#"<c:serAx><c:axId val="500000003"/><c:scaling><c:orientation val="minMax"/></c:scaling><c:delete val="0"/><c:axPos val="b"/><c:tickLblPos val="nextTo"/><c:crossAx val="500000002"/><c:crosses val="autoZero"/></c:serAx>"#.to_owned()));
    }
    Ok(xml::apply(&flat, edits)?
        .replace(&format!("<c:{name}>"), &format!("<c:{group3d}>"))
        .replace(&format!("</c:{name}>"), &format!("</c:{group3d}>"))
        .into_bytes())
}

pub(super) fn source(part: String) -> Embedded {
    Embedded::new(r#"<a:graphic xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main"><a:graphicData uri="http://schemas.openxmlformats.org/drawingml/2006/chart"><c:chart xmlns:c="http://schemas.openxmlformats.org/drawingml/2006/chart" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships" r:id="rId1"/></a:graphicData></a:graphic>"#.into(), vec![EmbeddedRef::new("rId1".into(), "http://schemas.openxmlformats.org/officeDocument/2006/relationships/chart".into(), part, false)])
}
