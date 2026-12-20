//! Styled underline annotations reuse the PDF engine's text quad geometry,
//! stroke color, and opacity. The saved appearance paints the chosen pattern.
use craft_pdf::cos::{
    Dict, Document, ObjRef, Object, Stream,
    content::{Op, ops, write_op},
};
use skaf_annot::{AnnotError, Markup, Meta, NewAnnotation, Shape, StyleChange};

const STYLE_KEY: &[u8] = b"POXUnderlineStyle";

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum UnderlineStyle {
    #[default]
    Single,
    Double,
    Thick,
    Dotted,
    Dash,
    DotDash,
    DotDotDash,
    Wave,
}

impl UnderlineStyle {
    pub const ALL: [Self; 8] = [Self::Single, Self::Double, Self::Thick, Self::Dotted, Self::Dash, Self::DotDash, Self::DotDotDash, Self::Wave];

    /// Alternating lengths of marks and gaps, in stroke widths.
    pub fn dashes(self) -> Option<&'static [f32]> {
        match self {
            Self::Dotted => Some(&[1.0, 2.0]),
            Self::Dash => Some(&[4.0, 2.0]),
            Self::DotDash => Some(&[4.0, 2.0, 1.0, 2.0]),
            Self::DotDotDash => Some(&[4.0, 2.0, 1.0, 2.0, 1.0, 2.0]),
            _ => None,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Single => "Single",
            Self::Double => "Double",
            Self::Thick => "Thick",
            Self::Dotted => "Dotted",
            Self::Dash => "Dash",
            Self::DotDash => "DotDash",
            Self::DotDotDash => "DotDotDash",
            Self::Wave => "Wave",
        }
    }

    pub fn from_name(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|style| style.name() == name)
    }

    fn read(dict: &Dict) -> Self {
        dict.name(STYLE_KEY).and_then(|name| std::str::from_utf8(name).ok()).and_then(Self::from_name).unwrap_or_default()
    }

    fn padding(self, width: f64) -> f64 {
        match self {
            Self::Double => 1.2 * width,
            Self::Thick => width,
            Self::Wave => wave_amplitude(width) + 0.5 * width,
            _ => 0.5 * width,
        }
    }
}

fn stroke_width(doc: &Document, dict: &Dict) -> Option<f64> {
    let bs = doc.resolve(dict.get(b"BS")?);
    doc.resolve(bs.as_dict()?.get(b"W")?).as_f64().filter(|w| w.is_finite() && *w > 0.)
}

fn annotation(doc: &Document, page: usize, index: usize) -> Option<Object> {
    let (_, list) = super::annotations(doc, page)?;
    list.as_array()?.get(index).cloned()
}

fn reference(doc: &Document, page: usize, index: usize) -> Result<ObjRef, AnnotError> {
    annotation(doc, page, index).and_then(|entry| entry.as_ref()).ok_or(AnnotError::NoSuchAnnotation { page, index })
}

pub(crate) fn width(doc: &Document, page: usize, index: usize) -> Option<f64> {
    stroke_width(doc, doc.resolve(&annotation(doc, page, index)?).as_dict()?)
}

pub(crate) fn style(doc: &Document, page: usize, index: usize) -> UnderlineStyle {
    annotation(doc, page, index)
        .and_then(|entry| doc.resolve(&entry).as_dict().filter(|dict| dict.name(b"Subtype") == Some(b"Underline")).map(UnderlineStyle::read))
        .unwrap_or_default()
}

pub(crate) fn add(doc: &mut Document, annotation: &NewAnnotation, style: UnderlineStyle, meta: &Meta) -> Result<(), AnnotError> {
    if !matches!(annotation.shape, Shape::TextMarkup { kind: Markup::Underline, .. }) {
        return Err(AnnotError::Invalid("this stroke style requires an underline".into()));
    }
    let index = skaf_annot::add_annotation(doc, annotation, meta)?;
    write_style(doc, annotation.page, index, style)?;
    apply(doc, annotation.page, index, Some(annotation.style.width))
}

pub(crate) fn set(doc: &mut Document, page: usize, index: usize, style: UnderlineStyle, meta: &Meta) -> Result<(), AnnotError> {
    let entry = annotation(doc, page, index).ok_or(AnnotError::NoSuchAnnotation { page, index })?;
    if doc.resolve(&entry).as_dict().and_then(|dict| dict.name(b"Subtype")) != Some(b"Underline") {
        return Err(AnnotError::Invalid("this stroke style requires an underline".into()));
    }
    // This validates the lock, promotes inline annotations, and regenerates the native path.
    skaf_annot::set_style(doc, page, index, StyleChange { color: None, opacity: None, width: None, endings: None }, meta)?;
    write_style(doc, page, index, style)?;
    apply(doc, page, index, None)
}

fn write_style(doc: &mut Document, page: usize, index: usize, style: UnderlineStyle) -> Result<(), AnnotError> {
    let reference = reference(doc, page, index)?;
    doc.update_dict(reference, |dict| {
        dict.set(STYLE_KEY.to_vec(), Object::Name(style.name().as_bytes().to_vec()));
    })?;
    Ok(())
}

/// Start from the quads each time so a thinner stroke shrinks the selection.
/// Padding covers the strokes at any angle to the page.
fn stroke_bounds(doc: &Document, dict: &Dict, padding: f64) -> Option<Object> {
    let points = doc.resolve(dict.get(b"QuadPoints")?);
    let quads = skaf_geom::quad_points::usable_quads(points.as_array()?.iter().map(|p| doc.resolve(p).as_f64()));
    let [x, y, ..] = *quads.first()?;
    let mut bounds = [x, y, x, y];
    for &[x, y] in quads.as_flattened().as_chunks::<2>().0 {
        bounds = [bounds[0].min(x), bounds[1].min(y), bounds[2].max(x), bounds[3].max(y)];
    }
    let [l, b, r, t] = bounds;
    Some(Object::Array([l - padding, b - padding, r + padding, t + padding].map(Object::Real).into()))
}

fn emit(out: &mut Vec<u8>, operator: &str, numbers: &[f64]) {
    write_op(&Op::new(operator, numbers.iter().copied().map(Object::Real).collect()), out);
}

fn wave_amplitude(width: f64) -> f64 {
    (1.2 * width).max(0.8)
}

fn trace(out: &mut Vec<u8>, style: UnderlineStyle, width: f64, start: [f64; 2], end: [f64; 2], wave_budget: &mut usize) {
    let [dx, dy] = [end[0] - start[0], end[1] - start[1]];
    let length = dx.hypot(dy);
    if !length.is_finite() || length == 0. {
        return;
    }
    let at = |t: f64, offset: f64| [start[0] + t * dx - offset * (dy / length), start[1] + t * dy + offset * (dx / length)];
    let line = |out: &mut Vec<u8>, offset| {
        emit(out, "m", &at(0., offset));
        emit(out, "l", &at(1., offset));
    };
    match style {
        UnderlineStyle::Double => {
            emit(out, "w", &[0.6 * width]);
            line(out, -0.9 * width);
            line(out, 0.9 * width);
        }
        UnderlineStyle::Wave => {
            let amplitude = wave_amplitude(width);
            let ideal = (length / (2. * amplitude)).ceil() as usize;
            // Bound the appearance size even for pathological quads on imported pages.
            let extra = ideal.saturating_sub(2).min(10_000).min(*wave_budget);
            *wave_budget -= extra;
            let steps = extra + 2;
            emit(out, "w", &[0.8 * width]);
            emit(out, "j", &[1.]);
            emit(out, "m", &start);
            for i in 0..steps {
                emit(out, "l", &at((i as f64 + 0.5) / steps as f64, if i % 2 == 0 { amplitude } else { -amplitude }));
            }
            emit(out, "l", &end);
        }
        _ => {
            emit(out, "w", &[if style == UnderlineStyle::Thick { 2. * width } else { width }]);
            line(out, 0.);
        }
    }
}

/// Only called immediately after a fresh native appearance was generated.
pub(crate) fn apply(doc: &mut Document, page: usize, index: usize, initial_width: Option<f64>) -> Result<(), AnnotError> {
    let reference = reference(doc, page, index)?;
    let annotation = doc.get(reference);
    let dict = annotation.as_dict().ok_or(AnnotError::NoSuchAnnotation { page, index })?;
    if dict.name(b"Subtype") != Some(b"Underline") {
        return Ok(());
    }
    let style = UnderlineStyle::read(dict);
    let width = initial_width.or_else(|| stroke_width(doc, dict)).filter(|w| w.is_finite() && *w > 0.);
    if width.is_none() && style == UnderlineStyle::Single {
        // Older underlines without a width keep their native per-quad weights.
        return Ok(());
    }
    let invalid = || AnnotError::Invalid("invalid underline appearance".into());
    let ap = dict.get(b"AP").and_then(Object::as_dict).and_then(|d| d.reference(b"N")).ok_or_else(invalid)?;
    let normal = doc.get(ap);
    let Object::Stream(form) = normal.as_ref() else { return Err(invalid()) };
    let data = form.decoded()?;
    let mut out = Vec::with_capacity(data.len());
    let mut current_width = width.unwrap_or(0.5);
    let mut max_padding: f64 = 0.;
    let mut wave_budget = 200_000;
    let mut operations = ops(&data).peekable();
    while let Some(op) = operations.next() {
        if op.is("w") {
            current_width = width.or_else(|| op.num(0)).filter(|w| w.is_finite() && *w > 0.).ok_or_else(invalid)?;
            max_padding = max_padding.max(style.padding(current_width));
            if let Some(dashes) = style.dashes() {
                let array = dashes.iter().map(|d| Object::Real(f64::from(*d) * current_width)).collect();
                write_op(&Op::new("d", vec![Object::Array(array), Object::Int(0)]), &mut out);
            }
        } else if op.is("m") && operations.peek().is_some_and(|next| next.is("l")) {
            let line_to = operations.next().ok_or_else(invalid)?;
            let start = [op.num(0).ok_or_else(invalid)?, op.num(1).ok_or_else(invalid)?];
            let end = [line_to.num(0).ok_or_else(invalid)?, line_to.num(1).ok_or_else(invalid)?];
            trace(&mut out, style, current_width, start, end, &mut wave_budget);
        } else {
            write_op(&op, &mut out);
        }
    }
    let rect = stroke_bounds(doc, dict, max_padding).ok_or_else(invalid)?;
    // Viewers map the form's bounding box onto /Rect. Keep the mapping 1:1.
    let mut form_dict = form.dict.clone();
    form_dict.set(b"BBox".to_vec(), rect.clone());
    doc.set(ap, Object::Stream(Stream::flate(form_dict, &out)));
    doc.update_dict(reference, |d| {
        d.set(b"Rect".to_vec(), rect);
        if initial_width.is_some()
            && let Some(width) = width
        {
            let mut bs = Dict::new();
            bs.set(b"W".to_vec(), Object::Real(width));
            d.set(b"BS".to_vec(), bs);
        }
    })?;
    Ok(())
}
