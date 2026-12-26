//! Fit one table fragment in the available width above or beside floats.
use super::*;
use crate::para::{Exclusion, block_spans};

pub(super) struct Fit {
    pub(super) x: f32,
    pub(super) top: f32,
    pub(super) bottom: f32,
}

fn drawing(kind: AreaKind) -> bool {
    matches!(kind, AreaKind::Object | AreaKind::Tight)
}

struct BandGeometry {
    column: (f32, f32),
    edges: (f32, f32),
    ordinary: f32,
    locked: bool,
}

impl BandGeometry {
    fn new(page: &PageBuilder, layout: &TableLayout, existing: Option<f32>) -> Self {
        let x = page.col_x();
        Self { column: (x, x + page.col_w()), edges: layout.border_bounds, ordinary: existing.unwrap_or(x + layout.x), locked: existing.is_some() }
    }

    fn ordinary_bounds(&self) -> (f32, f32) {
        (self.ordinary + self.edges.0, self.ordinary + self.edges.1)
    }

    fn bounds(&self) -> (f32, f32) {
        let (l, r) = self.ordinary_bounds();
        (self.column.0.min(l), self.column.1.max(r))
    }

    fn within(&self, rect: &Rect) -> bool {
        let (l, r) = self.bounds();
        rect.right() > l && rect.x < r
    }

    fn intersects(&self, area: &Rect, y: f32, height: f32) -> bool {
        self.within(area) && area.bottom() > y && area.y < y + height
    }

    fn x_at(&self, exclusions: &[Exclusion], height: f32) -> Option<f32> {
        let spans = block_spans(exclusions, height, self.bounds()).ok()?;
        let (l, r) = self.ordinary_bounds();
        if spans.iter().any(|&(a, b)| a <= l && b >= r) {
            return Some(self.ordinary);
        }
        if self.locked {
            return None;
        }
        spans
            .into_iter()
            .filter_map(|(a, b)| {
                let first = a.max(self.column.0) - self.edges.0;
                let last = b.min(self.column.1) - self.edges.1;
                (first <= last).then(|| self.ordinary.clamp(first, last))
            })
            .min_by(|a, b| (a - self.ordinary).abs().total_cmp(&(b - self.ordinary).abs()))
    }
}

struct HeightBounds {
    remaining: f32,
    first: f32,
    outset: f32,
    origin: f32,
    floor: f32,
    locked: bool,
}

impl HeightBounds {
    fn outset(&self, y: f32) -> f32 {
        if y > self.origin || self.locked { self.outset } else { 0. }
    }

    fn height(&self, y: f32) -> f32 {
        let extra = self.outset(y);
        (self.remaining + extra).min((self.floor - y).max(self.first + extra)).max(0.01)
    }
}

fn exclusion(area: &WrapArea, footer: bool, y: f32) -> Option<Exclusion> {
    let (rect, whole, outline, side, kind) = area;
    let bottom = rect.bottom() - y;
    (bottom > 0.).then(|| Exclusion {
        left: rect.x,
        right: rect.right(),
        top: rect.y - y,
        bottom,
        contour: if footer { None } else { outline.clone() },
        side: if footer { WrapText::BothSides } else { *side },
        top_bottom: *whole,
        table: *kind == AreaKind::Table,
        tight: *kind == AreaKind::Tight,
        joint: *kind == AreaKind::Joint,
    })
}

struct ContourEdges {
    cuts: Vec<f32>,
    resumes: Vec<f32>,
}

impl ContourEdges {
    fn rebuild(&mut self, body: &[&WrapArea], geometry: &BandGeometry) {
        self.cuts.clear();
        self.resumes.clear();
        for (rect, _, outline, ..) in body.iter().copied().filter(|(rect, ..)| geometry.within(rect)) {
            for (cut, resume) in outline.iter().flat_map(|outline| outline.band_edges(rect.y)) {
                self.cuts.push((cut - 0.01).max(rect.y));
                self.resumes.push((resume + 0.01).min(rect.bottom()));
            }
        }
        self.cuts.sort_by(f32::total_cmp);
        self.resumes.sort_by(f32::total_cmp);
        self.cuts.dedup();
        self.resumes.dedup();
    }
}

pub(super) fn locate(
    ctx: &mut Ctx,
    page: &PageBuilder,
    (table, block): (&TableLayout, usize),
    remaining: f32,
    (first, outset): (f32, f32),
    (origin, fixed): (f32, Option<f32>),
    table_start: bool,
) -> Option<Fit> {
    let geometry = BandGeometry::new(page, table, fixed);
    let h = HeightBounds { remaining, first, outset, origin, floor: page.bottom, locked: fixed.is_some() };
    let early = page.early.get(&page.pages.len().saturating_sub(1)).map(Vec::as_slice).unwrap_or_default();
    // Drawing anchors that follow the table must not move their own anchors
    // down by shifting a later fragment of the table.
    let relevant = |index: usize, area: &Rect, y: f32| {
        index >= page.seeded || (table_start && area.y <= y + 0.01) || early.get(index).is_none_or(|&(anchor, ..)| anchor <= block)
    };
    if !geometry.locked
        && !page
            .excl
            .iter()
            .enumerate()
            .any(|(id, (r, _, _, _, kind))| drawing(*kind) && relevant(id, r, origin) && geometry.intersects(r, origin, h.height(origin)))
    {
        return None;
    }

    let footer = footer_table_wraps(ctx, page);
    let mut body = Vec::new();
    let mut excludes = Vec::new();
    let mut edges = ContourEdges { cuts: vec![], resumes: vec![] };
    let mut known = None;
    let mut cuts_left = 16;
    let mut resumes_left = 16;
    let mut y = origin;
    let mut boundaries = Vec::new();
    let (usual_left, usual_right) = geometry.ordinary_bounds();
    for _ in 0..64 {
        if geometry.locked && y >= h.floor {
            return None;
        }
        body.clear();
        body.extend(page.excl.iter().enumerate().filter_map(|(id, area)| relevant(id, &area.0, y).then_some(area)));
        excludes.clear();
        excludes.extend(footer.iter().filter_map(|area| exclusion(area, true, y)));
        excludes.extend(body.iter().filter_map(|area| exclusion(area, false, y)));
        let static_areas = || footer.iter().chain(body.iter().copied().filter(|(_, _, _, _, kind)| !drawing(*kind)));
        let blocked = |height: f32| {
            static_areas().any(|(r, whole, ..)| geometry.intersects(r, y, height) && (*whole || (r.right() > usual_left && r.x < usual_right)))
        };
        let x_at = |height: f32| {
            if !geometry.locked && blocked(height) { None } else { geometry.x_at(&excludes, height) }
        };
        let height = h.height(y);
        let row_top = y + h.outset(y);
        if let Some(x) = x_at(height) {
            return Some(Fit { x, top: row_top, bottom: f32::INFINITY });
        }
        let minimum = (h.first + h.outset(y)).min(height);
        if !geometry.locked && blocked(minimum) {
            return None;
        }

        boundaries.clear();
        boundaries.extend(footer.iter().chain(body.iter().copied()).filter_map(|(rect, ..)| {
            let distance = rect.y - y;
            (geometry.within(rect) && rect.y > y && distance >= minimum && distance < height).then_some(rect.y)
        }));
        boundaries.sort_by(|a, b| b.total_cmp(a));
        boundaries.dedup();
        let regular = boundaries.iter().find_map(|&end| x_at(end - y).map(|x| (x, end)));

        if known != Some(body.len()) {
            edges.rebuild(&body, &geometry);
            known = Some(body.len());
        }
        let mut contour = None;
        for &edge in edges.cuts.iter().rev() {
            if cuts_left == 0 {
                break;
            }
            let span = edge - y;
            if span >= minimum && span < height && regular.is_none_or(|(_, q)| edge > q) {
                cuts_left -= 1;
                if let Some(x) = x_at(span) {
                    contour = Some((x, edge));
                    break;
                }
            }
        }
        if let Some((x, end)) = contour.or(regular) {
            return Some(Fit { x, top: row_top, bottom: end });
        }

        let regular = footer
            .iter()
            .filter(|_| geometry.locked)
            .chain(body.iter().copied())
            .filter(|(r, _, _, _, kind)| (geometry.locked || drawing(*kind)) && geometry.intersects(r, y, height))
            .map(|(r, ..)| r.bottom())
            .reduce(f32::min)?;
        let edge = edges.resumes.get(edges.resumes.partition_point(|&end| end <= y)).copied();
        y = if let Some(edge) = edge.filter(|&end| resumes_left > 0 && end < regular) {
            resumes_left -= 1;
            edge
        } else {
            regular
        };
    }
    None
}

pub(crate) fn below(exclusions: &[WrapArea], mut top: f32, left: f32, right: f32) -> f32 {
    for _ in 0..64 {
        let mut next = top;
        for (rect, ..) in exclusions {
            if rect.y <= top + 0.01 && rect.x < right && rect.right() > left {
                next = next.max(rect.bottom());
            }
        }
        if next <= top {
            break;
        }
        top = next;
    }
    top
}
