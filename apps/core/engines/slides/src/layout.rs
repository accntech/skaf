//! Visual properties of a PowerPoint slide in presentation order.
use std::{
    collections::{HashMap, HashSet},
    hash::{DefaultHasher, Hash, Hasher},
    sync::Arc,
};

use opc::{LazyPackage, Rels};
use xml_tree::El;

use crate::{Budget, Error, OOXML, SlideSize};

pub const EMU_PER_POINT: u64 = units::EMU_PER_PT as u64;
const DEFAULT_SIZE: SlideSize = SlideSize {
    width_emu: 9_144_000,
    height_emu: 6_858_000,
};
const MAX_COORDINATE: u64 = 51_206_400;
const MAX_OBJECTS: usize = 512;
const MAX_LAYOUT_TEXT: u64 = 1 << 20;
const MAX_PICTURE_BYTES: u64 = 8 << 20;
const MAX_PREVIEW_PIXELS: u64 = 12_000_000;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ShapeBounds {
    pub x: i64,
    pub y: i64,
    pub width: u64,
    pub height: u64,
}

impl ShapeBounds {
    pub(crate) fn valid(self) -> bool {
        self.x.unsigned_abs() <= MAX_COORDINATE
            && self.y.unsigned_abs() <= MAX_COORDINATE
            && (1..=MAX_COORDINATE).contains(&self.width)
            && (1..=MAX_COORDINATE).contains(&self.height)
    }
}

#[derive(Clone, Debug)]
pub struct SlideLayout {
    pub size: SlideSize,
    /// Explicit background or resolved theme color as 0xRRGGBB.
    pub background: u32,
    /// Objects appear in back-to-front paint order.
    pub shapes: Vec<SlideShape>,
    /// Some objects or styling required approximations.
    pub approximate: bool,
}

#[derive(Clone, Debug)]
pub struct SlideShape {
    pub id: u32,
    pub name: String,
    pub is_title: bool,
    pub bounds: ShapeBounds,
    pub editable: bool,
    pub fill: Option<u32>,
    pub outline: Option<u32>,
    pub paragraphs: Vec<SlideParagraph>,
    pub geometry: Geometry,
    pub picture: Option<SlidePicture>,
    /// Insets in the order left, top, right and bottom, in EMU.
    pub insets: [u32; 4],
    pub vertical: Vertical,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Geometry {
    Rectangle,
    RoundedRectangle,
    Ellipse,
    Picture,
    Placeholder,
}

#[derive(Clone, Debug)]
pub struct SlidePicture {
    pub data: Arc<PictureData>,
    /// Crop edges in thousandths of one percent, left, top, right, bottom.
    pub crop: [u32; 4],
}

#[derive(Debug)]
pub struct PictureData {
    pub bytes: Vec<u8>,
    pub format: PictureFormat,
    pub fingerprint: u64,
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum PictureFormat {
    Png,
    Jpeg,
}

pub(crate) fn inserted_picture(format: PictureFormat, bytes: &[u8]) -> Result<PictureData, Error> {
    let signature = match format {
        PictureFormat::Png => b"\x89PNG\r\n\x1a\n".as_slice(),
        PictureFormat::Jpeg => b"\xff\xd8\xff".as_slice(),
    };
    if !bytes.starts_with(signature) || bytes.len() as u64 > MAX_PICTURE_BYTES {
        return Err(Error::Edit("Choose a PNG or JPEG picture up to 8 MiB."));
    }
    let (width, height) = units::picture::dimensions(bytes)
        .filter(|&(w, h)| w != 0 && h != 0)
        .ok_or(Error::Edit("The picture has invalid dimensions."))?;
    if u64::from(width) * u64::from(height) > MAX_PREVIEW_PIXELS {
        return Err(Error::Edit(
            "Choose a picture with at most 12 million pixels.",
        ));
    }
    units::picture::decode_memory(bytes)
        .map_err(|_| Error::Edit("The picture could not be decoded."))?;
    Ok(picture_data(format, bytes.to_vec()))
}

fn picture_data(format: PictureFormat, bytes: Vec<u8>) -> PictureData {
    let mut digest = DefaultHasher::new();
    format.hash(&mut digest);
    bytes.hash(&mut digest);
    PictureData {
        bytes,
        format,
        fingerprint: digest.finish(),
    }
}

struct Pictures<'a, 'b> {
    package: &'a mut LazyPackage<'b>,
    rels: Option<Rels>,
    loaded: HashMap<String, Option<Arc<PictureData>>>,
    remaining_pixels: u64,
}

impl<'a, 'b> Pictures<'a, 'b> {
    fn new(package: &'a mut LazyPackage<'b>, part: &str) -> Self {
        let rels = package.rels(part).ok();
        Self {
            package,
            rels,
            loaded: HashMap::new(),
            remaining_pixels: MAX_PREVIEW_PIXELS,
        }
    }

    fn read(&mut self, shape: &El) -> Option<SlidePicture> {
        let fill = shape.child("p:blipFill")?;
        // Only embedded raster images are loaded. External links remain in the package.
        let reference = fill.child_attr("a:blip", "r:embed")?;
        let link = self
            .rels
            .as_ref()?
            .by_id(reference)
            .filter(|link| !link.external && link.kind() == "image")?;
        let file = self
            .package
            .canonical(&link.target)
            .or_else(|| self.package.canonical(&opc::percent_decode(&link.target)))?;
        let data = self
            .loaded
            .entry(file.clone())
            .or_insert_with(|| {
                let bytes = self
                    .package
                    .read_optional_limited(&file, MAX_PICTURE_BYTES)
                    .ok()??;
                let format = if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
                    PictureFormat::Png
                } else if bytes.starts_with(b"\xff\xd8\xff") {
                    PictureFormat::Jpeg
                } else {
                    return None;
                };
                let (width, height) = units::picture::dimensions(&bytes)?;
                self.remaining_pixels = self
                    .remaining_pixels
                    .checked_sub(u64::from(width) * u64::from(height))?;
                Some(Arc::new(picture_data(format, bytes)))
            })
            .clone()?;
        let crop = ["l", "t", "r", "b"].map(|side| {
            fill.child("a:srcRect")
                .and_then(|rect| rect.attr_u32(side))
                .unwrap_or(0)
                .min(99_999)
        });
        if crop[0] + crop[2] >= 100_000 || crop[1] + crop[3] >= 100_000 {
            return None;
        }
        Some(SlidePicture { data, crop })
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Vertical {
    Top,
    Center,
    Bottom,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Align {
    Left,
    Center,
    Right,
}

#[derive(Clone, Debug)]
pub struct SlideParagraph {
    pub alignment: Align,
    pub bullets: bool,
    pub runs: Vec<SlideRun>,
}

#[derive(Clone, Debug)]
pub struct SlideRun {
    pub text: String,
    /// Hundredths of a typographic point.
    pub size: u32,
    pub bold: bool,
    pub italic: bool,
    pub underline: bool,
    pub font: Option<String>,
    pub color: u32,
}

pub(crate) fn tree(root: &El) -> Option<&El> {
    root.child("p:cSld")?.child("p:spTree")
}

pub(crate) fn shape_id(shape: &El) -> Option<u32> {
    shape
        .elements()
        .find_map(|el| el.child("p:cNvPr"))?
        .attr_u32("id")
}

pub(crate) fn transform(shape: &El) -> Option<&El> {
    shape.child("p:spPr")?.child("a:xfrm")
}

fn read_bounds(xfrm: &El) -> Option<ShapeBounds> {
    let origin = xfrm.child("a:off")?;
    let size = xfrm.child("a:ext")?;
    let bounds = ShapeBounds {
        x: origin.attr_i64("x")?,
        y: origin.attr_i64("y")?,
        width: size.attr("cx")?.parse().ok()?,
        height: size.attr("cy")?.parse().ok()?,
    };
    bounds.valid().then_some(bounds)
}

fn unrotated(xfrm: &El) -> bool {
    xfrm.attr_i64("rot").unwrap_or_default() == 0
        && !xfrm.flag("flipH", false)
        && !xfrm.flag("flipV", false)
}

pub(crate) fn movable(shape: &El) -> bool {
    matches!(shape.name.as_str(), "p:sp" | "p:pic")
        && transform(shape).is_some_and(|xf| unrotated(xf) && read_bounds(xf).is_some())
        && shape
            .descendants()
            .find(|el| el.is("a:spLocks") || el.is("a:picLocks"))
            .is_none_or(|locks| !locks.flag("noMove", false) && !locks.flag("noResize", false))
}

pub(crate) fn find_shape(root: &El, id: u32) -> Option<&El> {
    let mut matches = tree(root)?
        .elements()
        .filter(|shape| shape_id(shape) == Some(id));
    let shape = matches.next()?;
    matches.next().is_none().then_some(shape)
}

fn related(
    package: &mut LazyPackage<'_>,
    rels: &Rels,
    kind: &str,
    element: &str,
) -> Option<(String, El)> {
    let link = rels
        .list
        .iter()
        .find(|link| !link.external && link.kind() == kind)?;
    let part = package
        .canonical(&link.target)
        .or_else(|| package.canonical(&opc::percent_decode(&link.target)))?;
    let xml = package.read_xml(&part, &crate::xml(&OOXML)).ok()??;
    xml.is(element).then_some((part, xml))
}

fn related_parts(
    package: &mut LazyPackage<'_>,
    part: &str,
) -> (Option<El>, Option<El>, Option<El>) {
    let Ok(rels) = package.rels(part) else {
        return (None, None, None);
    };
    let Some((layout_part, layout)) = related(package, &rels, "slideLayout", "p:sldLayout") else {
        return (None, None, None);
    };
    let master = package
        .rels(&layout_part)
        .ok()
        .and_then(|rels| related(package, &rels, "slideMaster", "p:sldMaster"));
    let theme = master
        .as_ref()
        .and_then(|(part, _)| {
            let rels = package.rels(part).ok()?;
            related(package, &rels, "theme", "a:theme")
        })
        .map(|(_, theme)| theme);
    (Some(layout), master.map(|(_, master)| master), theme)
}

fn placeholder(shape: &El) -> Option<&El> {
    shape.child("p:nvSpPr")?.child("p:nvPr")?.child("p:ph")
}

fn placeholder_shape<'a>(tree: Option<&'a El>, reference: &El) -> Option<&'a El> {
    let index = reference.attr("idx");
    let ty = reference.attr("type").unwrap_or("obj");
    let mut shapes = tree?
        .children("p:sp")
        .filter_map(|shape| Some((shape, placeholder(shape)?)));
    shapes
        .find(|(_, ph)| {
            if let Some(index) = index {
                ph.attr("idx") == Some(index)
            } else {
                ph.attr("type").unwrap_or("obj") == ty
            }
        })
        .map(|(shape, _)| shape)
}

#[derive(Default)]
struct Palette(HashMap<String, u32>);

impl Palette {
    fn from_theme(theme: Option<&El>) -> Self {
        let mut palette = Self::default();
        if let Some(scheme) =
            theme.and_then(|theme| theme.child("a:themeElements")?.child("a:clrScheme"))
        {
            for color in scheme.elements() {
                if let Some(value) = color.elements().find_map(direct_color) {
                    palette.0.insert(color.local().to_owned(), value);
                }
            }
        }
        palette
    }

    fn color(&self, root: &El) -> Option<u32> {
        root.elements().find_map(|child| {
            if child.is("a:schemeClr") {
                let name = match child.attr("val")? {
                    "bg1" => "lt1",
                    "bg2" => "lt2",
                    "tx1" => "dk1",
                    "tx2" => "dk2",
                    name => name,
                };
                self.0.get(name).copied()
            } else {
                direct_color(child)
            }
        })
    }

    fn solid(&self, root: &El) -> Option<u32> {
        self.color(root.child("a:solidFill")?)
    }
}

fn direct_color(el: &El) -> Option<u32> {
    let value = match el.name.as_str() {
        "a:srgbClr" => el.attr("val")?,
        "a:sysClr" => el.attr("lastClr")?,
        _ => return None,
    };
    (value.len() == 6).then(|| u32::from_str_radix(value, 16).ok())?
}

fn background(root: &El, palette: &Palette) -> Option<u32> {
    palette.solid(root.child("p:cSld")?.child("p:bg")?.child("p:bgPr")?)
}

fn paragraphs(
    body: Option<&El>,
    title: bool,
    foreground: u32,
    palette: &Palette,
    budget: &mut Budget,
) -> Result<Vec<SlideParagraph>, Error> {
    let mut output = Vec::new();
    for paragraph in body.into_iter().flat_map(|body| body.children("a:p")) {
        budget
            .charge_len(size_of::<SlideParagraph>())
            .map_err(|_| Error::TextLimit)?;
        let properties = paragraph.child("a:pPr");
        let alignment = match properties.and_then(|el| el.attr("algn")) {
            Some("ctr") => Align::Center,
            Some("r") => Align::Right,
            _ => Align::Left,
        };
        let defaults = properties.and_then(|el| el.child("a:defRPr"));
        let mut runs = Vec::new();
        for run in paragraph.elements() {
            let text = match run.name.as_str() {
                "a:r" | "a:fld" => run.child_text("a:t").unwrap_or_default(),
                "a:br" => "\n".into(),
                _ => continue,
            };
            budget
                .charge_len(size_of::<SlideRun>() + text.len())
                .map_err(|_| Error::TextLimit)?;
            let attrs = run.child("a:rPr");
            let props = |key| {
                attrs
                    .and_then(|el| el.attr(key))
                    .or_else(|| defaults.and_then(|el| el.attr(key)))
            };
            let size = props("sz")
                .and_then(|s| s.parse::<u32>().ok())
                .unwrap_or(if title { 3200 } else { 1800 })
                .clamp(100, 40_000);
            let color = attrs
                .and_then(|el| palette.solid(el))
                .or_else(|| defaults.and_then(|el| palette.solid(el)))
                .unwrap_or(foreground);
            runs.push(SlideRun {
                text: text.into_owned(),
                size,
                bold: matches!(props("b"), Some("1" | "true")),
                italic: matches!(props("i"), Some("1" | "true")),
                underline: props("u").is_some_and(|value| value != "none"),
                font: attrs
                    .and_then(|el| el.child_attr("a:latin", "typeface"))
                    .or_else(|| defaults.and_then(|el| el.child_attr("a:latin", "typeface")))
                    .filter(|font| !font.is_empty() && !font.starts_with('+') && font.len() <= 256)
                    .map(str::to_owned),
                color,
            });
        }
        output.push(SlideParagraph {
            alignment,
            bullets: properties.is_some_and(|props| props.child("a:buChar").is_some()),
            runs,
        });
    }
    Ok(output)
}

pub(crate) fn read_layout(
    package: &mut LazyPackage<'_>,
    part: &str,
    root: &El,
    size: Option<SlideSize>,
    inserted_picture: impl Fn(u32) -> Option<Arc<PictureData>>,
) -> Result<SlideLayout, Error> {
    let (layout, master, theme) = related_parts(package, part);
    let palette = Palette::from_theme(theme.as_ref());
    let size = size
        .filter(|size| {
            (1..=MAX_COORDINATE).contains(&size.width_emu)
                && (1..=MAX_COORDINATE).contains(&size.height_emu)
        })
        .unwrap_or(DEFAULT_SIZE);
    let background = [Some(root), layout.as_ref(), master.as_ref()]
        .into_iter()
        .flatten()
        .find_map(|root| background(root, &palette))
        .unwrap_or(0xff_ffff);
    let foreground = palette.0.get("dk1").copied().unwrap_or(0x12_1825);
    let mut shapes = Vec::new();
    let mut approximate = false;
    let mut budget = Budget::new("Slide canvas text", MAX_LAYOUT_TEXT);
    let mut seen = HashSet::new();
    let mut duplicates = HashSet::new();
    for id in tree(root)
        .into_iter()
        .flat_map(El::elements)
        .filter_map(shape_id)
    {
        if !seen.insert(id) {
            duplicates.insert(id);
        }
    }
    seen.clear();
    let mut pictures = Pictures::new(package, part);
    for element in tree(root).into_iter().flat_map(El::elements) {
        if matches!(
            element.name.as_str(),
            "p:nvGrpSpPr" | "p:grpSpPr" | "p:extLst"
        ) {
            continue;
        }
        if shapes.len() >= MAX_OBJECTS {
            approximate = true;
            break;
        }
        let xfrm = transform(element);
        let inherited_layout = placeholder(element)
            .and_then(|ph| placeholder_shape(layout.as_ref().and_then(tree), ph));
        let inherited_master = inherited_layout
            .and_then(placeholder)
            .or_else(|| placeholder(element))
            .and_then(|ph| placeholder_shape(master.as_ref().and_then(tree), ph));
        let resolved = xfrm
            .or_else(|| inherited_layout.and_then(transform))
            .or_else(|| inherited_master.and_then(transform))
            .or_else(|| element.child("p:xfrm"));
        let Some(bounds) = resolved.and_then(read_bounds) else {
            approximate = true;
            continue;
        };
        let Some(id) = shape_id(element).filter(|id| *id > 0 && seen.insert(*id)) else {
            approximate = true;
            continue;
        };
        let name = element
            .elements()
            .find_map(|el| el.child("p:cNvPr"))
            .and_then(|el| el.attr("name"))
            .unwrap_or("Shape")
            .chars()
            .take(128)
            .collect();
        let body = element.child("p:txBody");
        let title = matches!(
            placeholder(element).and_then(|ph| ph.attr("type")),
            Some("title" | "ctrTitle")
        );
        let properties = element.child("p:spPr");
        let picture = if let Some(data) = inserted_picture(id) {
            units::picture::dimensions(&data.bytes).and_then(|(width, height)| {
                pictures.remaining_pixels = pictures
                    .remaining_pixels
                    .checked_sub(u64::from(width) * u64::from(height))?;
                Some(SlidePicture { data, crop: [0; 4] })
            })
        } else if element.is("p:pic") {
            pictures.read(element)
        } else {
            None
        };
        let geometry = if picture.is_some() {
            Geometry::Picture
        } else if !element.is("p:sp") {
            Geometry::Placeholder
        } else {
            match properties.and_then(|el| el.child_attr("a:prstGeom", "prst")) {
                Some("ellipse") => Geometry::Ellipse,
                Some("roundRect") => Geometry::RoundedRectangle,
                Some("rect") | None
                    if properties.is_none_or(|el| el.child("a:custGeom").is_none()) =>
                {
                    Geometry::Rectangle
                }
                _ => Geometry::Placeholder,
            }
        };
        approximate |=
            geometry == Geometry::Placeholder || resolved.is_some_and(|xf| !unrotated(xf));
        let margins = body.and_then(|el| el.child("a:bodyPr"));
        let inset = |key, default| {
            margins
                .and_then(|body| body.attr_u32(key))
                .unwrap_or(default)
                .min(1_000_000)
        };
        let vertical = match margins.and_then(|body| body.attr("anchor")) {
            Some("ctr") => Vertical::Center,
            Some("b") => Vertical::Bottom,
            _ => Vertical::Top,
        };
        shapes.push(SlideShape {
            id,
            name,
            is_title: title,
            bounds,
            editable: movable(element) && !duplicates.contains(&id),
            fill: properties.and_then(|el| palette.solid(el)),
            outline: properties.and_then(|el| palette.solid(el.child("a:ln")?)),
            paragraphs: paragraphs(body, title, foreground, &palette, &mut budget)?,
            geometry,
            picture,
            insets: [
                inset("lIns", 91_440),
                inset("tIns", 45_720),
                inset("rIns", 91_440),
                inset("bIns", 45_720),
            ],
            vertical,
        });
    }
    Ok(SlideLayout {
        size,
        background,
        shapes,
        approximate,
    })
}
