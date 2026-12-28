//! The non-text content under the regions: images, paths and shadings, and the placement of the
//! glyphs still shown, checked independently of the interpreter.

use std::collections::HashSet;
use std::rc::Rc;

use craft_pdf::cos::content::{Matrix, Op, contains, ops, overlaps};
use craft_pdf::cos::{Dict, Document, ObjRef, Object, Stream};

use super::extract::{appearance_matrix, bbox_of, matrix_of, page_content, res_dict, visit_appearances};
use super::util::{Ctx, image_codec};
use crate::verify::limits::{MAX_CLIP_SUBPATHS, MAX_DEPTH, MAX_GS_STACK, MAX_HOLES, MAX_PIXELS};

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(super) enum Finding {
    /// This many glyphs are placed inside the region.
    Text(usize),
    Image,
    Path,
    Shading,
    Missing,
    Unverifiable(&'static str),
}

#[derive(Clone)]
pub(super) struct Gs {
    pub(super) ctm: Matrix,
    /// Device-space boxes cut out of the clip (even-odd clips with a hole).
    pub(super) holes: Rc<Vec<[f64; 4]>>,
}

pub(super) struct Geo<'a> {
    pub(super) doc: &'a Document,
    pub(super) ctx: &'a Ctx,
    pub(super) regions: &'a [[f64; 4]],
    pub(super) found: Vec<(usize, Finding)>,
    /// What `found` already holds: each finding is recorded once per region, so a page that
    /// paints thousands of times cannot grow the report (or the memory) with repeats.
    reported: HashSet<(usize, Finding)>,
}

/// What still paints inside `regions` on a page of the output (the overlay boxes excepted):
/// images with pixels there, paths and shadings not clipped away from there.
pub(super) fn check_geometry(doc: &Document, page: &Dict, regions: &[[f64; 4]], ctx: &Ctx) -> Vec<(usize, Finding)> {
    let unverifiable = |why: &'static str| (0..regions.len()).map(|i| (i, Finding::Unverifiable(why))).collect();
    // The redaction boxes are painted on purpose.
    let Ok(data) = page_content(doc, page, ctx, true) else { return unverifiable("the page content can't be read in full") };
    let mut geo = Geo { doc, ctx, regions, found: Vec::new(), reported: HashSet::new() };
    let res = page.get(b"Resources").and_then(|r| doc.resolve(r).as_dict().cloned()).unwrap_or_default();
    geo.run(&data, &res, Matrix::IDENTITY, Rc::default(), 0);
    geo.appearances(page, &res);
    geo.found
}

impl Geo<'_> {
    /// Record a finding for region `i`, once: a page that paints over a region a thousand
    /// times is one finding, not a thousand.
    fn report(&mut self, i: usize, f: Finding) {
        if self.reported.insert((i, f.clone())) {
            self.found.push((i, f));
        }
    }

    /// The appearances of the annotations still on the page, checked like the page itself: their
    /// content is placed with the appearance matrix (ISO 32000-2 §12.5.5) and swept for images,
    /// paths and shadings under the regions. An appearance that has content but can't be placed
    /// makes every region unverifiable: the redaction refuses such documents, so one in the
    /// output means what it paints can't be vouched for.
    fn appearances(&mut self, page: &Dict, res: &Dict) {
        let doc = self.doc;
        for annotation in crate::annots_of(doc, page) {
            crate::read_value(doc, &annotation, |value| {
                let Some(annotation) = value.as_dict().filter(|annotation| annotation.name(b"Subtype") != Some(b"Redact")) else { return };
                let Some(appearance) = annotation.get(b"AP") else { return };
                let rect = crate::rect_of(doc, annotation.get(b"Rect"));
                let _: Result<(), std::convert::Infallible> = visit_appearances(doc, appearance, |stream, _| {
                    self.paint_appearance(stream, rect.as_ref(), res);
                    Ok(())
                });
            });
        }
    }

    fn paint_appearance(&mut self, stream: &Stream, rect: Option<&[f64; 4]>, parent: &Dict) {
        let Ok(data) = self.ctx.decode(self.doc, stream) else {
            self.unverifiable("an annotation appearance can't be read in full");
            return;
        };
        if data.is_empty() {
            return;
        }
        let Some(ctm) = rect.and_then(|rect| appearance_matrix(self.doc, stream, rect)) else {
            self.unverifiable("an annotation appearance can't be placed, so what it paints can't be checked");
            return;
        };
        if let Some(resources) = stream.dict.get(b"Resources") {
            crate::read_value(self.doc, resources, |resources| self.run(&data, resources.as_dict().unwrap_or(parent), ctm, Rc::default(), 1));
        } else {
            self.run(&data, parent, ctm, Rc::default(), 1);
        }
    }

    fn touching(&self, b: [f64; 4]) -> Vec<usize> {
        (0..self.regions.len()).filter(|&i| self.regions.get(i).is_some_and(|r| overlaps(*r, b, 0.0))).collect()
    }

    /// Does something painting over `within` reach region `i` through the clip? Only the part of
    /// the region the painting could touch has to be cut out.
    fn unclipped(&self, i: usize, within: [f64; 4], gs: &Gs) -> bool {
        let Some(region) = self.regions.get(i) else { return false };
        if gs.holes.is_empty() {
            return true;
        }
        let [left, bottom, right, top] = within;
        let reach = [region[0].max(left), region[1].max(bottom), region[2].min(right), region[3].min(top)];
        gs.holes.iter().all(|&hole| !contains(hole, reach, 0.01))
    }

    fn run(&mut self, data: &[u8], res: &Dict, ctm: Matrix, holes: Rc<Vec<[f64; 4]>>, depth: usize) {
        if depth > MAX_DEPTH {
            self.unverifiable("forms are nested too deep to check");
            return;
        }
        let xobjects = res_dict(self.doc, res, b"XObject");
        self.hidden_images(res, depth);
        let mut gs = Gs { ctm, holes };
        let mut stack = Vec::new();
        let mut path = DevicePath::default();
        for op in ops(data) {
            match op.op.as_slice() {
                b"m" | b"l" | b"c" | b"v" | b"y" | b"h" | b"re" | b"W" | b"W*" => {
                    path.extend(&op, &gs.ctm);
                    continue;
                }
                b"S" | b"s" | b"f" | b"F" | b"f*" | b"B" | b"B*" | b"b" | b"b*" | b"n" => {
                    self.paint_path(!op.is("n"), &mut gs, &path);
                }
                _ => {
                    if !self.paint_operator(&op, &mut gs, &mut stack, &xobjects, res, depth) {
                        return;
                    }
                }
            }
            path.reset();
        }
    }

    fn paint_operator(&mut self, op: &Op, gs: &mut Gs, stack: &mut Vec<Gs>, xobjects: &Dict, res: &Dict, depth: usize) -> bool {
        match op.op.as_slice() {
            b"q" if stack.len() >= MAX_GS_STACK => {
                self.unverifiable("the content stacks graphics states too deeply to check");
                return false;
            }
            b"q" => stack.push(gs.clone()),
            b"Q" => {
                if let Some(saved) = stack.pop() {
                    *gs = saved;
                }
            }
            b"cm" => {
                if let Some(matrix) = op.nums::<6>() {
                    gs.ctm = Matrix(matrix).then(&gs.ctm);
                }
            }
            b"sh" => {
                for index in 0..self.regions.len() {
                    if self.unclipped(index, [f64::MIN, f64::MIN, f64::MAX, f64::MAX], gs) {
                        self.report(index, Finding::Shading);
                    }
                }
            }
            b"BI" => {
                for index in self.touching(gs.ctm.bbox([0.0, 0.0, 1.0, 1.0])) {
                    self.report(index, Finding::Image);
                }
            }
            b"Do" => {
                if let Some(object) = op.last_name().and_then(|name| xobjects.get(name)) {
                    crate::read_value(self.doc, object, |value| {
                        let Object::Stream(stream) = value else { return };
                        match stream.dict.name(b"Subtype") {
                            Some(b"Image") => self.image(stream, &gs.ctm),
                            Some(b"Form") => self.form(stream, gs, res, depth),
                            _ => {}
                        }
                    });
                }
            }
            _ => {}
        }
        true
    }

    fn image(&mut self, image: &Stream, ctm: &Matrix) {
        let envelope = ctm.bbox([0.0, 0.0, 1.0, 1.0]);
        for (index, &region) in self.regions.iter().enumerate() {
            if !overlaps(region, envelope, 0.0) {
                continue;
            }
            let finding = match image_cleared(self.doc, self.ctx, image, ctm, region) {
                Ok(true) => continue,
                Ok(false) => Finding::Image,
                Err(()) => Finding::Unverifiable("an image under the region can't be inspected"),
            };
            self.report(index, finding);
        }
    }

    fn paint_path(&mut self, paints: bool, gs: &mut Gs, path: &DevicePath) {
        if let (true, Some(bounds)) = (paints, path.bounds) {
            for index in self.touching(bounds) {
                if self.unclipped(index, bounds, gs) {
                    self.report(index, Finding::Path);
                }
            }
        }
        if !path.even_odd || !(2..=MAX_CLIP_SUBPATHS).contains(&path.polygons.len()) {
            return;
        }
        let Some(boxes) = path.polygons.iter().map(|points| axis_aligned_rect(points)).collect::<Option<Vec<_>>>() else { return };
        let Some((outer, holes)) = boxes.split_first() else { return };
        if holes.iter().enumerate().any(|(i, a)| holes[i + 1..].iter().any(|b| overlaps(*a, *b, 0.0))) {
            return;
        }
        let cut: Vec<_> = self
            .regions
            .iter()
            .copied()
            .filter(|&region| contains(*outer, region, 0.0) && holes.iter().any(|&hole| contains(hole, region, 0.0)))
            .collect();
        if gs.holes.len() + cut.len() > MAX_HOLES {
            self.unverifiable("the content cuts clips with too many pieces to check");
        } else if !cut.is_empty() {
            Rc::make_mut(&mut gs.holes).extend(cut);
        }
    }

    fn unverifiable(&mut self, why: &'static str) {
        for i in 0..self.regions.len() {
            self.report(i, Finding::Unverifiable(why));
        }
    }

    fn form(&mut self, s: &Stream, gs: &Gs, parent: &Dict, depth: usize) {
        let (Ok(m), Ok(bbox)) = (matrix_of(self.doc, &s.dict), bbox_of(self.doc, &s.dict)) else {
            self.unverifiable("a form under the region has a malformed /Matrix or /BBox");
            return;
        };
        let fctm = m.then(&gs.ctm);
        if let Some(bb) = bbox
            && self.touching(fctm.bbox(bb)).is_empty()
        {
            return;
        }
        let Ok(data) = self.ctx.decode(self.doc, s) else {
            self.unverifiable("a form under the region can't be decoded in full");
            return;
        };
        if let Some(resources) = s.dict.get(b"Resources") {
            crate::read_value(self.doc, resources, |resources| {
                self.run(&data, resources.as_dict().unwrap_or(parent), fctm, gs.holes.clone(), depth + 1)
            });
        } else {
            self.run(&data, parent, fctm, gs.holes.clone(), depth + 1);
        }
    }

    /// Images drawn from tiling patterns, soft-mask groups and Type3 glyph procedures can't be
    /// placed or cleared by this check: if `res` reaches any, every region is unverifiable.
    fn hidden_images(&mut self, resources: &Dict, depth: usize) {
        let doc = self.doc;
        let mut visited = HashSet::new();
        for category in [b"Pattern".as_slice(), b"ExtGState", b"Font"] {
            let Some(entry) = resources.get(category) else { continue };
            crate::read_value(doc, entry, |entry| {
                for (_, item) in entry.as_dict().into_iter().flat_map(Dict::iter) {
                    match category {
                        b"Pattern" => self.unplaced_stream(item, resources, depth, &mut visited),
                        b"ExtGState" => crate::read_value(doc, item, |state| {
                            if let Some(mask) = state.as_dict().and_then(|state| state.get(b"SMask")) {
                                crate::read_value(doc, mask, |mask| {
                                    if let Object::Dict(mask) = mask
                                        && let Some(group) = mask.get(b"G")
                                    {
                                        self.unplaced_stream(group, resources, depth, &mut visited);
                                    }
                                });
                            }
                        }),
                        b"Font" => crate::read_value(doc, item, |value| {
                            let Some(font) = value.as_dict().filter(|font| font.name(b"Subtype") == Some(b"Type3")) else { return };
                            if let Some(programs) = font.get(b"CharProcs") {
                                crate::read_value(doc, programs, |programs| {
                                    for (_, glyph) in programs.as_dict().into_iter().flat_map(Dict::iter) {
                                        self.unplaced_stream(glyph, resources, depth, &mut visited);
                                    }
                                });
                            }
                        }),
                        _ => {}
                    }
                }
            });
        }
    }

    fn unplaced_stream(&mut self, input: &Object, resources: &Dict, depth: usize, visited: &mut HashSet<ObjRef>) {
        if input.as_ref().is_some_and(|reference| !visited.insert(reference)) {
            return;
        }
        let reach = crate::read_value(self.doc, input, |value| {
            let Object::Stream(stream) = value else { return Ok(false) };
            let mut active = HashSet::new();
            active.extend(input.as_ref());
            self.has_image(stream, resources, depth + 1, &mut active)
        });
        match reach {
            Ok(false) => {}
            Ok(true) => self.unverifiable("an image inside a pattern, soft mask or Type3 glyph can't be placed or cleared"),
            Err(()) => self.unverifiable("a pattern, soft mask or Type3 glyph can't be read in full"),
        }
    }

    /// Only active references are shared between recursive calls, so a reused form is still
    /// inspected when it draws through another caller's resources.
    fn has_image(&self, stream: &Stream, parent: &Dict, depth: usize, active: &mut HashSet<ObjRef>) -> Result<bool, ()> {
        if depth > MAX_DEPTH {
            return Err(());
        }
        let doc = self.doc;
        let bytes = self.ctx.decode(doc, stream)?;
        let mut inspect = |resources: &Dict| {
            let names = res_dict(doc, resources, b"XObject");
            let mut reader = ops(&bytes);
            for op in reader.by_ref() {
                if op.is("BI") {
                    return Ok(true);
                }
                let Some(entry) = op.last_name().filter(|_| op.is("Do")).and_then(|name| names.get(name)) else { continue };
                let found = crate::read_value(doc, entry, |value| {
                    let Object::Stream(nested) = value else { return Ok(false) };
                    match nested.dict.name(b"Subtype") {
                        Some(b"Image") => Ok(true),
                        Some(b"Form") => {
                            let id = entry.as_ref();
                            if id.is_some_and(|reference| !active.insert(reference)) {
                                return Ok(false);
                            }
                            let result = self.has_image(nested, resources, depth + 1, active);
                            if let Some(id) = id {
                                active.remove(&id);
                            }
                            result
                        }
                        _ => Ok(false),
                    }
                })?;
                if found {
                    return Ok(true);
                }
            }
            if reader.skipped() == 0 { Ok(false) } else { Err(()) }
        };
        if let Some(resources) = stream.dict.get(b"Resources") {
            crate::read_value(doc, resources, |resources| inspect(resources.as_dict().unwrap_or(parent)))
        } else {
            inspect(parent)
        }
    }
}

#[derive(Default)]
struct DevicePath {
    polygons: Vec<Vec<(f64, f64)>>,
    bounds: Option<[f64; 4]>,
    even_odd: bool,
}

impl DevicePath {
    fn reset(&mut self) {
        self.polygons.clear();
        self.bounds = None;
        self.even_odd = false;
    }

    fn extend(&mut self, op: &Op, ctm: &Matrix) {
        match op.op.as_slice() {
            b"m" => {
                if let Some(point) = op.nums::<2>() {
                    self.push(ctm, [point], true);
                }
            }
            b"l" => {
                if let Some(point) = op.nums::<2>() {
                    self.push(ctm, [point], false);
                }
            }
            b"c" => {
                if let Some([x0, y0, x1, y1, x2, y2]) = op.nums::<6>() {
                    self.push(ctm, [[x0, y0], [x1, y1], [x2, y2]], false);
                }
            }
            b"v" | b"y" => {
                if let Some([x0, y0, x1, y1]) = op.nums::<4>() {
                    self.push(ctm, [[x0, y0], [x1, y1]], false);
                }
            }
            b"re" => {
                if let Some([x, y, w, h]) = op.nums::<4>() {
                    self.push(ctm, [[x, y], [x + w, y], [x + w, y + h], [x, y + h]], true);
                }
            }
            b"W" => self.even_odd = false,
            b"W*" => self.even_odd = true,
            _ => {}
        }
    }

    fn push<const N: usize>(&mut self, ctm: &Matrix, points: [[f64; 2]; N], begins: bool) {
        if begins && self.polygons.len() <= MAX_CLIP_SUBPATHS {
            self.polygons.push(Vec::new());
        }
        let Some(polygon) = self.polygons.last_mut() else { return };
        for [x, y] in points {
            let (x, y) = ctm.apply(x, y);
            self.bounds = Some(match self.bounds {
                Some(b) => [b[0].min(x), b[1].min(y), b[2].max(x), b[3].max(y)],
                None => [x, y, x, y],
            });
            // More than five points cannot describe one of the simple rectangles we can
            // certify. Its bounds still contribute to the overpaint check.
            if polygon.len() < 6 {
                polygon.push((x, y));
            }
        }
    }
}

/// The axis-aligned rectangle a four-corner subpath draws, in device space: `None` for anything
/// else (open paths, more or fewer corners, skewed or rotated boxes, non-finite coordinates).
fn axis_aligned_rect(pts: &[(f64, f64)]) -> Option<[f64; 4]> {
    let corners = match pts {
        [first, _, _, _, last] if first == last => &pts[..4],
        _ => pts,
    };
    let [a, b, c, d] = corners else { return None };
    if !corners.iter().all(|&(x, y)| x.is_finite() && y.is_finite()) {
        return None;
    }
    let axis = |&(x0, y0): &(f64, f64), &(x1, y1): &(f64, f64)| match (x0 == x1, y0 == y1) {
        (true, false) => Some(true),
        (false, true) => Some(false),
        _ => None,
    };
    let first = axis(a, b)?;
    if axis(b, c)? == first || axis(c, d)? != first || axis(d, a)? == first {
        return None;
    }
    let [min_x, min_y, max_x, max_y] = [a.0.min(c.0), a.1.min(c.1), a.0.max(c.0), a.1.max(c.1)];
    (min_x < max_x && min_y < max_y).then_some([min_x, min_y, max_x, max_y])
}

/// Are the samples of image `s` whose centres fall in `region` all clear (zero; for image masks,
/// the sample that does not paint)? `Err` when the image can't be inspected.
#[allow(clippy::result_unit_err)]
pub(super) fn image_cleared(doc: &Document, ctx: &Ctx, s: &Stream, ctm: &Matrix, region: [f64; 4]) -> Result<bool, ()> {
    if image_codec(&s.dict) {
        return Ok(false);
    }
    let dimension = |name| usize::try_from(s.dict.int(name).ok_or(())?).map_err(|_| ()).and_then(|n| if n == 0 { Err(()) } else { Ok(n) });
    let (width, height) = (dimension(b"Width")?, dimension(b"Height")?);
    if (width as u64).saturating_mul(height as u64) > MAX_PIXELS {
        return Err(());
    }
    let (bits, background) = sample_layout(doc, &s.dict)?;
    let row_len = width.checked_mul(bits).ok_or(())?.div_ceil(8);
    let total = row_len.checked_mul(height).ok_or(())?;
    let decoded = ctx.decode(doc, s)?;
    let raster = decoded.get(..total).ok_or(())?;
    for (j, row) in raster.chunks_exact(row_len).enumerate() {
        let v = 1.0 - (j as f64 + 0.5) / height as f64;
        let (x0, y0) = ctm.apply(0.0, v);
        let (x1, y1) = ctm.apply(1.0, v);
        let row_envelope = [x0.min(x1) - 0.01, y0.min(y1) - 0.01, x0.max(x1) + 0.01, y0.max(y1) + 0.01];
        if !overlaps(region, row_envelope, 0.0) {
            continue;
        }
        for i in 0..width {
            // Test pixel centers on the rewritten page independently of the apply walk's
            // inverse span selection and its edge-overlap rule.
            let (x, y) = ctm.apply((i as f64 + 0.5) / width as f64, v);
            if x < region[0] || x > region[2] || y < region[1] || y > region[3] {
                continue;
            }
            let start = i * bits;
            let end = start + bits;
            let first = start / 8;
            let last = (end - 1) / 8;
            let samples = &row[first..=last];
            for (offset, &byte) in samples.iter().enumerate() {
                let mut mask = u8::MAX;
                if offset == 0 {
                    mask >>= start % 8;
                }
                if first + offset == last {
                    mask &= u8::MAX << ((8 - end % 8) % 8);
                }
                if (byte ^ background) & mask != 0 {
                    return Ok(false);
                }
            }
        }
    }
    Ok(true)
}

fn sample_layout(doc: &Document, d: &Dict) -> Result<(usize, u8), ()> {
    if matches!(d.get(b"ImageMask"), Some(Object::Bool(true))) {
        let inverted = d.get(b"Decode").is_some_and(|decode| {
            crate::read_value(doc, decode, |value| {
                value.as_array().and_then(|values| values.first()).is_some_and(|first| crate::read_value(doc, first, Object::as_f64) == Some(1.0))
            })
        });
        return Ok((1, if inverted { 0 } else { u8::MAX }));
    }
    let precision = usize::try_from(d.int(b"BitsPerComponent").ok_or(())?).map_err(|_| ())?;
    if !matches!(precision, 1 | 2 | 4 | 8 | 16) {
        return Err(());
    }
    let components = crate::read_value(doc, d.get(b"ColorSpace").ok_or(())?, |space| {
        let definition = space.as_array();
        let name = space.as_name().or_else(|| definition?.first()?.as_name())?;
        match name {
            b"DeviceGray" | b"G" | b"CalGray" | b"Indexed" | b"I" | b"Separation" => Some(1),
            b"DeviceRGB" | b"RGB" | b"CalRGB" | b"Lab" => Some(3),
            b"DeviceCMYK" | b"CMYK" => Some(4),
            b"DeviceN" => crate::read_value(doc, definition?.get(1)?, |value| value.as_array().map(|names| names.len())),
            b"ICCBased" => crate::read_value(doc, definition?.get(1)?, |value| match value {
                Object::Stream(icc) => usize::try_from(icc.dict.int(b"N")?).ok(),
                _ => None,
            }),
            _ => None,
        }
    })
    .filter(|components| (1..=32).contains(components))
    .ok_or(())?;
    Ok((precision * components, 0))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reused_pattern_follows_each_callers_resources() {
        let mut doc = Document::new_empty();
        let pattern = doc.add(Object::Stream(Stream::flate(Dict::new(), b"/Nested Do")));
        let form = doc.add(Object::Stream(Stream::flate(Dict::from_iter([(b"Subtype".to_vec(), Object::name("Form"))]), b"/Im Do")));
        let image = doc.add(Object::Stream(Stream::from_raw(Dict::from_iter([(b"Subtype".to_vec(), Object::name("Image"))]), vec![0])));
        let mut xobjects = Dict::from_iter([(b"Nested".to_vec(), Object::Ref(form))]);
        let patterns = Dict::from_iter([(b"Cell".to_vec(), Object::Ref(pattern))]);
        let mut resources = Dict::from_iter([(b"Pattern".to_vec(), Object::Dict(patterns)), (b"XObject".to_vec(), Object::Dict(xobjects.clone()))]);
        let ctx = Ctx::new(HashSet::new());
        let mut proof = Geo { doc: &doc, ctx: &ctx, regions: &[[0.0, 0.0, 1.0, 1.0]], found: Vec::new(), reported: HashSet::new() };
        proof.hidden_images(&resources, 0);
        assert!(proof.found.is_empty());
        xobjects.set(b"Im".to_vec(), Object::Ref(image));
        resources.set(b"XObject".to_vec(), Object::Dict(xobjects));
        proof.hidden_images(&resources, 0);
        assert!(matches!(proof.found.as_slice(), [(0, Finding::Unverifiable(_))]));
    }
}
