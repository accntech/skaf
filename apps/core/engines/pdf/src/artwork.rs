//! Directly painted page vectors. Existing Form XObjects use the image inventory:
//! manipulating a Form's one invocation keeps its nested content and resources intact.

use std::ops::Range;

use craft_pdf::cos::content::{Matrix, Op, Pieces, serialize_ops};
use craft_pdf::cos::{DecodeBudget, Document as Cos, ObjRef, Object, Stream};
use edit::EditError;

use crate::{Document, guard};

const MAX_STREAMS: usize = 2_048;
const MAX_BYTES: usize = 48 * 1024 * 1024;
const MAX_OPERATORS: usize = 100_000;
const MAX_TARGETS: usize = 5_000;
const MAX_GRAPHICS_DEPTH: usize = 512;
const MAX_COORD: f64 = 1e9;
type Rect = [f64; 4];
type Point = [f64; 2];

/// A path painted directly in the page content. Its rectangle is in PDF user space.
/// Every invocation and every path has its own placement, even when the original stream is shared.
#[derive(Debug, Clone)]
pub struct VectorArtwork {
    pub index: usize,
    /// Index of the path paint operator in the page's joined content streams.
    pub paint_order: usize,
    pub rect: Rect,
    geometry: Geometry,
    clip_rect: Rect,
    fill: Option<FillRule>,
    stroke_radius: f64,
}

#[derive(Debug, Clone, Copy)]
enum FillRule {
    NonZero,
    EvenOdd,
}

#[derive(Debug, Default, Clone)]
struct Geometry {
    lines: Vec<Vec<Point>>,
}

impl Geometry {
    fn bounds(&self) -> Option<Rect> {
        let mut bounds: Option<Rect> = None;
        for [x, y] in self.lines.iter().flatten().copied() {
            if !valid_coordinate(x) || !valid_coordinate(y) {
                return None;
            }
            bounds = Some(match bounds {
                None => [x, y, x, y],
                Some([x0, y0, x1, y1]) => [x0.min(x), y0.min(y), x1.max(x), y1.max(y)],
            });
        }
        bounds
    }

    fn point(&self) -> Option<Point> {
        self.lines.last()?.last().copied()
    }

    fn start(&mut self, point: Point) {
        self.lines.push(vec![point]);
    }

    fn line(&mut self, point: Point) -> Option<()> {
        let line = self.lines.last_mut()?;
        line.push(point);
        Some(())
    }

    fn close(&mut self) -> Option<()> {
        let first = *self.lines.last()?.first()?;
        self.line(first)
    }

    fn op(&mut self, operation: &Op, matrix: Matrix) -> Option<()> {
        let point = |x, y| {
            let (x, y) = matrix.apply(x, y);
            [x, y]
        };
        match operation.op.as_slice() {
            b"m" => {
                let [x, y] = operation.nums()?;
                self.start(point(x, y));
            }
            b"l" => {
                let [x, y] = operation.nums()?;
                self.line(point(x, y))?;
            }
            b"re" => {
                let [x, y, width, height] = operation.nums()?;
                self.start(point(x, y));
                self.line(point(x + width, y))?;
                self.line(point(x + width, y + height))?;
                self.line(point(x, y + height))?;
                self.close()?;
            }
            b"h" => self.close()?,
            b"c" | b"v" | b"y" => {
                let start = self.point()?;
                let (first, second, end) = match operation.op.as_slice() {
                    b"c" => {
                        let [a, b, c, d, e, f] = operation.nums()?;
                        (point(a, b), point(c, d), point(e, f))
                    }
                    b"v" => {
                        let [c, d, e, f] = operation.nums()?;
                        (start, point(c, d), point(e, f))
                    }
                    _ => {
                        let [a, b, e, f] = operation.nums()?;
                        let end = point(e, f);
                        (point(a, b), end, end)
                    }
                };
                // The PDF keeps the real Bezier curve. Sampling here is for selection only.
                for n in 1..=16 {
                    let t = f64::from(n) / 16.;
                    let u = 1. - t;
                    self.line(std::array::from_fn(|i| {
                        u.powi(3) * start[i] + 3. * u * u * t * first[i] + 3. * u * t * t * second[i] + t.powi(3) * end[i]
                    }))?;
                }
            }
            _ => return None,
        }
        Some(())
    }

    fn winding(&self, point: Point) -> i32 {
        self.lines
            .iter()
            .filter(|line| line.len() > 2)
            .flat_map(|line| line.iter().zip(line.iter().cycle().skip(1)))
            .map(|(a, b)| {
                let cross = (b[0] - a[0]) * (point[1] - a[1]) - (b[1] - a[1]) * (point[0] - a[0]);
                if a[1] <= point[1] && b[1] > point[1] && cross > 0. {
                    1
                } else if b[1] <= point[1] && a[1] > point[1] && cross < 0. {
                    -1
                } else {
                    0
                }
            })
            .sum()
    }

    fn near_stroke(&self, point: Point, radius: f64) -> bool {
        self.lines.iter().flat_map(|line| line.windows(2)).any(|pair| {
            let [x0, y0] = pair[0];
            let [dx, dy] = [pair[1][0] - x0, pair[1][1] - y0];
            let [x, y] = [point[0] - x0, point[1] - y0];
            let square = dx * dx + dy * dy;
            let t = if square > 0. { ((x * dx + y * dy) / square).clamp(0., 1.) } else { 0. };
            (x - t * dx).hypot(y - t * dy) <= radius
        })
    }
}

impl VectorArtwork {
    /// Test the filled shape or its strokes with a screen-space margin converted to points.
    pub fn contains(&self, point: Point, margin: f64) -> bool {
        if !includes(self.clip_rect, point, 0.) || !includes(self.rect, point, margin) {
            return false;
        }
        let fill_hit = self.fill.is_some_and(|rule| {
            let winding = self.geometry.winding(point);
            match rule {
                FillRule::NonZero => winding != 0,
                FillRule::EvenOdd => winding % 2 != 0,
            }
        });
        fill_hit || (self.stroke_radius > 0. && self.geometry.near_stroke(point, self.stroke_radius + margin))
    }
}

fn includes(rect: Rect, [x, y]: Point, margin: f64) -> bool {
    rect[0] - margin <= x && x <= rect[2] + margin && rect[1] - margin <= y && y <= rect[3] + margin
}

fn intersection(a: Rect, b: Rect) -> Rect {
    [a[0].max(b[0]), a[1].max(b[1]), a[2].min(b[2]), a[3].min(b[3])]
}

fn valid_coordinate(value: f64) -> bool {
    value.is_finite() && value.abs() <= MAX_COORD
}

fn valid_rect(rect: Rect) -> bool {
    rect.iter().all(|&v| valid_coordinate(v)) && rect[2] - rect[0] > 0.0001 && rect[3] - rect[1] > 0.0001
}

struct Target {
    artwork: VectorArtwork,
    span: Range<usize>,
    matrix: Matrix,
}

#[derive(Clone, Copy)]
struct GraphicsState {
    matrix: Matrix,
    pen_width: f64,
    clip_rect: Rect,
}

pub(crate) struct PageStreams {
    page: ObjRef,
    refs: Vec<Object>,
    bytes: Vec<Vec<u8>>,
    pieces: Pieces,
    marked: Vec<bool>,
    clip_rect: Rect,
}

fn unsupported(reason: &str) -> EditError {
    EditError::Invalid(reason.into())
}

pub(crate) fn page_streams(doc: &Cos, page: usize) -> Result<PageStreams, EditError> {
    let page = model::pages(doc).into_iter().nth(page).ok_or(EditError::NoSuchPage(page))?;
    let refs = page.dict.get(b"Contents").map_or_else(Vec::new, |value| match doc.resolve(value).as_ref() {
        Object::Array(many) => many.clone(),
        _ => vec![value.clone()],
    });
    if refs.len() > MAX_STREAMS {
        return Err(unsupported("This page has too many content streams to edit."));
    }
    let mut remaining = MAX_BYTES;
    let mut budget = DecodeBudget::new(usize::MAX, 0);
    let mut bytes = Vec::with_capacity(refs.len());
    let mut marked = Vec::with_capacity(refs.len());
    for reference in &refs {
        let object = doc.resolve(reference);
        let Object::Stream(stream) = object.as_ref() else {
            return Err(unsupported("A page content stream is missing."));
        };
        let (data, damaged) = budget.decode_with_damage(doc, stream, remaining).map_err(|_| unsupported("The page content could not be decoded."))?;
        if damaged || data.len() > remaining {
            return Err(unsupported("The page content is damaged or too large to edit."));
        }
        remaining -= data.len();
        bytes.push(data);
        // Page numbers, watermarks and added text have their own metadata and controls.
        marked.push(stream.dict.get(b"PCMark").is_some() || stream.dict.get(b"PCAdded").is_some());
    }
    let clip_rect = page.crop(doc);
    let pieces = Pieces::join(&bytes);
    Ok(PageStreams { page: page.obj, refs, bytes, pieces, marked, clip_rect })
}

impl PageStreams {
    pub(crate) fn pieces(&self) -> &Pieces {
        &self.pieces
    }
    pub(crate) fn len(&self) -> usize {
        self.refs.len()
    }
    fn targets(&self) -> Result<Vec<Target>, EditError> {
        let pieces = &self.pieces;
        let mut parser = craft_pdf::cos::content::ops(pieces.data());
        let targets = inventory(parser.by_ref(), pieces, &self.marked, self.clip_rect)?;
        if parser.skipped() > 0 || parser.ambiguous_images() > 0 {
            return Err(unsupported("The page content is too complex or damaged to edit its vector artwork."));
        }
        Ok(targets)
    }

    fn target(&self, index: usize) -> Result<Target, EditError> {
        self.targets()?.into_iter().nth(index).ok_or_else(|| unsupported("Select the artwork again. The previous selection is unavailable."))
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ContentScope {
    Drawing,
    Text,
}

#[derive(PartialEq, Eq)]
enum PathPurpose {
    Artwork,
    Interrupted,
    Clip,
}

struct PathRun {
    start: usize,
    geometry: Geometry,
    purpose: PathPurpose,
}

impl PathRun {
    fn interrupt(&mut self) {
        if self.purpose == PathPurpose::Artwork {
            self.purpose = PathPurpose::Interrupted;
        }
    }

    fn append(&mut self, op: &Op, matrix: Matrix, scope: ContentScope) {
        if scope == ContentScope::Text || self.geometry.op(op, matrix).is_none() {
            self.interrupt();
        }
    }
}

#[derive(Default)]
enum PathConstruction {
    #[default]
    Empty,
    ClipAwaitingPath,
    Building(PathRun),
}

impl PathConstruction {
    fn append(&mut self, op: &Op, matrix: Matrix, scope: ContentScope) {
        let purpose = match self {
            Self::Building(run) => {
                run.append(op, matrix, scope);
                return;
            }
            Self::Empty => PathPurpose::Artwork,
            Self::ClipAwaitingPath => PathPurpose::Clip,
        };
        let mut run = PathRun { start: op.span.start, geometry: Geometry::default(), purpose };
        run.append(op, matrix, scope);
        *self = Self::Building(run);
    }

    fn mark_clip(&mut self) {
        match self {
            Self::Building(run) => run.purpose = PathPurpose::Clip,
            Self::Empty | Self::ClipAwaitingPath => *self = Self::ClipAwaitingPath,
        }
    }

    fn finish(&mut self, close: bool) -> Option<PathRun> {
        let Self::Building(mut run) = std::mem::take(self) else { return None };
        if close && run.geometry.close().is_none() {
            run.interrupt();
        }
        Some(run)
    }
}

fn inventory(ops: impl Iterator<Item = Op>, pieces: &Pieces, marked: &[bool], clip_rect: Rect) -> Result<Vec<Target>, EditError> {
    let mut graphics = GraphicsState { matrix: Matrix::IDENTITY, pen_width: 1., clip_rect };
    let mut stack = Vec::new();
    let mut scope = ContentScope::Drawing;
    let mut path = PathConstruction::Empty;
    let mut targets = Vec::new();
    for (order, op) in ops.enumerate() {
        if order >= MAX_OPERATORS {
            return Err(unsupported("This page has too many content operations to edit its vector artwork."));
        }
        let keyword = op.op.as_slice();
        if matches!(keyword, b"m" | b"l" | b"c" | b"v" | b"y" | b"re" | b"h") {
            path.append(&op, graphics.matrix, scope);
            continue;
        }
        if matches!(keyword, b"f" | b"F" | b"f*" | b"b" | b"b*" | b"B" | b"B*" | b"S" | b"s" | b"n") {
            if let Some(PathRun { start, geometry, purpose }) = path.finish(matches!(keyword, b"b" | b"b*" | b"s"))
                && let Some(bounds) = geometry.bounds()
            {
                if purpose == PathPurpose::Clip {
                    graphics.clip_rect = intersection(graphics.clip_rect, bounds);
                } else if purpose == PathPurpose::Artwork
                    && keyword != b"n"
                    && !marked[pieces.piece_of(start)..=pieces.piece_of(op.span.end.saturating_sub(1))].iter().any(|&m| m)
                    && stack.len() < MAX_GRAPHICS_DEPTH
                    && let Some(target) = path_target(geometry, bounds, graphics, keyword, start..op.span.end, targets.len(), order)
                {
                    targets.push(target);
                    if targets.len() >= MAX_TARGETS {
                        return Err(unsupported("This page has too many editable paths."));
                    }
                }
            }
            continue;
        }
        if let PathConstruction::Building(run) = &mut path
            && !matches!(keyword, b"W" | b"W*")
        {
            // A wrapped path cannot contain operators whose state later page objects use.
            run.interrupt();
        }
        match keyword {
            b"q" if stack.len() < MAX_GRAPHICS_DEPTH => stack.push(graphics),
            b"q" => return Err(unsupported("This page nests its graphics state too deeply.")),
            b"Q" => graphics = stack.pop().unwrap_or(graphics),
            b"cm" => {
                let transform = op.nums().map(Matrix).ok_or_else(|| unsupported("The page contains an invalid transform."))?;
                graphics.matrix = transform.then(&graphics.matrix);
            }
            b"w" => graphics.pen_width = op.num_back(0).unwrap_or(1.).abs(),
            b"BT" => scope = ContentScope::Text,
            b"ET" => scope = ContentScope::Drawing,
            b"W" | b"W*" => path.mark_clip(),
            _ => {}
        }
    }
    Ok(targets)
}

fn path_target(
    geometry: Geometry,
    bounds: Rect,
    graphics: GraphicsState,
    paint: &[u8],
    span: Range<usize>,
    index: usize,
    paint_order: usize,
) -> Option<Target> {
    let fill = match paint {
        b"S" | b"s" => None,
        b"b*" | b"B*" | b"f*" => Some(FillRule::EvenOdd),
        _ => Some(FillRule::NonZero),
    };
    let matrix = graphics.matrix;
    matrix.invert()?;
    let [a, b, c, d, _, _] = matrix.0;
    let stroked = matches!(paint, b"S" | b"s" | b"B" | b"B*" | b"b" | b"b*");
    let radius = if stroked { (graphics.pen_width / 2. * a.hypot(c).max(b.hypot(d))).max(0.05) } else { 0. };
    let rect = if stroked {
        let x = (graphics.pen_width / 2. * a.hypot(c)).max(0.05);
        let y = (graphics.pen_width / 2. * b.hypot(d)).max(0.05);
        [bounds[0] - x, bounds[1] - y, bounds[2] + x, bounds[3] + y]
    } else {
        bounds
    };
    let clip_rect = graphics.clip_rect;
    (valid_rect(rect) && valid_rect(intersection(rect, clip_rect))).then_some(Target {
        artwork: VectorArtwork { index, paint_order, rect, geometry, clip_rect, fill, stroke_radius: radius },
        span,
        matrix,
    })
}

pub(crate) fn move_artwork(doc: &mut Cos, page: usize, index: usize, to: Rect) -> Result<(), EditError> {
    if !valid_rect(to) {
        return Err(unsupported("The artwork rectangle needs finite coordinates and a positive width and height."));
    }
    let content = page_streams(doc, page)?;
    let target = content.target(index)?;
    let transform = Matrix(edit::rect_to_rect(target.artwork.rect, to));
    if transform == Matrix::IDENTITY {
        return Ok(());
    }
    let bytes = content.pieces.splice(artwork_patches(&target, transform)?);
    content.replace(doc, bytes, false)
}

pub(crate) fn translate_artwork(doc: &mut Cos, page: usize, indexes: &[usize], [dx, dy]: [f64; 2]) -> Result<(), EditError> {
    if indexes.is_empty() {
        return Ok(());
    }
    let content = page_streams(doc, page)?;
    let targets = content.targets()?;
    let mut patches = Vec::with_capacity(indexes.len() * 2);
    for &index in indexes {
        let target = targets.get(index).ok_or_else(|| unsupported("Select the artwork again. The previous selection is unavailable."))?;
        let [l, b, r, t] = target.artwork.rect;
        if !valid_rect([l + dx, b + dy, r + dx, t + dy]) {
            return Err(unsupported("The artwork move is too large."));
        }
        patches.extend(artwork_patches(target, Matrix::translate(dx, dy))?);
    }
    let bytes = content.pieces.splice(patches);
    content.replace(doc, bytes, false)
}

type ArtworkPatch = (std::ops::Range<usize>, Vec<u8>);

fn artwork_patches(target: &Target, transform: Matrix) -> Result<[ArtworkPatch; 2], EditError> {
    let matrix = target.matrix;
    let inverse = matrix.invert().ok_or_else(|| unsupported("This artwork has no editable area."))?;
    // PDF's cm composes with the current state. Conjugate the requested page-space
    // change into the artwork's local coordinates.
    let local = matrix.then(&transform).then(&inverse);
    if !local.0.iter().all(|&v| valid_coordinate(v)) || local.invert().is_none() {
        return Err(unsupported("The artwork would be too large or too small."));
    }

    let insertion = serialize_ops(&[Op::new("q", vec![]), Op::new("cm", local.0.map(Object::Real).to_vec())]);
    let start = target.span.start;
    let end = target.span.end;
    let mut before = Vec::with_capacity(insertion.len() + 1);
    before.push(b'\n');
    before.extend(insertion);
    Ok([(start..start, before), (end..end, b"\nQ\n".to_vec())])
}

pub(crate) fn delete_artwork(doc: &mut Cos, page: usize, index: usize) -> Result<(), EditError> {
    let content = page_streams(doc, page)?;
    let target = content.target(index)?;
    let bytes = content.pieces.splice([(target.span, b"\n".to_vec())]);
    content.replace(doc, bytes, false)
}

impl PageStreams {
    pub(crate) fn replace(self, doc: &mut Cos, bytes: Vec<Vec<u8>>, promote_text: bool) -> Result<(), EditError> {
        let mut refs = self.refs;
        for (index, (new, old)) in bytes.iter().zip(&self.bytes).enumerate() {
            if new == old {
                continue;
            }
            let source = doc.resolve(&refs[index]);
            let Object::Stream(stream) = source.as_ref() else {
                return Err(unsupported("The source content stream is unavailable."));
            };
            let mut dict = stream.dict.clone();
            if promote_text {
                dict.remove(b"PCMark");
                dict.remove(b"PCAdded");
            }
            let rewritten = Stream::flate(dict, new);
            refs[index] = Object::Ref(doc.add(Object::Stream(rewritten)));
        }
        let replacement = if refs.len() == 1 { refs.remove(0) } else { Object::Array(refs) };
        doc.update_dict(self.page, |d| d.set(b"Contents".to_vec(), replacement))?;
        Ok(())
    }
}
pub(crate) fn vector_artwork(cos: &Cos, page: usize) -> Result<Vec<VectorArtwork>, EditError> {
    Ok(page_streams(cos, page)?.targets()?.into_iter().map(|target| target.artwork).collect())
}

impl Document {
    /// Capture one document revision for the canvas inventory worker.
    pub fn canvas_vectors_job(&self, page: usize) -> Option<impl FnOnce() -> Vec<VectorArtwork> + Send + 'static> {
        let cos = self.editor.as_ref()?.cos.clone();
        Some(move || guard(|| vector_artwork(&cos, page).unwrap_or_default()).unwrap_or_default())
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use render::{PageRenderer, RenderRequest, RenderedPage};
    use testkit::Pdf;

    use crate::{ComponentTarget, ContentTarget, DocId, Edit, ImageEdit, Session, VectorArtwork};

    fn fixture() -> Arc<Vec<u8>> {
        Arc::new(
            Pdf::new()
                .objs([
                    "<< /Type /Catalog /Pages 2 0 R >>",
                    "<< /Type /Pages /Kids [3 0 R 4 0 R] /Count 2 /MediaBox [0 0 240 240] >>",
                    "<< /Type /Page /Parent 2 0 R /Contents [5 0 R 6 0 R] /Resources << /XObject << /Art 7 0 R >> >> >>",
                    "<< /Type /Page /Parent 2 0 R /Contents [5 0 R 6 0 R] /Resources << /XObject << /Art 7 0 R >> >> >>",
                ])
                // The first path crosses stream boundaries and follows a nonidentity CTM.
                .stream("", "q 2 0 0 2 10 20 cm 1 0 0 rg 5 5 20 20 re")
                .stream("", "f Q 0 0 1 rg 30 165 35 25 re f q 0 0 0 rg 1 0 0 1 136 152 cm /Art Do Q")
                .stream("/Type /XObject /Subtype /Form /BBox [0 0 50 35] /Resources << >>", "0 0.8 0 rg 0 0 50 35 re f")
                .build(),
        )
    }

    fn open() -> (Session, DocId) {
        let mut session = Session::new();
        let id = session.open("vectors.pdf", None, fixture(), None).unwrap();
        (session, id)
    }

    fn vectors(session: &Session, id: DocId, page: usize) -> Vec<VectorArtwork> {
        session.get(id).unwrap().canvas_vectors_job(page).unwrap()()
    }

    fn render(session: &Session, id: DocId, page: usize) -> RenderedPage {
        let doc = session.get(id).unwrap();
        let mut renderer = PageRenderer::new(doc.display.clone(), doc.config.clone());
        renderer.render(RenderRequest { page, scale: 1., ..Default::default() })
    }

    fn pixel(page: &RenderedPage, x: usize, y: usize) -> [u8; 4] {
        let i = 4 * ((page.height as usize - y - 1) * page.width as usize + x);
        page.rgba[i..i + 4].try_into().unwrap()
    }

    #[test]
    fn component_move_is_atomic_for_shared_paths_and_forms() {
        let (mut session, id) = open();
        let original = vectors(&session, id, 0);
        let rects = |artwork: &[VectorArtwork]| artwork.iter().map(|item| item.rect).collect::<Vec<_>>();
        let other_page = render(&session, id, 1).rgba;
        let doc = session.get(id).unwrap();
        let image = doc.page_images(0)[0].rect;
        let depth = doc.undo_depth();
        let edit = Edit::MoveComponents {
            page: 0,
            targets: vec![ComponentTarget::Vector(0), ComponentTarget::Vector(1), ComponentTarget::Image(0)],
            offset: [16., -12.],
        };
        session.apply(id, Edit::LockContent { page: 0, target: ContentTarget::Vector(1), locked: true }).unwrap();
        assert!(session.apply(id, edit.clone()).is_err());
        assert_eq!(rects(&vectors(&session, id, 0)), rects(&original));
        assert_eq!(session.get(id).unwrap().page_images(0)[0].rect, image);
        session.undo(id).unwrap();

        session.apply(id, edit).unwrap();
        let shift = |[l, b, r, t]: [f64; 4]| [l + 16., b - 12., r + 16., t - 12.];
        for (before, after) in original.iter().zip(vectors(&session, id, 0)) {
            assert_eq!(after.rect, shift(before.rect));
        }
        let doc = session.get(id).unwrap();
        assert_eq!(doc.page_images(0)[0].rect, shift(image));
        assert_eq!(doc.undo_depth(), depth + 1);
        assert_eq!(render(&session, id, 1).rgba, other_page);
        session.undo(id).unwrap();
        assert_eq!(rects(&vectors(&session, id, 0)), rects(&original));
    }

    #[test]
    fn vector_artwork_moves_and_resizes_only_its_placement_and_stays_vector_after_reopening() {
        let (mut session, id) = open();
        let original = vectors(&session, id, 0);
        assert_eq!(original.len(), 2);
        assert_eq!(original[0].rect, [20., 30., 60., 70.]);
        assert!(original[0].contains([28., 40.], 0.));
        assert!(!original[0].contains([100., 100.], 0.));
        let second_before = render(&session, id, 1).rgba;
        let dest = [74., 83., 154., 103.];
        session.apply(id, Edit::MoveVectorArtwork { page: 0, index: original[0].index, rect: dest }).unwrap();
        assert_eq!(vectors(&session, id, 0)[0].rect, dest);
        assert_eq!(vectors(&session, id, 0)[1].rect, original[1].rect);
        assert_eq!(vectors(&session, id, 1)[0].rect, original[0].rect);
        assert_eq!(render(&session, id, 1).rgba, second_before);
        let changed = render(&session, id, 0);
        assert_eq!(pixel(&changed, 30, 40), [255, 255, 255, 255]);
        assert_eq!(pixel(&changed, 88, 93), [255, 0, 0, 255]);
        assert_eq!(pixel(&changed, 50, 175), [0, 0, 255, 255]);

        let saved = session.save_bytes(id).unwrap();
        let reopened = session.open("saved.pdf", None, saved, None).unwrap();
        assert_eq!(vectors(&session, reopened, 0)[0].rect, dest);
        assert_eq!(render(&session, reopened, 0).rgba, changed.rgba);
        session.undo(id).unwrap();
        assert_eq!(vectors(&session, id, 0)[0].rect, original[0].rect);
        session.redo(id).unwrap();
        assert_eq!(vectors(&session, id, 0)[0].rect, dest);
    }

    #[test]
    fn vector_artwork_group_move_preserves_the_form_and_the_other_invocation() {
        let (mut session, id) = open();
        let page_images = |s: &Session, id, page| s.get(id).unwrap().page_images(page);
        let before = page_images(&session, id, 0);
        assert_eq!(before.len(), 1);
        assert!(before[0].is_form);
        let bounds = [64., 109., 125., 149.];
        session.apply(id, Edit::EditPageImage { page: 0, index: 0, change: ImageEdit::Move(bounds) }).unwrap();
        let saved = session.save_bytes(id).unwrap();
        let reopened = session.open("group-moved.pdf", None, saved, None).unwrap();
        let moved = page_images(&session, reopened, 0).remove(0);
        assert!(moved.is_form);
        for (&actual, expected) in moved.rect.iter().zip(bounds) {
            assert!((actual - expected).abs() < 0.01);
        }
        assert_eq!(page_images(&session, reopened, 1)[0].rect, before[0].rect);
        assert_eq!(vectors(&session, reopened, 0).len(), 2);
        let page = render(&session, reopened, 0);
        assert_eq!(pixel(&page, 142, 157), [255, 255, 255, 255]);
        assert_eq!(pixel(&page, 67, 127), [0, 204, 0, 255]);
    }

    #[test]
    fn artwork_deletion_removes_only_the_selected_path_or_group_and_supports_undo() {
        let (mut session, id) = open();
        let before = render(&session, id, 0).rgba;
        let other_page = render(&session, id, 1).rgba;
        let delete_path = Edit::DeleteVectorArtwork { page: 0, index: 0 };
        session.apply(id, Edit::LockContent { page: 0, target: ContentTarget::Vector(0), locked: true }).unwrap();
        assert!(session.apply(id, delete_path.clone()).is_err());
        assert_eq!(render(&session, id, 0).rgba, before);
        session.undo(id).unwrap();

        session.apply(id, delete_path).unwrap();
        assert_eq!(vectors(&session, id, 0).len(), 1);
        assert_eq!(session.get(id).unwrap().can_undo(), Some("Delete artwork"));
        let path_removed = render(&session, id, 0);
        assert_eq!(pixel(&path_removed, 30, 40), [255, 255, 255, 255]);
        assert_eq!(pixel(&path_removed, 50, 175), [0, 0, 255, 255]);
        assert_eq!(pixel(&path_removed, 142, 157), [0, 204, 0, 255]);
        assert_eq!(render(&session, id, 1).rgba, other_page);

        session.apply(id, Edit::EditPageImage { page: 0, index: 0, change: ImageEdit::Delete }).unwrap();
        assert!(session.get(id).unwrap().page_images(0).is_empty());
        let both_removed = render(&session, id, 0);
        assert_eq!(pixel(&both_removed, 142, 157), [255, 255, 255, 255]);
        assert_eq!(pixel(&both_removed, 50, 175), [0, 0, 255, 255]);
        assert_eq!(render(&session, id, 1).rgba, other_page);

        session.undo(id).unwrap();
        assert_eq!(render(&session, id, 0).rgba, path_removed.rgba);
        session.undo(id).unwrap();
        assert_eq!(render(&session, id, 0).rgba, before);
        session.redo(id).unwrap();
        assert_eq!(render(&session, id, 0).rgba, path_removed.rgba);
    }

    #[test]
    fn mixed_canvas_deletion_is_atomic_and_undo_restores_both_objects() {
        let (mut session, id) = open();
        let original = render(&session, id, 0).rgba;
        let other_page = render(&session, id, 1).rgba;
        let delete = |image| Edit::DeleteComponents { page: 0, targets: vec![ComponentTarget::Vector(0), ComponentTarget::Image(image)] };
        assert!(session.apply(id, delete(100)).is_err());
        assert_eq!(session.get(id).unwrap().undo_depth(), 0);
        assert_eq!(render(&session, id, 0).rgba, original);

        session.apply(id, delete(0)).unwrap();
        assert_eq!(session.get(id).unwrap().undo_depth(), 1);
        let result = render(&session, id, 0);
        assert_eq!(pixel(&result, 30, 40), [255, 255, 255, 255]);
        assert_eq!(pixel(&result, 142, 157), [255, 255, 255, 255]);
        assert_eq!(pixel(&result, 50, 175), [0, 0, 255, 255]);
        assert_eq!(render(&session, id, 1).rgba, other_page);
        session.undo(id).unwrap();
        assert_eq!(render(&session, id, 0).rgba, original);
    }

    #[test]
    fn vector_artwork_rejects_invalid_destination_and_missing_targets_without_mutation() {
        let (mut session, id) = open();
        let before = session.save_bytes(id).unwrap();
        for (index, rect) in [(0, [0., 0., f64::INFINITY, 200.]), (0, [30., 20., 30., 100.]), (100, [30., 30., 70., 90.])] {
            assert!(session.apply(id, Edit::MoveVectorArtwork { page: 0, index, rect }).is_err());
            assert_eq!(session.save_bytes(id).unwrap(), before);
            assert!(session.get(id).unwrap().can_undo().is_none());
        }
    }

    #[test]
    fn vector_artwork_selection_respects_holes_clips_and_strokes() {
        let bytes = Arc::new(
            Pdf::new()
                .objs([
                    "<< /Type /Catalog /Pages 2 0 R >>",
                    "<< /Type /Pages /Kids [3 0 R] /Count 1 /MediaBox [0 0 240 240] >>",
                    "<< /Type /Page /Parent 2 0 R /Contents 4 0 R >>",
                ])
                .stream("", "q 10 20 75 110 re W n 0 0 100 100 re 40 40 25 25 re f* Q 2 w 100 100 m 160 100 l S")
                .build(),
        );
        let mut session = Session::new();
        let id = session.open("clipped.pdf", None, bytes, None).unwrap();
        let list = vectors(&session, id, 0);
        assert_eq!(list.len(), 2, "The clipping path itself is never a target");
        assert!(list[0].contains([30., 40.], 0.));
        assert!(!list[0].contains([55., 55.], 0.), "The even-odd hole is empty");
        assert!(!list[0].contains([90., 55.], 0.), "The area outside the active clip is empty");
        assert!(list[1].contains([132., 101.7], 1.), "Thin lines have a small pointer tolerance");
        assert!(!list[1].contains([132., 105.], 1.));
    }
}
