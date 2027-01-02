//! Persist Skaf worksheet custom views without changing native Excel views.

use opc::LazyPackage;
use xml_tree::{El, Local, Node};

use super::{CellMerge, WorkbookSession, grid};
use crate::{
    Error,
    editing::{PACKAGE_LIMITS, qualified, trees},
};

const URI: &str = "{9352390B-EA2C-4594-AE7A-D26BA6E7F6BB}";
const NAMESPACE: &str = "https://skaf.app/xml/worksheet-custom-views/1";
const LIMIT: usize = 64;

#[derive(Clone, Debug, PartialEq)]
pub struct CustomWorksheetView {
    pub name: String,
    pub sheet: usize,
    pub range: CellMerge,
    pub scroll: (f64, f64),
    pub zoom: f32,
    pub gridlines: bool,
    pub headings: bool,
    pub formula_bar: bool,
}

impl WorkbookSession {
    pub fn worksheet_custom_views(&self) -> Result<Vec<CustomWorksheetView>, Error> {
        let mut package = LazyPackage::open(&self.model.bytes, &PACKAGE_LIMITS)?;
        let (root, _) = trees(&mut package, &self.model.parts.main)?;
        let Some(views) = collection(&root) else {
            return Ok(Vec::new());
        };
        Ok(views
            .children(Local("view"))
            .take(LIMIT)
            .filter_map(|view| {
                let part = view.attr("part")?;
                let physical = self
                    .model
                    .parts
                    .sheets
                    .iter()
                    .position(|sheet| sheet.as_deref() == Some(part))?;
                let sheet = self.position_of(physical);
                (self
                    .model
                    .parts
                    .sheets
                    .get(self.sheet_at(sheet))?
                    .as_deref()
                    == Some(part))
                .then_some(())?;
                let (first_row, first_col) = grid::cell_ref(view.attr("first")?).ok()?;
                let (last_row, last_col) = grid::cell_ref(view.attr("last")?).ok()?;
                let view = CustomWorksheetView {
                    name: view.attr("name")?.to_owned(),
                    sheet,
                    range: CellMerge {
                        first_row,
                        first_col,
                        last_row,
                        last_col,
                    },
                    scroll: (view.attr("x")?.parse().ok()?, view.attr("y")?.parse().ok()?),
                    zoom: view.attr("zoom")?.parse().ok()?,
                    gridlines: view.attr("gridlines") == Some("1"),
                    headings: view.attr("headings") == Some("1"),
                    formula_bar: view.attr("formulaBar") == Some("1"),
                };
                valid(&view).then_some(view)
            })
            .collect())
    }

    pub fn add_worksheet_custom_view(&mut self, view: &CustomWorksheetView) -> Result<(), Error> {
        if !valid(view) {
            return Err(Error::Edit(
                "Enter a valid view name, selection and zoom level.",
            ));
        }
        if !self.can_edit_sheet_structure() {
            return Err(Error::Edit("This workbook's structure is protected."));
        }
        self.edit_workbook_metadata_with_parts(|book, parts| {
            let part = parts
                .sheets
                .get(view.sheet)
                .and_then(Option::as_ref)
                .ok_or(Error::SheetIndex(view.sheet))?;
            if let Some(existing) = collection(book) {
                if existing.children(Local("view")).count() >= LIMIT {
                    return Err(Error::Edit("This workbook already has 64 custom views."));
                }
                if existing
                    .children(Local("view"))
                    .any(|entry| same_name(entry, &view.name))
                {
                    return Err(Error::Edit("A custom view already has that name."));
                }
            }
            let collection = ensure_collection(book)?;
            let record = El::new(qualified(collection, "view"))
                .with_attr("name", view.name.trim())
                .with_attr("part", part)
                .with_attr(
                    "first",
                    grid::reference((view.range.first_row, view.range.first_col)),
                )
                .with_attr(
                    "last",
                    grid::reference((view.range.last_row, view.range.last_col)),
                )
                .with_attr("x", view.scroll.0)
                .with_attr("y", view.scroll.1)
                .with_attr("zoom", view.zoom)
                .with_attr("gridlines", u8::from(view.gridlines))
                .with_attr("headings", u8::from(view.headings))
                .with_attr("formulaBar", u8::from(view.formula_bar));
            collection.push(record);
            Ok(true)
        })?;
        Ok(())
    }

    pub fn delete_worksheet_custom_view(&mut self, name: &str) -> Result<bool, Error> {
        if !self.can_edit_sheet_structure() {
            return Err(Error::Edit("This workbook's structure is protected."));
        }
        self.edit_workbook_metadata(|book| {
            let Some(collection) = collection_mut(book) else { return Ok(false); };
            let count = collection.children.len();
            collection.children.retain(|node| !matches!(node, Node::El(entry) if entry.is(Local("view")) && same_name(entry, name)));
            Ok(count != collection.children.len())
        })
    }
}

fn valid(view: &CustomWorksheetView) -> bool {
    let name = view.name.trim();
    !name.is_empty()
        && name.encode_utf16().count() <= 80
        && name.chars().all(xml_tree::is_xml_char)
        && view.range.first_row <= view.range.last_row
        && view.range.first_col <= view.range.last_col
        && grid::coordinate(view.range.last_row, view.range.last_col).is_ok()
        && (0.0..=1e10).contains(&view.scroll.0)
        && (0.0..=1e10).contains(&view.scroll.1)
        && (10.0..=400.0).contains(&view.zoom)
}

fn same_name(entry: &El, name: &str) -> bool {
    entry.attr("name").is_some_and(|current| {
        gridcraft_engine::formula::fold_name(current)
            == gridcraft_engine::formula::fold_name(name.trim())
    })
}

fn collection(book: &El) -> Option<&El> {
    book.child(Local("extLst"))?
        .children(Local("ext"))
        .find(|ext| ext.attr("uri") == Some(URI))?
        .child(Local("customViews"))
}

fn collection_mut(book: &mut El) -> Option<&mut El> {
    book.child_mut(Local("extLst"))?
        .elements_mut()
        .find(|ext| ext.is(Local("ext")) && ext.attr("uri") == Some(URI))?
        .child_mut(Local("customViews"))
}

fn ensure_collection(book: &mut El) -> Result<&mut El, Error> {
    if collection(book).is_none() {
        if book.child(Local("extLst")).is_none() {
            book.push(El::new(qualified(book, "extLst")));
        }
        let extensions = book
            .child_mut(Local("extLst"))
            .ok_or(Error::UnsupportedEdit)?;
        if extensions
            .children(Local("ext"))
            .any(|ext| ext.attr("uri") == Some(URI))
        {
            return Err(Error::Edit(
                "The saved custom-view extension is unreadable.",
            ));
        }
        let entry = El::new(qualified(extensions, "ext"))
            .with_attr("uri", URI)
            .with_child(El::new("skafv:customViews").with_attr("xmlns:skafv", NAMESPACE));
        extensions.push(entry);
    }
    collection_mut(book).ok_or(Error::UnsupportedEdit)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn custom_views_reopen_and_follow_a_renamed_moved_sheet() -> Result<(), Error> {
        let mut book = WorkbookSession::open(crate::new_workbook()?.into())?;
        let sheet = book.add_sheet()?;
        let view = CustomWorksheetView {
            name: "Dashboard".into(),
            sheet,
            range: CellMerge {
                first_row: 3,
                first_col: 4,
                last_row: 7,
                last_col: 6,
            },
            scroll: (212., 120.),
            zoom: 115.,
            gridlines: false,
            headings: true,
            formula_bar: false,
        };
        book.add_worksheet_custom_view(&view)?;
        assert!(book.add_worksheet_custom_view(&view).is_err());
        book.rename_sheet(sheet, "Updated")?;
        book.move_sheet(sheet, 0)?;
        let mut reopened = WorkbookSession::open(book.save_bytes()?.into())?;
        let mut view = view;
        view.sheet = 0;
        assert_eq!(reopened.worksheet_custom_views()?, [view]);
        assert!(reopened.delete_worksheet_custom_view("Dashboard")?);
        assert!(reopened.worksheet_custom_views()?.is_empty());
        Ok(())
    }
}
