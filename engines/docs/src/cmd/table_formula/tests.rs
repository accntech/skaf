use std::sync::Arc;

use serde_json::json;
use skaf_docs_model::{Block, CharProps, PartKind, Style, StyleKind};

use super::*;
use crate::{Selection, Session};

fn grid(input: &[&[&str]]) -> Table {
    let width = input.iter().map(|line| line.len()).max().unwrap_or(1);
    let mut sheet = Table::new(input.len(), width, 360.);
    for (row, text) in sheet.rows.iter_mut().zip(input) {
        for (cell, text) in row.cells.iter_mut().zip(*text) {
            *cell = Cell::with_text(text);
        }
    }
    sheet
}

fn scenarios(sheet: &Table, row: usize, column: usize, expected: &[(&str, f64)]) {
    for &(input, value) in expected {
        assert_eq!(evaluate(sheet, row, column, input), Ok(value), "{input}");
    }
}

fn errors(sheet: &Table, row: usize, column: usize, input: &[&str]) {
    for formula in input {
        assert!(evaluate(sheet, row, column, formula).is_err(), "{formula}");
    }
}

#[test]
fn operators_addresses_and_reductions_follow_spreadsheet_order() {
    let sheet = grid(&[&["4", "3", "9"], &["8", "2", "5"], &["", "", ""]]);
    scenarios(
        &sheet,
        2,
        2,
        &[
            ("=B1", 3.),
            ("=r1c2", 3.),
            ("=A1*B2+1", 9.),
            ("=(A1+A2)/2", 6.),
            ("=SUM(R2C2:R1C1)", 17.),
            ("SUM(B2:A1)", 17.),
            ("=AVERAGE(A1:B2)", 4.25),
            ("=MAX(A1:B2)", 8.),
            ("=MIN(A1:B2)", 2.),
            ("=PRODUCT(A1:B2)", 192.),
            ("=C1", 9.),
            ("=SUM(ABOVE)", 14.),
            ("=2^3-(-1)", 9.),
            ("=2^3^2", 512.),
            ("=-+-+2", 2.),
            ("=ROUND(3.5,0)", 4.),
            ("=MOD(10,3)", 1.),
        ],
    );
    errors(
        &sheet,
        2,
        2,
        &[
            "=R1C",
            "=RC2",
            "=R[4]C1",
            "=FarSheet R2C1",
            "=DEFINED(R0C1)",
            "=SUM(R1C1:R2C64)",
            "=R999999999999999999999C1",
            "=A0",
            "=1A",
            "=SUM(A1:",
            "=SUM(A1",
            "=A1 A1",
            "=A1/C3",
        ],
    );

    let mut wider = Table::new(2, 28, 400.);
    wider.rows[1].cells[26] = Cell::with_text("72");
    assert_eq!(evaluate(&wider, 0, 27, "aa2"), Ok(72.));
}

#[test]
fn adjacency_skips_initial_text_and_ends_at_the_first_interruption() {
    let sheet = grid(&[
        &["7", "9", "skip", "", "2", "3", "x", "20"],
        &["", "", "", "3", "", "", "", ""],
        &["", "", "", "6", "", "", "", ""],
        &["", "", "", "word", "", "", "", ""],
        &["", "", "", "8", "", "", "", ""],
    ]);
    scenarios(&sheet, 0, 3, &[("=SUM(LEFT)", 16.), ("=SUM(RIGHT)", 5.), ("=SUM(BELOW)", 9.)]);
    scenarios(&sheet, 4, 3, &[("=SUM(ABOVE)", 9.)]);
    let vertical = grid(&[&["1"], &["2"], &[""], &["11"], &[""]]);
    scenarios(&vertical, 4, 0, &[("SUM(ABOVE)", 11.)]);
    scenarios(&vertical, 3, 0, &[("SUM(ABOVE)", 3.)]);
}

#[test]
fn each_grid_span_counts_once_even_when_ranges_start_inside_it() {
    let mut sheet = grid(&[&["37", "12"], &["", ""]]);
    sheet.rows[0].cells[0].props.span = 2;
    assert_eq!(sheet.cols(), 3);
    scenarios(&sheet, 1, 0, &[("SUM(A1:B1)", 37.), ("COUNT(A1:B1)", 1.), ("SUM(A1:C1)", 49.), ("SUM(R1C2:R1C3)", 49.)]);
    sheet.rows[0].props.grid_before = 1;
    scenarios(&sheet, 1, 0, &[("=COUNT(A1:D1)", 2.), ("=SUM(A1:B1)", 37.)]);
}

#[test]
fn signed_results_keep_rounding_and_remainder_precision() {
    let sheet = grid(&[&["0"]]);
    scenarios(
        &sheet,
        0,
        0,
        &[
            ("SIGN(0)", 0.),
            ("SIGN(-0)", 0.),
            ("SIGN(A1)", 0.),
            ("SIGN(6)", 1.),
            ("SIGN(-6)", -1.),
            ("MOD(2^60,3)", 1.),
            ("MOD(-(2^60),3)", 2.),
            ("MOD(2^60,-3)", -2.),
            ("MOD(-9,3)", 0.),
        ],
    );
    errors(&sheet, 0, 0, &["MOD(4,0)", "3/0"]);
    for digits in [2, 15] {
        let formula = format!("=ROUND(1{},{digits})", "0".repeat(300));
        assert_eq!(evaluate(&sheet, 0, 0, &formula), Ok(1e300));
    }
}

#[test]
fn logical_functions_report_comparisons_and_test_only_the_selected_if_branch() {
    let sheet = grid(&[&["8", "word"], &["6", ""]]);
    scenarios(
        &sheet,
        1,
        1,
        &[
            ("=A1>A2", 1.),
            ("=A1<=A2", 0.),
            ("=A1<>A2", 1.),
            ("=A2>=6", 1.),
            ("=A1=8", 1.),
            ("=IF(A1>A2,31,35)", 31.),
            ("=IF(A1<A2,31,35)", 35.),
            ("=IF(A1>A2,1,B1+1)", 1.),
            ("=AND(A1>3,A2>3)", 1.),
            ("=AND(A1>3,A2>7)", 0.),
            ("=OR(A1<3,A2>3)", 1.),
            ("=OR(A1<3,A2<3)", 0.),
            ("=NOT(A1<3)", 1.),
            ("=TRUE", 1.),
            ("=FALSE()", 0.),
            ("DEFINED(A1)", 1.),
            ("DEFINED(B1)", 0.),
            ("DEFINED(B2)", 0.),
            ("IF(DEFINED(B2),B2,17)", 17.),
            ("DEFINED(10^180 * 10^180)", 0.),
            ("IF(DEFINED(PRODUCT(10^200,10^200)),1,9)", 9.),
            ("DEFINED(10^90 * 10^90)", 1.),
        ],
    );
    errors(&sheet, 1, 1, &["=IF(A1<A2,1,B1+1)", "=TRUE(1)", "=IF(1,2)", "=AND()", "=SUM()", "=SUM"]);
    let chain = evaluate(&sheet, 0, 0, "=A1<A2<1").unwrap_err();
    assert_eq!(chain, failure("syntax error: extra characters follow the formula"));
    assert!(evaluate(&sheet, 0, 0, "=MEDIAN(ABOVE)").unwrap_err().to_string().contains("MEDIAN"));
}

#[test]
fn table_reads_and_parse_nesting_obey_the_document_limits() {
    let small = grid(&[&["4", "8", "12"], &["16", "20", "24"], &["", "", ""]]);
    let clamped = format!("=SUM({})", ["A1:BK32767"; 40].join(","));
    assert!(clamped.len() <= MAX_FORMULA);
    assert_eq!(evaluate(&small, 2, 0, &clamped), Ok(84. * 40.));
    let mut large = Table::new(1000, 10, 400.);
    large.rows[0].cells[0] = Cell::with_text("2");
    for (count, correct) in [(10, Ok(20.)), (11, Err(failure("Formula too complex")))] {
        let formula = format!("=SUM({})", vec!["A1:J1000"; count].join(","));
        assert_eq!(evaluate(&large, 0, 1, &formula), correct);
        if count == 11 {
            assert_eq!(evaluate_field(&large, 0, 1, &formula).unwrap_err().to_string(), "Formula too complex");
        }
    }
    for prefix in ["(".repeat(64), "1^".repeat(40), "+".repeat(40), "-+".repeat(20)] {
        assert!(evaluate(&small, 2, 0, &format!("={prefix}1")).unwrap_err().to_string().contains("nested too deeply"));
    }
    assert!(evaluate(&small, 2, 0, &"1+".repeat(260)).unwrap_err().to_string().contains("longer than 512"));
}

#[test]
fn locale_amounts_keep_valid_grouping_currency_exponents_and_accounting_signs() {
    let english = Some("en-US");
    let german = Some("de-DE");
    for text in ["1,5", "190,00", "1,2,3", "1.234,50", "0,125", "1,2 34", "1,25e3", "1e1,5", "1,2,345"] {
        assert_eq!(parse_number(text, english), None, "{text}");
    }
    for (text, language, value) in [
        ("1,234", english, 1234.),
        ("1,234.50", german, 1234.5),
        ("1,234e2", english, 123400.),
        ("৳1,234", english, 1234.),
        ("-৳1,234", english, -1234.),
        ("1,23,456", Some("en-IN"), 123456.),
        ("৳12,34,567.50", english, 1234567.5),
        ("1,5", german, 1.5),
        ("190,00", german, 190.),
        ("1,234", german, 1.234),
        ("$1,200", None, 1200.),
        ("B/. 1,234.50", None, 1234.5),
        ("1,234.50 B/.", None, 1234.5),
        ("(B/. 1,234.50)", None, -1234.5),
        (" 12% ", None, 12.),
        ("(5)", None, -5.),
        ("3,50", Some("pl-PL"), 3.5),
    ] {
        assert_eq!(parse_number(text, language), Some(value), "{text} {language:?}");
    }
    for invalid in ["B/.1,234.50", "1/.5", "x9", "1a", "inf", ""] {
        assert_eq!(parse_number(invalid, None), None, "{invalid}");
    }
}

#[test]
fn a_cells_run_language_takes_precedence_over_the_editor_locale() {
    let mut context = Document::new();
    for (lang, fallback, values, expected_sum, expected_count) in
        [("es-PA", "pl-PL", ["B/. 2,678.50", "(B/. 2,678.50)", ""], 0., 2.), ("pl-PL", "en-US", ["B/. 1 467,50", "", ""], 1467.5, 1.)]
    {
        Arc::make_mut(&mut context.styles).default_chr.lang = Some(lang.into());
        let cells = grid(&[&[values[0]], &[values[1]], &[values[2]]]);
        for (formula, expected) in [("SUM(ABOVE)", expected_sum), ("COUNT(ABOVE)", expected_count)] {
            assert_eq!(evaluate_with(&cells, Some(&context), Some(fallback), 2, 0, formula), Ok(expected));
        }
    }
}

#[test]
fn numeric_pictures_preserve_sign_position_literals_sections_and_rounding() {
    for (value, picture, output) in [
        (2222.5, "#,##0.00", "2,222.50"),
        (0.356, "0%", "36%"),
        (4., "#.##", "4"),
        (0.25, "0.0", "0.3"),
        (-7., "$#,##0", "-$7"),
        (-7., "$#,##0.00;($#,##0.00)", "($7.00)"),
        (0., "0.00;-;nothing", "nothing"),
        (4., "000", "004"),
        (-0.001, "0.00", "0.00"),
        (-11., "-##", "-11"),
        (35., "-##", " 35"),
        (0., "-0", " 0"),
        (11., "+##", "+11"),
        (-11., "+##", "-11"),
        (0., "+0", " 0"),
        (-0.001, "+0.00", " 0.00"),
        (-7., "$-0", "$-7"),
        (-7., "0;(-0)", "(-7)"),
        (2.375, "##0.00 'in tax'", "2.38 in tax"),
        (14., "'Item 0' 0", "Item 0 14"),
        (0.5, "0.0 '% stored'", "0.5 % stored"),
        (5., "'-+' 0", "-+ 5"),
        (-4., "0 'a;b';(0)", "(4)"),
        (8., "0 'unclosed", "8 unclosed"),
    ] {
        assert_eq!(format_picture(value, picture), output, "{value} {picture}");
    }
}

#[test]
fn picture_slots_distinguish_digits_and_decimal_points_from_text() {
    for (value, pattern, expected) in [
        (543_781., "x##", "781"),
        (0.375, "0.00x", "0.375"),
        (0.75, ".x", ".8"),
        (7_839_123., "x,##0", "9,123"),
        (7., "Tax $0.00", "Tax $7.00"),
        (8439., "x", "9"),
        (8439., "$x", "$9"),
        (8439., "000x", "9"),
        (7., "000x", "7"),
        (7., "x00", "07"),
        (7., "Max", "Max"),
        (2789.5, "Rs.#,##0.00", "Rs.2,789.50"),
        (-2789.5, "Rs.#,##0.00", "-Rs.2,789.50"),
        (7., "No.0", "No.7"),
        (0.5, ".00", ".50"),
        (0.75, "$.x", "$.8"),
    ] {
        assert_eq!(format_picture(value, pattern), expected, "{value} {pattern}");
    }
}

fn field_scenarios(cells: &Table, examples: &[(&str, &str)]) {
    for &(code, expected) in examples {
        let actual = evaluate_field(cells, cells.rows.len() - 1, 0, code).unwrap_or_else(|error| panic!("{code}: {error}"));
        assert_eq!(actual, expected, "{code}");
    }
}

#[test]
fn field_switches_handle_pictures_words_and_integer_range_limits() {
    let cells = grid(&[&["650", "1.5"], &["1234.5", "-1"], &["", ""]]);
    assert_eq!(split_switch(r#"=B2 \# "0.00""#), ("=B2", Some(r#"\# "0.00""#)));
    assert_eq!(split_switch("=B2"), ("=B2", None));
    assert_eq!(split_switch(r"=B2 \* Lower \# 0"), ("=B2", Some(r"\* Lower \# 0")));
    field_scenarios(
        &cells,
        &[
            (r##"=A2 \# "#,##0.00""##, "1,234.50"),
            ("=A2", "1234.50"),
            (r"=A2 \# 0", "1235"),
            (r"=A2 \#0.0", "1234.5"),
            (r#"=A2 \#"0.0""#, "1234.5"),
            (r#"=A2 \# """#, "1234.50"),
            (r#"=A2/100 \#"$0.00 'recorded'""#, "$12.35 recorded"),
            (r"=A1 \* CardText", "six hundred fifty"),
            (r"=A1 \* CardText \* Caps", "Six Hundred Fifty"),
            (r"=A1 \* OrdText \* FirstCap", "Six hundred fiftieth"),
            (r"=A1 \* roman", "dcl"),
            (r"=A1 \* MERGEFORMAT", "650"),
            (r##"=A1 \# "#,##0.00" \* MERGEFORMAT"##, "650.00"),
            (r"=A1 \* MERGEFORMAT \# 0.0", "650.0"),
            (r#"=A1 \# "0 \* CardText units""#, r"650 \* CardText units"),
            (r"=B1 \* CardText", "1.50"),
            (r"=A1-660 \* CardText", "-10"),
            (r"=A1*1540 \* CardText", "1001000"),
            (r"=A1*1540 \* OrdText \* Upper", "1001000"),
            (r"=A1*77 \* roman", "50050"),
            (r"=A1-A1 \* roman", "0"),
            (r"=A1+140 \* alphabetic", "790"),
            (r"= 8.25+2.5 \* DollarText \* Upper", "TEN AND 75/100"),
            (r"=10.75 \* DollarText", "ten and 75/100"),
            (r"=A1 \* DollarText \* FirstCap", "Six hundred fifty and 00/100"),
            (r"=0.999 \* DollarText", "one and 00/100"),
            (r"=A1 \* Hex", "28A"),
            (r"=A1 \* Hex \* Lower", "28a"),
            (r"=A1*0 \* Hex", "0"),
            (r"=B2 \* DollarText", "-1"),
            (r"=B2 \* Hex", "-1"),
            (r"=B1 \* Hex", "1.50"),
            (r"=A1*1540 \* DollarText", "1001000"),
            (r"=A1 \* ArabicDash", "- 650 -"),
        ],
    );
}

const INCOME: &str = "Gross_Unit";
const LABEL: &str = "Estimate_Text";

fn position_in(story: StoryRef, row: u32, column: u32, offset: usize) -> Pos {
    Pos::new(story, Path(vec![0, row, column, 0]), offset)
}

fn mark_range(document: &mut Document, start: &Pos, end: &Pos, name: &str) {
    let props = CharProps::default();
    document.insert_object(end, InlineObject::BookmarkEnd { name: name.into() }, &props).unwrap();
    document.insert_object(start, InlineObject::BookmarkStart { name: name.into() }, &props).unwrap();
}

fn report(number: &str) -> Document {
    let mut document = Document::from_text("Report narrative");
    let table = grid(&[&[number, "unknown", "", "", "", "", ""]]);
    document.body.insert(0, Arc::new(Block::Grid(table)));
    for (column, name) in [(0, INCOME), (1, LABEL)] {
        let start = position_in(StoryRef::Body, 0, column, 0);
        let end = Pos { off: document.para_at(&start).unwrap().len(), ..start.clone() };
        mark_range(&mut document, &start, &end, name);
    }
    document
}

fn first_grid(document: &Document) -> &Table {
    document.table(StoryRef::Body, &Path::top(0)).unwrap()
}

fn formula_field(instruction: &str, cache: &str, locked: bool) -> InlineObject {
    InlineObject::Field { instr: instruction.into(), result: cache.into(), locked, dirty: true, code: false, form: String::new() }
}

fn roundtrip(document: &Document) -> Document {
    let bytes = crate::io::save_bytes("amounts.docx", document).unwrap();
    crate::io::open_bytes("amounts.docx", &bytes).unwrap()
}

#[test]
fn named_cells_take_the_document_language_then_the_editor_fallback() {
    let mut document = report("3,75");
    let calculate = |doc: &Document, expression| evaluate_with(first_grid(doc), Some(doc), Some("pl-PL"), 0, 2, expression);
    for expression in ["=gross_unit*2", "=A1*2"] {
        assert!(calculate(&document, expression).is_err());
    }

    Arc::make_mut(&mut document.styles).default_chr.lang = None;
    for (expression, value) in [
        ("=gross_unit*2", 7.5),
        ("=DEFINED(Gross_Unit)", 1.),
        ("=DEFINED(unlisted_total)", 0.),
        ("=DEFINED(estimate_text)", 0.),
        ("=SUM(A1:B1)", 3.75),
    ] {
        assert_eq!(calculate(&document, expression), Ok(value));
    }
    for expression in ["=estimate_text+1", "=SUM(gross_unit:B1)"] {
        assert!(calculate(&document, expression).is_err());
    }
    assert_eq!(evaluate_with(first_grid(&document), Some(&document), Some("pl-PL"), 0, 0, "=DEFINED(gross_unit)"), Ok(0.));
}

#[test]
fn operand_language_uses_visible_runs_behind_control_markers() {
    for stored_as_field in [false, true] {
        let mut document = report(if stored_as_field { "" } else { " 2,75" });
        Arc::make_mut(&mut document.styles).upsert(Style {
            id: "CurrencyOperand".into(),
            name: "Currency Operand".into(),
            kind: StyleKind::Character,
            chr: CharProps { lang: Some("pl-PL".into()), ..Default::default() },
            ..Default::default()
        });
        let start = position_in(StoryRef::Body, 0, 0, OBJ.len_utf8());
        let props = CharProps { style: Some("CurrencyOperand".into()), ..Default::default() };
        let end = if stored_as_field {
            document.insert_object(&start, formula_field("=11/4", "2,75", true), &props).unwrap()
        } else {
            let end = start.off + " 2,75".len();
            document
                .para_mut(start.story, &start.path)
                .unwrap()
                .format(start.off + 1, end, &|format| {
                    format.style.clone_from(&props.style);
                })
                .unwrap();
            Pos { off: end, ..start.clone() }
        };
        mark_range(&mut document, &start, &end, "InnerTag");
        let between = Pos { off: end.off + 2 * OBJ.len_utf8(), ..end };
        let selected = document.copy_range(&start, &between);
        assert_eq!(selected.plain_text(), if stored_as_field { "2,75" } else { " 2,75" });
        assert_eq!(crate::cmd::para_lang(&document, selected.blocks[0].as_para().unwrap()).as_deref(), Some("en-US"));

        let mut editor = Session::new(document);
        for (column, expression, result) in [(2, "=gross_unit*2", "5.50"), (3, "=DEFINED(gross_unit)", "1")] {
            editor.sel = Selection::caret(position_in(StoryRef::Body, 0, column, 0));
            assert_eq!(editor.run("table.formula", &json!({ "formula": expression })).unwrap()["result"], result);
        }
    }

    let mut document = report("4,25");
    let start = position_in(StoryRef::Body, 0, 0, OBJ.len_utf8());
    let end = Pos { off: start.off + "4,25".len(), ..start.clone() };
    document.para_mut(start.story, &start.path).unwrap().format(start.off, end.off, &|props| props.lang = Some("pl-PL".into())).unwrap();
    assert_eq!(document.copy_range(&start, &end).plain_text(), "4,25");
    assert_eq!(crate::cmd::para_lang(&document, document.para_at(&start).unwrap()).as_deref(), Some("en-US"));
    assert_eq!(evaluate_with(first_grid(&document), Some(&document), Some("en-US"), 0, 2, "=gross_unit*2"), Ok(8.5));
}

fn add_field(document: &mut Document, mut position: Pos, code: &str, cached: &str, locked: bool) {
    position.off = document.para_at(&position).unwrap().len();
    document.insert_object(&position, formula_field(code, cached, locked), &CharProps::default()).unwrap();
}

fn expect_field(document: &Document, position: &Pos, code: &str, answer: &str, still_dirty: bool) {
    let paragraph = document.para_at(position).unwrap();
    let Some(InlineObject::Field { instr, result, dirty, .. }) = paragraph.objects.last() else { panic!("A formula field should appear here") };
    assert_eq!(instr, code);
    assert_eq!(result, answer, "{code}");
    assert_eq!(*dirty, still_dirty, "{code}");
}

#[test]
fn docx_fields_recalculate_cell_references_and_bookmarks_without_rewriting_instructions() {
    for (mut document, row, first, expected) in [
        (
            report("31"),
            0,
            2,
            vec![
                ("=DEFINED(gross_unit)", "1"),
                ("=DEFINED(missing_name)", "0"),
                ("=DEFINED(estimate_text)", "0"),
                ("=ROUND(GROSS_UNIT,0)*2", "62"),
                ("=A1+1", "32"),
            ],
        ),
        (
            {
                let mut doc = Document::from_text("Narrative");
                let table = grid(&[&["4", "3", "9", "0"], &["8", "2", "5", "0"], &["", "", "", ""]]);
                doc.body.insert(0, Arc::new(Block::Grid(table)));
                doc
            },
            2,
            0,
            vec![("=r1c2", "3"), ("=B1", "3"), ("=SUM(R1C1:R2C2)", "17"), ("=SUM(A1:B2)", "17")],
        ),
    ] {
        let addresses = (first..).map(|column| position_in(StoryRef::Body, row, column, 0)).take(expected.len()).collect::<Vec<_>>();
        for (address, &(code, _)) in addresses.iter().zip(&expected) {
            add_field(&mut document, address.clone(), code, "old", false);
        }
        let mut editor = Session::new(roundtrip(&document));
        for (address, &(code, _)) in addresses.iter().zip(&expected) {
            expect_field(&editor.doc, address, code, "old", true);
        }
        editor.run("references.updateFields", &json!({ "all": true })).unwrap();
        for document in [&editor.doc, &roundtrip(&editor.doc)] {
            for (address, &(code, answer)) in addresses.iter().zip(&expected) {
                expect_field(document, address, code, answer, false);
            }
        }
    }
}

#[test]
fn header_formulas_find_their_own_cells_and_skip_locked_updates() {
    let mut document = report("31");
    let header_table = Arc::new(Block::Grid(grid(&[&["", "", ""]])));
    let header = document.add_part(PartKind::Header, vec![header_table]);
    document.last_section.headers.default = Some(header);
    let story = StoryRef::part(header);
    let mut editor = Session::new(document);
    editor.sel = Selection::caret(position_in(story, 0, 0, 0));
    assert_eq!(editor.run("table.formula", &json!({ "formula": "=DEFINED(gross_unit)" })).unwrap()["result"], "1");
    let seeded = [
        (story, 1, "=A1+1", "old", "2", false),
        (story, 2, "=A1+1", "locked", "locked", true),
        (StoryRef::Body, 0, "=DEFINED(gross_unit)", "old", "0", false),
        (StoryRef::Body, 2, "=gross_unit+1", "old", "32", false),
    ];
    for (story, column, code, cached, _, locked) in seeded {
        add_field(&mut editor.doc, position_in(story, 0, column, 0), code, cached, locked);
    }
    editor.run("references.updateFields", &json!({ "all": true })).unwrap();
    let header_cell = editor.doc.para_at(&position_in(story, 0, 0, 0)).unwrap();
    assert!(matches!(header_cell.objects.last(), Some(InlineObject::Field { result, dirty: false, .. }) if result == "1"));
    for (story, column, code, _, result, locked) in seeded {
        expect_field(&editor.doc, &position_in(story, 0, column, 0), code, result, locked);
    }
}

#[test]
fn lazy_branches_do_not_consume_other_calls_arguments_or_read_both_results() {
    let cells = grid(&[&["9", "3", ""]]);
    scenarios(
        &cells,
        0,
        2,
        &[
            ("IF(A1, SUM(1, 2, 3, IF(0, 1/0, B1), 5), DEFINED(2,3))", 14.),
            ("IF(0, IF(2, 3), DEFINED(SUM(A1:B1)))", 1.),
            ("DEFINED(IF(0, 12, 1/0))", 0.),
        ],
    );
    errors(&cells, 0, 2, &["IF(0, 1, 2, 3)", "DEFINED(1,2)"]);
}
