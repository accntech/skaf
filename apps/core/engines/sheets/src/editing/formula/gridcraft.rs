//! Evaluate formulas that need Gridcraft's richer syntax or function library.
//! Skaf supplies cell values and keeps control of dependencies and result caches.
use super::{Address, MAX_CELLS, ReadMode, Scalar, VALUE};
use crate::editing::external_links;
use gridcraft_engine::{
    calc::{
        eval::{Evaluator, Host},
        is_known_function,
    },
    core::{CellError, CellRef, MAX_ROWS, RangeRef, Value},
    formula,
    model::DefinedName,
};
pub(in crate::editing) use gridcraft_engine::{formula::Expr, model::Workbook};

const MAX_TEXT_BYTES: usize = 8 << 20;
// Permit a sparse aggregate to cover one whole column. Actual reads still use
// the same cell and text limits as the scalar evaluator.
const MAX_WORK: u64 = 2 * MAX_ROWS as u64;

#[derive(Debug, PartialEq)]
pub(in crate::editing) enum FormulaResult {
    Scalar(Scalar),
    Array {
        rows: usize,
        columns: usize,
        values: Vec<Scalar>,
    },
}

pub(in crate::editing) fn parse(source: &str) -> Option<Expr> {
    let expr = formula::parse(&external_links::normalize_source(source)).ok()?;
    let mut supported = true;
    expr.walk(&mut |node| {
        let unsupported = match node {
            Expr::Call(name, _) => {
                name.starts_with("_xludf.")
                    || matches!(
                        name.as_str(),
                        "WEBSERVICE"
                            | "CUBEKPIMEMBER"
                            | "CUBEMEMBER"
                            | "CUBEMEMBERPROPERTY"
                            | "CUBERANKEDMEMBER"
                            | "CUBESET"
                            | "CUBESETCOUNT"
                            | "CUBEVALUE"
                            | "COPILOT"
                            | "IMAGE"
                            | "PY"
                            | "RTD"
                            | "STOCKHISTORY"
                    )
            }
            Expr::Ref(reference) => match &reference.sheet {
                formula::SheetSel::Named(sheet) => {
                    sheet.contains('[') && !external_links::is_external(sheet)
                }
                formula::SheetSel::Span(first, last) => (!external_links::is_external(first) && first.contains('[')) || (last.contains('[') && !external_links::is_external(first)),
                formula::SheetSel::Current => false,
            },
            Expr::Name(name) => name
                .rsplit_once('!')
                .is_some_and(|(sheet, _)| sheet.contains('[') && !external_links::is_external(sheet)),
            _ => false,
        };
        if unsupported {
            // A registered placeholder for an external service cannot produce
            // a current workbook value. Keep any value from the original file.
            supported = false;
        }
    });
    supported.then_some(expr)
}

pub(in crate::editing) fn evaluate(
    expr: &Expr,
    origin: Address,
    workbook: &Workbook,
    links: &external_links::ExternalLinks,
    now_serial: f64,
    read: &mut dyn FnMut(Address, ReadMode) -> Scalar,
) -> FormulaResult {
    evaluate_tracking_ranges(expr, origin, workbook, links, now_serial, read, &mut |_, _| {})
}

pub(in crate::editing) fn evaluate_tracking_ranges(
    expr: &Expr,
    (sheet, row, column): Address,
    workbook: &Workbook,
    links: &external_links::ExternalLinks,
    now_serial: f64,
    read: &mut dyn FnMut(Address, ReadMode) -> Scalar,
    read_range: &mut dyn FnMut(usize, RangeRef),
) -> FormulaResult {
    if !calls_available(expr, &workbook.names, sheet) {
        return FormulaResult::Scalar(Scalar::Unknown);
    }
    let Some(expr) = external_links::prepare(expr, workbook, links) else {
        return FormulaResult::Scalar(Scalar::Unknown);
    };
    let mut host = FormulaHost {
        workbook,
        links,
        now_serial,
        read,
        read_range,
        random_state: None,
        remaining: MAX_CELLS,
        text_bytes: MAX_TEXT_BYTES,
        incomplete: false,
    };
    let mut evaluator =
        Evaluator::new(&mut host, sheet, CellRef::new(row, column)).with_work(MAX_WORK);
    let value = evaluator.value(&expr);
    if evaluator.is_exhausted() || host.incomplete {
        return FormulaResult::Scalar(Scalar::Unknown);
    }
    match value {
        Value::Array(array) if array.data.len() > MAX_CELLS => {
            FormulaResult::Scalar(Scalar::Unknown)
        }
        Value::Array(array) => {
            let mut bytes = MAX_TEXT_BYTES;
            let mut values = Vec::with_capacity(array.data.len());
            for value in &array.data {
                let scalar = output_scalar(value);
                if scalar == Scalar::Unknown {
                    return FormulaResult::Scalar(Scalar::Unknown);
                }
                let Some(remaining) = bytes.checked_sub(scalar.text_len()) else {
                    return FormulaResult::Scalar(Scalar::Unknown);
                };
                bytes = remaining;
                values.push(scalar);
            }
            FormulaResult::Array {
                rows: array.rows,
                columns: array.cols,
                values,
            }
        }
        Value::Empty => FormulaResult::Scalar(Scalar::Number(0.)),
        value => FormulaResult::Scalar(output_scalar(&value)),
    }
}

pub(in crate::editing) fn calls_available(
    expr: &Expr,
    definitions: &[DefinedName],
    sheet: usize,
) -> bool {
    // A call can use a built-in function, a named Lambda, or a Lambda passed
    // as a parameter or assigned in LET. Keep an imported cache when the call
    // refers to a function the evaluator cannot supply.
    let mut local = Vec::new();
    let mut unresolved = Vec::new();
    expr.walk(&mut |node| {
        if let Expr::Call(name, args) = node {
            match name.as_str() {
                "LET" | "LAMBDA" => {
                    let step = if name == "LET" { 2 } else { 1 };
                    let bindings = &args[..args.len().saturating_sub(1)];
                    local.extend(bindings.iter().step_by(step).filter_map(|arg| {
                        if let Expr::Name(name) = arg {
                            Some(name.trim_start_matches('[').trim_end_matches(']'))
                        } else {
                            None
                        }
                    }));
                }
                _ if !is_known_function(name)
                    && !definitions.iter().any(|item| {
                        item.scope.is_none_or(|scope| scope == sheet)
                            && formula::same_name(&item.name, name)
                    }) =>
                {
                    unresolved.push(name);
                }
                _ => {}
            }
        }
    });
    unresolved.iter().all(|name| {
        local
            .iter()
            .any(|binding| formula::same_name(binding, name))
    })
}

pub(in crate::editing) fn output_scalar(value: &Value) -> Scalar {
    match value {
        Value::Empty => Scalar::Blank,
        Value::Number(number) => Scalar::finite(*number),
        Value::Bool(value) => Scalar::Boolean(*value),
        Value::Text(text) if text.encode_utf16().count() > 32_767 => VALUE,
        Value::Text(text) => Scalar::Text(text.to_string()),
        Value::Error(CellError::Circ) | Value::Array(_) => Scalar::Unknown,
        Value::Error(error) => Scalar::Error(error.as_str()),
    }
}

struct FormulaHost<'a> {
    workbook: &'a Workbook,
    links: &'a external_links::ExternalLinks,
    now_serial: f64,
    read: &'a mut dyn FnMut(Address, ReadMode) -> Scalar,
    read_range: &'a mut dyn FnMut(usize, RangeRef),
    random_state: Option<u64>,
    remaining: usize,
    text_bytes: usize,
    incomplete: bool,
}

impl Host for FormulaHost<'_> {
    fn workbook(&self) -> &Workbook {
        self.workbook
    }

    fn cell_value(&mut self, sheet: usize, cell: CellRef) -> Value {
        if self.incomplete || self.remaining == 0 {
            self.incomplete = true;
            return Value::Error(CellError::Calc);
        }
        self.remaining -= 1;
        let value = if let Some(source) = self.workbook.sheet(sheet)
            && external_links::is_external(&source.name)
        {
            source
                .cell(cell)
                .map_or_else(|| if self.links.complete_sheet(&source.name) { Scalar::Blank } else { Scalar::Unknown },
                    |cached| output_scalar(&cached.value))
        } else {
            (self.read)((sheet, cell.row, cell.col), ReadMode::Normal)
        };
        let Some(bytes) = self.text_bytes.checked_sub(value.text_len()) else {
            self.incomplete = true;
            return Value::Error(CellError::Calc);
        };
        self.text_bytes = bytes;
        match value {
            Scalar::Number(number) => Value::number(number),
            Scalar::Boolean(value) => Value::Bool(value),
            Scalar::Blank => Value::Empty,
            Scalar::Text(text) => Value::from(text),
            Scalar::Error(error) => CellError::parse(error).map_or_else(
                || {
                    self.incomplete = true;
                    Value::Error(CellError::Calc)
                },
                Value::Error,
            ),
            Scalar::Unknown => {
                self.incomplete = true;
                Value::Error(CellError::Calc)
            }
        }
    }

    fn range_values(&mut self, sheet: usize, range: RangeRef) -> Vec<Value> {
        if self
            .workbook
            .sheet(sheet)
            .is_some_and(|metadata| !external_links::is_external(&metadata.name))
        {
            (self.read_range)(sheet, range);
        }
        if self.incomplete || range.count() > self.remaining as u64 {
            self.incomplete = true;
            return Vec::new();
        }
        range
            .iter()
            .map(|cell| self.cell_value(sheet, cell))
            .collect()
    }

    fn spill_range(&mut self, sheet: usize, anchor: CellRef) -> Option<RangeRef> {
        self.cell_value(sheet, anchor);
        self.workbook
            .sheet(sheet)?
            .spill_ranges
            .get(&anchor)
            .copied()
    }

    fn visit_range(
        &mut self,
        sheet: usize,
        range: RangeRef,
        visit: &mut dyn FnMut(&Value) -> bool,
    ) -> bool {
        let Some(metadata) = self.workbook.sheet(sheet) else {
            return false;
        };
        if external_links::is_external(&metadata.name) && !self.links.complete_sheet(&metadata.name) {
            // A missing external cache record is an unknown value, even when
            // OFFSET or another function computed the range at runtime.
            for cell in range.iter() {
                if !visit(&self.cell_value(sheet, cell)) || self.incomplete {
                    break;
                }
            }
            return true;
        }
        if !external_links::is_external(&metadata.name) { (self.read_range)(sheet, range); }
        // Merge the sheet's two sparse indexes in row order. The live callback
        // supplies the value, including for an edited cell or a spill child.
        let mut cells = metadata
            .cells
            .iter_range(range)
            .map(|(cell, _)| cell)
            .peekable();
        let mut spills = metadata
            .spill
            .range(range.start..=range.end)
            .map(|(cell, _)| *cell)
            .filter(|cell| range.contains(*cell))
            .peekable();
        loop {
            let cell = match (cells.peek(), spills.peek()) {
                (Some(a), Some(b)) if a == b => {
                    spills.next();
                    cells.next()
                }
                (Some(a), Some(b)) if a > b => spills.next(),
                (Some(_), _) => cells.next(),
                (None, _) => spills.next(),
            };
            let Some(cell) = cell else {
                break;
            };
            if !visit(&self.cell_value(sheet, cell)) || self.incomplete {
                break;
            }
        }
        true
    }

    fn now_serial(&self) -> f64 {
        self.now_serial
    }

    fn random(&mut self) -> f64 {
        let state = self
            .random_state
            .get_or_insert_with(|| uuid::Uuid::new_v4().as_u128() as u64);
        *state ^= *state << 13;
        *state ^= *state >> 7;
        *state ^= *state << 17;
        (*state >> 11) as f64 / (1_u64 << 53) as f64
    }

    fn stack_exhausted(&mut self) {
        self.incomplete = true;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(
        source: &str,
        workbook: &Workbook,
        mut read: impl FnMut(Address, ReadMode) -> Scalar,
    ) -> FormulaResult {
        evaluate(
            &parse(source).unwrap(),
            (0, 0, 3),
            workbook,
            &Default::default(),
            46_000.75,
            &mut read,
        )
    }

    #[test]
    fn evaluates_new_scalar_functions_and_lazy_branches() {
        let workbook = Workbook::new();
        for (source, expected) in [
            ("IFERROR(1/0,7)", Scalar::Number(7.)),
            ("IFS(TRUE,4,FALSE,A1)", Scalar::Number(4.)),
            ("LET(rate,2,rate*7)", Scalar::Number(14.)),
            (
                "EOMONTH(DATE(2020,2,1),0)=DATE(2020,2,29)",
                Scalar::Boolean(true),
            ),
            ("TODAY()", Scalar::Number(46_000.)),
            ("NOW()", Scalar::Number(46_000.75)),
            ("AND(RAND()>=0,RAND()<1)", Scalar::Boolean(true)),
            (
                r#"TEXTJOIN("-",TRUE,"a","","b")"#,
                Scalar::Text("a-b".into()),
            ),
            ("DEC2HEX(255)", Scalar::Text("FF".into())),
            ("ENCODEURL(\"a b\")", Scalar::Text("a%20b".into())),
        ] {
            assert_eq!(
                run(source, &workbook, |_, _| panic!(
                    "no references in {source}"
                )),
                FormulaResult::Scalar(expected),
                "{source}",
            );
        }
    }

    #[test]
    fn reads_live_cell_values_for_lookup_and_sparse_aggregates() {
        let mut workbook = Workbook::new();
        let sheet = workbook.sheet_mut(0).unwrap();
        for (row, col) in [(0, 0), (1, 0), (0, 1), (1, 1), (800_000, 0)] {
            sheet.set_value(CellRef::new(row, col), Value::Number(999.));
        }
        let read = |(_, row, col), _| match (row, col) {
            (0, 0) => Scalar::Number(2.),
            (1, 0) => Scalar::Number(4.),
            (0, 1) => Scalar::Number(20.),
            (1, 1) => Scalar::Number(40.),
            (800_000, 0) => Scalar::Number(10.),
            _ => panic!("unexpected cell {row},{col}"),
        };
        assert_eq!(
            run("_xlfn.XLOOKUP(4,A1:A2,B1:B2)", &workbook, read),
            FormulaResult::Scalar(Scalar::Number(40.)),
        );
        assert_eq!(
            run("SUM(A:A)", &workbook, read),
            FormulaResult::Scalar(Scalar::Number(16.)),
        );
        assert_eq!(
            run(r#"SUM(INDIRECT("R1C1:R2C1",FALSE))"#, &workbook, read),
            FormulaResult::Scalar(Scalar::Number(6.)),
        );
        assert_eq!(
            run("SUMIFS(B1:B2,A1:A2,\">2\")", &workbook, read),
            FormulaResult::Scalar(Scalar::Number(40.)),
        );
    }

    #[test]
    fn reports_sparse_and_dense_ranges_even_when_they_are_empty() {
        let workbook = Workbook::new();
        for (source, range, result) in [
            ("SUM(B:B)", RangeRef::cols(1, 1), Scalar::Number(0.)),
            (
                r#"TEXTJOIN(",",TRUE,B2:B4)"#,
                RangeRef::new(CellRef::new(1, 1), CellRef::new(3, 1)),
                Scalar::Text(String::new()),
            ),
        ] {
            let mut observed = Vec::new();
            assert_eq!(
                evaluate_tracking_ranges(
                    &parse(source).unwrap(),
                    (0, 0, 3),
                    &workbook,
                    &Default::default(),
                    0.,
                    &mut |_, _| Scalar::Blank,
                    &mut |sheet, range| observed.push((sheet, range)),
                ),
                FormulaResult::Scalar(result),
            );
            assert_eq!(observed, [(0, range)], "{source}");
        }
    }

    #[test]
    fn computes_arrays_and_their_scalar_consumers() {
        let workbook = Workbook::new();
        let read = |_, _| panic!("no references");
        assert_eq!(
            run("MAP({2,3;4,5},LAMBDA(n,n*n))", &workbook, read),
            FormulaResult::Array {
                rows: 2,
                columns: 2,
                values: [4., 9., 16., 25.].map(Scalar::Number).to_vec(),
            },
        );
        assert_eq!(
            run(
                "INDEX(FILTER({10;20;30},{TRUE;FALSE;TRUE}),2,1)",
                &workbook,
                read
            ),
            FormulaResult::Scalar(Scalar::Number(30.)),
        );
    }

    #[test]
    fn evaluates_grouping_regex_statistics_financial_and_database_functions() {
        let workbook = Workbook::new();
        for (source, expected) in [
            (
                "INDEX(GROUPBY({1;1;2},{5;7;9},SUM,0,0),1,2)",
                Scalar::Number(12.),
            ),
            (
                "INDEX(PIVOTBY({1;1;2},{3;4;3},{5;7;9},SUM,0,0,1,0,1),2,2)",
                Scalar::Number(5.),
            ),
            (r#"REGEXTEST("A12","[0-9]+")"#, Scalar::Boolean(true)),
            (r#"REGEXEXTRACT("A12","[0-9]+")"#, Scalar::Text("12".into())),
            (
                r##"REGEXREPLACE("A12","[0-9]+","#")"##,
                Scalar::Text("A#".into()),
            ),
            ("NORM.S.DIST(0,TRUE)", Scalar::Number(0.5)),
            ("PERCENTILE.INC({1;2;3},0.5)", Scalar::Number(2.)),
            ("XNPV(0,{1;2},{1;2})", Scalar::Number(3.)),
            ("ROUND(XIRR({-100;110},{1;366}),6)", Scalar::Number(0.1)),
            (
                r#"DSUM({"Item","Value";"one",2;"two",3},"Value",{"Item";"one"})"#,
                Scalar::Number(2.),
            ),
            (r#"CONVERT(1,"km","m")"#, Scalar::Number(1000.)),
        ] {
            assert_eq!(
                run(source, &workbook, |_, _| panic!(
                    "no references in {source}"
                )),
                FormulaResult::Scalar(expected),
                "{source}",
            );
        }
    }

    #[test]
    fn filterxml_accepts_expressions_and_spills_in_document_order() {
        let workbook = Workbook::new();
        let xml = "<root><item code='1'>dog</item><item code='2'>cat</item></root>";
        let read = |(_, row, col), _| match (row, col) {
            (0, 0) => Scalar::Text(xml.into()),
            _ => panic!("unexpected cell {row},{col}"),
        };
        assert_eq!(
            run(r#"LET(path,"//item",FILTERXML(A1,path))"#, &workbook, read),
            FormulaResult::Array {
                rows: 2,
                columns: 1,
                values: vec![Scalar::Text("dog".into()), Scalar::Text("cat".into())],
            },
        );
        assert_eq!(
            run(r#"SUM(FILTERXML(A1,"//item/@code"))"#, &workbook, read),
            FormulaResult::Scalar(Scalar::Number(3.)),
        );
        assert_eq!(
            run(
                r#"FILTERXML("<root xmlns:p='urn:p'><p:item ok='yes'>dog</p:item></root>","//p:item[@ok='yes']")"#,
                &workbook,
                read,
            ),
            FormulaResult::Scalar(Scalar::Text("dog".into())),
        );
    }

    #[test]
    fn filterxml_rejects_invalid_xml_xpath_and_doctypes() {
        let workbook = Workbook::new();
        let read = |_, _| panic!("no references");
        for source in [
            r#"FILTERXML("<root>","/root")"#,
            r#"FILTERXML("<root>x</root>","/[")"#,
            r#"FILTERXML("<root>x</root>","/root/missing")"#,
            r#"FILTERXML("<root>x</root>","count(/root)")"#,
            r#"FILTERXML("<!DOCTYPE root><root>x</root>","/root")"#,
        ] {
            assert_eq!(
                run(source, &workbook, read),
                FormulaResult::Scalar(VALUE),
                "{source}"
            );
        }
    }

    #[test]
    fn intersects_references_at_the_formula_origin_and_broadcasts_ranges() {
        let workbook = Workbook::new();
        let mut read = |(_, row, col), _| {
            assert_eq!(col, 1);
            Scalar::Number((f64::from(row) + 1.) * 10.)
        };
        assert_eq!(
            evaluate(
                &parse("SUM(@B1:B4+B1:B4)").unwrap(),
                (0, 2, 5),
                &workbook,
                &Default::default(),
                0.,
                &mut read,
            ),
            FormulaResult::Scalar(Scalar::Number(220.))
        );
    }

    #[test]
    fn records_a_dependency_on_the_anchor_of_a_spill_reference() {
        let mut workbook = Workbook::new();
        let anchor = CellRef::new(0, 0);
        let child = CellRef::new(1, 0);
        let sheet = workbook.sheet_mut(0).unwrap();
        sheet
            .spill_ranges
            .insert(anchor, RangeRef::new(anchor, child));
        sheet.spill.insert(child, Value::Number(8.));
        let mut reads = Vec::new();
        let expr = parse("SUM(A1#)").unwrap();
        let mut read = |dep, _| {
            reads.push(dep);
            Scalar::Unknown
        };
        assert_eq!(
            evaluate(&expr, (0, 0, 3), &workbook, &Default::default(), 0., &mut read),
            FormulaResult::Scalar(Scalar::Unknown),
        );
        assert_eq!(reads, [(0, 0, 0)]);
    }

    #[test]
    fn preserves_caches_for_unavailable_services_and_unknown_inputs() {
        assert!(parse(r#"WEBSERVICE("https://example.invalid")"#).is_none());
        assert!(parse(r#"CUBEVALUE("connection")"#).is_none());
        assert_eq!(
            run("'[Book.xlsx]January'!A1", &Workbook::new(), |_, _| {
                Scalar::Blank
            }),
            FormulaResult::Scalar(Scalar::Unknown)
        );
        assert!(parse(r#"IF(TRUE,1,_xludf.Custom(A1))"#).is_none());
        assert!(!calls_available(
            &parse("IFERROR(UNKNOWN(A1),1)").unwrap(),
            &[],
            0
        ));
        assert!(calls_available(
            &parse("LET(f,LAMBDA(x,x+1),f(1))").unwrap(),
            &[],
            0
        ));
        assert_eq!(
            run("IFERROR(A1,1)", &Workbook::new(), |_, _| Scalar::Unknown),
            FormulaResult::Scalar(Scalar::Unknown),
        );
        assert_eq!(
            run("IFERROR(A1,1)", &Workbook::new(), |_, _| Scalar::Error(
                "#N/A"
            )),
            FormulaResult::Scalar(Scalar::Number(1.)),
        );
    }

    #[test]
    fn caps_allocated_results_and_checks_range_reads_before_loading() {
        let workbook = Workbook::new();
        let read = |_, _| panic!("over-budget ranges are not read");
        assert_eq!(
            run("IFERROR(TEXTJOIN(\",\",TRUE,A1:A65537),0)", &workbook, read),
            FormulaResult::Scalar(Scalar::Unknown),
        );
        assert_eq!(
            run("SEQUENCE(65537)", &workbook, read),
            FormulaResult::Scalar(Scalar::Unknown),
        );
    }
}
