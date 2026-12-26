use super::odt_objects::{fixture, xml};
use serde_json::json;
use skaf_docs_engine::{Session, io};
use skaf_docs_model::{InlineObject, chart::ChartType};

fn drawing(grouped: bool) -> Session {
    let rows=[("Jan",8),("Feb",2),("Mar",6)].map(|(month,count)|format!("<table:table-row><table:table-cell office:value-type='string'><text:p>{month}</text:p></table:table-cell><table:table-cell office:value-type='float' office:value='{count}'/></table:table-row>")).join("");
    let chart = xml(
        "document-content",
        &format!(
            "<office:body><office:chart><chart:chart chart:class='chart:line'><chart:title><text:p>Rainfall</text:p></chart:title><chart:plot-area><chart:axis chart:dimension='x'><chart:categories table:cell-range-address='local-table.$A$2:.$A$4'/></chart:axis><chart:series chart:values-cell-range-address='local-table.$B$2:.$B$4' chart:label-cell-address='local-table.$B$1'/></chart:plot-area><table:table table:name='local-table'><table:table-header-rows><table:table-row><table:table-cell/><table:table-cell office:value-type='string'><text:p>Water</text:p></table:table-cell></table:table-row></table:table-header-rows><table:table-rows>{rows}</table:table-rows></table:table></chart:chart></office:chart></office:body>"
        ),
    );
    let frame = "<draw:frame svg:width='80mm' svg:height='50mm'><draw:object xlink:href='./Weather'/></draw:frame>";
    let frame = if grouped {
        format!("<draw:g text:anchor-type='as-char'>{frame}<draw:rect svg:width='2cm' svg:height='1cm' svg:x='8cm'/></draw:g>")
    } else {
        frame.into()
    };
    Session::new(
        io::open_bytes("station.odt", &fixture(&format!("<text:p>{frame}</text:p>"), "", &[("Weather/content.xml", chart.as_bytes())]))
            .expect("chart"),
    )
}
fn verify(s: &Session, grouped: bool, kind: ChartType, title: &str) {
    let mut count = 0;
    let mut check = |obj: &InlineObject| {
        if let InlineObject::Graphic { graphic, .. } = obj
            && let Some(c) = &graphic.chart
        {
            assert!(!graphic.items.is_empty());
            assert_eq!((c.kind, c.title.as_deref()), (kind, Some(title)));
            count += 1;
        }
    };
    for obj in s.doc.body.iter().filter_map(|b| b.as_para()).flat_map(|p| &p.objects) {
        if grouped {
            if let InlineObject::Group { children, .. } = obj {
                for child in children {
                    check(&child.obj);
                }
            }
        } else {
            check(obj);
        }
    }
    assert_eq!(count, 1);
}
#[test]
fn embedded_chart_draws_inside_and_outside_a_group_and_remains_editable() {
    verify(&drawing(true), true, ChartType::Line, "Rainfall");
    let mut session = drawing(false);
    verify(&session, false, ChartType::Line, "Rainfall");
    for (command, args) in
        [("select.objects", json!({"index":0})), ("chart.title", json!({"text":"Station totals"})), ("chart.type", json!({"type":"column"}))]
    {
        session.run(command, &args).expect("chart command");
    }
    verify(&session, false, ChartType::Column, "Station totals");
}
