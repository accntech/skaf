use super::*;
use skaf_docs_model::{
    freeform::{Freeform, MAX_CURVE_SEGMENTS, MAX_PATHS, MAX_POINTS},
    graphic::PathSeg,
};

pub(super) fn write(xml: &mut Xml, geometry: &Freeform) -> bool {
    if (geometry.paths.is_empty() && geometry.curves.is_none())
        || geometry.paths.len() > MAX_PATHS
        || !finite_span((geometry.w, geometry.h))
        || geometry.w <= 0.
        || geometry.h <= 0.
    {
        return false;
    }
    let mut room = MAX_POINTS;
    xml.open("a:custGeom", &[]);
    for tag in ["a:avLst", "a:gdLst", "a:ahLst", "a:cxnLst"] {
        xml.empty(tag, &[]);
    }
    xml.empty("a:rect", &[("l", "0"), ("t", "0"), ("r", "r"), ("b", "b")]);
    xml.open("a:pathLst", &[]);
    if let Some(segments) = &geometry.curves {
        if !(2..=MAX_CURVE_SEGMENTS).contains(&segments.len()) || !geometry.paths.is_empty() {
            return false;
        }
        xml.tag("a:path").attr("w", units(geometry.w)).attr("h", units(geometry.h)).open();
        for &segment in segments.iter() {
            let (op, vertices, count) = match segment {
                PathSeg::Move(x, y) => ("a:moveTo", [(x, y), (0., 0.), (0., 0.)], 1),
                PathSeg::Line(x, y) => ("a:lnTo", [(x, y), (0., 0.), (0., 0.)], 1),
                PathSeg::Cubic(x, y, u, v, a, b) => ("a:cubicBezTo", [(x, y), (u, v), (a, b)], 3),
                PathSeg::Close => {
                    xml.empty("a:close", &[]);
                    continue;
                }
            };
            if !vertices[..count].iter().copied().all(finite_span) {
                return false;
            }
            xml.open(op, &[]);
            for &vertex in &vertices[..count] {
                point(xml, "a:pt", vertex);
            }
            xml.close();
        }
        xml.close();
    }
    for path in &geometry.paths {
        let Some(left) = room.checked_sub(path.pts.len()) else {
            return false;
        };
        room = left;
        if path.pts.len() < 2 {
            return false;
        }
        xml.tag("a:path").attr("w", units(geometry.w)).attr("h", units(geometry.h)).attr_opt("fill", (!path.closed).then_some("none")).open();
        for (index, &[x, y]) in path.pts.iter().enumerate() {
            if !finite_span((x, y)) {
                return false;
            }
            xml.open(if index == 0 { "a:moveTo" } else { "a:lnTo" }, &[]);
            point(xml, "a:pt", (x, y));
            xml.close();
        }
        if path.closed {
            xml.empty("a:close", &[]);
        }
        xml.close();
    }
    xml.close();
    xml.close();
    true
}
