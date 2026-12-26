use super::*;
use crate::lexer::append_hex;
use skaf_docs_reader_model::{
    fill::Fill,
    para::{Anchor, Float, ShapeKind, Wrap},
};

const PICTURE_LIMIT: usize = 32 * 1024 * 1024;
const MEDIA_LIMIT: usize = 128 * 1024 * 1024;
const MAX_PIXELS: u64 = 40_000_000;

impl Reader {
    pub(super) fn picture(&mut self, image: Group<'_>) -> Option<InlineObject> {
        let mut bytes = Vec::new();
        let mut pending = None;
        let limit = PICTURE_LIMIT.min(MEDIA_LIMIT.saturating_sub(self.image_bytes));
        for item in image.items() {
            match item {
                Item::Token(Token::Text(hex)) => {
                    if !append_hex(hex, &mut pending, &mut bytes, limit) {
                        return None;
                    }
                }
                Item::Token(Token::Bin(chunk)) => {
                    if chunk.len() > limit.saturating_sub(bytes.len()) {
                        return None;
                    }
                    bytes.extend_from_slice(chunk);
                }
                _ => {}
            }
        }
        if bytes.is_empty() {
            return None;
        }
        let (width, height, ext) = if let Ok(format) = image::guess_format(&bytes) {
            let (width, height) = dimensions(&bytes, format)?;
            if u64::from(width) * u64::from(height) > MAX_PIXELS {
                return None;
            }
            (width as f32 * 0.75, height as f32 * 0.75, format.extensions_str().first().copied().unwrap_or("png"))
        } else if skaf_docs_metafile::is_metafile(&bytes) {
            let picture = skaf_docs_metafile::parse(&bytes).ok()?;
            let ext = if image.has("emfblip") { "emf" } else { "wmf" };
            (picture.extent[0], picture.extent[1], ext)
        } else {
            return None;
        };
        let scaled = |target, dimension, natural, scale| {
            let nominal = image.param(target).map(points).or_else(|| image.param(dimension).map(|n| n as f32 * 0.75)).unwrap_or(natural);
            (nominal * image.param(scale).unwrap_or(100).clamp(1, 1000) as f32 / 100.0).clamp(1.0, 1584.0)
        };
        let w = scaled("picwgoal", "picw", width, "picscalex");
        let h = scaled("pichgoal", "pich", height, "picscaley");
        let alt = image
            .get("picprop")
            .and_then(|g| {
                g.groups().find_map(|property| {
                    let name = property.get("sn")?.string(1252, 256)?;
                    if name == "wzDescription" { property.get("sv")?.string(1252, MAX_LABEL) } else { None }
                })
            })
            .unwrap_or_default();
        self.image_bytes += bytes.len();
        let media = self.doc.add_media(bytes, ext);
        Some(InlineObject::Image { media, w, h, alt, float: Float::default(), crop: [0.0; 4], fx: Default::default(), ole: None })
    }

    pub(super) fn shape(&mut self, source: Group<'_>, state: &Scope, depth: usize) -> Option<InlineObject> {
        let instance = source.get("shpinst")?;
        let mut props = HashMap::new();
        for property in instance.groups().filter(|p| p.destination().0 == "sp").take(256) {
            let Some(name) = property.get("sn").and_then(|g| g.string(1252, 96)) else { continue };
            let Some(value) = property.get("sv").and_then(|g| g.string(1252, 1024)) else { continue };
            props.insert(name, value);
        }
        let property = |name: &str| props.get(name).and_then(|raw| raw.trim().parse::<i32>().ok());
        let kind = match property("shapeType") {
            Some(1) => ShapeKind::Rectangle,
            Some(2) => ShapeKind::RoundedRectangle,
            Some(3) => ShapeKind::Ellipse,
            Some(4) => ShapeKind::Diamond,
            Some(5) => ShapeKind::Triangle,
            Some(6) => ShapeKind::RightTriangle,
            Some(20) => ShapeKind::Line,
            Some(13) => ShapeKind::Arrow,
            Some(202) => ShapeKind::Rectangle,
            _ => return None,
        };
        let number = |name| source.param(name).or_else(|| instance.param(name)).unwrap_or(0);
        let bind_x = if source.has("shpbxpage") {
            Anchor::Page
        } else if source.has("shpbxmargin") {
            Anchor::Margin
        } else {
            Anchor::Column
        };
        let bind_y = if source.has("shpbypage") {
            Anchor::Page
        } else if source.has("shpbymargin") {
            Anchor::Margin
        } else {
            Anchor::Paragraph
        };
        let wrap = match number("shpwr") {
            1 => Wrap::TopAndBottom,
            2 => Wrap::Square,
            4 => Wrap::Tight,
            5 => Wrap::Through,
            _ if number("shpfblwtxt") != 0 => Wrap::BehindText,
            _ => Wrap::InFrontOfText,
        };
        // Office shape angles and opacity use 16 fractional bits.
        let float = Float {
            x: points(number("shpleft")),
            y: points(number("shptop")),
            h_rel: bind_x,
            v_rel: bind_y,
            flip_h: property("fFlipH").is_some_and(|n| n != 0),
            flip_v: property("fFlipV").is_some_and(|n| n != 0),
            rot: (property("rotation").unwrap_or(0) as f32 / 65536.) % 360.,
            wrap,
            ..Default::default()
        };
        let w = points(number("shpright").saturating_sub(number("shpleft"))).max(1.);
        let h = points(number("shpbottom").saturating_sub(number("shptop"))).max(1.);
        let rgb = |color: i32| Rgb(color as u8, (color >> 8) as u8, (color >> 16) as u8);
        let fill = match (property("fFilled"), property("fillColor")) {
            (Some(0), _) | (_, None) => None,
            (_, Some(value)) => {
                let opacity = property("fillOpacity").unwrap_or(65536).clamp(0, 65536);
                Some(Fill::Flat(skaf_docs_reader_model::wordart::ColorOpacity {
                    color: rgb(value),
                    transparency: (65536 - opacity) as f32 * (100. / 65536.),
                }))
            }
        };
        let story = instance.get("shptxt").or_else(|| source.get("shptxt")).filter(|_| self.doc.parts.len() < MAX_STORIES).map(|text| {
            let blocks = self.substory(text, state, Mode::Other, depth);
            self.doc.add_part(PartKind::TextBox, blocks)
        });
        Some(InlineObject::Shape {
            kind,
            w,
            h,
            fill,
            stroke: (property("fLine") != Some(0)).then(|| rgb(property("lineColor").unwrap_or(0))),
            stroke_width: (property("lineWidth").unwrap_or(12700) as f32 / 12700.).clamp(0., 96.),
            float,
            story,
            freeform: None,
            effects: Default::default(),
            extra: Default::default(),
        })
    }
}

fn dimensions(bytes: &[u8], format: image::ImageFormat) -> Option<(u32, u32)> {
    // The layout needs only IHDR's dimensions. A truncated image can be
    // retained for round trip even if it cannot be drawn.
    if format == image::ImageFormat::Png && bytes.get(8..16) == Some(b"\0\0\0\x0dIHDR") {
        return Some((u32::from_be_bytes(bytes.get(16..20)?.try_into().ok()?), u32::from_be_bytes(bytes.get(20..24)?.try_into().ok()?)));
    }
    image::ImageReader::with_format(std::io::Cursor::new(bytes), format).into_dimensions().ok()
}
