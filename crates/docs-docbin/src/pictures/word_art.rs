//! Inline OfficeArt geometry text from the Data stream. The editor keeps the
//! text and warp editable. Three-dimensional lighting and projection do not
//! have an equivalent in the text-effects model.
use super::{Record, floating::Position};
use crate::stream::{long, short};
use skaf_docs_model::{
    Align, CharProps, Document, InlineObject, Paragraph, PartKind, Rgb,
    para::{Float, ShapeKind},
    para_block,
    wordart::{GradStop, TextEffects, TextFill, TextOutline, TextWarp, WARP_PRESETS},
};

const MAX_WORD_ART_TEXT_BYTES: usize = 8192;
const MAX_FONT_BYTES: usize = 512;
const FIXED: f32 = 65536.;
const EMUS_PER_POINT: f32 = 12700.;

pub(super) struct WordArt {
    shape: u32,
    text: String,
    font: Option<String>,
    warp: TextWarp,
    props: Style,
    pub(super) position: Position,
    flip_h: bool,
    flip_v: bool,
}

struct Style {
    size: Option<f32>,
    align: Align,
    fill: Rgb,
    back: Rgb,
    line: Rgb,
    width: f32,
    fill_type: u32,
    angle: f32,
    focus: i32,
    filled: bool,
    outlined: bool,
    bold: bool,
    italic: bool,
    rotation: f32,
    opacity: f32,
    back_opacity: f32,
    line_opacity: f32,
    simplified: bool,
}

impl Default for Style {
    fn default() -> Self {
        Self {
            size: None,
            align: Align::Center,
            fill: Rgb(255, 255, 255),
            back: Rgb(255, 255, 255),
            line: Rgb::BLACK,
            width: 0.75,
            fill_type: 0,
            angle: 0.,
            focus: 0,
            filled: true,
            outlined: true,
            bold: false,
            italic: false,
            rotation: 0.,
            opacity: 0.,
            back_opacity: 0.,
            line_opacity: 0.,
            simplified: false,
        }
    }
}

/// Geometry text preset IDs follow the DrawingML preset order, apart from
/// the four can and curve IDs, which OfficeArt places later in its table.
fn preset(id: usize) -> Option<TextWarp> {
    let name = match id {
        0x88..=0x97 => WARP_PRESETS[id - 0x88 + 1],
        0x98 => "textCurveUp",
        0x99 => "textCurveDown",
        0x9c..=0xad => WARP_PRESETS[id - 0x9c + 21],
        0xae => "textCanUp",
        0xaf => "textCanDown",
        0x9a => "textCascadeUp",
        0x9b => "textCascadeDown",
        _ => return None,
    };
    TextWarp::new(name)
}

fn string(data: &[u8], max: usize) -> Option<String> {
    let (pairs, []) = data.as_chunks::<2>() else { return None };
    if data.len() > max {
        return None;
    }
    let (&[0, 0], characters) = pairs.split_last()? else { return None };
    char::decode_utf16(characters.iter().copied().map(u16::from_le_bytes))
        .map(|value| value.ok().filter(|ch| !ch.is_control() || matches!(ch, '\r' | '\n' | '\t')))
        .collect()
}

fn rgb(value: u32) -> Option<Rgb> {
    let [red, green, blue, flags] = value.to_le_bytes();
    (flags == 0).then_some(Rgb(red, green, blue))
}

fn tint(opacity: u32) -> Option<f32> {
    (opacity <= 65536).then_some(100. - opacity as f32 * (100. / FIXED))
}

fn bool_prop(packed: u32, flag: u32, old: bool) -> bool {
    if packed & (flag << 16) != 0 { packed & flag != 0 } else { old }
}

impl WordArt {
    pub(super) fn is_preset(id: usize) -> bool {
        matches!(id, 0x88..=0xaf)
    }

    pub(super) fn decode(mut record: Record<'_>) -> Option<Self> {
        let head = Record::take(&mut record.data)?;
        if record.tag != 0xf004 || head.tag != 0xf00a || head.data.len() != 8 {
            return None;
        }
        let shape = long(head.data, 0).ok()?.try_into().ok()?;
        let flags = long(head.data, 4).ok()?;
        if flags & !0x0ac0 != 0 {
            return None;
        }
        let mut warp = preset(head.instance)?;
        let mut style = Style::default();
        let mut position = Position::default();
        let mut text = None;
        let mut font = None;
        let mut adjustment = None;
        while !record.data.is_empty() {
            let property = Record::take(&mut record.data)?;
            match property.tag {
                0xf010 | 0xf011 if property.data.len() == 4 => continue,
                0xf00b | 0xf121 | 0xf122 => {}
                _ => return None,
            }
            let (entries, mut data) = property.data.split_at_checked(property.instance * 6)?;
            for row in entries.as_chunks::<6>().0 {
                let op = short(row, 0).ok()?;
                let value = u32::from_le_bytes(*row[2..].first_chunk()?);
                let extra = if op & 0x8000 == 0 {
                    &[][..]
                } else {
                    let (extra, remaining) = data.split_at_checked(value as usize)?;
                    data = remaining;
                    extra
                };
                let key = op & 0x3fff;
                if op & 0x8000 != 0 && !matches!(key, 0xc0 | 0xc5 | 0x380) {
                    return None;
                }
                match key {
                    0x04 => style.rotation = value as i32 as f32 / FIXED,
                    0xc0 => text = Some(string(extra, MAX_WORD_ART_TEXT_BYTES)?),
                    0xc2 => {
                        style.align = match value {
                            1 => Align::Center,
                            2 => Align::Left,
                            3 => Align::Right,
                            _ => return None,
                        };
                    }
                    0xc3 if value <= i32::MAX as u32 => style.size = Some(value as f32 / FIXED),
                    0xc5 => font = Some(string(extra, MAX_FONT_BYTES)?),
                    0xff => {
                        style.bold = bool_prop(value, 0x20, false);
                        style.italic = bool_prop(value, 0x10, false);
                        if bool_prop(value, 0x2000, false) || value & 0x000f & (value >> 16) != 0 {
                            style.simplified = true;
                        }
                    }
                    0x147 => adjustment = Some(value as i32),
                    0x180 if matches!(value, 0 | 4 | 7) => style.fill_type = value,
                    0x181 => style.fill = rgb(value)?,
                    0x182 => style.opacity = tint(value)?,
                    0x183 => style.back = rgb(value)?,
                    0x184 => style.back_opacity = tint(value)?,
                    0x18b => style.angle = -(value as i32 as f32 / FIXED),
                    0x18c => style.focus = (value as i32).clamp(-100, 100),
                    0x1bf => style.filled = bool_prop(value, 0x10, true),
                    0x1c0 => style.line = rgb(value)?,
                    0x1c1 => style.line_opacity = tint(value)?,
                    0x1cb => style.width = (value as f32 / EMUS_PER_POINT).min(20.),
                    0x1ff => style.outlined = bool_prop(value, 0x08, true),
                    0x85 if value <= 4 => style.simplified |= !matches!(value, 0 | 2),
                    0x87 if value == 1 => (), // Geometry text fits the shape width.
                    0x17f => (),              // The preset identifies the geometry-text path.
                    0x1c2 => {
                        rgb(value)?;
                    }
                    0x1d6 => style.simplified |= value != 0,
                    0x380 => {
                        string(extra, MAX_WORD_ART_TEXT_BYTES)?;
                    }
                    0x3bf => (), // Display layer comes from the Word drawing anchor.
                    900..=903 | 911..=914 => position.property(key, value as usize)?,
                    // Older special effects are approximated in two dimensions.
                    // Preserve the text paint and geometry independently of them.
                    0x201 | 0x23f | 0x27f | 0x280..=0x2ff => style.simplified = true,
                    _ => return None,
                }
            }
            if !data.is_empty() {
                return None;
            }
        }
        if let Some(value) = adjustment {
            if matches!(head.instance, 0xa0..=0xa7) && (0..=21600).contains(&value) {
                warp.set_adj("adj", i64::from(value) * 100_000 / 21_600);
            } else {
                style.simplified = true;
            }
        }
        Some(Self {
            shape,
            text: text.filter(|text| !text.is_empty())?,
            font: font.filter(|font| !font.is_empty()),
            warp,
            props: style,
            position,
            flip_h: flags & 0x40 != 0,
            flip_v: flags & 0x80 != 0,
        })
    }

    pub(super) fn lines(&self) -> usize {
        // Counting CRLF twice here keeps the budget conservative.
        1 + self.text.bytes().filter(|&byte| matches!(byte, b'\r' | b'\n')).count()
    }

    pub(super) fn insert(self, doc: &mut Document, w: f32, h: f32, mut float: Float) -> Option<(InlineObject, bool)> {
        let line_count = self.lines();
        if line_count > 64 {
            return None;
        }
        let style = self.props;
        let fg = |pos| GradStop { pos, ink: From::from((style.fill, style.opacity)) };
        let bg = |pos| GradStop { pos, ink: From::from((style.back, style.back_opacity)) };
        let fill = if !style.filled {
            TextFill::None
        } else if style.fill_type == 0 {
            TextFill::Flat(skaf_docs_model::wordart::ColorOpacity { color: style.fill, transparency: style.opacity })
        } else {
            let stops = match style.focus {
                -99..=-1 => vec![fg(0.), bg(100. + style.focus as f32), fg(100.)],
                1..=99 => vec![bg(0.), fg(style.focus as f32), bg(100.)],
                -100 | 100 => vec![bg(0.), fg(100.)],
                _ => vec![fg(0.), bg(100.)],
            };
            TextFill::Gradient { stops, angle: style.angle.rem_euclid(360.) }
        };
        let outline = TextOutline { width: style.width, ink: From::from((style.outlined.then_some(style.line), style.line_opacity)) };
        let props = CharProps {
            font: self.font,
            size: Some(style.size.unwrap_or(h).clamp(1., 400.)),
            bold: style.bold.then_some(true),
            italic: style.italic.then_some(true),
            text_effects: Some(Box::new(TextEffects { fill: Some(fill), outline: Some(outline), ..Default::default() })),
            ..Default::default()
        };
        let mut lines = Vec::with_capacity(line_count);
        let contents = self.text.replace("\r\n", "\n").replace('\r', "\n");
        for text in contents.split('\n') {
            let mut paragraph = Paragraph::with_text(text, props.clone());
            paragraph.props.align = Some(style.align);
            lines.push(para_block(paragraph));
        }
        let part = doc.try_add_part(PartKind::TextBox, lines).ok()?;
        doc.parts.get_mut(&part)?.body.inset = Some([0; 4]);
        (float.rot, float.flip_h, float.flip_v) = (style.rotation, self.flip_h, self.flip_v);
        let object = InlineObject::Shape {
            kind: ShapeKind::TextBox,
            w,
            h,
            fill: None,
            stroke: None,
            stroke_width: 0.,
            float,
            story: Some(part),
            freeform: None,
            effects: Default::default(),
            extra: skaf_docs_model::connector::ShapeExtra { id: self.shape, warp: Some(self.warp), ..Default::default() },
        };
        Some((object, style.simplified || style.fill_type == 7))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn record(tag: u16, options: u16, contents: &[u8]) -> Vec<u8> {
        [options.to_le_bytes().as_slice(), &tag.to_le_bytes(), &(contents.len() as u32).to_le_bytes(), contents].concat()
    }

    #[test]
    fn validates_inline_geometry_text_before_allocating_a_story() {
        let text: Vec<u8> = "Editable \u{1f680}\0".encode_utf16().flat_map(u16::to_le_bytes).collect();
        let value = [0x80c0u16.to_le_bytes().as_slice(), &(text.len() as u32).to_le_bytes(), &text].concat();
        let shape = record(0xf00a, (0x88 << 4) | 2, &[1u32.to_le_bytes(), 0xa00u32.to_le_bytes()].concat());
        let contents = [shape, record(0xf00b, 0x13, &value)].concat();
        let input = Record { tag: 0xf004, instance: 0, data: &contents };
        let decoded = WordArt::decode(input).unwrap();
        assert_eq!(decoded.text, "Editable \u{1f680}");
        assert_eq!(decoded.warp.preset, "textPlain");
        let mut doc = Document::new();
        let (object, approximate) = decoded.insert(&mut doc, 180., 48., Float::default()).unwrap();
        assert!(!approximate);
        let InlineObject::Shape { story: Some(id), .. } = object else { panic!("missing shape story") };
        assert_eq!(doc.parts.get(&id).unwrap().blocks[0].as_para().unwrap().text, "Editable \u{1f680}");
        let tail = contents.len() - 1;
        assert!(WordArt::decode(Record { data: &contents[..tail], ..input }).is_none());
        assert!(string(&[0xff, 0xdb, 0, 0], MAX_WORD_ART_TEXT_BYTES).is_none());
        assert!(string(&[0xff, 0xdb, 0, 0], 2).is_none());
    }
}
