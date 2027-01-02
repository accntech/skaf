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
            <bookViews><workbookView activeTab="0" firstSheet="1"/></bookViews>
            <sheets><sheet name="Income" sheetId="1" r:id="first"/>
            <sheet name="Output" sheetId="2" r:id="second"/>
            <sheet name="Untouched" sheetId="3" r:id="untouched"/></sheets>
            <definedNames>
                <definedName name="Totals">'Output'!$A$1:$B$4</definedName>
                <definedName name="Local" localSheetId="0">$B$2</definedName>
                <definedName name="Dynamic">OFFSET(Income!$A$1,0,0)</definedName>
                <definedName name="Hidden" hidden="1">Income!$A$1</definedName>
            </definedNames>
            <calcPr calcId="191029" calcMode="auto" fullCalcOnLoad="0" />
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
    assert!(main.contains(r#"calcMode="auto""#));
    assert!(main.contains(r#"fullCalcOnLoad="1""#));
    assert!(main.contains(r#"calcCompleted="0""#));
    let strings = text(&mut saved_parts, "xl/sharedStrings.xml");
    assert!(!strings.contains(" count="));
    assert!(strings.contains(r#"uniqueCount="1""#));
}

#[test]
fn saves_fixed_array_results_without_touching_original_bytes() {
    let original = editable_book(r#" t="array" ref="A1:B2""#);
    let mut workbook = WorkbookEditor::open(&original).unwrap();
    workbook.set_cell(0, 0, 0, CellValue::Number(9.0)).unwrap();
    let saved = workbook.save_bytes().unwrap();
    let copy = WorkbookSession::open(saved.into()).unwrap();
    assert_eq!(copy.cell(1, 0, 0).unwrap().value.unwrap().text, "18");
    assert_eq!(copy.cell(1, 1, 1).unwrap().value.unwrap().text, "18");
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
fn workbook_navigation_reads_static_names_and_searches_current_cells() {
    let mut book = WorkbookSession::open(editable_book("").into()).unwrap();
    assert_eq!(
        book.named_ranges(),
        [
            NamedRange {
                name: "Totals".to_owned(),
                scope: None,
                first_cell: (1, 0, 0),
                last_cell: (1, 3, 1),
            },
            NamedRange {
                name: "Local".to_owned(),
                scope: Some(0),
                first_cell: (0, 1, 1),
                last_cell: (0, 1, 1),
            },
        ]
    );
    assert_eq!(
        book.find_cells("income!a1*2", 10),
        [((1, 0, 0), "Income!A1*2".to_owned())]
    );
    book.set_cell(0, 25, 3, CellValue::Text("Quarterly budget"))
        .unwrap();
    assert_eq!(
        book.find_cells("BUDGET", 1),
        [((0, 25, 3), "Quarterly budget".to_owned())]
    );
    book.set_cell(0, 25, 3, CellValue::Blank).unwrap();
    assert!(book.find_cells("budget", 10).is_empty());
}

#[test]
fn unrelated_new_sheet_edits_keep_saved_formula_results() {
    let bytes = formula_book(
        r#"<row r="1">
            <c r="A1"><f>UNKNOWN('Income'!A1)</f><v>88</v></c>
            <c r="B1"><f>A1+1</f><v>89</v></c>
            <c r="C1"><f>SUM(A:A)</f><v>88</v></c>
        </row>"#,
    );
    let mut book = WorkbookSession::open(bytes.into()).unwrap();
    let sheet = book.add_sheet().unwrap();
    book.set_cell(
        sheet,
        0,
        0,
        CellValue::Text("Edit in an appended worksheet"),
    )
    .unwrap();
    for (column, expected) in ["88", "89", "88"].into_iter().enumerate() {
        let cell = book.cell(1, 0, column as u32).unwrap();
        assert_eq!(cell.state, CellState::Cached);
        assert_eq!(cell.value.unwrap().text, expected);
    }
    let reopened = WorkbookSession::open(book.save_bytes().unwrap().into()).unwrap();
    assert_eq!(reopened.cell(1, 0, 1).unwrap().value.unwrap().text, "89");
    assert_eq!(reopened.cell(1, 0, 2).unwrap().value.unwrap().text, "88");

    book.set_cell(0, 0, 0, CellValue::Number(7.)).unwrap();
    assert_eq!(book.cell(1, 0, 0).unwrap().state, CellState::Stale);
    assert_eq!(book.cell(1, 0, 1).unwrap().state, CellState::Stale);
}

#[test]
fn authored_formulas_follow_dependencies_and_survive_save_and_reopen() {
    let mut book = WorkbookSession::open(editable_book("").into()).unwrap();
    let scratch = book.add_sheet().unwrap();
    let formula = format!("{}!A1*2", book.sheet_names()[scratch]);
    book.edit_cell(scratch, 0, 0, CellValue::Formula("=1+2"))
        .unwrap();
    book.edit_cell(1, 0, 0, CellValue::Formula(&formula))
        .unwrap();
    book.edit_cell(scratch, 0, 1, CellValue::Formula("=Output!A1+1"))
        .unwrap();
    let read = |book: &WorkbookSession, sheet, col| book.cell(sheet, 0, col).unwrap();
    assert_eq!(read(&book, scratch, 1).value.unwrap().text, "7");
    book.edit_cell(scratch, 0, 0, CellValue::Formula("=4+5"))
        .unwrap();
    assert_eq!(read(&book, scratch, 1).value.unwrap().text, "19");
    assert_eq!(
        book.formula_positions().collect::<Vec<_>>(),
        [(1, 0, 0), (scratch, 0, 0), (scratch, 0, 1)]
    );
    let mut reopened = WorkbookSession::open(book.save_bytes().unwrap().into()).unwrap();
    assert_eq!(read(&reopened, scratch, 1).saved.unwrap().text, "19");
    assert_eq!(
        read(&reopened, 1, 0).formula.as_deref(),
        Some(formula.as_str())
    );
    assert!(
        reopened
            .edit_cell(scratch, 0, 0, CellValue::Formula("=1+"))
            .is_err()
    );
    assert_eq!(read(&reopened, scratch, 0).value.unwrap().text, "9");
    reopened.edit_cell(scratch, 0, 0, CellValue::Blank).unwrap();
    assert!(read(&reopened, scratch, 0).formula.is_none());
    assert_eq!(read(&reopened, scratch, 1).value.unwrap().text, "1");
    let saved = WorkbookSession::open(reopened.save_bytes().unwrap().into()).unwrap();
    assert!(read(&saved, scratch, 0).formula.is_none());
    assert_eq!(read(&saved, scratch, 1).value.unwrap().text, "1");
}

#[test]
fn formulas_calculate_through_sheet_local_names() {
    let bytes = formula_book(
        r#"<row r="1"><c r="A1"><v>1</v></c><c r="B1"><v>2</v></c>
            <c r="C1"><f>SUM(Totals)+'Income'!Local</f><v>0</v></c></row>
            <row r="2"><c r="B2"><v>3</v></c></row>"#,
    );
    let mut book = WorkbookSession::open(bytes.into()).unwrap();
    book.set_cell(0, 1, 1, CellValue::Number(4.)).unwrap();
    assert_eq!(book.cell(1, 0, 2).unwrap().value.unwrap().text, "10");
    book.set_cell(1, 1, 1, CellValue::Number(8.)).unwrap();
    assert_eq!(book.cell(1, 0, 2).unwrap().value.unwrap().text, "15");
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
fn extended_functions_recalculate_in_workbooks_and_save_typed_results() {
    let bytes = formula_book(
        r#"<row r="1"><c r="A1"><v>3</v></c><c r="B1"><v>5</v></c></row>
        <row r="2"><c r="A2"><v>7</v></c><c r="B2"><v>8</v></c></row>"#,
    );
    let mut book = WorkbookSession::open(bytes.into()).unwrap();
    for (column, formula, expected) in [
        (2, "XLOOKUP(7,A1:A2,B1:B2)", "8"),
        (3, "SUMIFS(B1:B2,A1:A2,\">4\")", "8"),
        (4, "SUM(A:A)", "10"),
        (5, "SUM(A1:A2*B1:B2)", "71"),
        (6, "IFERROR(1/0,INDIRECT(\"R1C2\",FALSE))", "5"),
        (7, "SUM(Income:Sheet2!A1)", "5"),
        (8, "SUM((A1:A2 B2:A2))", "7"),
        (9, "IFERROR(50,J1)", "50"),
    ] {
        let formula = formula.replace("Income:Sheet2", &format!("Income:{}", book.sheet_names()[1]));
        book.edit_cell(1, 0, column, CellValue::Formula(&formula)).unwrap();
        assert_eq!(book.cell(1, 0, column).unwrap().value.unwrap().text, expected, "{formula}");
    }
    book.edit_cell(1, 1, 1, CellValue::Number(20.)).unwrap();
    let copy = WorkbookSession::open(book.save_bytes().unwrap().into()).unwrap();
    for (column, expected) in [(2, "20"), (3, "20"), (4, "10"), (5, "155")] {
        let info = copy.cell(1, 0, column).unwrap();
        assert_eq!(info.value.unwrap().text, expected);
        assert_eq!(info.saved.unwrap().text, expected);
    }
}

#[test]
fn sparse_spills_update_dependents_clear_children_and_report_obstruction() {
    let bytes = formula_book(r#"<row r="1"><c r="F1"><v>3</v></c></row>"#);
    let mut book = WorkbookSession::open(bytes.into()).unwrap();
    book.edit_cell(1, 0, 0, CellValue::Formula("D2+1")).unwrap();
    book.edit_cell(1, 0, 1, CellValue::Formula("ROWS(D1#)")).unwrap();
    book.edit_cell(1, 0, 3, CellValue::Formula("SEQUENCE(F1,1,10)")).unwrap();
    assert_eq!(book.cell(1, 0, 0).unwrap().value.unwrap().text, "12");
    assert_eq!(book.cell(1, 0, 1).unwrap().value.unwrap().text, "3");
    assert_eq!(book.cell(1, 2, 3).unwrap().value.unwrap().text, "12");
    assert!(!book.can_edit_cell(1, 2, 3));
    book.edit_cell(1, 0, 5, CellValue::Number(1.)).unwrap();
    assert_eq!(book.cell(1, 0, 0).unwrap().value.unwrap().text, "1");
    assert_eq!(book.cell(1, 0, 1).unwrap().value.unwrap().text, "1");
    assert_eq!(book.cell(1, 2, 3).unwrap().state, CellState::Blank);
    book.edit_cell(1, 2, 3, CellValue::Text("obstacle")).unwrap();
    book.edit_cell(1, 0, 5, CellValue::Number(3.)).unwrap();
    assert_eq!(book.cell(1, 0, 3).unwrap().value.unwrap().text, "#SPILL!");
    book.edit_cell(1, 2, 3, CellValue::Blank).unwrap();
    assert_eq!(book.cell(1, 2, 3).unwrap().value.unwrap().text, "12");
}

#[test]
fn sparse_aggregate_retries_when_an_array_fills_a_previously_empty_column() {
    let original = formula_book("");
    let mut book = WorkbookSession::open(original.clone().into()).unwrap();
    book.edit_cell(1, 0, 0, CellValue::Formula("SUM(E:E)")).unwrap();
    book.edit_cell(1, 0, 3, CellValue::Formula("SEQUENCE(2,2)")).unwrap();
    assert_eq!(book.cell(1, 0, 0).unwrap().value.unwrap().text, "6");
    if let Some(folder) = std::env::var_os("SKAF_SHEETS_INTEROP_CAPTURE") {
        let folder = std::path::PathBuf::from(folder);
        std::fs::create_dir_all(&folder).unwrap();
        let source = folder.join("original.xlsx");
        std::fs::write(&source, new_workbook().unwrap()).unwrap();
        let mut copy = WorkbookSession::open(std::fs::read(&source).unwrap().into()).unwrap();
        copy.edit_cell(0, 0, 0, CellValue::Formula("SUM(E:E)")).unwrap();
        copy.edit_cell(0, 0, 3, CellValue::Formula("SEQUENCE(2,2)")).unwrap();
        std::fs::write(folder.join("dynamic-array.xlsx"), copy.save_bytes().unwrap()).unwrap();
    }
}

#[test]
fn array_with_empty_first_cell_reports_a_calculated_anchor() {
    let mut book = WorkbookSession::open(new_workbook().unwrap().into()).unwrap();
    book.edit_cell(0, 0, 1, CellValue::Number(3.)).unwrap();
    book.edit_cell(0, 0, 3, CellValue::Formula("TRANSPOSE(A1:B1)")).unwrap();
    assert_eq!(book.cell(0, 0, 3).unwrap().state, CellState::Calculated);
    assert_eq!(book.cell(0, 1, 3).unwrap().value.unwrap().text, "3");
}

#[test]
fn cell_validation_lists_use_live_range_values_and_respect_hidden_arrows() {
    let fixture = editable_book("");
    let bytes = opc::rewrite_parts(
        &fixture,
        &opc::Limits::new(100, 8 << 20, 16 << 20),
        [(SECOND_SHEET.to_owned(), br#"<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main">
          <sheetData><row r="1"><c r="A1"><v>4</v></c></row><row r="2"><c r="A2" t="b"><v>1</v></c></row></sheetData>
          <dataValidations count="3">
            <dataValidation type="list" sqref="C1"><formula1>$A$1:$A$2</formula1></dataValidation>
            <dataValidation type="list" sqref="C2"><formula1>"Red,=literal"</formula1></dataValidation>
            <dataValidation type="list" showDropDown="1" sqref="C3"><formula1>"Hidden"</formula1></dataValidation>
          </dataValidations></worksheet>"#.to_vec())].into(),
    ).unwrap();
    let mut book = WorkbookSession::open(bytes.into()).unwrap();
    assert!(book.validation_list(1, 0, 0).is_none());
    assert_eq!(book.validation_list(1, 2, 2), Some(Vec::new()));
    let list = book.validation_list(1, 0, 2).unwrap();
    assert_eq!(list[0], GridCell { text: "4".into(), kind: CellKind::Number });
    assert_eq!(list[1], GridCell { text: "TRUE".into(), kind: CellKind::Boolean });
    assert_eq!(book.validation_list(1, 1, 2).unwrap()[1], GridCell { text: "=literal".into(), kind: CellKind::Text });
    book.edit_cell(1, 0, 0, CellValue::Number(9.)).unwrap();
    assert_eq!(book.validation_list(1, 0, 2).unwrap()[0].text, "9");
}

#[test]
fn value_filter_preserves_manual_hidden_rows_updates_subtotal_and_round_trips() {
    let fixture = editable_book("");
    let bytes = opc::rewrite_parts(
        &fixture,
        &opc::Limits::new(100, 8 << 20, 16 << 20),
        [(SECOND_SHEET.to_owned(), br#"<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main">
          <sheetData>
            <row r="1"><c r="A1" t="inlineStr"><is><t>Region</t></is></c><c r="C1"><f>SUBTOTAL(109,B2:B4)</f></c></row>
            <row r="2"><c r="A2" t="inlineStr"><is><t>East</t></is></c><c r="B2"><v>5</v></c></row>
            <row r="3"><c r="A3" t="inlineStr"><is><t>West</t></is></c><c r="B3"><v>7</v></c></row>
            <row r="4" hidden="1" ht="19" customHeight="1"><c r="A4" t="inlineStr"><is><t>East</t></is></c><c r="B4"><v>2</v></c></row>
          </sheetData><autoFilter ref="A1:B4"/></worksheet>"#.to_vec())].into(),
    ).unwrap();
    let mut book = WorkbookSession::open(bytes.into()).unwrap();
    assert_eq!(book.auto_filter(1, 0, 0).unwrap().values, ["East", "West"]);
    assert!(book.set_auto_filter(1, 0, 0, Some(&["East".into()]), false).unwrap());
    assert_eq!(book.cell(1, 0, 2).unwrap().value.unwrap().text, "5");
    assert!(book.sheet_layout(1).unwrap().hidden_rows.contains(&2));
    let mut copy = WorkbookSession::open(book.save_bytes().unwrap().into()).unwrap();
    assert_eq!(copy.auto_filter(1, 0, 0).unwrap().selected.unwrap(), ["East"]);
    assert!(copy.set_auto_filter(1, 0, 0, None, false).unwrap());
    assert_eq!(copy.cell(1, 0, 2).unwrap().value.unwrap().text, "12");
    assert_eq!(copy.sheet_layout(1).unwrap().hidden_rows, [3].into());
}

#[test]
fn paste_validation_splits_existing_ranges_and_rebases_cross_workbook_formulas() {
    let source = opc::rewrite_parts(
        &editable_book(""),
        &opc::Limits::new(100, 8 << 20, 16 << 20),
        [(SECOND_SHEET.to_owned(), br#"<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main">
          <sheetData/><dataValidations count="1"><dataValidation type="whole" operator="greaterThan" sqref="A1:B2 D1" showErrorMessage="1"><formula1>C1</formula1></dataValidation></dataValidations></worksheet>"#.to_vec())].into(),
    ).unwrap();
    let mut book = WorkbookSession::open(source.into()).unwrap();
    let original = book.validation_rule(1, 0, 0).unwrap();
    let validation = serde_json::from_slice(&serde_json::to_vec(&original).unwrap()).unwrap();
    assert!(book.paste_validation_rules(1, &[(0, 0, None)]).unwrap());
    let updated = book.save_recovery_base().unwrap();
    let reopened = WorkbookSession::open(updated.into()).unwrap();
    assert!(reopened.validation_rule(1, 0, 0).is_none());
    let remaining = serde_json::to_value(reopened.validation_rule(1, 0, 1)).unwrap();
    assert_eq!(remaining["formulas"][0], "D1");
    assert!(reopened.validation_rule(1, 1, 0).is_some());
    assert!(reopened.validation_rule(1, 0, 3).is_some());
    let mut copy = WorkbookSession::open(new_workbook().unwrap().into()).unwrap();
    let added = copy.add_sheet().unwrap();
    assert!(copy.paste_validation_rules(added, &[(4, 2, Some(validation))]).unwrap());
    let saved = copy.save_bytes().unwrap();
    if let Some(folder) = std::env::var_os("SKAF_LOCAL_PARITY_CAPTURE") {
        let folder = std::path::PathBuf::from(folder);
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join("validation-paste.xlsx"), &saved).unwrap();
    }
    let copied = WorkbookSession::open(saved.into()).unwrap();
    let target = serde_json::to_value(copied.validation_rule(added, 4, 2)).unwrap();
    assert_eq!(target["formulas"][0], "E5");
    assert_eq!(target["attributes"][0], serde_json::json!(["type", "whole"]));
}

#[test]
fn paste_validation_preserves_extended_list_storage_and_other_destinations() {
    let source = opc::rewrite_parts(&editable_book(""), &opc::Limits::new(100, 8 << 20, 16 << 20),
        [(SECOND_SHEET.to_owned(), br#"<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main">
          <sheetData/><extLst><ext uri="{CCE6A557-97BC-4B89-ADB6-D9C93CAAB3DF}" xmlns:x14="http://schemas.microsoft.com/office/spreadsheetml/2009/9/main" xmlns:xm="http://schemas.microsoft.com/office/excel/2006/main">
          <x14:dataValidations count="1"><x14:dataValidation type="list" showErrorMessage="1"><x14:formula1><xm:f>"Red,Green"</xm:f></x14:formula1><xm:sqref>A1:A2</xm:sqref></x14:dataValidation></x14:dataValidations>
          </ext></extLst></worksheet>"#.to_vec())].into(),
    ).unwrap();
    let mut book = WorkbookSession::open(source.into()).unwrap();
    let rule = book.validation_rule(1, 0, 0).unwrap();
    let mut dest = WorkbookSession::open(new_workbook().unwrap().into()).unwrap();
    dest.paste_validation_rules(0, &[(7, 6, Some(rule))]).unwrap();
    let output = dest.save_bytes().unwrap();
    let reopened = WorkbookSession::open(output.into()).unwrap();
    assert_eq!(reopened.validation_list(0, 7, 6).unwrap().iter().map(|cell| cell.text.as_str()).collect::<Vec<_>>(), ["Red", "Green"]);
    book.paste_validation_rules(1, &[(0, 0, None)]).unwrap();
    let source = WorkbookSession::open(book.save_bytes().unwrap().into()).unwrap();
    assert!(source.validation_list(1, 0, 0).is_none());
    assert_eq!(source.validation_list(1, 1, 0).unwrap().len(), 2);
}

#[test]
fn advanced_filters_edit_imported_criteria_and_round_trip_colors_dates_and_icons() {
    let fixture = editable_book("");
    let body = br#"<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><sheetData>
        <row r="1"><c r="A1" t="inlineStr"><is><t>Value</t></is></c><c r="B1" t="inlineStr"><is><t>Group</t></is></c></row>
        <row r="2" hidden="1"><c r="A2"><v>1</v></c><c r="B2" t="inlineStr"><is><t>Keep</t></is></c></row>
        <row r="3"><c r="A3"><v>4</v></c><c r="B3" t="inlineStr"><is><t>Keep</t></is></c></row>
        <row r="4"><c r="A4"><v>8</v></c><c r="B4" t="inlineStr"><is><t>Other</t></is></c></row>
        <row r="5"><c r="A5"><v>45292</v></c><c r="B5" t="inlineStr"><is><t>Other</t></is></c></row>
      </sheetData><autoFilter ref="A1:B5"><filterColumn colId="0"><customFilters><customFilter operator="greaterThan" val="3"/></customFilters></filterColumn></autoFilter>
      <conditionalFormatting sqref="A2:A4"><cfRule type="iconSet" priority="1"><iconSet iconSet="3Arrows"><cfvo type="percent" val="0"/><cfvo type="num" val="3"/><cfvo type="num" val="7"/></iconSet></cfRule></conditionalFormatting></worksheet>"#;
    let source = opc::rewrite_parts(&fixture, &opc::Limits::new(100, 8 << 20, 16 << 20), [(SECOND_SHEET.to_owned(), body.to_vec())].into()).unwrap();
    let mut book = WorkbookSession::open(source.into()).unwrap();
    let hidden = |book: &WorkbookSession| book.sheet_layout(1).unwrap().hidden_rows.clone();
    assert!(matches!(book.auto_filter(1, 0, 0).unwrap().rule, Some(AutoFilterRule::Compare { .. })));
    assert!(book.auto_filter_has_rules(1, 0, 1));
    assert_eq!(book.auto_filter_value(1, 2, 0).as_deref(), Some("4"));
    assert_eq!(
        book.conditional_icons(1, 0, 0..=4).collect::<Vec<_>>(),
        [(1, "3Arrows", 0), (2, "3Arrows", 1), (3, "3Arrows", 2)]
    );
    assert_eq!(hidden(&book), [1].into());
    let icon = AutoFilterRule::Icon { set: "3Arrows".into(), index: Some(1) };
    assert!(book.set_auto_filter_rule(1, 0, 0, Some(icon.clone())).unwrap());
    assert_eq!(hidden(&book), [1, 3, 4].into());
    let mut book = WorkbookSession::open(book.save_bytes().unwrap().into()).unwrap();
    assert_eq!(book.auto_filter(1, 0, 0).unwrap().rule, Some(icon));
    let date = AutoFilterRule::Values { values: Default::default(), blanks: false, dates: vec![FilterDateGroup {
        year: 2024, month: Some(1), day: Some(1), hour: None, minute: None, second: None,
    }] };
    assert!(book.set_auto_filter_rule(1, 0, 0, Some(date.clone())).unwrap());
    assert_eq!(hidden(&book), [1, 2, 3].into());
    let mut book = WorkbookSession::open(book.save_bytes().unwrap().into()).unwrap();
    assert_eq!(book.auto_filter(1, 0, 0).unwrap().rule, Some(date));
    book.format_cells(1, (2, 0), (2, 0), |style| style.fill = Some(0xffaabb)).unwrap();
    let color = AutoFilterRule::Color { fill: true, rgb: 0xffaabb };
    assert!(book.set_auto_filter_rule(1, 0, 0, Some(color.clone())).unwrap());
    assert_eq!(hidden(&book), [1, 3, 4].into());
    let mut book = WorkbookSession::open(book.save_bytes().unwrap().into()).unwrap();
    assert_eq!(book.auto_filter(1, 0, 0).unwrap().rule, Some(color));
    assert!(book.set_auto_filter_rule(1, 0, 0, Some(AutoFilterRule::Ranked { count: 2, bottom: true, percent: false })).unwrap());
    assert_eq!(hidden(&book), [3, 4].into());
    assert!(book.set_auto_filter_rule(1, 0, 0, Some(AutoFilterRule::Dynamic(FilterPeriod::AboveAverage))).unwrap());
    assert_eq!(hidden(&book), [1, 2, 3].into());
    assert!(book.set_auto_filter_rule(1, 0, 0, None).unwrap());
    assert!(hidden(&book).is_empty());
    book.set_auto_filter(1, 0, 1, Some(&["Keep".into()]), false).unwrap();
    book.set_auto_filter_rule(1, 0, 0, Some(AutoFilterRule::Ranked { count: 1, bottom: false, percent: false })).unwrap();
    assert_eq!(hidden(&book), [1, 3, 4].into());
    if let Some(folder) = std::env::var_os("SKAF_LOCAL_PARITY_CAPTURE") {
        let folder = std::path::PathBuf::from(folder);
        std::fs::create_dir_all(&folder).unwrap();
        let mut copy = WorkbookSession::open(include_bytes!("../testdata/worksheet-table-totals.xlsx").as_slice().into()).unwrap();
        copy.set_auto_filter_rule(0, 0, 1, Some(AutoFilterRule::Compare {
            first: FilterCondition { comparison: FilterComparison::Greater, value: "3".into() }, second: None, and: true,
        })).unwrap();
        std::fs::write(folder.join("advanced-filter.xlsx"), copy.save_bytes().unwrap()).unwrap();
    }
}

#[test]
fn toggles_worksheet_filter_on_a_new_workbook_without_losing_pending_values() {
    let mut book = WorkbookSession::open(new_workbook().unwrap().into()).unwrap();
    book.edit_cell(0, 0, 0, CellValue::Text("Amount")).unwrap();
    book.edit_cell(0, 1, 0, CellValue::Number(2.)).unwrap();
    book.edit_cell(0, 2, 0, CellValue::Number(5.)).unwrap();
    let range = CellMerge { first_row: 0, first_col: 0, last_row: 2, last_col: 0 };
    book.toggle_sheet_auto_filter(0, range).unwrap();
    assert_eq!(book.auto_filter(0, 0, 0).unwrap().values, ["2", "5"]);
    book.set_auto_filter(0, 0, 0, Some(&["2".into()]), false).unwrap();
    assert!(book.sheet_layout(0).unwrap().hidden_rows.contains(&2));
    book.toggle_sheet_auto_filter(0, range).unwrap();
    assert!(book.auto_filter(0, 0, 0).is_none());
    assert!(book.sheet_layout(0).unwrap().hidden_rows.is_empty());
    assert_eq!(book.cell(0, 2, 0).unwrap().value.unwrap().text, "5");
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

#[test]
fn parses_styles_formats_layout_merges_and_comments() {
    use crate::{BorderStyle, HorizontalAlign, VerticalAlign};

    let mut package = Writer::new();
    for (name, part) in [
        (
            "_rels/.rels",
            r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
                <Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="xl/workbook.xml"/>
            </Relationships>"#,
        ),
        (
            "[Content_Types].xml",
            r#"<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">
                <Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>
                <Default Extension="xml" ContentType="application/xml"/>
                <Override PartName="/xl/workbook.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml"/>
                <Override PartName="/xl/worksheets/sheet1.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.worksheet+xml"/>
                <Override PartName="/xl/styles.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.styles+xml"/>
                <Override PartName="/xl/comments1.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.comments+xml"/>
            </Types>"#,
        ),
        (
            "xl/workbook.xml",
            r#"<workbook xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships">
                <sheets><sheet name="SFP" sheetId="1" r:id="rId1"/></sheets>
            </workbook>"#,
        ),
        (
            "xl/_rels/workbook.xml.rels",
            r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
                <Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet" Target="worksheets/sheet1.xml"/>
                <Relationship Id="rId2" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/styles" Target="styles.xml"/>
            </Relationships>"#,
        ),
        (
            "xl/styles.xml",
            r###"<styleSheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main">
                <numFmts count="2">
                    <numFmt numFmtId="164" formatCode="#,##0;(#,##0);&quot;-&quot;"/>
                    <numFmt numFmtId="165" formatCode="[$₱-3409]#,##0.00;[Red]([$₱-3409]#,##0.00);&quot;-&quot;"/>
                </numFmts>
                <fonts count="2">
                    <font><sz val="10"/><name val="Times New Roman"/></font>
                    <font><b/><i/><sz val="12"/><color rgb="FF1F4E79"/><name val="Times New Roman"/></font>
                </fonts>
                <fills count="3">
                    <fill><patternFill patternType="none"/></fill>
                    <fill><patternFill patternType="gray125"/></fill>
                    <fill><patternFill patternType="solid"><fgColor rgb="FFF2F2F2"/></patternFill></fill>
                </fills>
                <borders count="2">
                    <border><left/><right/><top/><bottom/></border>
                    <border><top style="thin"/><bottom style="double"><color rgb="FF000000"/></bottom></border>
                </borders>
                <cellXfs count="4">
                    <xf numFmtId="0" fontId="0" fillId="0" borderId="0"/>
                    <xf numFmtId="0" fontId="1" fillId="2" borderId="0" applyFont="1" applyFill="1" applyAlignment="1">
                        <alignment horizontal="center" vertical="center" wrapText="1"/>
                    </xf>
                    <xf numFmtId="164" fontId="0" fillId="0" borderId="1" applyNumberFormat="1" applyBorder="1"/>
                    <xf numFmtId="165" fontId="0" fillId="0" borderId="0" applyNumberFormat="1"/>
                </cellXfs>
            </styleSheet>"###,
        ),
        (
            "xl/worksheets/_rels/sheet1.xml.rels",
            r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
                <Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/comments" Target="../comments1.xml"/>
            </Relationships>"#,
        ),
        (
            "xl/comments1.xml",
            r#"<comments xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main">
                <commentList><comment ref="C2"><text><t>Verified balance</t></text></comment></commentList>
            </comments>"#,
        ),
        (
            "xl/worksheets/sheet1.xml",
            r#"<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main">
                <sheetPr><tabColor rgb="FF107C41"/></sheetPr>
                <sheetViews><sheetView tabSelected="1" showGridLines="0"/></sheetViews>
                <sheetFormatPr defaultColWidth="10" defaultRowHeight="15"/>
                <cols><col min="1" max="1" width="30" customWidth="1"/><col min="4" max="4" hidden="1"/></cols>
                <sheetData>
                    <row r="1" ht="24" customHeight="1">
                        <c r="A1" s="1" t="inlineStr"><is><t>ASSETS</t></is></c>
                    </row>
                    <row r="2">
                        <c r="A2" s="2"/>
                        <c r="B2" s="2"><v>0</v></c>
                        <c r="C2" s="2"><v>144875740</v></c>
                        <c r="E2" s="3"><v>-1250.5</v></c>
                    </row>
                </sheetData>
                <mergeCells count="1"><mergeCell ref="A1:C1"/></mergeCells>
            </worksheet>"#,
        ),
    ] {
        package
            .add(name, part.as_bytes(), Compression::Stored)
            .unwrap();
    }
    let bytes = package.finish().unwrap();
    let mut book = WorkbookSession::open(bytes.into()).unwrap();

    let layout = book.sheet_layout(0).unwrap();
    assert!(!layout.show_gridlines);
    assert_eq!(layout.tab_color, Some(0x107C41));
    assert_eq!(layout.col_width_px(0), 210.0);
    assert_eq!(layout.col_width_px(3), 0.0);
    assert_eq!(layout.row_height_px(0), 32.0);
    assert_eq!(layout.merges.len(), 1);
    assert_eq!(layout.merge_at(0, 1).unwrap().first_col, 0);
    assert_eq!(layout.merge_at(0, 1).unwrap().last_col, 2);
    assert_eq!(book.cell_comment(0, 1, 2), Some("Verified balance"));

    let header_style = book.cell_style(0, 0, 0).unwrap();
    assert_eq!(header_style.font.family.as_deref(), Some("Times New Roman"));
    assert!(header_style.font.bold && header_style.font.italic);
    assert_eq!(header_style.font.color, Some(0x1F4E79));
    assert_eq!(header_style.fill, Some(0xF2F2F2));
    assert_eq!(header_style.alignment.horizontal, HorizontalAlign::Center);
    assert_eq!(header_style.alignment.vertical, VerticalAlign::Center);
    assert!(header_style.alignment.wrap_text);

    // Styled empty cell A2 preserves its accounting borders.
    let empty_styled = book.cell_style(0, 1, 0).unwrap();
    assert_eq!(empty_styled.borders.top.unwrap().style, BorderStyle::Thin);
    assert_eq!(
        empty_styled.borders.bottom.unwrap().style,
        BorderStyle::Double
    );
    assert!(book.formatted_cell(0, 1, 0).unwrap().is_none());

    // Accounting zero dash, grouped thousands, and red negative currency.
    assert_eq!(book.formatted_cell(0, 1, 1).unwrap().unwrap().text, "-");
    assert_eq!(
        book.formatted_cell(0, 1, 2).unwrap().unwrap().text,
        "144,875,740"
    );
    let neg = book.formatted_cell(0, 1, 4).unwrap().unwrap();
    assert_eq!(neg.text, "(₱1,250.50)");
    assert_eq!(neg.format_color, Some(0xCC0000));

    let accounting = book.cell_style(0, 1, 0).unwrap().clone();
    assert!(book.format_cells(0, (0, 0), (0, 1), |style| style.font.bold = false).is_err());
    assert!(book.cell_style(0, 0, 0).unwrap().font.bold);
    book.format_cells(0, (1, 0), (1, 2), |style| style.font.bold = true).unwrap();
    let reopened = WorkbookSession::open(book.save_bytes().unwrap().into()).unwrap();
    let style = reopened.cell_style(0, 1, 0).unwrap();
    assert!(style.font.bold);
    assert_eq!(style.borders, accounting.borders);
    assert_eq!(style.num_fmt, accounting.num_fmt);
    assert_eq!(reopened.formatted_cell(0, 1, 2).unwrap().unwrap().text, "144,875,740");

    let mut commented = reopened;
    commented.edit_cell(0, 1, 2, CellValue::Blank).unwrap();
    let across = CellMerge { first_row: 1, first_col: 1, last_row: 2, last_col: 2 };
    assert!(matches!(
        commented.validate_merge(0, across, MergeMode::Across),
        Err(Error::MergeBlocked(cell)) if cell == "C2"
    ));
}

#[test]
fn formats_formulas_and_blank_cells_in_a_workbook_without_styles() -> Result<(), crate::Error> {
    use crate::{BorderEdge, BorderStyle, HorizontalAlign, VerticalAlign};

    let mut book = WorkbookSession::open(crate::new_workbook()?.into())?;
    book.edit_cell(0, 0, 0, CellValue::Formula("(2+3)/100"))?;
    let before = book.clone();
    assert!(book.format_cells(0, (0, 0), (0, 1), |style| {
        style.font.family = Some("Times New Roman".to_owned());
        style.font.size_pt = Some(16.);
        style.font.underline = true;
        style.font.color = Some(0xff0000);
        style.set_builtin_number_format(9);
        style.fill = Some(0xffff00);
        style.alignment.horizontal = HorizontalAlign::Center;
        style.alignment.vertical = VerticalAlign::Top;
        style.alignment.wrap_text = true;
        style.borders.left = Some(BorderEdge { style: BorderStyle::Thin, color: None });
    })?);
    assert!(before.cell_style(0, 0, 0).is_none());
    assert!(!book.format_cells(0, (0, 0), (0, 1), |style| style.font.underline = true)?);
    let expected = book.cell_style(0, 0, 0).unwrap();
    let base = WorkbookSession::open(book.save_recovery_base()?.into())?;
    assert_eq!(base.cell_style(0, 0, 0), Some(expected));
    assert!(base.cell(0, 0, 0)?.formula.is_none());
    let reopened = WorkbookSession::open(book.save_bytes()?.into())?;
    assert_eq!(reopened.cell_style(0, 0, 0), Some(expected));
    assert_eq!(reopened.cell_style(0, 0, 1), Some(expected));
    assert!(reopened.cell(0, 0, 1)?.value.is_none());
    let formula = reopened.cell(0, 0, 0)?;
    assert_eq!(formula.formula.as_deref(), Some("(2+3)/100"));
    assert_eq!(formula.value.unwrap().text, "0.05");
    assert_eq!(reopened.formatted_cell(0, 0, 0)?.unwrap().text, "5%");
    Ok(())
}

#[test]
fn custom_number_formats_round_trip_reuse_ids_and_keep_values() -> Result<(), Error> {
    const CURRENCY: &str = r#"[$₱-3409]#,##0.000;[Red]([$₱-3409]#,##0.000)"#;
    const PERCENT: &str = "0.000%";
    const FRACTION: &str = "# ?/8";

    let mut book = WorkbookSession::open(new_workbook()?.into())?;
    book.edit_cell(0, 0, 0, CellValue::Number(-1234.5))?;
    book.edit_cell(0, 0, 1, CellValue::Formula("1/8"))?;
    let preview = book.preview_number_format(0, 0, 0, CURRENCY).unwrap();
    assert_eq!(preview.text, "(₱1,234.500)");
    assert_eq!(preview.format_color, Some(0xcc0000));
    assert_eq!(book.preview_number_format(0, 0, 1, PERCENT).unwrap().text, "12.500%");
    assert_eq!(book.preview_number_format(0, 1, 0, PERCENT), None);
    book.format_cells(0, (0, 0), (1, 0), |style| {
        style.font.bold = true;
        style.set_number_format(CURRENCY);
    })?;
    book.format_cells(0, (0, 1), (0, 1), |style| style.set_number_format(PERCENT))?;
    assert_eq!(book.custom_number_formats(), [CURRENCY, PERCENT]);
    assert!(book.format_cells(0, (0, 0), (1, 0), |style| style.set_number_format(r#"0"oops"#)).is_err());

    let mut restored = WorkbookSession::open(book.save_bytes()?.into())?;
    let first = restored.resolved_cell_style(0, 0, 0).unwrap();
    let currency_id = first.num_fmt_id;
    let percent_id = restored.resolved_cell_style(0, 0, 1).unwrap().num_fmt_id;
    assert!(currency_id >= 164 && percent_id >= 164 && currency_id != percent_id);
    assert_eq!(restored.resolved_cell_style(0, 1, 0).unwrap().num_fmt_id, currency_id);
    assert!(first.font.bold);
    assert_eq!(restored.cell(0, 0, 0)?.value.unwrap().text, "-1234.5");
    let formula = restored.cell(0, 0, 1)?;
    assert_eq!(formula.formula.as_deref(), Some("1/8"));
    assert_eq!(formula.value.unwrap().text, "0.125");
    assert_eq!(restored.formatted_cell(0, 0, 0)?.unwrap().text, "(₱1,234.500)");
    assert_eq!(restored.formatted_cell(0, 0, 1)?.unwrap().text, "12.500%");

    restored.format_cells(0, (1, 1), (1, 1), |style| style.set_number_format(CURRENCY))?;
    restored.format_cells(0, (0, 1), (0, 1), |style| style.set_number_format(FRACTION))?;
    let restored = WorkbookSession::open(restored.save_bytes()?.into())?;
    assert_eq!(restored.custom_number_formats(), [CURRENCY, PERCENT, FRACTION]);
    assert_eq!(restored.resolved_cell_style(0, 1, 1).unwrap().num_fmt_id, currency_id);
    let fraction = restored.resolved_cell_style(0, 0, 1).unwrap();
    assert!(fraction.num_fmt_id >= 164 && ![currency_id, percent_id].contains(&fraction.num_fmt_id));
    assert_eq!(restored.formatted_cell(0, 0, 1)?.unwrap().text.trim(), "1/8");
    Ok(())
}

#[test]
fn xlsx_round_trips_cell_orientation_and_indent() -> Result<(), Error> {
    let mut book = WorkbookSession::open(new_workbook()?.into())?;
    let orientations = [
        (TextOrientation::Degrees(45), 45),
        (TextOrientation::Degrees(-45), 135),
        (TextOrientation::Vertical, 255),
        (TextOrientation::Degrees(90), 90),
        (TextOrientation::Degrees(-90), 180),
        (TextOrientation::Degrees(1), 1),
        (TextOrientation::Degrees(-1), 91),
    ];
    for (column, (orientation, _)) in orientations.into_iter().enumerate() {
        let cell = (0, column as u32);
        book.format_cells(0, cell, cell, |style| {
            style.alignment.orientation = orientation;
            style.alignment.set_indent(20);
            style.alignment.wrap_text = true;
        })?;
    }
    assert!(book.format_cells(0, (0, 0), (0, 1), |style| {
        style.alignment.orientation = TextOrientation::Degrees(91);
    }).is_err());
    let bytes = book.save_bytes()?;
    let limits = opc::Limits::new(100, 1 << 20, 1 << 20);
    let mut package = opc::LazyPackage::open(&bytes, &limits)?;
    let styles = package.read("xl/styles.xml")?.unwrap();
    let styles = std::str::from_utf8(&styles).unwrap();
    let mut reopened = WorkbookSession::open(bytes.clone().into())?;
    for (column, (orientation, rotation)) in orientations.into_iter().enumerate() {
        let alignment = reopened.resolved_cell_style(0, 0, column as u32).unwrap().alignment;
        assert_eq!(alignment.orientation, orientation);
        assert_eq!(alignment.indent, 20);
        assert_eq!(alignment.horizontal, HorizontalAlign::Left);
        assert!(alignment.wrap_text);
        assert!(styles.contains(&format!(r#"textRotation="{rotation}""#)));
    }
    reopened.format_cells(0, (0, 0), (0, 0), |style| {
        style.alignment.orientation = TextOrientation::default();
    })?;
    let reopened = WorkbookSession::open(reopened.save_bytes()?.into())?;
    let alignment = reopened.resolved_cell_style(0, 0, 0).unwrap().alignment;
    assert_eq!(alignment.orientation, TextOrientation::default());
    assert_eq!(alignment.indent, 20);
    assert!(alignment.wrap_text);
    Ok(())
}

#[test]
fn merge_and_center_round_trips_without_hiding_cell_contents() -> Result<(), crate::Error> {
    use crate::{CellMerge, CellState, HorizontalAlign};

    let mut initial = WorkbookSession::open(crate::new_workbook()?.into())?;
    initial.edit_cell(0, 0, 0, CellValue::Formula("2+3"))?;
    initial.edit_cell(0, 0, 1, CellValue::Text("Keep this"))?;
    let mut book = WorkbookSession::open(initial.save_bytes()?.into())?;
    let merge = CellMerge { first_row: 0, first_col: 0, last_row: 0, last_col: 2 };
    assert!(matches!(
        book.validate_merge_and_center(0, merge),
        Err(crate::Error::MergeBlocked(cell)) if cell == "B1"
    ));
    assert!(book.merge_and_center(0, merge).is_err());
    assert!(book.sheet_layout(0).unwrap().merges.is_empty());
    assert_eq!(book.cell(0, 0, 1)?.value.unwrap().text, "Keep this");
    book.edit_cell(0, 0, 1, CellValue::Blank)?;
    book.merge_and_center(0, merge)?;
    assert_eq!(book.sheet_layout(0).unwrap().merge_at(0, 2), Some(merge));
    assert!(!book.can_edit_cell(0, 0, 1));
    assert_eq!(book.resolved_cell_style(0, 0, 0).unwrap().alignment.horizontal, HorizontalAlign::Center);
    let overlap = CellMerge { first_row: 0, first_col: 2, last_row: 0, last_col: 3 };
    assert!(book.merge_and_center(0, overlap).is_err());
    let new_sheet = book.add_sheet()?;
    book.merge_and_center(new_sheet, merge)?;
    let recovery = WorkbookSession::open(book.save_recovery_base()?.into())?;
    assert_eq!(recovery.cell(0, 0, 1)?.state, CellState::Blank);
    assert_eq!(recovery.sheet_layout(0).unwrap().merge_at(0, 2), Some(merge));
    let mut reopened = WorkbookSession::open(book.save_bytes()?.into())?;
    assert_eq!(reopened.cell(0, 0, 0)?.formula.as_deref(), Some("2+3"));
    assert_eq!(reopened.sheet_layout(new_sheet).unwrap().merge_at(0, 2), Some(merge));
    reopened.unmerge_cells(0, merge)?;
    reopened.edit_cell(0, 0, 1, CellValue::Text("Separate again"))?;
    let reopened = WorkbookSession::open(reopened.save_bytes()?.into())?;
    assert!(reopened.sheet_layout(0).unwrap().merges.is_empty());
    assert_eq!(reopened.cell(0, 0, 1)?.value.unwrap().text, "Separate again");
    Ok(())
}

#[test]
fn merge_across_keeps_each_row_and_unmerge_selection_preserves_other_merges() -> Result<(), Error> {
    let mut book = WorkbookSession::open(new_workbook()?.into())?;
    let selection = CellMerge { first_row: 0, first_col: 0, last_row: 1, last_col: 2 };
    book.edit_cell(0, 0, 0, CellValue::Text("First row"))?;
    book.edit_cell(0, 1, 0, CellValue::Formula("2+3"))?;
    book.edit_cell(0, 1, 2, CellValue::Text("Second row warning"))?;
    for (row, alignment) in [(0, HorizontalAlign::Left), (1, HorizontalAlign::Right)] {
        book.format_cells(0, (row, 0), (row, 0), |style| {
            style.alignment.horizontal = alignment;
        })?;
    }

    assert!(matches!(
        book.merge_cells(0, selection, MergeMode::Across),
        Err(Error::MergeBlocked(cell)) if cell == "C2"
    ));
    assert!(book.sheet_layout(0).unwrap().merges.is_empty());
    book.edit_cell(0, 1, 2, CellValue::Blank)?;
    assert!(matches!(
        book.validate_merge(0, selection, MergeMode::Cells),
        Err(Error::MergeBlocked(cell)) if cell == "A2"
    ));
    assert!(book.validate_merge(0, CellMerge { last_col: 0, ..selection }, MergeMode::Across).is_err());
    book.merge_cells(0, selection, MergeMode::Across)?;

    let separate = CellMerge { first_row: 3, first_col: 0, last_row: 4, last_col: 1 };
    book.format_cells(0, (3, 0), (3, 0), |style| style.alignment.horizontal = HorizontalAlign::Right)?;
    book.merge_cells(0, separate, MergeMode::Cells)?;
    let mut reopened = WorkbookSession::open(book.save_bytes()?.into())?;
    let layout = reopened.sheet_layout(0).unwrap();
    for row in 0..=1 {
        assert_eq!(layout.merge_at(row, 2), Some(CellMerge { first_row: row, last_row: row, ..selection }));
    }
    assert_eq!(layout.merge_at(4, 1), Some(separate));
    for (row, alignment) in [(0, HorizontalAlign::Left), (1, HorizontalAlign::Right), (3, HorizontalAlign::Right)] {
        assert_eq!(reopened.resolved_cell_style(0, row, 0).unwrap().alignment.horizontal, alignment);
    }
    assert_eq!(reopened.cell(0, 0, 0)?.value.unwrap().text, "First row");
    assert_eq!(reopened.cell(0, 1, 0)?.formula.as_deref(), Some("2+3"));

    let followers = CellMerge { first_col: 1, last_col: 1, ..selection };
    reopened.validate_unmerge_selection(0, followers)?;
    reopened.unmerge_selection(0, followers)?;
    assert!(reopened.validate_unmerge_selection(0, followers).is_err());
    let reopened = WorkbookSession::open(reopened.save_bytes()?.into())?;
    let layout = reopened.sheet_layout(0).unwrap();
    assert_eq!(layout.merges, [separate]);
    assert!(layout.merge_at(1, 1).is_none());
    assert_eq!(layout.merge_at(4, 1), Some(separate));
    assert_eq!(reopened.resolved_cell_style(0, 1, 0).unwrap().alignment.horizontal, HorizontalAlign::Right);
    Ok(())
}

#[test]
fn whole_column_formatting_round_trips_sparse_styles_and_column_properties() -> Result<(), Error> {
    use std::collections::BTreeMap;
    use xml_tree::{El, Local};

    const LAST_ROW: u32 = 1_048_575;
    const SHEET: &str = "xl/worksheets/sheet1.xml";
    let limits = opc::Limits::new(100, 1 << 20, 1 << 20);
    let worksheet = |bytes: &[u8]| -> Result<El, Error> {
        let raw = opc::LazyPackage::open(bytes, &limits)?.read(SHEET)?.unwrap();
        Ok(xml_tree::parse(&raw).unwrap())
    };
    let mut book = WorkbookSession::open(new_workbook()?.into())?;
    book.format_cells(0, (0, 2), (LAST_ROW, 4), |style| style.set_number_format("0.0"))?;
    book.format_cells(0, (1, 3), (1, 3), |style| style.font.italic = true)?;
    book.edit_cell(0, LAST_ROW, 3, CellValue::Number(8.25))?;
    let saved = book.save_bytes()?;
    let mut sheet = worksheet(&saved)?;
    let group = sheet.child_mut(Local("cols")).unwrap().child_mut(Local("col")).unwrap();
    assert_eq!((group.attr("min"), group.attr("max")), (Some("3"), Some("5")));
    group.set_attr("width", 22);
    group.set_attr("outlineLevel", 1);
    sheet.child_mut(Local("sheetData")).unwrap().children.insert(1,
        El::new("row").with_attr("r", 3)
            .with_child(El::new("c").with_attr("r", "D3").with_child(El::new("v").with_text("4.25")))
            .into(),
    );
    let source = opc::rewrite_parts(&saved, &limits, BTreeMap::from([(SHEET.to_owned(), opc::encode_xml(&sheet))]))?;
    let mut book = WorkbookSession::open(source.into())?;
    let before = book.clone();
    assert!(book.format_cells(0, (0, 3), (LAST_ROW, 3), |style| style.font.bold = true)?);
    assert!(!book.format_cells(0, (0, 3), (LAST_ROW, 3), |style| style.font.bold = true)?);
    assert!(book.format_cells(0, (0, 2), (LAST_ROW - 1, 2), |style| style.font.bold = true).is_err());
    assert!(!before.resolved_cell_style(0, LAST_ROW, 3).unwrap().font.bold);
    book.edit_cell(0, 20, 3, CellValue::Number(9.25))?;
    let recovery = WorkbookSession::open(book.save_recovery_base()?.into())?;
    assert!(recovery.resolved_cell_style(0, 20, 3).unwrap().font.bold);
    assert!(recovery.grid_cell(0, 20, 3)?.is_none());

    let saved = book.save_bytes()?;
    let sheet = worksheet(&saved)?;
    let columns = sheet.child(Local("cols")).unwrap().children(Local("col")).collect::<Vec<_>>();
    assert_eq!(columns.len(), 3);
    for (column, number) in columns.into_iter().zip(["3", "4", "5"]) {
        assert_eq!((column.attr("min"), column.attr("max")), (Some(number), Some(number)));
        assert_eq!(column.attr("width"), Some("22"));
        assert_eq!(column.attr("outlineLevel"), Some("1"));
    }
    assert_eq!(sheet.child(Local("sheetData")).unwrap().children(Local("row")).count(), 4);
    let mut reopened = WorkbookSession::open(saved.into())?;
    for row in [1, 2, 20, LAST_ROW] {
        assert!(reopened.cell_style(0, row, 3).unwrap().font.bold);
    }
    assert!(reopened.cell_style(0, 1, 3).unwrap().font.italic);
    assert!(!reopened.resolved_cell_style(0, 800_000, 2).unwrap().font.bold);
    assert_eq!(reopened.formatted_cell(0, LAST_ROW, 3)?.unwrap().text, "8.3");
    let blank_style = reopened.resolved_cell_style(0, 800_000, 3).unwrap();
    assert!(blank_style.font.bold);
    assert_eq!(blank_style.number_format_code(), "0.0");
    reopened.edit_cell(0, 800_000, 3, CellValue::Number(2.5))?;
    let reopened = WorkbookSession::open(reopened.save_bytes()?.into())?;
    assert!(reopened.cell_style(0, 800_000, 3).unwrap().font.bold);
    Ok(())
}

#[test]
fn range_formatting_targets_whole_merges_once() -> Result<(), crate::Error> {
    use crate::CellMerge;
    use std::cell::Cell;

    let mut book = WorkbookSession::open(crate::new_workbook()?.into())?;
    book.merge_and_center(0, CellMerge {
        first_row: 0,
        first_col: 1,
        last_row: 0,
        last_col: 2,
    })?;
    book.format_cells(0, (0, 1), (0, 1), |style| style.font.size_pt = Some(11.))?;
    book.format_cells(0, (0, 3), (0, 3), |style| style.font.size_pt = Some(16.))?;
    let calls = Cell::new(0);
    let update = |style: &mut crate::CellStyle| {
        calls.set(calls.get() + 1);
        style.font.size_pt = style.font.size_pt.map(|size| size + 1.);
        style.font.bold = true;
    };
    assert!(book.format_cells(0, (0, 0), (0, 1), update).is_err());
    assert!(book.format_cells(0, (0, 2), (0, 3), update).is_err());
    assert_eq!(calls.get(), 0);
    assert!(book.resolved_cell_style(0, 0, 0).is_none());
    assert!(book.format_cells(0, (0, 1), (0, 3), update)?);
    assert_eq!(calls.get(), 2);
    let sizes = book.range_cell_styles(0, (0, 1), (0, 3))?
        .map(|style| style.and_then(|style| style.font.size_pt))
        .collect::<Vec<_>>();
    assert_eq!(sizes, [Some(12.), Some(17.)]);

    let reopened = WorkbookSession::open(book.save_bytes()?.into())?;
    assert_eq!(reopened.cell_style(0, 0, 1).unwrap().font.size_pt, Some(12.));
    assert!(reopened.cell_style(0, 0, 2).is_none());
    assert_eq!(reopened.cell_style(0, 0, 3).unwrap().font.size_pt, Some(17.));
    Ok(())
}

#[test]
fn add_sheet_edits_and_round_trips_on_save() {
    let bytes = crate::new_workbook().unwrap();
    let mut book = WorkbookSession::open(bytes.into()).unwrap();
    assert_eq!(book.sheet_names(), ["Sheet1"]);
    let new_idx = book.add_sheet().unwrap();
    assert_eq!(new_idx, 1);
    assert_eq!(book.sheet_names(), ["Sheet1", "Sheet2"]);
    assert!(book.has_cell_grid(1));
    book.set_cell(1, 0, 0, CellValue::Text("New tab cell"))
        .unwrap();
    let saved = book.save_bytes().unwrap();
    let reopened = WorkbookSession::open(saved.into()).unwrap();
    assert_eq!(reopened.sheet_names(), ["Sheet1", "Sheet2"]);
    assert_eq!(
        reopened.cell(1, 0, 0).unwrap().value.unwrap().text,
        "New tab cell"
    );
}

#[test]
fn rename_sheet_validates_names_and_keeps_references_through_save_and_recovery() -> Result<(), Error> {
    let mut book = WorkbookSession::open(editable_book("").into())?;
    let original = book.clone();
    for name in ["", "  ", "output", "HiStOrY", "'Leading", "Trailing'", "Slash/Name", "a\\b", "a?b", "a*b", "a:b", "a[b", "a]b", "bad\u{ffff}", &"x".repeat(32)] {
        assert!(book.rename_sheet(0, name).is_err(), "accepted {name:?}");
    }
    assert_eq!(book.sheet_names(), original.sheet_names());
    assert!(!book.rename_sheet(0, "Income")?);
    assert!(book.rename_sheet(0, &"é".repeat(31))?);
    assert!(book.rename_sheet(0, "Income")?);
    assert!(book.move_sheet(0, 2)?);
    book.edit_cell(0, 0, 1, CellValue::Formula("Income!A1+A1"))?;
    assert!(book.rename_sheet(2, "Team's Income")?);
    assert!(book.rename_sheet(0, "Report")?);
    assert_eq!(book.sheet_names(), ["Report", "Untouched", "Team's Income"]);
    assert_eq!(original.sheet_names(), ["Income", "Output", "Untouched"]);
    assert_eq!(book.cell(0, 0, 0)?.formula.as_deref(), Some("'Team''s Income'!A1*2"));
    assert_eq!(book.cell(0, 0, 1)?.formula.as_deref(), Some("'Team''s Income'!A1+A1"));
    assert_eq!(book.cell(0, 0, 1)?.value.unwrap().text, "6");

    let saved = WorkbookSession::open(book.save_bytes()?.into())?;
    assert_eq!(saved.sheet_names(), book.sheet_names());
    assert_eq!(saved.named_ranges()[0].first_cell, (0, 0, 0));
    assert_eq!(saved.cell(0, 0, 1)?.value.unwrap().text, "6");
    let mut recovery = WorkbookSession::open(book.save_recovery_base()?.into())?;
    recovery.edit_cells(&book.draft_cells().collect::<Vec<_>>())?;
    assert_eq!(recovery.sheet_names(), book.sheet_names());
    assert_eq!(recovery.cell(0, 0, 1)?.value.unwrap().text, "6");
    Ok(())
}

#[test]
fn move_sheet_preserves_formulas_layout_and_recovery_positions() -> Result<(), Error> {
    let mut book = WorkbookSession::open(editable_book("").into())?;
    let extra = book.add_sheet()?;
    book.set_cell(extra, 0, 0, CellValue::Text("Scratch"))?;
    book.set_cell(0, 0, 0, CellValue::Number(7.))?;
    let original = book.clone();

    assert!(book.move_sheet(0, 3)?);
    assert_eq!(
        book.sheet_names(),
        ["Output", "Untouched", "Sheet4", "Income"]
    );
    assert_eq!(
        original.sheet_names(),
        ["Income", "Output", "Untouched", "Sheet4"]
    );
    assert!(!book.move_sheet(3, 3)?);
    assert!(matches!(book.move_sheet(3, 4), Err(Error::SheetIndex(4))));
    assert_eq!(book.cell(0, 0, 0)?.value.unwrap().text, "14");
    assert_eq!(book.formula_positions().next(), Some((0, 0, 0)));
    assert_eq!(book.named_ranges()[0].first_cell, (0, 0, 0));
    assert_eq!(book.named_ranges()[1].scope, Some(3));
    assert!(book.is_merged_follower(3, 2, 2));
    assert!(book.can_edit_cell(2, 2, 2));
    assert_eq!(book.find_cells("scratch", 1)[0].0, (2, 0, 0));

    book.edit_cell(3, 0, 0, CellValue::Number(9.))?;
    book.format_cells(3, (0, 0), (0, 0), |style| style.font.bold = true)?;
    book.edit_cell(0, 0, 1, CellValue::Formula("Income!A1+A1"))?;
    assert_eq!(book.cell(0, 0, 1)?.value.unwrap().text, "27");
    assert!(
        !book
            .cell_style(2, 0, 0)
            .is_some_and(|style| style.font.bold)
    );
    assert!(book.cell_style(3, 0, 0).unwrap().font.bold);
    assert_eq!(book.add_sheet()?, 4);
    assert!(book.move_sheet(4, 1)?);

    let mut recovery = WorkbookSession::open(book.save_recovery_base()?.into())?;
    recovery.edit_cells(&book.draft_cells().collect::<Vec<_>>())?;
    assert_eq!(recovery.sheet_names(), book.sheet_names());
    assert_eq!(recovery.cell(0, 0, 1)?.value.unwrap().text, "27");
    assert_eq!(recovery.cell(3, 0, 0)?.value.unwrap().text, "Scratch");

    let bytes = book.save_bytes()?;
    let saved = WorkbookSession::open(bytes.clone().into())?;
    assert_eq!(
        saved.sheet_names(),
        ["Output", "Sheet5", "Untouched", "Sheet4", "Income"]
    );
    assert_eq!(saved.named_ranges()[1].scope, Some(4));
    assert_eq!(saved.cell(0, 0, 1)?.value.unwrap().text, "27");
    assert!(saved.cell_style(4, 0, 0).unwrap().font.bold);
    let limits = opc::Limits::new(100, 1 << 20, 1 << 20);
    let mut package = opc::LazyPackage::open(&bytes, &limits)?;
    let xml = String::from_utf8(package.read("xl/workbook.xml")?.unwrap()).unwrap();
    assert!(xml.contains(r#"activeTab="4""#) && xml.contains(r#"firstSheet="0""#));
    assert!(xml.contains(r#"name="Income" sheetId="1" r:id="first""#));
    Ok(())
}

#[test]
fn sheet_comments_keep_authors_replies_and_edits_through_recovery() {
    let bytes = include_bytes!("../testdata/cell-comments.xlsx");
    let original = WorkbookSession::open(bytes.as_slice().into()).unwrap();
    let thread = original.cell_comment_thread(0, 5, 3).unwrap();
    assert!(thread.is_thread());
    assert_eq!(thread.root.author.as_deref(), Some("Alex Rivera"));
    assert_eq!(thread.root.text, "Why are desk sales higher in the west region?");
    assert_eq!(thread.root.timestamp.unwrap().year(), 2023);
    assert!(original.can_reply_to_comment(0, 5, 3));
    assert!(thread.replies.is_empty());
    let resolved = original.cell_comment_thread(0, 7, 10).unwrap();
    assert_eq!(resolved.replies[0].text, "Matched the ledger.");
    assert!(!original.can_reply_to_comment(0, 7, 10));
    let note = original.cell_comment_thread(0, 3, 2).unwrap();
    assert_eq!(note.root.author.as_deref(), Some("Alex Rivera"));
    assert!(note.root.timestamp.is_none());
    assert!(original.can_reply_to_comment(0, 3, 2));

    let mut edited = original.clone();
    assert!(edited.edit_cell_comment(0, 5, 3, "Confirm the west region total.").unwrap());
    assert!(edited.reply_to_cell_comment(0, 5, 3, "Two orders arrived in September.").unwrap());
    assert!(edited.reply_to_cell_comment(0, 5, 3, "Cross-checked the _x0020_ code.").unwrap());
    assert!(edited.edit_cell_comment(0, 3, 2, "Checked against the report.").unwrap());
    assert!(edited.has_layout_edits());
    assert!(edited.reply_to_cell_comment(0, 3, 2, "The source matches.").unwrap());
    assert!(edited.reply_to_cell_comment(0, 7, 10, "Invalid reply").is_err());
    assert!(original.cell_comment_thread(0, 5, 3).unwrap().replies.is_empty());

    for saved in [edited.save_bytes().unwrap(), edited.save_recovery_base().unwrap()] {
        let reopened = WorkbookSession::open(saved.into()).unwrap();
        let thread = reopened.cell_comment_thread(0, 5, 3).unwrap();
        assert_eq!(thread.root.text, "Confirm the west region total.");
        assert_eq!(thread.root.author.as_deref(), Some("Alex Rivera"));
        assert_eq!(thread.replies.len(), 2);
        assert_eq!(thread.replies[0].author.as_deref(), Some("Skaf"));
        assert_eq!(thread.replies[1].text, "Cross-checked the _x0020_ code.");
        assert!(thread.replies[0].timestamp.is_some());
        let converted = reopened.cell_comment_thread(0, 3, 2).unwrap();
        assert!(converted.is_thread());
        assert_eq!(converted.root.text, "Checked against the report.");
        assert_eq!(converted.root.author.as_deref(), Some("Alex Rivera"));
        assert_eq!(converted.replies[0].text, "The source matches.");
        assert_eq!(reopened.cell_comment_thread(0, 7, 10).unwrap().replies.len(), 1);
    }
}

#[test]
fn note_replies_create_workbook_parts_and_reopen_with_other_edits() -> Result<(), Error> {
    let bytes = include_bytes!("../testdata/cell-notes.xlsx");
    let mut book = WorkbookSession::open(bytes.as_slice().into())?;
    assert!(book.can_reply_to_comment(0, 3, 2));
    assert!(!book.cell_comment_thread(0, 3, 2).unwrap().is_thread());
    assert!(book.reply_to_cell_comment(0, 3, 2, "Checked the source.")?);
    assert!(book.reply_to_cell_comment(0, 3, 2, "Added the reference.")?);
    book.add_sheet()?;
    book.set_cell(1, 0, 0, CellValue::Text("Summary"))?;
    let saved = book.save_bytes()?;
    let mut package = opc::LazyPackage::open(&saved, &opc::Limits::new(100, 2 << 20, 8 << 20))?;
    let persons = package.rels("xl/workbook.xml")?.list.into_iter()
        .find(|rel| rel.kind() == "person").unwrap();
    let comments = package.rels("xl/worksheets/sheet1.xml")?.list.into_iter()
        .find(|rel| rel.kind() == "threadedComment").unwrap();
    assert_eq!(package.canonical(&persons.target).as_deref(), Some(persons.target.as_str()));
    assert_eq!(package.canonical(&comments.target).as_deref(), Some(comments.target.as_str()));
    let types = String::from_utf8(package.read("[Content_Types].xml")?.unwrap()).unwrap();
    assert!(types.contains(&format!("/{}", persons.target)));
    assert!(types.contains(&format!("/{}", comments.target)));
    let legacy = String::from_utf8(package.read("xl/comments1.xml")?.unwrap()).unwrap();
    assert!(legacy.contains("tc={") && legacy.contains("uid=") && legacy.contains("Source "));
    assert!(legacy.contains("Other note"));

    let mut reopened = WorkbookSession::open(saved.into())?;
    assert_eq!(reopened.sheet_names().len(), 2);
    assert_eq!(reopened.grid_cell(1, 0, 0)?.unwrap().text, "Summary");
    let thread = reopened.cell_comment_thread(0, 3, 2).unwrap();
    assert_eq!(thread.root.author.as_deref(), Some("Alex Rivera"));
    assert_eq!(thread.root.text, "Source verified.");
    assert!(thread.root.timestamp.is_none());
    assert_eq!(thread.replies.len(), 2);
    assert_eq!(thread.replies[0].author.as_deref(), Some("Skaf"));
    assert_eq!(thread.replies[1].text, "Added the reference.");
    let other = reopened.cell_comment_thread(0, 1, 1).unwrap();
    assert!(!other.is_thread());
    assert_eq!(other.root.text, "Other note");
    assert!(reopened.reply_to_cell_comment(0, 3, 2, "Follow-up after reopen.")?);
    let final_book = WorkbookSession::open(reopened.save_bytes()?.into())?;
    assert_eq!(final_book.cell_comment_thread(0, 3, 2).unwrap().replies[2].text, "Follow-up after reopen.");
    Ok(())
}
