//! Placement shared by floating worksheet drawings.

use std::collections::BTreeMap;

use opc::LazyPackage;
use xml_tree::{El, Local, Node};

use super::{WorkbookSession, grid, pictures::linked_drawing};
use crate::{
    Error, Workbook,
    editing::{PACKAGE_LIMITS, Parts, qualified, trees},
};

pub(super) const EMU_PER_PIXEL: f32 = 9525.;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DrawingMarker {
    pub cell: (u32, u32),
    pub offset: (f32, f32),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DrawingObject {
    Chart(usize),
    Picture(usize),
    Shape(usize),
    Equation(usize),
}

const ROTATION_UNITS: f32 = 60_000.;
const DRAWING_MAIN: &str = "http://schemas.openxmlformats.org/drawingml/2006/main";

pub(super) fn read_rotation(shape: &El) -> f32 {
    shape
        .child(Local("spPr"))
        .and_then(|props| props.child_attr(Local("xfrm"), "rot"))
        .and_then(|angle| angle.parse::<i32>().ok())
        .map_or(0., |angle| (angle as f32 / ROTATION_UNITS).rem_euclid(360.))
}

pub(super) fn read_marker(marker: &El) -> Option<DrawingMarker> {
    let number = |tag| marker.child(Local(tag))?.deep_text().parse::<u32>().ok();
    Some(DrawingMarker {
        cell: grid::coordinate(number("row")?, number("col")?).ok()?,
        offset: (
            number("colOff").unwrap_or(0) as f32 / EMU_PER_PIXEL,
            number("rowOff").unwrap_or(0) as f32 / EMU_PER_PIXEL,
        ),
    })
}

pub(super) fn write_marker(marker: &mut El, value: DrawingMarker) {
    let (row, col) = value.cell;
    let (x, y) = value.offset;
    for (index, (name, value)) in [
        ("col", col),
        ("colOff", emu(x)),
        ("row", row),
        ("rowOff", emu(y)),
    ]
    .into_iter()
    .enumerate()
    {
        let value = value.to_string();
        if let Some(child) = marker.child_mut(Local(name)) {
            child.children = vec![Node::Text(value)];
        } else {
            let child = El::new(qualified(marker, name)).with_text(value);
            marker
                .children
                .insert(index.min(marker.children.len()), child.into());
        }
    }
}

fn emu(pixels: f32) -> u32 {
    (pixels * EMU_PER_PIXEL).round() as u32
}

pub(super) fn read_extent(extent: &El) -> Option<(f32, f32)> {
    let size = |name| Some(extent.attr(name)?.parse::<u32>().ok()? as f32 / EMU_PER_PIXEL);
    Some((size("cx")?, size("cy")?))
}

impl WorkbookSession {
    pub fn has_drawing(&self, sheet: usize, object: DrawingObject) -> bool {
        self.drawing_index(sheet, object).is_some()
    }

    fn drawing_index(&self, sheet: usize, object: DrawingObject) -> Option<usize> {
        Some(match object {
            DrawingObject::Chart(index) => self.worksheet_charts(sheet).get(index)?.drawing_index,
            DrawingObject::Picture(index) => {
                self.worksheet_pictures(sheet).get(index)?.drawing_index
            }
            DrawingObject::Shape(index) => self.worksheet_shapes(sheet).get(index)?.drawing_index,
            DrawingObject::Equation(index) => {
                self.worksheet_equations(sheet).get(index)?.drawing_index
            }
        })
    }

    pub fn resize_drawing(
        &mut self,
        sheet: usize,
        object: DrawingObject,
        start: DrawingMarker,
        end: DrawingMarker,
        size: (f32, f32),
    ) -> Result<bool, Error> {
        let max = u32::MAX as f32 / EMU_PER_PIXEL;
        validate_marker(start)?;
        validate_marker(end)?;
        if [size.0, size.1]
            .into_iter()
            .any(|length| !(1. / EMU_PER_PIXEL..=max).contains(&length))
        {
            return Err(Error::Edit("Invalid drawing size."));
        }
        self.edit_drawing(sheet, object, |anchor, element| {
            let missing = || Error::Edit("The drawing is no longer available.");
            move_anchor(anchor, start, end)?;
            if anchor.child(Local("to")).is_none() {
                write_extent(anchor.child_mut(Local("ext")).ok_or_else(missing)?, size);
            }

            let object_xml = anchor.child_mut(Local(element)).ok_or_else(missing)?;
            match object {
                DrawingObject::Picture(_) | DrawingObject::Shape(_) => {
                    write_shape_extent(object_xml, size)
                }
                DrawingObject::Equation(_) => {
                    for_equation_shape(object_xml, |shape| write_shape_extent(shape, size))
                }
                DrawingObject::Chart(_) => {}
            }

            Ok(true)
        })
    }

    pub fn move_drawing(
        &mut self,
        sheet: usize,
        object: DrawingObject,
        start: DrawingMarker,
        end: DrawingMarker,
    ) -> Result<bool, Error> {
        validate_marker(start)?;
        validate_marker(end)?;
        self.edit_drawing(sheet, object, |anchor, _| move_anchor(anchor, start, end))
    }

    pub fn drawing_rotation(&self, sheet: usize, object: DrawingObject) -> Option<f32> {
        Some(match object {
            DrawingObject::Chart(_) => return None,
            DrawingObject::Picture(index) => self.worksheet_pictures(sheet).get(index)?.rotation,
            DrawingObject::Shape(index) => self.worksheet_shapes(sheet).get(index)?.rotation,
            DrawingObject::Equation(index) => self.worksheet_equations(sheet).get(index)?.rotation,
        })
    }

    pub fn rotate_drawing(
        &mut self,
        sheet: usize,
        object: DrawingObject,
        degrees: f32,
    ) -> Result<bool, Error> {
        let current = self
            .drawing_rotation(sheet, object)
            .ok_or(Error::UnsupportedEdit)?;
        if !degrees.is_finite() {
            return Err(Error::Edit("Invalid drawing rotation."));
        }
        let units =
            |angle: f32| ((angle.rem_euclid(360.) * ROTATION_UNITS).round() as u32) % 21_600_000;
        let angle = units(degrees);
        if angle == units(current) {
            return Ok(false);
        }
        self.edit_drawing(sheet, object, |anchor, element| {
            let content = anchor
                .child_mut(Local(element))
                .ok_or(Error::UnsupportedEdit)?;
            if matches!(object, DrawingObject::Equation(_)) {
                for_equation_shape(content, |shape| write_rotation(shape, angle));
            } else {
                write_rotation(content, angle);
            }
            Ok(true)
        })
    }

    fn edit_drawing(
        &mut self,
        sheet: usize,
        object: DrawingObject,
        edit: impl FnOnce(&mut El, &'static str) -> Result<bool, Error>,
    ) -> Result<bool, Error> {
        if let Some(rules) = self.check_sheet(self.sheet_at(sheet))? {
            rules.check_protection()?;
        }
        let missing = || Error::Edit("The drawing is no longer available.");
        let index = self.drawing_index(sheet, object).ok_or_else(missing)?;
        let bytes = self.save_bytes()?;
        let parts = Parts::open(&Workbook::open(&bytes)?)?;
        let sheet_path = parts
            .sheets
            .get(sheet)
            .and_then(Option::as_deref)
            .ok_or_else(missing)?;
        let mut package = LazyPackage::open(&bytes, &PACKAGE_LIMITS)?;
        let worksheet = trees(&mut package, sheet_path)?.1;
        let path = linked_drawing(&mut package, sheet_path, &worksheet)?.ok_or_else(missing)?;
        let mut drawing = trees(&mut package, &path)?.0;
        let anchor = drawing.elements_mut().nth(index).ok_or_else(missing)?;

        let element = match object {
            DrawingObject::Chart(_) => "graphicFrame",
            DrawingObject::Picture(_) => "pic",
            DrawingObject::Shape(_) => "sp",
            DrawingObject::Equation(_) => "AlternateContent",
        };
        if anchor.child(Local(element)).is_none() {
            return Err(missing());
        }
        if !edit(anchor, element)? {
            return Ok(false);
        }
        self.install_structural_bytes(opc::rewrite_parts(
            &bytes,
            &PACKAGE_LIMITS,
            BTreeMap::from([(opc::normalize(&path), opc::encode_xml(&drawing))]),
        )?)?;
        Ok(true)
    }
}

fn validate_marker(marker: DrawingMarker) -> Result<(), Error> {
    grid::coordinate(marker.cell.0, marker.cell.1)?;
    let max = u32::MAX as f32 / EMU_PER_PIXEL;
    if [marker.offset.0, marker.offset.1]
        .into_iter()
        .any(|offset| !(0.0..=max).contains(&offset))
    {
        return Err(Error::Edit("Invalid drawing position."));
    }
    Ok(())
}

fn move_anchor(anchor: &mut El, start: DrawingMarker, end: DrawingMarker) -> Result<bool, Error> {
    let from = anchor
        .child_mut(Local("from"))
        .ok_or(Error::UnsupportedEdit)?;
    let mut changed = read_marker(from) != Some(start);
    if changed {
        write_marker(from, start);
    }
    if let Some(to) = anchor.child_mut(Local("to")) {
        if (end.cell.0, end.offset.1) < (start.cell.0, start.offset.1)
            || (end.cell.1, end.offset.0) < (start.cell.1, start.offset.0)
        {
            return Err(Error::Edit("Invalid drawing size."));
        }
        if read_marker(to) != Some(end) {
            write_marker(to, end);
            changed = true;
        }
    }
    Ok(changed)
}

fn write_extent(extent: &mut El, (width, height): (f32, f32)) {
    extent.set_attr("cx", emu(width));
    extent.set_attr("cy", emu(height));
}

fn write_shape_extent(shape: &mut El, size: (f32, f32)) {
    if let Some(extent) = shape
        .child_mut(Local("spPr"))
        .and_then(|props| props.child_mut(Local("xfrm")))
        .and_then(|transform| transform.child_mut(Local("ext")))
    {
        write_extent(extent, size);
    }
}

fn for_equation_shape(content: &mut El, mut edit: impl FnMut(&mut El)) {
    for branch in content
        .elements_mut()
        .filter(|item| matches!(item.local(), "Choice" | "Fallback"))
    {
        for shape in branch
            .elements_mut()
            .filter(|item| matches!(item.local(), "sp" | "pic"))
        {
            edit(shape);
        }
    }
}

fn write_rotation(shape: &mut El, angle: u32) {
    let Some(props) = shape.child_mut(Local("spPr")) else {
        return;
    };
    if let Some(transform) = props.child_mut(Local("xfrm")) {
        if angle == 0 {
            transform.remove_attr("rot");
        } else {
            transform.set_attr("rot", angle);
        }
    } else if angle != 0 {
        props.children.insert(
            0,
            El::new("a:xfrm")
                .with_attr("xmlns:a", DRAWING_MAIN)
                .with_attr("rot", angle)
                .into(),
        );
    }
}
