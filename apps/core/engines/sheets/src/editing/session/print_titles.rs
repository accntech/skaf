use gridcraft_engine::formula::{
    lexer::{Tok, tokenize},
    same_name,
};
use opc::LazyPackage;
use xml_tree::{El, Local, Node};

use super::{WorkbookSession, grid};
use crate::{
    Error,
    editing::{PACKAGE_LIMITS, qualified, trees},
};

const PRINT_TITLES_NAME: &str = "_xlnm.Print_Titles";
const INVALID_TITLES: Error =
    Error::Edit("This worksheet has an unsupported print titles definition.");

/// The complete rows and columns to repeat on each printed page.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PrintTitles {
    rows: Option<(u32, u32)>,
    columns: Option<(u32, u32)>,
}

impl PrintTitles {
    pub fn rows(self) -> Option<(u32, u32)> {
        self.rows
    }

    pub fn columns(self) -> Option<(u32, u32)> {
        self.columns
    }

    pub fn from_ranges(rows: &str, columns: &str) -> Result<Self, Error> {
        let rows = if rows.trim().is_empty() {
            None
        } else {
            Some(parse_interval(rows, row_index).ok_or(Error::Edit(
                "Enter a row or an ascending row range from 1 to 1048576, such as 1:3.",
            ))?)
        };
        let columns = if columns.trim().is_empty() {
            None
        } else {
            Some(parse_interval(columns, column_index).ok_or(Error::Edit(
                "Enter a column or an ascending column range from A to XFD, such as A:B.",
            ))?)
        };
        Ok(Self { rows, columns })
    }

    pub fn row_range(self) -> String {
        self.rows.map_or_else(String::new, |(first, last)| {
            format!("{}:{}", first + 1, last + 1)
        })
    }

    pub fn column_range(self) -> String {
        self.columns.map_or_else(String::new, |(first, last)| {
            format!("{}:{}", column_name(first), column_name(last))
        })
    }
}

impl WorkbookSession {
    pub fn print_titles(&self, position: usize) -> Result<PrintTitles, Error> {
        self.sheet_names()
            .get(position)
            .ok_or(Error::SheetIndex(position))?;
        let sheet = self.sheet_at(position);
        self.check_sheet(sheet)?;
        let Some(name) = self.model.names.get(sheet) else {
            return Ok(PrintTitles::default());
        };
        let mut package = LazyPackage::open(&self.model.bytes, &PACKAGE_LIMITS)?;
        let (_, metadata) = trees(&mut package, &self.model.parts.main)?;
        let mut definitions = metadata
            .child(Local("definedNames"))
            .into_iter()
            .flat_map(|names| names.elements())
            .filter(|element| is_local_name(element, sheet, PRINT_TITLES_NAME));
        let Some(definition) = definitions.next() else {
            return Ok(PrintTitles::default());
        };
        if definitions.next().is_some() {
            return Err(INVALID_TITLES);
        }
        parse_definition(&definition.deep_text(), name)
    }

    /// Save the repeat ranges on this worksheet. Empty ranges remove the saved setting.
    pub fn set_print_titles(
        &mut self,
        position: usize,
        titles: PrintTitles,
    ) -> Result<bool, Error> {
        let name = self
            .sheet_names()
            .get(position)
            .ok_or(Error::SheetIndex(position))?;
        if let Some(rules) = self.check_sheet(self.sheet_at(position))? {
            rules.check_protection()?;
        }
        let sheet = name.replace('\'', "''");
        let mut ranges = Vec::with_capacity(2);
        if let Some((first, last)) = titles.rows {
            ranges.push(format!("'{sheet}'!${}:${}", first + 1, last + 1));
        }
        if let Some((first, last)) = titles.columns {
            ranges.push(format!(
                "'{sheet}'!${}:${}",
                column_name(first),
                column_name(last)
            ));
        }
        let reference = (!ranges.is_empty()).then(|| ranges.join(","));
        self.edit_workbook_metadata(|book| {
            Ok(write_local_print_name(
                book,
                position,
                PRINT_TITLES_NAME,
                reference,
            ))
        })
    }
}

fn parse_definition(source: &str, sheet: &str) -> Result<PrintTitles, Error> {
    let source = source.trim().trim_start_matches('=').trim();
    let source = source
        .strip_prefix('(')
        .and_then(|body| body.strip_suffix(')'))
        .unwrap_or(source);
    let mut tokens = tokenize(source).map_err(|_| INVALID_TITLES)?;
    tokens.pop(); // The tokenizer appends an end-of-input marker.
    let mut titles = PrintTitles::default();
    for tokens in tokens.split(|token| matches!(token.tok, Tok::Comma)) {
        let mut tokens = tokens
            .iter()
            .filter(|token| !matches!(token.tok, Tok::Space));
        let first = tokens.next().ok_or(INVALID_TITLES)?;
        let start = match &first.tok {
            Tok::Sheet(name, None) if same_name(name, sheet) => first.end,
            Tok::Sheet(..) => return Err(INVALID_TITLES),
            _ => first.start,
        };
        let end = tokens.last().map_or(first.end, |token| token.end);
        let range = &source[start..end];
        if let Some(rows) = parse_interval(range, row_index).filter(|_| titles.rows.is_none()) {
            titles.rows = Some(rows);
        } else if let Some(columns) =
            parse_interval(range, column_index).filter(|_| titles.columns.is_none())
        {
            titles.columns = Some(columns);
        } else {
            return Err(INVALID_TITLES);
        }
    }
    Ok(titles)
}

fn parse_interval(input: &str, index: fn(&str) -> Option<u32>) -> Option<(u32, u32)> {
    let (first, last) = input.split_once(':').unwrap_or((input, input));
    let endpoint = |text: &str| {
        let text = text.trim();
        index(text.strip_prefix('$').unwrap_or(text))
    };
    let first = endpoint(first)?;
    let last = endpoint(last)?;
    (first <= last).then_some((first, last))
}

fn row_index(text: &str) -> Option<u32> {
    if text.len() > 7 || !text.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    let index = text.parse::<u32>().ok()?.checked_sub(1)?;
    (index < grid::MAX_ROWS).then_some(index)
}

fn column_index(text: &str) -> Option<u32> {
    if text.len() > 3 || !text.bytes().all(|byte| byte.is_ascii_alphabetic()) {
        return None;
    }
    grid::cell_ref(&format!("{text}1"))
        .ok()
        .map(|(_, index)| index)
}

fn column_name(index: u32) -> String {
    let mut name = grid::reference((0, index));
    name.pop();
    name
}

fn is_local_name(element: &El, position: usize, name: &str) -> bool {
    element.is(Local("definedName"))
        && element
            .attr("localSheetId")
            .and_then(|scope| scope.parse().ok())
            == Some(position)
        && element
            .attr("name")
            .is_some_and(|value| value.eq_ignore_ascii_case(name))
}

pub(super) fn write_local_print_name(
    workbook: &mut El,
    position: usize,
    name: &str,
    reference: Option<String>,
) -> bool {
    let definition = |names: &El, reference| {
        El::new(qualified(names, "definedName"))
            .with_attr("name", name)
            .with_attr("localSheetId", position)
            .with_text(reference)
    };
    let is_entry = |element: &El| is_local_name(element, position, name);
    if let Some(names) = workbook.child_mut(Local("definedNames")) {
        if let Some(reference) = &reference {
            let mut existing = names.elements().filter(|element| is_entry(element));
            if existing
                .next()
                .is_some_and(|element| element.deep_text().trim() == reference)
                && existing.next().is_none()
            {
                return false;
            }
        }
        let old_len = names.children.len();
        names
            .children
            .retain(|node| !matches!(node, Node::El(element) if is_entry(element)));
        if let Some(reference) = reference {
            names.push(definition(names, reference));
            return true;
        }
        let changed = old_len != names.children.len();
        if changed && names.elements().next().is_none() {
            workbook.children.retain(
                |node| !matches!(node, Node::El(element) if element.is(Local("definedNames"))),
            );
        }
        return changed;
    }
    let Some(reference) = reference else {
        return false;
    };
    let names = El::new(qualified(workbook, "definedNames"));
    let entry = definition(&names, reference);
    let following = [
        "calcPr",
        "oleSize",
        "customWorkbookViews",
        "pivotCaches",
        "smartTagPr",
        "smartTagTypes",
        "webPublishing",
        "fileRecoveryPr",
        "webPublishObjects",
        "extLst",
    ];
    let index = workbook
        .children
        .iter()
        .position(|node| matches!(node, Node::El(element) if following.contains(&element.local())))
        .unwrap_or(workbook.children.len());
    workbook
        .children
        .insert(index, names.with_child(entry).into());
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{CellMerge, CellValue};

    #[test]
    fn print_titles_persist_with_the_worksheet_and_preserve_the_print_area() -> Result<(), Error> {
        let mut book = WorkbookSession::open(crate::new_workbook()?.into())?;
        let second = book.add_sheet()?;
        assert!(book.rename_sheet(second, "O'Brien, West!")?);
        book.set_cell(second, 0, 0, CellValue::Text("Headers"))?;
        let titles = PrintTitles::from_ranges("$1:$3", "$B:$D")?;
        assert!(book.set_print_titles(second, titles)?);
        assert!(!book.set_print_titles(second, titles)?);
        assert!(book.set_print_area(
            second,
            Some(CellMerge {
                first_row: 0,
                first_col: 0,
                last_row: 4,
                last_col: 5,
            })
        )?);
        assert_eq!(book.print_titles(0)?, PrintTitles::default());
        assert!(book.move_sheet(second, 0)?);
        assert_eq!(book.print_titles(0)?, titles);

        let bytes = book.save_bytes()?;
        if let Some(output) = std::env::var_os("SKAF_PRINT_TITLES_TEST_OUTPUT") {
            std::fs::write(output, &bytes)
                .expect("write the print titles interoperability fixture");
        }
        let mut reopened = WorkbookSession::open(bytes.into())?;
        assert_eq!(reopened.print_titles(0)?, titles);
        assert_eq!(reopened.print_titles(1)?, PrintTitles::default());
        assert_eq!(reopened.cell(0, 0, 0)?.value.unwrap().text, "Headers");
        assert_eq!(
            local_name(&reopened, PRINT_TITLES_NAME)?,
            Some("'O''Brien, West!'!$1:$3,'O''Brien, West!'!$B:$D".into())
        );

        assert!(reopened.set_print_titles(0, PrintTitles::default())?);
        let reopened = WorkbookSession::open(reopened.save_bytes()?.into())?;
        assert_eq!(reopened.print_titles(0)?, PrintTitles::default());
        assert_eq!(
            local_name(&reopened, "_xlnm.Print_Area")?,
            Some("'O''Brien, West!'!$A$1:$F$5".into())
        );
        Ok(())
    }

    #[test]
    fn print_titles_reject_invalid_ranges_and_accept_excel_reference_forms() -> Result<(), Error> {
        let titles = PrintTitles::from_ranges("1048576", "xfd")?;
        assert_eq!(titles.row_range(), "1048576:1048576");
        assert_eq!(titles.column_range(), "XFD:XFD");
        assert!(PrintTitles::from_ranges("3:1", "A:B").is_err());
        assert!(PrintTitles::from_ranges("1:1048577", "A:B").is_err());
        assert!(PrintTitles::from_ranges("1:3", "XFE").is_err());
        assert!(PrintTitles::from_ranges("A1:A3", "").is_err());
        assert_eq!(
            parse_definition("=(Sheet1!$XFD:$XFD, Sheet1!$1048576:$1048576)", "Sheet1")?,
            titles
        );
        assert!(parse_definition("Other!$1:$3", "Sheet1").is_err());
        assert!(parse_definition("Sheet1!$1:$3,Sheet1!$5:$8", "Sheet1").is_err());
        Ok(())
    }

    fn local_name(book: &WorkbookSession, name: &str) -> Result<Option<String>, Error> {
        let mut package = LazyPackage::open(&book.model.bytes, &PACKAGE_LIMITS)?;
        let (_, metadata) = trees(&mut package, &book.model.parts.main)?;
        Ok(metadata
            .child(Local("definedNames"))
            .into_iter()
            .flat_map(|names| names.elements())
            .find(|element| is_local_name(element, 0, name))
            .map(El::deep_text))
    }
}
