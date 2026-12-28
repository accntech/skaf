use super::{BlockStyle, HashMap, Matrix, TextBlock, TextLine, paragraph_separator, same_base_font, same_font, strip_subset_tag, union};

use std::collections::HashSet;
type Rect = [f64; 4];
fn axes(line: &TextLine) -> [f64; 6] {
    Matrix(line.origin.tm).then(&Matrix(line.origin.ctm)).0
}
fn same_plane(a: &TextLine, b: &TextLine) -> bool {
    if a.scope != b.scope || a.paint != b.paint || a.containers != b.containers {
        return false;
    }
    let (u, v) = (axes(a), axes(b));
    for i in [0, 2] {
        let l = u[i].hypot(u[i + 1]);
        let r = v[i].hypot(v[i + 1]);
        if l <= 0. || r <= 0. || !l.is_finite() || !r.is_finite() {
            return false;
        }
        if (u[i] / l - v[i] / r).abs() >= 0.001 || (u[i + 1] / l - v[i + 1] / r).abs() >= 0.001 {
            return false;
        }
    }
    true
}
pub(super) fn row_rect(indices: &[usize], lines: &[TextLine]) -> Option<Rect> {
    let mut bounds = None;
    for &i in indices {
        if let Some(l) = lines.get(i) {
            bounds = Some(bounds.map_or(l.rect, |r| union(r, l.rect)))
        }
    }
    bounds
}
fn center(r: Rect) -> f64 {
    r[0].midpoint(r[2])
}
struct Own {
    left: f64,
    centre: f64,
    tolerance: f64,
}
fn commonest_edge(rows: impl Iterator<Item = (f64, f64)>, own: &Own) -> Option<f64> {
    let mut votes = HashMap::new();
    let mut most = 0usize;
    for (x, middle) in rows {
        let entry = votes.entry((x * 4.).round() as i64).or_insert((0usize, false));
        entry.0 += 1;
        most = most.max(entry.0);
        entry.1 |= (middle - own.centre).abs() >= own.tolerance;
    }
    let mut best = None;
    let mut count = 0;
    let mut last = 0.;
    for (bin, (n, distinct)) in votes {
        if n != most {
            continue;
        }
        count += 1;
        last = bin as f64 * 0.25;
        if distinct && best.is_none_or(|v: f64| ((last - own.left).abs(), last) < ((v - own.left).abs(), v)) {
            best = Some(last)
        }
    }
    if count == 1 { Some(last) } else { best }
}
pub(crate) fn alignment_frame(lines: &[TextLine], blocks: &[TextBlock], block: &TextBlock, style: &BlockStyle, draft: &str) -> Option<[f64; 2]> {
    if block.rows.len() != 1 || block.rotation.abs() > 0.01 || style.offset.is_some() || style.width.is_some() {
        return None;
    }
    if style.align.is_none() {
        let count = crate::paragraph_align::count(draft);
        if style.aligns.len() < count || style.aligns[..count].iter().any(Option::is_none) {
            return None;
        }
    }
    let [l, b, r, t] = block.rect;
    let tolerance = 0.5 * block.size.max(1.);
    let skip: HashSet<_> = block.lines.iter().copied().collect();
    let mut best = (f64::INFINITY, f64::INFINITY);
    let mut bounds = (block.editor_text == draft).then_some([l, r]);
    for other in blocks {
        let [x, y, end, top] = other.rect;
        if end <= l || x >= r || x > l + tolerance || other.lines.iter().any(|i| skip.contains(i)) {
            continue;
        }
        let Some(right) =
            other.rows.iter().filter_map(|s| row_rect(s, lines)).filter(|box_| (box_[0] - x).abs() < tolerance).map(|box_| box_[2]).reduce(f64::max)
        else {
            continue;
        };
        let score = (right - x, 0f64.max(y - t).max(b - top));
        if right.is_finite() && right + tolerance >= r && score.0 > r - l && score < best {
            bounds = Some([x, right]);
            best = score
        }
    }
    bounds
}
pub(crate) fn is_centred(block: &TextBlock, lines: &[TextLine], page_centre: f64, size: f64) -> bool {
    let middle = center(block.rect);
    if let [only] = block.rows.as_slice() {
        if (middle - page_centre).abs() >= size {
            return false;
        }
        let Some(row) = row_rect(only, lines) else { return false };
        let skip: HashSet<_> = block.lines.iter().copied().collect();
        let others = lines.iter().enumerate().filter(|(i, _)| !skip.contains(i)).map(|(_, line)| (line.rect[0], center(line.rect)));
        let own = Own { centre: middle, tolerance: size, left: block.rect[0] };
        return commonest_edge(others, &own).is_none_or(|edge| (edge - row[0]).abs() > 0.5 * size);
    }
    let (mut l, mut r) = (f64::INFINITY, f64::NEG_INFINITY);
    for indices in &block.rows {
        let Some(row) = row_rect(indices, lines) else { return false };
        if (center(row) - middle).abs() >= size {
            return false;
        }
        l = l.min(row[0]);
        r = r.max(row[0])
    }
    r - l > 0.5 * size
}
pub(super) fn across(line: &TextLine) -> f64 {
    let [x, y, ..] = axes(line);
    let scale = x.hypot(y);
    if scale <= 1e-9 || !scale.is_finite() { line.origin.k } else { scale }
}
fn hidden(line: &TextLine) -> bool {
    matches!(line.origin.state.render_mode, 3)
}
fn same_style(a: &TextLine, b: &TextLine) -> bool {
    if a.italic != b.italic || a.bold != b.bold || a.color != b.color || (a.size - b.size).abs() >= 0.01 {
        return false;
    }
    let shared = same_base_font(&a.base_font, &b.base_font) || [a, b].iter().all(|l| strip_subset_tag(&l.base_font).is_empty());
    shared && same_font(a, b.font.as_bytes(), &b.base_font, b.face.as_deref()) && (a.rotation() - b.rotation()).abs() < 0.01
}
fn marker(text: &str) -> bool {
    let s = text.trim_start();
    if s.starts_with(['•', '◦', '▪', '‣', '⁃', '*', '-', '–', '—']) {
        return true;
    }
    let Some(first) = s.as_bytes().first() else { return false };
    let tail = if first.is_ascii_digit() {
        s.trim_start_matches(|c: char| c.is_ascii_digit())
    } else if first.is_ascii_alphabetic() {
        &s[1..]
    } else {
        return false;
    };
    tail.strip_prefix(['.', ')']).is_some_and(|s| s.is_empty() || s.starts_with(char::is_whitespace))
}
fn leader_entry(text: &str) -> bool {
    let s = text.trim_end();
    let rest = s.trim_end_matches(|c: char| c.is_ascii_digit() || "ivxlcdmIVXLCDM".contains(c));
    if rest.len() == s.len() {
        return false;
    }
    let title = rest.trim_end_matches(|c: char| matches!(c, '.' | '…') || c.is_whitespace());
    let gap = &rest[title.len()..];
    (gap.contains('…') || gap.matches('.').take(3).count() == 3) && title.chars().any(char::is_alphabetic)
}
pub(crate) fn group_reading_blocks(lines: &[TextLine]) -> Vec<TextBlock> {
    let mut result = vec![];
    let mut ungrouped = 0;
    let mut end = 0;
    for run in lines.chunk_by(|a, b| (a.origin.baseline - b.origin.baseline).abs() < 0.2 * a.size.min(b.size) && same_plane(a, b)) {
        let start = end;
        end += run.len();
        if !run.iter().any(|l| l.text.contains(['.', '…'])) {
            continue;
        }
        let mut combined = String::new();
        for (i, part) in run.iter().enumerate() {
            if i > 0 && needs_gap(&combined, part, run[i - 1].rect[2], part.rect[0]) {
                combined.push(' ')
            }
            combined.push_str(&part.text)
        }
        if !leader_entry(&combined) {
            continue;
        }
        result.extend(layout(&lines[ungrouped..start], false));
        let mut single = run[0].clone();
        single.rect = run[1..].iter().fold(single.rect, |r, l| union(r, l.rect));
        single.text = combined;
        result.extend(layout(&[single], false));
        ungrouped = end
    }
    result.extend(layout(&lines[ungrouped..], false));
    result
}
fn needs_gap(s: &str, line: &TextLine, end: f64, start: f64) -> bool {
    start - end > line.size * 0.12 && !s.ends_with(char::is_whitespace) && !line.text.starts_with(char::is_whitespace)
}
struct Row {
    indices: Vec<usize>,
    bounds: Rect,
    frame: Rect,
    y: f64,
    marker: bool,
}
impl Row {
    fn first<'a>(&self, lines: &'a [TextLine]) -> &'a TextLine {
        &lines[self.indices[0]]
    }
    fn make(part: &[TextLine], start: usize) -> Self {
        let mut bounds = part[0].rect;
        let mut frame = part[0].frame_rect();
        for line in &part[1..] {
            bounds = union(bounds, line.rect);
            frame = union(frame, line.frame_rect())
        }
        let marker = part.iter().map(|l| l.text.trim_start()).find(|s| !s.is_empty()).is_some_and(marker);
        Self { bounds, frame, indices: (start..start + part.len()).collect(), y: part[0].frame_origin().1, marker }
    }
}
fn beside(a: &TextLine, b: &TextLine, editing: bool) -> bool {
    let (lo, hi) = (a.size.min(b.size), a.size.max(b.size));
    let dx = b.frame_rect()[0] - a.frame_rect()[2];
    if dx < -0.2 * lo || dx >= 1.5 * hi {
        return false;
    }
    if editing && (hidden(a) != hidden(b) || hidden(a) && dx >= 0.6 * hi) {
        return false;
    }
    let dy = (b.frame_origin().1 - a.frame_origin().1).abs();
    if dy >= 0.2 * lo && !(dx >= 0. && lo < 0.9 * hi && dy < 0.5 * hi) {
        return false;
    }
    if !same_plane(a, b) {
        return false;
    }
    let separate =
        a.origin.bt_op != b.origin.bt_op && dx <= lo * 0.01 && !a.text.ends_with(char::is_whitespace) && !b.text.starts_with(char::is_whitespace);
    match (editing, separate) {
        (true, false) => true,
        (true, true) => !same_style(a, b),
        (false, false) => same_style(a, b),
        (false, true) => false,
    }
}

// A paragraph break can depend on one preceding and one following line. Cache page and
// writing-space bounds per row, including rotations, instead of recomputing them per check.
fn continues(rows: &[Row], start: usize, i: usize, lines: &[TextLine], editing: bool) -> bool {
    let prev = &rows[i - 1];
    let current = &rows[i];
    let (a, b) = (prev.first(lines), current.first(lines));
    let gap = prev.y - current.y;
    let em = a.size.max(b.size).max(1.);
    if current.marker || gap <= 0.8 * a.size.min(b.size) || (a.origin.state.scale - b.origin.state.scale).abs() >= 1e-6 {
        return false;
    }
    if editing && (hidden(a) || hidden(b)) || !editing && !same_style(a, b) || !same_plane(a, b) {
        return false;
    }
    let (u, v) = (prev.frame, current.frame);
    let indent = v[0] - u[0];
    if indent.abs() >= em
        && (center(u) - center(v)).abs() >= em
        && (v[2] - u[2]).abs() >= em
        && !(indent > 0. && indent <= 3. * em && marker(&rows[start].first(lines).text))
    {
        return false;
    }
    if !super::super::row_style::compatible(&prev.indices, &current.indices, lines) {
        return false;
    }
    let mut leading = None;
    if i >= start + 2 {
        let prior = &rows[i - 2];
        let above = prior.first(lines);
        let step = (prior.y - prev.y).abs();
        if step > 0.4 * em {
            leading = Some(step)
        }
        if step > 0.8 * em && b.scope.is_none() && a.origin.bt_op != b.origin.bt_op && a.origin.bt_op == above.origin.bt_op {
            if gap > step * 1.15 {
                return false;
            }
            let w = prior.frame;
            let last_short = w[2].min(v[2]) - u[2] > em && (w[2] - v[2]).abs() < em && (w[0] - v[0]).abs() < em && indent.abs() < em;
            if last_short && a.origin.state.word_spacing == 0. && above.origin.state.word_spacing.abs() > 0. && b.origin.state.word_spacing.abs() > 0.
            {
                return false;
            }
        }
    }
    if leading.is_none() && a.origin.state.leading > 0. {
        let step = a.wrap_leading();
        if step.is_finite() && step > 0.4 * em {
            leading = Some(step)
        }
    }
    if let Some(step) = leading {
        return gap < step * 1.5;
    }
    let mut limit = em * 2.05;
    if let Some(next) = rows.get(i + 1) {
        let c = next.first(lines);
        let step = current.y - next.y;
        if step > em * 0.8 && same_plane(b, c) {
            let span = step.max(gap.abs());
            if span < em * 4.
                && (step - gap).abs() <= 0.08 * span + 0.5
                && (v[0] - next.frame[0]).abs() < em
                && b.size.min(c.size) >= 0.4 * b.size.max(c.size)
                && (editing || same_style(b, c))
            {
                return true;
            }
            limit = limit.min(step * 1.35);
        }
    }
    gap < limit
}
fn reflow(rows: &[Row], block: &TextBlock, lines: &[TextLine]) -> String {
    let mut output = String::with_capacity(block.editor_text.len());
    let mut parts = block.editor_text.split('\n');
    for (i, row) in rows.iter().enumerate() {
        let Some(part) = parts.next() else { return block.editor_text.clone() };
        if i > 0 {
            let first = row.first(lines);
            let [left, _, right, _] = rows[i - 1].bounds;
            let slack = block.rect[2] - right;
            let em = first.size.max(1.);
            let full = slack <= 0.75 * em && right - left >= 8. * em && row.bounds[2] - row.bounds[0] + em * 0.25 > slack;
            if first.hard_break || (!first.soft_break && !full) {
                output.push('\n')
            } else if output.ends_with('-') {
                output.pop();
            } else if !output.ends_with(char::is_whitespace) {
                output.extend(std::iter::repeat_n(' ', if first.soft_break { first.soft_gap } else { 1 }))
            }
        }
        output.push_str(part)
    }
    if parts.next().is_some() { block.editor_text.clone() } else { output }
}
fn weighted_size(block: &TextBlock, lines: &[TextLine]) -> Option<f64> {
    let mut items = vec![];
    let mut n = 0;
    for &index in &block.lines {
        let line = &lines[index];
        if line.size > 0. && line.size.is_finite() {
            let count = line.text.split_whitespace().count().max(1);
            items.push((line.size, count));
            n += count
        }
    }
    items.sort_unstable_by(|a, b| a.0.total_cmp(&b.0));
    let mut seen = 0;
    let mut low = None;
    for (size, count) in items {
        seen += count;
        if seen > (n - 1) / 2 {
            low.get_or_insert(size);
        }
        if seen > n / 2 {
            return low.map(|lo: f64| lo.midpoint(size));
        }
    }
    None
}
fn build(rows: &[Row], lines: &[TextLine]) -> TextBlock {
    let first = rows[0].first(lines);
    let n = rows.iter().map(|r| r.indices.len()).sum();
    let mut block = TextBlock {
        base_font: first.base_font.clone(),
        color: first.color,
        bold: first.bold,
        italic: first.italic,
        size: first.size,
        rotation: first.rotation(),
        invisible: true,
        paint_order: 0,
        rect: rows[0].bounds,
        spans: Vec::with_capacity(n),
        lines: Vec::with_capacity(n),
        rows: Vec::with_capacity(rows.len()),
        text: String::new(),
        editor_text: String::new(),
        reflow_text: String::new(),
    };
    for row in rows {
        let s = &mut block.editor_text;
        if !block.rows.is_empty() {
            s.push('\n')
        }
        let start = s.len();
        let mut right = None;
        for &id in &row.indices {
            let l = &lines[id];
            let frame = l.frame_rect();
            if right.is_some_and(|end| needs_gap(s, l, end, frame[0])) {
                s.push(' ')
            }
            right = Some(frame[2]);
            let from = s.len();
            s.push_str(&l.text);
            block.spans.push((from..s.len(), id));
            block.invisible &= hidden(l);
            if let Some(&order) = l.ops.iter().max() {
                block.paint_order = block.paint_order.max(order);
            }
        }
        if block.text.ends_with('-') {
            block.text.pop();
        } else if !block.text.is_empty() {
            block.text.push(' ')
        }
        block.text.push_str(s[start..].trim_matches(paragraph_separator));
        block.lines.extend(&row.indices);
        block.rect = union(block.rect, row.bounds);
        block.rows.push(row.indices.clone())
    }
    block.reflow_text = reflow(rows, &block, lines);
    if block.invisible
        && n > 1
        && let Some(median) = weighted_size(&block, lines)
    {
        block.size = median
    }
    block
}
fn layout(lines: &[TextLine], editing: bool) -> Vec<TextBlock> {
    let mut start = 0;
    let rows: Vec<_> = lines
        .chunk_by(|a, b| beside(a, b, editing))
        .map(|part| {
            let row = Row::make(part, start);
            start += part.len();
            row
        })
        .collect();
    let mut groups = vec![];
    start = 0;
    for i in 1..=rows.len() {
        if i == rows.len() || !continues(&rows, start, i, lines, editing) {
            groups.push(build(&rows[start..i], lines));
            start = i
        }
    }
    groups
}
pub(crate) fn group_blocks(lines: &[TextLine]) -> Vec<TextBlock> {
    layout(lines, true)
}
#[cfg(test)]
mod commonest_edge_tests {
    use super::{Own, commonest_edge};

    /// A paragraph centred on 0 whose centre another row shares within 10.
    fn own(left: f64) -> Own {
        Own { left, centre: 0.0, tolerance: 10.0 }
    }

    /// A row with this left edge, centred away from the paragraph's centre.
    fn off(left: f64) -> (f64, f64) {
        (left, 1000.0)
    }

    /// A row with this left edge, centred on the paragraph's centre.
    fn on(left: f64) -> (f64, f64) {
        (left, 0.0)
    }

    #[test]
    fn the_commonest_left_edge_wins() {
        assert_eq!(commonest_edge([off(72.0), off(72.0), off(100.0)].into_iter(), &own(300.0)), Some(72.0));
        assert_eq!(commonest_edge(std::iter::empty(), &own(72.0)), None);
        // Quarter-point buckets: 72.1 and 72.0 are one edge.
        assert_eq!(commonest_edge([off(72.1), off(72.0), off(100.0)].into_iter(), &own(300.0)), Some(72.0));
    }

    /// #9327: three rows of different widths give three edges seen once each. Every run picks the same one, the one
    /// nearest the paragraph's own left edge, then the leftmost; a fresh map each time had its own order.
    #[test]
    fn a_tie_between_edges_is_broken_the_same_way_every_time() {
        for _ in 0..64 {
            let rows = || [off(150.0), off(120.0), off(180.0)].into_iter();
            assert_eq!(commonest_edge(rows(), &own(175.0)), Some(180.0));
            assert_eq!(commonest_edge(rows(), &own(135.0)), Some(120.0), "equally near: the leftmost");
            assert_eq!(
                commonest_edge([off(150.0), off(120.0), off(180.0), off(120.0)].into_iter(), &own(180.0)),
                Some(120.0),
                "a commoner edge still wins"
            );
            // The paragraph's own edge counts unrounded: 135.1 is nearer 150 than 120.
            assert_eq!(commonest_edge(rows(), &own(135.1)), Some(150.0), "a fraction nearer is nearer");
        }
    }

    /// Rows centred on the paragraph's own centre are no evidence of a left edge when edges tie: on a page of centred
    /// rows no edge is the page's, even one a few points from the paragraph's own.
    #[test]
    fn centred_rows_tied_on_their_edges_are_not_a_left_edge() {
        for _ in 0..64 {
            assert_eq!(commonest_edge([on(150.0), on(120.0), on(180.0)].into_iter(), &own(152.0)), None);
            // A row that is not centred on the paragraph's centre is: the tie goes to it, however far it is.
            assert_eq!(commonest_edge([on(150.0), off(72.0), on(180.0)].into_iter(), &own(152.0)), Some(72.0));
            // Not tied, a commoner edge wins whatever centres its rows have.
            assert_eq!(commonest_edge([on(150.0), on(120.0), on(120.0)].into_iter(), &own(152.0)), Some(120.0));
        }
    }
}
