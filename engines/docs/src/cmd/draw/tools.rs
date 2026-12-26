use serde::{
    Deserialize, Deserializer, Serialize,
    de::{IgnoredAny, MapAccess, SeqAccess, Visitor},
};
use serde_json::{Value, json};
use skaf_docs_model::{Rgb, freeform::InkTool};

use crate::{CmdError, CmdResult, Session, p};

pub(super) const MAX_WIDTH: f32 = 72.0;
const MIN_WIDTH: f32 = 0.25;
pub const MAX_PENS: usize = 24;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum DrawMode<Pen = InkTool> {
    #[default]
    Pointer,
    EditInk(InkAction),
    Pen(Pen),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InkAction {
    Trace,
    Remove,
}

#[derive(Serialize, Deserialize)]
#[serde(rename = "DrawMode", rename_all = "camelCase")]
enum SavedMode<Pen> {
    Select,
    Lasso,
    Eraser,
    Pen(Pen),
}

impl<Pen: Serialize> Serialize for DrawMode<Pen> {
    fn serialize<S: serde::Serializer>(&self, output: S) -> Result<S::Ok, S::Error> {
        let mode = match self {
            Self::Pointer => SavedMode::Select,
            Self::EditInk(InkAction::Trace) => SavedMode::Lasso,
            Self::EditInk(InkAction::Remove) => SavedMode::Eraser,
            Self::Pen(pen) => SavedMode::Pen(pen),
        };
        mode.serialize(output)
    }
}

impl<'de, Pen: Deserialize<'de>> Deserialize<'de> for DrawMode<Pen> {
    fn deserialize<D: Deserializer<'de>>(input: D) -> Result<Self, D::Error> {
        Ok(match SavedMode::deserialize(input)? {
            SavedMode::Select => Self::Select,
            SavedMode::Lasso => Self::Lasso,
            SavedMode::Eraser => Self::Eraser,
            SavedMode::Pen(pen) => Self::Pen(pen),
        })
    }
}

#[allow(non_upper_case_globals)]
impl<Pen> DrawMode<Pen> {
    pub const Select: Self = Self::Pointer;
    pub const Lasso: Self = Self::EditInk(InkAction::Trace);
    pub const Eraser: Self = Self::EditInk(InkAction::Remove);

    pub fn pen(self) -> Option<Pen> {
        if let Self::Pen(pen) = self { Some(pen) } else { None }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PenSettings<Color = Rgb> {
    pub color: Color,
    #[serde(rename = "width")]
    line_width: f32,
}

impl<Color> PenSettings<Color> {
    pub fn width(&self) -> f32 {
        self.line_width
    }
}

impl From<InkTool> for PenSettings {
    fn from(tool: InkTool) -> Self {
        Self { color: tool.default_color(), line_width: tool.default_width() }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CustomPen<StyleColor = Rgb> {
    pub kind: InkTool,
    style: PenSettings<StyleColor>,
}

impl<Color> std::ops::Deref for CustomPen<Color> {
    type Target = PenSettings<Color>;

    fn deref(&self) -> &Self::Target {
        &self.style
    }
}

impl<'de> Deserialize<'de> for CustomPen {
    fn deserialize<D: Deserializer<'de>>(input: D) -> Result<Self, D::Error> {
        Self::try_from(Value::deserialize(input)?).map_err(serde::de::Error::custom)
    }
}

impl Serialize for CustomPen {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeMap;
        let mut object = serializer.serialize_map(Some(3))?;
        // Keep the key order previously provided by the JSON map.
        object.serialize_entry("color", &self.color.hex())?;
        object.serialize_entry("kind", self.kind.name())?;
        let width = if self.width().is_finite() { Value::from(self.width()) } else { Value::Null };
        object.serialize_entry("width", &width)?;
        object.end()
    }
}

impl CustomPen {
    fn settings(self) -> PenSettings {
        self.style
    }
}

impl TryFrom<Value> for CustomPen {
    type Error = CmdError;

    fn try_from(input: Value) -> Result<Self, Self::Error> {
        custom_pen(&input)
    }
}

impl From<CustomPen> for Value {
    fn from(pen: CustomPen) -> Self {
        json!({"kind": pen.kind.name(), "color": pen.color.hex(), "width": pen.width()})
    }
}

pub(super) fn requested_tool(input: &Value, key: &str, fallback: InkTool) -> Result<InkTool, CmdError> {
    let Some(name) = p::str(input, key) else { return Ok(fallback) };
    InkTool::parse(name).ok_or_else(|| CmdError::Params(format!("`{key}` is pen, pencil or highlighter")))
}

pub(super) fn read_color(text: &str) -> Result<Rgb, CmdError> {
    Rgb::parse(text).ok_or_else(|| CmdError::Params("Express `color` in RRGGBB form.".into()))
}

pub(super) fn updated_style(input: &Value, prior: PenSettings) -> Result<PenSettings, CmdError> {
    let color = p::str(input, "color").map(read_color).transpose()?.unwrap_or(prior.color);
    let width = p::f32(input, "width").filter(|&width| width.is_finite()).unwrap_or(prior.width()).clamp(MIN_WIDTH, MAX_WIDTH);
    Ok(PenSettings { color, line_width: width })
}

pub fn custom_pen(input: &Value) -> Result<CustomPen, CmdError> {
    if input.as_object().is_none() {
        return Err(CmdError::Params("Describe the pen with kind, color and width.".into()));
    }
    let kind = requested_tool(input, "kind", InkTool::Pen)?;
    Ok(CustomPen { kind, style: updated_style(input, kind.into())? })
}

struct GalleryVisitor;

impl<'de> Visitor<'de> for GalleryVisitor {
    type Value = Vec<CustomPen>;

    fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("a pen gallery")
    }

    fn visit_seq<A: SeqAccess<'de>>(self, mut sequence: A) -> Result<Self::Value, A::Error> {
        let mut pens = Vec::new();
        while pens.len() < MAX_PENS {
            let Some(data) = sequence.next_element::<Value>()? else { return Ok(pens) };
            if let Ok(pen) = custom_pen(&data) {
                pens.push(pen);
            }
        }
        while sequence.next_element::<IgnoredAny>()?.is_some() {}
        Ok(pens)
    }

    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
        // Objects are unsupported galleries. Discard every value without
        // building a JSON map, then use the same empty gallery as null.
        while map.next_key::<IgnoredAny>()?.is_some() {
            map.next_value::<IgnoredAny>()?;
        }
        self.visit_unit()
    }

    fn visit_unit<E: serde::de::Error>(self) -> Result<Self::Value, E> {
        Ok(Vec::new())
    }
    fn visit_none<E: serde::de::Error>(self) -> Result<Self::Value, E> {
        self.visit_unit()
    }
    fn visit_bool<E: serde::de::Error>(self, _: bool) -> Result<Self::Value, E> {
        self.visit_unit()
    }
    fn visit_i64<E: serde::de::Error>(self, _: i64) -> Result<Self::Value, E> {
        self.visit_unit()
    }
    fn visit_u64<E: serde::de::Error>(self, _: u64) -> Result<Self::Value, E> {
        self.visit_unit()
    }
    fn visit_f64<E: serde::de::Error>(self, _: f64) -> Result<Self::Value, E> {
        self.visit_unit()
    }
    fn visit_str<E: serde::de::Error>(self, _: &str) -> Result<Self::Value, E> {
        self.visit_unit()
    }
}

pub fn lenient_pens<'de, D: Deserializer<'de>>(input: D) -> Result<Vec<CustomPen>, D::Error> {
    input.deserialize_any(GalleryVisitor)
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct DrawState {
    pub mode: DrawMode,
    pub pen: PenSettings,
    pub pencil: PenSettings,
    pub highlighter: PenSettings,
    #[serde(deserialize_with = "lenient_pens")]
    pub pens: Vec<CustomPen>,
    pub ink_to_shape: bool,
    #[serde(skip)]
    pub lasso: Option<super::LassoSelection>,
    #[serde(skip)]
    pub replay: bool,
}

impl Default for DrawState {
    fn default() -> Self {
        Self {
            mode: DrawMode::default(),
            pen: InkTool::Pen.into(),
            pencil: InkTool::Pencil.into(),
            highlighter: InkTool::Highlighter.into(),
            pens: Vec::new(),
            ink_to_shape: false,
            lasso: None,
            replay: false,
        }
    }
}

/// Keep read and write routing between the persisted tool fields in one place.
fn preset_slot(kind: InkTool) -> usize {
    match kind {
        InkTool::Pen => 0,
        InkTool::Pencil => 1,
        InkTool::Highlighter => 2,
    }
}

impl DrawState {
    pub fn settings(&self, tool: InkTool) -> PenSettings {
        [self.pen, self.pencil, self.highlighter][preset_slot(tool)]
    }

    fn choose(&mut self, pen: CustomPen) {
        let styles = [&mut self.pen, &mut self.pencil, &mut self.highlighter];
        *styles[preset_slot(pen.kind)] = pen.settings();
        self.mode = DrawMode::Pen(pen.kind);
    }
}

pub(super) fn response(editor: &Session) -> CmdResult {
    serde_json::to_value(&editor.view.draw).map_err(|e| CmdError::Failed(e.to_string()))
}

pub(super) fn select(editor: &mut Session, _: &Value) -> CmdResult {
    editor.view.draw.mode = DrawMode::Select;
    response(editor)
}

pub(super) fn eraser(editor: &mut Session, request: &Value) -> CmdResult {
    if ["page", "x", "y"].into_iter().any(|key| request.get(key).is_some()) {
        return editor.run("draw.erase", request);
    }
    editor.view.draw.mode = DrawMode::Eraser;
    response(editor)
}

pub(super) fn pick(editor: &mut Session, request: &Value, tool: InkTool) -> CmdResult {
    let prior = editor.view.draw.settings(tool);
    let style = updated_style(request, prior)?;
    // A tool command preserves an imported width until a width is supplied.
    let width = if p::f32(request, "width").is_some_and(f32::is_finite) { style.width() } else { prior.width() };
    editor.view.draw.choose(CustomPen { kind: tool, style: PenSettings { line_width: width, ..style } });
    response(editor)
}

pub(super) fn add(editor: &mut Session, request: &Value) -> CmdResult {
    let pen = custom_pen(request)?;
    let state = &mut editor.view.draw;
    let index = state.pens.len();
    if index >= MAX_PENS {
        return Err(CmdError::Failed(format!("Choose up to {MAX_PENS} pens for the pen gallery.")));
    }
    state.pens.push(pen);
    state.choose(pen);
    Ok(json!({"pen":pen,"index":index,"pens":state.pens.len()}))
}

pub(super) fn remove(editor: &mut Session, request: &Value) -> CmdResult {
    let index =
        p::u64(request, "index").and_then(|n| usize::try_from(n).ok()).ok_or_else(|| CmdError::Params("Supply a zero-based `index`.".into()))?;
    let pens = &mut editor.view.draw.pens;
    if index >= pens.len() {
        return Err(CmdError::Params(format!("no pen {index}")));
    }
    let removed = pens.remove(index);
    Ok(json!({"removed":removed,"pens":pens.len()}))
}
