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
        let mut pending = None;
        let mut complex = false;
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
                    complex |= pending.is_some();
                    pending = op.nums().map(|r| (r, matrix))
                }
                b"m" | b"l" | b"c" | b"v" | b"y" => complex = true,
                b"n" | b"s" | b"S" => {
                    complex = false;
                    pending = None
                }
                b"F" | b"f" | b"f*" | b"B" | b"B*" | b"b" | b"b*" => {
                    if let Some((bounds, ctm)) = pending.take()
                        && !complex
                    {
                        self.record(bounds, ctm)
                    }
                    complex = false
                }
                _ => (),
            }
        }
        self.path.pop();
    }
}
