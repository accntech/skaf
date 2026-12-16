//! A page's ruled lines: the horizontal and vertical strokes (and thin filled bars) its content
//! draws, so exports can tell a ruled table from text that merely lines up (#5149).

use craft_pdf::cos::Document;
use craft_pdf::cos::content::Matrix;

use crate::EditError;

/// How deep `q` may nest (deeper saves are not tracked).
const MAX_SAVES: usize = 64;

/// At most this many rules are returned, and a path keeps at most this many segments, so a
/// hostile page stays bounded.
pub const MAX_RULES: usize = 4096;

/// A segment whose ends differ by at most this much across its run (points) is horizontal or
/// vertical; a filled rectangle at most this thick is a bar drawn as a rule.
const THIN: f64 = 2.0;

/// The page's ruled lines, each as its box `[x0, y0, x1, y1]` in default user space (`x0 <= x1`,
/// `y0 <= y1`; a stroke has zero thickness): horizontal and vertical straight segments of stroked
/// paths (rectangle edges included) and filled rectangles at most two points thick. Curves,
/// slanted lines and paths that are only clipped are left out, and so are the contents of forms.
/// At most [`MAX_RULES`] rules, in content order.
pub fn page_rules(doc: &Document, page: usize) -> Result<Vec<[f64; 4]>, EditError> {
    let pages = baya_pdf_model::pages(doc);
    let p = pages.get(page).ok_or(EditError::NoSuchPage(page))?;
    let streams = crate::text::content_streams(doc, &p.dict)?;
    // Unread content can change the graphics state used by every later stream.
    if streams.iter().any(|stream| stream.read != crate::text::Read::Whole) {
        return Err(EditError::Invalid("page content could not be completely decoded; cannot extract its ruled lines safely".into()));
    }
    let pieces = crate::text::joined(&streams);
    let ops = pieces.parse().ops;

    let mut output = Vec::new();
    let mut state = Path::default();
    let mut matrix = Matrix::IDENTITY;
    let mut saved = Vec::new();
    let mut ignored = 0usize;
    for operation in ops {
        if output.len() == MAX_RULES {
            break;
        }
        let code = operation.op.as_slice();
        let xy = |[x, y]: [f64; 2]| matrix.apply(x, y);
        match code {
            b"q" if saved.len() < MAX_SAVES => saved.push(matrix),
            b"q" => ignored = ignored.saturating_add(1),
            b"Q" if ignored > 0 => ignored -= 1,
            b"Q" => {
                if let Some(old) = saved.pop() {
                    matrix = old;
                }
            }
            b"cm" => {
                if let Some(next) = Matrix::from_operands(&operation.operands) {
                    matrix = next.then(&matrix);
                }
            }
            b"m" => state.start(operation.nums::<2>().map(xy)),
            b"l" => state.line(operation.nums::<2>().map(xy)),
            b"h" => state.line(state.first),
            b"c" => state.point = operation.nums::<6>().map(|[.., x, y]| xy([x, y])),
            b"v" | b"y" => state.point = operation.nums::<4>().map(|[.., x, y]| xy([x, y])),
            b"re" => {
                if let Some([x, y, w, h]) = operation.nums::<4>() {
                    let corners = [[x, y], [x + w, y], [x + w, y + h], [x, y + h]].map(xy);
                    state.start(Some(corners[0]));
                    if state.boxes.len() < MAX_RULES {
                        state.boxes.push(corners);
                    }
                }
            }
            b"S" | b"s" | b"b" | b"B" | b"b*" | b"B*" => {
                state.stroke(matches!(code, b"s" | b"b" | b"b*"), &mut output);
                state.clear();
            }
            b"F" | b"f" | b"f*" => {
                let room = MAX_RULES - output.len();
                output.extend(state.boxes.iter().filter_map(thin_bar).take(room));
                state.clear();
            }
            b"n" => state.clear(),
            _ => {}
        }
    }
    Ok(output)
}

type Point = (f64, f64);
#[derive(Default)]
struct Path {
    point: Option<Point>,
    first: Option<Point>,
    lines: Vec<[Point; 2]>,
    boxes: Vec<[Point; 4]>,
}
impl Path {
    fn clear(&mut self) {
        self.lines.clear();
        self.boxes.clear();
        self.start(None);
    }
    fn start(&mut self, point: Option<Point>) {
        self.point = point;
        self.first = point;
    }
    fn line(&mut self, to: Option<Point>) {
        if self.lines.len() < MAX_RULES
            && let Some((begin, end)) = self.point.zip(to)
        {
            self.lines.push([begin, end]);
        }
        self.point = to;
    }
    fn stroke(&self, close: bool, out: &mut Vec<[f64; 4]>) {
        let closing = self.point.zip(self.first).filter(|_| close).map(|(begin, end)| [begin, end]);
        let box_edges = self.boxes.iter().flat_map(|r| (0..4).map(move |i| [r[i], r[(i + 1) % 4]]));
        let room = MAX_RULES - out.len();
        out.extend(self.lines.iter().copied().chain(closing).chain(box_edges).filter_map(axis_aligned).take(room));
    }
}

fn bounds<const N: usize>(points: &[Point; N]) -> Option<[f64; 4]> {
    let (mut left, mut bottom) = (f64::INFINITY, f64::INFINITY);
    let (mut right, mut top) = (f64::NEG_INFINITY, f64::NEG_INFINITY);
    for &(x, y) in points {
        left = left.min(x);
        right = right.max(x);
        bottom = bottom.min(y);
        top = top.max(y);
    }
    let size = (right - left, top - bottom);
    ([left, bottom, right, top].iter().all(|v| v.is_finite()) && size.0.min(size.1) <= THIN && size.0.max(size.1) > THIN)
        .then_some([left, bottom, right, top])
}

fn axis_aligned(points: [Point; 2]) -> Option<[f64; 4]> {
    bounds(&points)
}
fn thin_bar(points: &[Point; 4]) -> Option<[f64; 4]> {
    let aligned = points.windows(2).take(2).all(|s| (s[0].0 - s[1].0).abs() <= 0.01 || (s[0].1 - s[1].1).abs() <= 0.01);
    aligned.then(|| bounds(points)).flatten()
}
