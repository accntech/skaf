//! Sticky note appearances in saved PDFs. Use the same Solar icons as the picker,
//! so annotations remain vector art at any zoom, with no dependency on a viewer font.
use baya_pdf_annot::{AnnotError, NOTE_SIZE, NoteIcon};
use craft_pdf::cos::{Dict, Document, ObjRef, Object, Stream};

pub const MAX_NOTE_STROKE_WIDTH: f64 = 6.;

/// Convert the stroke at the nominal icon size to view-box units. Inset the
/// contours for thick strokes so their round caps and joins fit the icon.
pub fn note_stroke(width: f64) -> (f64, f64) {
    let pen = width * (24. / NOTE_SIZE);
    (pen, ((23. - pen) / 20.).min(1.))
}

// PDF and desktop paint the same 24-unit Solar contours (480 Design, CC BY 4.0).
// The document lines and question mark are strokes only.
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
                Move([4., 11.25]),
                Curve([3.58579, 11.25], [3.25, 11.5858], [3.25, 12.]),
                Curve([3.25, 12.4142], [3.58579, 12.75], [4., 12.75]),
                Line([13.25, 12.75]),
                Line([13.25, 18.]),
                Curve([13.25, 18.3034], [13.4327, 18.5768], [13.713, 18.6929]),
                Curve([13.9932, 18.809], [14.3158, 18.7449], [14.5303, 18.5304]),
                Line([20.5303, 12.5304]),
                Curve([20.671, 12.3897], [20.75, 12.1989], [20.75, 12.]),
                Curve([20.75, 11.8011], [20.671, 11.6103], [20.5303, 11.4697]),
                Line([14.5303, 5.46969]),
                Curve([14.3158, 5.25519], [13.9932, 5.19103], [13.713, 5.30711]),
                Curve([13.4327, 5.4232], [13.25, 5.69668], [13.25, 6.00002]),
                Line([13.25, 11.25]),
                Line([4., 11.25]),
                Close,
            ],
            &[],
        ),
        NoteIcon::Check if filled => (
            &[
                Move([18.4697, 6.46967]),
                Curve([18.7626, 6.17678], [19.2373, 6.17678], [19.5302, 6.46967]),
                Curve([19.8231, 6.76256], [19.8231, 7.23732], [19.5302, 7.53022]),
                Line([9.53022, 17.5302]),
                Curve([9.23732, 17.8231], [8.76256, 17.8231], [8.46967, 17.5302]),
                Line([4.46967, 13.5302]),
                Curve([4.17678, 13.2373], [4.17678, 12.7626], [4.46967, 12.4697]),
                Curve([4.76256, 12.1768], [5.23732, 12.1768], [5.53022, 12.4697]),
                Line([8.99994, 15.9394]),
                Line([18.4697, 6.46967]),
                Close,
            ],
            &[],
        ),
        NoteIcon::RightArrow => (&[Move([4., 12.]), Line([20., 12.]), Move([14., 18.]), Line([20., 12.]), Line([14., 6.])], &[]),
        NoteIcon::Help => (
            &[
                Move([22., 12.]),
                Curve([22., 17.52285], [17.52285, 22.], [12., 22.]),
                Curve([6.47715, 22.], [2., 17.52285], [2., 12.]),
                Curve([2., 6.47715], [6.47715, 2.], [12., 2.]),
                Curve([17.52285, 2.], [22., 6.47715], [22., 12.]),
                Close,
            ],
            &[
                Move([10.125, 8.875]),
                Curve([10.125, 7.83947], [10.9645, 7.], [12., 7.]),
                Curve([13.0355, 7.], [13.875, 7.83947], [13.875, 8.875]),
                Curve([13.875, 9.56245], [13.505, 10.1635], [12.9534, 10.4899]),
                Curve([12.478, 10.7711], [12., 11.1977], [12., 11.75]),
                Line([12., 13.]),
                Move([12., 16.]),
                Line([12.0001, 16.]),
            ],
        ),
        NoteIcon::Star => (
            &[
                Move([6.67589, 7.62805]),
                Line([6.03954, 7.77203]),
                Curve([3.57986, 8.32856], [2.35002, 8.60682], [2.05742, 9.54773]),
                Curve([1.76482, 10.4886], [2.60325, 11.4691], [4.2801, 13.4299]),
                Line([4.71392, 13.9372]),
                Curve([5.19043, 14.4944], [5.42868, 14.773], [5.53586, 15.1177]),
                Curve([5.64305, 15.4624], [5.60703, 15.8341], [5.53498, 16.5776]),
                Line([5.4694, 17.2544]),
                Curve([5.21588, 19.8706], [5.08912, 21.1787], [5.85515, 21.7602]),
                Curve([6.62118, 22.3417], [7.77268, 21.8115], [10.0757, 20.7512]),
                Line([10.6715, 20.4768]),
                Curve([11.3259, 20.1755], [11.6531, 20.0248], [12., 20.0248]),
                Curve([12.3469, 20.0248], [12.6741, 20.1755], [13.3285, 20.4768]),
                Line([13.9243, 20.7512]),
                Curve([16.2273, 21.8115], [17.3788, 22.3417], [18.1449, 21.7602]),
                Curve([18.9109, 21.1787], [18.7841, 19.8706], [18.5306, 17.2544]),
                Line([18.465, 16.5776]),
                Curve([18.393, 15.8341], [18.357, 15.4624], [18.4641, 15.1177]),
                Curve([18.5713, 14.773], [18.8096, 14.4944], [19.2861, 13.9372]),
                Line([19.7199, 13.4299]),
                Curve([21.3968, 11.4691], [22.2352, 10.4886], [21.9426, 9.54773]),
                Curve([21.65, 8.60682], [20.4201, 8.32856], [17.9605, 7.77203]),
                Line([17.3241, 7.62805]),
                Curve([16.6251, 7.4699], [16.2757, 7.39083], [15.9951, 7.17781]),
                Curve([15.7144, 6.96479], [15.5345, 6.64193], [15.1745, 5.99623]),
                Line([14.8468, 5.40837]),
                Curve([13.5802, 3.13612], [12.9469, 2.], [12., 2.]),
                Curve([11.0531, 2.], [10.4198, 3.13613], [9.15316, 5.40838]),
                Line([8.82547, 5.99623]),
                Curve([8.46553, 6.64194], [8.28555, 6.96479], [8.00494, 7.17781]),
                Curve([7.72433, 7.39083], [7.37485, 7.4699], [6.67589, 7.62805]),
                Close,
            ],
            &[],
        ),
        NoteIcon::Check => (&[Move([5., 13.]), Line([9., 17.]), Line([19., 7.])], &[]),
        NoteIcon::Note => (
            &[
                Move([11., 22.]),
                Line([13., 22.]),
                Curve([16.7712, 22.], [18.6569, 22.], [19.8284, 20.8284]),
                Curve([21., 19.6569], [21., 17.7712], [21., 14.]),
                Line([21., 10.]),
                Curve([21., 6.22876], [21., 4.34315], [19.8284, 3.17157]),
                Curve([18.6569, 2.], [16.7712, 2.], [13., 2.]),
                Line([11., 2.]),
                Curve([7.22876, 2.], [5.34315, 2.], [4.17157, 3.17157]),
                Curve([3., 4.34315], [3., 6.22876], [3., 10.]),
                Line([3., 14.]),
                Curve([3., 17.7712], [3., 19.6569], [4.17157, 20.8284]),
                Curve([5.34315, 22.], [7.22876, 22.], [11., 22.]),
                Close,
            ],
            &[Move([8., 10.]), Line([16., 10.]), Move([8., 14.]), Line([13., 14.])],
        ),
        NoteIcon::Comment => (
            &[
                Move([13.6288, 20.4718]),
                Curve([14.0492, 19.7614], [14.2595, 19.4062], [14.5972, 19.2098]),
                Curve([14.9349, 19.0134], [15.36, 19.0061], [16.2104, 18.9915]),
                Curve([17.4658, 18.9698], [18.2531, 18.8929], [18.9134, 18.6194]),
                Curve([20.1386, 18.1119], [21.1119, 17.1386], [21.6194, 15.9134]),
                Curve([22., 14.9946], [22., 13.8297], [22., 11.5]),
                Line([22., 10.5]),
                Curve([22., 7.22657], [22., 5.58985], [21.2632, 4.38751]),
                Curve([20.8509, 3.71473], [20.2853, 3.14908], [19.6125, 2.7368]),
                Curve([18.4101, 2.], [16.7734, 2.], [13.5, 2.]),
                Line([10.5, 2.]),
                Curve([7.22657, 2.], [5.58985, 2.], [4.38751, 2.7368]),
                Curve([3.71473, 3.14908], [3.14908, 3.71473], [2.7368, 4.38751]),
                Curve([2., 5.58985], [2., 7.22657], [2., 10.5]),
                Line([2., 11.5]),
                Curve([2., 13.8297], [2., 14.9946], [2.3806, 15.9134]),
                Curve([2.88807, 17.1386], [3.86144, 18.1119], [5.08658, 18.6194]),
                Curve([5.74689, 18.8929], [6.53422, 18.9698], [7.78958, 18.9915]),
                Curve([8.63992, 19.0061], [9.06509, 19.0134], [9.40279, 19.2098]),
                Curve([9.74049, 19.4063], [9.95073, 19.7614], [10.3712, 20.4718]),
                Line([10.9133, 21.3877]),
                Curve([11.3965, 22.204], [12.6035, 22.204], [13.0867, 21.3877]),
                Line([13.6288, 20.4718]),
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
