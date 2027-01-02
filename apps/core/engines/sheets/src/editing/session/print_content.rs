//! Manual page breaks and print headers and footers in a worksheet.
use gridcraft_engine::formula::{
    lexer::{Tok, tokenize},
    same_name,
};
use opc::LazyPackage;
use xml_tree::{El, Local, Node};

use super::{CellMerge, WorkbookSession, grid};
use crate::{
    Error, Workbook,
    editing::{PACKAGE_LIMITS, Parts, qualified, trees},
};

const MAX_BREAKS_PER_AXIS: usize = 1_026;
const HEADER_FOOTER_FIELDS: [&str; 6] = [
    "oddHeader",
    "oddFooter",
    "evenHeader",
    "evenFooter",
    "firstHeader",
    "firstFooter",
];
const PRINT_SECTIONS: &[&str] = &[
    "headerFooter",
    "rowBreaks",
    "colBreaks",
    "customProperties",
    "cellWatches",
    "ignoredErrors",
    "smartTags",
    "drawing",
    "legacyDrawing",
    "legacyDrawingHF",
    "picture",
    "oleObjects",
    "controls",
    "webPublishItems",
    "tableParts",
    "extLst",
];

/// Excel page-break IDs. A break with ID 3 starts a printed page at row 4 or column D.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ManualPageBreaks {
    pub rows: Vec<u32>,
    pub columns: Vec<u32>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PageBreakChange {
    Insert {
        row: Option<u32>,
        column: Option<u32>,
    },
    Remove {
        row: Option<u32>,
        column: Option<u32>,
    },
    Reset,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct HeaderFooterPage {
    pub header: String,
    pub footer: String,
}

/// Text in each field uses Excel's header/footer format codes, such as &L and &P.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PrintHeaderFooter {
    pub standard: HeaderFooterPage,
    pub even: HeaderFooterPage,
    pub first: HeaderFooterPage,
    pub different_even_pages: bool,
    pub different_first_page: bool,
    pub scale_with_document: bool,
    pub align_with_margins: bool,
}

impl Default for PrintHeaderFooter {
    fn default() -> Self {
        Self {
            standard: HeaderFooterPage::default(),
            even: HeaderFooterPage::default(),
            first: HeaderFooterPage::default(),
            different_even_pages: false,
            different_first_page: false,
            scale_with_document: true,
            align_with_margins: true,
        }
    }
}

impl WorkbookSession {
    /// Rectangles in the worksheet's saved Excel print area. An empty set uses the occupied cells.
    pub fn print_areas(&self, position: usize) -> Result<Vec<CellMerge>, Error> {
        let sheet = self.sheet_at(position);
        self.check_sheet(sheet)?;
        let name = self
            .model
            .names
            .get(sheet)
            .ok_or(Error::SheetIndex(position))?;
        let mut package = LazyPackage::open(&self.model.bytes, &PACKAGE_LIMITS)?;
        let (_, metadata) = trees(&mut package, &self.model.parts.main)?;
        let definitions = metadata
            .child(Local("definedNames"))
            .into_iter()
            .flat_map(|group| group.children(Local("definedName")))
            .filter(|item| {
                item.attr("localSheetId").and_then(|id| id.parse().ok()) == Some(sheet)
                    && item
                        .attr("name")
                        .is_some_and(|name| name.eq_ignore_ascii_case("_xlnm.Print_Area"))
            });
        let mut areas = Vec::new();
        for item in definitions {
            areas.extend(parse_print_areas(&item.deep_text(), name)?);
        }
        Ok(areas)
    }

    pub fn manual_page_breaks(&self, position: usize) -> Result<ManualPageBreaks, Error> {
        let sheet = self.read_print_content(position)?;
        Ok(ManualPageBreaks {
            rows: read_manual_breaks(&sheet, "rowBreaks", grid::MAX_ROWS),
            columns: read_manual_breaks(&sheet, "colBreaks", grid::MAX_COLUMNS),
        })
    }

    pub fn change_page_breaks(
        &mut self,
        position: usize,
        change: PageBreakChange,
    ) -> Result<bool, Error> {
        let (row, column, remove) = match change {
            PageBreakChange::Insert { row, column } => (row, column, false),
            PageBreakChange::Remove { row, column } => (row, column, true),
            PageBreakChange::Reset => (None, None, true),
        };
        if row.is_some_and(|row| row == 0 || row >= grid::MAX_ROWS)
            || column.is_some_and(|column| column == 0 || column >= grid::MAX_COLUMNS)
        {
            return Err(Error::Edit("Choose a page break inside the worksheet."));
        }
        let reset = change == PageBreakChange::Reset;
        self.edit_print_content(position, |sheet| {
            let rows = edit_breaks(
                sheet,
                "rowBreaks",
                row,
                grid::MAX_COLUMNS - 1,
                remove,
                reset,
            )?;
            let columns = edit_breaks(
                sheet,
                "colBreaks",
                column,
                grid::MAX_ROWS - 1,
                remove,
                reset,
            )?;
            Ok(rows || columns)
        })
    }

    pub fn print_header_footer(&self, position: usize) -> Result<PrintHeaderFooter, Error> {
        Ok(read_header_footer(&self.read_print_content(position)?))
    }

    pub fn set_print_header_footer(
        &mut self,
        position: usize,
        settings: PrintHeaderFooter,
    ) -> Result<bool, Error> {
        self.edit_print_content(position, |sheet| {
            let previous = read_header_footer(sheet);
            if previous == settings {
                return Ok(false);
            }
            for (old, new) in texts(&previous).into_iter().zip(texts(&settings)) {
                if old != new
                    && (new.encode_utf16().count() > 255 || !new.chars().all(xml_tree::is_xml_char))
                {
                    return Err(Error::Edit(
                        "Keep each header and footer within 255 characters.",
                    ));
                }
            }
            write_header_footer(sheet, &previous, &settings);
            Ok(true)
        })
    }

    fn read_print_content(&self, position: usize) -> Result<El, Error> {
        let sheet = self.sheet_at(position);
        self.check_sheet(sheet)?;
        let part = self
            .model
            .parts
            .sheets
            .get(sheet)
            .and_then(Option::as_deref)
            .ok_or(Error::UnsupportedEdit)?;
        let mut package = LazyPackage::open(&self.model.bytes, &PACKAGE_LIMITS)?;
        Ok(trees(&mut package, part)?.1)
    }

    fn edit_print_content(
        &mut self,
        position: usize,
        edit: impl FnOnce(&mut El) -> Result<bool, Error>,
    ) -> Result<bool, Error> {
        if let Some(rules) = self.check_sheet(self.sheet_at(position))? {
            rules.check_protection()?;
        }
        let bytes = self.save_bytes()?;
        let parts = Parts::open(&Workbook::open(&bytes)?)?;
        let part = parts
            .sheets
            .get(position)
            .and_then(Option::as_deref)
            .ok_or(Error::UnsupportedEdit)?;
        let mut package = LazyPackage::open(&bytes, &PACKAGE_LIMITS)?;
        let (mut sheet, _) = trees(&mut package, part)?;
        if !edit(&mut sheet)? {
            return Ok(false);
        }
        let bytes = opc::rewrite_parts(
            &bytes,
            &PACKAGE_LIMITS,
            [(opc::normalize(part), opc::encode_xml(&sheet))].into(),
        )?;
        self.install_structural_bytes(bytes)?;
        Ok(true)
    }
}

fn parse_print_areas(source: &str, worksheet_name: &str) -> Result<Vec<CellMerge>, Error> {
    const INVALID: Error = Error::Edit("This worksheet uses an unsupported print area definition.");
    let source = source.trim().trim_start_matches('=').trim();
    let source = source
        .strip_prefix('(')
        .and_then(|body| body.strip_suffix(')'))
        .unwrap_or(source);
    let mut tokens = tokenize(source).map_err(|_| INVALID)?;
    tokens.pop();
    tokens
        .split(|token| matches!(token.tok, Tok::Comma))
        .map(|tokens| {
            let mut tokens = tokens
                .iter()
                .filter(|token| !matches!(token.tok, Tok::Space));
            let first = tokens.next().ok_or(INVALID)?;
            let start = match &first.tok {
                Tok::Sheet(name, None) if same_name(name, worksheet_name) => first.end,
                Tok::Sheet(..) => return Err(INVALID),
                _ => first.start,
            };
            let end = tokens.last().map_or(first.end, |token| token.end);
            let range = &source[start..end];
            let (first, last) = range.split_once(':').unwrap_or((range, range));
            let (first_row, first_col) = grid::cell_ref(&first.trim().replace('$', ""))?;
            let (last_row, last_col) = grid::cell_ref(&last.trim().replace('$', ""))?;
            if first_row > last_row || first_col > last_col {
                return Err(INVALID);
            }
            Ok(CellMerge {
                first_row,
                first_col,
                last_row,
                last_col,
            })
        })
        .collect()
}

fn read_manual_breaks(sheet: &El, group: &str, limit: u32) -> Vec<u32> {
    let mut breaks = sheet
        .child(Local(group))
        .into_iter()
        .flat_map(|group| group.children(Local("brk")))
        .filter(|item| is_manual(item))
        .filter_map(break_id)
        .filter(|id| (1..limit).contains(id))
        .collect::<Vec<_>>();
    breaks.sort_unstable();
    breaks.dedup();
    breaks
}

fn is_manual(item: &El) -> bool {
    matches!(item.attr("man"), Some("1" | "true"))
}

fn break_id(item: &El) -> Option<u32> {
    item.attr("id")?.parse().ok()
}

fn edit_breaks(
    sheet: &mut El,
    name: &str,
    id: Option<u32>,
    limit: u32,
    remove: bool,
    reset: bool,
) -> Result<bool, Error> {
    if let Some(id) = id.filter(|_| !remove) {
        let group = print_section(sheet, name);
        if group.children(Local("brk")).any(|item| {
            break_id(item) == Some(id)
                && is_manual(item)
                && item.attr("min").is_none_or(|min| min == "0")
                && item.attr("max").and_then(|max| max.parse().ok()) == Some(limit)
        }) {
            return Ok(false);
        }
        let count = group
            .children(Local("brk"))
            .filter(|item| is_manual(item) && break_id(item) != Some(id))
            .count();
        if count >= MAX_BREAKS_PER_AXIS {
            return Err(Error::Edit(
                "This worksheet already has too many page breaks.",
            ));
        }
        group.children.retain(|node| !matches!(node, Node::El(item) if item.is(Local("brk")) && break_id(item) == Some(id) && is_manual(item)));
        let index = group.children.iter().position(|node| {
            matches!(node, Node::El(item) if item.is(Local("brk")) && break_id(item).is_some_and(|next| next > id))
        }).unwrap_or(group.children.len());
        let item = El::new(qualified(group, "brk"))
            .with_attr("id", id)
            .with_attr("min", 0)
            .with_attr("max", limit)
            .with_attr("man", 1);
        group.children.insert(index, item.into());
        update_break_counts(group);
        return Ok(true);
    }
    if (reset || id.is_some())
        && let Some(group) = sheet.child_mut(Local(name))
    {
        let previous = group.children.len();
        group.children.retain(|node| {
            !matches!(node, Node::El(item) if item.is(Local("brk")) && is_manual(item) && (reset || break_id(item) == id))
        });
        if previous != group.children.len() {
            update_break_counts(group);
            return Ok(true);
        }
    }
    Ok(false)
}

fn update_break_counts(group: &mut El) {
    group.set_attr("count", group.children(Local("brk")).count());
    group.set_attr(
        "manualBreakCount",
        group
            .children(Local("brk"))
            .filter(|item| is_manual(item))
            .count(),
    );
}

fn print_section<'a>(sheet: &'a mut El, name: &str) -> &'a mut El {
    let existing = sheet
        .children
        .iter()
        .position(|node| matches!(node, Node::El(element) if element.is(Local(name))));
    let index = existing.unwrap_or_else(|| {
        let order = PRINT_SECTIONS.iter().position(|&tag| tag == name).unwrap();
        let index = sheet.children.iter().position(|node| {
            matches!(node, Node::El(element) if PRINT_SECTIONS[order + 1..].contains(&element.local()))
        }).unwrap_or(sheet.children.len());
        let group = El::new(qualified(sheet, name));
        sheet.children.insert(index, group.into());
        index
    });
    match &mut sheet.children[index] {
        Node::El(element) => element,
        _ => unreachable!(),
    }
}

fn read_header_footer(sheet: &El) -> PrintHeaderFooter {
    let Some(content) = sheet.child(Local("headerFooter")) else {
        return PrintHeaderFooter::default();
    };
    let text = |tag| {
        content
            .child(Local(tag))
            .map_or_else(String::new, El::deep_text)
    };
    let flag = |name, default| match content.attr(name) {
        Some("1" | "true") => true,
        Some("0" | "false") => false,
        _ => default,
    };
    PrintHeaderFooter {
        standard: HeaderFooterPage {
            header: text("oddHeader"),
            footer: text("oddFooter"),
        },
        even: HeaderFooterPage {
            header: text("evenHeader"),
            footer: text("evenFooter"),
        },
        first: HeaderFooterPage {
            header: text("firstHeader"),
            footer: text("firstFooter"),
        },
        different_even_pages: flag("differentOddEven", false),
        different_first_page: flag("differentFirst", false),
        scale_with_document: flag("scaleWithDoc", true),
        align_with_margins: flag("alignWithMargins", true),
    }
}

fn texts(settings: &PrintHeaderFooter) -> [&str; 6] {
    [
        &settings.standard.header,
        &settings.standard.footer,
        &settings.even.header,
        &settings.even.footer,
        &settings.first.header,
        &settings.first.footer,
    ]
}

fn write_header_footer(sheet: &mut El, old: &PrintHeaderFooter, new: &PrintHeaderFooter) {
    let content = print_section(sheet, "headerFooter");
    for (attr, old, new) in [
        (
            "differentOddEven",
            old.different_even_pages,
            new.different_even_pages,
        ),
        (
            "differentFirst",
            old.different_first_page,
            new.different_first_page,
        ),
        (
            "scaleWithDoc",
            old.scale_with_document,
            new.scale_with_document,
        ),
        (
            "alignWithMargins",
            old.align_with_margins,
            new.align_with_margins,
        ),
    ] {
        if old != new {
            content.set_attr(attr, u8::from(new));
        }
    }
    for (order, (previous, next)) in texts(old).into_iter().zip(texts(new)).enumerate() {
        if previous == next {
            continue;
        }
        let tag = HEADER_FOOTER_FIELDS[order];
        if let Some(field) = content.child_mut(Local(tag)) {
            field.children.clear();
            field.push(Node::Text(next.to_owned()));
        } else {
            let index = content.children.iter().position(|node| {
                matches!(node, Node::El(element) if HEADER_FOOTER_FIELDS[order + 1..].contains(&element.local()))
            }).unwrap_or(content.children.len());
            let field = El::new(qualified(content, tag)).with_text(next);
            content.children.insert(index, field.into());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{CellValue, PageOrientation, new_workbook};

    #[test]
    fn manual_page_breaks_reopen_and_preserve_automatic_breaks() -> Result<(), Error> {
        let mut book = WorkbookSession::open(new_workbook()?.into())?;
        book.edit_print_content(0, |sheet| {
            let group = print_section(sheet, "rowBreaks");
            let imported = El::new(qualified(group, "brk"))
                .with_attr("id", 9)
                .with_attr("min", 1)
                .with_attr("max", 7)
                .with_attr("man", 0);
            group.push(imported);
            update_break_counts(group);
            Ok(true)
        })?;
        book.set_cell(0, 1, 0, CellValue::Text("Keep this value"))?;
        let breaks = PageBreakChange::Insert {
            row: Some(3),
            column: Some(2),
        };
        assert!(book.change_page_breaks(0, breaks)?);
        assert!(!book.change_page_breaks(0, breaks)?);
        assert!(
            book.change_page_breaks(
                0,
                PageBreakChange::Insert {
                    row: Some(0),
                    column: Some(4)
                }
            )
            .is_err()
        );
        let mut book = WorkbookSession::open(book.save_bytes()?.into())?;
        assert_eq!(
            book.manual_page_breaks(0)?,
            ManualPageBreaks {
                rows: vec![3],
                columns: vec![2]
            }
        );
        assert_eq!(book.cell(0, 1, 0)?.value.unwrap().text, "Keep this value");
        let worksheet = book.read_print_content(0)?;
        assert_eq!(
            worksheet
                .child(Local("rowBreaks"))
                .unwrap()
                .children(Local("brk"))
                .filter_map(break_id)
                .collect::<Vec<_>>(),
            vec![3, 9],
        );
        assert!(book.change_page_breaks(
            0,
            PageBreakChange::Remove {
                row: Some(3),
                column: None
            }
        )?);
        assert_eq!(book.manual_page_breaks(0)?.columns, vec![2]);
        assert!(book.change_page_breaks(0, PageBreakChange::Reset)?);
        assert!(!book.change_page_breaks(0, PageBreakChange::Reset)?);
        let worksheet = book.read_print_content(0)?;
        let rows = worksheet.child(Local("rowBreaks")).unwrap();
        assert_eq!(rows.attr("count"), Some("1"));
        assert_eq!(rows.attr("manualBreakCount"), Some("0"));
        assert_eq!(
            rows.children(Local("brk"))
                .map(|item| (break_id(item), item.attr("min"), item.attr("max")))
                .collect::<Vec<_>>(),
            vec![(Some(9), Some("1"), Some("7"))],
        );
        assert_eq!(book.manual_page_breaks(0)?, ManualPageBreaks::default());
        Ok(())
    }

    #[test]
    fn print_header_footer_reopens_with_page_settings_and_distinct_variants() -> Result<(), Error> {
        let mut book = WorkbookSession::open(new_workbook()?.into())?;
        let second = book.add_sheet()?;
        book.set_cell(second, 0, 0, CellValue::Text("Keep this value"))?;
        let setup = crate::PageSetup {
            orientation: PageOrientation::Landscape,
            ..Default::default()
        };
        assert!(book.set_page_setup(second, setup)?);
        assert!(book.change_page_breaks(
            second,
            PageBreakChange::Insert {
                row: Some(3),
                column: Some(2)
            }
        )?);
        let settings = PrintHeaderFooter {
            standard: HeaderFooterPage {
                header: "&CWeekly && monthly".into(),
                footer: "&RPage &P of &N".into(),
            },
            even: HeaderFooterPage {
                header: "&LWest".into(),
                footer: "&RPage &P".into(),
            },
            first: HeaderFooterPage {
                header: "&CSummary\n&L&D".into(),
                footer: String::new(),
            },
            different_even_pages: true,
            different_first_page: true,
            scale_with_document: false,
            align_with_margins: false,
        };
        assert!(book.set_print_header_footer(second, settings.clone())?);
        assert!(!book.set_print_header_footer(second, settings.clone())?);
        assert!(book.move_sheet(second, 0)?);
        let bytes = book.save_bytes()?;
        if let Some(path) = std::env::var_os("SKAF_PRINT_CONTENT_TEST_OUTPUT") {
            std::fs::write(path, &bytes).expect("capture print content workbook");
        }
        let mut book = WorkbookSession::open(bytes.into())?;
        assert_eq!(book.print_header_footer(0)?, settings);
        assert_eq!(book.print_header_footer(1)?, PrintHeaderFooter::default());
        assert_eq!(book.page_setup(0)?, setup);
        assert_eq!(book.manual_page_breaks(0)?.rows, vec![3]);
        assert_eq!(book.cell(0, 0, 0)?.value.unwrap().text, "Keep this value");
        let mut changed = settings.clone();
        changed.first.header = "a".repeat(256);
        assert!(book.set_print_header_footer(0, changed).is_err());
        assert_eq!(book.print_header_footer(0)?, settings);
        assert!(book.set_print_header_footer(0, PrintHeaderFooter::default())?);
        assert_eq!(book.print_header_footer(0)?, PrintHeaderFooter::default());
        Ok(())
    }
}
