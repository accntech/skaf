//! Frozen rows and columns in the primary worksheet view.

use std::collections::BTreeMap;

use opc::LazyPackage;
use xml_tree::{El, Local, Node};

use super::{WorkbookSession, grid};
use crate::{
    Error, Workbook,
    editing::{PACKAGE_LIMITS, Parts, qualified, trees},
};

impl WorkbookSession {
    /// Freeze the leading rows and columns in the worksheet's primary view.
    /// Pass zero on both axes to clear an existing freeze.
    pub fn set_frozen_panes(
        &mut self,
        position: usize,
        rows: u32,
        columns: u32,
    ) -> Result<bool, Error> {
        grid::coordinate(rows, columns)?;
        self.check_sheet(self.sheet_at(position))?;
        let current = self
            .sheet_layout(position)
            .map_or((0, 0), |layout| (layout.frozen_rows, layout.frozen_cols));
        if current == (rows, columns) {
            return Ok(false);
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
        write_frozen_panes(&mut worksheet, rows, columns)?;
        let mut replacements =
            BTreeMap::from([(opc::normalize(part), opc::encode_xml(&worksheet))]);
        if rows != 0 || columns != 0 {
            let (mut workbook, _) = trees(&mut package, &parts.main)?;
            if ensure_workbook_view(&mut workbook) {
                replacements.insert(opc::normalize(&parts.main), opc::encode_xml(&workbook));
            }
        }
        let next = opc::rewrite_parts(&bytes, &PACKAGE_LIMITS, replacements)?;
        self.install_structural_bytes(next)?;
        Ok(true)
    }
}

fn ensure_workbook_view(workbook: &mut El) -> bool {
    if let Some(views) = workbook.child_mut(Local("bookViews")) {
        if views.child(Local("workbookView")).is_some() {
            return false;
        }
        views.push(El::new(qualified(views, "workbookView")));
        return true;
    }
    let index = workbook
        .children
        .iter()
        .position(|node| matches!(node, Node::El(el) if el.is(Local("sheets"))))
        .unwrap_or(workbook.children.len());
    let views = El::new(qualified(workbook, "bookViews"))
        .with_child(El::new(qualified(workbook, "workbookView")));
    workbook.children.insert(index, views.into());
    true
}

pub(in crate::editing) fn primary_view(worksheet: &El) -> Option<&El> {
    let views = worksheet.child(Local("sheetViews"))?;
    match views.children.get(primary_view_index(views)?)? {
        Node::El(view) => Some(view),
        _ => None,
    }
}

fn primary_view_index(views: &El) -> Option<usize> {
    let mut first = None;
    for (index, node) in views.children.iter().enumerate() {
        if let Node::El(view) = node
            && view.is(Local("sheetView"))
        {
            if view.attr("workbookViewId") == Some("0") {
                return Some(index);
            }
            first.get_or_insert(index);
        }
    }
    first
}

pub(in crate::editing) fn frozen_counts(view: &El) -> (u32, u32) {
    let Some(pane) = frozen_pane(view) else {
        return (0, 0);
    };
    let count = |axis, limit: u32| {
        pane.attr(axis)
            .and_then(|raw| raw.parse::<f64>().ok())
            .filter(|value| value.is_finite())
            .map_or(0, |value| {
                value.round().clamp(0.0, (limit - 1).into()) as u32
            })
    };
    (
        count("ySplit", grid::MAX_ROWS),
        count("xSplit", grid::MAX_COLUMNS),
    )
}

pub(in crate::editing) fn frozen_top_left(view: &El) -> Option<(u32, u32)> {
    let (row, column) = grid::cell_ref(frozen_pane(view)?.attr("topLeftCell")?).ok()?;
    let (rows, columns) = frozen_counts(view);
    Some((row.max(rows), column.max(columns)))
}

fn frozen_pane(view: &El) -> Option<&El> {
    view.child(Local("pane"))
        .filter(|pane| matches!(pane.attr("state"), Some("frozen" | "frozenSplit")))
}

fn write_frozen_panes(worksheet: &mut El, rows: u32, columns: u32) -> Result<(), Error> {
    if worksheet.child(Local("sheetViews")).is_none() {
        let index = worksheet
            .children
            .iter()
            .position(|node| {
                matches!(node, Node::El(el) if !matches!(el.local(), "sheetPr" | "dimension"))
            })
            .unwrap_or(worksheet.children.len());
        worksheet
            .children
            .insert(index, El::new(qualified(worksheet, "sheetViews")).into());
    }
    let views = worksheet
        .child_mut(Local("sheetViews"))
        .ok_or(Error::Edit("The worksheet views could not be written."))?;
    let index = primary_view_index(views).unwrap_or_else(|| {
        let index = views.children.len();
        views.push(El::new(qualified(views, "sheetView")).with_attr("workbookViewId", 0));
        index
    });
    let Node::El(view) = &mut views.children[index] else {
        return Err(Error::Edit("The worksheet view could not be written."));
    };

    let old_active = view
        .child(Local("pane"))
        .and_then(|pane| pane.attr("activePane"))
        .unwrap_or("topLeft");
    let mut selection = view
        .children(Local("selection"))
        .find(|selection| selection.attr("pane").unwrap_or("topLeft") == old_active)
        .or_else(|| view.child(Local("selection")))
        .cloned();
    view.children
        .retain(|node| !matches!(node, Node::El(el) if matches!(el.local(), "pane" | "selection")));

    if rows != 0 || columns != 0 {
        let anchor = selection
            .as_ref()
            .and_then(|selection| selection.attr("activeCell"))
            .and_then(|cell| grid::cell_ref(cell).ok())
            .unwrap_or((rows, columns));
        let active_pane = match (
            rows != 0 && anchor.0 >= rows,
            columns != 0 && anchor.1 >= columns,
        ) {
            (true, true) => "bottomRight",
            (true, false) => "bottomLeft",
            (false, true) => "topRight",
            (false, false) => "topLeft",
        };
        let mut pane = El::new(qualified(view, "pane"))
            .with_attr("topLeftCell", grid::reference((rows, columns)))
            .with_attr("activePane", active_pane)
            .with_attr("state", "frozen");
        if rows != 0 {
            pane.set_attr("ySplit", rows);
        }
        if columns != 0 {
            pane.set_attr("xSplit", columns);
        }
        view.children.insert(0, pane.into());
        let selection = selection.get_or_insert_with(|| {
            let active_cell = grid::reference(anchor);
            El::new(qualified(view, "selection"))
                .with_attr("activeCell", &active_cell)
                .with_attr("sqref", active_cell)
        });
        selection.set_attr("pane", active_pane);
    } else if let Some(selection) = &mut selection {
        selection.remove_attr("pane");
    }
    if let Some(selection) = selection {
        let index = usize::from(rows != 0 || columns != 0);
        view.children.insert(index, selection.into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::editing::CellValue;

    #[test]
    fn frozen_panes_round_trip_per_sheet_and_clear() -> Result<(), Error> {
        let mut book = WorkbookSession::open(crate::new_workbook()?.into())?;
        let second = book.add_sheet()?;
        book.set_cell(0, 0, 0, CellValue::Text("Retain this edit"))?;
        assert!(book.set_frozen_panes(0, 321, 259)?);
        assert!(book.set_frozen_panes(second, 1, 0)?);
        assert!(!book.set_frozen_panes(second, 1, 0)?);
        assert!(book.set_frozen_panes(0, grid::MAX_ROWS, 0).is_err());

        let bytes = book.save_bytes()?;
        let parts = Parts::open(&Workbook::open(&bytes)?)?;
        let mut package = LazyPackage::open(&bytes, &PACKAGE_LIMITS)?;
        let (_, workbook) = trees(&mut package, &parts.main)?;
        assert!(
            workbook
                .child("x:bookViews")
                .unwrap()
                .child("x:workbookView")
                .is_some()
        );
        let mut book = WorkbookSession::open(bytes.into())?;
        let first_layout = book.sheet_layout(0).unwrap();
        assert_eq!(
            (first_layout.frozen_rows, first_layout.frozen_cols),
            (321, 259)
        );
        let second_layout = book.sheet_layout(second).unwrap();
        assert_eq!(
            (second_layout.frozen_rows, second_layout.frozen_cols),
            (1, 0)
        );
        assert_eq!(book.cell(0, 0, 0)?.value.unwrap().text, "Retain this edit");
        assert!(book.set_frozen_panes(0, 0, 0)?);
        assert!(book.set_frozen_panes(second, 0, 1)?);

        let book = WorkbookSession::open(book.save_bytes()?.into())?;
        let first_layout = book.sheet_layout(0).unwrap();
        assert_eq!((first_layout.frozen_rows, first_layout.frozen_cols), (0, 0));
        let second_layout = book.sheet_layout(second).unwrap();
        assert_eq!(
            (second_layout.frozen_rows, second_layout.frozen_cols),
            (0, 1)
        );
        Ok(())
    }

    #[test]
    fn frozen_pane_import_preserves_a_scrolled_body_origin() {
        let view = |origin: &str, state: &str| {
            El::new("x:sheetView").with_child(
                El::new("x:pane")
                    .with_attr("xSplit", 3)
                    .with_attr("ySplit", 2)
                    .with_attr("state", state)
                    .with_attr("topLeftCell", origin),
            )
        };
        assert_eq!(frozen_top_left(&view("G8", "frozenSplit")), Some((7, 6)));
        assert_eq!(frozen_top_left(&view("A1", "frozen")), Some((2, 3)));
        assert_eq!(frozen_top_left(&view("G8", "split")), None);
        assert_eq!(frozen_top_left(&view("invalid", "frozen")), None);
    }

    #[test]
    fn updates_the_primary_view_preserving_its_active_cell_and_other_windows() -> Result<(), Error>
    {
        let mut sheet = El::new("x:worksheet").with_child(
            El::new("x:sheetViews")
                .with_child(
                    El::new("x:sheetView")
                        .with_attr("workbookViewId", 1)
                        .with_child(El::new("x:pane").with_attr("state", "split")),
                )
                .with_child(
                    El::new("x:sheetView")
                        .with_attr("workbookViewId", 0)
                        .with_attr("zoomScale", 120)
                        .with_child(El::new("x:selection").with_attr("activeCell", "D7")),
                ),
        );
        let first_view = sheet.child("x:sheetViews").unwrap().children[0].clone();
        write_frozen_panes(&mut sheet, 2, 3)?;
        let primary = primary_view(&sheet).unwrap();
        assert_eq!(frozen_counts(primary), (2, 3));
        assert_eq!(primary.attr("zoomScale"), Some("120"));
        let pane = primary.child("x:pane").unwrap();
        assert_eq!(pane.attr("state"), Some("frozen"));
        assert_eq!(pane.attr("topLeftCell"), Some("D3"));
        assert_eq!(pane.attr("activePane"), Some("bottomRight"));
        let selection = primary.child("x:selection").unwrap();
        assert_eq!(selection.attr("activeCell"), Some("D7"));
        assert_eq!(selection.attr("pane"), Some("bottomRight"));

        write_frozen_panes(&mut sheet, 0, 0)?;
        let primary = primary_view(&sheet).unwrap();
        assert!(primary.child("x:pane").is_none());
        let selection = primary.child("x:selection").unwrap();
        assert_eq!(selection.attr("activeCell"), Some("D7"));
        assert_eq!(selection.attr("pane"), None);
        assert_eq!(sheet.child("x:sheetViews").unwrap().children[0], first_view);
        Ok(())
    }
}
