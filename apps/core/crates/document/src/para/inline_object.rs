use super::float::{Float, Wrap, cap_alt};
use super::inline_kinds::{NoteKind, PTabAlign, PTabBase, RubyAlign, ShapeKind};
use super::{CharProps, Deserialize, Serialize};

/// Data carried at one placeholder in the paragraph text.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum InlineObject {
    /// A raster or vector image with an optional attached Office object.
    Image {
        media: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        ole: Option<std::sync::Arc<crate::graphic::Embedded>>,
        #[serde(default)]
        float: Float,
        w: f32,
        h: f32,
        #[serde(default, skip_serializing_if = "crate::picfx::PicFx::is_identity")]
        fx: crate::picfx::PicFx,
        #[serde(default)]
        crop: [f32; 4],
        #[serde(default)]
        alt: String,
    },
    /// An editable chart or diagram.
    Graphic {
        graphic: std::sync::Arc<crate::graphic::Graphic>,
        #[serde(default)]
        float: Float,
        w: f32,
        h: f32,
        #[serde(default)]
        alt: String,
    },
    /// An anchored shape, sometimes with its own text story.
    Shape {
        kind: ShapeKind,
        #[serde(default)]
        story: Option<u32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        freeform: Option<std::sync::Arc<crate::freeform::Freeform>>,
        #[serde(default, skip_serializing_if = "crate::connector::ShapeExtra::is_empty")]
        extra: crate::connector::ShapeExtra,
        #[serde(default)]
        float: Float,
        w: f32,
        h: f32,
        fill: Option<crate::fill::Fill>,
        #[serde(default, skip_serializing_if = "crate::effects::ShapeEffects::is_empty")]
        effects: crate::effects::ShapeEffects,
        stroke: Option<crate::props::Rgb>,
        #[serde(default)]
        stroke_width: f32,
    },
    /// Drawings that share a local coordinate system and an anchor.
    Group {
        children: Vec<GroupChild>,
        ch_w: f32,
        ch_h: f32,
        #[serde(default)]
        float: Float,
        w: f32,
        h: f32,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        canvas: Option<CanvasStyle>,
    },
    /// An inline field and its stored preview value.
    Field {
        instr: String,
        #[serde(default)]
        result: String,
        #[serde(default, skip_serializing_if = "String::is_empty")]
        form: String,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        code: bool,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        dirty: bool,
        #[serde(default)]
        locked: bool,
    },
    /// Open a field whose result lives in the following runs.
    FieldStart {
        instr: String,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        dirty: bool,
        #[serde(default)]
        locked: bool,
        #[cfg(feature = "reader-schema")]
        #[serde(default, skip_serializing_if = "String::is_empty")]
        form: String,
    },
    /// Stop collecting result runs for the closest unmatched [`Self::FieldStart`].
    FieldEnd,
    /// Open a content control around the following runs.
    ControlStart { control: Box<crate::control::ContentControl> },
    /// Close the latest active [`Self::ControlStart`] in the story.
    ControlEnd,
    /// Refer to a note story by its part ID.
    NoteRef {
        id: u32,
        kind: NoteKind,
        #[serde(default)]
        custom: String,
    },
    /// Beginning of a named selection in a story.
    BookmarkStart { name: String },
    /// Closing boundary of the bookmark with this name.
    BookmarkEnd { name: String },
    /// Opening boundary of the range annotated by this comment.
    CommentStart { id: u32 },
    /// Closing boundary of the annotated range.
    CommentEnd { id: u32 },
    /// Start an editable region assigned to a user or group.
    PermStart {
        id: u32,
        #[serde(default, skip_serializing_if = "String::is_empty")]
        editor: String,
        #[serde(default, skip_serializing_if = "String::is_empty")]
        group: String,
    },
    /// Close the editable region with this ID.
    PermEnd { id: u32 },
    /// A math tree with its linear text fallback.
    Equation {
        linear: String,
        #[serde(default, skip_serializing_if = "crate::math::Math::is_empty")]
        math: crate::math::Math,
        #[serde(default)]
        display: bool,
    },
    /// Phonetic text displayed over the base text.
    Ruby {
        base: String,
        ruby: String,
        #[serde(default, skip_serializing_if = "String::is_empty")]
        lang: String,
        #[serde(default)]
        align: RubyAlign,
        #[serde(default, skip_serializing_if = "CharProps::is_empty")]
        props: Box<CharProps>,
        #[serde(default)]
        base_size: f32,
        size: f32,
        raise: f32,
    },
    /// Align the following text to an inset or margin.
    PositionalTab {
        #[serde(default)]
        relative_to: PTabBase,
        #[serde(default)]
        leader: crate::props::TabLeader,
        #[serde(default)]
        align: PTabAlign,
    },
    /// A preserved source record with an optional text representation.
    Opaque {
        format: String,
        #[serde(default)]
        text: String,
        xml: String,
    },
}

/// One drawing in the local coordinate space of its group.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GroupChild {
    pub obj: InlineObject,
    pub x: f32,
    pub y: f32,
    #[cfg(feature = "reader-schema")]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub link: Option<String>,
}

/// Rendering limit on displayed members of one drawing group.
pub const MAX_GROUP_CHILDREN: usize = 1000;

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct CanvasStyle {
    pub stroke_width: f32,
    pub stroke: Option<crate::props::Rgb>,
    pub fill: Option<crate::fill::Fill>,
}

impl InlineObject {
    pub fn is_drawing(&self) -> bool {
        self.frame().is_some()
    }

    pub fn frame(&self) -> Option<(f32, f32, &Float)> {
        let (width, height, placement) = match self {
            Self::Group { h, w, float, .. }
            | Self::Shape { h, w, float, .. }
            | Self::Graphic { h, w, float, .. }
            | Self::Image { h, w, float, .. } => (w, h, float),
            _ => return None,
        };
        Some((*width, *height, placement))
    }

    pub fn float_mut(&mut self) -> Option<&mut Float> {
        match self {
            Self::Group { float: anchor, .. }
            | Self::Shape { float: anchor, .. }
            | Self::Image { float: anchor, .. }
            | Self::Graphic { float: anchor, .. } => Some(anchor),
            _ => None,
        }
    }

    pub fn set_size(&mut self, width: f32, height: f32) {
        let dimensions = match self {
            Self::Group { w, h, ch_w, ch_h, canvas, float, .. } => {
                if canvas.is_some() {
                    (*ch_w, *ch_h) = (width, height);
                }
                (w, h, float)
            }
            Self::Image { w, h, float, .. } | Self::Shape { w, h, float, .. } | Self::Graphic { w, h, float, .. } => (w, h, float),
            _ => return,
        };
        let (old_w, old_h, placement) = dimensions;
        if *old_w != width {
            placement.rel_w = None;
        }
        if *old_h != height {
            placement.rel_h = None;
        }
        (*old_w, *old_h) = (width, height);
    }

    pub fn canvas_style(&self) -> Option<&CanvasStyle> {
        if let Self::Group { canvas, .. } = self { canvas.as_ref() } else { None }
    }

    pub fn is_canvas(&self) -> bool {
        self.canvas_style().is_some()
    }

    pub fn text_box(&self) -> Option<u32> {
        if let Self::Shape { story, .. } = self { *story } else { None }
    }

    pub fn text_boxes(&self) -> Vec<u32> {
        let mut slots = Vec::new();
        let mut stack = Vec::new();
        let mut next = Some(self);
        while let Some(object) = next.take() {
            match object {
                Self::Shape { story: Some(id), .. } => slots.push(*id),
                Self::Group { children, .. } if !children.is_empty() => stack.push(children.iter()),
                _ => {}
            }
            while let Some(children) = stack.last_mut() {
                if let Some(child) = children.next() {
                    next = Some(&child.obj);
                    break;
                }
                stack.pop();
            }
        }
        slots
    }

    pub fn text_box_slots(&mut self) -> Vec<&mut Option<u32>> {
        let mut slots = Vec::new();
        let mut stack = Vec::new();
        let mut next = Some(self);
        while let Some(object) = next.take() {
            match object {
                Self::Shape { story, .. } => slots.push(story),
                Self::Group { children, .. } if !children.is_empty() => stack.push(children.iter_mut()),
                _ => {}
            }
            while let Some(children) = stack.last_mut() {
                if let Some(child) = children.next() {
                    next = Some(&mut child.obj);
                    break;
                }
                stack.pop();
            }
        }
        slots
    }

    /// Iterate the drawable non-group members in paint order without collecting them.
    /// Each item carries the original member index, its placed rectangle, and its object.
    pub fn members(&self, frame: [f32; 4]) -> impl Iterator<Item = (usize, [f32; 4], &Self)> + '_ {
        let [x, y, width, height] = frame;
        let children = match self {
            Self::Group { children, .. } => children.as_slice(),
            _ => &[],
        };
        let (sx, sy) = self.group_scale(width, height);
        children.iter().take(MAX_GROUP_CHILDREN).enumerate().filter_map(move |(index, child)| {
            if matches!(child.obj, Self::Group { .. }) {
                return None;
            }
            let (w, h, _) = child.obj.frame()?;
            let extent = |value, scale: f32| (finite_or_zero(value) * scale).clamp(0., super::MAX_SHARE_LEN);
            let offset = |parent, relative, scale| finite_or_zero(parent + finite_or_zero(relative) * scale);
            let rect = [offset(x, child.x, sx), offset(y, child.y, sy), extent(w, sx), extent(h, sy)];
            Some((index, rect, &child.obj))
        })
    }

    pub fn group_rects(&self, x: f32, y: f32, w: f32, h: f32) -> Vec<([f32; 4], &Self)> {
        self.members([x, y, w, h]).map(|(_, rect, object)| (rect, object)).collect()
    }

    pub fn member_rects(&self, x: f32, y: f32, w: f32, h: f32) -> Vec<(usize, [f32; 4])> {
        self.members([x, y, w, h]).map(|(index, rect, _)| (index, rect)).collect()
    }

    pub fn group_scale(&self, w: f32, h: f32) -> (f32, f32) {
        let Self::Group { ch_w, ch_h, .. } = self else { return (1., 1.) };
        let ratio = |into, from: f32| {
            if from.is_finite() && from > 0. { finite_or_zero(finite_or_zero(into) / from) } else { 1. }
        };
        (ratio(w, *ch_w), ratio(h, *ch_h))
    }

    pub fn legacy_form(&self) -> Option<crate::legacy_form::LegacyForm> {
        let Self::Field { form, .. } = self else { return None };
        (!form.is_empty()).then(|| crate::legacy_form::LegacyForm::parse(form)).flatten()
    }

    /// Inspect the form without copying a label that can borrow the XML.
    pub fn legacy_form_view(&self) -> Option<crate::legacy_form::FormView<'_>> {
        let Self::Field { form, .. } = self else { return None };
        crate::legacy_form::LegacyForm::parse_view(form)
    }

    pub fn is_marker(&self) -> bool {
        matches!(
            self,
            Self::FieldEnd
                | Self::FieldStart { .. }
                | Self::ControlEnd
                | Self::ControlStart { .. }
                | Self::CommentEnd { .. }
                | Self::CommentStart { .. }
                | Self::BookmarkEnd { .. }
                | Self::BookmarkStart { .. }
                | Self::PermEnd { .. }
                | Self::PermStart { .. }
        )
    }

    fn own_alt_text(&self) -> Option<&String> {
        match self {
            Self::Image { alt, .. } | Self::Graphic { alt, .. } => Some(alt),
            _ => self.drawing_alt().map(|alt| &alt.text),
        }
    }

    pub fn alt_text(&self) -> &str {
        self.own_alt_text().map_or("", String::as_str)
    }

    pub fn set_alt_text(&mut self, input: &str) -> bool {
        let text = match self {
            Self::Image { alt, .. } | Self::Graphic { alt, .. } => Some(alt),
            _ => self.float_mut().map(|placement| &mut placement.alt.text),
        };
        if let Some(text) = text {
            *text = cap_alt(input);
            true
        } else {
            false
        }
    }

    pub fn is_decorative(&self) -> bool {
        matches!(self.drawing_alt(), Some(alt) if alt.decorative)
    }

    fn drawing_alt(&self) -> Option<&super::AltText> {
        match self {
            Self::Group { float, .. } | Self::Shape { float, .. } | Self::Graphic { float, .. } | Self::Image { float, .. } => Some(&float.alt),
            _ => None,
        }
    }

    pub fn is_floating(&self) -> bool {
        self.frame().is_some_and(|(_, _, location)| !matches!(location.wrap, Wrap::Inline))
    }

    pub fn ink(&self) -> Option<&crate::freeform::Freeform> {
        if let Self::Shape { freeform, .. } = self { freeform.as_deref().filter(|path| path.is_ink()) } else { None }
    }

    pub fn note_separator(continuation: bool) -> Self {
        Self::Opaque { format: String::from("docx"), xml: String::from(NOTE_DIVIDERS[usize::from(continuation)]), text: String::new() }
    }

    pub fn as_note_separator(&self) -> Option<bool> {
        let Self::Opaque { format, xml, .. } = self else { return None };
        if format != "docx" {
            return None;
        }
        NOTE_DIVIDERS.iter().position(|&markup| markup == xml).map(|index| index != 0)
    }

    pub fn plain_text(&self) -> &str {
        match self {
            Self::Field { result: text, .. } | Self::Equation { linear: text, .. } | Self::Ruby { base: text, .. } | Self::Opaque { text, .. } => {
                text
            }
            Self::PositionalTab { .. } => "\t",
            _ => "",
        }
    }
}

const NOTE_DIVIDERS: [&str; 2] = [SHORT_DIVIDER, LONG_DIVIDER];
const SHORT_DIVIDER: &str = "<w:r><w:separator/></w:r>";
const LONG_DIVIDER: &str = "<w:r><w:continuationSeparator/></w:r>";

fn finite_or_zero(value: f32) -> f32 {
    if value.is_finite() { value } else { 0. }
}
