use super::{Corners, editable_tool};
use crate::{
    Tool,
    color::{color_channels, hex_color, hex_value},
};
use anyhow::{Context as _, Result, ensure};
use serde::{Deserialize, Serialize};
use skaf_pdf_engine::{Document, Edit, NoteIcon, Style, UnderlineStyle, render::Annotation};

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Appearance {
    pub(super) style: Style,
    pub(super) underline: UnderlineStyle,
    pub(super) corners: Corners,
    pub(super) icon: NoteIcon,
    pub(super) print_icon: bool,
    pub(super) original_background: bool,
}

/// The subset of annotation appearance that can be reused for a new mark.
#[derive(Clone, Serialize, Deserialize, PartialEq)]
pub(crate) struct SavedAppearance {
    color: [f64; 3],
    opacity: f64,
    width: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    underline: Option<String>,
    fill: Option<[f64; 3]>,
    fill_opacity: Option<f64>,
    radius: f64,
    squircle: bool,
    note_icon: String,
    print_icon: bool,
}

pub(super) fn preference_key(tool: Tool) -> Option<&'static str> {
    Some(match tool {
        Tool::Highlight => "highlight",
        Tool::Underline => "underline",
        Tool::Pen => "pen",
        Tool::Box => "rectangle",
        Tool::Note => "note",
        Tool::Sign => "signature",
        _ => return None,
    })
}

impl From<&Appearance> for SavedAppearance {
    fn from(appearance: &Appearance) -> Self {
        Self {
            color: appearance.style.color,
            opacity: appearance.style.opacity,
            width: appearance.style.width,
            underline: (appearance.underline != UnderlineStyle::Single)
                .then(|| appearance.underline.name().to_owned()),
            fill: appearance.style.fill,
            fill_opacity: appearance.style.fill_opacity,
            radius: appearance.corners.radius,
            squircle: appearance.corners.squircle,
            note_icon: appearance.icon.name().into(),
            print_icon: appearance.print_icon,
        }
    }
}

impl SavedAppearance {
    pub(super) fn restore(&self, tool: Tool) -> Option<Appearance> {
        let valid_channel = |value: &f64| (0. ..=1.).contains(value);
        let (min_width, max_width, _) = Property::Width.bounds(tool);
        if !self
            .color
            .iter()
            .chain(self.fill.iter().flatten())
            .all(valid_channel)
            || !(0.01..=1.).contains(&self.opacity)
            || !(min_width..=max_width).contains(&self.width)
            || !self.fill_opacity.iter().all(valid_channel)
            || !(0. ..=f64::from(f32::MAX)).contains(&self.radius)
        {
            return None;
        }
        let mut appearance = Appearance::initial(tool);
        appearance.style.color = self.color;
        appearance.style.opacity = self.opacity;
        appearance.style.width = self.width;
        if tool == Tool::Underline
            && let Some(name) = &self.underline
        {
            appearance.underline = UnderlineStyle::from_name(name).unwrap_or_default();
        }
        appearance.style.fill = self.fill;
        appearance.style.fill_opacity = self.fill_opacity;
        appearance.corners = Corners {
            radius: self.radius,
            squircle: self.squircle,
        };
        appearance.icon = NoteIcon::from_name(&self.note_icon).unwrap_or_default();
        appearance.print_icon = self.print_icon;
        Some(appearance)
    }
}

impl Appearance {
    pub(super) fn initial(tool: Tool) -> Self {
        let color = match tool {
            Tool::Highlight => [1., 0.94, 0.],
            Tool::Note => color_channels(0x171717),
            Tool::Underline => [0., 0.47, 0.84],
            _ => [0.1, 0.25, 0.8],
        };
        Self {
            style: Style {
                color,
                width: match tool {
                    Tool::Pen | Tool::Box | Tool::Sign => 2.,
                    Tool::Note => skaf_pdf_engine::DEFAULT_NOTE_STROKE_WIDTH,
                    _ => 1.,
                },
                ..Default::default()
            },
            underline: UnderlineStyle::Single,
            corners: Corners::default(),
            icon: NoteIcon::Comment,
            print_icon: false,
            original_background: false,
        }
    }

    pub(super) fn set_fill(&mut self, tool: Tool, fill: Option<[f64; 3]>) {
        if tool == Tool::Box && self.style.fill.is_some() != fill.is_some() {
            self.style.fill_opacity = fill.map(|_| 0.2);
        }
        self.style.fill = fill;
        self.original_background = false;
    }

    pub(super) fn existing(doc: &Document, annotation: &Annotation) -> Result<(Tool, Self)> {
        let (page, index) = (annotation.page, annotation.index);
        let tool = editable_tool(annotation).context("This mark cannot be formatted.")?;
        let props = doc
            .comment_props(page, index)
            .context("This mark is unavailable.")?;
        ensure!(
            props.restylable && !props.locked,
            "This mark cannot be formatted."
        );
        let mut current = Appearance::initial(tool);
        let style = &mut current.style;
        style.color = props.color.unwrap_or(style.color);
        style.opacity = props.opacity;
        if let Some(width) = props.width {
            style.width = width;
        } else if tool == Tool::Underline
            && let Some(q) = annotation.quads.first()
        {
            // Older underlines scale with text height. Show the first line's
            // weight without overriding the others until the width is edited.
            let height = (q[0] - q[4]).hypot(q[1] - q[5]);
            style.width = (f64::from(height) * 0.07).clamp(0.5, 3.);
        }
        style.fill = props.fill;
        style.fill_opacity = props.fill_opacity;
        if tool == Tool::Box {
            current.corners = Corners::read(doc, page, index);
        }
        if tool == Tool::Underline {
            current.underline = doc.underline_style(page, index);
        }
        current.icon = props.icon.unwrap_or_default();
        if tool == Tool::Note {
            current.original_background = doc.note_has_original_background(page, index);
            current.print_icon = doc.note_printable(page, index).unwrap_or(false);
        }
        Ok((tool, current))
    }

    pub(super) fn edits(&self, original: &Self, page: usize, index: usize) -> Vec<Edit> {
        let mut edits = Vec::new();
        let (a, b) = (&original.style, &self.style);
        if original.icon != self.icon {
            edits.push(Edit::SetAnnotationInfo {
                page,
                index,
                author: None,
                subject: None,
                icon: Some(self.icon),
            });
        }
        if a.color != b.color || a.opacity != b.opacity || a.width != b.width {
            edits.push(Edit::StyleAnnotation {
                page,
                index,
                color: (a.color != b.color).then_some(b.color),
                opacity: (a.opacity != b.opacity).then_some(b.opacity),
                width: (a.width != b.width).then_some(b.width),
                endings: None,
            });
        }
        if self.underline != original.underline {
            edits.push(Edit::SetUnderlineStyle {
                page,
                index,
                style: self.underline,
            });
        }
        if a.fill != b.fill || self.original_background != original.original_background {
            edits.push(Edit::FillAnnotation {
                page,
                index,
                fill: b.fill,
            });
        }
        // Changing overall opacity clears a PDF's separate interior opacity.
        if b.fill.is_some()
            && b.fill_opacity.is_some()
            && (a.fill_opacity != b.fill_opacity || a.opacity != b.opacity || a.fill != b.fill)
        {
            edits.push(Edit::PartOpacity {
                page,
                index,
                fill: b.fill_opacity,
                text: None,
            });
        }
        if self.print_icon != original.print_icon {
            edits.push(Edit::SetNotePrintable {
                page,
                index,
                printable: self.print_icon,
            });
        }
        edits
    }
}

#[derive(Clone, Copy, Hash, Eq, PartialEq)]
pub(super) enum Property {
    Color,
    Fill,
    Opacity,
    Width,
    FillOpacity,
    Radius,
}

impl Property {
    pub(super) fn number(self, appearance: &Appearance) -> Option<f64> {
        let style = &appearance.style;
        Some(match self {
            Self::Opacity => style.opacity * 100.,
            Self::FillOpacity => style.fill_opacity.unwrap_or(style.opacity) * 100.,
            Self::Width => style.width,
            Self::Radius => appearance.corners.radius,
            Self::Color | Self::Fill => return None,
        })
    }
    pub(super) fn value(self, appearance: &Appearance) -> String {
        let style = &appearance.style;
        match self {
            Self::Color => hex_value(style.color),
            Self::Fill => style.fill.map(hex_value).unwrap_or_default(),
            _ => self
                .number(appearance)
                .map(|v| ((v * 100.).round() / 100.).to_string())
                .unwrap_or_default(),
        }
    }
    pub(super) fn bounds(self, tool: Tool) -> (f64, f64, f64) {
        match self {
            Self::Width if tool == Tool::Note => (0.5, skaf_pdf_engine::MAX_NOTE_STROKE_WIDTH, 0.5),
            Self::Width => (0.5, 24., 0.5),
            Self::Radius => (0., f64::from(f32::MAX), 1.),
            Self::FillOpacity => (0., 100., 5.),
            _ => (1., 100., 5.),
        }
    }
    pub(super) fn parse(self, value: &str, appearance: &mut Appearance, tool: Tool) -> Option<()> {
        if value == self.value(appearance) {
            return Some(());
        }
        let style = &mut appearance.style;
        match self {
            Self::Color => style.color = hex_color(value)?,
            Self::Fill => style.fill = Some(hex_color(value)?),
            _ => {
                let (min, max, _) = self.bounds(tool);
                let number = value.trim().parse::<f64>().ok()?;
                if !(min..=max).contains(&number) {
                    return None;
                }
                match self {
                    Self::Width => style.width = number,
                    Self::Radius => appearance.corners.radius = number,
                    Self::FillOpacity => style.fill_opacity = Some(number / 100.),
                    _ => style.opacity = number / 100.,
                }
            }
        }
        Some(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn invalid_style_values_leave_the_previous_width_intact() {
        let mut style = Appearance::initial(Tool::Box);
        Property::Width.parse("24", &mut style, Tool::Box).unwrap();
        for text in ["24.1", "NaN", "0", ""] {
            assert!(Property::Width.parse(text, &mut style, Tool::Box).is_none());
            assert_eq!(style.style.width, 24.);
        }
        let mut saved = SavedAppearance::from(&style);
        assert_eq!(saved.restore(Tool::Box).unwrap().style.width, 24.);
        saved.color[0] = 1.01;
        assert!(saved.restore(Tool::Box).is_none());
    }

    #[test]
    fn overall_opacity_reapplies_separate_fill_opacity() {
        let mut original = Appearance::initial(Tool::Box);
        original.set_fill(Tool::Box, Some([0., 0.5, 1.]));
        assert!(original.edits(&original, 2, 3).is_empty());
        let mut changed = original.clone();
        changed.style.opacity = 0.5;
        assert!(matches!(
            changed.edits(&original, 2, 3).as_slice(),
            [
                Edit::StyleAnnotation {
                    page: 2,
                    index: 3,
                    opacity: Some(0.5),
                    color: None,
                    width: None,
                    ..
                },
                Edit::PartOpacity {
                    page: 2,
                    index: 3,
                    fill: Some(0.2),
                    text: None
                }
            ]
        ));
    }

    #[test]
    fn saved_underline_preferences_accept_older_settings() {
        let mut a = Appearance::initial(Tool::Underline);
        for style in UnderlineStyle::ALL {
            a.underline = style;
            let json = serde_json::to_value(SavedAppearance::from(&a)).unwrap();
            if style == UnderlineStyle::Single {
                assert!(json.get("underline").is_none());
            }
            let saved: SavedAppearance = serde_json::from_value(json).unwrap();
            assert_eq!(saved.restore(Tool::Underline).unwrap(), a);
        }
    }

    #[test]
    fn saved_styles_round_trip_and_invalid_values_are_rejected() {
        assert_eq!(preference_key(Tool::Box), Some("rectangle"));
        let mut a = Appearance::initial(Tool::Box);
        a.set_fill(Tool::Box, Some([0., 1., 0.]));
        assert_eq!(a.style.fill_opacity, Some(0.2));
        Property::FillOpacity
            .parse("35", &mut a, Tool::Box)
            .unwrap();
        a.set_fill(Tool::Box, Some([0., 0., 1.]));
        assert_eq!(Property::FillOpacity.value(&a), "35");
        let mut saved = SavedAppearance::from(&a);
        assert_eq!(saved.restore(Tool::Box).unwrap(), a);
        saved.color[0] = 1.01;
        assert!(saved.restore(Tool::Box).is_none());
        a.set_fill(Tool::Box, None);
        assert_eq!(a.style.fill_opacity, None);
    }
}
