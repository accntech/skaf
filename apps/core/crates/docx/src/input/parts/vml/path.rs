//! Bounded point paths in legacy VML coordinate space.
use document::freeform::{FreePath, Freeform, MAX_PATHS, MAX_POINTS};

const MAX_INPUT: usize = 128 << 10;
const LIMIT: f64 = 1_000_000.;

pub(super) enum Failure {
    Invalid,
    Unsupported,
}

enum PathSupport {
    Polyline,
    ContainsCurve,
}

/// VML's omitted coordinates are zero. Every nonempty numeric token advances
/// the cursor, and every command consumes a bounded number of points.
fn coordinates(input: &[u8], values: &mut Vec<f64>) -> Result<(), Failure> {
    values.clear();
    let mut i = 0;
    let mut separator = true;
    while i < input.len() {
        match input[i] {
            b',' => {
                if separator {
                    values.push(0.);
                }
                separator = true;
                i += 1;
            }
            b' ' | b'\n' | b'\t' | b'\r' => i += 1,
            b'+' | b'-' | b'0'..=b'9' | b'.' => {
                let start = i;
                i += 1;
                while matches!(input.get(i), Some(b'0'..=b'9' | b'.')) {
                    i += 1;
                }
                let token = std::str::from_utf8(&input[start..i]).map_err(|_| Failure::Invalid)?;
                let x = token.parse::<f64>().map_err(|_| Failure::Invalid)?;
                if !x.is_finite() {
                    return Err(Failure::Invalid);
                }
                values.push(x.clamp(-LIMIT, LIMIT));
                separator = false;
            }
            _ => return Err(Failure::Invalid),
        }
        if values.len() > MAX_POINTS * 2 {
            return Err(Failure::Invalid);
        }
    }
    if separator && values.last().is_some() {
        values.push(0.);
    }
    Ok(())
}

pub(super) struct ShapePath {
    pub path: Freeform,
    pub fill: bool,
    pub stroke: bool,
}

pub(super) fn decode(raw: &str, origin: (f32, f32), space: (f32, f32)) -> Result<ShapePath, Failure> {
    if raw.len() > MAX_INPUT || !raw.is_ascii() {
        return Err(Failure::Invalid);
    }
    if raw.contains(['@', '#']) {
        // Formula and adjustment references need the preset evaluator.
        return Err(Failure::Unsupported);
    }
    let mut output = Freeform { w: space.0.clamp(1., LIMIT as f32), h: space.1.clamp(1., LIMIT as f32), ..Default::default() };
    let mut current = FreePath::default();
    let mut cursor = [0., 0.];
    let (mut fill, mut stroke) = (true, true);
    let mut remaining = MAX_POINTS;
    let mut support = PathSupport::Polyline;
    let mut pos = 0;
    let mut points = Vec::new();
    let mut flush = |path: &mut FreePath| {
        if path.pts.len() >= 2 {
            if output.paths.len() >= MAX_PATHS {
                return Err(Failure::Invalid);
            }
            output.paths.push(std::mem::take(path));
        } else {
            path.pts.clear();
            path.closed = false;
        }
        Ok(())
    };
    while pos < raw.len() {
        let bytes = raw.as_bytes();
        if bytes[pos].is_ascii_whitespace() {
            pos += 1;
            continue;
        }
        let start = pos;
        pos += 1;
        let first = bytes[start].to_ascii_lowercase();
        let second = bytes.get(pos).map(u8::to_ascii_lowercase);
        let operator = if matches!(
            (first, second),
            (b'n', Some(b'f' | b's')) | (b'a', Some(b'r' | b't' | b'e' | b'l')) | (b'w', Some(b'a' | b'r')) | (b'q', Some(b'b' | b'x' | b'y'))
        ) {
            pos += 1;
            (first, second)
        } else {
            (first, None)
        };
        let start = pos;
        while pos < bytes.len() && !bytes[pos].is_ascii_alphabetic() {
            pos += 1;
        }
        coordinates(&bytes[start..pos], &mut points)?;
        if operator == (b'n', Some(b'f')) && points.is_empty() {
            fill = false;
            continue;
        }
        if operator == (b'n', Some(b's')) && points.is_empty() {
            stroke = false;
            continue;
        }
        if operator == (b'e', None) && points.is_empty() {
            flush(&mut current)?;
            continue;
        }
        if operator == (b'x', None) && points.is_empty() {
            if current.pts.len() >= 2 {
                current.closed = true;
            }
            continue;
        }
        if operator == (b'm', None) || operator == (b't', None) {
            if points.is_empty() {
                points.extend([0., 0.]);
            }
            flush(&mut current)?;
        }
        let relative = operator == (b't', None) || operator == (b'r', None);
        match operator {
            (b'm' | b'l' | b't' | b'r', None) if !points.is_empty() && points.len() % 2 == 0 => {
                for pair in points.as_chunks::<2>().0 {
                    for axis in 0..2 {
                        cursor[axis] = (pair[axis] + if relative { cursor[axis] } else { 0. }).clamp(-LIMIT, LIMIT);
                    }
                    remaining = remaining.checked_sub(1).ok_or(Failure::Invalid)?;
                    current.pts.push([
                        (cursor[0] - f64::from(origin.0)).clamp(-LIMIT, LIMIT) as f32,
                        (cursor[1] - f64::from(origin.1)).clamp(-LIMIT, LIMIT) as f32,
                    ]);
                }
            }
            (b'c' | b'v', None) | (b'a', Some(b'e' | b'l')) if !points.is_empty() && points.len() % 6 == 0 => support = PathSupport::ContainsCurve,
            (b'a', Some(b'r' | b't')) | (b'w', Some(b'a' | b'r')) if !points.is_empty() && points.len() % 8 == 0 => {
                support = PathSupport::ContainsCurve
            }
            (b'q', Some(b'b')) if !points.is_empty() && points.len() % 4 == 0 => support = PathSupport::ContainsCurve,
            (b'q', Some(b'x' | b'y')) if !points.is_empty() && points.len() % 2 == 0 => support = PathSupport::ContainsCurve,
            _ => return Err(Failure::Invalid),
        }
    }
    flush(&mut current)?;
    match support {
        PathSupport::ContainsCurve => Err(Failure::Unsupported),
        PathSupport::Polyline if output.paths.is_empty() => Err(Failure::Invalid),
        PathSupport::Polyline => Ok(ShapePath { path: output, fill, stroke }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn relative_and_omitted_coordinates_stay_in_their_declared_space() {
        let parsed = decode("t100,100r100,0,0,100nfx e", (100., 100.), (200., 100.)).ok().unwrap();
        assert!(!parsed.fill && parsed.stroke);
        assert_eq!(parsed.path.paths[0], FreePath { pts: vec![[0., 0.], [100., 0.], [100., 100.]], closed: true });
        let parsed = decode("m,500l1000,500xe", (0., 0.), (1000., 1000.)).ok().unwrap();
        assert_eq!(parsed.path.paths[0].pts, [[0., 500.], [1000., 500.]]);
        assert!(matches!(decode("m0,0l1,1c1,2", (0., 0.), (1., 1.)), Err(Failure::Invalid)));
        assert!(matches!(decode("m#0,@1l10,10", (0., 0.), (1., 1.)), Err(Failure::Unsupported)));
    }
}
