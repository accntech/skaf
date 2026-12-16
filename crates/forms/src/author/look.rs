use super::{Dict, Document, Field, FieldKind, FormError, ObjRef, Object, PdfString, Stream, Widget, appearance, fields, invalid, rgb};

/// The Appearance tab: borders, colours and text.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Look {
    pub border: Option<[f64; 3]>,
    pub fill: Option<[f64; 3]>,
    /// Line thickness in points (Acrobat: thin 1, medium 2, thick 3).
    pub width: f64,
    pub style: BorderStyle,
    pub text: [f64; 3],
    pub font: FieldFont,
}

/// A partial Appearance-tab edit. Outer `None` keeps a property; `Some(None)` removes a
/// border or fill colour. The patch is applied to each widget's own dictionaries.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct LookPatch {
    pub border: Option<Option<[f64; 3]>>,
    pub fill: Option<Option<[f64; 3]>>,
    pub width: Option<f64>,
    pub style: Option<BorderStyle>,
    pub text: Option<[f64; 3]>,
    pub font: Option<FieldFont>,
}

impl LookPatch {
    pub(super) fn validate(&self) -> Result<(), FormError> {
        let components = [self.border.flatten(), self.fill.flatten(), self.text].into_iter().flatten().flatten();
        if components.into_iter().any(|value| !(0.0..=1.0).contains(&value)) {
            return invalid("appearance colours must be finite RGB values between 0 and 1");
        }
        if self.width.is_some_and(|value| !(0.0..=12.0).contains(&value)) {
            return invalid("border width must be between 0 and 12 points");
        }
        Ok(())
    }
}

/// Rewrite only the selected operators in place: the last `Tf` (font and size) and the last
/// fill colour (`g`, `rg` or `k`), appending one when the string has none. Everything else (a
/// custom font resource, colour space or other graphics state) is kept, and repeated edits don't
/// grow the string.
pub(super) fn patch_da(da: &str, size: Option<f64>, patch: &LookPatch) -> String {
    if patch.font.is_none() && size.is_none() && patch.text.is_none() {
        return da.to_string();
    }
    let mut tokens: Vec<std::borrow::Cow<'_, str>> = da.split_whitespace().map(std::borrow::Cow::Borrowed).collect();
    if patch.font.is_some() || size.is_some() {
        let current = appearance::parse_da(da);
        let font = patch.font.map_or(current.font.as_str(), |font| font.resource());
        let name = format!("/{font}");
        let size = appearance::fmt(size.unwrap_or(current.size).clamp(0.0, 300.0));
        let index = tokens.iter().enumerate().rfind(|&(index, token)| token == "Tf" && index >= 2).map(|(index, _)| index);
        let operands = [std::borrow::Cow::Owned(name), std::borrow::Cow::Owned(size)];
        if let Some(index) = index {
            tokens.splice(index - 2..index, operands);
        } else {
            tokens.extend(operands);
            tokens.push(std::borrow::Cow::Borrowed("Tf"));
        }
    }
    if let Some(color) = patch.text {
        let insertion = tokens.iter().enumerate().rev().find_map(|(index, token)| {
            let count = match token.as_ref() {
                "g" => 1,
                "rg" => 3,
                "k" => 4,
                _ => return None,
            };
            let start = index.checked_sub(count)?;
            tokens[start..index].iter().all(|value| value.parse::<f64>().is_ok()).then_some(start..index + 1)
        });
        let replacements = color.map(|value| std::borrow::Cow::Owned(appearance::fmt(value))).into_iter().chain([std::borrow::Cow::Borrowed("rg")]);
        if let Some(range) = insertion {
            tokens.splice(range, replacements);
        } else {
            tokens.extend(replacements);
        }
    }
    tokens.join(" ")
}

pub(super) fn patch_widget_look(doc: &mut Document, w: &Widget, patch: &LookPatch) -> Result<(), FormError> {
    let colors = [(b"BC".as_slice(), patch.border), (b"BG".as_slice(), patch.fill)];
    let update_colors = colors.iter().any(|(_, color)| color.is_some());
    let update_border = patch.width.is_some() || patch.style.is_some();
    if !(update_colors || update_border) {
        return Ok(());
    }

    let widget = doc.get(w.obj);
    let dict = widget.as_dict().ok_or_else(|| FormError::Invalid("the widget is not a dictionary".into()))?;
    if update_colors {
        edit_widget_look(doc, w.obj, dict.get(b"MK"), b"MK", |mk| {
            for (key, color) in colors.into_iter().filter_map(|(key, color)| color.map(|color| (key, color))) {
                if let Some(color) = color {
                    mk.set(key.to_vec(), rgb(color));
                } else {
                    mk.remove(key);
                }
            }
        })?;
    }
    if update_border {
        edit_widget_look(doc, w.obj, dict.get(b"BS"), b"BS", |bs| {
            for (key, value) in [(b"W", patch.width.map(Object::Real)), (b"S", patch.style.map(|style| Object::name(style.code())))] {
                if let Some(value) = value {
                    bs.set(key.to_vec(), value);
                }
            }
            if patch.style == Some(BorderStyle::Dashed) && !bs.contains(b"D") {
                bs.set(b"D".to_vec(), Object::Array(vec![Object::Int(3)]));
            }
        })?;
    }
    Ok(())
}

fn edit_widget_look(doc: &mut Document, widget: ObjRef, current: Option<&Object>, key: &[u8], edit: impl FnOnce(&mut Dict)) -> Result<(), FormError> {
    let resolved = current.filter(|value| value.as_ref().is_some()).map(|value| doc.resolve(value));
    let mut properties = resolved.as_deref().or(current).and_then(Object::as_dict).cloned().unwrap_or_default();
    edit(&mut properties);
    let value = Object::Dict(properties);
    if let Some(indirect) = current.and_then(Object::as_ref) {
        doc.set(indirect, value);
    } else {
        doc.update_dict(widget, |dict| dict.set(key.to_vec(), value))?;
    }
    Ok(())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BorderStyle {
    Solid,
    Dashed,
    Beveled,
    Inset,
    Underline,
}

impl BorderStyle {
    pub const ALL: [BorderStyle; 5] = [BorderStyle::Solid, BorderStyle::Dashed, BorderStyle::Beveled, BorderStyle::Inset, BorderStyle::Underline];

    const LABELS: [(&'static str, &'static str); 5] = [("S", "Solid"), ("D", "Dashed"), ("B", "Beveled"), ("I", "Inset"), ("U", "Underline")];

    pub(super) fn code(self) -> &'static str {
        Self::LABELS[self as usize].0
    }

    pub fn label(self) -> &'static str {
        Self::LABELS[self as usize].1
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FieldFont {
    Helvetica,
    Times,
    Courier,
}

impl FieldFont {
    pub const ALL: [FieldFont; 3] = [FieldFont::Helvetica, FieldFont::Times, FieldFont::Courier];

    const LABELS: [(&'static str, &'static str); 3] = [("Helv", "Helvetica"), ("TiRo", "Times Roman"), ("Cour", "Courier")];

    fn resource(self) -> &'static str {
        Self::LABELS[self as usize].0
    }

    pub fn label(self) -> &'static str {
        Self::LABELS[self as usize].1
    }
}

/// The mark a check box or radio button shows when on (Field Properties ▸ Options ▸ style).
/// Stored as `/MK /CA`, the ZapfDingbats character Acrobat uses for it; Baya PDF draws the
/// mark as paths, so no symbol font is needed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CheckStyle {
    Check,
    Circle,
    Cross,
    Diamond,
    Square,
    Star,
}

impl CheckStyle {
    pub const ALL: [CheckStyle; 6] =
        [CheckStyle::Check, CheckStyle::Circle, CheckStyle::Cross, CheckStyle::Diamond, CheckStyle::Square, CheckStyle::Star];

    const LABELS: [(&'static str, &'static str); 6] =
        [("4", "Check"), ("l", "Circle"), ("8", "Cross"), ("u", "Diamond"), ("n", "Square"), ("H", "Star")];

    pub(super) fn code(self) -> &'static str {
        Self::LABELS[self as usize].0
    }

    pub fn label(self) -> &'static str {
        Self::LABELS[self as usize].1
    }

    /// A widget's style: its `/MK /CA`, else a check for check boxes and a circle for radios.
    pub(crate) fn of_widget(doc: &Document, widget: &Dict, kind: FieldKind) -> Self {
        let caption = (|| {
            let mk = doc.resolve(widget.get(b"MK")?);
            let caption = doc.resolve(mk.as_dict()?.get(b"CA")?);
            Some(caption.as_string()?.to_text())
        })();
        if let Some(caption) = caption
            && let Some(style) = CheckStyle::ALL.into_iter().find(|style| style.code() == caption)
        {
            return style;
        }
        if kind == FieldKind::Radio { CheckStyle::Circle } else { CheckStyle::Check }
    }
}

/// A check box's or radio button's style (from its first widget).
pub fn check_style(doc: &Document, field: &Field) -> CheckStyle {
    let first = field.widgets.first().map(|widget| doc.get(widget.obj));
    let empty = Dict::new();
    CheckStyle::of_widget(doc, first.as_deref().and_then(Object::as_dict).unwrap_or(&empty), field.kind)
}

fn rgb_of(doc: &Document, raw: Option<&Object>) -> Option<[f64; 3]> {
    let object = doc.resolve(raw?);
    rgb_channels(object.as_array()?.iter().filter_map(Object::as_f64))
}

fn rgb_channels(mut channels: impl Iterator<Item = f64>) -> Option<[f64; 3]> {
    match [channels.next(), channels.next(), channels.next(), channels.next(), channels.next()] {
        [Some(gray), None, None, None, None] => Some([gray; 3]),
        [Some(r), Some(g), Some(b), None, None] => Some([r, g, b]),
        [Some(c), Some(m), Some(y), Some(k), None] => Some([c, m, y].map(|value| (1.0 - value) * (1.0 - k))),
        _ => None,
    }
}

/// A field's current look (from its first widget and its default appearance).
pub fn look(doc: &Document, f: &Field) -> Look {
    let widget = f.widgets.first().map(|widget| doc.get(widget.obj));
    let entries = widget.as_deref().and_then(Object::as_dict);
    let lookup = |key| entries.and_then(|entries| entries.get(key)).map(|value| doc.resolve(value));
    let colors = lookup(b"MK");
    let colors = colors.as_deref().and_then(Object::as_dict);
    let border = lookup(b"BS");
    let border = border.as_deref().and_then(Object::as_dict);
    let local = lookup(b"DA").and_then(|value| value.as_string().map(PdfString::to_text));
    let da = appearance::parse_da(local.as_deref().unwrap_or(&f.da));
    let border_color = |key| rgb_of(doc, colors.and_then(|colors| colors.get(key)));
    Look {
        border: border_color(b"BC"),
        fill: border_color(b"BG"),
        width: border.and_then(|border| border.get(b"W")).and_then(|width| doc.resolve(width).as_f64()).unwrap_or(1.0),
        style: border
            .and_then(|border| border.name(b"S"))
            .and_then(|code| BorderStyle::ALL.into_iter().find(|style| style.code().as_bytes() == code))
            .unwrap_or(BorderStyle::Solid),
        text: rgb_channels(da.color.split_whitespace().filter_map(|token| token.parse().ok())).unwrap_or([0.0; 3]),
        font: match da.font.as_str() {
            "TiRo" | "Times-Roman" => FieldFont::Times,
            "Cour" | "Courier" => FieldFont::Courier,
            _ => FieldFont::Helvetica,
        },
    }
}

/// A `/DA` string with the given font, size and colour.
pub(super) fn da_string(font: FieldFont, size: f64, c: [f64; 3]) -> String {
    let f = crate::appearance::fmt;
    format!("/{} {} Tf {} {} {} rg", font.resource(), f(size.clamp(0.0, 100.0)), f(c[0]), f(c[1]), f(c[2]))
}

/// Regenerate every widget appearance of a field from its current value and settings. A value or
/// button caption its font can't hold is drawn with `?` for those characters, the widget is marked
/// (`baya_pdf_fonts::UNDRAWN_MARK`) and other viewers are asked to redraw the form (see
/// `ask_viewers_to_redraw`), as when a value is set.
pub fn redraw_field(doc: &mut Document, name: &str) -> Result<(), FormError> {
    redraw_widgets(doc, name, None)
}

/// `redraw_field` for the widget at index `only` alone (so a caption-only edit leaves the field's
/// other widgets' appearances as they are), or for every widget when `only` is `None`. Fails with
/// `FormError::NoSuchField` when no field is named `name`.
pub(super) fn redraw_widgets(doc: &mut Document, name: &str, only: Option<usize>) -> Result<(), FormError> {
    redraw_widgets_target(doc, name, None, only)
}

pub(crate) fn redraw_field_object(doc: &mut Document, name: &str, object: ObjRef) -> Result<(), FormError> {
    redraw_widgets_target(doc, name, Some(object), None)
}

pub(super) fn redraw_widgets_target(doc: &mut Document, name: &str, target: Option<ObjRef>, only: Option<usize>) -> Result<(), FormError> {
    for field in fields(doc) {
        if field.name == name && target.is_none_or(|reference| reference == field.obj) {
            return redraw_widgets_of(doc, &field, only);
        }
    }
    Err(FormError::NoSuchField(name.into()))
}

/// [`redraw_field`] for each field [`fields`] lists that `keep` accepts. The form's fields are
/// read once: drawing a field changes only its own widgets' appearances, so the list stays true
/// for the rest. Looking each one up by name instead reads the whole form again for every field,
/// which grows with the square of the field count (a laid out XFA form with a thousand rows holds
/// thousands of fields). A failure names the field it stopped at.
pub fn redraw_fields(doc: &mut Document, mut keep: impl FnMut(&Document, &Field) -> bool) -> Result<(), FormError> {
    fields(doc).into_iter().try_for_each(|field| {
        if !keep(doc, &field) {
            return Ok(());
        }
        redraw_widgets_of(doc, &field, None).map_err(|error| FormError::Invalid(format!("{}: {error}", field.name)))
    })
}

/// [`redraw_widgets`] for the field `f`, as `fields(doc)` read it.
pub(super) fn redraw_widgets_of(doc: &mut Document, field: &Field, only: Option<usize>) -> Result<(), FormError> {
    let widgets = match only {
        Some(index) => field.widgets.get(index).map_or(&[][..], std::slice::from_ref),
        None => field.widgets.as_slice(),
    };
    let mut missing_any = false;
    for widget in widgets {
        let (appearance, missing) = match field.kind {
            FieldKind::Radio | FieldKind::CheckBox => {
                let name = widget.on_state.as_deref().unwrap_or("Yes");
                (appearance::check_box_states(doc, widget, field.kind, name, &field.da), None)
            }
            kind => {
                let (stream, missing) = match kind {
                    FieldKind::PushButton => button_appearance(doc, widget, &field.da),
                    FieldKind::Signature => (empty_box(doc, widget), None),
                    _ => {
                        let (mut stream, missing) = appearance::field_appearance_drawn(doc, field, widget, &field.value, true);
                        baya_pdf_fonts::shaped_text::store_streams(doc, &mut stream.dict);
                        (stream, missing)
                    }
                };
                let mut normal = Dict::new();
                normal.set(b"N".to_vec(), Object::Ref(doc.add(Object::Stream(stream))));
                (normal, missing)
            }
        };
        let updated = crate::merged_appearance(doc, widget.obj, &appearance);
        doc.update_dict(widget.obj, |dict| {
            dict.set(b"AP".to_vec(), Object::Dict(updated));
            baya_pdf_fonts::set_undrawn_mark(dict, missing);
        })?;
        missing_any |= missing.is_some();
    }
    if missing_any {
        crate::ask_viewers_to_redraw(doc)?;
    }
    Ok(())
}

fn frame_only(doc: &Document, w: &Widget) -> (String, crate::appearance::Placement) {
    use std::fmt::Write;

    let widget = doc.get(w.obj);
    let empty = Dict::new();
    let properties = widget.as_dict().unwrap_or(&empty);
    let place = appearance::widget_placement(doc, properties, w);
    let mut drawing = String::new();
    if let Some(colors) = properties.get(b"MK").and_then(Object::as_dict) {
        let (width, height) = (place.layout_w, place.layout_h);
        for (key, op) in [(b"BG", "rg"), (b"BC", "RG")] {
            let Some(value) = colors.get(key).and_then(Object::as_array) else { continue };
            let mut components = value.iter().filter_map(Object::as_f64);
            if let [Some(red), Some(green), Some(blue), None] = [components.next(), components.next(), components.next(), components.next()] {
                let [red, green, blue] = [red, green, blue].map(appearance::fmt);
                let _ = write!(drawing, "{red} {green} {blue} {op} ");
                if key == b"BG" {
                    let _ = writeln!(drawing, "0 0 {width:.3} {height:.3} re f");
                } else {
                    let _ = writeln!(drawing, "1 w 0.5 0.5 {:.3} {:.3} re S", width - 1.0, height - 1.0);
                }
            }
        }
    }
    (drawing, place)
}

fn form_stream(place: appearance::Placement, content: Vec<u8>, resources: Dict) -> Stream {
    Stream::flate(appearance::form_xobject(place, Some(resources)), &content)
}

/// A push button: background, border, its icon (`/MK /I`, scaled to fit and centred) and its
/// centred caption (unless the layout is icon only, `/TP 1`). The caption uses the font, size and
/// color its `/DA` asks for (the widget's, else `field_da`, the field's own or inherited one).
/// Also returns the first caption character the font can't draw (drawn as `?`), for the caller to
/// mark and report.
pub(crate) fn button_appearance(doc: &Document, w: &Widget, field_da: &str) -> (Stream, Option<char>) {
    let (mut operators, place) = frame_only(doc, w);
    let widget = doc.get(w.obj);
    let mk = widget.as_dict().and_then(|dict| dict.get(b"MK")).map(|raw| doc.resolve(raw));
    let mk = mk.as_deref().and_then(Object::as_dict);
    let icon = mk.and_then(|mk| place_icon(doc, mk, place, &mut operators));
    let mut content = operators.into_bytes();
    let mut fonts = Dict::new();
    let mut missing = None;
    if let Some(mk) = mk.filter(|mk| mk.get(b"TP").and_then(|tp| doc.resolve(tp).as_int()) != Some(1))
        && let Some(caption) = mk.get(b"CA").and_then(|ca| doc.resolve(ca).as_string().map(PdfString::to_text)).filter(|text| !text.is_empty())
    {
        let da = widget.as_dict().and_then(|dict| dict.get(b"DA")).and_then(|raw| doc.resolve(raw).as_string().map(PdfString::to_text));
        let guess = ((place.layout_h - 4.0) * 0.6).clamp(4.0, 14.0);
        let (draw, key, font, glyph) =
            appearance::button_caption(doc, da.as_deref().unwrap_or(field_da), &caption, place.layout_w, place.layout_h, guess);
        content.extend(draw);
        fonts.set(key.into_bytes(), font);
        missing = glyph;
    }

    let mut resources = Dict::new();
    resources.set(b"Font".to_vec(), Object::Dict(fonts));
    if let Some(icon) = icon {
        let mut xobjects = Dict::new();
        xobjects.set(b"Icon".to_vec(), Object::Ref(icon));
        resources.set(b"XObject".to_vec(), Object::Dict(xobjects));
    }
    (form_stream(place, content, resources), missing)
}

fn place_icon(doc: &Document, mk: &Dict, place: appearance::Placement, draw: &mut String) -> Option<ObjRef> {
    let icon = mk.get(b"I")?.as_ref()?;
    let object = doc.get(icon);
    let Object::Stream(stream) = object.as_ref() else { return None };
    let mut box_values = stream.dict.get(b"BBox")?.as_array()?.iter().filter_map(Object::as_f64);
    let [x0, y0, x1, y1] = [box_values.next()?, box_values.next()?, box_values.next()?, box_values.next()?];
    if box_values.next().is_some()
        || x1.partial_cmp(&x0) != Some(std::cmp::Ordering::Greater)
        || y1.partial_cmp(&y0) != Some(std::cmp::Ordering::Greater)
    {
        return None;
    }
    let fit = mk.get(b"IF").map(|raw| doc.resolve(raw));
    let full_bounds = fit
        .as_deref()
        .and_then(Object::as_dict)
        .and_then(|dict| dict.get(b"FB"))
        .is_some_and(|raw| matches!(doc.resolve(raw).as_ref(), Object::Bool(true)));
    let margin = if full_bounds { 0.0 } else { 2.0 };
    let width = x1 - x0;
    let height = y1 - y0;
    let scale = ((place.layout_w - margin) / width).min((place.layout_h - margin) / height).max(0.0);
    let x = (place.layout_w - width * scale) / 2.0 - x0 * scale;
    let y = (place.layout_h - height * scale) / 2.0 - y0 * scale;
    use std::fmt::Write;
    let _ = writeln!(draw, "q {scale:.6} 0 0 {scale:.6} {x:.3} {y:.3} cm /Icon Do Q");
    Some(icon)
}

/// Give a push button (an image field) the picture `image` (an image XObject of `px` pixels):
/// it becomes the button's icon (`/MK /I`) and its appearance.
pub fn set_button_icon(doc: &mut Document, name: &str, image: ObjRef, px: (u32, u32)) -> Result<(), FormError> {
    set_button_icon_target(doc, name, None, image, px)
}

/// Give the exact field its image without changing another field with the same name.
pub fn set_button_icon_target(doc: &mut Document, name: &str, object: Option<ObjRef>, image: ObjRef, px: (u32, u32)) -> Result<(), FormError> {
    let field = fields(doc)
        .into_iter()
        .find(|field| field.name == name && object.is_none_or(|reference| field.obj == reference))
        .ok_or_else(|| FormError::NoSuchField(name.into()))?;
    if field.kind != FieldKind::PushButton {
        return invalid(format!("{name} is not a button or image field"));
    }
    let (width, height) = (f64::from(px.0.max(1)), f64::from(px.1.max(1)));
    let mut images = Dict::new();
    images.set(b"Im0".to_vec(), Object::Ref(image));
    let mut resources = Dict::new();
    resources.set(b"XObject".to_vec(), Object::Dict(images));
    let painting = format!("q {width} 0 0 {height} 0 0 cm /Im0 Do Q");
    let icon_stream = form_stream(appearance::placement(0, width, height), painting.into_bytes(), resources);
    let icon = doc.add(Object::Stream(icon_stream));

    for widget in field.widgets {
        let object = doc.get(widget.obj);
        let original = object.as_dict().and_then(|dict| dict.get(b"MK"));
        let resolved = original.filter(|raw| raw.as_ref().is_some()).map(|raw| doc.resolve(raw));
        let mut looks = resolved.as_deref().or(original).and_then(Object::as_dict).cloned().unwrap_or_default();
        looks.set(b"I".to_vec(), Object::Ref(icon));
        if !looks.contains(b"TP") {
            looks.set(b"TP".to_vec(), Object::Int(1));
        }
        doc.update_dict(widget.obj, |dict| dict.set(b"MK".to_vec(), Object::Dict(looks)))?;
    }
    redraw_field_object(doc, name, field.obj)
}

fn empty_box(doc: &Document, w: &Widget) -> Stream {
    let (c, place) = frame_only(doc, w);
    form_stream(place, c.into_bytes(), Dict::new())
}
