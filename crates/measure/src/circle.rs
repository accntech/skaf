//! Circle fitting for radius and diameter dimensions.

use crate::{Kind, MAX_COORD, Point, Reading, Result, Scale, distance, format_value, invalid};
use craft_pdf::cos::{Dict, Document, ObjRef, Object};
use serde::Serialize;

const GEOMETRIC_STEPS: usize = 24;
const EIGEN_STEPS: usize = 32;
const LEADER_TOLERANCE: f64 = 1e-3;

#[cfg(test)]
thread_local! {
    pub(crate) static FITS_RUN: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

pub(crate) fn fit_work(n: usize) -> usize {
    n.saturating_mul((GEOMETRIC_STEPS + 4) * 2)
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
pub struct Circle {
    pub center: Point,
    pub radius: f64,
    pub residual: f64,
}

/// Fits a circle in local normalized coordinates, skipping nonfinite picks.
/// The initial Taubin fit is a three-variable symmetric eigensystem. Radial
/// refinement profiles out the radius and solves only for the center.
pub fn fit(points: &[Point]) -> Option<Circle> {
    #[cfg(test)]
    FITS_RUN.with(|n| n.set(n.get() + 1));
    let cloud = Cloud::new(points)?;
    let mut center = cloud.initial()?;
    let mut fit = cloud.evaluate(center)?;
    let mut damping = 1e-8;
    for _ in 0..GEOMETRIC_STEPS {
        let [xx, xy, yy] = fit.hessian;
        let [gx, gy] = fit.gradient;
        let xx = xx + damping;
        let yy = yy + damping;
        let determinant = xx * yy - xy * xy;
        if determinant <= 0.0 {
            break;
        }
        let step = [(yy * gx - xy * gy) / determinant, (xx * gy - xy * gx) / determinant];
        if step[0].abs().max(step[1].abs()) <= 1e-13 {
            break;
        }
        let candidate = [center[0] - step[0], center[1] - step[1]];
        if let Some(next) = cloud.evaluate(candidate).filter(|next| next.error < fit.error) {
            center = candidate;
            fit = next;
            damping *= 0.25;
        } else {
            damping *= 8.0;
        }
    }
    let center = std::array::from_fn(|i| center[i].mul_add(cloud.span, cloud.origin[i]));
    let radius = fit.radius * cloud.span;
    let residual = fit.error.sqrt() * cloud.span;
    let in_bounds = radius.is_finite() && radius > 0.0 && residual.is_finite() && center.iter().all(|x| x.abs() + radius <= MAX_COORD);
    in_bounds.then_some(Circle { center, radius, residual })
}

struct Cloud<'a> {
    points: &'a [Point],
    origin: Point,
    span: f64,
    count: f64,
}

fn finite_points(points: &[Point]) -> impl Iterator<Item = Point> + '_ {
    points.iter().copied().filter(|p| p.iter().all(|x| x.is_finite()))
}

impl<'a> Cloud<'a> {
    fn new(points: &'a [Point]) -> Option<Self> {
        let mut origin = [0.0; 2];
        let mut count = 0.0;
        for p in finite_points(points) {
            if p.iter().any(|x| x.abs() > MAX_COORD) {
                return None;
            }
            count += 1.0;
            for i in 0..2 {
                origin[i] += (p[i] - origin[i]) / count;
            }
        }
        if count < 3.0 {
            return None;
        }
        let span = finite_points(points).map(|p| (p[0] - origin[0]).abs().max((p[1] - origin[1]).abs())).reduce(f64::max)?;
        (span > 0.0).then_some(Self { origin, span, points, count })
    }

    fn local(&self) -> impl Iterator<Item = Point> + '_ {
        finite_points(self.points).map(|p| [(p[0] - self.origin[0]) / self.span, (p[1] - self.origin[1]) / self.span])
    }

    fn initial(&self) -> Option<Point> {
        let moment = self.local().map(|[x, y]| x * x + y * y).sum::<f64>() / self.count;
        let square_scale = 0.5 / moment.sqrt();
        let mut covariance = [[0.0; 3]; 3];
        for [x, y] in self.local() {
            let v = [(x * x + y * y - moment) * square_scale, x, y];
            for i in 0..3 {
                for j in 0..=i {
                    covariance[i][j] += v[i] * v[j];
                }
            }
        }
        let [_, [_, xx, _], [_, xy, yy]] = covariance;
        if xx * yy - xy * xy <= 1e-12 * (xx + yy).powi(2) {
            return None;
        }
        for i in 0..3 {
            for j in 0..i {
                covariance[j][i] = covariance[i][j];
            }
        }
        let [a, b, c] = least_eigenvector(covariance);
        let divisor = 2.0 * a * square_scale;
        if divisor.abs() < 1e-15 {
            return None;
        }
        Some([-b / divisor, -c / divisor])
    }

    fn evaluate(&self, center: Point) -> Option<Radial> {
        let mut mean = [0.0; 3];
        let mut moments = [[0.0; 3]; 3];
        let mut n = 0.0;
        for [x, y] in self.local() {
            let [u, v] = [center[0] - x, center[1] - y];
            let d = u.hypot(v);
            if !d.is_finite() {
                return None;
            }
            let value = if d > 0.0 { [u / d, v / d, d] } else { [0.0; 3] };
            n += 1.0;
            let delta: [f64; 3] = std::array::from_fn(|i| value[i] - mean[i]);
            for (avg, change) in mean.iter_mut().zip(delta) {
                *avg += change / n;
            }
            for i in 0..3 {
                for j in 0..=i {
                    moments[i][j] += delta[j] * (value[i] - mean[i]);
                }
            }
        }
        let [[xx, _, _], [xy, yy, _], [gx, gy, err]] = moments;
        Some(Radial { radius: mean[2], error: (err / n).max(0.0), gradient: [gx / n, gy / n], hessian: [xx / n, xy / n, yy / n] })
    }
}

struct Radial {
    radius: f64,
    error: f64,
    gradient: Point,
    hessian: [f64; 3],
}

fn least_eigenvector(mut a: [[f64; 3]; 3]) -> [f64; 3] {
    let mut vectors = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];
    for _ in 0..EIGEN_STEPS {
        let mut p = 0;
        let mut q = 1;
        for [i, j] in [[0, 2], [1, 2]] {
            if a[i][j].abs() > a[p][q].abs() {
                p = i;
                q = j;
            }
        }
        let cross = a[p][q];
        if cross.abs() < 1e-15 * (a[0][0].abs() + a[1][1].abs() + a[2][2].abs()) {
            break;
        }
        let phi = 0.5 * (2.0 * cross).atan2(a[q][q] - a[p][p]);
        let (s, c) = phi.sin_cos();
        let r = 3 - p - q;
        let delta = 2.0 * c * s * cross;
        let (pp, qq) = (a[p][p], a[q][q]);
        a[p][p] = c * c * pp + s * s * qq - delta;
        a[q][q] = s * s * pp + c * c * qq + delta;
        a[p][q] = 0.0;
        a[q][p] = 0.0;
        let (rp, rq) = (a[r][p], a[r][q]);
        a[r][p] = c * rp - s * rq;
        a[p][r] = a[r][p];
        a[r][q] = s * rp + c * rq;
        a[q][r] = a[r][q];
        for row in &mut vectors {
            let (u, v) = (row[p], row[q]);
            row[p] = c * u - s * v;
            row[q] = s * u + c * v;
        }
    }
    let mut least = 0;
    for i in 1..3 {
        if a[i][i] < a[least][least] {
            least = i;
        }
    }
    vectors.map(|row| row[least])
}

#[cfg(test)]
#[path = "circle_legacy_tests.rs"]
mod reference;
#[cfg(test)]
use reference::{moments, rms, taubin};

pub(crate) fn is_circular(kind: Kind) -> bool {
    matches!(kind, Kind::Radius | Kind::Diameter)
}

pub(crate) fn fit_or_err(points: &[Point]) -> Result<Circle> {
    fit(points).ok_or_else(|| invalid("a radius or diameter needs at least three points on a circle, not all on one line"))
}

pub(crate) fn leader(kind: Kind, c: &Circle) -> (Point, Point) {
    let [x, y] = c.center;
    let radial = [x + c.radius, y];
    let start = if kind == Kind::Diameter { [x - c.radius, y] } else { c.center };
    (start, radial)
}

pub(crate) fn reading(kind: Kind, points: &[Point], scale: &Scale) -> Result<Reading> {
    let x = scale.x;
    let y = scale.y;
    if (x - y).abs() > x.abs().max(y.abs()) * 1e-9 {
        return Err(invalid("a radius or diameter needs the same scale along X and Y"));
    }
    let fitted = fit_or_err(points)?;
    let (width, prefix) = if kind == Kind::Diameter { (2.0, "Ø") } else { (1.0, "R") };
    let value = (width * fitted.radius) * (x * scale.distance_factor);
    if !value.is_finite() {
        return Err(invalid("measurement overflows its scale"));
    }
    let display = format_value(scale, value, false);
    Ok(Reading {
        kind,
        value,
        unit: scale.unit.clone(),
        label: format!("{prefix} {display}"),
        delta_x: value,
        delta_y: 0.0,
        angle: 0.0,
        length: value,
        area: 0.0,
        circle: Some(fitted),
    })
}

pub(crate) type Fits = std::collections::HashMap<ObjRef, Option<Circle>>;

pub(crate) fn saved_kind(doc: &Document, d: &Dict, cache: &mut Fits, work: &mut usize, limit: usize) -> Option<Kind> {
    Some(saved_circle(doc, d, cache, work, limit)?.0)
}

pub(crate) fn saved_circle(doc: &Document, d: &Dict, cache: &mut Fits, work: &mut usize, limit: usize) -> Option<(Kind, Circle)> {
    let kind = Kind::from_name(&crate::text(doc, d, b"Subj")).filter(|k| is_circular(*k))?;
    let source = d.get(b"PCMeasurePoints")?;
    let id = source.as_ref();
    let result = match id.and_then(|id| cache.get(&id)) {
        Some(value) => *value,
        None => {
            let object = doc.resolve(source);
            let count = object.as_array().map_or(1, |list| (list.len() / 2).clamp(1, crate::MAX_POINTS));
            *work = work.saturating_add(fit_work(count));
            if *work > limit {
                return None;
            }
            let value = parse_points(doc, &object).and_then(|points| fit(&points));
            if let Some(id) = id {
                cache.insert(id, value);
            }
            value
        }
    }?;
    let ends = numbers(doc, d, b"L")?;
    let [actual_a, actual_b] = ends.as_slice() else { return None };
    let (a, b) = leader(kind, &result);
    if distance(a, *actual_a) > LEADER_TOLERANCE
        || distance(b, *actual_b) > LEADER_TOLERANCE
        || ![actual_a, actual_b].into_iter().flatten().all(|p| p.is_finite())
    {
        return None;
    }
    Some((kind, result))
}

fn numbers(doc: &Document, d: &Dict, key: &[u8]) -> Option<Vec<Point>> {
    let resolved = doc.resolve(d.get(key)?);
    parse_points(doc, &resolved)
}

fn parse_points(doc: &Document, o: &Object) -> Option<Vec<Point>> {
    let array = o.as_array()?;
    let (pairs, tail) = array.as_chunks::<2>();
    if !tail.is_empty() || pairs.len() > crate::MAX_POINTS {
        return None;
    }
    pairs.iter().map(|[x, y]| Some([doc.resolve(x).as_f64()?, doc.resolve(y).as_f64()?])).collect()
}

pub(crate) fn points_object(points: &[Point]) -> Object {
    crate::nums(points.iter().flat_map(|&[x, y]| [x, y]))
}

#[cfg(test)]
#[path = "circle_tests.rs"]
mod tests;
