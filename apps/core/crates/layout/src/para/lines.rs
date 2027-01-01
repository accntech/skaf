//! Assemble shaped paragraph clusters into rows and assign their paint positions.
use super::bidi;
use super::grid::{Exclusion, Grid};
use super::justify::{HYPHENATION_ZONE, hyphen_glyph, shrink_line_spaces, space_room};
use super::model::{ClKind, Cluster, Line, LineEnd, ParaEnv};
use super::paragraph;
use super::tabs;
use super::{Align, Arc, Level, LevelSuffix, LineSpacing, MathJc, ParaLayout, TabAlign, TabLeader, TabStop, VecDeque, WrapText};

mod line_measure;
mod line_wrap;

use line_measure::baseline_offset;
pub(crate) use line_wrap::block_spans;
use line_wrap::{mirror, row_spans};

const EDGE_TOLERANCE: f32 = 0.01;
const MIN_LINE_WIDTH: f32 = 1.0;
const SEARCH_LIMIT: usize = 50;
const MAX_LINES: usize = 200_000;

struct Breaker<'a> {
    properties: document::resolve::ResolvedPara,
    exclusions: &'a [Exclusion],
    width: f32,
    right: f32,
    first_left: f32,
    style: u32,
    grid: Option<Grid>,
    listed: Option<&'a Level>,
    estimated_height: f32,
    table_height: f32,
    before: f32,
    current: bool,
    floats_override_indent: bool,
    expand_manual_break: bool,
    shrink: bool,
    hyphen_zone: f32,
    hyphen_limit: usize,
    justified_gaps: Vec<bool>,
    word_width: Vec<f32>,
    hyphen_width: Vec<(u32, u32, f32)>,
    tabs: TabGrid,
    joined: bool,
    reorder: bool,

    lines: Vec<Line>,
    cluster: usize,
    top: f32,
    first_x: Option<f32>,
    row_start: usize,
    available: VecDeque<(f32, f32)>,
    skipped: usize,
    keep_before_band: bool,
    label_shift: [f32; 2],
    scratch: ScanScratch,
    tab_overflow: Option<usize>,
    advance_to: Option<f32>,
    hyphen_streak: usize,
}

#[derive(Clone, Copy)]
struct Span {
    left: f32,
    right: f32,
    indent: f32,
    narrowed: bool,
    beside: bool,
}

/// Position the paragraph's implicit tab stops in the same frame as explicit stops.
struct TabGrid {
    pitch: f32,
    origin: f32,
    hanging: Option<f32>,
}

impl TabGrid {
    fn new(default_pitch: f32, odf_tabs_from_indent: bool, p: &document::resolve::ResolvedPara) -> Self {
        Self {
            pitch: default_pitch,
            origin: if odf_tabs_from_indent { p.indent_left } else { 0.0 },
            hanging: (p.indent_first < 0.0).then_some(p.indent_left),
        }
    }

    fn next(&self, from: f32, stops: &[TabStop]) -> TabStop {
        tabs::next_tab(from, stops, self.pitch, self.hanging, self.origin)
    }

    fn matches_hanging_stop(&self, stop: &TabStop) -> bool {
        self.hanging.is_some_and(|hanging| (stop.pos - hanging).abs() < EDGE_TOLERANCE)
    }
}

#[derive(Default)]
struct ScanScratch {
    positions: Vec<f32>,
    leaders: Vec<(usize, TabLeader)>,
    aligned_tabs: Vec<usize>,
}

#[derive(Clone, Copy)]
enum ScanCompletion {
    Place(LineEnd),
    RetrySpan,
}

#[derive(Clone, Copy)]
struct ActiveTab {
    index: usize,
    stop: TabStop,
    origin: f32,
    shift: f32,
    decimal: Option<DecimalRead>,
}

struct Scan {
    span: Span,
    first: usize,
    index: usize,
    x: f32,
    origin: f32,
    xs: Vec<f32>,
    leaders: Vec<(usize, TabLeader)>,
    completion: ScanCompletion,
    last_break: Option<usize>,
    last_plain: Option<(usize, f32)>,
    word_x: f32,
    spaces_x: f32,
    space_width: f32,
    spaces: u32,
    can_hyphenate: bool,
    pending: Option<ActiveTab>,
    shrink_after_tab: bool,
    hanging_tab: Option<usize>,
    non_left_tabs: Vec<usize>,
    resume_at: Option<f32>,
    behind_float: Option<f32>,
    has_content: bool,
    takes_room: bool,
}

#[derive(Clone, Copy)]
struct DecimalRead {
    next: usize,
    // The decimal marker does not contribute to its own alignment width.
    progress: DecimalProgress,
}

#[derive(Clone, Copy)]
enum DecimalProgress {
    Scanning(f32),
    Aligned(f32),
}

pub(super) fn break_lines(layout: &mut ParaLayout, env: &ParaEnv, style: u32, level: Option<&Level>, text: &str) {
    let width = env.width.max(MIN_LINE_WIDTH);
    let mirrored = layout.rp.bidi.then(|| mirror(env.exclusions, width));
    let mut flow = Breaker::new(layout, env, mirrored.as_deref().unwrap_or(env.exclusions), style, level, text);
    while flow.read_row_fragment(layout) {}
    flow.publish(layout);
}

impl<'a> Breaker<'a> {
    fn read_row_fragment(&mut self, layout: &mut ParaLayout) -> bool {
        loop {
            let span = self.span(layout);
            let mut line = Scan::open(self, layout, span);
            line.read(self, layout);
            if let ScanCompletion::Place(end) = line.completion {
                let committed = self.record(layout, line, end);
                return !self.advance(layout, committed);
            }

            self.try_next_span(&line);
            self.scratch = ScanScratch { positions: line.xs, leaders: line.leaders, aligned_tabs: line.non_left_tabs };
            self.scratch.positions.clear();
            self.scratch.leaders.clear();
            self.scratch.aligned_tabs.clear();
        }
    }

    fn new(layout: &mut ParaLayout, env: &ParaEnv<'_>, exclusions: &'a [Exclusion], style: u32, listed: Option<&'a Level>, text: &str) -> Self {
        let p = layout.rp.clone();
        let settings = &env.doc.settings;
        let current = settings.effective_compat_mode() >= document::COMPAT_MODE_CURRENT;
        let width = env.width.max(MIN_LINE_WIDTH);
        let first_left = p.indent_left + p.indent_first;
        let multiplier = if let LineSpacing::Multiple(value) = p.line_spacing { value } else { 1.0 };
        let estimated_height = layout.styles.get(style as usize).map_or(14.0, |style| (style.ascent + style.descent) * multiplier).max(1.0);
        let table_height = if let LineSpacing::Physical { length: value, exact: true } = p.line_spacing { value } else { estimated_height };
        let zone = settings.hyphenation_zone;
        let hyphen_zone = if zone.is_finite() && zone >= 0.0 { zone } else { HYPHENATION_ZONE };
        let tabs = TabGrid::new(settings.default_tab, settings.odf.is_some_and(|o| o.tabs_from_indent), &p);
        let grid = (env.grid.baseline_pitch().is_some() && p.snap_to_grid).then_some(env.grid);
        Self {
            right: (width - p.indent_right).max(MIN_LINE_WIDTH),
            width,
            first_left: if env.joined { first_left.min(0.0) } else { first_left },
            exclusions,
            style,
            grid,
            listed,
            estimated_height,
            table_height,
            before: env.space_before,
            current,
            floats_override_indent: !current
                && settings.do_not_suppress_indentation
                && listed.is_none()
                && layout.label.is_none()
                && layout.drop_cap.is_none(),
            expand_manual_break: !settings.do_not_expand_shift_return,
            shrink: current && p.align == Align::Justify,
            hyphen_zone: hyphen_zone.min(1584.0),
            hyphen_limit: settings.consecutive_hyphen_limit as usize,
            justified_gaps: mark_aksara_gaps(layout, text),
            word_width: paragraph::word_widths(&layout.clusters, &layout.hyph_after),
            hyphen_width: Vec::new(),
            tabs,
            joined: env.joined,
            reorder: p.bidi || !layout.bidi_levels.is_empty(),
            properties: p,
            lines: Vec::new(),
            cluster: 0,
            top: 0.0,
            first_x: None,
            row_start: 0,
            available: VecDeque::new(),
            skipped: 0,
            keep_before_band: true,
            label_shift: [0.0; 2],
            scratch: ScanScratch::default(),
            tab_overflow: None,
            advance_to: None,
            hyphen_streak: 0,
        }
    }

    fn first(&self) -> bool {
        self.lines.is_empty()
    }

    fn indent(&self) -> f32 {
        if self.first() && !(self.joined && self.top > 0.0) { self.first_left } else { self.properties.indent_left }
    }

    fn left_edge(&self, layout: &ParaLayout) -> f32 {
        match layout.drop_cap {
            Some((_, lines, width)) if width > 0.0 && self.lines.len() < lines as usize => self.first_left.max(self.properties.indent_left) + width,
            _ => self.indent(),
        }
    }

    fn hit(&self, exclusion: &Exclusion, left: f32) -> bool {
        exclusion.intersects_row(self.top, self.estimated_height, self.table_height, left, self.right)
    }

    fn span(&mut self, layout: &ParaLayout) -> Span {
        let indent = self.indent();
        loop {
            let (left, right, narrowed, beside) = if let Some((left, right)) = self.available.pop_front() {
                (left, right, true, self.lines.len() > self.row_start)
            } else {
                let (left, right, narrowed) = self.clear_span(layout);
                (left, right, narrowed, false)
            };
            let passed = self.advance_to.is_some_and(|position| position >= right - EDGE_TOLERANCE);
            if !passed || self.available.is_empty() {
                return Span { left, right, narrowed, beside, indent };
            }
        }
    }

    fn clear_span(&mut self, layout: &ParaLayout) -> (f32, f32, bool) {
        let mut jumps = 0;
        let mut slots = 0;
        loop {
            let left = self.left_edge(layout);
            if jumps < SEARCH_LIMIT && self.first() && self.keep_before_band && self.before > 0.0 {
                let y = self.top - self.before;
                let h = self.estimated_height + self.before;
                let table = self.table_height + self.before;
                let bottom = self
                    .exclusions
                    .iter()
                    .filter(|area| area.top_bottom && area.intersects_row(y, h, table, left, self.right))
                    .map(|area| area.bottom + self.before)
                    .reduce(f32::max);
                if let Some(bottom) = bottom.filter(|&bottom| bottom > self.top) {
                    self.top = bottom;
                    jumps += 1;
                    continue;
                }
            }

            let row = (self.top, self.estimated_height, self.table_height);
            match row_spans(self.exclusions, row, (left, self.right), self.floats_override_indent, self.current) {
                Ok(mut spans) => {
                    if let Some((a, b)) = spans.pop_front() {
                        let moved = if self.floats_override_indent { (a - left).abs() > EDGE_TOLERANCE } else { a > left };
                        let narrowed = moved || b < self.right || !spans.is_empty();
                        self.available = spans;
                        self.row_start = self.lines.len();
                        return (a, b.max(a + MIN_LINE_WIDTH), narrowed);
                    }
                }
                Err(bottom) if jumps < SEARCH_LIMIT && bottom > self.top => {
                    if let Some((y, jumped)) = self.contour_slot(left, bottom, slots) {
                        self.top = y;
                        slots += 1;
                        jumps += usize::from(jumped);
                    } else {
                        self.top = bottom;
                        jumps += 1;
                    }
                    self.keep_before_band = false;
                    continue;
                }
                Err(_) => {}
            }
            self.row_start = self.lines.len();
            return (left, self.right.max(left + MIN_LINE_WIDTH), false);
        }
    }

    fn contour_slot(&self, left: f32, bottom: f32, used: usize) -> Option<(f32, bool)> {
        let pitch = self.lines.last().filter(|line| line.height > 0.0).map_or_else(|| self.pitch(), |line| line.height);
        if !pitch.is_finite() || pitch <= 0.0 {
            return None;
        }
        let mut blocked = false;
        for area in self.exclusions.iter().filter(|area| self.hit(area, left)) {
            blocked = true;
            if !area.tight || area.top_bottom || area.table {
                return None;
            }
        }
        if !blocked {
            return None;
        }
        let count = ((bottom - self.top) / pitch - 1e-4).ceil().max(1.0);
        let jump = count > 16_usize.saturating_sub(used) as f32;
        Some((self.top + if jump { pitch * count } else { pitch }, jump))
    }

    fn pitch(&self) -> f32 {
        let estimate = self.estimated_height;
        let snap = |height| self.grid.as_ref().map_or(height, |grid| grid.snap_height(height));
        match self.properties.line_spacing {
            LineSpacing::Physical { length: points, exact: true } => points,
            LineSpacing::Physical { length: points, exact: false } => snap(estimate).max(points),
            LineSpacing::Multiple(factor) if self.grid.is_some() => snap(estimate / factor.max(f32::EPSILON)) * factor,
            LineSpacing::Multiple(_) => estimate,
        }
    }

    fn try_next_span(&mut self, line: &Scan) {
        self.skipped += 1;
        if !self.available.is_empty() {
            self.advance_to = line.resume_at;
        } else if self.lines.len() > self.row_start {
            self.close_row();
        } else {
            self.keep_before_band = false;
            let below = self.exclusions.iter().filter(|area| self.hit(area, line.span.indent)).map(|area| area.bottom).reduce(f32::min);
            self.top =
                below.map_or(self.top + self.estimated_height, |bottom| self.contour_slot(line.span.indent, bottom, 0).map_or(bottom, |(y, _)| y));
        }
    }

    fn close_row(&mut self) {
        if let Some(pieces) = self.lines.get_mut(self.row_start..) {
            self.top += bidi::even_row(pieces);
        }
    }

    fn tab_at(&self, layout: &ParaLayout, index: usize) -> Option<TabStop> {
        let at = layout.ptabs.binary_search_by_key(&index, |tab| tab.0).ok()?;
        let &(_, alignment, relative, leader) = layout.ptabs.get(at)?;
        Some(tabs::ptab_stop(alignment, relative, leader, self.width, (self.properties.indent_left, self.properties.indent_right)))
    }

    fn ordinary_tab(&self, from: f32) -> TabStop {
        self.tabs.next(from, &self.properties.tabs)
    }

    fn place_label(&self, layout: &mut ParaLayout, left: f32) -> f32 {
        let Some(label) = &mut layout.label else { return left };
        let width = label.width;
        let shift = match self.listed.map(|level| level.align) {
            Some(Align::Center) => width / 2.0,
            Some(Align::Right) => width,
            _ => 0.0,
        };
        label.x = left - shift;
        let end = label.x + width;
        match self.listed.map_or(LevelSuffix::Tab, |value| value.suffix) {
            LevelSuffix::Nothing => end,
            LevelSuffix::Space => end + layout.styles.get(label.style as usize).map_or(3.0, |style| style.size * 0.25),
            LevelSuffix::Tab if width <= EDGE_TOLERANCE && (end - self.properties.indent_left).abs() <= EDGE_TOLERANCE => end,
            LevelSuffix::Tab => {
                let tab = self.ordinary_tab(end).pos;
                self.listed
                    .and_then(|level| level.tab)
                    .filter(|&level_tab| level_tab.is_finite() && level_tab > end + EDGE_TOLERANCE && level_tab < tab)
                    .unwrap_or(tab)
            }
        }
    }

    fn record(&mut self, layout: &mut ParaLayout, mut scan: Scan, end: LineEnd) -> LineEnd {
        if end == LineEnd::Wrap
            && let Some(behind) = scan.behind_float
        {
            self.advance_to = Some(scan.x.max(behind));
        }
        if matches!(end, LineEnd::Wrap | LineEnd::Para) {
            let delta = if end == LineEnd::Wrap && scan.index > scan.first { end_kerning(layout, scan.index - 1) } else { 0.0 };
            scan.resolve(layout, delta);
        }
        let c0 = scan.first;
        let mut c1 = scan.index.max(c0);
        if c1 == c0 && c0 < layout.clusters.len() {
            c1 += 1;
            scan.index = c1;
        }
        let hyphen = if end == LineEnd::Wrap && c1 > c0 && has_hyphen(layout, c1 - 1) {
            layout.clusters.get(c1 - 1).map(|cluster| hyphen_glyph(layout, cluster.style, &mut self.hyphen_width))
        } else {
            None
        };
        scan.finish_positions(layout, c1, hyphen.map_or(0.0, |glyph| glyph.2));
        let metrics = self.measure(layout, (c0, c1));
        self.align(layout, &mut scan, c1, end);
        self.scratch.aligned_tabs = std::mem::take(&mut scan.non_left_tabs);
        self.scratch.aligned_tabs.clear();
        if self.first_x.is_none() {
            self.first_x = scan.xs.first().copied();
        }
        let start = layout.clusters.get(c0).map_or(layout.text_len, |cluster| cluster.start);
        let stop = if c1 > c0 { layout.clusters.get(c1 - 1).map_or(layout.text_len, |cluster| cluster.end) } else { start };
        let span = scan.span;
        let mut line = Line {
            c0,
            c1,
            start,
            stop,
            end,
            hyphen,
            top: self.top,
            height: metrics.height,
            baseline: metrics.baseline,
            text_asc: metrics.text_asc,
            text_desc: metrics.text_desc,
            leading: metrics.leading,
            left: span.left,
            right: span.right,
            beside: span.beside,
            rtl: self.properties.bidi,
            xs: scan.xs,
            leaders: scan.leaders,
            vis: Vec::new(),
        };
        if self.reorder {
            bidi::reorder_line(layout, &mut line, self.width);
        }
        self.lines.push(line);
        self.skipped = 0;
        self.cluster = scan.index;
        self.hyphen_streak = if hyphen.is_some() { self.hyphen_streak.saturating_add(1) } else { 0 };
        end
    }

    fn advance(&mut self, layout: &ParaLayout, reason: LineEnd) -> bool {
        let terminal = self.cluster >= layout.clusters.len();
        if terminal || reason != LineEnd::Wrap {
            self.available.clear();
        }
        if self.available.is_empty() {
            self.close_row();
        }
        if terminal && reason.explicit() {
            self.append_mark(layout);
        }
        terminal || self.lines.len() > MAX_LINES
    }

    fn append_mark(&mut self, layout: &ParaLayout) {
        let (asc, desc) = layout.styles.get(self.style as usize).map_or((10.0, 3.0), |style| style.shifted(style.ascent, style.descent));
        let full = asc + desc;
        let size = self.grid.as_ref().map_or(full, |grid| grid.snap_height(full));
        let h = match self.properties.line_spacing {
            LineSpacing::Multiple(multiplier) => size * multiplier,
            LineSpacing::Physical { length: minimum, exact: false } => size.max(minimum),
            LineSpacing::Physical { length: points, exact: true } => points,
        };
        let start = self.properties.indent_left;
        let spare = (self.right - start).max(0.0);
        let offset = alignment_offset(self.properties.align, spare);
        let (x, left, right) = if self.properties.bidi {
            let from = self.width - start;
            (from - offset, self.width - self.right, from)
        } else {
            (start + offset, start, self.right)
        };
        let baseline = if self.grid.is_some() { h - desc } else { baseline_offset(self.properties.line_spacing, asc, h, desc) };
        let n = layout.clusters.len();
        self.lines.push(Line {
            top: self.top,
            height: h,
            baseline: self.top + baseline,
            text_asc: asc,
            text_desc: desc,
            leading: (h - baseline - desc).max(0.0),
            c0: n,
            c1: n,
            xs: vec![x],
            leaders: Vec::new(),
            end: LineEnd::Para,
            start: layout.text_len,
            stop: layout.text_len,
            left,
            right,
            hyphen: None,
            beside: false,
            vis: Vec::new(),
            rtl: self.properties.bidi,
        });
        self.top += h;
    }

    fn align(&mut self, layout: &ParaLayout, line: &mut Scan, end: usize, reason: LineEnd) {
        let from = line.first;
        let content_end = line.ink_edge(layout, end);
        let slack = line.span.right - content_end;
        let clusters = layout.clusters.get(from..end).unwrap_or_default();
        let tab = clusters.iter().rposition(|cluster| cluster.kind == ClKind::Tab).map(|at| from + at);
        let after = tab.map_or(from, |tab| tab + 1);
        let display = in_line(&layout.displays, from, end, |item| item.0).map(|item| item.1);
        let alignment = if self.joined && self.first() { Align::Left } else { self.properties.align };
        let shift = match display {
            Some(MathJc::Left) => 0.0,
            Some(MathJc::Right) => slack,
            Some(_) => slack / 2.0,
            None => alignment_offset(alignment, slack),
        };
        if shift > 0.0 && slack > 0.0 {
            let absolute_tabs = in_line(&layout.ptabs, from, end, |item| item.0).is_some();
            let move_all = display.is_none() && layout.label.is_none() && !self.properties.bidi && !absolute_tabs;
            let start = if move_all { 0 } else { after - from };
            for x in line.xs.iter_mut().skip(start) {
                *x += shift;
            }
            if tab.is_none()
                && let Some(value) = self.label_shift.get_mut(self.lines.len())
            {
                *value = shift;
            }
        }

        if display.is_some() {
            return;
        }
        if self.shrink && slack < 0.0 && tab.is_none_or(|index| !line.non_left_tabs.contains(&index)) {
            shrink_line_spaces(layout, &mut line.xs, (from, after), end, content_end, slack);
        } else {
            let should_stretch = alignment == Align::Distribute
                || alignment == Align::Justify && (reason == LineEnd::Wrap || reason == LineEnd::LineBreak && self.expand_manual_break);
            if should_stretch && slack > 0.0 {
                stretch(layout, &mut line.xs, (from, after, end), (content_end, slack), alignment == Align::Distribute, &self.justified_gaps);
            }
        }
    }

    fn publish(mut self, layout: &mut ParaLayout) {
        self.drop_cap(layout);
        (layout.lines, layout.height, layout.row_est) = (self.lines, self.top, self.estimated_height);
        if layout.label.is_some() {
            let first = layout.label_line();
            let offset = self.label_shift.get(first).copied().unwrap_or_default();
            if let Some(label) = layout.label.as_mut() {
                let logical = label.x + offset;
                label.x = if self.properties.bidi { self.width - logical - label.width } else { logical };
            }
        }
    }

    fn drop_cap(&mut self, layout: &mut ParaLayout) {
        let Some((clusters, rows, space)) = layout.drop_cap else { return };
        let rows = rows as usize;
        let Some(first) = self.lines.first() else { return };
        let Some(last) = self.lines.get(rows.min(self.lines.len()).saturating_sub(1)) else { return };
        let missing_rows = self.lines.len() < rows;
        let dy = if missing_rows { (rows as f32 - 1.0) * first.height } else { last.baseline - first.baseline };
        let x = self.first_x.unwrap_or_default();
        let indent = self.properties.indent_left;
        let dx = if self.properties.drop_cap_margin {
            let edge = self.first_left.min(indent);
            (x - edge).max(0.0) + layout.drop_cap_w + self.properties.drop_cap_distance
        } else {
            space.min(x - self.first_left.max(indent))
        };
        let dx = if self.properties.bidi { layout.drop_cap_w - dx } else { dx };
        if missing_rows {
            self.top = self.top.max(first.top + first.height * rows as f32);
        }
        for cluster in layout.clusters.get(..clusters).unwrap_or_default() {
            for glyph in layout.glyphs.get_mut(cluster.g0 as usize..cluster.g1 as usize).into_iter().flatten() {
                glyph.offset[0] -= dx;
                glyph.offset[1] -= dy;
            }
        }
    }
}

fn alignment_offset(align: Align, slack: f32) -> f32 {
    match align {
        Align::Center => slack / 2.0,
        Align::Right => slack,
        _ => 0.0,
    }
}

fn in_line<T>(values: &[T], first: usize, end: usize, at: impl Fn(&T) -> usize) -> Option<&T> {
    values.get(values.partition_point(|item| at(item) < first)).filter(|item| at(item) < end)
}

pub(crate) fn takes_room(cluster: &Cluster) -> bool {
    match cluster.kind {
        ClKind::Marker => false,
        ClKind::Object(_) => cluster.adv != 0.0 || cluster.obj_h != 0.0,
        _ => true,
    }
}

fn ends_text(kind: ClKind) -> bool {
    matches!(kind, ClKind::Space | ClKind::Marker) || kind.explicit_end().is_some()
}

fn blank(cluster: &Cluster) -> bool {
    ends_text(cluster.kind) || !takes_room(cluster)
}

fn stretch(
    layout: &ParaLayout,
    positions: &mut [f32],
    (first, after_tab, end): (usize, usize, usize),
    (content_end, room): (f32, f32),
    distribute: bool,
    aksara: &[bool],
) {
    let line = layout.clusters.get(after_tab..end).unwrap_or_default();
    let Some(start) = line.iter().position(|cluster| !blank(cluster)) else { return };
    if distribute {
        let last = line.iter().rposition(|cluster| !blank(cluster)).unwrap_or(start);
        let slots = last.saturating_sub(start).max(1) as f32;
        let point = room / slots;
        for (offset, x) in positions.iter_mut().skip(after_tab + start - first).enumerate() {
            *x += point * (offset as f32).min(slots);
        }
        return;
    }
    let begins_at = after_tab + start;
    let participates = |index: usize, x: f32| {
        (index + 1 < end && aksara.get(index) == Some(&true))
            || (x < content_end - EDGE_TOLERANCE && layout.clusters.get(index).is_some_and(|c| c.kind == ClKind::Space))
    };
    let count =
        positions.iter().enumerate().skip(begins_at - first).take(end - begins_at).filter(|&(slot, &x)| participates(slot + first, x)).count();
    if count == 0 {
        return;
    }
    let mut add = 0.0;
    let per_gap = room / count as f32;
    for (slot, x) in positions.iter_mut().enumerate().skip(begins_at - first).take(end - begins_at) {
        let gap = participates(slot + first, *x);
        *x += add;
        if gap {
            add += per_gap;
        }
    }
    if let Some(last) = positions.last_mut() {
        *last += add;
    }
}

fn mark_aksara_gaps(layout: &mut ParaLayout, text: &str) -> Vec<bool> {
    if layout.rp.align != Align::Justify || text.is_ascii() {
        return Vec::new();
    }
    let script = |value: &Cluster| {
        if value.kind != ClKind::Text {
            return None;
        }
        let cp = u32::from(text.get(value.start..value.end)?.chars().next()?);
        match cp {
            0x1B05..=0x1B33 | 0x1B45..=0x1B4C => Some(1),
            0xA984..=0xA9B2 => Some(2),
            0x11F02 | 0x11F04..=0x11F10 | 0x11F12..=0x11F33 => Some(3),
            _ => None,
        }
    };
    let mut output = Vec::new();
    let mut prior = None;
    let mut joined = layout.joined_cluster_starts.iter().copied().peekable();
    let (mut previous, tail) = match layout.clusters.as_mut_slice().split_first_mut() {
        Some((first, rest)) => (first, rest),
        None => return output,
    };
    if joined.peek() != Some(&previous.start) {
        prior = script(previous);
    }
    for (offset, next) in tail.iter_mut().enumerate() {
        while joined.next_if(|&start| start < next.start).is_some() {}
        if joined.peek() != Some(&next.start) {
            let next_script = script(next);
            if next_script.is_some() && prior == next_script && next.g1 > next.g0 && previous.kind == ClKind::Text && previous.end == next.start {
                previous.break_after = true;
                output.resize(offset, false);
                output.push(true);
            }
            prior = next_script;
        }
        previous = next;
    }
    output
}

fn has_hyphen(layout: &ParaLayout, index: usize) -> bool {
    layout.hyph_after.binary_search(&(index as u32)).is_ok()
}

fn end_kerning(layout: &ParaLayout, index: usize) -> f32 {
    if layout.clusters.get(index + 1).is_some_and(|next| next.kind == ClKind::Text) {
        layout.clusters.get(index).map_or(0.0, |cluster| cluster.kern)
    } else {
        0.0
    }
}

impl Scan {
    fn open(flow: &mut Breaker, layout: &mut ParaLayout, span: Span) -> Self {
        let resume_at = flow.advance_to.take();
        let origin = if flow.first() {
            flow.place_label(layout, span.left)
        } else {
            resume_at.filter(|&x| x < span.right - EDGE_TOLERANCE).map_or(span.left, |x| x.max(span.left))
        };
        let scratch = std::mem::take(&mut flow.scratch);
        Self {
            span,
            first: flow.cluster,
            index: flow.cluster,
            x: origin,
            origin,
            xs: scratch.positions,
            leaders: scratch.leaders,
            completion: ScanCompletion::Place(LineEnd::Para),
            last_break: None,
            last_plain: None,
            word_x: span.left,
            spaces_x: span.left,
            space_width: 0.0,
            spaces: 0,
            can_hyphenate: flow.hyphen_limit == 0 || flow.hyphen_streak < flow.hyphen_limit,
            pending: None,
            shrink_after_tab: true,
            hanging_tab: None,
            non_left_tabs: scratch.aligned_tabs,
            resume_at,
            behind_float: None,
            has_content: false,
            takes_room: false,
        }
    }

    fn read(&mut self, flow: &mut Breaker, layout: &mut ParaLayout) {
        while let Some(cluster) = layout.clusters.get(self.index) {
            let (kind, advance, start, can_split, style, in_flow) =
                (cluster.kind, cluster.adv, cluster.start, cluster.break_after, cluster.style, takes_room(cluster));
            match kind {
                ClKind::Tab => {
                    if self.read_tab(flow, layout) {
                        break;
                    }
                }
                _ if let Some(end) = kind.explicit_end() => {
                    self.resolve(layout, 0.0);
                    self.xs.push(self.x);
                    self.completion = ScanCompletion::Place(end);
                    self.index += 1;
                    break;
                }
                _ => {
                    let j = self.index;
                    let display = layout.displays.binary_search_by_key(&j, |(index, _)| *index).is_ok();
                    if display && self.has_content {
                        self.completion = ScanCompletion::Place(LineEnd::Wrap);
                        break;
                    }
                    let group = layout.atomic_advance(j);
                    let extra = layout.auto_space_after(j);
                    let shrink = if flow.shrink && self.shrink_after_tab {
                        space_room(self.space_width, self.spaces, self.x + group - extra - self.word_x)
                    } else {
                        0.0
                    };
                    let fits = matches!(kind, ClKind::Space | ClKind::Marker)
                        || self.x + group - extra - end_kerning(layout, j) <= self.span.right + shrink + EDGE_TOLERANCE
                        || self.absorbs(layout, group);
                    if !fits && self.takes_room && layout.is_edit_boundary(start) {
                        self.wrap(flow, layout);
                        break;
                    }
                    self.push_position();
                    if matches!(kind, ClKind::Space | ClKind::Marker)
                        && (j == self.first
                            || layout.clusters.get(j - 1).is_none_or(|previous| !matches!(previous.kind, ClKind::Space | ClKind::Marker)))
                    {
                        self.spaces_x = self.x;
                    }
                    self.x += advance;
                    if kind == ClKind::Space {
                        self.space_width += advance;
                        self.spaces = self.spaces.saturating_add(1);
                    }
                    self.update_tab(layout);
                    self.index += 1;
                    if display {
                        while layout.clusters.get(self.index).is_some_and(|cluster| cluster.kind == ClKind::Marker) {
                            self.push_position();
                            self.index += 1;
                        }
                        self.completion = ScanCompletion::Place(if self.index == layout.clusters.len() { LineEnd::Para } else { LineEnd::Wrap });
                        break;
                    }
                    if can_split {
                        self.break_after(flow, layout, j, (kind, style), shrink);
                    }
                    self.has_content |= kind != ClKind::Marker;
                    self.takes_room |= in_flow;
                }
            }
        }
    }

    fn read_tab(&mut self, flow: &mut Breaker, layout: &mut ParaLayout) -> bool {
        let index = self.index;
        self.space_width = 0.0;
        self.spaces = 0;
        self.resolve(layout, 0.0);
        let positional = flow.tab_at(layout, index);
        let mut stop = positional.unwrap_or_else(|| flow.ordinary_tab(self.x));
        if positional.is_some() && stop.pos < self.x - EDGE_TOLERANCE && self.has_content {
            self.completion = ScanCompletion::Place(LineEnd::Wrap);
            return true;
        }
        if positional.is_none()
            && flow.current
            && matches!(stop.appearance.align, TabAlign::Center | TabAlign::Right)
            && stop.pos > flow.width + EDGE_TOLERANCE
        {
            stop.pos = self.span.right;
            stop.appearance.align = TabAlign::Right;
        }
        self.xs.push(self.x);
        if positional.is_none() && stop.pos > self.span.right + EDGE_TOLERANCE && stop.appearance.align == TabAlign::Left {
            let behind = !flow.current && self.takes_room && flow.available.back().is_some_and(|span| stop.pos < span.1 - EDGE_TOLERANCE);
            if behind {
                self.set_tab_width(layout, 0.0);
                self.x = stop.pos.max(self.x);
                self.behind_float = Some(self.x);
                self.consume_tab();
                return false;
            }
            if self.has_content {
                self.xs.pop();
                self.completion = ScanCompletion::Place(LineEnd::Wrap);
                flow.tab_overflow = Some(index);
                return true;
            }
            if flow.tab_overflow == Some(index) {
                if self.span.narrowed && stop.pos > flow.right + EDGE_TOLERANCE && flow.skipped < SEARCH_LIMIT {
                    self.completion = ScanCompletion::RetrySpan;
                    return true;
                }
                self.set_tab_width(layout, 0.0);
                self.consume_tab();
                return false;
            }
        }
        self.shrink_after_tab = matches!(stop.appearance.align, TabAlign::Left | TabAlign::Num);
        if !self.shrink_after_tab {
            self.non_left_tabs.push(index);
        }
        if matches!(stop.appearance.align, TabAlign::Left | TabAlign::Num | TabAlign::Bar | TabAlign::Clear) {
            let width = (stop.pos - self.x).max(0.0);
            self.set_tab_width(layout, width);
            self.x += width;
        } else {
            self.set_tab_width(layout, 0.0);
            self.pending = Some(ActiveTab { index, stop, origin: self.x, shift: 0.0, decimal: None });
        }
        if stop.appearance.leader != TabLeader::None {
            self.leaders.push((index, stop.appearance.leader));
        }
        if flow.first() && flow.tabs.matches_hanging_stop(&stop) {
            self.hanging_tab = Some(index);
        }
        self.consume_tab();
        false
    }

    fn consume_tab(&mut self) {
        self.last_break = Some(self.index);
        self.index += 1;
        self.has_content = true;
        self.takes_room = true;
    }

    fn set_tab_width(&self, layout: &mut ParaLayout, width: f32) {
        if let Some(tab) = layout.clusters.get_mut(self.index) {
            tab.adv = width;
        }
    }

    fn push_position(&mut self) {
        self.xs.push(self.x - self.pending.map_or(0.0, |tab| tab.shift));
    }

    fn absorbs(&self, layout: &ParaLayout, width: f32) -> bool {
        let Some(ActiveTab { index, stop: tab, .. }) = self.pending else { return false };
        let room = layout.clusters.get(index).map_or(0.0, |cluster| cluster.adv);
        match tab.appearance.align {
            TabAlign::Right => room >= width || !self.span.narrowed && self.x - room + width <= tab.pos + EDGE_TOLERANCE,
            TabAlign::Decimal => room >= width,
            TabAlign::Center => room >= width / 2.0 && self.x + width / 2.0 <= self.span.right + EDGE_TOLERANCE,
            _ => false,
        }
    }

    fn update_tab(&mut self, layout: &mut ParaLayout) {
        let Some(mut pending) = self.pending else { return };
        let ActiveTab { index, stop: tab, origin: x, .. } = pending;
        let current = layout.clusters.get(index).map_or(0.0, |cluster| cluster.adv);
        let width = self.x - x - if tab.appearance.align == TabAlign::Right { current } else { 0.0 };
        let anchor = match tab.appearance.align {
            TabAlign::Right => width,
            TabAlign::Center => width / 2.0,
            TabAlign::Decimal => Self::decimal_width(&mut pending.decimal, layout, index, self.index).unwrap_or(width),
            _ => tab.pos - x,
        };
        let room = (tab.pos - x - anchor).max(0.0);
        let delta = room - current;
        if delta.abs() > 0.001 {
            if let Some(cluster) = layout.clusters.get_mut(index) {
                cluster.adv = room;
            }
            pending.shift += delta;
            self.x += delta;
        }
        self.pending = Some(pending);
    }

    fn decimal_width(decimal: &mut Option<DecimalRead>, layout: &ParaLayout, index: usize, at: usize) -> Option<f32> {
        let fresh = || DecimalRead { next: index + 1, progress: DecimalProgress::Scanning(0.0) };
        let scan = decimal.get_or_insert_with(fresh);
        if scan.next > at.saturating_add(1) {
            *scan = fresh();
        }
        let mut width = match scan.progress {
            DecimalProgress::Aligned(total) => return Some(total),
            DecimalProgress::Scanning(total) => total,
        };
        while scan.next <= at {
            crate::work::steps(1);
            let cluster = layout.clusters.get(scan.next)?;
            if tabs::pl_text_at(cluster) {
                scan.progress = DecimalProgress::Aligned(width);
                return Some(width);
            }
            width += cluster.adv;
            scan.progress = DecimalProgress::Scanning(width);
            scan.next += 1;
        }
        None
    }

    fn resolve(&mut self, layout: &mut ParaLayout, remove_kern: f32) {
        if let Some(ActiveTab { index, stop, origin, shift, .. }) = self.pending.take() {
            for x in self.xs.iter_mut().skip(index + 1 - self.first) {
                *x += shift;
            }
            let end = self.x - remove_kern;
            tabs::resolve_tab(layout, (index, stop, origin), &mut self.xs, self.first, end, &mut self.x);
        }
    }

    fn break_after(&mut self, flow: &mut Breaker, layout: &ParaLayout, index: usize, (kind, style): (ClKind, u32), shrink: f32) {
        if has_hyphen(layout, index) {
            let continuation = layout.clusters.get(index + 1).is_some_and(|cluster| cluster.kind == ClKind::Text && cluster.g1 <= cluster.g0);
            if self.can_hyphenate && !continuation {
                let hyphen = hyphen_glyph(layout, style, &mut flow.hyphen_width).2;
                if self.x - end_kerning(layout, index) + hyphen <= self.span.right + shrink + EDGE_TOLERANCE {
                    self.last_break = Some(index);
                }
            }
        } else {
            self.last_break = Some(index);
            self.last_plain = Some((index, self.x));
            self.word_x = if matches!(kind, ClKind::Space | ClKind::Marker) { self.spaces_x } else { self.x };
        }
    }

    fn wrap(&mut self, flow: &Breaker, layout: &ParaLayout) {
        self.completion = ScanCompletion::Place(LineEnd::Wrap);
        if let Some((index, x)) = self.last_plain
            && let Some(hyphen) = self.last_break
            && (self.first..hyphen).contains(&index)
            && self.span.right - x <= flow.hyphen_zone
            && has_hyphen(layout, hyphen)
        {
            self.last_break = Some(index);
        }
        self.move_tab(flow, layout);
        if let Some(index) = self.last_break.filter(|&value| value >= self.first) {
            self.index = index + 1;
            self.xs.truncate(self.index - self.first);
            self.x = self.position(index).unwrap_or(self.origin) + layout.clusters.get(index).map_or(0.0, |cluster| cluster.adv);
            return;
        }
        if self.span.narrowed
            && flow.skipped < SEARCH_LIMIT
            && flow.word_width.get(self.first).is_some_and(|&word| word <= flow.right - self.span.indent + EDGE_TOLERANCE)
        {
            self.completion = ScanCompletion::RetrySpan;
            return;
        }
        let safe = |index: usize| layout.clusters.get(index).is_none_or(|cluster| layout.is_edit_boundary(cluster.start));
        let glyphless = |index: usize| layout.clusters.get(index).is_some_and(|cluster| cluster.kind == ClKind::Text && cluster.g1 <= cluster.g0);
        let mut cut = self.index;
        while cut > self.first + 1 && (glyphless(cut) || !safe(cut)) {
            cut -= 1;
        }
        while cut > self.first && !safe(cut) {
            cut -= 1;
        }
        if cut > self.first
            && cut < self.index
            && let Some(x) = self.position(cut)
        {
            self.x = x;
            self.index = cut;
            self.xs.truncate(cut - self.first);
        }
    }

    fn move_tab(&mut self, flow: &Breaker, layout: &ParaLayout) {
        let Some(index) = self.last_break.filter(|&index| index > self.first) else { return };
        if self.hanging_tab == Some(index) || self.behind_float.is_some() && self.pending.is_none() {
            return;
        }
        if layout.clusters.get(index).is_none_or(|cluster| cluster.kind != ClKind::Tab)
            || !layout.clusters.get(self.first..index).is_some_and(|before| before.iter().any(takes_room))
        {
            return;
        }
        let indent = flow.properties.indent_left;
        let next = flow.tab_at(layout, index).unwrap_or_else(|| flow.ordinary_tab(indent));
        let edge = if matches!(next.appearance.align, TabAlign::Left | TabAlign::Num | TabAlign::Bar | TabAlign::Clear) { next.pos } else { indent };
        if flow.word_width.get(index + 1).is_some_and(|&word| word <= flow.right - edge + EDGE_TOLERANCE) {
            self.last_break = Some(index - 1);
            self.pending = None;
            self.leaders.retain(|(at, _)| *at < index);
            self.non_left_tabs.retain(|&at| at < index);
        }
    }

    fn position(&self, index: usize) -> Option<f32> {
        let x = self.xs.get(index.saturating_sub(self.first)).copied()?;
        let offset = self.pending.filter(|tab| index > tab.index).map_or(0.0, |tab| tab.shift);
        Some(x + offset)
    }

    fn finish_positions(&mut self, layout: &ParaLayout, end: usize, hyphen: f32) {
        let count = end.saturating_sub(self.first);
        self.xs.truncate(count);
        while self.xs.len() < count {
            let x = if let Some(x) = self.xs.last() {
                let index = self.first + self.xs.len() - 1;
                *x + layout.clusters.get(index).map_or(0.0, |cluster| cluster.adv)
            } else {
                self.origin
            };
            self.xs.push(x);
        }
        let x = match (self.xs.last(), end.checked_sub(1)) {
            (Some(&x), Some(index)) => {
                layout.clusters.get(index).map_or(self.origin, |cluster| x + cluster.adv - end_kerning(layout, index) + hyphen)
            }
            _ => self.origin,
        };
        self.xs.push(x);
    }

    fn ink_edge(&self, layout: &ParaLayout, end: usize) -> f32 {
        let mut edge = self.xs.last().copied().unwrap_or(self.origin);
        for k in (self.first..end).rev() {
            if layout.clusters.get(k).is_some_and(|cluster| ends_text(cluster.kind)) {
                edge = self.xs.get(k - self.first).copied().unwrap_or(edge);
            } else {
                return edge - layout.auto_space_after(k);
            }
        }
        edge
    }
}
