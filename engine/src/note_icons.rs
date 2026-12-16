//! Sticky note appearances in saved PDFs. Use the same Lucide outlines as the picker,
//! so annotations remain vector art at any zoom, with no dependency on a viewer font.
use craft_pdf::cos::{Dict, Document, ObjRef, Object, Stream};
use baya_pdf_annot::{AnnotError, NOTE_SIZE, NoteIcon};

pub const MAX_NOTE_STROKE_WIDTH: f64 = 6.;

/// Convert the stroke at the nominal icon size to view-box units. Inset the
/// contours for thick strokes so their round caps and joins fit the icon.
pub fn note_stroke(width: f64) -> (f64, f64) {
    let pen = width * (24. / NOTE_SIZE);
    (pen, ((23. - pen) / 20.).min(1.))
}

// PDF and desktop paint the same 24-unit Lucide contours. The fold of the
// paper and the question mark are pen strokes, never part of the fill.
#[derive(Clone, Copy)]
pub enum NoteSegment {
    Move([f32; 2]),
    Line([f32; 2]),
    Curve([f32; 2], [f32; 2], [f32; 2]),
    Close,
}

pub struct NoteSymbol {
    pub outline: &'static [NoteSegment],
    pub details: &'static [NoteSegment],
    pub weight: f32,
}

pub fn note_symbol(icon: NoteIcon, filled: bool) -> Option<NoteSymbol> {
    use NoteSegment::*;
    let (outline, details): (&[NoteSegment], &[NoteSegment]) = match icon {
        NoteIcon::RightArrow if filled => (
            &[
                Move([2., 10.]),
                Line([14., 10.]),
                Line([9., 5.]),
                Line([12., 2.]),
                Line([22., 12.]),
                Line([12., 22.]),
                Line([9., 19.]),
                Line([14., 14.]),
                Line([2., 14.]),
                Close,
            ],
            &[],
        ),
        NoteIcon::Check if filled => {
            (&[Move([2., 12.]), Line([5., 9.]), Line([9., 13.]), Line([19., 3.]), Line([22., 6.]), Line([9., 19.]), Close], &[])
        }
        NoteIcon::RightArrow => (&[Move([5., 12.]), Line([19., 12.]), Move([12., 5.]), Line([19., 12.]), Line([12., 19.])], &[]),
        NoteIcon::Help => (
            &[
                Move([22., 12.]),
                Curve([22., 17.523], [17.523, 22.], [12., 22.]),
                Curve([6.477, 22.], [2., 17.523], [2., 12.]),
                Curve([2., 6.477], [6.477, 2.], [12., 2.]),
                Curve([17.523, 2.], [22., 6.477], [22., 12.]),
                Close,
            ],
            &[
                Move([9.09, 9.]),
                Curve([9.575, 7.62], [10.985, 6.791], [12.427, 7.039]),
                Curve([13.869, 7.286], [14.922, 8.537], [14.92, 10.]),
                Curve([14.92, 12.], [11.92, 13.], [11.92, 13.]),
                Move([12., 17.]),
                Line([12.01, 17.]),
            ],
        ),
        NoteIcon::Star => (
            &[
                Move([11.525, 2.295]),
                Curve([11.614, 2.114], [11.798, 2.], [12., 2.]),
                Curve([12.202, 2.], [12.386, 2.114], [12.475, 2.295]),
                Line([14.785, 6.974]),
                Curve([15.094, 7.599], [15.69, 8.033], [16.38, 8.134]),
                Line([21.546, 8.89]),
                Curve([21.746, 8.919], [21.912, 9.059], [21.974, 9.251]),
                Curve([22.036, 9.442], [21.984, 9.653], [21.84, 9.794]),
                Line([18.104, 13.432]),
                Curve([17.604, 13.919], [17.375, 14.622], [17.493, 15.31]),
                Line([18.375, 20.45]),
                Curve([18.41, 20.65], [18.329, 20.852], [18.165, 20.971]),
                Curve([18.001, 21.09], [17.783, 21.105], [17.604, 21.01]),
                Line([12.986, 18.582]),
                Curve([12.368, 18.258], [11.631, 18.258], [11.013, 18.582]),
                Line([6.396, 21.01]),
                Curve([6.217, 21.105], [6., 21.089], [5.836, 20.97]),
                Curve([5.673, 20.851], [5.591, 20.649], [5.626, 20.45]),
                Line([6.507, 15.311]),
                Curve([6.625, 14.622], [6.397, 13.92], [5.896, 13.432]),
                Line([2.16, 9.795]),
                Curve([2.014, 9.654], [1.962, 9.443], [2.024, 9.25]),
                Curve([2.087, 9.058], [2.253, 8.917], [2.454, 8.889]),
                Line([7.619, 8.134]),
                Curve([8.31, 8.034], [8.907, 7.6], [9.216, 6.974]),
                Line([11.525, 2.295]),
                Close,
            ],
            &[],
        ),
        NoteIcon::Check => (&[Move([20., 6.]), Line([9., 17.]), Line([4., 12.])], &[]),
        NoteIcon::Note => (
            &[
                Move([21., 9.]),
                Curve([21.002, 8.36], [20.747, 7.746], [20.294, 7.294]),
                Line([16.706, 3.706]),
                Curve([16.254, 3.253], [15.64, 2.998], [15., 3.]),
                Line([5., 3.]),
                Curve([3.895, 3.], [3., 3.895], [3., 5.]),
                Line([3., 19.]),
                Curve([3., 20.105], [3.895, 21.], [5., 21.]),
                Line([19., 21.]),
                Curve([20.105, 21.], [21., 20.105], [21., 19.]),
                Line([21., 9.]),
                Close,
            ],
            &[Move([15., 3.]), Line([15., 8.]), Curve([15., 8.552], [15.448, 9.], [16., 9.]), Line([21., 9.])],
        ),
        NoteIcon::Comment => (
            &[
                Move([22., 17.]),
                Curve([22., 18.105], [21.105, 19.], [20., 19.]),
                Line([6.828, 19.]),
                Curve([6.298, 19.], [5.789, 19.211], [5.414, 19.586]),
                Line([3.212, 21.788]),
                Curve([3.009, 21.991], [2.704, 22.052], [2.438, 21.942]),
                Curve([2.173, 21.832], [2., 21.573], [2., 21.286]),
                Line([2., 5.]),
                Curve([2., 3.895], [2.895, 3.], [4., 3.]),
                Line([20., 3.]),
                Curve([21.105, 3.], [22., 3.895], [22., 5.]),
                Line([22., 17.]),
                Close,
            ],
            &[],
        ),
        _ => return None,
    };
    // The tick and arrow are open centerlines by default. A selected fill
    // gives them a closed silhouette, with a finer border around the ink.
    let weight = if filled && matches!(icon, NoteIcon::Check | NoteIcon::RightArrow) { 1.4 } else { 2. };
    Some(NoteSymbol { outline, details, weight })
}

fn path(segments: &[NoteSegment]) -> String {
    use std::fmt::Write as _;
    let mut data = String::new();
    for &segment in segments {
        let _ = match segment {
            NoteSegment::Move([x, y]) => writeln!(data, "{x} {y} m"),
            NoteSegment::Line([x, y]) => writeln!(data, "{x} {y} l"),
            NoteSegment::Curve([a, b], [c, d], [x, y]) => writeln!(data, "{a} {b} {c} {d} {x} {y} c"),
            NoteSegment::Close => writeln!(data, "h"),
        };
    }
    data
}

fn unit(doc: &Document, value: &Object) -> Option<f64> {
    doc.resolve(value).as_f64().filter(|x| x.is_finite()).map(|x| x.clamp(0., 1.))
}

fn color(doc: &Document, d: &Dict, key: &[u8]) -> Option<[f64; 3]> {
    let c = doc.resolve(d.get(key)?);
    let n = |v| unit(doc, v);
    match c.as_array()?.as_slice() {
        [gray] => Some([n(gray)?; 3]),
        [r, g, b] => Some([n(r)?, n(g)?, n(b)?]),
        [c, m, y, k] => {
            let white = 1. - n(k)?;
            Some([n(c)?, n(m)?, n(y)?].map(|component| (white - component).max(0.)))
        }
        _ => None,
    }
}

fn symbol(d: &Dict, filled: bool) -> Option<NoteSymbol> {
    let icon = d.name(b"Name").and_then(|name| NoteIcon::from_name(std::str::from_utf8(name).ok()?)).unwrap_or(NoteIcon::Note);
    note_symbol(icon, filled)
}

pub(crate) fn width(doc: &Document, d: &Dict, owned: bool) -> Option<f64> {
    let icon = symbol(d, color(doc, d, b"IC").is_some())?;
    Some(if owned { stored_width(doc, d) } else { None }.unwrap_or_else(|| default_width(&icon)))
}

fn stored_width(doc: &Document, d: &Dict) -> Option<f64> {
    let border = doc.resolve(d.get(b"BS")?);
    doc.resolve(border.as_dict()?.get(b"W")?).as_f64().filter(|w| (0.0..=MAX_NOTE_STROKE_WIDTH).contains(w))
}

fn default_width(icon: &NoteSymbol) -> f64 {
    f64::from(icon.weight) * (NOTE_SIZE / 24.)
}

pub(crate) fn validate_width(d: &Dict, width: f64) -> Result<(), AnnotError> {
    if symbol(d, false).is_none() {
        return Err(AnnotError::Invalid("Choose a supported note icon before changing the stroke width.".into()));
    }
    if !(0.0..=MAX_NOTE_STROKE_WIDTH).contains(&width) {
        return Err(AnnotError::Invalid(format!("Note stroke width must be between 0 and {MAX_NOTE_STROKE_WIDTH} points.")));
    }
    Ok(())
}

pub(crate) fn background(d: &Dict, fill: Option<[f64; 3]>) -> Result<Object, AnnotError> {
    if symbol(d, fill.is_some()).is_none() {
        return Err(AnnotError::Invalid("Choose a supported note icon before changing the background.".into()));
    }
    if fill.is_some_and(|rgb| !rgb.iter().all(|v| (0.0..=1.0).contains(v))) {
        return Err(AnnotError::Invalid("Invalid note background color.".into()));
    }
    Ok(Object::Array(fill.into_iter().flatten().map(Object::Real).collect()))
}

pub(crate) fn orientation(d: &Dict) -> Option<[f64; 2]> {
    if !d.contains(b"IC") || symbol(d, false).is_none() {
        return None;
    }
    let angle = d.get(b"POXNoteAngle").and_then(Object::as_f64).unwrap_or(0.);
    let aspect = d.get(b"POXNoteAspect").and_then(Object::as_f64).unwrap_or(1.);
    (angle.is_finite() && angle.abs() <= 360. && (0.0001..=10000.).contains(&aspect)).then_some([angle, aspect])
}

pub(crate) fn appearance(doc: &mut Document, reference: ObjRef) -> Result<(), AnnotError> {
    let obj = doc.get(reference);
    let d = obj.as_dict().ok_or_else(|| AnnotError::Invalid("Missing note dictionary".into()))?;
    // Leave other PDF icon types to the regular appearance generator.
    let background = color(doc, d, b"IC");
    let Some(icon) = symbol(d, background.is_some()) else { return Ok(()) };
    let (pen, inset) = note_stroke(stored_width(doc, d).unwrap_or_else(|| default_width(&icon)));
    let [r, g, b] = color(doc, d, b"C").unwrap_or([0.; 3]);
    let opacity = d.get(b"CA").and_then(|v| unit(doc, v)).unwrap_or(1.);
    let mut state = Dict::new();
    state.set(b"CA".to_vec(), Object::Real(opacity));
    state.set(b"ca".to_vec(), Object::Real(opacity));
    let mut states = Dict::new();
    states.set(b"Stroke".to_vec(), Object::Dict(state));
    let mut resources = Dict::new();
    resources.set(b"ExtGState".to_vec(), Object::Dict(states));
    let mut form = Dict::new();
    form.set(b"Type".to_vec(), Object::name("XObject"));
    form.set(b"Subtype".to_vec(), Object::name("Form"));
    form.set(b"Resources".to_vec(), Object::Dict(resources));
    // Rotate about the icon centre. /Rect encloses the rotated view box, so
    // a viewer can map this appearance directly without clipping the tips.
    let [angle, aspect] = orientation(d).unwrap_or([0., 1.]);
    let (s, c) = angle.to_radians().sin_cos();
    let width = 24. * (c.abs() * aspect + s.abs());
    let height = 24. * (s.abs() * aspect + c.abs());
    form.set(b"BBox".to_vec(), Object::Array([0., 0., width, height].map(Object::Real).to_vec()));
    let matrix = [
        inset * c * aspect,
        -inset * s * aspect,
        -inset * s,
        -inset * c,
        width / 2. - 12. * inset * (c * aspect - s),
        height / 2. + 12. * inset * (s * aspect + c),
    ];
    let cm = matrix.map(|n| format!("{n:.9}")).join(" ");
    let mut commands = format!("q {cm} cm /Stroke gs {r:.6} {g:.6} {b:.6} RG 1 J 1 j {:.6} w\n", pen / inset);
    if let Some([r, g, b]) = background {
        commands.push_str(&format!("{r:.6} {g:.6} {b:.6} rg\n"));
    }
    commands.push_str(&path(icon.outline));
    commands.push_str(match (background.is_some(), pen > 0.) {
        (true, true) => "B",
        (true, false) => "f",
        (false, true) => "S",
        (false, false) => "n",
    });
    if pen > 0. && !icon.details.is_empty() {
        commands.push('\n');
        commands.push_str(&path(icon.details));
        commands.push('S');
    }
    commands.push_str(" Q\n");
    let normal = doc.add(Object::Stream(Stream::flate(form, commands.as_bytes())));
    let mut ap = Dict::new();
    ap.set(b"N".to_vec(), Object::Ref(normal));
    doc.update_dict(reference, |d| {
        // An empty interior color explicitly records a transparent Baya PDF icon.
        // Imported notes without /IC can have any background baked into their /AP.
        if !d.contains(b"IC") {
            d.set(b"IC".to_vec(), Object::Array(Vec::new()));
        }
        if !d.contains(b"POXNoteAngle") {
            d.set(b"POXNoteAngle".to_vec(), Object::Real(0.));
        }
        d.set(b"AP".to_vec(), Object::Dict(ap));
        d.remove(b"AS");
    })?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{Document, NoteIcon, Object, note_symbol, path};
    use crate::{Edit, NewAnnotation, Session, Shape, Style};

    #[test]
    fn six_picker_symbols_have_distinct_vector_appearances_after_save() {
        let icons = [NoteIcon::Comment, NoteIcon::Note, NoteIcon::Check, NoteIcon::Star, NoteIcon::Help, NoteIcon::RightArrow];
        let mut session = Session::new();
        let bytes = session.create_blank(350., 240., 1).unwrap();
        let id = session.open_new("Note icons.pdf", bytes).unwrap();
        for (i, icon) in icons.into_iter().enumerate() {
            let shape = Shape::Note { at: [30. + 50. * i as f64, 120.], icon };
            let style = Style { color: [0.; 3], ..Style::default_for(&shape) };
            session
                .apply(id, Edit::AddAnnotation(NewAnnotation { page: 0, style, shape, contents: icon.name().to_owned(), author: String::new() }))
                .unwrap();
        }
        let bytes = session.save_bytes(id).unwrap();
        let cos = Document::open(bytes.clone()).unwrap();
        let mut reopened = Session::new();
        let id = reopened.open("Note icons.pdf", None, bytes, None).unwrap();
        let doc = reopened.get(id).unwrap();
        let badges = doc.note_icons();
        assert_eq!(badges.len(), icons.len());
        let page = cos.get(baya_pdf_annot::page_refs(&cos).unwrap()[0]);
        let annots = cos.resolve(page.as_dict().unwrap().get(b"Annots").unwrap());
        let mut unique = std::collections::HashSet::new();
        for (n, icon) in icons.into_iter().enumerate() {
            let (index, obj) = annots
                .as_array()
                .unwrap()
                .iter()
                .enumerate()
                .filter_map(|(i, v)| {
                    let obj = cos.resolve(v);
                    (obj.as_dict()?.name(b"Subtype") == Some(b"Text")).then_some((i, obj))
                })
                .nth(n)
                .unwrap();
            assert_eq!(badges.get(&(0, index)), Some(&icon));
            assert_eq!(doc.note_printable(0, index), Some(false));
            let ap = cos.resolve(obj.as_dict().unwrap().get(b"AP").unwrap());
            let normal = cos.resolve(ap.as_dict().unwrap().get(b"N").unwrap());
            let Object::Stream(stream) = normal.as_ref() else { panic!("missing note appearance") };
            let data = String::from_utf8(stream.decoded().unwrap().to_vec()).unwrap();
            assert!(data.contains(&path(note_symbol(icon, false).unwrap().outline)));
            assert!(data.ends_with("S Q\n"));
            assert!(unique.insert(data));
        }
    }
}
