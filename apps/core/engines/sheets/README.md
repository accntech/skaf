# Skaf Sheets engine

Use `WorkbookSession::open` for interactive editing or automation of XLSX and
XLSM files. It indexes populated cells and compiles supported formulas once.
Cloning a session shares the original package, indexes and formula graph.
A batch validates every destination before it changes the session. The engine
then recalculates dependent formulas. It also reevaluates dynamic references
such as `OFFSET`, `INDIRECT` and the expanded sum range of `SUMIF` on each edit.
All Rust coordinates start at zero.

```rust
use skaf_sheets_engine::{CellEdit, CellValue, WorkbookSession};

let mut book = WorkbookSession::open(original_bytes.into())?;
let previous = book.clone();
book.apply(&[
    CellEdit { sheet: 0, row: 0, column: 0, value: CellValue::Number(3.0) },
    CellEdit { sheet: 0, row: 1, column: 0, value: CellValue::Number(5.0) },
])?;
let b1 = book.cell(0, 0, 1)?;
let updated_bytes = book.save_bytes()?;
```

`cell` reports the formula definition, saved scalar, current value and state.
A result can be calculated locally, cached by another application, stale after
an edit, unavailable, or an error. Blank and literal cells have separate states.
`read_grid` preserves empty slots in rectangles up to 64 rows and 64 columns.
`WorkbookEditor` provides the borrowed API over the same session.

## Calculation

The evaluator reads the source cells and formulas independently of saved
formula results. It supports arithmetic, percentages, comparisons, text
concatenation, errors, booleans and blanks. It translates shared formulas
relative to their master cell and preserves absolute references. Quoted sheet
names and cross-sheet A1 references work within the current workbook.

Functions can consume a rectangle or a single value. For a single value, a
one-column or one-row range uses the cell aligned with the formula. The
evaluator returns `#VALUE!` when there is no unique intersection. `IF` and
`CHOOSE` evaluate only the selected branch.

| Category | Examples |
| --- | --- |
| Logic and inspection | `IF`, `AND`, `OR`, `ISERROR`, `ISREF`, `ERROR.TYPE` |
| References and lookup | `INDEX`, `MATCH`, `VLOOKUP`, `HLOOKUP`, `LOOKUP`, `OFFSET`, `INDIRECT` |
| Math and finance | `ROUND`, `COMBIN`, `SIN`, `FV`, `PMT`, `NPV`, `IRR`, `RATE` |
| Aggregates and statistics | `SUM`, `COUNTIF`, `SUMIF`, `SUMPRODUCT`, `SUBTOTAL`, `STDEV`, `MEDIAN`, `POISSON` |
| Text and dates | `SEARCH`, `SUBSTITUTE`, `VALUE`, `TEXT`, `DATE`, `TIME`, `DAYS360` |

The workbook selects the 1900 or 1904 date system. `TEXT` supports a subset
of numeric formats. `INDIRECT` accepts A1 references. Skaf preserves formulas
it cannot evaluate. It does not run macros or fetch external links. Circular
references, oversized expressions, unsupported syntax and unsupported formats
can leave cells without a local result. The parser limits each expression to
8,192 bytes and 65,536 instructions including expanded references, with a
shared allowance of two million instructions per workbook.

## Verification and saving

The Apache POI interoperability check requires all 1,295 formula cells in
`FormulaEvalTestData_Copy.xlsx` to match. It also removes every saved result,
recalculates and checks each output cell's type and value against the original.
`workbook_verify` compares text and booleans exactly. For numbers it allows a
relative difference of 128 times the machine epsilon of a 64-bit float
(about 2.84 × 10⁻¹⁴). A nonzero value never matches zero.

Saving an edited copy writes fresh numeric, text, boolean and error caches, removes
unverified formula results and requests a full calculation in the spreadsheet
application. Formula definitions, protected cells and non-leading merged cells
are read-only. Array formulas, data tables and signed packages can prevent saving.
Text beginning with `=` is stored as text. Unchanged packages retain their bytes.

For a display-only import, `Workbook::open` lists sheets and `read_sheet`
uses the saved values in Excel and OpenDocument workbooks. Each populated row
has a corresponding zero-based entry in `row_indices`. Column gaps appear as
empty strings. This reader is also used for Docs recipient lists.
