//! Convert numeric DrawingML custom paths into editable local coordinates.
use super::{El, Pair, attrs, formatting};
use skaf_docs_model::{
    freeform::{FreePath, Freeform, MAX_CURVE_SEGMENTS, MAX_PATHS, MAX_POINTS},
    graphic::PathSeg,
};

fn vertex(el: &El, grid: Pair, frame: Pair) -> Option<[f32; 2]> {
    if !el.is("a:pt") {
        return None;
    }
    formatting::leaf(el, &["x", "y"])?;
    let axis = |tag, original: f32, extent: f32| {
        let position = el.attr(tag)?.parse::<i64>().ok()? as f32 / original * extent;
        (-1_000_000. ..=1_000_000.).contains(&position).then_some(position)
    };
    Some([axis("x", grid.0, frame.0)?, axis("y", grid.1, frame.1)?])
}

fn path(el: &El, frame: Pair, room: &mut usize) -> Option<FreePath> {
    attrs(el, &["w", "h", "fill", "stroke", "extrusionOk"])?;
    let scale =
        |axis: &str, fallback: f32| el.attr(axis).map_or(Some(fallback.max(1.)), |n| n.parse::<u32>().ok().filter(|&n| n != 0).map(|n| n as f32));
    let grid = (scale("w", frame.0)?, scale("h", frame.1)?);
    let mut pts = Vec::new();
    let mut closed = false;
    for op in el.elements() {
        if !op.attrs.is_empty() || closed {
            return None;
        }
        let mut nodes = op.elements();
        match op.name.as_str() {
            "a:moveTo" | "a:lnTo" if pts.is_empty() == op.is("a:moveTo") => {
                *room = room.checked_sub(1)?;
                pts.push(vertex(nodes.next()?, grid, frame)?);
            }
            "a:cubicBezTo" | "a:quadBezTo" => {
                let start = *pts.last()?;
                let c1 = vertex(nodes.next()?, grid, frame)?;
                let c2 = vertex(nodes.next()?, grid, frame)?;
                let cubic = op.is("a:cubicBezTo");
                let finish = if cubic { vertex(nodes.next()?, grid, frame)? } else { c2 };
                *room = room.checked_sub(16)?;
                for sample in 1..=16 {
                    let t = sample as f32 / 16.;
                    let u = 1. - t;
                    pts.push(std::array::from_fn(|i| {
                        if cubic {
                            u * u * u * start[i] + 3. * u * u * t * c1[i] + 3. * u * t * t * c2[i] + t * t * t * finish[i]
                        } else {
                            u * u * start[i] + 2. * u * t * c1[i] + t * t * finish[i]
                        }
                    }));
                }
            }
            "a:close" if pts.len() >= 2 => closed = true,
            _ => return None,
        }
        if nodes.next().is_some() {
            return None;
        }
    }
    if pts.len() < 2 {
        return None;
    }
    if pts.first() == pts.last() && pts.len() >= 3 {
        pts.pop();
        closed = true;
    }
    Some(FreePath { pts, closed })
}

fn curve(el: &El, frame: Pair) -> Option<Freeform> {
    attrs(el, &["w", "h", "fill", "stroke", "extrusionOk"])?;
    if el.attr("fill").is_some_and(|value| value != "norm") || el.attr("stroke") == Some("false") {
        return None;
    }
    let grid = (
        el.attr("w").map_or(Some(frame.0), |text| text.parse::<u64>().ok().map(|max| max as f32))?,
        el.attr("h").map_or(Some(frame.1), |text| text.parse::<u64>().ok().map(|max| max as f32))?,
    );
    if !(grid.0 > 0. && grid.1 > 0.) {
        return None;
    }
    let mut result = Vec::new();
    for op in el.elements() {
        if result.len() == MAX_CURVE_SEGMENTS || !op.attrs.is_empty() {
            return None;
        }
        let mut children = op.elements();
        let segment = match op.name.as_str() {
            "a:moveTo" | "a:lnTo" => {
                let [x, y] = vertex(children.next()?, grid, frame)?;
                if op.is("a:moveTo") { PathSeg::Move(x, y) } else { PathSeg::Line(x, y) }
            }
            "a:cubicBezTo" => {
                let [x, y] = vertex(children.next()?, grid, frame)?;
                let [u, v] = vertex(children.next()?, grid, frame)?;
                let [a, b] = vertex(children.next()?, grid, frame)?;
                PathSeg::Cubic(x, y, u, v, a, b)
            }
            "a:close" => PathSeg::Close,
            _ => return None,
        };
        if children.next().is_some() {
            return None;
        }
        result.push(segment);
    }
    Freeform::curve(frame.0, frame.1, result)
}

pub(super) fn read(root: &El, frame: Pair) -> Option<Freeform> {
    attrs(root, &[])?;
    let mut paths = Vec::new();
    let mut exact = None;
    let mut room = MAX_POINTS;
    for child in root.elements() {
        match child.name.as_str() {
            "a:avLst" | "a:gdLst" | "a:ahLst" | "a:cxnLst" => formatting::leaf(child, &[])?,
            "a:rect" => formatting::leaf(child, &["l", "t", "r", "b"])?,
            "a:pathLst" if paths.is_empty() && exact.is_none() && child.attrs.is_empty() => {
                let mut list = child.elements();
                if let Some(el) = list.next()
                    && el.is("a:path")
                    && list.next().is_none()
                    && (el.elements().any(|op| op.is("a:cubicBezTo")) || el.elements().filter(|op| op.is("a:moveTo")).take(2).count() > 1)
                    && let Some(form) = curve(el, frame)
                {
                    exact = Some(form);
                    continue;
                }
                for el in child.elements() {
                    if !el.is("a:path") || paths.len() == MAX_PATHS {
                        return None;
                    }
                    paths.push(path(el, frame, &mut room)?);
                }
            }
            _ => return None,
        }
    }
    exact.or_else(|| (!paths.is_empty()).then_some(Freeform { w: frame.0, h: frame.1, paths, ..Default::default() }))
}
