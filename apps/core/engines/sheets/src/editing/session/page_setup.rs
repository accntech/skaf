//! Print settings stored in an Excel worksheet.
use opc::LazyPackage;
use xml_tree::{El, Local, Node};

use super::{CellMerge, WorkbookSession, grid};
use crate::{
    Error, Workbook,
    editing::{PACKAGE_LIMITS, Parts, qualified, trees},
};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PageOrientation {
    #[default]
    Automatic,
    Portrait,
    Landscape,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PageScale {
    Percent(u16),
    /// Zero uses as many pages as needed on that axis.
    Fit {
        width: u32,
        height: u32,
    },
}

impl Default for PageScale {
    fn default() -> Self {
        Self::Percent(100)
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PageMargins {
    pub left: f64,
    pub right: f64,
    pub top: f64,
    pub bottom: f64,
    pub header: f64,
    pub footer: f64,
}

impl Default for PageMargins {
    fn default() -> Self {
        Self {
            left: 0.7,
            right: 0.7,
            top: 0.75,
            bottom: 0.75,
            header: 0.3,
            footer: 0.3,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct PageSetup {
    pub orientation: PageOrientation,
    /// The OOXML paper-size code. None leaves the paper size up to the printer.
    pub paper_size: Option<u32>,
    /// Inches.
    pub margins: PageMargins,
    pub print_gridlines: bool,
    pub print_headings: bool,
    pub scale: PageScale,
}

impl WorkbookSession {
    pub fn page_setup(&self, position: usize) -> Result<PageSetup, Error> {
        let sheet = self.sheet_at(position);
        self.check_sheet(sheet)?;
        let Some(part) = self
            .model
            .parts
            .sheets
            .get(sheet)
            .and_then(Option::as_deref)
        else {
            return Ok(PageSetup::default());
        };
        let mut package = LazyPackage::open(&self.model.bytes, &PACKAGE_LIMITS)?;
        Ok(read_setup(&trees(&mut package, part)?.1))
    }

    /// Apply print settings to one worksheet without discarding staged edits.
    pub fn set_page_setup(&mut self, position: usize, setup: PageSetup) -> Result<bool, Error> {
        let current = self.page_setup(position)?;
        if current == setup {
            return Ok(false);
        }
        validate_setup(current, setup)?;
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
        let (mut worksheet, _) = trees(&mut package, part)?;
        write_setup(&mut worksheet, current, setup);
        let bytes = opc::rewrite_parts(
            &bytes,
            &PACKAGE_LIMITS,
            [(opc::normalize(part), opc::encode_xml(&worksheet))].into(),
        )?;
        self.install_structural_bytes(bytes)?;
        Ok(true)
    }

    /// Replace the worksheet's saved print area, or clear it when omitted.
    pub fn set_print_area(
        &mut self,
        position: usize,
        area: Option<CellMerge>,
    ) -> Result<bool, Error> {
        if let Some(rules) = self.check_sheet(self.sheet_at(position))? {
            rules.check_protection()?;
        }
        let reference = area
            .map(|area| {
                if area.first_row > area.last_row || area.first_col > area.last_col {
                    return Err(Error::Edit("Select a rectangular print area."));
                }
                let name = self
                    .sheet_names()
                    .get(position)
                    .ok_or(Error::SheetIndex(position))?;
                let first = absolute_cell(area.first_row, area.first_col)?;
                let last = absolute_cell(area.last_row, area.last_col)?;
                let name = name.replace('\'', "''");
                Ok(if first == last {
                    format!("'{name}'!{first}")
                } else {
                    format!("'{name}'!{first}:{last}")
                })
            })
            .transpose()?;
        self.edit_workbook_metadata(|workbook| {
            Ok(super::print_titles::write_local_print_name(
                workbook, position, "_xlnm.Print_Area", reference,
            ))
        })
    }
}

fn absolute_cell(row: u32, column: u32) -> Result<String, Error> {
    grid::coordinate(row, column)?;
    let reference = grid::reference((row, column));
    let index = reference
        .find(|character: char| character.is_ascii_digit())
        .ok_or(Error::Edit("The print area has an invalid cell reference."))?;
    Ok(format!("${}${}", &reference[..index], &reference[index..]))
}

fn read_setup(sheet: &El) -> PageSetup {
    let setup = sheet.child(Local("pageSetup"));
    let attr = |name| setup.and_then(|setup| setup.attr(name));
    let orientation = match attr("orientation") {
        Some("portrait") => PageOrientation::Portrait,
        Some("landscape") => PageOrientation::Landscape,
        _ => PageOrientation::Automatic,
    };
    let fit_to_page = sheet
        .child(Local("sheetPr"))
        .and_then(|properties| properties.child(Local("pageSetUpPr")))
        .and_then(|settings| settings.attr("fitToPage"));
    let scale = if enabled(fit_to_page) {
        PageScale::Fit {
            width: attr("fitToWidth")
                .and_then(|value| value.parse().ok())
                .unwrap_or(1),
            height: attr("fitToHeight")
                .and_then(|value| value.parse().ok())
                .unwrap_or(1),
        }
    } else {
        PageScale::Percent(
            attr("scale")
                .and_then(|value| value.parse().ok())
                .unwrap_or(100),
        )
    };
    let defaults = PageMargins::default();
    let margin = |name, default| {
        sheet
            .child(Local("pageMargins"))
            .and_then(|margins| margins.attr(name))
            .and_then(|value| value.parse::<f64>().ok())
            .filter(|value| value.is_finite() && *value >= 0.)
            .unwrap_or(default)
    };
    let print_option = |name| {
        enabled(
            sheet
                .child(Local("printOptions"))
                .and_then(|el| el.attr(name)),
        )
    };
    PageSetup {
        orientation,
        paper_size: attr("paperSize")
            .and_then(|value| value.parse().ok())
            .filter(|&value| value != 0),
        margins: PageMargins {
            left: margin("left", defaults.left),
            right: margin("right", defaults.right),
            top: margin("top", defaults.top),
            bottom: margin("bottom", defaults.bottom),
            header: margin("header", defaults.header),
            footer: margin("footer", defaults.footer),
        },
        print_gridlines: print_option("gridLines"),
        print_headings: print_option("headings"),
        scale,
    }
}

fn enabled(value: Option<&str>) -> bool {
    matches!(value, Some("1" | "true"))
}

fn validate_setup(current: PageSetup, setup: PageSetup) -> Result<(), Error> {
    if setup.margins != current.margins {
        let PageMargins {
            left,
            right,
            top,
            bottom,
            header,
            footer,
        } = setup.margins;
        if [left, right, top, bottom, header, footer]
            .into_iter()
            .any(|v| !v.is_finite() || v < 0.)
        {
            return Err(Error::Edit(
                "Margins must be nonnegative numbers in inches.",
            ));
        }
    }
    if setup.paper_size == Some(0) {
        return Err(Error::Edit("Choose a valid paper size."));
    }
    if setup.scale != current.scale
        && matches!(setup.scale, PageScale::Percent(percent) if !(10..=400).contains(&percent))
    {
        return Err(Error::Edit("Print scaling must be between 10% and 400%."));
    }
    Ok(())
}

fn write_setup(sheet: &mut El, current: PageSetup, setup: PageSetup) {
    if current.print_gridlines != setup.print_gridlines
        || current.print_headings != setup.print_headings
    {
        let options = sheet_child(sheet, "printOptions", &["pageMargins", "pageSetup"]);
        if current.print_gridlines != setup.print_gridlines {
            options.set_attr("gridLines", if setup.print_gridlines { "1" } else { "0" });
            options.set_attr("gridLinesSet", "1");
        }
        if current.print_headings != setup.print_headings {
            options.set_attr("headings", if setup.print_headings { "1" } else { "0" });
        }
    }
    if current.margins != setup.margins {
        let margins = sheet_child(sheet, "pageMargins", &["pageSetup"]);
        let PageMargins {
            left,
            right,
            top,
            bottom,
            header,
            footer,
        } = setup.margins;
        for (name, value) in [
            ("left", left),
            ("right", right),
            ("top", top),
            ("bottom", bottom),
            ("header", header),
            ("footer", footer),
        ] {
            margins.set_attr(name, value.to_string());
        }
    }
    if current.orientation != setup.orientation
        || current.paper_size != setup.paper_size
        || current.scale != setup.scale
    {
        let page = sheet_child(sheet, "pageSetup", &[]);
        if current.orientation != setup.orientation {
            let orientation = match setup.orientation {
                PageOrientation::Automatic => "default",
                PageOrientation::Portrait => "portrait",
                PageOrientation::Landscape => "landscape",
            };
            page.set_attr("orientation", orientation);
        }
        if current.paper_size != setup.paper_size {
            page.attrs.retain(|(name, _)| {
                !matches!(name.as_str(), "paperSize" | "paperWidth" | "paperHeight")
            });
            if let Some(size) = setup.paper_size {
                page.set_attr("paperSize", size.to_string());
            }
        }
        if current.scale != setup.scale {
            let fit = match setup.scale {
                PageScale::Percent(percent) => {
                    page.set_attr("scale", percent.to_string());
                    false
                }
                PageScale::Fit { width, height } => {
                    page.set_attr("fitToWidth", width.to_string());
                    page.set_attr("fitToHeight", height.to_string());
                    true
                }
            };
            page_setup_properties(sheet).set_attr("fitToPage", if fit { "1" } else { "0" });
        }
    }
}

const AFTER_PRINT_SETUP: &[&str] = &[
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
    "drawingHF",
    "picture",
    "oleObjects",
    "controls",
    "webPublishItems",
    "tableParts",
    "extLst",
];

fn sheet_child<'a>(sheet: &'a mut El, name: &str, before: &[&str]) -> &'a mut El {
    let index = sheet.children.iter().position(|node| matches!(node, Node::El(el) if el.is(Local(name))))
        .unwrap_or_else(|| {
            let index = sheet.children.iter().position(|node| {
                matches!(node, Node::El(el) if before.contains(&el.local()) || AFTER_PRINT_SETUP.contains(&el.local()))
            }).unwrap_or(sheet.children.len());
            let next = El::new(qualified(sheet, name));
            sheet.children.insert(index, next.into());
            index
        });
    match &mut sheet.children[index] {
        Node::El(element) => element,
        _ => unreachable!("worksheet child index is an element"),
    }
}

fn page_setup_properties(sheet: &mut El) -> &mut El {
    if sheet.child(Local("sheetPr")).is_none() {
        let properties = El::new(qualified(sheet, "sheetPr"));
        sheet.children.insert(0, properties.into());
    }
    let properties = sheet
        .child_mut(Local("sheetPr"))
        .expect("sheetPr was inserted");
    if properties.child(Local("pageSetUpPr")).is_none() {
        properties.push(El::new(qualified(properties, "pageSetUpPr")));
    }
    properties
        .child_mut(Local("pageSetUpPr"))
        .expect("pageSetUpPr was inserted")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::CellValue;

    #[test]
    fn page_setup_round_trips_for_the_selected_sheet() -> Result<(), Error> {
        let mut book = WorkbookSession::open(crate::new_workbook()?.into())?;
        let sheet = book.add_sheet()?;
        book.edit_cell(sheet, 0, 0, CellValue::Text("Print this"))?;
        let mut setup = book.page_setup(sheet)?;
        setup.orientation = PageOrientation::Landscape;
        setup.paper_size = Some(9);
        setup.print_gridlines = true;
        setup.print_headings = true;
        setup.margins.left = 1.2;
        setup.scale = PageScale::Fit {
            width: 1,
            height: 0,
        };

        assert!(book.set_page_setup(sheet, setup)?);
        assert!(!book.set_page_setup(sheet, setup)?);
        let mut reopened = WorkbookSession::open(book.save_bytes()?.into())?;
        assert_eq!(reopened.page_setup(sheet)?, setup);
        assert!(!reopened.page_setup(0)?.print_headings);
        assert_eq!(
            reopened.cell(sheet, 0, 0)?.value.unwrap().text,
            "Print this"
        );

        setup.scale = PageScale::Percent(80);
        assert!(reopened.set_page_setup(sheet, setup)?);
        let final_book = WorkbookSession::open(reopened.save_bytes()?.into())?;
        assert_eq!(final_book.page_setup(sheet)?, setup);
        Ok(())
    }

    #[test]
    fn print_area_is_local_and_follows_sheet_order() -> Result<(), Error> {
        fn areas(book: &WorkbookSession) -> Result<Vec<(String, String)>, Error> {
            let bytes = book.save_bytes()?;
            let parts = Parts::open(&Workbook::open(&bytes)?)?;
            let mut package = LazyPackage::open(&bytes, &PACKAGE_LIMITS)?;
            let (metadata, _) = trees(&mut package, &parts.main)?;
            let mut entries: Vec<_> = metadata
                .child(Local("definedNames"))
                .into_iter()
                .flat_map(|names| names.children(Local("definedName")))
                .filter(|element| element.attr("name") == Some("_xlnm.Print_Area"))
                .filter_map(|element| {
                    Some((
                        element.attr("localSheetId")?.to_owned(),
                        element.deep_text(),
                    ))
                })
                .collect();
            entries.sort();
            Ok(entries)
        }

        let mut book = WorkbookSession::open(crate::new_workbook()?.into())?;
        let other = book.add_sheet()?;
        assert!(book.rename_sheet(other, "O'Brien")?);
        let range = CellMerge {
            first_row: 2,
            last_row: 3,
            first_col: 0,
            last_col: 2,
        };
        assert!(book.set_print_area(other, Some(range))?);
        assert!(!book.set_print_area(other, Some(range))?);
        let one_cell = CellMerge {
            first_row: 0,
            last_row: 0,
            first_col: 0,
            last_col: 0,
        };
        assert!(book.set_print_area(0, Some(one_cell))?);
        assert_eq!(
            areas(&book)?,
            [
                ("0".into(), "'Sheet1'!$A$1".into()),
                ("1".into(), "'O''Brien'!$A$3:$C$4".into()),
            ]
        );
        assert!(book.move_sheet(other, 0)?);
        assert_eq!(
            areas(&book)?,
            [
                ("0".into(), "'O''Brien'!$A$3:$C$4".into()),
                ("1".into(), "'Sheet1'!$A$1".into()),
            ]
        );
        assert!(book.set_print_area(0, None)?);
        assert!(!book.set_print_area(0, None)?);
        assert_eq!(areas(&book)?, [("1".into(), "'Sheet1'!$A$1".into())]);
        Ok(())
    }

    #[test]
    fn changing_print_settings_preserves_other_worksheet_properties() {
        let mut sheet = El::new("x:worksheet")
            .with_child(
                El::new("x:sheetPr")
                    .with_child(El::new("x:outlinePr").with_attr("summaryBelow", "0")),
            )
            .with_child(El::new("x:sheetData"))
            .with_child(El::new("x:printOptions").with_attr("horizontalCentered", "1"))
            .with_child(El::new("x:pageSetup").with_attr("copies", "2"))
            .with_child(El::new("x:headerFooter"));
        let current = read_setup(&sheet);
        let updated = PageSetup {
            scale: PageScale::Fit {
                width: 1,
                height: 0,
            },
            print_gridlines: true,
            margins: PageMargins {
                left: 0.4,
                ..current.margins
            },
            ..current
        };
        write_setup(&mut sheet, current, updated);
        assert_eq!(read_setup(&sheet), updated);
        assert_eq!(
            sheet.child_attr(Local("printOptions"), "horizontalCentered"),
            Some("1")
        );
        assert_eq!(sheet.child_attr(Local("pageSetup"), "copies"), Some("2"));
        assert_eq!(
            sheet
                .child(Local("sheetPr"))
                .unwrap()
                .child_attr(Local("outlinePr"), "summaryBelow"),
            Some("0")
        );
        assert_eq!(
            sheet
                .children
                .iter()
                .filter_map(|node| match node {
                    Node::El(element) => Some(element.local()),
                    _ => None,
                })
                .collect::<Vec<_>>(),
            [
                "sheetPr",
                "sheetData",
                "printOptions",
                "pageMargins",
                "pageSetup",
                "headerFooter"
            ]
        );
    }
}
