//! Analyse the text of a page in horizontal bands. Each block belongs to
//! exactly one band. Cell detection and inline styling share this ordering.
use crate::flow;
use std::{collections::HashMap, sync::Arc};

#[derive(Clone, Debug, PartialEq)]
pub struct Block {
    pub text: String,
    /// Left, bottom, right and top in display points.
    pub rect: [f64; 4],
    pub size: f64,
    pub bold: bool,
    pub italic: bool,
    pub color: [f64; 3],
    pub rotation: f64,
    /// Whitespace omitted by text extraction before and after this block.
    pub space_around: [bool; 2],
}
#[derive(Clone, Debug, PartialEq)]
pub struct Image {
    pub ext: &'static str,
    pub bytes: Arc<[u8]>,
    pub rect: [f64; 4],
    pub size: [f64; 2],
    pub rotation: f64,
}
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Page {
    pub width: f64,
    pub height: f64,
    pub blocks: Vec<Block>,
    pub images: Vec<Image>,
    pub background: Option<[f64; 3]>,
    pub rules: Vec<[f64; 4]>,
}
#[derive(Clone, Debug, PartialEq)]
pub struct Cell {
    pub text: String,
    pub size: f64,
    pub bold: bool,
    pub italic: bool,
    pub color: [f64; 3],
    pub span: usize,
}
#[derive(Clone, Debug, PartialEq)]
pub struct Table {
    pub rect: [f64; 4],
    pub cols: Vec<f64>,
    pub rows: Vec<Vec<Cell>>,
    /// Outer borders, clockwise from the top through the left edge.
    pub ruled: Option<[bool; 4]>,
}
pub(crate) struct Run<'a> {
    pub(crate) block: &'a Block,
    pub(crate) text: String,
}
pub(crate) enum Item<'a> {
    Para(Vec<Run<'a>>, u8),
    Table(Table),
    Img(&'a Image),
    PageBreak,
}

#[cfg(test)]
thread_local! { pub(crate) static LOOKUP_STEPS:std::cell::Cell<usize>=const{std::cell::Cell::new(0)}; }

pub(crate) fn body_size(pages: &[Page]) -> f64 {
    let mut sizes = HashMap::new();
    let mut best = (0, 11.);
    for b in pages.iter().flat_map(|p| &p.blocks).filter(|b| b.size.is_finite() && b.size > 0.) {
        #[cfg(test)]
        LOOKUP_STEPS.with(|v| v.set(v.get() + 1));
        let size = (b.size * 2.).round() as u32;
        let count = sizes.entry(size).or_insert(0usize);
        *count = count.saturating_add(b.text.chars().count());
        if *count > best.0 {
            best = (*count, b.size)
        }
    }
    best.1
}
fn heading(line: &[Run], normal: f64) -> u8 {
    let Some(main) = line.iter().max_by_key(|run| run.text.len()) else { return 0 };
    let b = main.block;
    if b.size >= normal * 1.5 {
        1
    } else if b.size >= normal * 1.2 || (b.bold && !b.text.trim_end().ends_with(['.', '!', '?']) && !b.italic && line.iter().all(|r| r.block.bold)) {
        2
    } else {
        0
    }
}

fn bands(blocks: &[Block], skip: &[bool]) -> Vec<Vec<usize>> {
    let mut order: Vec<_> = (0..blocks.len()).filter(|&i| !skip.get(i).copied().unwrap_or(false)).collect();
    order.sort_by(|&a, &b| blocks[b].rect[3].total_cmp(&blocks[a].rect[3]));
    let mut rows = Vec::<Vec<usize>>::new();
    for i in order {
        let b = &blocks[i];
        if let Some(row) = rows.last_mut() {
            let a = &blocks[row[0]];
            let overlap = a.rect[3].min(b.rect[3]) - a.rect[1].max(b.rect[1]);
            let height = (a.rect[3] - a.rect[1]).min(b.rect[3] - b.rect[1]);
            if height > 0.
                && overlap >= 0.55 * height
                && a.rotation.abs() < 0.1
                && b.rotation.abs() < 0.1
                && (a.rect[3] - b.rect[3]).abs() <= 0.65 * a.size.max(b.size)
            {
                row.push(i);
                continue;
            }
        }
        rows.push(vec![i]);
    }
    // A tall multi-line block must not split neighbouring fragments on the same baseline.
    let mut separate = Vec::new();
    for row in &mut rows {
        if row.len() > 1 {
            row.retain(|&i| {
                let b = &blocks[i];
                if b.rect[3] - b.rect[1] > b.size * 2.5 {
                    separate.push(vec![i]);
                    false
                } else {
                    true
                }
            });
        }
        row.sort_by(|&a, &b| blocks[a].rect[0].total_cmp(&blocks[b].rect[0]));
    }
    rows.retain(|r| !r.is_empty());
    rows.extend(separate);
    rows.sort_by(|a, b| blocks[b[0]].rect[3].total_cmp(&blocks[a[0]].rect[3]));
    rows
}
fn inline(a: &Block, b: &Block) -> bool {
    let gap = b.rect[0] - a.rect[2];
    let scale = a.size.max(b.size);
    gap >= -0.30 * scale && gap <= 0.5 * scale && a.rect[0] < b.rect[0]
}
pub(crate) fn flowing_paragraphs<'a>(blocks: &'a [Block], skip: &[bool], body: f64) -> Vec<Vec<Run<'a>>> {
    let mut lines = Vec::new();
    for row in bands(blocks, skip) {
        let mut line = Vec::<Run>::new();
        for i in row {
            let b = &blocks[i];
            if let Some(prev) = line.last_mut() {
                let a = prev.block;
                let gap = b.rect[0] - a.rect[2];
                if inline(a, b) || (flow::bullet(&a.text) && gap >= 0. && gap <= a.size * 3.) {
                    if a.space_around[1] || b.space_around[0] || gap >= a.size * 0.12 {
                        prev.text.push(' ');
                    }
                } else {
                    lines.push(std::mem::take(&mut line));
                }
            }
            line.push(Run { block: b, text: b.text.clone() });
        }
        if !line.is_empty() {
            lines.push(line);
        }
    }
    flow::join_wrapped(lines, |line| heading(line, body))
}

pub(crate) const MAX_COLS: usize = 63;
fn usable(b: &Block) -> bool {
    b.rotation.abs() < 0.1
        && b.rect.iter().all(|x| x.is_finite())
        && b.rect[3] - b.rect[1] <= b.size * 2.2
        && b.rect[2] > b.rect[0]
        && b.text.chars().take(61).count() <= 60
}
fn grid_lines(rows: &[Vec<usize>], blocks: &[Block], cols: &[f64], bounds: [f64; 4], rules: &[[f64; 4]], budget: &mut usize) -> Option<[bool; 4]> {
    if rules.is_empty() {
        return None;
    }
    *budget = budget.checked_sub((rows.len() + cols.len() + 4).checked_mul(rules.len())?)?;
    let [l, b, r, t] = bounds;
    let horizontal = |low: f64, high: f64| rules.iter().any(|[x, y, u, v]| v - y <= 3. && *y >= low && *v <= high && *x <= l && *u >= r);
    let vertical = |low: f64, high: f64| rules.iter().any(|[x, y, u, v]| u - x <= 3. && *x >= low && *u <= high && *y <= b && *v >= t);
    for w in cols.windows(2) {
        if !vertical(w[0] + 1., w[1]) {
            return None;
        }
    }
    for w in rows.windows(2) {
        if !horizontal(blocks[w[1][0]].rect[3], blocks[w[0][0]].rect[1]) {
            return None;
        }
    }
    let pad = 2. * blocks[rows[0][0]].size;
    let extent = cols[cols.len() - 1] - cols[cols.len() - 2];
    Some([horizontal(t, t + pad), vertical(l - pad, l), horizontal(b - pad, b), vertical(r, r + extent)])
}

fn group(rows: &[Vec<usize>], blocks: &[Block], rules: &[[f64; 4]], used: &mut [bool], budget: &mut usize) -> Option<Table> {
    if rows.len() < 2 {
        return None;
    }
    let mut starts = Vec::new();
    let mut rect = [f64::INFINITY, f64::INFINITY, f64::NEG_INFINITY, f64::NEG_INFINITY];
    for &i in rows.iter().flatten() {
        let [l, b, r, t] = blocks[i].rect;
        rect = [l.min(rect[0]), b.min(rect[1]), r.max(rect[2]), t.max(rect[3])];
        starts.push(l);
    }
    starts.sort_unstable_by(f64::total_cmp);
    starts.dedup_by(|a, b| (*a - *b).abs() <= 4.01);
    if !(2..=MAX_COLS).contains(&starts.len()) || rows.iter().all(|r| r.len() * 2 < starts.len()) {
        return None;
    }
    let ruled = grid_lines(rows, blocks, &starts, rect, rules, budget);
    if ruled.is_none() && rows.iter().filter(|r| r.len() >= 2).count() < 3 {
        return None;
    }
    let mut grid = Vec::with_capacity(rows.len());
    for row in rows {
        let mut cells = Vec::new();
        let mut col = 0;
        let mut words = row.iter().copied().peekable();
        while col < starts.len() {
            let x = starts[col];
            while words.peek().is_some_and(|&i| blocks[i].rect[0] < x - 4.01) {
                words.next();
            }
            let mut cell = Cell { text: String::new(), size: 11., bold: false, italic: false, color: [0.; 3], span: 1 };
            if let Some(i) = words.next_if(|&i| (blocks[i].rect[0] - x).abs() <= 4.01) {
                let b = &blocks[i];
                let span = starts[col + 1..].partition_point(|&v| v < b.rect[2] - 0.5) + 1;
                cell = Cell { text: b.text.clone(), bold: b.bold, italic: b.italic, size: b.size, color: b.color, span };
                used[i] = true;
            }
            col += cell.span;
            cells.push(cell);
        }
        grid.push(cells);
    }
    rect[2] += 4.;
    Some(Table { cols: starts, rows: grid, rect, ruled })
}
pub(crate) fn tables(blocks: &[Block], rules: &[[f64; 4]]) -> (Vec<Table>, Vec<bool>) {
    let mut used = vec![false; blocks.len()];
    let mut out = Vec::new();
    let mut current = Vec::<Vec<usize>>::new();
    let mut budget = 4_000_000;
    let mut flush = |batch: &mut Vec<Vec<usize>>| {
        if let Some(t) = group(batch, blocks, rules, &mut used, &mut budget) {
            out.push(t)
        }
        batch.clear();
    };
    for row in bands(blocks, &[]) {
        let first = &blocks[row[0]];
        let valid = row.len() <= MAX_COLS && !flow::bullet(&first.text) && row.iter().all(|&i| usable(&blocks[i]));
        let multiple = row.windows(2).any(|w| !inline(&blocks[w[0]], &blocks[w[1]]));
        let aligned = current.last().is_some_and(|r| {
            let a = &blocks[r[0]];
            (a.rect[0] - first.rect[0]).abs() <= 4. && a.rect[1] - first.rect[3] <= 4. * a.size.max(first.size)
        });
        if !valid || !aligned {
            flush(&mut current);
        }
        if valid && (multiple || (row.len() == 1 && aligned && first.rect[2] - first.rect[0] > first.size * 4.)) {
            current.push(row);
        } else {
            flush(&mut current);
        }
    }
    flush(&mut current);
    (out, used)
}

pub(crate) fn reading_order<T>(page: &Page, mut parts: Vec<([f64; 4], f64, T)>) -> Vec<T> {
    let mut counts = [0usize; 4];
    for b in &page.blocks {
        counts[((b.rotation / 90.).round() as i32).rem_euclid(4) as usize] += 1;
    }
    let turn = (1..4).find(|&i| counts[i] > page.blocks.len() / 2).unwrap_or(0);
    for (rect, _, _) in &mut parts {
        let [l, b, r, t] = *rect;
        *rect = match turn {
            1 => [b, -r, t, -l],
            2 => [-r, -t, -l, -b],
            3 => [-t, l, -b, r],
            _ => *rect,
        };
    }
    parts.sort_by(|a, b| b.0[3].total_cmp(&a.0[3]).then_with(|| a.0[0].total_cmp(&b.0[0])));
    let middle = if turn % 2 == 0 { page.width } else { page.height } / 2.;
    let mut out = Vec::with_capacity(parts.len());
    let mut group = Vec::new();
    let commit = |items: &mut Vec<([f64; 4], f64, T)>, dest: &mut Vec<T>| {
        let right = items.iter().filter(|(r, _, _)| r[0] >= middle).count();
        if right >= 2 && items.len() - right >= 2 {
            items.sort_by_key(|(r, _, _)| r[0] >= middle);
        }
        dest.extend(items.drain(..).map(|(_, _, v)| v));
    };
    for item in parts {
        if item.0[0] < middle && item.0[2] > middle {
            commit(&mut group, &mut out);
            out.push(item.2);
        } else {
            group.push(item);
        }
    }
    commit(&mut group, &mut out);
    out
}
pub(crate) fn items(pages: &[Page]) -> impl Iterator<Item = Item<'_>> {
    let normal = body_size(pages);
    pages.iter().enumerate().flat_map(move |(i, p)| {
        let (grids, skip) = tables(&p.blocks, &p.rules);
        let mut entries = Vec::new();
        for runs in flowing_paragraphs(&p.blocks, &skip, normal) {
            if let Some(r) = runs.first() {
                let mut rect = r.block.rect;
                for s in &runs {
                    rect[2] = rect[2].max(s.block.rect[2]);
                }
                let level = heading(&runs, normal);
                entries.push((rect, r.block.size, Item::Para(runs, level)));
            }
        }
        entries.extend(grids.into_iter().map(|g| (g.rect, normal, Item::Table(g))));
        entries.extend(p.images.iter().map(|im| (im.rect, normal, Item::Img(im))));
        (i != 0).then_some(Item::PageBreak).into_iter().chain(reading_order(p, entries))
    })
}
