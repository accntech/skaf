//! Angle readings and their dimension arcs in PDF user space.

use crate::{Kind, Point, Reading, Result, Scale, check_points, distance, invalid};
use std::f64::consts::{PI, TAU};

pub const DEFAULT_ARC_FRACTION: f64 = 0.5;
pub const MIN_ARC_RADIUS: f64 = 20.0;
pub const MIN_DEGREES: f64 = 0.05;
pub const KIND_KEY: &[u8] = b"PCMeasureKind";
pub const KIND_VALUE: &str = "Angle";

const MIN_ARM: f64 = 1e-6;

pub(crate) fn arms(points: &[Point]) -> Result<(Point, Point, Point)> {
    let [a, apex, b, ..] = points else { return Err(invalid("an angle needs three points: arm, apex, arm")) };
    let ray = |end: &Point| {
        let [dx, dy] = [end[0] - apex[0], end[1] - apex[1]];
        let norm = dx.hypot(dy);
        if norm >= MIN_ARM && norm.is_finite() { Ok([dx / norm, dy / norm]) } else { Err(invalid("an angle's arms must not have zero length")) }
    };
    Ok((*apex, ray(a)?, ray(b)?))
}

pub fn degrees(points: &[Point]) -> Result<f64> {
    let (_, a, b) = arms(points)?;
    let cross = (a[0] * b[1] - a[1] * b[0]).abs();
    let dot = a[0] * b[0] + a[1] * b[1];
    Ok(cross.atan2(dot).to_degrees())
}

pub fn arc(a: Point, b: Point) -> (f64, f64) {
    let start = a[1].atan2(a[0]);
    let turn = (b[1].atan2(b[0]) - start).rem_euclid(TAU);
    (start, if turn > PI { turn - TAU } else { turn })
}

pub fn label(degrees: f64, scale: &Scale) -> String {
    let mut text = format!("{degrees:.1}");
    if let Some(style) = scale.formats.as_ref().and_then(|formats| formats.distance.first())
        && !matches!(style.decimal.as_str(), "" | ".")
        && let Some(mark) = text.find('.')
    {
        text.replace_range(mark..mark + 1, &style.decimal);
    }
    text.push('°');
    text
}

pub(crate) fn reading(points: &[Point], scale: &Scale) -> Result<Reading> {
    let value = degrees(points)?;
    Ok(Reading {
        kind: Kind::Angle,
        value,
        unit: "°".into(),
        label: label(value, scale),
        delta_x: 0.0,
        delta_y: 0.0,
        angle: value,
        length: 0.0,
        area: 0.0,
        circle: None,
    })
}

pub(crate) fn validate(points: &[Point]) -> Result<()> {
    check_points(points)?;
    if !matches!(points, [_, _, _] | [_, _, _, _]) {
        return Err(invalid("an angle needs arm, apex and arm points, and at most one point for its arc"));
    }
    arms(points)?;
    Ok(())
}

pub fn radius(points: &[Point]) -> Result<f64> {
    let [a, apex, b, rest @ ..] = points else { return Err(invalid("an angle needs three points: arm, apex, arm")) };
    let r = if let Some(p) = rest.first() {
        distance(*p, *apex)
    } else {
        let shortest = distance(*a, *apex).min(distance(*b, *apex));
        (shortest * DEFAULT_ARC_FRACTION).max(MIN_ARC_RADIUS)
    };
    if r.is_finite() && r >= MIN_ARM { Ok(r) } else { Err(invalid("an angle's arc radius must be positive")) }
}

pub fn path(points: &[Point]) -> Result<Vec<Point>> {
    validate(points)?;
    let (apex, a, b) = arms(points)?;
    let r = radius(points)?;
    let (_, sweep) = arc(a, b);
    let steps = (sweep.abs() * (60.0 / PI)).ceil().clamp(1.0, 60.0) as usize;
    let (sin, cos) = (-sweep / steps as f64).sin_cos();
    let mut path = Vec::with_capacity(steps + 5);
    path.extend_from_slice(&points[..3]);
    let mut ray = b;
    for i in 0..=steps {
        if i == steps {
            ray = a;
        }
        let next = [r.mul_add(ray[0], apex[0]), r.mul_add(ray[1], apex[1])];
        if path.last().is_none_or(|p| distance(*p, next) >= MIN_ARM) {
            path.push(next);
        }
        ray = [ray[0] * cos - ray[1] * sin, ray[0] * sin + ray[1] * cos];
    }
    if r > distance(apex, points[0]) && path.last().is_none_or(|p| distance(*p, points[0]) >= MIN_ARM) {
        path.push(points[0]);
    }
    check_points(&path)?;
    Ok(path)
}
