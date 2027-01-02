//! Editable Office Math drawings, with a cached typeset layout for the native sheet.

use gridcraft_engine::{Session, io, math};
use opc::LazyPackage;
use serde_json::json;
use xml_tree::{El, Local};

use super::{
    DrawingMarker, WorkbookSession,
    drawings::{read_extent, read_marker, read_rotation},
    pictures::linked_drawing,
};
use crate::{
    Error,
    editing::{PACKAGE_LIMITS, trees},
};

pub use math::{Face as EquationFace, Item as EquationItem, PathCmd as EquationPathCommand};

const DRAWING: &str = "http://schemas.openxmlformats.org/drawingml/2006/spreadsheetDrawing";
const GRAPHIC: &str = "http://schemas.openxmlformats.org/drawingml/2006/main";
const MARKER: &str = "gridcraft:latex:";
const LIMIT: usize = 32;

#[derive(Debug)]
pub struct WorksheetEquation {
    pub id: u32,
    pub anchor: (u32, u32),
    pub offset: (f32, f32),
    pub size: (f32, f32),
    pub end: Option<DrawingMarker>,
    pub rotation: f32,
    pub(super) drawing_index: usize,
    pub source: String,
    pub layout: math::MathList,
}

impl WorkbookSession {
    pub fn worksheet_equations(&self, sheet: usize) -> &[WorksheetEquation] {
        self.model
            .equations
            .get(self.sheet_at(sheet))
            .map_or(&[], Vec::as_slice)
    }

    pub fn insert_worksheet_equation(
        &mut self,
        sheet: usize,
        anchor: (u32, u32),
        source: &str,
    ) -> Result<(), Error> {
        self.check_layout_target(self.sheet_at(sheet), anchor.0, anchor.1)?;
        let source = source.trim();
        if source.is_empty()
            || source.len() > math::MAX_SOURCE_BYTES
            || !source.chars().all(xml_tree::is_xml_char)
        {
            return Err(Error::Edit("Enter a valid LaTeX equation."));
        }
        if self.worksheet_equations(sheet).len() >= LIMIT {
            return Err(Error::Edit(
                "This worksheet has reached its supported equation limit.",
            ));
        }
        let mut equation = generated_anchor(source)?;
        // A one-cell anchor preserves the equation's physical extent when column
        // widths and row heights differ from those of the generated workbook.
        let mut from = El::new("xdr:from");
        for (n, value) in [
            ("col", anchor.1),
            ("colOff", 0),
            ("row", anchor.0),
            ("rowOff", 0),
        ] {
            from.push(El::new(format!("xdr:{n}")).with_text(value.to_string()));
        }
        *equation
            .child_mut(Local("from"))
            .ok_or(Error::UnsupportedEdit)? = from;
        let (draft, id) = self.with_worksheet_drawing(sheet, |id| {
            assign_object_id(&mut equation, id);
            equation
        })?;
        if !draft
            .worksheet_equations(sheet)
            .iter()
            .any(|equation| equation.id == id)
        {
            return Err(Error::Edit(
                "The equation could not be attached to this worksheet.",
            ));
        }
        *self = draft;
        Ok(())
    }
}

fn generated_anchor(source: &str) -> Result<El, Error> {
    let mut scratch = Session::new();
    scratch.new_workbook();
    scratch
        .execute_headless("insert.equation", json!({"latex": source, "cell": "A1"}))
        .map_err(|_| Error::Edit("The equation contains invalid or unsupported LaTeX."))?;
    let doc = scratch.doc().map_err(|_| Error::UnsupportedEdit)?;
    let bytes = io::save_bytes(&doc.wb, "Equation.xlsx").map_err(|_| Error::UnsupportedEdit)?;
    let mut package = LazyPackage::open(&bytes, &PACKAGE_LIMITS)?;
    let (drawing, _) = trees(&mut package, "xl/drawings/drawing1.xml")?;
    let anchor = drawing.elements().next().ok_or(Error::UnsupportedEdit)?;
    let object = anchor.child(Local("AlternateContent")).ok_or(Error::Edit(
        "This LaTeX equation cannot be stored as editable Office Math.",
    ))?;
    let shape = object
        .child(Local("Choice"))
        .and_then(|choice| choice.child(Local("sp")))
        .ok_or(Error::UnsupportedEdit)?;
    let extent = shape
        .child(Local("spPr"))
        .and_then(|props| props.child(Local("xfrm")))
        .and_then(|xfrm| xfrm.child(Local("ext")))
        .ok_or(Error::UnsupportedEdit)?;
    Ok(El::new("xdr:oneCellAnchor")
        .with_attr("xmlns:xdr", DRAWING)
        .with_attr("xmlns:a", GRAPHIC)
        .with_child(El::new("xdr:from"))
        .with_child(
            El::new("xdr:ext")
                .with_attr("cx", extent.attr("cx").ok_or(Error::UnsupportedEdit)?)
                .with_attr("cy", extent.attr("cy").ok_or(Error::UnsupportedEdit)?),
        )
        .with_child(object.clone())
        .with_child(El::new("xdr:clientData")))
}

fn assign_object_id(node: &mut El, id: u32) {
    if node.is(Local("cNvPr")) {
        node.set_attr("id", id);
        node.set_attr("name", format!("Equation {id}"));
    }
    for child in node.elements_mut() {
        assign_object_id(child, id);
    }
}

pub(super) fn read_worksheet_equations(
    worksheet: &El,
    package: &mut LazyPackage<'_>,
    path: &str,
) -> Vec<WorksheetEquation> {
    let Ok(Some(path)) = linked_drawing(package, path, worksheet) else {
        return Vec::new();
    };
    let Ok((drawing, _)) = trees(package, &path) else {
        return Vec::new();
    };
    drawing
        .elements()
        .enumerate()
        .filter_map(|(index, anchor)| Some((index, find_equation(anchor)?)))
        .take(LIMIT)
        .filter_map(|(index, equation)| read_equation(index, equation))
        .collect()
}

fn find_equation(anchor: &El) -> Option<(&El, &El, &str)> {
    let shape = anchor
        .child(Local("AlternateContent"))?
        .child(Local("Choice"))?
        .child(Local("sp"))?;
    let props = shape.child(Local("nvSpPr"))?.child(Local("cNvPr"))?;
    let (marker, source) = props.attr("descr")?.strip_prefix(MARKER)?.split_once(':')?;
    (marker.len() == 16 && source.len() <= math::MAX_SOURCE_BYTES)
        .then_some((anchor, shape, source))
}

fn read_equation(
    drawing_index: usize,
    (anchor, shape, source): (&El, &El, &str),
) -> Option<WorksheetEquation> {
    let props = shape.child(Local("nvSpPr"))?.child(Local("cNvPr"))?;
    let start = read_marker(anchor.child(Local("from"))?)?;
    let end = anchor.child(Local("to")).and_then(read_marker);
    let extent = anchor.child(Local("ext")).or_else(|| {
        shape
            .child(Local("spPr"))?
            .child(Local("xfrm"))?
            .child(Local("ext"))
    })?;
    let (width, height) = read_extent(extent)?;
    Some(WorksheetEquation {
        id: props.attr("id")?.parse().ok()?,
        anchor: start.cell,
        offset: start.offset,
        size: (width.clamp(1., 20_000.), height.clamp(1., 20_000.)),
        end,
        rotation: read_rotation(shape),
        drawing_index,
        source: source.to_owned(),
        layout: math::layout(source).ok()?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{ShapePreset, new_workbook};

    #[test]
    fn worksheet_equation_roundtrips_editable_math_without_replacing_existing_shapes() {
        let original = new_workbook().unwrap();
        let mut book = WorkbookSession::open(original.into()).unwrap();
        book.insert_worksheet_shape(0, (0, 0), ShapePreset::Rectangle, "", 0x335599)
            .unwrap();
        let source = r"\frac{x^2}{y}";
        book.insert_worksheet_equation(0, (2, 3), source).unwrap();
        let bytes = book.save_bytes().unwrap();
        let reopened = WorkbookSession::open(bytes.clone().into()).unwrap();
        let [equation] = reopened.worksheet_equations(0) else {
            panic!("Missing equation")
        };
        assert_eq!(equation.anchor, (2, 3));
        assert_eq!(equation.source, source);
        assert_ne!(equation.id, reopened.worksheet_shapes(0)[0].id);
        assert!(
            equation
                .layout
                .items
                .iter()
                .any(|item| matches!(item, EquationItem::Rule(_)))
        );
        let mut package = LazyPackage::open(&bytes, &PACKAGE_LIMITS).unwrap();
        let (drawing, _) = trees(&mut package, "xl/drawings/drawing1.xml").unwrap();
        let xml = opc::encode_xml(&drawing);
        assert!(String::from_utf8_lossy(&xml).contains("<m:f>"));
        if let Some(path) = std::env::var_os("SKAF_SHEET_EQUATION_WORKBOOK") {
            std::fs::write(path, bytes).unwrap();
        }
    }
}
