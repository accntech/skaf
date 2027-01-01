//! Filled panels separating text. Keep the paint order path only when a panel survives.
use super::lines::{FormBudget, form_call};
use craft_pdf::cos::{
    DecodeBudget, Dict, Document, ObjRef,
    content::{Matrix, Op, parse},
};
type Bounds = [f64; 4];
const LIMIT: usize = 4096;
struct Panel {
    local: Bounds,
    page: Bounds,
    inverse: Matrix,
    path: Box<[usize]>,
    id: usize,
}
#[derive(Default)]
pub(super) struct Containers(Vec<Panel>);
impl Containers {
    pub(super) fn collect(doc: &Document, ops: &[Op], resources: &Dict) -> Self {
        let mut scan = Scan { doc, budget: FormBudget::new(DecodeBudget::page()), objects: vec![], path: vec![], items: vec![] };
        scan.visit(ops, resources, Matrix::IDENTITY);
        let mut ids = std::collections::HashMap::new();
        for (i, panel) in scan.items.iter_mut().enumerate() {
            let signature = panel.page.map(|x| (1000. * x).round() as i64);
            panel.id = *ids.entry(signature).or_insert(i)
        }
        Self(scan.items)
    }
    pub(super) fn membership(&self, [l, b, r, t]: Bounds, at: &[usize]) -> Vec<usize> {
        let x = l.midpoint(r);
        let y = b.midpoint(t);
        let mut found = vec![];
        for panel in &self.0 {
            let [x0, y0, x1, y1] = panel.page;
            if !(x0..=x1).contains(&x) || !(y0..=y1).contains(&y) || panel.path.as_ref() >= at {
                continue;
            }
            let (u, v) = panel.inverse.apply(x, y);
            let [a, c, d, e] = panel.local;
            if !(a..=d).contains(&u) || !(c..=e).contains(&v) {
                continue;
            }
            // An affine map projects the two edges independently onto the local y axis.
            let m = panel.inverse.0;
            let h = ((r - l) * m[1]).abs() + ((t - b) * m[3]).abs();
            if e - c >= 1.15 * h {
                found.push(panel.id)
            }
        }
        found.sort_unstable();
        found.dedup();
        found
    }
    pub(super) fn hugs(&self, id: usize, [_, b, _, t]: Bounds) -> bool {
        let Some(p) = self.0.get(id) else { return false };
        p.page[3] - p.page[1] < 1.75 * (t - b)
    }
    pub(super) fn spans(&self, id: usize, [l, b, r, t]: Bounds) -> bool {
        let width = (t - b) * 0.25;
        self.0.get(id).is_some_and(|p| p.page[0] - l <= width && r - p.page[2] <= width)
    }
}
struct Scan<'a> {
    doc: &'a Document,
    budget: FormBudget,
    objects: Vec<ObjRef>,
    path: Vec<usize>,
    items: Vec<Panel>,
}

enum PanelPath {
    Empty,
    Rectangle { bounds: Bounds, matrix: Matrix },
    Complex,
}

impl Scan<'_> {
    fn record(&mut self, [x, y, w, h]: Bounds, matrix: Matrix) {
        let right = x + w;
        let top = y + h;
        if w == 0. || h == 0. || ![x, y, right, top].into_iter().all(f64::is_finite) {
            return;
        }
        let Some(inverse) = matrix.invert() else { return };
        let mut page = [f64::INFINITY, f64::INFINITY, f64::NEG_INFINITY, f64::NEG_INFINITY];
        for u in [x, right] {
            for v in [y, top] {
                let (a, b) = matrix.apply(u, v);
                if !a.is_finite() || !b.is_finite() {
                    return;
                }
                page = super::union(page, [a, b, a, b])
            }
        }
        let local = [x.min(right), y.min(top), x.max(right), y.max(top)];
        self.items.push(Panel { local, page, inverse, path: self.path.as_slice().into(), id: 0 });
    }
    fn visit(&mut self, ops: &[Op], res: &Dict, mut matrix: Matrix) {
        let mut stack = vec![];
        let mut path = PanelPath::Empty;
        self.path.push(0);
        let slot = self.path.len() - 1;
        for (i, op) in ops.iter().enumerate() {
            if self.items.len() >= LIMIT {
                break;
            }
            self.path[slot] = i;
            match op.op.as_slice() {
                b"q" => stack.push(matrix),
                b"Q" => matrix = stack.pop().unwrap_or(matrix),
                b"cm" => {
                    if let Some(values) = op.nums() {
                        matrix = Matrix(values).then(&matrix)
                    }
                }
                b"Do" => {
                    if let Some(name) = op.name(0)
                        && let Some(call) = form_call(self.doc, res, name, matrix, &self.objects, &mut self.budget)
                    {
                        let depth = self.objects.len();
                        self.objects.extend(call.obj);
                        self.visit(&parse(&call.data).ops, call.resources(res), call.ctm);
                        self.objects.truncate(depth)
                    }
                }
                b"re" => {
                    path = match path {
                        PanelPath::Empty => op.nums().map_or(PanelPath::Empty, |bounds| PanelPath::Rectangle { bounds, matrix }),
                        PanelPath::Rectangle { .. } | PanelPath::Complex => PanelPath::Complex,
                    };
                }
                b"m" | b"l" | b"c" | b"v" | b"y" => path = PanelPath::Complex,
                b"n" | b"s" | b"S" => path = PanelPath::Empty,
                b"F" | b"f" | b"f*" | b"B" | b"B*" | b"b" | b"b*" => {
                    if let PanelPath::Rectangle { bounds, matrix } = std::mem::replace(&mut path, PanelPath::Empty) {
                        self.record(bounds, matrix)
                    }
                }
                _ => (),
            }
        }
        self.path.pop();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filled_text_panels_require_one_complete_rectangle() {
        let ops = parse(b"re 0 0 20 40 re f 40 0 20 40 re re f 80 0 20 40 re 100 0 20 40 re f 120 0 20 40 re f").ops;
        let panels = Containers::collect(&Document::new_empty(), &ops, &Dict::new());
        assert_eq!(panels.0.iter().map(|panel| panel.local).collect::<Vec<_>>(), [[0., 0., 20., 40.], [120., 0., 140., 40.]]);
    }
}
