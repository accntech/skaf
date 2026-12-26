//! Editable OfficeArt preset shapes and groups. Coordinates come from the
//! group or child anchor records, and property operands follow MS-ODRAW.
use super::{
    MAX_REFERENCES, Record,
    floating::{PictureShape, Position},
};
use crate::stream::{long, short};
use skaf_docs_model::{
    InlineObject, MAX_TEXT_BOX_INSET, Rgb, TEXT_BOX_INSET, TextBody,
    connector::{LineCap, LineCompound},
    fill::Fill,
    freeform::Freeform,
    line_dash::LineDash,
    para::{Float, GroupChild, MAX_GROUP_CHILDREN, ShapeKind},
};
use std::sync::Arc;

mod geometry;

pub(super) struct Vector {
    style: Paint,
    content: Content,
    freeform: Option<Arc<Freeform>>,
    pub textboxes: Vec<Textbox>,
    pub images: Vec<GroupPicture>,
}

pub(super) struct GroupPicture {
    pub shape: PictureShape,
    pub size: (f32, f32),
    pub path: Vec<usize>,
}

pub(super) struct Textbox {
    pub shape_id: usize,
    pub index: usize,
    pub ordinal: usize,
    pub next_shape: Option<usize>,
    pub body: TextBody,
    pub path: Vec<usize>,
}

enum Content {
    Shape(ShapeKind),
    EmbeddedPicture,
    Group { width: f32, height: f32, children: Vec<GroupChild> },
}

struct Paint {
    fill: Rgb,
    fill_transparency: f32,
    stroke: Rgb,
    filled: bool,
    outlined: bool,
    width: f32,
    dash: LineDash,
    compound: LineCompound,
    cap: LineCap,
    rotation: f32,
    flip_h: bool,
    flip_v: bool,
}

impl Default for Paint {
    fn default() -> Self {
        Self {
            fill: Rgb(255, 255, 255),
            fill_transparency: 0.,
            stroke: Rgb(0, 0, 0),
            filled: true,
            outlined: true,
            width: 0.75,
            dash: LineDash::Solid,
            compound: LineCompound::Single,
            cap: LineCap::Round,
            rotation: 0.,
            flip_h: false,
            flip_v: false,
        }
    }
}

impl Vector {
    pub fn is_line(&self) -> bool {
        matches!(self.content, Content::Shape(ShapeKind::Line))
    }

    pub fn object(self, w: f32, h: f32, mut float: Float) -> InlineObject {
        float.rot = self.style.rotation;
        float.flip_h = self.style.flip_h;
        float.flip_v = self.style.flip_v;
        match self.content {
            Content::EmbeddedPicture => {
                InlineObject::Image { media: String::new(), w, h, alt: String::new(), crop: [0.; 4], float, fx: Default::default(), ole: None }
            }
            Content::Shape(kind) => InlineObject::Shape {
                kind,
                w,
                h,
                float,
                fill: self.style.filled.then_some(Fill::Flat(skaf_docs_model::wordart::ColorOpacity {
                    color: self.style.fill,
                    transparency: self.style.fill_transparency,
                })),
                stroke: self.style.outlined.then_some(self.style.stroke),
                stroke_width: self.style.width,
                story: None,
                freeform: self.freeform,
                effects: Default::default(),
                extra: skaf_docs_model::connector::ShapeExtra {
                    dash: self.style.dash,
                    compound: self.style.compound,
                    cap: self.style.cap,
                    ..Default::default()
                },
            },
            Content::Group { width, height, children } => InlineObject::Group { w, h, float, ch_w: width, ch_h: height, children, canvas: None },
        }
    }
}

#[derive(Clone, Copy)]
struct Bounds {
    x: i32,
    y: i32,
    right: i32,
    bottom: i32,
}

impl Bounds {
    fn read(bytes: &[u8]) -> Option<Self> {
        let data: &[[u8; 4]; 4] = bytes.as_chunks().0.try_into().ok()?;
        if bytes.len() != 16 {
            return None;
        }
        let [x, y, right, bottom] = data.map(i32::from_le_bytes);
        // Bound coordinate magnitudes before converting them to f32 or
        // subtracting the origin. This also keeps unit twips distinguishable.
        if [x, y, right, bottom].iter().any(|&n| !(-1_000_000..=1_000_000).contains(&n)) || x > right || y > bottom {
            return None;
        }
        Some(Self { x, y, right, bottom })
    }

    fn size(self) -> (f32, f32) {
        ((self.right - self.x) as f32, (self.bottom - self.y) as f32)
    }
}

const MAX_GROUP_DEPTH: usize = 8;

pub(super) fn parse(record: Record<'_>, visited: &mut usize) -> Option<(usize, Vector, Position)> {
    let parsed = element(record, visited, 0)?;
    parsed.anchor.is_none().then_some((parsed.id, parsed.vector, parsed.position))
}

struct Element {
    id: usize,
    anchor: Option<Bounds>,
    position: Position,
    vector: Vector,
}

fn element(record: Record<'_>, visited: &mut usize, depth: usize) -> Option<Element> {
    *visited = visited.checked_add(1)?;
    if *visited > MAX_REFERENCES || depth > MAX_GROUP_DEPTH {
        return None;
    }
    let mut next = record.data;
    let group = record.tag == 0xf003;
    let (mut entry, coordinate_space) = if group {
        let head = Record::take(&mut next)?;
        if head.tag != 0xf004 {
            return None;
        }
        let mut records = head.data;
        let coordinates = Record::take(&mut records)?;
        if coordinates.tag != 0xf009 {
            return None;
        }
        (records, Some(Bounds::read(coordinates.data)?))
    } else if record.tag == 0xf004 {
        (next, None)
    } else {
        return None;
    };
    let fsp = Record::take(&mut entry)?;
    if fsp.tag != 0xf00a || fsp.data.len() != 8 {
        return None;
    }
    let id = long(fsp.data, 0).ok()?;
    let flags = long(fsp.data, 4).ok()?;
    if flags & !0x0ac3 != 0 || (flags & 1 != 0) != group || (flags & 2 != 0) != (depth > 0) {
        return None;
    }
    let mut style = Paint { flip_h: flags & 0x40 != 0, flip_v: flags & 0x80 != 0, ..Paint::default() };
    let mut position = Position::default();
    let mut anchor = None;
    let mut textbox = None;
    let mut painted_textbox = None;
    let mut next_textbox = None;
    let mut textbox_body = TextBody::default();
    let mut geometry = geometry::Geometry::default();
    let mut picture = if fsp.instance == 75 && depth > 0 { Some(PictureShape::with_flags(flags)) } else { None };
    while !entry.is_empty() {
        let part = Record::take(&mut entry)?;
        match part.tag {
            0xf00b | 0xf121 | 0xf122 => match &mut picture {
                Some(picture) => picture.properties(part)?,
                None => paint(part, &mut style, &mut position, &mut painted_textbox, &mut next_textbox, &mut textbox_body, &mut geometry)?,
            },
            0xf00f if depth > 0 && anchor.is_none() => anchor = Some(Bounds::read(part.data)?),
            0xf00d if part.data.len() == 4 && textbox.is_none() => {
                let id = long(part.data, 0).ok()?;
                textbox = Some(id);
            }
            0xf010 | 0xf011 if part.data.len() == 4 => (),
            _ => return None,
        }
    }
    if let (Some(client), Some(property)) = (textbox, painted_textbox)
        && client != property
    {
        return None;
    }
    let textbox = match textbox.or(painted_textbox) {
        Some(id) if id != 0 => Some(((id >> 16).checked_sub(1)?, id & 0xffff)),
        _ => None,
    };
    let mut textboxes = Vec::new();
    let mut images = Vec::new();
    let mut freeform = None;
    let content = if let Some(group) = coordinate_space {
        if fsp.instance != 0 {
            return None;
        }
        let (width, height) = group.size();
        if width == 0. || height == 0. {
            return None;
        }
        let mut children = Vec::new();
        while !next.is_empty() {
            if children.len() >= MAX_GROUP_CHILDREN {
                return None;
            }
            let mut member = element(Record::take(&mut next)?, visited, depth + 1)?;
            let bounds = member.anchor?;
            let (w, h) = bounds.size();
            for mut textbox in std::mem::take(&mut member.vector.textboxes) {
                textbox.path.insert(0, children.len());
                textboxes.push(textbox);
            }
            for mut image in std::mem::take(&mut member.vector.images) {
                image.path.insert(0, children.len());
                images.push(image);
            }
            children.push(GroupChild {
                x: (bounds.x - group.x) as f32,
                y: (bounds.y - group.y) as f32,
                obj: member.vector.object(w, h, Float::default()),
            });
        }
        if children.is_empty() {
            return None;
        }
        Content::Group { width, height, children }
    } else if let Some(picture) = picture.filter(PictureShape::has_blip) {
        images.push(GroupPicture { shape: picture, size: anchor?.size(), path: Vec::new() });
        Content::EmbeddedPicture
    } else {
        let kind = match fsp.instance {
            0 => {
                let curve = geometry.read()?;
                let cost = curve.curves.as_ref()?.len().div_ceil(16);
                *visited = visited.checked_add(cost)?;
                if *visited > MAX_REFERENCES {
                    return None;
                }
                freeform = Some(Arc::new(curve));
                ShapeKind::Freeform
            }
            1 | 75 => ShapeKind::Rectangle,
            2 => ShapeKind::RoundedRectangle,
            3 => ShapeKind::Ellipse,
            4 => ShapeKind::Diamond,
            5 => ShapeKind::Triangle,
            6 => ShapeKind::RightTriangle,
            202 if textbox.is_some() => ShapeKind::TextBox,
            20 => {
                style.filled = false;
                ShapeKind::Line
            }
            _ => return None,
        };
        Content::Shape(kind)
    };
    if let Some((index, ordinal)) = textbox {
        if !matches!(content, Content::Shape(kind) if kind != ShapeKind::Line) {
            return None;
        }
        textboxes.push(Textbox { shape_id: id, index, ordinal, next_shape: next_textbox, body: textbox_body, path: Vec::new() });
    } else if next_textbox.is_some() {
        return None;
    }
    Some(Element { id, anchor, position, vector: Vector { style, content, freeform, textboxes, images } })
}

fn paint<'a>(
    record: Record<'a>,
    style: &mut Paint,
    position: &mut Position,
    textbox: &mut Option<usize>,
    next_textbox: &mut Option<usize>,
    textbox_body: &mut TextBody,
    geometry: &mut geometry::Geometry<'a>,
) -> Option<()> {
    let (properties, mut payload) = record.data.split_at_checked(record.instance * 6)?;
    for item in properties.as_chunks::<6>().0 {
        let raw = short(item, 0).ok()?;
        let opcode = raw & 0x3fff;
        let value = long(item, 2).ok()? as u32;
        let data = if raw & 0x8000 != 0 {
            if !matches!(opcode, 325 | 326 | 899) {
                return None;
            }
            let length = geometry::array_len(payload)?;
            if value as usize != length && value as usize != length.checked_sub(6)? {
                return None;
            }
            let (data, next) = payload.split_at_checked(length)?;
            payload = next;
            Some(data)
        } else {
            None
        };
        if geometry.property(opcode, value, data)? {
            if matches!(opcode, 320..=323) {
                position.property(opcode, value as usize)?;
            }
            continue;
        }
        let enabled = |bit: u32| (value >> (16 + bit) & 1 != 0).then_some(value >> bit & 1 != 0);
        let rgb = || {
            (value >> 24 == 0).then(|| {
                let [red, green, blue, _] = value.to_le_bytes();
                Rgb(red, green, blue)
            })
        };
        match opcode {
            4 => style.rotation = (value as i32) as f32 / 65536.,
            384 if value == 0 => (), // Solid shape fill.
            385 => style.fill = rgb()?,
            387 if value <= 65536 => style.fill_transparency = 100. - value as f32 * (100. / 65536.),
            450 => {
                rgb()?;
            } // Secondary color affects patterned lines only.
            461 => {
                style.compound = match value {
                    0 => LineCompound::Single,
                    1 => LineCompound::Double,
                    2 => LineCompound::ThickThin,
                    3 => LineCompound::ThinThick,
                    4 => LineCompound::Triple,
                    _ => return None,
                };
            }
            462 => {
                style.dash = match value {
                    0 => LineDash::Solid,
                    1 => LineDash::SystemDash,
                    2 => LineDash::SystemDot,
                    3 => LineDash::SystemDashDot,
                    4 => LineDash::SystemDashDotDot,
                    5 => LineDash::Dot,
                    6 => LineDash::Dash,
                    7 => LineDash::LongDash,
                    8 => LineDash::DashDot,
                    9 => LineDash::LongDashDot,
                    10 => LineDash::LongDashDotDot,
                    _ => return None,
                }
            }
            470 if value == 2 => (), // Default round joins.
            471 => {
                style.cap = match value {
                    0 => LineCap::Round,
                    1 => LineCap::Square,
                    2 => LineCap::Flat,
                    _ => return None,
                };
            }
            135 => {
                textbox_body.anchor = match value {
                    0 | 6 => skaf_docs_model::props::VAlign::Top,
                    1 => skaf_docs_model::props::VAlign::Center,
                    2 | 7 => skaf_docs_model::props::VAlign::Bottom,
                    _ => return None,
                }
            }
            136 => {
                use skaf_docs_model::props::TextVert;
                textbox_body.vert = match value {
                    0 | 4 => TextVert::Horz,
                    1 | 3 | 5 => TextVert::Vert,
                    2 => TextVert::Vert270,
                    _ => return None,
                };
            }
            447 => style.filled = enabled(4).unwrap_or(style.filled),
            448 => style.stroke = rgb()?,
            459 if value <= 1_219_200 => style.width = value as f32 / 12700.,
            511 => style.outlined = enabled(3).unwrap_or(style.outlined),
            513 => {
                rgb()?;
            } // Inactive shadow color. An enabled shadow requires its own display record.
            575 if enabled(1) != Some(true) => (),
            703 if enabled(3) != Some(true) => (), // 3-D properties are present, but extrusion is disabled.
            767 => (),                             // Lighting flags only apply when extrusion is enabled.
            895 if enabled(0) != Some(true) => (), // Perspective is disabled.
            900..=903 | 911..=914 => position.property(opcode, value as usize)?,
            899 => position.outline(data?)?,
            // Text settings on an unlabelled shape, preset path and
            // optional rendering/hit-testing defaults on the group.
            128 if value == 0 => (),
            128 if textbox.is_none() => *textbox = Some(value as usize),
            138 if value == 0 => (),
            138 if next_textbox.is_none() => *next_textbox = Some(value as usize),
            127 | 324 | 344 | 383 | 831 | 959 | 1280 | 1343 | 1407 | 1471 | 1535 | 1599 => (),
            1663 if value == 0x000e_0006 => (),
            133 if value == 2 => (), // A preset shape wraps text at its own bounds.
            191 => {
                textbox_body.auto_fit = enabled(1).unwrap_or(textbox_body.auto_fit);
                if enabled(3) == Some(true) {
                    textbox_body.inset = Some(TEXT_BOX_INSET);
                }
            }
            904 if value == 0 => (), // No regrouping association.
            // Older horizontal rules carry these web sizing hints alongside
            // the actual width and height in the PICF frame.
            915 if value <= 1000 => (),
            916 if value <= 2 => (),
            917 | 918 if value <= 31_680 => (),
            129..=132 if value <= MAX_TEXT_BOX_INSET => {
                textbox_body.inset.get_or_insert(TEXT_BOX_INSET)[usize::from(opcode - 129)] = value;
            }
            1988 | 1989 if value == 0 => (),
            1984 if value == 400 => (),
            _ => return None,
        }
    }
    payload.is_empty().then_some(())
}
