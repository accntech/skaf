//! Cell-anchored DrawingML shapes and text boxes.

use std::collections::BTreeMap;

use opc::LazyPackage;
use xml_tree::{El, Local};

use super::{
    DrawingMarker, WorkbookSession,
    charts::{attach_relation, override_type},
    drawings::{read_extent, read_marker, read_rotation},
    pictures::{linked_drawing, unused_part, write_drawing_link},
};
use crate::{
    Error, Workbook,
    editing::{
        PACKAGE_LIMITS, Parts,
        session::clipboard_metadata::table_movement::{CONTENT_TYPES, TRANSITIONAL, namespace},
        trees,
    },
};

const DRAWING: &str = "http://schemas.openxmlformats.org/drawingml/2006/spreadsheetDrawing";
const GRAPHIC: &str = "http://schemas.openxmlformats.org/drawingml/2006/main";
const EMUS: f32 = 9_525.;
const LIMIT: usize = 128;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ShapePreset {
    Rectangle,
    RoundedRectangle,
    Ellipse,
    Diamond,
    RightArrow,
    Star,
    Heart,
    Lightning,
    TextBox,
    WordArt,
}

impl ShapePreset {
    pub fn label(self) -> &'static str {
        match self {
            Self::Rectangle => "Rectangle",
            Self::RoundedRectangle => "Rounded Rectangle",
            Self::Ellipse => "Ellipse",
            Self::Diamond => "Diamond",
            Self::RightArrow => "Right Arrow",
            Self::Star => "Star",
            Self::Heart => "Heart",
            Self::Lightning => "Lightning",
            Self::TextBox => "Text Box",
            Self::WordArt => "WordArt",
        }
    }

    fn name(self) -> &'static str {
        match self {
            Self::Rectangle | Self::TextBox | Self::WordArt => "rect",
            Self::RoundedRectangle => "roundRect",
            Self::Ellipse => "ellipse",
            Self::Diamond => "diamond",
            Self::RightArrow => "rightArrow",
            Self::Star => "star5",
            Self::Heart => "heart",
            Self::Lightning => "lightningBolt",
        }
    }

    pub fn text_box(self) -> bool {
        matches!(self, Self::TextBox | Self::WordArt)
    }
}

#[derive(Debug)]
pub struct WorksheetShape {
    pub id: u32,
    pub preset: ShapePreset,
    pub anchor: (u32, u32),
    pub offset: (f32, f32),
    pub size: (f32, f32),
    pub end: Option<DrawingMarker>,
    pub rotation: f32,
    pub(super) drawing_index: usize,
    pub text: String,
    pub fill: Option<u32>,
    pub text_color: u32,
}

impl WorkbookSession {
    pub fn worksheet_shapes(&self, sheet: usize) -> &[WorksheetShape] {
        self.model
            .shapes
            .get(self.sheet_at(sheet))
            .map_or(&[], Vec::as_slice)
    }

    pub fn insert_worksheet_shape(
        &mut self,
        sheet: usize,
        anchor: (u32, u32),
        preset: ShapePreset,
        text: &str,
        accent: u32,
    ) -> Result<(), Error> {
        self.check_layout_target(self.sheet_at(sheet), anchor.0, anchor.1)?;
        if text.encode_utf16().count() > 1024
            || !text.chars().all(xml_tree::is_xml_char)
            || accent > 0xff_ffff
        {
            return Err(Error::Edit(
                "Use a valid color and up to 1,024 text characters.",
            ));
        }
        if preset.text_box() && text.trim().is_empty() {
            return Err(Error::Edit("Enter text for the drawing."));
        }
        if self.worksheet_shapes(sheet).len() >= LIMIT {
            return Err(Error::Edit(
                "This worksheet has reached its supported shape limit.",
            ));
        }
        let (draft, id) = self
            .with_worksheet_drawing(sheet, |id| shape_anchor(anchor, id, preset, text, accent))?;
        if !draft
            .worksheet_shapes(sheet)
            .iter()
            .any(|shape| shape.id == id)
        {
            return Err(Error::Edit(
                "The shape could not be attached to this worksheet.",
            ));
        }
        *self = draft;
        Ok(())
    }

    pub(super) fn with_worksheet_drawing(
        &self,
        sheet: usize,
        make_anchor: impl FnOnce(u32) -> El,
    ) -> Result<(Self, u32), Error> {
        let bytes = self.save_bytes()?;
        let parts = Parts::open(&Workbook::open(&bytes)?)?;
        let path = parts
            .sheets
            .get(sheet)
            .and_then(Option::as_deref)
            .ok_or(Error::UnsupportedEdit)?;
        let mut package = LazyPackage::open(&bytes, &PACKAGE_LIMITS)?;
        let (mut worksheet, canonical) = trees(&mut package, path)?;
        if namespace(&worksheet) != Some(TRANSITIONAL) {
            return Err(Error::Edit(
                "Drawings can be added to standard Excel XML worksheets.",
            ));
        }
        let attached = linked_drawing(&mut package, path, &canonical)?;
        let mut replacements = BTreeMap::new();
        let mut additions = BTreeMap::new();
        let (drawing_path, mut drawing) = if let Some(path) = &attached {
            (path.clone(), trees(&mut package, path)?.0)
        } else {
            let mut types = trees(&mut package, CONTENT_TYPES)?.0;
            let draw = unused_part(
                &package,
                &types,
                opc::dir_of(&parts.main),
                "drawings/drawing",
                "xml",
            )?;
            let link = attach_relation(
                &mut package,
                path,
                &draw,
                "drawing",
                &mut replacements,
                &mut additions,
            )?;
            write_drawing_link(&mut worksheet, &link);
            override_type(
                &mut types,
                &draw,
                "application/vnd.openxmlformats-officedocument.drawing+xml",
            );
            replacements.insert(opc::normalize(path), opc::encode_xml(&worksheet));
            replacements.insert(opc::normalize(CONTENT_TYPES), opc::encode_xml(&types));
            (draw, El::new("xdr:wsDr").with_attr("xmlns:xdr", DRAWING))
        };
        if !drawing.is(Local("wsDr")) {
            return Err(Error::Edit("The worksheet drawing format is unsupported."));
        }
        let id = next_object_id(&drawing)?;
        drawing.push(make_anchor(id));
        if attached.is_some() {
            replacements.insert(opc::normalize(&drawing_path), opc::encode_xml(&drawing));
        } else {
            additions.insert(drawing_path, opc::encode_xml(&drawing));
        }
        let mut draft = self.clone();
        draft.install_structural_bytes(opc::rewrite_parts_with_additions(
            &bytes,
            &PACKAGE_LIMITS,
            replacements,
            additions,
        )?)?;
        Ok((draft, id))
    }
}

fn next_object_id(drawing: &El) -> Result<u32, Error> {
    let mut frontier = vec![drawing];
    let mut largest = 0;
    while let Some(node) = frontier.pop() {
        if node.is(Local("cNvPr")) {
            largest = largest.max(
                node.attr("id")
                    .and_then(|number| number.parse::<u32>().ok())
                    .unwrap_or(0),
            );
        }
        frontier.extend(node.elements());
    }
    largest.checked_add(1).ok_or(Error::TooLarge)
}

fn rgb(paint: u32) -> El {
    El::new("a:solidFill").with_child(El::new("a:srgbClr").with_attr("val", format!("{paint:06X}")))
}

fn shape_anchor(
    (row, col): (u32, u32),
    id: u32,
    preset: ShapePreset,
    text: &str,
    accent: u32,
) -> El {
    let xdr = |name: &str| El::new(format!("xdr:{name}"));
    let a = |name: &str| El::new(format!("a:{name}"));
    let (width, height) = match preset {
        ShapePreset::TextBox | ShapePreset::WordArt => (230., 90.),
        ShapePreset::Star | ShapePreset::Heart | ShapePreset::Lightning => (92., 92.),
        _ => (150., 90.),
    };
    let (width, height) = ((width * EMUS) as u32, (height * EMUS) as u32);
    let mut props = xdr("cNvSpPr");
    if preset.text_box() {
        props.set_attr("txBox", 1);
    }
    let mut shape = xdr("sp").with_child(
        xdr("nvSpPr")
            .with_child(
                xdr("cNvPr")
                    .with_attr("id", id)
                    .with_attr("name", format!("{} {id}", preset.label())),
            )
            .with_child(props),
    );
    let fill = if preset.text_box() {
        a("noFill")
    } else {
        rgb(accent)
    };
    shape.push(
        xdr("spPr")
            .with_child(
                a("xfrm")
                    .with_child(a("off").with_attr("x", 0).with_attr("y", 0))
                    .with_child(a("ext").with_attr("cx", width).with_attr("cy", height)),
            )
            .with_child(
                a("prstGeom")
                    .with_attr("prst", preset.name())
                    .with_child(a("avLst")),
            )
            .with_child(fill)
            .with_child(a("ln").with_child(a("noFill"))),
    );
    if !text.is_empty() {
        let mut body_props = a("bodyPr").with_attr("anchor", "ctr");
        if preset == ShapePreset::WordArt {
            body_props.push(
                a("prstTxWarp")
                    .with_attr("prst", "textPlain")
                    .with_child(a("avLst")),
            );
        }
        let paint = if preset.text_box() { accent } else { 0xff_ffff };
        let mut body = xdr("txBody")
            .with_child(body_props)
            .with_child(a("lstStyle"));
        for line in text.lines() {
            let mut font = a("rPr").with_attr(
                "sz",
                if preset == ShapePreset::WordArt {
                    2400
                } else {
                    1200
                },
            );
            if preset == ShapePreset::WordArt {
                font.set_attr("b", 1);
            }
            font.push(rgb(paint));
            body.push(
                a("p")
                    .with_child(a("pPr").with_attr("algn", "ctr"))
                    .with_child(a("r").with_child(font).with_child(a("t").with_text(line))),
            );
        }
        shape.push(body);
    }
    xdr("oneCellAnchor")
        .with_attr("xmlns:xdr", DRAWING)
        .with_attr("xmlns:a", GRAPHIC)
        .with_child(
            xdr("from")
                .with_child(xdr("col").with_text(col.to_string()))
                .with_child(xdr("colOff").with_text("0"))
                .with_child(xdr("row").with_text(row.to_string()))
                .with_child(xdr("rowOff").with_text("0")),
        )
        .with_child(xdr("ext").with_attr("cx", width).with_attr("cy", height))
        .with_child(shape)
        .with_child(xdr("clientData"))
}

pub(super) fn read_worksheet_shapes(
    worksheet: &El,
    package: &mut LazyPackage<'_>,
    path: &str,
) -> Vec<WorksheetShape> {
    let Ok(Some(path)) = linked_drawing(package, path, worksheet) else {
        return Vec::new();
    };
    let Ok((drawing, _)) = trees(package, &path) else {
        return Vec::new();
    };
    drawing
        .elements()
        .enumerate()
        .filter(|(_, anchor)| matches!(anchor.local(), "oneCellAnchor" | "twoCellAnchor"))
        .filter_map(|(index, anchor)| read_shape(index, anchor))
        .take(LIMIT)
        .collect()
}

fn read_shape(drawing_index: usize, anchor: &El) -> Option<WorksheetShape> {
    let sp = anchor.child(Local("sp"))?;
    let geometry = sp.child(Local("spPr"))?;
    let props = sp.child(Local("nvSpPr"))?;
    let id = props.child(Local("cNvPr"))?.attr("id")?.parse().ok()?;
    let text_body = sp.child(Local("txBody"));
    let preset = if text_body
        .and_then(|body| body.child(Local("bodyPr")))
        .and_then(|props| props.child(Local("prstTxWarp")))
        .is_some()
    {
        ShapePreset::WordArt
    } else if matches!(
        props.child_attr(Local("cNvSpPr"), "txBox"),
        Some("1" | "true")
    ) {
        ShapePreset::TextBox
    } else {
        match geometry.child_attr(Local("prstGeom"), "prst")? {
            "rect" => ShapePreset::Rectangle,
            "roundRect" => ShapePreset::RoundedRectangle,
            "ellipse" => ShapePreset::Ellipse,
            "diamond" => ShapePreset::Diamond,
            "rightArrow" => ShapePreset::RightArrow,
            "star5" => ShapePreset::Star,
            "heart" => ShapePreset::Heart,
            "lightningBolt" => ShapePreset::Lightning,
            _ => return None,
        }
    };
    let start = read_marker(anchor.child(Local("from"))?)?;
    let end = anchor.child(Local("to")).and_then(read_marker);
    let extent = anchor.child(Local("ext")).and_then(read_extent);
    let (width, height) = match (extent, end) {
        (Some(size), _) => size,
        (None, Some(_)) => geometry
            .child(Local("xfrm"))
            .and_then(|transform| transform.child(Local("ext")))
            .and_then(read_extent)
            .unwrap_or((120., 90.)),
        (None, None) => return None,
    };
    let color = |node: &El| {
        u32::from_str_radix(
            node.child(Local("solidFill"))?
                .child_attr(Local("srgbClr"), "val")?,
            16,
        )
        .ok()
        .filter(|&paint| paint <= 0xff_ffff)
    };
    let mut text_color = None;
    let mut paragraphs = Vec::new();
    if let Some(body) = text_body {
        for paragraph in body.children(Local("p")).take(64) {
            let mut text = String::new();
            for run in paragraph.children(Local("r")).take(128) {
                if text_color.is_none() {
                    text_color = run.child(Local("rPr")).and_then(color);
                }
                if let Some(value) = run.child(Local("t")) {
                    let remaining = 1024_usize.saturating_sub(text.len());
                    text.extend(value.deep_text().chars().take(remaining));
                }
            }
            paragraphs.push(text);
        }
    }
    Some(WorksheetShape {
        id,
        preset,
        anchor: start.cell,
        offset: start.offset,
        size: (width.clamp(1., 1600.), height.clamp(1., 1600.)),
        end,
        rotation: read_rotation(sp),
        drawing_index,
        text: paragraphs.join("\n").chars().take(1024).collect(),
        fill: if preset.text_box() {
            None
        } else {
            Some(color(geometry).unwrap_or(0x4472c4))
        },
        text_color: text_color.unwrap_or(if preset.text_box() {
            0x222222
        } else {
            0xffffff
        }),
    })
}

#[test]
fn shapes_share_a_drawing_with_charts_and_survive_reopen() -> Result<(), Error> {
    use crate::{CellMerge, CellValue, ChartKind};
    let mut book = WorkbookSession::open(crate::new_workbook()?.into())?;
    book.set_cell(0, 0, 0, CellValue::Number(23.))?;
    book.create_chart(
        0,
        CellMerge {
            first_row: 0,
            last_row: 0,
            first_col: 0,
            last_col: 0,
        },
        "Existing",
        false,
        false,
        ChartKind::Column,
    )?;
    book.insert_worksheet_shape(0, (1, 2), ShapePreset::WordArt, "North & West", 0x5074cf)?;
    book.insert_worksheet_shape(0, (5, 3), ShapePreset::Star, "", 0x5074cf)?;
    let bytes = book.save_bytes()?;
    if let Some(path) = std::env::var_os("SKAF_SHAPE_XLSX") {
        std::fs::write(path, &bytes).unwrap();
    }
    let book = WorkbookSession::open(bytes.into())?;
    assert_eq!(book.worksheet_charts(0).len(), 1);
    assert_eq!(book.worksheet_shapes(0).len(), 2);
    let first = &book.worksheet_shapes(0)[0];
    assert_eq!(
        (first.preset, first.anchor, first.text.as_str()),
        (ShapePreset::WordArt, (1, 2), "North & West")
    );
    assert_eq!(first.text_color, 0x5074cf);
    assert_eq!(book.worksheet_shapes(0)[1].preset, ShapePreset::Star);
    Ok(())
}
