//! Translate annotation coordinates to the persistent dimension schema.

use super::{MAX_LISTED_WORK, MAX_POINTS};
use crate::{Kind, Point, angle, circle, claimed_kind, nums, put};
use craft_pdf::cos::{Dict, Document, ObjRef, Object};

pub(super) struct Fitting {
    fits: circle::Fits,
    work: usize,
}

impl Fitting {
    pub(super) fn new() -> Self {
        Self { fits: circle::Fits::default(), work: 0 }
    }

    pub(super) fn spent(&self) -> bool {
        self.work > MAX_LISTED_WORK
    }
}

const SHAPE_KEYS: [&[u8]; 14] = [
    b"A",
    b"B",
    b"Constraint",
    b"Points",
    b"Closed",
    b"Area",
    b"Center",
    b"Radius",
    b"Residual",
    b"Diameter",
    b"Apex",
    b"DirA",
    b"DirB",
    b"ArcRadius",
];

pub(super) fn has_shape(dict: &Dict) -> bool {
    dict.iter().any(|(key, _)| SHAPE_KEYS.contains(&key.as_slice()))
}

enum Shape {
    Line(Point, Point),
    Path(Vec<f64>, bool),
    Angle { apex: Point, directions: [Point; 2], radius: f64 },
    Circle(circle::Circle, bool),
}

impl Shape {
    fn encode(self) -> Dict {
        let mut out = Dict::new();
        let variant = match self {
            Self::Line(a, b) => {
                put(&mut out, b"A", nums(a));
                put(&mut out, b"B", nums(b));
                put(&mut out, b"Constraint", Object::name("aligned"));
                "linear"
            }
            Self::Path(points, closes) => {
                put(&mut out, b"Points", nums(points));
                put(&mut out, b"Closed", Object::Bool(closes));
                if closes {
                    put(&mut out, b"Area", Object::Bool(true));
                }
                "perimeter"
            }
            Self::Angle { apex, directions: [a, b], radius } => {
                put(&mut out, b"Apex", nums(apex));
                put(&mut out, b"DirA", nums(a));
                put(&mut out, b"DirB", nums(b));
                put(&mut out, b"ArcRadius", Object::Real(radius));
                "angular"
            }
            Self::Circle(fit, diameter) => {
                put(&mut out, b"Center", nums(fit.center));
                put(&mut out, b"Radius", Object::Real(fit.radius));
                put(&mut out, b"Residual", Object::Real(fit.residual));
                put(&mut out, b"Diameter", Object::Bool(diameter));
                "circular"
            }
        };
        put(&mut out, b"Kind", Object::name(variant));
        out
    }
}

pub(super) fn geometry(doc: &Document, reference: ObjRef, budget: &mut Fitting) -> Option<Dict> {
    let annotation = doc.get(reference);
    let dict = annotation.as_dict()?;
    let kind = claimed_kind(doc, dict)?;
    let shape = match kind {
        Kind::Radius | Kind::Diameter => {
            let found = circle::saved_circle(doc, dict, &mut budget.fits, &mut budget.work, MAX_LISTED_WORK);
            if budget.spent() {
                return None;
            }
            if let Some((kind, fit)) = found { Shape::Circle(fit, kind == Kind::Diameter) } else { line(doc, dict)? }
        }
        Kind::Distance => line(doc, dict)?,
        Kind::Perimeter | Kind::Area => {
            let coords = values(doc, dict, b"Vertices")?;
            if coords.len() < 4 || !coords.len().is_multiple_of(2) {
                return None;
            }
            let closes = dict.get(b"Subtype").is_some_and(|o| doc.resolve(o).as_name() == Some(b"Polygon"));
            Shape::Path(coords, closes)
        }
        Kind::Angle => {
            let coords = values(doc, dict, b"Vertices")?;
            let points = coords.as_chunks::<2>().0;
            let slice = &points[..points.len().min(4)];
            let (apex, a, b) = angle::arms(slice).ok()?;
            let radius = angle::radius(slice).ok()?;
            Shape::Angle { apex, directions: [a, b], radius }
        }
    };
    Some(shape.encode())
}

fn line(doc: &Document, dict: &Dict) -> Option<Shape> {
    let coords = values(doc, dict, b"L")?;
    let [a, b, c, d, ..] = coords.as_slice() else { return None };
    Some(Shape::Line([*a, *b], [*c, *d]))
}

fn values(doc: &Document, dict: &Dict, field: &[u8]) -> Option<Vec<f64>> {
    let object = doc.resolve(dict.get(field)?);
    let items = object.as_array()?;
    if items.len() > MAX_POINTS * 2 {
        return None;
    }
    items.iter().map(|o| doc.resolve(o).as_f64().filter(|n| n.is_finite())).collect()
}
