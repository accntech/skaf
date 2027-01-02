//! Add cell-anchored raster pictures to a workbook drawing.
use std::{
    collections::{BTreeMap, HashSet},
    sync::Arc,
};

use gridcraft_engine::formula::{quote_sheet, same_name};
use opc::LazyPackage;
use xml_tree::{Canonical, Doctype, El, Local, Node, Options};

use super::{
    DrawingMarker, WorkbookSession,
    charts::{attach_relation, override_type},
    drawings::{read_extent, read_marker, read_rotation},
    grid,
};
use crate::{
    CellMerge, Error, Workbook,
    editing::{
        PACKAGE_LIMITS, Parts, qualified,
        session::clipboard_metadata::table_movement::{
            CONTENT_TYPES, TRANSITIONAL, TRANSITIONAL_RELS, namespace,
        },
        trees,
    },
};

const DRAWING: &str = "http://schemas.openxmlformats.org/drawingml/2006/spreadsheetDrawing";
const GRAPHIC: &str = "http://schemas.openxmlformats.org/drawingml/2006/main";
const CAMERA_NS: &str = "http://schemas.microsoft.com/office/drawing/2010/main";
const CAMERA_URI: &str = "{84589F7E-364E-4c9e-8A38-B11213B215E9}";
const DRAWING_NAMES: Canonical<'static> = Canonical::new(&[
    ("xdr", DRAWING),
    ("a", GRAPHIC),
    ("r", TRANSITIONAL_RELS),
    ("a14", CAMERA_NS),
]);
const EMUS_PER_PIXEL: u32 = 9_525;
pub const MAX_WORKSHEET_PICTURE_BYTES: usize = 16 * 1024 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PictureFormat {
    Png,
    Jpeg,
}

impl PictureFormat {
    pub(super) fn package_type(self) -> (&'static str, &'static str) {
        match self {
            Self::Png => ("png", "image/png"),
            Self::Jpeg => ("jpeg", "image/jpeg"),
        }
    }
}

#[derive(Debug)]
pub struct WorksheetPicture {
    pub name: String,
    pub anchor: (u32, u32),
    pub offset: (f32, f32),
    /// Pixel width and height on the sheet, independent of image resolution.
    pub size: (f32, f32),
    pub end: Option<DrawingMarker>,
    pub rotation: f32,
    pub(super) drawing_index: usize,
    pub format: PictureFormat,
    pub bytes: Arc<Vec<u8>>,
    link: Option<PictureLink>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PictureLink {
    pub sheet: String,
    pub range: CellMerge,
}

impl WorksheetPicture {
    /// The same-workbook source range for an Excel camera picture.
    pub fn link(&self) -> Option<&PictureLink> {
        self.link.as_ref()
    }
}

impl WorkbookSession {
    pub fn insert_picture(
        &mut self,
        sheet: usize,
        row: u32,
        column: u32,
        name: &str,
        bytes: Vec<u8>,
    ) -> Result<(), Error> {
        self.insert_picture_with_reference(sheet, (row, column), name, bytes, None)
    }

    /// Add a camera picture with an embedded raster preview for other readers.
    pub fn insert_linked_picture(
        &mut self,
        sheet: usize,
        row: u32,
        column: u32,
        name: &str,
        bytes: Vec<u8>,
        source: PictureLink,
    ) -> Result<(), Error> {
        let source_sheet = self
            .sheet_names()
            .iter()
            .position(|name| name == &source.sheet)
            .filter(|&sheet| self.has_cell_grid(sheet))
            .ok_or(Error::Edit("Choose a source worksheet in this workbook."))?;
        let range = source.range;
        grid::coordinate(range.first_row, range.first_col)?;
        grid::coordinate(range.last_row, range.last_col)?;
        if range.first_row > range.last_row || range.first_col > range.last_col {
            return Err(Error::Edit("Choose a valid source cell range."));
        }
        let reference = format!(
            "{}!{}:{}",
            quote_sheet(&self.sheet_names()[source_sheet]),
            absolute_reference(range.first_row, range.first_col),
            absolute_reference(range.last_row, range.last_col),
        );
        self.insert_picture_with_reference(sheet, (row, column), name, bytes, Some(&reference))
    }

    /// Resolve a linked picture's source to the current worksheet tab position.
    pub fn picture_link_sheet(&self, link: &PictureLink) -> Option<usize> {
        self.model
            .names
            .iter()
            .position(|name| same_name(name, &link.sheet))
            .map(|sheet| self.position_of(sheet))
            .filter(|&sheet| self.has_cell_grid(sheet))
    }

    fn insert_picture_with_reference(
        &mut self,
        sheet: usize,
        (row, column): (u32, u32),
        name: &str,
        bytes: Vec<u8>,
        reference: Option<&str>,
    ) -> Result<(), Error> {
        self.check_layout_target(self.sheet_at(sheet), row, column)?;
        if name.chars().count() > 255 || !name.chars().all(xml_tree::is_xml_char) {
            return Err(Error::Edit(
                "Use a picture name with up to 255 valid characters.",
            ));
        }
        let (format, width, height) = image_header(&bytes)?;
        let factor = (480. / f64::from(width))
            .min(360. / f64::from(height))
            .min(1.);
        let to_emu = |extent| {
            (f64::from(extent) * factor * f64::from(EMUS_PER_PIXEL))
                .round()
                .max(1.) as u32
        };
        let extent = (to_emu(width), to_emu(height));
        let book_bytes = self.save_bytes()?;
        let parts = Parts::open(&Workbook::open(&book_bytes)?)?;
        let path = parts
            .sheets
            .get(sheet)
            .and_then(Option::as_deref)
            .ok_or(Error::UnsupportedEdit)?;
        let mut package = LazyPackage::open(&book_bytes, &PACKAGE_LIMITS)?;
        let (mut sheet_xml, canonical) = trees(&mut package, path)?;
        if namespace(&sheet_xml) != Some(TRANSITIONAL) {
            return Err(Error::Edit(
                "Pictures can be added to standard Excel XML worksheets.",
            ));
        }
        let root = opc::dir_of(&parts.main);
        let (extension, mime) = format.package_type();
        let mut types = trees(&mut package, CONTENT_TYPES)?.0;
        let media = unused_part(&package, &types, root, "media/image", extension)?;
        override_type(&mut types, &media, mime);
        let mut additions = BTreeMap::from([(media.clone(), bytes)]);
        let mut replacements = BTreeMap::new();
        let attached = linked_drawing(&mut package, path, &canonical)?;
        let (drawing_path, mut drawing) = if let Some(drawing_path) = &attached {
            let (drawing, _) = trees(&mut package, drawing_path)?;
            if !drawing.is(Local("wsDr")) {
                return Err(Error::Edit("The worksheet drawing format is unsupported."));
            }
            (drawing_path.clone(), drawing)
        } else {
            let drawing_path = unused_part(&package, &types, root, "drawings/drawing", "xml")?;
            let id = attach_relation(
                &mut package,
                path,
                &drawing_path,
                "drawing",
                &mut replacements,
                &mut additions,
            )?;
            write_drawing_link(&mut sheet_xml, &id);
            replacements.insert(opc::normalize(path), opc::encode_xml(&sheet_xml));
            override_type(
                &mut types,
                &drawing_path,
                "application/vnd.openxmlformats-officedocument.drawing+xml",
            );
            (
                drawing_path,
                El::new("xdr:wsDr").with_attr("xmlns:xdr", DRAWING),
            )
        };
        let id = attach_relation(
            &mut package,
            &drawing_path,
            &media,
            "image",
            &mut replacements,
            &mut additions,
        )?;
        let object = drawing
            .elements()
            .flat_map(El::elements)
            .flat_map(El::elements)
            .flat_map(El::elements)
            .filter(|node| node.is(Local("cNvPr")))
            .filter_map(|node| node.attr("id")?.parse::<u32>().ok())
            .max()
            .unwrap_or(0)
            .checked_add(1)
            .ok_or(Error::TooLarge)?;
        drawing.push(image_anchor(
            row, column, object, &id, name, extent, reference,
        ));
        if attached.is_some() {
            replacements.insert(opc::normalize(&drawing_path), opc::encode_xml(&drawing));
        } else {
            additions.insert(drawing_path, opc::encode_xml(&drawing));
        }
        replacements.insert(opc::normalize(CONTENT_TYPES), opc::encode_xml(&types));
        let mut updated = self.clone();
        updated.install_structural_bytes(opc::rewrite_parts_with_additions(
            &book_bytes,
            &PACKAGE_LIMITS,
            replacements,
            additions,
        )?)?;
        if updated.worksheet_pictures(sheet).len() <= self.worksheet_pictures(sheet).len() {
            return Err(Error::Edit(
                "This workbook has reached the supported picture limit.",
            ));
        }
        *self = updated;
        Ok(())
    }

    /// Read cached one-cell anchored PNG and JPEG pictures for the worksheet.
    pub fn worksheet_pictures(&self, sheet: usize) -> &[WorksheetPicture] {
        self.model
            .pictures
            .get(self.sheet_at(sheet))
            .map_or(&[], Vec::as_slice)
    }
}

pub(super) struct PictureBudget {
    bytes: usize,
    pixels: u64,
    items: usize,
}

impl Default for PictureBudget {
    fn default() -> Self {
        Self {
            bytes: 64 * 1024 * 1024,
            pixels: 48_000_000,
            items: 128,
        }
    }
}

impl PictureBudget {
    pub(super) fn read(
        &mut self,
        package: &mut LazyPackage<'_>,
        path: &str,
    ) -> Option<(PictureFormat, (u32, u32), Arc<Vec<u8>>)> {
        let limit = self.bytes.min(MAX_WORKSHEET_PICTURE_BYTES);
        if limit == 0 || self.items == 0 || self.pixels == 0 {
            return None;
        }
        let bytes = package.read_optional_limited(path, limit as u64).ok()??;
        self.bytes -= bytes.len();
        let (format, width, height) = image_header(&bytes).ok()?;
        let pixels = u64::from(width) * u64::from(height);
        if pixels > self.pixels {
            return None;
        }
        self.pixels -= pixels;
        self.items -= 1;
        Some((format, (width, height), Arc::new(bytes)))
    }
}

pub(super) fn read_worksheet_pictures(
    worksheet: &El,
    package: &mut LazyPackage<'_>,
    path: &str,
    own_sheet: &str,
    budget: &mut PictureBudget,
) -> Vec<WorksheetPicture> {
    let mut read = || -> Option<Vec<WorksheetPicture>> {
        if budget.bytes == 0 || budget.items == 0 || budget.pixels == 0 {
            return None;
        }
        let drawing = linked_drawing(package, path, worksheet).ok()??;
        let options = Options {
            doctype: Doctype::Reject,
            ..Options::canonical(&DRAWING_NAMES).strict()
        };
        let drawing_xml = package.read_xml(&drawing, &options).ok()??;
        let links = package.rels(&drawing).ok()?;
        let mut pictures = Vec::new();
        for (drawing_index, entry) in drawing_xml
            .elements()
            .enumerate()
            .filter(|(_, entry)| matches!(entry.local(), "oneCellAnchor" | "twoCellAnchor"))
            .take(256)
        {
            let limit = budget.bytes.min(MAX_WORKSHEET_PICTURE_BYTES);
            if limit == 0 || budget.items == 0 || budget.pixels == 0 {
                break;
            }
            let Some((start, end, size, name, id)) = read_anchor(entry) else {
                continue;
            };
            let Some(link) = links
                .by_id(id)
                .filter(|link| !link.external && link.kind() == "image")
            else {
                continue;
            };
            let Some((format, _, bytes)) = budget.read(package, &link.target) else {
                continue;
            };
            pictures.push(WorksheetPicture {
                name,
                anchor: start.cell,
                offset: start.offset,
                size,
                end,
                rotation: read_rotation(entry.child(Local("pic"))?),
                drawing_index,
                format,
                bytes,
                link: read_picture_link(entry, own_sheet),
            });
        }
        Some(pictures)
    };
    read().unwrap_or_default()
}

pub(super) fn linked_drawing(
    package: &mut LazyPackage<'_>,
    sheet: &str,
    xml: &El,
) -> Result<Option<String>, Error> {
    let Some(drawing) = xml.child("x:drawing") else {
        return Ok(None);
    };
    let id = drawing
        .attr("r:id")
        .ok_or(Error::Edit("The worksheet drawing is missing its link."))?;
    let relations = package.rels(sheet)?;
    let target = relations
        .by_id(id)
        .filter(|link| !link.external && link.kind() == "drawing")
        .ok_or(Error::Edit("The worksheet drawing link is invalid."))?;
    Ok(Some(target.target.clone()))
}

pub(super) fn unused_part(
    package: &LazyPackage<'_>,
    types: &El,
    root: &str,
    stem: &str,
    extension: &str,
) -> Result<String, Error> {
    let linked: HashSet<_> = types
        .children(Local("Override"))
        .filter_map(|el| el.attr("PartName"))
        .map(opc::normalize)
        .collect();
    (1..=100_000)
        .map(|index| {
            let file = format!("{stem}{index}.{extension}");
            if root.is_empty() {
                file
            } else {
                format!("{root}/{file}")
            }
        })
        .find(|part| !package.has(part) && !linked.contains(&opc::normalize(part)))
        .ok_or(Error::TooLarge)
}

pub(super) fn write_drawing_link(xml: &mut El, id: &str) {
    let reference = El::new(qualified(xml, "drawing"))
        .with_attr("xmlns:r", TRANSITIONAL_RELS)
        .with_attr("r:id", id);
    let position = xml.children.iter().position(|node| matches!(node, Node::El(el) if matches!(el.local(),
        "legacyDrawing" | "legacyDrawingHF" | "drawingHF" | "picture" | "oleObjects" | "controls"
            | "webPublishItems" | "tableParts" | "extLst"
    ))).unwrap_or(xml.children.len());
    xml.children.insert(position, reference.into());
}

fn image_anchor(
    row: u32,
    column: u32,
    object: u32,
    link: &str,
    name: &str,
    (width, height): (u32, u32),
    reference: Option<&str>,
) -> El {
    let xdr = |tag| El::new(format!("xdr:{tag}"));
    let a = |tag| El::new(format!("a:{tag}"));
    let mut picture_properties =
        xdr("cNvPicPr").with_child(a("picLocks").with_attr("noChangeAspect", 1));
    if let Some(reference) = reference {
        picture_properties.push(
            a("extLst").with_child(
                a("ext").with_attr("uri", CAMERA_URI).with_child(
                    El::new("a14:cameraTool")
                        .with_attr("xmlns:a14", CAMERA_NS)
                        .with_attr("cellRange", reference)
                        .with_attr("spid", "0"),
                ),
            ),
        );
    }
    xdr("oneCellAnchor")
        .with_attr("xmlns:xdr", DRAWING)
        .with_attr("xmlns:a", GRAPHIC)
        .with_attr("xmlns:r", TRANSITIONAL_RELS)
        .with_child(
            xdr("from")
                .with_child(xdr("col").with_text(column.to_string()))
                .with_child(xdr("colOff").with_text("0"))
                .with_child(xdr("row").with_text(row.to_string()))
                .with_child(xdr("rowOff").with_text("0")),
        )
        .with_child(xdr("ext").with_attr("cx", width).with_attr("cy", height))
        .with_child(
            xdr("pic")
                .with_child(
                    xdr("nvPicPr")
                        .with_child(xdr("cNvPr").with_attr("id", object).with_attr("name", name))
                        .with_child(picture_properties),
                )
                .with_child(
                    xdr("blipFill")
                        .with_child(a("blip").with_attr("r:embed", link))
                        .with_child(a("stretch").with_child(a("fillRect"))),
                )
                .with_child(
                    xdr("spPr")
                        .with_child(
                            a("xfrm")
                                .with_child(a("off").with_attr("x", 0).with_attr("y", 0))
                                .with_child(
                                    a("ext").with_attr("cx", width).with_attr("cy", height),
                                ),
                        )
                        .with_child(
                            a("prstGeom")
                                .with_attr("prst", "rect")
                                .with_child(a("avLst")),
                        ),
                ),
        )
        .with_child(xdr("clientData"))
}

fn absolute_reference(row: u32, column: u32) -> String {
    let reference = grid::reference((row, column));
    let column = reference.trim_end_matches(|ch: char| ch.is_ascii_digit());
    format!("${column}${}", row + 1)
}

fn read_picture_link(anchor: &El, own_sheet: &str) -> Option<PictureLink> {
    let extensions = anchor
        .child(Local("pic"))?
        .child(Local("nvPicPr"))?
        .child(Local("cNvPicPr"))?
        .child(Local("extLst"))?;
    let reference = extensions
        .children(Local("ext"))
        .filter(|extension| camera_extension(extension))
        .find_map(|extension| extension.child("a14:cameraTool")?.attr("cellRange"))?;
    parse_picture_reference(reference, own_sheet)
}

fn camera_extension(element: &El) -> bool {
    element.is(Local("ext"))
        && element.attr("uri").is_some_and(|uri| {
            uri.trim_matches(['{', '}'])
                .eq_ignore_ascii_case(CAMERA_URI.trim_matches(['{', '}']))
        })
}

fn parse_picture_reference(reference: &str, own_sheet: &str) -> Option<PictureLink> {
    let (sheet, reference) = match reference.rsplit_once('!') {
        Some((name, reference)) => {
            let sheet = name
                .strip_prefix('\'')
                .and_then(|name| name.strip_suffix('\''))
                .map_or_else(|| name.to_owned(), |name| name.replace("''", "'"));
            if sheet.contains(['[', ']', ':']) || sheet.is_empty() {
                return None;
            }
            (sheet, reference)
        }
        None => (own_sheet.to_owned(), reference),
    };
    let (first, last) = reference.split_once(':').unwrap_or((reference, reference));
    let (first_row, first_col) = grid::cell_ref(first).ok()?;
    let (last_row, last_col) = grid::cell_ref(last).ok()?;
    (first_row <= last_row && first_col <= last_col).then_some(PictureLink {
        sheet,
        range: CellMerge {
            first_row,
            first_col,
            last_row,
            last_col,
        },
    })
}

/// After structural edits, keep a camera link only if its source is still rectangular.
pub(super) fn rewrite_camera_links(
    drawing: &mut El,
    host: &str,
    rewrite: &mut impl FnMut(&str) -> Option<String>,
) -> bool {
    let mut changed = false;
    drawing.children.retain_mut(|node| {
        let Node::El(el) = node else {
            return true;
        };
        if camera_extension(el)
            && let Some(camera) = el.child_mut(Local("cameraTool"))
            && let Some(reference) = camera.attr("cellRange").and_then(&mut *rewrite)
        {
            changed = true;
            if parse_picture_reference(&reference, host).is_none() {
                return false;
            }
            camera.set_attr("cellRange", reference);
        } else {
            changed |= rewrite_camera_links(el, host, rewrite);
        }
        true
    });
    changed
}

fn read_anchor(
    anchor: &El,
) -> Option<(
    DrawingMarker,
    Option<DrawingMarker>,
    (f32, f32),
    String,
    &str,
)> {
    let start = read_marker(anchor.child(Local("from"))?)?;
    let end = anchor.child(Local("to")).and_then(read_marker);
    let picture = anchor.child(Local("pic"))?;
    let size = if let Some(extent) = anchor.child(Local("ext")) {
        read_extent(extent)?
    } else {
        end?;
        picture
            .child(Local("spPr"))
            .and_then(|props| props.child(Local("xfrm")))
            .and_then(|transform| transform.child(Local("ext")))
            .and_then(read_extent)
            .unwrap_or((120., 90.))
    };
    let name = picture
        .child(Local("nvPicPr"))?
        .child(Local("cNvPr"))?
        .attr("name")?
        .to_owned();
    let blip = picture.child(Local("blipFill"))?.child(Local("blip"))?;
    let id = blip
        .attrs
        .iter()
        .find(|(attr, _)| attr.rsplit(':').next() == Some("embed"))?
        .1
        .as_str();
    Some((start, end, size, name, id))
}

pub(super) fn image_header(bytes: &[u8]) -> Result<(PictureFormat, u32, u32), Error> {
    const INVALID: Error = Error::Edit("Choose a valid PNG or JPEG picture.");
    if bytes.len() > MAX_WORKSHEET_PICTURE_BYTES {
        return Err(Error::Edit("Choose an image of 16 MiB or less."));
    }
    let shape = if bytes.starts_with(b"\x89PNG\r\n\x1a\n\x00\x00\x00\x0dIHDR")
        && bytes.ends_with(b"\x00\x00\x00\x00IEND\xaeB\x60\x82")
    {
        let integer = |range: std::ops::Range<usize>| {
            Some(u32::from_be_bytes(bytes.get(range)?.try_into().ok()?))
        };
        (
            PictureFormat::Png,
            integer(16..20).ok_or(INVALID)?,
            integer(20..24).ok_or(INVALID)?,
        )
    } else if bytes.starts_with(b"\xff\xd8\xff") && bytes.ends_with(b"\xff\xd9") {
        let (width, height) = jpeg_shape(&bytes[2..]).ok_or(INVALID)?;
        (PictureFormat::Jpeg, width, height)
    } else {
        return Err(INVALID);
    };
    if shape.1 == 0
        || shape.2 == 0
        || shape.1 > 16_384
        || shape.2 > 16_384
        || u64::from(shape.1) * u64::from(shape.2) > 32_000_000
    {
        return Err(Error::Edit("Choose a picture up to 32 million pixels."));
    }
    Ok(shape)
}

fn jpeg_shape(mut source: &[u8]) -> Option<(u32, u32)> {
    while source.first() == Some(&0xff) {
        let marker = source.iter().position(|byte| *byte != 0xff)?;
        let kind = source[marker];
        if matches!(kind, 0xda | 0xd9) {
            return None;
        }
        source = source.get(marker + 1..)?;
        let length = usize::from(u16::from_be_bytes(source.get(..2)?.try_into().ok()?));
        if length < 2 {
            return None;
        }
        let segment = source.get(..length)?;
        if matches!(kind, 0xc0..=0xc3 | 0xc5..=0xc7 | 0xc9..=0xcb | 0xcd..=0xcf) {
            let height = u16::from_be_bytes(segment.get(3..5)?.try_into().ok()?);
            let width = u16::from_be_bytes(segment.get(5..7)?.try_into().ok()?);
            return Some((u32::from(width), u32::from(height)));
        }
        source = source.get(length..)?;
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{CellMerge, CellValue, ChartKind, new_workbook};

    const PICTURE: &[u8] = &[
        137, 80, 78, 71, 13, 10, 26, 10, 0, 0, 0, 13, 73, 72, 68, 82, 0, 0, 0, 32, 0, 0, 0, 16, 8,
        2, 0, 0, 0, 248, 98, 234, 14, 0, 0, 0, 39, 73, 68, 65, 84, 120, 156, 99, 228, 106, 187,
        205, 64, 75, 192, 68, 83, 211, 25, 70, 45, 32, 2, 140, 198, 1, 65, 48, 26, 68, 4, 193, 104,
        16, 17, 4, 67, 63, 136, 0, 252, 145, 1, 139, 186, 169, 213, 130, 0, 0, 0, 0, 73, 69, 78,
        68, 174, 66, 96, 130,
    ];

    #[test]
    fn resizes_and_moves_an_imported_two_cell_picture_in_a_mixed_drawing() -> Result<(), Error> {
        use crate::{DrawingObject, ShapePreset};

        let mut book = WorkbookSession::open(new_workbook()?.into())?;
        book.insert_worksheet_shape(0, (5, 5), ShapePreset::Rectangle, "Keep this", 0x224477)?;
        book.insert_picture(0, 1, 2, "Imported picture", PICTURE.to_vec())?;
        let bytes = book.save_bytes()?;
        let path = "xl/drawings/drawing1.xml";
        let mut package = LazyPackage::open(&bytes, &PACKAGE_LIMITS)?;
        let mut drawing = trees(&mut package, path)?.0;
        let picture = drawing.elements_mut().nth(1).unwrap();
        picture.name = "xdr:twoCellAnchor".into();
        picture.set_attr("editAs", "oneCell");
        let mut to = picture.child(Local("from")).unwrap().clone();
        to.name = "xdr:to".into();
        let old_end = DrawingMarker {
            cell: (2, 3),
            offset: (5., 0.),
        };
        super::super::drawings::write_marker(&mut to, old_end);
        *picture.child_mut(Local("ext")).unwrap() = to;
        let imported = opc::rewrite_parts(
            &bytes,
            &PACKAGE_LIMITS,
            BTreeMap::from([(path.into(), opc::encode_xml(&drawing))]),
        )?;
        let mut book = WorkbookSession::open(imported.into())?;
        assert_eq!(book.worksheet_pictures(0)[0].end, Some(old_end));

        let start = DrawingMarker {
            cell: (1, 2),
            offset: (0., 0.),
        };
        let end = DrawingMarker {
            cell: (4, 5),
            offset: (12., 5.),
        };
        let size = (204., 65.);
        assert!(book.resize_drawing(0, DrawingObject::Picture(0), start, end, size)?);
        let saved = book.save_bytes()?;
        let reopened = WorkbookSession::open(saved.clone().into())?;
        let picture = &reopened.worksheet_pictures(0)[0];
        assert_eq!(picture.end, Some(end));
        assert_eq!(picture.size, size);
        assert_eq!(picture.bytes.as_slice(), PICTURE);
        let mut package = LazyPackage::open(&saved, &PACKAGE_LIMITS)?;
        let after = trees(&mut package, path)?.0;
        assert_eq!(after.elements().next(), drawing.elements().next());
        let picture_anchor = after.child(Local("twoCellAnchor")).unwrap();
        assert_eq!(picture_anchor.attr("editAs"), Some("oneCell"));
        assert!(picture_anchor.child(Local("ext")).is_none());

        let shifted_start = DrawingMarker {
            cell: (3, 3),
            ..start
        };
        let shifted_end = DrawingMarker {
            cell: (6, 6),
            ..end
        };
        assert!(!book.move_drawing(0, DrawingObject::Picture(0), start, end)?);
        assert!(book.move_drawing(0, DrawingObject::Picture(0), shifted_start, shifted_end)?);
        let moved = book.save_bytes()?;
        let reopened = WorkbookSession::open(moved.clone().into())?;
        let picture = &reopened.worksheet_pictures(0)[0];
        assert_eq!(picture.anchor, shifted_start.cell);
        assert_eq!(picture.end, Some(shifted_end));
        assert_eq!(picture.size, size);
        let mut package = LazyPackage::open(&moved, &PACKAGE_LIMITS)?;
        let moved = trees(&mut package, path)?.0;
        assert_eq!(moved.elements().next(), after.elements().next());
        let anchor = moved.child(Local("twoCellAnchor")).unwrap();
        assert_eq!(
            anchor.child(Local("pic")),
            picture_anchor.child(Local("pic"))
        );
        assert_eq!(anchor.attr("editAs"), Some("oneCell"));
        Ok(())
    }

    #[test]
    fn linked_picture_round_trips_with_its_fallback_and_tracks_source_sheet() -> Result<(), Error> {
        let mut book = WorkbookSession::open(new_workbook()?.into())?;
        let source = book.add_sheet()?;
        book.rename_sheet(source, "O'Brien Source")?;
        book.set_cell(source, 1, 1, CellValue::Text("First value"))?;
        let link = PictureLink {
            sheet: "O'Brien Source".into(),
            range: CellMerge {
                first_row: 1,
                first_col: 1,
                last_row: 2,
                last_col: 3,
            },
        };

        let original = book.save_bytes()?;
        for invalid in [
            PictureLink {
                sheet: "Missing".into(),
                ..link.clone()
            },
            PictureLink {
                range: CellMerge {
                    first_row: 3,
                    ..link.range
                },
                ..link.clone()
            },
            PictureLink {
                range: CellMerge {
                    last_col: grid::MAX_COLUMNS,
                    ..link.range
                },
                ..link.clone()
            },
        ] {
            assert!(
                book.insert_linked_picture(0, 4, 2, "Invalid", PICTURE.to_vec(), invalid)
                    .is_err()
            );
        }
        assert!(book.worksheet_pictures(0).is_empty());
        assert_eq!(book.save_bytes()?, original);

        book.insert_linked_picture(0, 4, 2, "Source preview", PICTURE.to_vec(), link.clone())?;
        let bytes = book.save_bytes()?;
        if let Some(path) = std::env::var_os("SKAF_LINKED_PICTURE_XLSX") {
            std::fs::write(path, &bytes).expect("capture workbook with linked picture");
        }
        let parts = Parts::open(&Workbook::open(&bytes)?)?;
        let path = parts.sheets[0].as_deref().unwrap();
        let mut package = LazyPackage::open(&bytes, &PACKAGE_LIMITS)?;
        let canonical_sheet = trees(&mut package, path)?.1;
        let drawing = linked_drawing(&mut package, path, &canonical_sheet)?.unwrap();
        let drawing_xml = trees(&mut package, &drawing)?.0;
        let camera = drawing_xml.find_all(Local("cameraTool")).next().unwrap();
        assert_eq!(
            camera.attr("cellRange"),
            Some("'O''Brien Source'!$B$2:$D$3")
        );
        assert_eq!(camera.attr("spid"), Some("0"));

        let mut reopened = WorkbookSession::open(bytes.into())?;
        let picture = &reopened.worksheet_pictures(0)[0];
        assert_eq!(picture.link(), Some(&link));
        assert_eq!(picture.anchor, (4, 2));
        assert_eq!(picture.bytes.as_slice(), PICTURE);
        assert_eq!(
            reopened.picture_link_sheet(picture.link().unwrap()),
            Some(source)
        );
        reopened.rename_sheet(source, "Renamed")?;
        reopened.move_sheet(source, 0)?;
        let picture = &reopened.worksheet_pictures(1)[0];
        assert_eq!(
            reopened.picture_link_sheet(picture.link().unwrap()),
            Some(0)
        );
        let mut reopened = WorkbookSession::open(reopened.save_bytes()?.into())?;
        let picture = &reopened.worksheet_pictures(1)[0];
        assert_eq!(picture.link().unwrap().sheet, "Renamed");
        assert_eq!(picture.link().unwrap().range, link.range);
        assert_eq!(
            reopened.picture_link_sheet(picture.link().unwrap()),
            Some(0)
        );

        reopened.shift_cells_with_metadata(
            0,
            CellMerge {
                first_row: 0,
                first_col: 0,
                last_row: 0,
                last_col: grid::MAX_COLUMNS - 1,
            },
            true,
            true,
        )?;
        let picture = &reopened.worksheet_pictures(1)[0];
        assert_eq!(
            picture.link().unwrap().range,
            CellMerge {
                first_row: 2,
                last_row: 3,
                ..link.range
            }
        );
        assert_eq!(picture.anchor, (4, 2));

        let mut deleted_sheet = reopened.clone();
        deleted_sheet.delete_sheet(0)?;
        let picture = &deleted_sheet.worksheet_pictures(0)[0];
        assert!(picture.link().is_none());
        assert_eq!(picture.bytes.as_slice(), PICTURE);

        reopened.shift_cells_with_metadata(
            0,
            CellMerge {
                first_row: 2,
                first_col: 0,
                last_row: 3,
                last_col: grid::MAX_COLUMNS - 1,
            },
            true,
            false,
        )?;
        let picture = &reopened.worksheet_pictures(1)[0];
        assert!(picture.link().is_none());
        assert_eq!(picture.bytes.as_slice(), PICTURE);
        Ok(())
    }

    #[test]
    fn inserted_picture_reopens_with_the_existing_chart_and_cell_data() -> Result<(), Error> {
        let mut book = WorkbookSession::open(new_workbook()?.into())?;
        book.set_cell(0, 0, 0, CellValue::Text("Month"))?;
        book.set_cell(0, 0, 1, CellValue::Text("Amount"))?;
        book.set_cell(0, 1, 0, CellValue::Text("April"))?;
        book.set_cell(0, 1, 1, CellValue::Number(12.))?;
        book.create_chart(
            0,
            CellMerge {
                first_row: 0,
                first_col: 0,
                last_row: 1,
                last_col: 1,
            },
            "Totals",
            true,
            true,
            ChartKind::Column,
        )?;
        let second = book.add_sheet()?;
        assert!(
            book.insert_picture(0, 1, 1, "Broken", vec![1, 2, 3])
                .is_err()
        );
        book.insert_picture(0, 4, 2, "Logo", PICTURE.to_vec())?;
        book.insert_picture(0, 8, 4, "Second image", PICTURE.to_vec())?;
        assert_eq!(book.worksheet_pictures(0).len(), 2);
        let content = book.save_bytes()?;
        if let Some(path) = std::env::var_os("SKAF_SHEET_PICTURE_TEST_OUTPUT") {
            std::fs::write(path, &content).expect("capture workbook with inserted picture");
        }
        let book = WorkbookSession::open(content.into())?;
        let pictures = book.worksheet_pictures(0);
        assert_eq!(pictures.len(), 2);
        assert_eq!(pictures[0].format, PictureFormat::Png);
        assert_eq!(pictures[0].anchor, (4, 2));
        assert_eq!(pictures[0].offset, (0., 0.));
        assert_eq!(pictures[0].size, (32., 16.));
        assert_eq!(pictures[0].bytes.as_slice(), PICTURE);
        assert_eq!(pictures[1].name, "Second image");
        assert!(book.worksheet_pictures(second).is_empty());
        assert_eq!(book.worksheet_charts(0).len(), 1);
        assert_eq!(book.cell(0, 1, 0)?.value.unwrap().text, "April");
        Ok(())
    }
}
