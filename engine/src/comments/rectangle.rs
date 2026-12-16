use craft_pdf::cos::{Dict, Document, ObjRef, Object, Stream};
use baya_pdf_annot::{AnnotError, Meta, NewAnnotation, Shape};

const RADIUS: &[u8] = b"POXCornerRadius";
const SQUIRCLE: &[u8] = b"POXCornerSquircle";
const ANGLE: &[u8] = b"POXRectangleAngle";
const ASPECT: &[u8] = b"POXRectangleAspect";

fn number(doc: &Document, dict: &Dict, key: &[u8]) -> Option<f64> {
    doc.resolve(dict.get(key)?).as_f64().filter(|n| n.is_finite())
}

fn supports_shape(doc: &Document, dict: &Dict) -> bool {
    let cloudy = dict.get(b"BE").is_some_and(|effect| {
        doc.resolve(effect)
            .as_dict()
            .is_some_and(|effect| effect.name(b"S") == Some(b"C") && number(doc, effect, b"I").is_some_and(|intensity| intensity > 0.))
    });
    dict.name(b"Subtype") == Some(b"Square") && !cloudy && (!dict.contains(b"Measure") || dict.contains(b"PCMeasureValue"))
}

pub(crate) fn orientation(doc: &Document, dict: &Dict) -> Option<[f64; 2]> {
    let angle = number(doc, dict, ANGLE)?;
    let aspect = number(doc, dict, ASPECT)?;
    (angle.abs() <= 360. && (0.0001..=10000.).contains(&aspect)).then_some([angle, aspect])
}

/// Recover the unrotated bounding box from the annotation's outer frame.
pub(crate) fn local_rect(rect: [f64; 4], [angle, aspect]: [f64; 2]) -> [f64; 4] {
    let [l, b, r, t] = rect;
    let (s, c) = angle.to_radians().sin_cos();
    let height = ((r - l) / (c.abs() * aspect + s.abs())).min((t - b) / (s.abs() * aspect + c.abs()));
    let (x, y) = (l.midpoint(r), b.midpoint(t));
    let (w, h) = (height * aspect / 2., height / 2.);
    [x - w, y - h, x + w, y + h]
}

/// A normalized corner from `[1, 0]` to `[0, 1]`, with each cubic given
/// as its two control points and endpoint. Multiply by the corner radius
/// and map the axes to the two edges of the rectangle.
pub fn rectangle_corner_segments(squircle: bool) -> &'static [[[f64; 2]; 3]] {
    const D: f64 = std::f64::consts::FRAC_1_SQRT_2;
    // 4/3 tan(pi/16) gives the tangent handles for a 45° circular arc.
    const K: f64 = 0.265_216_489_839_544;
    const ROUND: [[[f64; 2]; 3]; 2] =
        [[[1. - K, 0.], [1. - D * (1. - K), 1. - D * (1. + K)], [1. - D, 1. - D]], [[1. - D * (1. + K), 1. - D * (1. - K)], [0., 1. - K], [0., 1.]]];
    static SQUIRCLE: std::sync::OnceLock<[Segment; 2 * HALF_SEGMENTS]> = std::sync::OnceLock::new();
    if squircle { SQUIRCLE.get_or_init(|| superellipse(4.)) } else { &ROUND }
}

type Segment = [[f64; 2]; 3];
const HALF_SEGMENTS: usize = 12;
const FULL_POWER: f64 = 2.4;

/// A full-radius squircle retains a little flatness at each end. Ease from
/// the ordinary n=4 profile over the last half of the radius range, with
/// zero rate of change at both ends so the drag has no sudden transitions.
pub(crate) fn corner_power(squircle: bool, radius: f64, limit: f64) -> f64 {
    if !squircle || limit <= 0. {
        return 2.;
    }
    let t = (2. * radius / limit - 1.).clamp(0., 1.);
    4. - (4. - FULL_POWER) * t * t * (3. - 2. * t)
}

/// Cubic segments for the actual size, shared by vector previews, hit testing and PDF output.
pub fn rectangle_corner_profile(squircle: bool, radius: f64, limit: f64) -> std::borrow::Cow<'static, [Segment]> {
    use std::borrow::Cow;
    static FULL: std::sync::OnceLock<[Segment; 2 * HALF_SEGMENTS]> = std::sync::OnceLock::new();
    let power = corner_power(squircle, radius, limit);
    if power == 2. || power == 4. {
        Cow::Borrowed(rectangle_corner_segments(power == 4.))
    } else if power == FULL_POWER {
        Cow::Borrowed(FULL.get_or_init(|| superellipse(FULL_POWER)))
    } else {
        Cow::Owned(superellipse(power).into())
    }
}

fn superellipse(power: f64) -> [Segment; 2 * HALF_SEGMENTS] {
    let mut curves = [[[0.; 2]; 3]; 2 * HALF_SEGMENTS];
    let diagonal = 0.5_f64.powf(1. / power);
    // Hermite interpolation of x = (1 - y^n)^(1/n) stays well-conditioned
    // up to the diagonal. Reflect those curves for the other half.
    let at = |i: usize| {
        // Cluster samples at the flat join and at the diagonal.
        let phase = std::f64::consts::PI * i as f64 / HALF_SEGMENTS as f64;
        let y = diagonal * (1. - phase.cos()) * 0.5;
        let x = if i == HALF_SEGMENTS { diagonal } else { (1. - y.powf(power)).powf(1. / power) };
        let tangent = -(y / x).powf(power - 1.);
        ([x, y], tangent)
    };
    let reflect = |[x, y]: [f64; 2]| [y, x];
    for i in 0..HALF_SEGMENTS {
        let ([x0, y0], dx0) = at(i);
        let ([x1, y1], dx1) = at(i + 1);
        let third = (y1 - y0) / 3.;
        let cp1 = [x0 + dx0 * third, y0 + third];
        let cp2 = if i == 0 {
            // Put both controls on the starting tangent for zero curvature
            // at the straight edge, keeping the other endpoint's tangent.
            [1., y1 - (1. - x1) / -dx1]
        } else {
            [x1 - dx1 * third, y1 - third]
        };
        curves[i] = [cp1, cp2, [x1, y1]];
        curves[curves.len() - 1 - i] = [reflect(cp2), reflect(cp1), reflect([x0, y0])];
    }
    // The superellipse is centered at [1, 1] in corner coordinates.
    curves.map(|segment| segment.map(|[x, y]| [1. - y, 1. - x]))
}

fn entry(doc: &Document, page: usize, index: usize) -> Option<(Option<ObjRef>, std::sync::Arc<Object>)> {
    let (_, list) = super::annotations(doc, page)?;
    let object = list.as_array()?.get(index)?;
    Some((object.as_ref(), doc.resolve(object)))
}

pub(crate) fn spec(doc: &Document, dict: &Dict) -> (f64, bool) {
    let radius = dict.get(RADIUS).and_then(|value| doc.resolve(value).as_f64()).filter(|r| r.is_finite() && *r >= 0.).unwrap_or_default();
    (radius, matches!(dict.get(SQUIRCLE), Some(Object::Bool(true))))
}

pub(crate) fn clamp_radius(radius: f64, [left, bottom, right, top]: [f64; 4]) -> f64 {
    radius.min(((right - left).min(top - bottom) / 2.).max(0.))
}

impl crate::Document {
    /// The rectangle's path bounds in PDF user space, after applying /RD and the stroke inset.
    pub fn rectangle_path_bounds(&self, page: usize, index: usize) -> Option<[f64; 4]> {
        let doc = &self.editor.as_ref()?.cos;
        let (_, object) = entry(doc, page, index)?;
        let dict = object.as_dict().filter(|d| supports_shape(doc, d))?;
        crate::stamp_preview::rectangle_path_bounds(doc, dict)
    }

    /// Effective radius in PDF points along the centerline of its stroke.
    pub fn rectangle_radius(&self, page: usize, index: usize) -> Option<f64> {
        let doc = &self.editor.as_ref()?.cos;
        let (_, object) = entry(doc, page, index)?;
        let dict = object.as_dict().filter(|d| supports_shape(doc, d))?;
        let (radius, _) = spec(doc, dict);
        Some(crate::stamp_preview::rectangle_path_bounds(doc, dict).map_or(0., |bounds| clamp_radius(radius, bounds)))
    }

    /// Clockwise angle and width-to-height ratio of the unrotated rectangle.
    pub fn rectangle_orientation(&self, page: usize, index: usize) -> Option<[f64; 2]> {
        let doc = &self.editor.as_ref()?.cos;
        let (_, object) = entry(doc, page, index)?;
        let dict = object.as_dict().filter(|d| supports_shape(doc, d))?;
        orientation(doc, dict).filter(|[angle, _]| *angle != 0.).or_else(|| {
            let [l, b, r, t] = crate::stamp_preview::annotation_bounds(doc, dict)?;
            (r > l && t > b).then_some([0., (r - l) / (t - b)])
        })
    }

    /// True when the rectangle uses a squircle corner profile.
    pub fn rectangle_squircle(&self, page: usize, index: usize) -> bool {
        self.editor.as_ref().is_some_and(|editor| {
            let doc = &editor.cos;
            entry(doc, page, index).is_some_and(|(_, object)| object.as_dict().is_some_and(|d| supports_shape(doc, d) && spec(doc, d).1))
        })
    }
}

fn validate(radius: f64) -> Result<(), AnnotError> {
    if radius.is_finite() && radius >= 0. {
        Ok(())
    } else {
        Err(AnnotError::Invalid("The corner radius must be a finite, nonnegative number.".into()))
    }
}

pub(crate) fn add(doc: &mut Document, annotation: &NewAnnotation, radius: f64, squircle: bool, meta: &Meta) -> Result<(), AnnotError> {
    validate(radius)?;
    if !matches!(annotation.shape, Shape::Rectangle { .. }) {
        return Err(AnnotError::Invalid("Only rectangles have adjustable corners.".into()));
    }
    let index = baya_pdf_annot::add_annotation(doc, annotation, meta)?;
    store(doc, annotation.page, index, radius, squircle)
}

pub(crate) fn set(doc: &mut Document, page: usize, index: usize, radius: f64, squircle: bool, meta: &Meta) -> Result<(), AnnotError> {
    validate(radius)?;
    let (_, object) = entry(doc, page, index).ok_or(AnnotError::NoSuchAnnotation { page, index })?;
    if !object.as_dict().is_some_and(|d| supports_shape(doc, d)) {
        return Err(AnnotError::Invalid("This annotation does not support adjustable corners.".into()));
    }
    // Validate the lock, promote inline dictionaries, and update the modification date.
    baya_pdf_annot::set_info(doc, page, index, None, None, None, meta)?;
    let (reference, _) = entry(doc, page, index).ok_or(AnnotError::NoSuchAnnotation { page, index })?;
    if !object.as_dict().and_then(|dict| orientation(doc, dict)).is_some_and(|[angle, _]| angle != 0.) {
        baya_pdf_annot::set_appearance(doc, reference.ok_or(AnnotError::NoSuchAnnotation { page, index })?)?;
    }
    store(doc, page, index, radius, squircle)
}

pub(crate) fn transform(
    doc: &mut Document,
    page: usize,
    index: usize,
    rect: [f64; 4],
    angle: f64,
    aspect: f64,
    meta: &Meta,
) -> Result<(), AnnotError> {
    let invalid = || AnnotError::Invalid("The rectangle rotation or size is invalid.".into());
    let [l, b, r, t] = rect;
    if !angle.is_finite()
        || angle.abs() > 360.
        || !(0.0001..=10000.).contains(&aspect)
        || ![l, b, r, t, r - l, t - b].into_iter().all(f64::is_finite)
        || (r - l).abs() < 1.
        || (t - b).abs() < 1.
    {
        return Err(invalid());
    }
    let missing = || AnnotError::NoSuchAnnotation { page, index };
    let (_, object) = entry(doc, page, index).ok_or_else(missing)?;
    if !object.as_dict().is_some_and(|d| supports_shape(doc, d)) {
        return Err(AnnotError::Invalid("This annotation does not support rotation.".into()));
    }
    baya_pdf_annot::set_rect(doc, page, index, rect, meta)?;
    let (reference, _) = entry(doc, page, index).ok_or_else(missing)?;
    doc.update_dict(reference.ok_or_else(missing)?, |d| {
        d.set(ANGLE.to_vec(), Object::Real(angle));
        d.set(ASPECT.to_vec(), Object::Real(aspect));
    })?;
    apply(doc, page, index)
}

fn store(doc: &mut Document, page: usize, index: usize, radius: f64, squircle: bool) -> Result<(), AnnotError> {
    let (reference, _) = entry(doc, page, index).ok_or(AnnotError::NoSuchAnnotation { page, index })?;
    doc.update_dict(reference.ok_or(AnnotError::NoSuchAnnotation { page, index })?, |dict| {
        if radius > 0. {
            dict.set(RADIUS.to_vec(), Object::Real(radius));
        } else {
            dict.remove(RADIUS);
        }
        if squircle {
            dict.set(SQUIRCLE.to_vec(), Object::Bool(true));
        } else {
            dict.remove(SQUIRCLE);
        }
    })?;
    apply(doc, page, index)
}

/// Replace the rectangle path in a freshly generated Baya PDF appearance. This
/// keeps its graphics state, dash pattern, fill/stroke colors and opacity.
pub(crate) fn apply(doc: &mut Document, page: usize, index: usize) -> Result<(), AnnotError> {
    let Some((reference, object)) = entry(doc, page, index) else { return Ok(()) };
    let Some(dict) = object.as_dict().filter(|d| d.name(b"Subtype") == Some(b"Square")) else { return Ok(()) };
    let (radius, squircle) = spec(doc, dict);
    let invalid = || AnnotError::Invalid("The rectangle appearance cannot be rounded or rotated.".into());
    let angle = orientation(doc, dict).filter(|[angle, _]| *angle != 0.);
    // Baya PDF uses the annotation rectangle as both the drawing box and form /BBox.
    // Build in the centered, unrotated frame, then turn the appearance as a whole.
    if let Some(rotation) = angle {
        let reference = reference.ok_or_else(invalid)?;
        let outer = crate::stamp_preview::annotation_bounds(doc, dict).ok_or_else(invalid)?;
        let local = local_rect(outer, rotation);
        doc.update_dict(reference, |d| d.set(b"Rect".to_vec(), Object::Array(local.map(Object::Real).into())))?;
        baya_pdf_annot::set_appearance(doc, reference)?;
        doc.update_dict(reference, |d| d.set(b"Rect".to_vec(), Object::Array(outer.map(Object::Real).into())))?;
    } else if radius == 0. {
        return Ok(());
    }
    let object = entry(doc, page, index).ok_or_else(invalid)?.1;
    let reference = object.as_dict().and_then(|d| d.get(b"AP")).and_then(Object::as_dict).and_then(|ap| ap.reference(b"N")).ok_or_else(invalid)?;
    let normal = doc.get(reference);
    let Object::Stream(form) = normal.as_ref() else { return Err(invalid()) };
    let bytes = form.decoded()?;
    let mut rounded = false;
    let mut output = Vec::with_capacity(bytes.len());
    for op in craft_pdf::cos::content::ops(&bytes) {
        if op.is("re")
            && let [Some(x), Some(y), Some(w), Some(h)] = std::array::from_fn(|i| op.operands.get(i).and_then(Object::as_f64))
        {
            let rect = [x, y, x + w, y + h];
            let radius = clamp_radius(radius, rect);
            if radius > 0. {
                rounded = true;
                draw_path(rect, radius, squircle, &mut output);
                continue;
            }
        }
        craft_pdf::cos::content::write_op(&op, &mut output);
    }
    if radius > 0. && !rounded && craft_pdf::cos::content::ops(&bytes).any(|op| op.is("c")) {
        // Cloud borders are supplied as their own cubic paths.
        return Err(invalid());
    }
    if rounded || angle.is_some() {
        let mut form_dict = form.dict.clone();
        if let Some([angle, _]) = angle {
            let [l, b, r, t] = crate::stamp_preview::annotation_bounds(doc, dict).ok_or_else(invalid)?;
            let (x, y) = (l.midpoint(r), b.midpoint(t));
            let (s, c) = angle.to_radians().sin_cos();
            let matrix = [c, -s, s, c, x - c * x - s * y, y + s * x - c * y];
            form_dict.set(b"Matrix".to_vec(), Object::Array(matrix.map(Object::Real).into()));
        }
        doc.set(reference, Object::Stream(Stream::flate(form_dict, if rounded { &output } else { &bytes })));
    }

    Ok(())
}

fn draw_path([left, bottom, right, top]: [f64; 4], radius: f64, squircle: bool, out: &mut Vec<u8>) {
    use std::io::Write as _;
    let segments = rectangle_corner_profile(squircle, radius, (right - left).min(top - bottom) * 0.5);
    let _ = writeln!(out, "{:.5} {bottom:.5} m", left + radius);
    for ([x, y], [ax, ay], [bx, by]) in [
        ([right, bottom], [-1., 0.], [0., 1.]),
        ([right, top], [0., -1.], [-1., 0.]),
        ([left, top], [1., 0.], [0., -1.]),
        ([left, bottom], [0., 1.], [1., 0.]),
    ] {
        let map = |[u, v]: [f64; 2]| [x + radius * (ax * u + bx * v), y + radius * (ay * u + by * v)];
        let [px, py] = map([1., 0.]);
        let _ = writeln!(out, "{px:.5} {py:.5} l");
        for &segment in segments.iter() {
            let [[x1, y1], [x2, y2], [x3, y3]] = segment.map(map);
            let _ = writeln!(out, "{x1:.5} {y1:.5} {x2:.5} {y2:.5} {x3:.5} {y3:.5} c");
        }
    }
    let _ = writeln!(out, "h");
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Edit, Session, Style};

    #[test]
    fn corner_paths_are_monotone_tangent_and_match_their_equations() {
        for (squircle, ratio, power, limit) in
            [(false, 1., 2., 0.000_009), (true, 0.5, 4., 0.000_06), (true, 0.75, 3.2, 0.000_06), (true, 1., 2.4, 0.000_06)]
        {
            let segments = rectangle_corner_profile(squircle, ratio, 1.);
            let segments = segments.as_ref();
            assert_eq!(segments[0][0][1], 0., "the first handle follows the incoming edge");
            assert_eq!(segments[segments.len() - 1][1][0], 0., "the last handle follows the outgoing edge");
            if squircle {
                assert_eq!(segments[0][1][1], 0., "zero curvature at the incoming edge");
                assert_eq!(segments[segments.len() - 1][0][0], 0., "zero curvature at the outgoing edge");
            }
            let mut start = [1., 0.];
            let mut tangent: Option<[f64; 2]> = None;
            for &[cp1, cp2, end] in segments {
                if let Some([dx, dy]) = tangent {
                    let next = [cp1[0] - start[0], cp1[1] - start[1]];
                    let cross = dx * next[1] - dy * next[0];
                    assert!(cross.abs() < 1e-14, "the tangents must meet smoothly");
                }
                let [mut x0, mut y0] = start;
                for step in 1..=128 {
                    let t = f64::from(step) / 128.;
                    let u = 1. - t;
                    let [x, y] = [0, 1].map(|i| u.powi(3) * start[i] + 3. * u * u * t * cp1[i] + 3. * u * t * t * cp2[i] + t.powi(3) * end[i]);
                    assert!(x <= x0 && y >= y0, "the curve stays monotone");
                    let residual = ((1. - x).powf(power) + (1. - y).powf(power) - 1.).abs();
                    assert!(residual < limit, "n={power} at ({x}, {y}): {residual}");
                    (x0, y0) = (x, y);
                }
                tangent = Some([end[0] - cp2[0], end[1] - cp2[1]]);
                start = end;
            }
            assert_eq!(start, [0., 1.]);
        }
    }

    fn appearance(doc: &crate::Document, index: usize) -> (Vec<u8>, bool) {
        let cos = &doc.editor.as_ref().unwrap().cos;
        let (_, object) = entry(cos, 0, index).unwrap();
        let ap = cos.resolve(object.as_dict().unwrap().get(b"AP").unwrap());
        let normal = cos.resolve(ap.as_dict().unwrap().get(b"N").unwrap());
        let Object::Stream(form) = normal.as_ref() else { panic!("expected a form stream") };
        (form.decoded().unwrap(), form.dict.contains(b"Matrix"))
    }

    fn has_curve(doc: &crate::Document, index: usize) -> bool {
        let (bytes, _) = appearance(doc, index);
        craft_pdf::cos::content::ops(&bytes).any(|op| op.is("c"))
    }

    #[test]
    fn rounded_rectangle_survives_transform_restyle_lock_undo_and_reopen() {
        let mut session = Session::new();
        let bytes = session.create_blank(300., 400., 1).unwrap();
        let id = session.open_new("Rounded.pdf", bytes).unwrap();
        let annotation = NewAnnotation {
            page: 0,
            shape: Shape::Rectangle { rect: [50., 70., 150., 130.] },
            style: Style { width: 4., fill: Some([0., 1., 0.]), fill_opacity: Some(0.35), ..Style::default() },
            contents: "Room".into(),
            author: "Ada".into(),
        };
        session.apply(id, Edit::AddRoundedRectangle { annotation, radius: 20., squircle: true }).unwrap();
        let index = session.get(id).unwrap().info.annotations.iter().find(|a| a.subtype == "Square").unwrap().index;
        let doc = session.get(id).unwrap();
        assert_eq!(doc.rectangle_radius(0, index), Some(20.));
        assert!(doc.rectangle_squircle(0, index));
        assert!(has_curve(doc, index));
        let [l, b, r, t] = doc.rectangle_path_bounds(0, index).unwrap();
        assert!(!doc.annotation_drag_hit(0, index, [l, b], 0.));
        assert!(doc.annotation_drag_hit(0, index, [l + 20., b], 0.));
        assert!(doc.annotation_drag_hit(0, index, [l.midpoint(r), b.midpoint(t)], 0.));

        session.apply(id, Edit::ResizeAnnotation { page: 0, index, rect: [50., 70., 110., 98.] }).unwrap();
        let shrunk = session.get(id).unwrap();
        let [sl, sb, sr, st] = shrunk.rectangle_path_bounds(0, index).unwrap();
        assert_eq!(shrunk.rectangle_radius(0, index), Some((sr - sl).min(st - sb) / 2.));
        assert!(has_curve(shrunk, index));
        session.undo(id).unwrap();
        assert_eq!(session.get(id).unwrap().rectangle_radius(0, index), Some(20.));

        let aspect = (r - l + 4.) / (t - b + 4.);
        let (s, c) = 32.0f64.to_radians().sin_cos();
        let (hw, hh) = ((r - l + 4.) / 2., (t - b + 4.) / 2.);
        let (x, y) = (l.midpoint(r), b.midpoint(t));
        let (rw, rh) = (hw * c + hh * s, hw * s + hh * c);
        session.apply(id, Edit::TransformRectangle { page: 0, index, rect: [x - rw, y - rh, x + rw, y + rh], angle: 32., aspect }).unwrap();
        let doc = session.get(id).unwrap();
        assert_eq!(doc.rectangle_orientation(0, index), Some([32., aspect]));
        assert!(appearance(doc, index).1);
        let [l, b, r, t] = doc.rectangle_path_bounds(0, index).unwrap();
        let turned = |px, py| [x + c * (px - x) + s * (py - y), y - s * (px - x) + c * (py - y)];
        assert!(!doc.annotation_drag_hit(0, index, turned(l, b), 0.));
        assert!(doc.annotation_drag_hit(0, index, turned(r - 20., t), 0.));

        session
            .apply(id, Edit::StyleAnnotation { page: 0, index, color: Some([0.5, 0., 0.5]), opacity: None, width: Some(5.), endings: None })
            .unwrap();
        session.apply(id, Edit::MoveAnnotation { page: 0, index, dx: 15., dy: 12. }).unwrap();
        let doc = session.get(id).unwrap();
        assert_eq!(doc.comment_props(0, index).unwrap().fill_opacity, Some(0.35));
        assert!(has_curve(doc, index));
        assert_eq!(doc.rectangle_radius(0, index), Some(20.));
        assert!(doc.annotation_drag_hit(0, index, [x + 15., y + 12.], 0.));

        session.apply(id, Edit::SetRectangleRadius { page: 0, index, radius: 0., squircle: true }).unwrap();
        let doc = session.get(id).unwrap();
        assert_eq!(doc.rectangle_radius(0, index), Some(0.));
        assert!(doc.rectangle_squircle(0, index));
        assert!(appearance(doc, index).1);
        assert!(!has_curve(doc, index));
        session.undo(id).unwrap();
        assert!(has_curve(session.get(id).unwrap(), index));

        session.apply(id, Edit::LockAnnotation { page: 0, index, locked: true }).unwrap();
        assert!(session.apply(id, Edit::SetRectangleRadius { page: 0, index, radius: 6., squircle: false }).is_err());
        let mut reopened = Session::new();
        let saved = reopened.open("Rounded saved.pdf", None, session.save_bytes(id).unwrap(), None).unwrap();
        let doc = reopened.get(saved).unwrap();
        assert!(has_curve(doc, index));
        assert!(appearance(doc, index).1);
        assert_eq!(doc.rectangle_radius(0, index), Some(20.));
        assert_eq!(doc.info.annotations.iter().find(|a| a.index == index).unwrap().contents.as_deref(), Some("Room"));
        assert!(doc.comment_props(0, index).unwrap().locked);
    }

    #[test]
    fn rotated_rounded_rectangle_retains_its_pixels_when_flattened() {
        let mut session = Session::new();
        let bytes = session.create_blank(300., 400., 1).unwrap();
        let id = session.open_new("Flatten corners.pdf", bytes).unwrap();
        session
            .apply(
                id,
                Edit::AddRoundedRectangle {
                    annotation: NewAnnotation {
                        page: 0,
                        shape: Shape::Rectangle { rect: [50., 70., 150., 130.] },
                        style: Style { color: [0., 0., 1.], width: 4., fill: Some([0., 1., 0.]), ..Style::default() },
                        contents: String::new(),
                        author: String::new(),
                    },
                    radius: 20.,
                    squircle: true,
                },
            )
            .unwrap();
        let bounds = [100. - 80. / 2.0f64.sqrt(), 100. - 80. / 2.0f64.sqrt(), 100. + 80. / 2.0f64.sqrt(), 100. + 80. / 2.0f64.sqrt()];
        session.apply(id, Edit::TransformRectangle { page: 0, index: 0, rect: bounds, angle: 45., aspect: 5. / 3. }).unwrap();

        let render = |s: &Session| {
            let doc = s.get(id).unwrap();
            let mut renderer = baya_pdf_render::PageRenderer::new(doc.bytes.clone(), doc.config.clone());
            let page = renderer.render(baya_pdf_render::RenderRequest { page: 0, scale: 1., ..Default::default() });
            assert!(page.error.is_none(), "{:?}", page.error);
            page
        };
        let sample = |page: &baya_pdf_render::RenderedPage, x: u32, y: u32| {
            let offset = ((page.height - y) * page.width + x) as usize * 4;
            <[u8; 3]>::try_from(&page.rgba[offset..offset + 3]).unwrap()
        };
        let original = render(&session);
        assert_eq!(sample(&original, 100, 100), [0, 255, 0]);
        // The northwest/southeast diagonal follows its long axis.
        assert_eq!(sample(&original, 128, 72), [0, 255, 0]);
        assert_eq!(sample(&original, 72, 72), [255, 255, 255]);
        session.apply(id, Edit::Flatten { comments: true, fields: false }).unwrap();
        let flattened = render(&session);
        for p in [[100, 100], [128, 72], [72, 72], [139, 72], [45, 80]] {
            assert_eq!(sample(&original, p[0], p[1]), sample(&flattened, p[0], p[1]), "sample {p:?}");
        }
    }
}
