//! Word paragraph frames use signed twips and sentinel alignment values.
use skaf_docs_model::props::TextFrame;

use crate::stream::short;

#[derive(Default)]
pub(super) struct FrameRecord {
    position: Option<u8>,
    wrapping: Option<u8>,
    x: Option<i16>,
    y: Option<i16>,
    width: Option<u16>,
    height: Option<u16>,
    locked: Option<bool>,
    horizontal_spacing: Option<u16>,
    vertical_spacing: Option<u16>,
}

impl FrameRecord {
    pub fn property(&mut self, code: u16, arg: &[u8]) -> Option<bool> {
        let value = || short(arg, 0).ok();
        match code {
            0x8418 => self.x = Some(value()? as i16),
            0x8419 => self.y = Some(value()? as i16),
            0x841a => self.width = Some(value()?),
            0x442b => self.height = Some(value()?),
            0x261b => self.position = arg.first().copied(),
            0x2423 => self.wrapping = arg.first().copied(),
            0x2430 => self.locked = Some(*arg.first()? != 0),
            0x842e => self.vertical_spacing = Some(value()?),
            0x842f => self.horizontal_spacing = Some(value()?),
            _ => return Some(false),
        }
        Some(true)
    }

    pub fn finish(self, old: &mut Option<TextFrame>) -> Option<()> {
        let absolute = self.x.is_some_and(|v| v != 0)
            || self.y.is_some_and(|v| v != 0)
            || self.width.is_some_and(|v| v != 0)
            || self.height.is_some_and(|v| v != 0);
        if !absolute && old.is_none() {
            return Some(());
        }
        let frame = old.get_or_insert_with(|| TextFrame {
            horizontal: From::from((0., None, "text".into(), 0.)),
            vertical: From::from((0., None, "text".into(), 0.)),
            wrap: "auto".into(),
            ..Default::default()
        });
        if let Some(value) = self.position {
            frame.horizontal.anchor = match value >> 6 {
                0 => "text",
                1 => "margin",
                2 => "page",
                _ => return None,
            }
            .into();
            frame.vertical.anchor = match (value >> 4) & 3 {
                0 => "margin",
                1 => "page",
                2 => "text",
                _ => return None,
            }
            .into();
        }
        if let Some(value) = self.wrapping {
            frame.wrap = match value {
                0 => "auto",
                1 => "notBeside",
                2 => "around",
                3 => "none",
                4 => "tight",
                5 => "through",
                _ => return None,
            }
            .into();
        }
        if let Some(x) = self.x {
            let align = match x {
                0 => Some("left"),
                -4 => Some("center"),
                -8 => Some("right"),
                -12 => Some("inside"),
                -16 => Some("outside"),
                _ => None,
            };
            frame.horizontal.alignment = align.map(str::to_owned);
            frame.horizontal.offset = if align.is_none() { signed_position(x) } else { 0. };
        }
        if let Some(y) = self.y {
            let align = match y {
                -4 => Some("top"),
                -8 => Some("center"),
                -12 => Some("bottom"),
                -16 => Some("inside"),
                -20 => Some("outside"),
                _ => None,
            };
            frame.vertical.alignment = align.map(str::to_owned);
            frame.vertical.offset = if align.is_none() { signed_position(y) } else { 0. };
        }
        if let Some(width) = self.width {
            frame.extent.w = (width > 0).then(|| dimension(width));
        }
        if let Some(height) = self.height {
            let size = height & 0x7fff;
            frame.extent.h = (size > 0).then(|| dimension(size));
            frame.extent.h_exact = size != 0 && height & 0x8000 == 0;
        }
        if let Some(value) = self.locked {
            frame.anchor_lock = Some(value);
        }
        if let Some(value) = self.horizontal_spacing {
            frame.horizontal.padding = dimension(value);
        }
        if let Some(value) = self.vertical_spacing {
            frame.vertical.padding = dimension(value);
        }
        Some(())
    }
}

fn dimension(twips: u16) -> f32 {
    f32::from(twips.min(31_680)) / 20.
}

fn signed_position(twips: i16) -> f32 {
    f32::from(twips.clamp(-31_680, 31_680)) / 20.
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn anchors_alignments_and_minimum_height_are_independent() {
        let mut record = FrameRecord::default();
        assert_eq!(record.property(0x261b, &[0x60]), Some(true));
        assert_eq!(record.property(0x8418, &(-4i16).to_le_bytes()), Some(true));
        assert_eq!(record.property(0x8419, &(-12i16).to_le_bytes()), Some(true));
        assert_eq!(record.property(0x442b, &(0x8000u16 | 240).to_le_bytes()), Some(true));
        let mut frame = None;
        record.finish(&mut frame).unwrap();
        let frame = frame.unwrap();
        assert_eq!((frame.horizontal.anchor.as_str(), frame.vertical.anchor.as_str()), ("margin", "text"));
        assert_eq!((frame.horizontal.alignment.as_deref(), frame.vertical.alignment.as_deref()), (Some("center"), Some("bottom")));
        assert_eq!(frame.extent.h, Some(12.));
        assert!(!frame.extent.h_exact);
    }
}
