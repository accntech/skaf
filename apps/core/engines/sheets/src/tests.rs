use super::*;
use archive::{Compression, Writer};

#[test]
fn reads_worksheet_order_and_saved_values() {
    let mut package = Writer::new();
    for (name, part) in [
        ("mimetype", "application/vnd.oasis.opendocument.spreadsheet"),
        (
            "content.xml",
            r#"
            <office:document-content xmlns:office="urn:oasis:names:tc:opendocument:xmlns:office:1.0"
                xmlns:table="urn:oasis:names:tc:opendocument:xmlns:table:1.0"
                xmlns:text="urn:oasis:names:tc:opendocument:xmlns:text:1.0">
                <office:body><office:spreadsheet>
                    <table:table table:name="Intro"/>
                    <table:table table:name="Budget"><table:table-row>
                        <table:table-cell><text:p>Supplies</text:p></table:table-cell>
                        <table:table-cell/>
                        <table:table-cell office:value-type="float" office:value="42" table:formula="of:=6*7"/>
                    </table:table-row></table:table>
                </office:spreadsheet></office:body>
            </office:document-content>"#,
        ),
    ] {
        package
            .add(name, part.as_bytes(), Compression::Stored)
            .unwrap();
    }
    let bytes = package.finish().unwrap();
    let book = Workbook::open(&bytes).unwrap();
    assert_eq!(book.sheet_names(), ["Intro", "Budget"]);
    assert!(book.read_sheet(0).unwrap().rows.is_empty());
    assert_eq!(book.read_sheet(1).unwrap().rows, [["Supplies", "", "42"]]);
    assert!(matches!(book.read_sheet(2), Err(Error::SheetIndex(2))));
    assert!(Workbook::open(b"unrecognized workbook").is_err());
}

#[test]
fn excel_uses_the_saved_formula_result() {
    let mut package = Writer::new();
    for (name, part) in [
        (
            "xl/workbook.xml",
            r#"<workbook xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"
            xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships">
            <sheets><sheet name="Results" sheetId="1" r:id="sheet"/></sheets>
        </workbook>"#,
        ),
        (
            "xl/_rels/workbook.xml.rels",
            r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
            <Relationship Id="sheet" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet"
                Target="worksheets/sheet1.xml"/>
        </Relationships>"#,
        ),
        (
            "xl/worksheets/sheet1.xml",
            r#"<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><sheetData>
            <row r="1"><c r="A1" t="inlineStr"><is><t>Saved value</t></is></c><c r="C1"><f>6*7</f><v>39</v></c></row>
        </sheetData></worksheet>"#,
        ),
    ] {
        package
            .add(name, part.as_bytes(), Compression::Stored)
            .unwrap();
    }
    let bytes = package.finish().unwrap();
    let workbook = Workbook::open(&bytes).unwrap();
    assert_eq!(workbook.sheet_names(), ["Results"]);
    assert_eq!(
        workbook.read_sheet(0).unwrap().rows,
        [["Saved value", "", "39"]]
    );
}

const FIRST_SHEET: &str = "xl/worksheets/first.xml";
const SECOND_SHEET: &str = "xl/worksheets/second.xml";
const UNTOUCHED: &str = "xl/worksheets/untouched.xml";

fn editable_book(formula_type: &str) -> Vec<u8> {
    let mut package = Writer::new();
    let second = format!(
        r#"<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main">
        <sheetData><row r="1"><c r="A1"><f{formula_type}>Income!A1*2</f><v>4</v></c></row></sheetData>
        </worksheet>"#
    );
    for (name, data) in [
        (
            "xl/workbook.xml",
            r#"<workbook xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"
            xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships">
            <sheets><sheet name="Income" sheetId="1" r:id="first"/>
            <sheet name="Output" sheetId="2" r:id="second"/>
            <sheet name="Untouched" sheetId="3" r:id="untouched"/></sheets>
            <calcPr calcId="191029" calcMode="manual" fullCalcOnLoad="0" />
            </workbook>"#,
        ),
        (
            "xl/_rels/workbook.xml.rels",
            r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
            <Relationship Id="first" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet"
                Target="worksheets/first.xml"/>
            <Relationship Id="second" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet"
                Target="worksheets/second.xml"/>
            <Relationship Id="untouched" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet"
                Target="worksheets/untouched.xml"/>
            <Relationship Id="strings" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/sharedStrings"
                Target="sharedStrings.xml"/>
            </Relationships>"#,
        ),
        (
            FIRST_SHEET,
            r#"<ss:worksheet xmlns:ss="http://schemas.openxmlformats.org/spreadsheetml/2006/main"
                xmlns:custom="urn:example">
            <ss:dimension ref="A1:C3"/>
            <ss:sheetData><ss:row r="1" spans="1:3"><ss:c r="A1" s="4"><ss:v>2</ss:v></ss:c>
            <ss:c r="C1" t="s"><ss:v>0</ss:v></ss:c></ss:row>
            <ss:row r="3"><ss:c r="A3"><ss:v>8</ss:v></ss:c></ss:row>
            </ss:sheetData><ss:mergeCells count="1"><ss:mergeCell ref="B3:C3"/></ss:mergeCells>
            <ss:extLst><ss:ext uri="{example}"><custom:item custom:value="unchanged"/></ss:ext></ss:extLst>
            </ss:worksheet>"#,
        ),
        (SECOND_SHEET, &second),
        (
            UNTOUCHED,
            r#"<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main">
            <!-- Preserve the untouched entry's original encoding and whitespace. -->
            <sheetData><row r="1"><c r="A1"><v>9</v></c></row></sheetData></worksheet>"#,
        ),
        (
            "xl/sharedStrings.xml",
            r#"<sst xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" count="1" uniqueCount="1">
            <si><r><t>Old </t></r><r><t>word</t></r></si></sst>"#,
        ),
        ("xl/media/image.png", "Opaque embedded part"),
    ] {
        package
            .add(name, data.as_bytes(), Compression::Deflated)
            .unwrap();
    }
    package.finish().unwrap()
}

#[test]
fn saves_literal_edits_and_recalculates_formulas_across_sheets() {
    let original = editable_book("");
    let mut workbook = WorkbookEditor::open(&original).unwrap();
    assert_eq!(workbook.save_bytes().unwrap(), original);
    assert_eq!(
        workbook.read_cell(0, 0, 2).unwrap().as_deref(),
        Some("Old word")
    );
    assert_eq!(workbook.read_cell(1, 0, 0).unwrap().as_deref(), Some("4"));
    assert!(workbook.set_cell(1, 0, 0, CellValue::Number(19.0)).is_err());
    assert!(
        workbook
            .set_cell(0, 2, 2, CellValue::Boolean(true))
            .is_err()
    );
    assert!(
        workbook
            .set_cell(0, 0, 0, CellValue::Number(f64::NAN))
            .is_err()
    );
    assert!(
        workbook
            .set_cell(0, 1_048_576, 0, CellValue::Blank)
            .is_err()
    );
    let literal = " =1+2 & _x0020_ 🌍 ";
    workbook.set_cell(0, 0, 0, CellValue::Number(5.5)).unwrap();
    workbook
        .set_cell(0, 0, 1, CellValue::Boolean(true))
        .unwrap();
    workbook
        .set_cell(0, 0, 2, CellValue::Text(literal))
        .unwrap();
    workbook
        .set_cell(0, 1, 0, CellValue::Text("new row"))
        .unwrap();
    workbook.set_cell(0, 2, 0, CellValue::Blank).unwrap();
    workbook.set_cell(0, 2, 1, CellValue::Number(18.0)).unwrap();
    assert_eq!(
        workbook.read_cell(0, 0, 2).unwrap().as_deref(),
        Some(literal)
    );
    assert_eq!(workbook.read_cell(0, 2, 0).unwrap(), None);

    // A staged edit has no effect on the source file's views.
    assert_eq!(
        workbook.workbook().read_sheet(0).unwrap().rows[0],
        ["2", "", "Old word"]
    );
    let saved = workbook.save_bytes().unwrap();
    let reopened = WorkbookEditor::open(&saved).unwrap();
    assert_eq!(
        reopened.read_cell(0, 0, 2).unwrap().as_deref(),
        Some(literal)
    );
    assert_eq!(
        reopened.read_cell(0, 1, 0).unwrap().as_deref(),
        Some("new row")
    );
    assert_eq!(reopened.read_cell(0, 2, 0).unwrap(), None);
    assert_eq!(reopened.read_cell(1, 0, 0).unwrap().as_deref(), Some("11"));
    assert_eq!(
        reopened.workbook().read_sheet(0).unwrap().rows,
        [
            vec!["5.5", "TRUE", literal],
            vec!["new row"],
            vec!["", "18"],
        ]
    );

    let limits = opc::Limits::new(100, 1 << 20, 1 << 20);
    let mut original_parts = opc::LazyPackage::open(&original, &limits).unwrap();
    let mut saved_parts = opc::LazyPackage::open(&saved, &limits).unwrap();
    for part in [
        UNTOUCHED,
        "xl/media/image.png",
        "xl/_rels/workbook.xml.rels",
    ] {
        assert_eq!(
            original_parts.read(part).unwrap(),
            saved_parts.read(part).unwrap()
        );
    }
    let text = |package: &mut opc::LazyPackage<'_>, part| {
        String::from_utf8(package.read(part).unwrap().unwrap()).unwrap()
    };
    let sheet = text(&mut saved_parts, FIRST_SHEET);
    assert!(sheet.contains(r#"r="A1" s="4""#));
    assert!(sheet.contains(r#"<custom:item custom:value="unchanged"/>"#));
    assert!(!sheet.contains("ss:dimension"));
    let formula = text(&mut saved_parts, SECOND_SHEET);
    assert!(formula.contains("<f>Income!A1*2</f>"));
    assert!(formula.contains("<v>11</v>"));
    let main = text(&mut saved_parts, "xl/workbook.xml");
    assert!(main.contains(r#"calcMode="manual""#));
    assert!(main.contains(r#"fullCalcOnLoad="1""#));
    assert!(main.contains(r#"calcCompleted="0""#));
    let strings = text(&mut saved_parts, "xl/sharedStrings.xml");
    assert!(!strings.contains(" count="));
    assert!(strings.contains(r#"uniqueCount="1""#));
}

#[test]
fn declines_array_formula_saves_without_touching_original_bytes() {
    let original = editable_book(r#" t="array" ref="A1:B2""#);
    let mut workbook = WorkbookEditor::open(&original).unwrap();
    workbook.set_cell(0, 0, 0, CellValue::Number(9.0)).unwrap();
    assert!(matches!(
        workbook.save_bytes(),
        Err(Error::Edit(
            "Array formulas and data tables require a spreadsheet application."
        ))
    ));
    assert_eq!(workbook.workbook().read_sheet(1).unwrap().rows, [["4"]]);
}

fn formula_book(body: &str) -> Vec<u8> {
    let sheet = format!(
        r#"<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><sheetData>{body}</sheetData></worksheet>"#
    );
    opc::rewrite_parts(
        &editable_book(""),
        &opc::Limits::new(100, 8 << 20, 16 << 20),
        [(SECOND_SHEET.to_owned(), sheet.into_bytes())].into(),
    )
    .unwrap()
}

#[test]
fn sessions_keep_positions_and_recalculate_atomic_edits() {
    let bytes = formula_book(
        r#"<row r="1">
    <c r="A1"><f>'Income'!$A$1*2</f><v>4</v></c>
    <c r="B1"><f>IF(A1&gt;4,SUM(A1:A10),0)</f></c>
    <c r="C1"><f>1/0</f></c>
    <c r="D1"><f>A10&gt;1</f></c>
    <c r="E1"><f>AVERAGE(A1:A10)+MIN(A1:A10)+MAX(A1:A10)+COUNT(A1:A10)</f></c>
    <c r="F1"><f>UNKNOWN(A1)</f><v>88</v></c>
    <c r="G1"><f>F1+1</f></c>
    <c r="H1"><f>I1</f></c><c r="I1"><f>H1</f></c>
    </row><row r="10"><c r="A10"><v>90</v></c></row>"#,
    );
    let mut book = WorkbookSession::open(bytes.clone().into()).unwrap();
    let original = book.clone();
    assert_eq!(
        book.row_extents(1)
            .unwrap()
            .keys()
            .copied()
            .collect::<Vec<_>>(),
        [0, 9]
    );
    assert_eq!(book.cell(1, 0, 5).unwrap().state, CellState::Cached);
    assert_eq!(book.cell(1, 0, 6).unwrap().state, CellState::Unavailable);
    assert_eq!(book.cell(1, 0, 7).unwrap().state, CellState::Unavailable);
    assert_eq!(book.cell(1, 2, 1).unwrap().state, CellState::Blank);
    let change = CellEdit {
        sheet: 0,
        row: 0,
        column: 0,
        value: CellValue::Number(3.),
    };
    assert!(
        book.apply(&[change, CellEdit { sheet: 1, ..change }])
            .is_err()
    );
    assert!(book.apply(&[change, change]).is_err());
    assert!(
        book.apply(&[
            change,
            CellEdit {
                row: 2,
                column: 2,
                ..change
            }
        ])
        .is_err()
    );
    assert_eq!(book.draft_cells().count(), 0);
    book.apply(&[
        change,
        CellEdit {
            sheet: 1,
            row: 9,
            value: CellValue::Number(10.),
            ..change
        },
    ])
    .unwrap();
    assert_eq!(book.recalculated_cells(), 4);
    let display = |b: &WorkbookSession, c| b.cell(1, 0, c).unwrap().value.unwrap().text;
    assert_eq!(display(&book, 0), "6");
    assert_eq!(display(&book, 1), "16");
    assert_eq!(display(&book, 2), "#DIV/0!");
    assert_eq!(display(&book, 3), "TRUE");
    assert_eq!(display(&book, 4), "26");
    assert_eq!(book.cell(1, 0, 5).unwrap().state, CellState::Stale);
    assert_eq!(
        book.read_grid(1, 0, 5, 1, 1).unwrap()[0][0]
            .as_ref()
            .unwrap()
            .text,
        "#RECALC!"
    );
    assert_eq!(display(&original, 0), "4");
    assert_eq!(original.save_bytes().unwrap(), bytes);
    let saved = book.save_bytes().unwrap();
    let raw = WorkbookEditor::open(&saved).unwrap();
    for (i, expected) in ["6", "16", "#DIV/0!", "TRUE", "26"].iter().enumerate() {
        assert_eq!(
            raw.cell(1, 0, i as u32)
                .unwrap()
                .saved
                .as_ref()
                .map(|v| v.text.as_str()),
            Some(*expected)
        );
    }
    assert_eq!(raw.read_cell(1, 0, 5).unwrap(), None);
    let reopened = WorkbookSession::open(saved.into()).unwrap();
    assert_eq!(
        reopened.cell(1, 0, 5).unwrap().state,
        CellState::Unavailable
    );
    assert_eq!(
        reopened.cell(1, 0, 0).unwrap().formula.as_deref(),
        Some("'Income'!$A$1*2")
    );
    book.set_cell(1, 4, 4, CellValue::Text("unrelated"))
        .unwrap();
    assert_eq!(book.recalculated_cells(), 0);
}

#[test]
fn large_sparse_session_recalculates_only_the_edited_branch() {
    use std::fmt::Write as _;
    let mut body = String::new();
    for r in 1..=5000 {
        write!(body,r#"<row r="{r}"><c r="A{r}"><v>{r}</v></c><c r="B{r}"><f>A{r}*2</f></c><c r="C{r}"><f>B{r}+1</f></c></row>"#).unwrap();
    }
    let bytes = formula_book(&body);
    let start = std::time::Instant::now();
    let mut book = WorkbookSession::open(bytes.into()).unwrap();
    let opened = start.elapsed();
    let edit = std::time::Instant::now();
    for n in 0..1000 {
        book.set_cell(1, n, 0, CellValue::Number(5.)).unwrap();
        assert_eq!(book.recalculated_cells(), 2);
    }
    eprintln!(
        "15,000 cells indexed in {opened:?}, 1,000 edits in {:?}",
        edit.elapsed()
    );
    assert_eq!(book.cell(1, 999, 2).unwrap().value.unwrap().text, "11");
    assert_eq!(book.cell(1, 4999, 2).unwrap().value.unwrap().text, "10001");
}

#[test]
fn recalculates_dynamic_references_and_preserves_typed_results() {
    let bytes = formula_book(
        r#"<row r="1">
    <c r="A1"><f>INDIRECT(C1)</f><v>999</v></c>
    <c r="B1"><f>SUM(OFFSET(D1,1,0,2,))</f></c>
    <c r="C1" t="inlineStr"><is><t>D2</t></is></c>
    <c r="D1"><v>5</v></c>
    <c r="E1"><f>SUMIF(D1:D3,"&gt;5",F1)</f></c>
    <c r="F1"><v>1</v></c>
    <c r="G1"><f>UPPER(C1)&amp;" &amp; 東京 "&amp;A1</f></c>
    <c r="H1"><f>IF(A1=10,"",NA())</f></c>
    <c r="I1"><f>ISERROR(H1)</f></c>
    <c r="J1"><f>INDIRECT("J1")</f></c>
    <c r="K1"><f>ISREF(OFFSET(D1,1,0))</f></c>
    </row><row r="2"><c r="D2"><f>D1*2</f></c><c r="F2"><v>20</v></c></row>
    <row r="3"><c r="D3"><v>3</v></c><c r="F3"><v>30</v></c></row>"#,
    );
    let mut book = WorkbookSession::open(bytes.into()).unwrap();
    let read = |b: &WorkbookSession, c| b.cell(1, 0, c).unwrap().value.unwrap().text;
    assert_eq!(read(&book, 0), "10");
    assert_eq!(read(&book, 1), "13");
    assert_eq!(read(&book, 4), "20");
    assert_eq!(read(&book, 7), "");
    assert_eq!(read(&book, 8), "FALSE");
    assert_eq!(book.cell(1, 0, 9).unwrap().state, CellState::Unavailable);
    assert_eq!(read(&book, 10), "TRUE");
    book.set_cell(1, 1, 5, CellValue::Number(55.)).unwrap();
    assert_eq!(read(&book, 4), "55");
    let copy = WorkbookSession::open(book.save_bytes().unwrap().into()).unwrap();
    assert_eq!(copy.cell(1, 0, 7).unwrap().saved.unwrap().text, "");
    book.set_cell(1, 0, 2, CellValue::Text("d3")).unwrap();
    book.set_cell(1, 2, 3, CellValue::Number(9.)).unwrap();
    assert_eq!(read(&book, 0), "9");
    assert_eq!(read(&book, 1), "19");
    assert_eq!(read(&book, 4), "85");
    assert_eq!(read(&book, 6), "D3 & 東京 9");
    assert_eq!(read(&book, 7), "#N/A");
    assert_eq!(read(&book, 8), "TRUE");
    let copy = WorkbookSession::open(book.save_bytes().unwrap().into()).unwrap();
    for c in [0, 1, 4, 6, 7, 8, 10] {
        let info = copy.cell(1, 0, c).unwrap();
        assert_eq!(info.saved, info.value);
        assert_eq!(info.value, book.cell(1, 0, c).unwrap().value);
    }
    assert_eq!(copy.cell(1, 0, 7).unwrap().state, CellState::Error);
}

#[test]
fn shared_formulas_keep_absolute_references_and_recalculate_followers() {
    let bytes = formula_book(
        r#"<row r="1"><c r="A1"><v>3</v></c>
    <c r="B1"><f t="shared" si="0" ref="B1:B2">A1*$A$1</f></c></row>
    <row r="2"><c r="A2"><v>7</v></c><c r="B2"><f t="shared" si="0"/></c></row>"#,
    );
    let mut book = WorkbookSession::open(bytes.into()).unwrap();
    let follower = book.cell(1, 1, 1).unwrap();
    assert_eq!(follower.formula.as_deref(), Some("A2*$A$1"));
    assert_eq!(follower.value.unwrap().text, "21");
    book.set_cell(1, 0, 0, CellValue::Number(5.)).unwrap();
    let copy = WorkbookSession::open(book.save_bytes().unwrap().into()).unwrap();
    assert_eq!(copy.cell(1, 0, 1).unwrap().saved.unwrap().text, "25");
    assert_eq!(copy.cell(1, 1, 1).unwrap().saved.unwrap().text, "35");
}

#[test]
fn branches_skip_unused_cycles_and_subtotals_skip_nested_results() {
    let book = WorkbookSession::open(
        formula_book(
            r#"<row r="1">
    <c r="A1"><v>6</v></c>
    <c r="B1"><f>IF(FALSE,B1+1,CHOOSE(2,B1*3,7))</f></c>
    <c r="C1"><f>SUBTOTAL(9,A1:A3)</f></c>
    <c r="D1"><f>SUBTOTAL(109,A1:A3)</f></c>
    <c r="E1"><f>ISERROR(IF(#N/A,1,2))</f></c>
    </row><row r="2" hidden="1"><c r="A2"><v>4</v></c></row>
    <row r="3"><c r="A3"><f>SUBTOTAL(9,A1:A2)</f></c></row>"#,
        )
        .into(),
    )
    .unwrap();
    for (c, value) in [(1, "7"), (2, "10"), (3, "6"), (4, "TRUE")] {
        assert_eq!(book.cell(1, 0, c).unwrap().value.unwrap().text, value);
    }
}
