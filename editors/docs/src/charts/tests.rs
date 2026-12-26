use super::*;
use crate::{
    Selection, Storage,
    doc::{StoryRef, para::OBJ},
    editor_session,
};
use serde_json::json;
use std::io::{Cursor, Read, Write};
use zip::{ZipArchive, ZipWriter, write::SimpleFileOptions};

const SERIES: &str = r#"<c:ser><c:idx val="0"/><c:order val="0"/><c:tx><c:strRef><c:f>'Sales 1'!$B$1</c:f><c:strCache><c:ptCount val="1"/><c:pt idx="0"><c:v>North</c:v></c:pt></c:strCache></c:strRef></c:tx><c:cat><c:strRef><c:f>'Sales 1'!$A$2:$A$3</c:f><c:strCache><c:ptCount val="2"/><c:pt idx="0"><c:v> Q1 </c:v></c:pt><c:pt idx="1"><c:v>Q2</c:v></c:pt></c:strCache></c:strRef></c:cat><c:val><c:numRef><c:f>'Sales 1'!$B$2:$B$3</c:f><c:numCache><c:formatCode>General</c:formatCode><c:ptCount val="2"/><c:pt idx="0"><c:v>12</c:v></c:pt><c:pt idx="1"><c:v>14</c:v></c:pt></c:numCache></c:numRef></c:val></c:ser>"#;
fn chart_xml(series: &str) -> String {
    format!(
        r#"<c:chartSpace xmlns:c="http://schemas.openxmlformats.org/drawingml/2006/chart" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"><c:style val="10"/><c:chart><c:plotArea><c:barChart><c:barDir val="col"/><c:grouping val="clustered"/>{series}<c:axId val="1"/><c:axId val="2"/></c:barChart></c:plotArea></c:chart><c:externalData r:id="rId4"/></c:chartSpace>"#
    )
}
fn workbook(formula: &str) -> Result<Vec<u8>> {
    let sheet = format!(
        r#"<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><sheetData><row r="1"><c r="B1" t="s"><v>0</v></c></row><row r="2"><c r="A2" t="s"><v>1</v></c><c r="B2" s="2">{formula}<v>12</v></c></row><row r="3"><c r="A3" t="inlineStr"><is><t>Q2</t></is></c><c r="B3"><v>14</v></c></row></sheetData><tableParts><tablePart id="id"/></tableParts></worksheet>"#
    );
    let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
    for (name, text) in [
        (
            "xl/workbook.xml",
            r#"<workbook><sheets><sheet id="r7" name="Sales 1"/></sheets></workbook>"#,
        ),
        (
            "xl/_rels/workbook.xml.rels",
            r#"<Relationships><Relationship Id="r7" Target="worksheets/sheet3.xml"/></Relationships>"#,
        ),
        ("xl/worksheets/sheet3.xml", &sheet),
        (
            "xl/worksheets/_rels/sheet3.xml.rels",
            r#"<Relationships><Relationship Id="id" Target="../tables/table1.xml"/></Relationships>"#,
        ),
        (
            "xl/tables/table1.xml",
            r#"<table ref="A1:B3"><tableColumns><tableColumn name="Dates"/><tableColumn name="North"/></tableColumns></table>"#,
        ),
        (
            "xl/sharedStrings.xml",
            r#"<sst><si><t>North</t></si><si><t xml:space="preserve"> Q1 </t></si></sst>"#,
        ),
        ("xl/styles.xml", "<styleSheet/>"),
    ] {
        zip.start_file(name, SimpleFileOptions::default())?;
        zip.write_all(text.as_bytes())?;
    }
    Ok(zip.finish()?.into_inner())
}

fn imported(formula: &str) -> Result<Session> {
    let mut session = editor_session(Document::new());
    session.run("insert.chart", &json!({"type":"column"}))?;
    let doc = &mut session.doc;
    let path = "word/charts/chart1.xml";
    let book = "word/embeddings/demo.xlsx";
    let manifest = format!(
        "P\t{path}\tapplication/vnd.openxmlformats-officedocument.drawingml.chart+xml\nP\t{book}\tapplication/vnd.openxmlformats-officedocument.spreadsheetml.sheet\nR\t{path}\trId4\thttp://schemas.openxmlformats.org/officeDocument/2006/relationships/package\t{book}\tI\n"
    );
    doc.passthrough
        .insert(MANIFEST.into(), Arc::new(manifest.into_bytes()));
    doc.passthrough
        .insert(path.into(), Arc::new(chart_xml(SERIES).into_bytes()));
    doc.passthrough
        .insert(book.into(), Arc::new(workbook(formula)?));
    doc.objects_mut(&|_| true, &mut |obj| {
        if let InlineObject::Graphic { graphic, .. } = obj {
            let g = Arc::make_mut(graphic);
            g.source = Some(Arc::new(depth::source(path.into())));
            g.chart = None;
        }
    });
    load(doc);
    Ok(session)
}

fn select_chart(doc: Document) -> Result<Session> {
    let mut s = editor_session(doc);
    for path in s.doc.para_paths(StoryRef::Body) {
        let para = s.doc.para(StoryRef::Body, &path).unwrap();
        for off in para.object_offsets() {
            if matches!(para.object_at(off),Some(InlineObject::Graphic{graphic,..}) if graphic.kind==GraphicKind::Chart)
            {
                let anchor = crate::doc::Pos::new(StoryRef::Body, path.clone(), off);
                let mut focus = anchor.clone();
                focus.off += OBJ.len_utf8();
                s.sel = Selection::new(anchor, focus);
                return Ok(s);
            }
        }
    }
    anyhow::bail!("Missing chart")
}

fn part(data: &[u8], name: &str) -> Result<String> {
    let mut text = String::new();
    ZipArchive::new(Cursor::new(data))?
        .by_name(name)?
        .read_to_string(&mut text)?;
    Ok(text)
}

#[test]
fn excel_roundtrip_preserves_references_styles_undo_and_unrelated_cells() -> Result<()> {
    let mut s = imported("")?;
    let original = workbook("")?;
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("excel.docx");
    s.run(
        "chart.editData",
        &json!({"categories":["Q1","A & B"],"series":[{"name":"New <region>","values":[53,null]}]}),
    )?;
    s.run("edit.undo", &json!({}))?;
    let copy = for_write(Cow::Borrowed(&s.doc))?;
    assert_eq!(
        copy.passthrough["word/embeddings/demo.xlsx"].as_slice(),
        original
    );
    assert_eq!(copy.passthrough.len(), s.doc.passthrough.len());
    s.run("edit.redo", &json!({}))?;
    Storage::default().save(&path, &s.doc, true)?;
    let (_, doc) = Storage::open(&path, std::fs::read(&path)?)?;
    let s = select_chart(doc)?;
    let g = selected(&s).context("The chart must reopen with a workbook.")?;
    let m = g.chart.as_ref().unwrap();
    assert_eq!(m.series[0].values, [Some(53.), None]);
    assert_eq!(m.series[0].name, "New <region>");
    assert_eq!(m.categories, ["Q1", "A & B"]);
    let source = Source::read(&s.doc.passthrough, &g)?;
    assert!(
        source.markup.contains("<c:v>53</c:v>") && source.markup.contains("<c:style val=\"10\"/>")
    );
    assert!(source.markup.contains("'Sales 1'!$B$2:$B$3"));
    let bytes = source.workbook.unwrap().1;
    let sheet = part(bytes, "xl/worksheets/sheet3.xml")?;
    assert!(sheet.contains(r#"<c r="B2" s="2"><v>53</v>"#));
    assert!(sheet.contains(r#"<c r="A2" t="s"><v>1</v>"#));
    assert!(part(bytes, "xl/tables/table1.xml")?.contains("New &lt;region&gt;"));
    assert_eq!(
        part(bytes, "xl/styles.xml")?,
        part(&original, "xl/styles.xml")?
    );
    Ok(())
}

#[test]
fn formula_overwrites_and_conflicting_shared_cell_edits_are_atomic() -> Result<()> {
    let mut s = imported("<f>6+6</f>")?;
    let rev = s.rev();
    let draft = json!({"series":[{"name":"North","values":[21,14]}]});
    let (preview, _, _) = preview_chart_data(&mut s, &draft).context("Missing chart preview")?;
    let preview = select_chart(preview)?;
    assert_eq!(
        chart::selected_chart(&preview).unwrap().series[0].values[0],
        Some(21.)
    );
    assert_eq!(s.rev(), rev);
    assert!(s.run("chart.editData", &draft).is_err());
    assert_eq!(s.rev(), rev);
    assert_eq!(
        chart::selected_chart(&s).unwrap().series[0].values[0],
        Some(12.)
    );
    let xml = chart_xml(&SERIES.repeat(2));
    let book = workbook::Book::open(&workbook("")?)?;
    let mut model = xml::spec(&xml, Some(&book), None)?.0;
    model.series[0].values[0] = Some(54.);
    assert!(xml::spec(&xml, Some(&book), Some(&model)).is_err());
    Ok(())
}

fn move_and_resize(s: &mut Session) -> Result<()> {
    s.run("arrange.bounds", &json!({"page":0,"x":120,"y":145}))?;
    s.run("arrange.bounds", &json!({"width":300,"height":175}))?;
    Ok(())
}

fn assert_chart_frame(s: &mut Session) {
    let (pos, _) = crate::object_selection(s).unwrap();
    let hit = s.layout().object(&pos, 0).unwrap();
    assert!(hit.floating());
    let r = hit.rect;
    assert_eq!([r.x, r.y, r.w, r.h], [120., 145., 300., 175.]);
}

#[test]
fn repositioning_an_excel_chart_preserves_its_data_and_reopens_locked() -> Result<()> {
    let mut s = imported("")?;
    let original = s.doc.passthrough["word/embeddings/demo.xlsx"].clone();
    move_and_resize(&mut s)?;
    assert_chart_frame(&mut s);
    s.run(crate::drawing::LOCK_POSITION, &json!({"locked":true}))?;
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("positioned.docx");
    Storage::default().save(&path, &s.doc, true)?;
    let (_, doc) = Storage::open(&path, std::fs::read(&path)?)?;
    let mut s = select_chart(doc)?;
    assert_chart_frame(&mut s);
    let g = selected(&s).context("Missing moved Excel chart")?;
    let source = Source::read(&s.doc.passthrough, &g)?;
    assert_eq!(source.workbook.unwrap().1, original.as_slice());
    assert_eq!(source.markup, chart_xml(SERIES));
    let resize = json!({"width":240,"lockAspect":true});
    assert!(s.run("arrange.bounds", &resize).is_err());
    let inline = json!({"wrap":"inline"});
    assert!(s.run("arrange.wrap", &inline).is_err());
    s.run(crate::drawing::LOCK_POSITION, &json!({"locked":false}))?;
    s.run("arrange.bounds", &resize)?;
    let (_, object) = crate::object_selection(&s).unwrap();
    let (w, h, _) = object.frame().unwrap();
    assert!((w - 240.).abs() < 0.01 && (h - 140.).abs() < 0.01);
    assert!(
        Arc::ptr_eq(&g, &selected(&s).unwrap()),
        "resizing should preserve the imported artwork"
    );
    s.run("edit.undo", &json!({}))?;
    assert_chart_frame(&mut s);
    s.run(
        "chart.editData",
        &json!({"series":[{"name":"North","values":[40,50]}]}),
    )?;
    assert_chart_frame(&mut s);
    s.run("arrange.wrap", &inline)?;
    let (pos, _) = crate::object_selection(&s).unwrap();
    assert!(!s.layout().object(&pos, 0).unwrap().floating());
    Ok(())
}

#[test]
fn native_depth_roundtrip_remains_overwritable() -> Result<()> {
    let dir = tempfile::tempdir()?;
    for kind in ChartType::THREE_D {
        let mut s = editor_session(Document::new());
        s.run(
            "insert.chart",
            &json!({"type":kind.id_3d(),"title":"Profit"}),
        )?;
        move_and_resize(&mut s)?;
        let path = dir.path().join("depth.docx");
        Storage::default().save(&path, &s.doc, true)?;
        let (storage, doc) = Storage::open(&path, std::fs::read(&path)?)?;
        let mut s = select_chart(doc)?;
        assert_chart_frame(&mut s);
        let model = chart::selected_chart(&s).context("Missing 3D model")?;
        assert!(model.three_d);
        assert_eq!(model.kind, kind);
        assert!(storage.can_overwrite(), "{kind:?}");
        std::fs::remove_file(&path)?;
    }
    Ok(())
}

#[test]
fn chart_colors_survive_data_edits_undo_and_docx_roundtrip() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let palette = json!({"colors": ["#336ce1", "#f28b54"]});
    let blue = Some(Rgb(51, 108, 225));
    let orange = Some(Rgb(242, 139, 84));
    for kind in ["column", "barStacked", "line", "area", "column3d", "line3d"] {
        let mut s = editor_session(Document::new());
        s.run("insert.chart", &json!({"type": kind}))?;
        s.run("chart.legend", &json!({"pos": "none"}))?;
        let assert_colors = |s: &Session, colors: [Option<Rgb>; 2]| {
            use crate::doc::graphic::GraphicItem;
            let chart = chart::selected_chart(s).unwrap();
            assert_eq!([chart.series[0].fill, chart.series[1].fill], colors);
            let (_, obj) = crate::object_selection(s).unwrap();
            let InlineObject::Graphic { graphic, .. } = obj else {
                panic!("Expected a selected chart");
            };
            for color in colors.into_iter().flatten() {
                assert!(
                    graphic.items.iter().any(|item| match item {
                        GraphicItem::Shape { fill, stroke, .. }
                        | GraphicItem::Path { fill, stroke, .. } =>
                            *fill == Some(color) || *stroke == Some(color),
                        _ => false,
                    }),
                    "Missing series color {color:?} in rendered {kind} graphic"
                );
            }
        };
        let rev = s.rev();
        assert!(
            s.run("chart.colors", &json!({"colors": ["#336ce1", "bad"]}))
                .is_err()
        );
        assert_eq!(s.rev(), rev);
        s.run("chart.colors", &palette)?;
        assert_colors(&s, [blue, orange]);
        s.run("edit.undo", &json!({}))?;
        assert_colors(&s, [None, None]);
        s.run("edit.redo", &json!({}))?;
        s.run(
            "chart.editData",
            &json!({"series": [{"name":"East", "values":[7,2]}, {"name":"West", "values":[2,6]}]}),
        )?;
        assert_colors(&s, [blue, orange]);
        let path = dir.path().join(format!("{kind}.docx"));
        Storage::default().save(&path, &s.doc, true)?;
        let (_, doc) = Storage::open(&path, std::fs::read(&path)?)?;
        let mut s = select_chart(doc)?;
        assert_colors(&s, [blue, orange]);
        let chart = chart::selected_chart(&s).context("The chart must reopen as editable")?;
        assert_eq!(chart.three_d, kind.ends_with("3d"));
        assert_eq!(chart.series[0].name, "East");
        assert_eq!(chart.series[0].values[0], Some(7.));
        s.run("chart.colors", &json!({"colors": []}))?;
        assert_colors(&s, [None, None]);
    }
    Ok(())
}

#[test]
fn chart_colors_respect_excel_design_and_native_point_colors() -> Result<()> {
    let mut linked = imported("")?;
    let palette = json!({"colors": ["#336ce1", "#f28b54"]});
    assert!(matches!(
        linked.run("chart.colors", &palette),
        Err(CmdError::Disabled(_))
    ));
    for kind in ["pie", "pie3d", "doughnut", "scatter"] {
        let mut s = editor_session(Document::new());
        s.run("insert.chart", &json!({"type": kind}))?;
        assert!(matches!(
            s.run("chart.colors", &palette),
            Err(CmdError::Disabled(_))
        ));
    }
    Ok(())
}

#[test]
fn three_d_pie_retains_hidden_series_and_blank_names() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("pie.docx");
    let mut s = editor_session(Document::new());
    s.run(
        "insert.chart",
        &json!({"type":"pie3d","data":{
            "categories":["East","West"],
            "series":[{"name":"","values":[2,5]},{"name":"Later","values":[4,9]}]
        }}),
    )?;
    Storage::default().save(&path, &s.doc, true)?;
    let (_, doc) = Storage::open(&path, std::fs::read(&path)?)?;
    let mut s = select_chart(doc)?;
    s.run("chart.type", &json!({"type":"bar"}))?;
    let model = chart::selected_chart(&s).unwrap();
    assert!(!model.three_d);
    assert_eq!(model.series[0].name, "");
    assert_eq!(model.series[1].values, [Some(4.), Some(9.)]);
    Ok(())
}
