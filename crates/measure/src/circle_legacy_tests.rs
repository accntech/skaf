//! Reference calculations retained for numerical compatibility tests.
use super::{Point, distance};

const MIN_POINTS: usize = 3;
const SINGULAR: f64 = 1e-12;
const NEWTON_ITERS: usize = 40;

fn finite(points: &[Point]) -> impl Iterator<Item = &Point> {
    points.iter().filter(|p| p[0].is_finite() && p[1].is_finite())
}

/// Second and third moments of the points about their centroid.
#[derive(Clone, Copy)]
pub(super) struct Moments {
    pub(super) mean: Point,
    pub(super) uu: f64,
    pub(super) vv: f64,
    pub(super) uv: f64,
    pub(super) uz: f64,
    pub(super) vz: f64,
    pub(super) zz: f64,
}

pub(super) fn moments(points: &[Point]) -> Option<Moments> {
    let (mut n, mut sx, mut sy) = (0.0, 0.0, 0.0);
    for p in finite(points) {
        n += 1.0;
        sx += p[0];
        sy += p[1];
    }
    if n < MIN_POINTS as f64 {
        return None;
    }
    let mean = [sx / n, sy / n];
    let mut m = Moments { mean, uu: 0.0, vv: 0.0, uv: 0.0, uz: 0.0, vz: 0.0, zz: 0.0 };
    for p in finite(points) {
        let (u, v) = (p[0] - mean[0], p[1] - mean[1]);
        let z = u * u + v * v;
        m.uu += u * u;
        m.vv += v * v;
        m.uv += u * v;
        m.uz += u * z;
        m.vz += v * z;
        m.zz += z * z;
    }
    let m = Moments { uu: m.uu / n, vv: m.vv / n, uv: m.uv / n, uz: m.uz / n, vz: m.vz / n, zz: m.zz / n, ..m };
    [m.mean[0], m.mean[1], m.uu, m.vv, m.uv, m.uz, m.vz, m.zz].iter().all(|v| v.is_finite()).then_some(m)
}

/// Taubin's fit in Chernov's closed form: Newton's method from zero on the characteristic cubic,
/// then the centre from the 2×2 system.
pub(super) fn taubin(points: &[Point]) -> Option<(Point, f64)> {
    let m = moments(points)?;
    let mz = m.uu + m.vv;
    let cov = m.uu * m.vv - m.uv * m.uv;
    let var_z = m.zz - mz * mz;
    let a3 = 4.0 * mz;
    let a2 = -3.0 * mz * mz - m.zz;
    let a1 = var_z * mz + 4.0 * cov * mz - m.uz * m.uz - m.vz * m.vz;
    let a0 = m.uz * (m.uz * m.vv - m.vz * m.uv) + m.vz * (m.vz * m.uu - m.uz * m.uv) - var_z * cov;
    let (mut x, mut y) = (0.0f64, a0);
    for _ in 0..NEWTON_ITERS {
        let dy = a1 + x * (2.0 * a2 + x * 3.0 * a3);
        if dy == 0.0 || !dy.is_finite() {
            break;
        }
        let next = x - y / dy;
        if !next.is_finite() {
            return None;
        }
        if (next - x).abs() < f64::EPSILON * (1.0 + next.abs()) {
            x = next;
            break;
        }
        let y_next = a0 + next * (a1 + next * (a2 + next * a3));
        if y_next.abs() > y.abs() {
            break;
        }
        (x, y) = (next, y_next);
    }
    let det = x * x - x * mz + cov;
    if !det.is_finite() || det.abs() <= SINGULAR * mz * mz {
        return None;
    }
    let uc = (m.uz * (m.vv - x) - m.vz * m.uv) / det / 2.0;
    let vc = (m.vz * (m.uu - x) - m.uz * m.uv) / det / 2.0;
    let radius = (uc * uc + vc * vc + mz).sqrt();
    let center = [uc + m.mean[0], vc + m.mean[1]];
    (center[0].is_finite() && center[1].is_finite() && radius.is_finite()).then_some((center, radius))
}

pub(super) fn rms(points: &[Point], center: Point, radius: f64) -> Option<f64> {
    let (mut sum, mut n) = (0.0, 0usize);
    for p in finite(points) {
        let d = distance(*p, center) - radius;
        sum += d * d;
        n += 1;
    }
    let rms = (sum / n as f64).sqrt();
    (n >= MIN_POINTS && rms.is_finite()).then_some(rms)
}
