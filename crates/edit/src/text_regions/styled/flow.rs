use super::*;
use std::borrow::Cow;
pub(super) struct Styles<'a> {
    pub lines: Cow<'a, [TextLine]>,
    pub sources: Sources,
    pub overrides: HashMap<usize, &'a RangeStyle>,
    pub style: &'a BlockStyle,
    pub first: usize,
    pub phrase: Option<f64>,
}
fn range_error() -> EditError {
    error("text style ranges must be disjoint UTF-8 boundaries with finite formatting (at most 1024 ranges)")
}
fn source_error() -> EditError {
    error("the text's style sources must cover it in order with the paragraph's own runs")
}
fn validate<'a>(style: &'a BlockStyle, draft: &str) -> Result<Vec<&'a RangeStyle>, EditError> {
    let properties = [style.size, style.line_spacing, style.paragraph_spacing, style.char_spacing, style.scale, style.width];
    if properties.iter().flatten().chain(style.color.iter().flatten()).any(|n| !n.is_finite()) {
        return Err(error("the paragraph's formatting must use finite numbers"));
    }
    if style.offset.iter().flatten().any(|n| !n.is_finite()) {
        return Err(error("the paragraph's position and width must be finite"));
    }
    if style.ranges.len() > 1024 {
        return Err(range_error());
    }
    let mut sorted: Vec<_> = style.ranges.iter().collect();
    sorted.sort_unstable_by_key(|range| range.range.start);
    let mut cursor = 0;
    for patch in &sorted {
        let span = &patch.range;
        if span.is_empty()
            || span.start < cursor
            || draft.get(span.clone()).is_none()
            || patch.color.iter().flatten().any(|v| !(0.0..=1.0).contains(v))
            || patch.size.is_some_and(|v| !(v > 0. && v <= 14400.))
            || [patch.scale, patch.char_spacing].into_iter().flatten().any(|n| !n.is_finite())
        {
            return Err(range_error());
        }
        cursor = span.end
    }
    Ok(sorted)
}
fn sources(block: &TextBlock, draft: &str, style: &BlockStyle) -> Result<Sources, EditError> {
    if style.sources.is_empty() {
        return Ok(block.edited_spans(draft));
    }
    let own: HashSet<_> = block.lines.iter().copied().collect();
    let mut offset = 0;
    for (range, id) in &style.sources {
        if range.is_empty() || range.start != offset || draft.get(range.clone()).is_none() || !own.contains(id) {
            return Err(source_error());
        }
        offset = range.end
    }
    if offset != draft.len() {
        return Err(source_error());
    }
    Ok(style.sources.clone())
}
impl<'a> Styles<'a> {
    pub fn get(&self, i: usize) -> &TextLine {
        self.lines.get(i).unwrap_or(&self.lines[self.first])
    }
    pub fn size(&self, i: usize) -> f64 {
        let line = self.get(i);
        self.overrides.get(&i).and_then(|r| r.size).or(self.style.size).or(self.phrase).unwrap_or(line.size).max(0.1) / line.origin.k.max(1e-6)
    }
    pub fn color(&self, i: usize) -> Option<[f64; 3]> {
        self.overrides.get(&i).and_then(|r| r.color).or(self.style.color)
    }
    pub fn spacing(&self, i: usize) -> (f64, f64) {
        let line = self.get(i);
        let t = &line.origin.state;
        let range = self.overrides.get(&i);
        let tc = range.and_then(|p| p.char_spacing).or(self.style.char_spacing).map_or(t.char_spacing, |c| c / line.origin.k.max(1e-6));
        let scale = range.and_then(|p| p.scale).or(self.style.scale).map_or(t.scale, |v| (v / 100.).clamp(0.1, 10.));
        (tc, scale)
    }
    fn install(&mut self, idx: usize, patch: Option<&'a RangeStyle>) -> usize {
        let style = self.style;
        if patch.is_none() && style.family.is_none() && style.bold.is_none() {
            return idx;
        }
        let mut row = self.get(idx).clone();
        if let Some((family, bold, italic)) =
            patch.and_then(|r| r.family).or(style.family).or_else(|| style.bold.map(|b| (source_family(&row.base_font), b, row.italic)))
        {
            let base = family.base_font(bold, italic);
            row.font = format!("PCRange{}", base.replace('-', ""));
            row.base_font = base.into();
            row.bold = bold;
            row.italic = italic
        }
        let id = self.lines.len();
        if let Some(change) = patch {
            self.overrides.insert(id, change);
            if let Some(face) = &change.resource {
                row.font.clone_from(face)
            }
            if let Some(size) = change.size {
                row.size = size
            }
            if let Some(rgb) = change.color {
                row.color = rgb;
                row.origin.state.fill = vec![values("rg", rgb)]
            }
            if let Some(tc) = change.char_spacing {
                row.origin.state.char_spacing = tc / row.origin.k.max(1e-6)
            }
            if let Some(scale) = change.scale {
                row.origin.state.scale = (scale / 100.).clamp(0.1, 10.)
            }
        }
        self.lines.to_mut().push(row);
        id
    }
    pub fn new(block: &TextBlock, lines: &'a [TextLine], first: usize, draft: &str, style: &'a BlockStyle) -> Result<Self, EditError> {
        let ranges = validate(style, draft)?;
        let mut result = Self { lines: Cow::Borrowed(lines), sources: vec![], overrides: HashMap::new(), style, first, phrase: block.phrase_size() };
        let mut variants = HashMap::new();
        let mut next = 0;
        for (region, source) in sources(block, draft, style)? {
            let mut cursor = region.start;
            while cursor < region.end {
                while ranges.get(next).is_some_and(|r| r.range.end <= cursor) {
                    next += 1
                }
                let current = ranges.get(next).copied();
                let selected = current.filter(|r| r.range.contains(&cursor));
                let end = match current {
                    Some(change) if selected.is_some() => change.range.end.min(region.end),
                    Some(change) => change.range.start.min(region.end),
                    None => region.end,
                };
                let id = *variants.entry((source, selected.map(|r| r.range.start))).or_insert_with(|| result.install(source, selected));
                result.sources.push((cursor..end, id));
                cursor = end
            }
        }
        Ok(result)
    }
}
fn baseline(line: &TextLine) -> f64 {
    line.origin_baseline() - line.rise()
}
fn first<'a>(lines: &'a [TextLine], ids: &[usize]) -> Option<&'a TextLine> {
    lines.get(*ids.first()?)
}
fn separation(lines: &[TextLine], pair: &[Vec<usize>]) -> Option<f64> {
    let [prev, next] = pair else { return None };
    Some(baseline(first(lines, prev)?) - baseline(first(lines, next)?))
}
pub(crate) fn source_row_step(block: &TextBlock, lines: &[TextLine], fallback: f64) -> f64 {
    block.rows.windows(2).filter_map(|pair| separation(lines, pair)).filter(|step| *step > 0.).reduce(f64::min).unwrap_or(fallback)
}
pub(crate) fn existing_gap(block: &TextBlock, lines: &[TextLine], step: f64, row: usize) -> f64 {
    row.checked_sub(1).and_then(|prev| block.rows.get(prev..=row)).and_then(|pair| separation(lines, pair)).map_or(0., |dist| (dist - step).max(0.))
}
// Keep the two matching ends independently. A newly inserted paragraph
// boundary must not inherit the spacing of the paragraph before it.
struct Correspondence {
    old: Vec<Range<usize>>,
    links: Vec<Option<usize>>,
}
fn lines_of(chars: &[char]) -> Vec<Range<usize>> {
    chars
        .split(|c| *c == '\n')
        .scan(0, |at, line| {
            let start = *at;
            *at += line.len() + 1;
            Some(start..start + line.len())
        })
        .collect()
}
impl Correspondence {
    fn map(a: &str, b: &str) -> Self {
        let old: Vec<_> = a.chars().collect();
        let new: Vec<_> = b.chars().collect();
        let left = lines_of(&old);
        let right = lines_of(&new);
        let mut links = vec![None; new.len()];
        let same = |(l, r): (&Range<usize>, &Range<usize>)| old[l.clone()] == new[r.clone()];
        let prefix = left.iter().zip(&right).take_while(|pair| same(*pair)).count();
        let suffix = left.iter().rev().zip(right.iter().rev()).take(left.len().min(right.len()) - prefix).take_while(|pair| same(*pair)).count();
        let a_stop = left.len() - suffix;
        let b_stop = right.len() - suffix;
        let end = |lines: &[Range<usize>], at, len| lines.get(at).map_or(len, |r: &Range<usize>| r.start);
        let a_end = end(&left, a_stop, old.len());
        let b_end = end(&right, b_stop, new.len());
        let head = prefix.checked_sub(1).map_or(0, |i| left[i].end);
        for (i, slot) in links.iter_mut().enumerate().take(head) {
            *slot = Some(i)
        }
        for (slot, i) in links.iter_mut().skip(b_end).zip(a_end..old.len()) {
            *slot = Some(i)
        }
        if prefix < a_stop && prefix < b_stop {
            let old_mid = &old[head..a_end];
            let new_mid = &new[head..b_end];
            let matched = old_mid.iter().zip(new_mid).take_while(|(l, r)| l == r).count();
            for (slot, i) in links.iter_mut().skip(head).zip(head..head + matched) {
                *slot = Some(i)
            }
            let tail =
                old_mid.iter().rev().zip(new_mid.iter().rev()).take(old_mid.len().min(new_mid.len()) - matched).take_while(|(l, r)| l == r).count();
            for (slot, i) in links.iter_mut().skip(b_end - tail).zip(a_end - tail..a_end) {
                *slot = Some(i)
            }
            if a_stop == b_stop {
                for (l, r) in left[prefix..a_stop].iter().zip(&right[prefix..b_stop]) {
                    if l.end < old.len()
                        && let Some(link) = links.get_mut(r.end)
                    {
                        *link = Some(l.end)
                    }
                }
            }
        } else if suffix > 0 && a_end > 0 && b_end > 0 {
            links[b_end - 1] = Some(a_end - 1)
        }
        Self { old: left, links }
    }
    fn original(&self, at: usize) -> Option<usize> {
        self.links.get(at).copied().flatten()
    }
    fn source(&self, row: usize, start: usize, hard: bool) -> Option<usize> {
        if row == 0 {
            return Some(0);
        }
        if !hard {
            return None;
        }
        let before = self.original(start.checked_sub(1)?)?;
        self.old.binary_search_by_key(&before, |r| r.end).ok().map(|i| i + 1)
    }
    fn identical(&self, index: usize, range: Range<usize>) -> bool {
        self.old.get(index).is_some_and(|prior| {
            !range.is_empty() && range.len() == prior.len() && range.zip(prior.clone()).all(|(now, was)| self.original(now) == Some(was))
        })
    }
}
pub(crate) fn row_sources(block: &TextBlock, draft: &str, rows: &[Range<usize>], explicit: &[bool]) -> Vec<Option<usize>> {
    let links = Correspondence::map(&block.editor_text, draft);
    if links.old.len() != block.rows.len() {
        return (0..rows.len()).map(Some).collect();
    }
    rows.iter().enumerate().map(|(i, span)| links.source(i, span.start, explicit.get(i) == Some(&true))).collect()
}

pub(super) struct Row {
    pub items: Vec<StyledChar>,
    pub gap: Option<usize>,
    pub source: Option<usize>,
    pub kept: bool,
    pub span: Range<usize>,
    pub decoration: Vec<Option<usize>>,
    pub paragraph: usize,
}
impl Row {
    fn new(items: Vec<StyledChar>, start: usize, gap: Option<usize>, paragraph: usize) -> Self {
        let span = start..start + items.len();
        Self { items, span, gap, paragraph, source: None, kept: false, decoration: vec![] }
    }
    fn spaces(&mut self, table: &Faces) {
        let mut nearest = self.items.iter().find(|c| c.0 != ' ').map(|c| (c.1, c.2.clone()));
        self.decoration.reserve(self.items.len());
        for (c, id, name) in &mut self.items {
            let mut previous = None;
            if *c != ' ' {
                nearest = Some((*id, name.clone()))
            } else if let Some((font_id, face)) = &nearest
                && table.get(name.as_ref()).is_some_and(|m| m.encode(" ").is_none())
            {
                if *font_id != *id {
                    previous = Some(*id)
                }
                *id = *font_id;
                name.clone_from(face)
            }
            self.decoration.push(previous)
        }
    }
}
pub(super) fn wrap(items: &[StyledChar], width: f64, measure: &Measure<'_>) -> Result<Vec<Row>, EditError> {
    let mut out = Vec::new();
    let mut start = 0;
    let mut offset = 0;
    let mut paragraph = 0;
    let mut gap = None;
    let mut current = vec![];
    let mut used = 0.;
    // Find legal breaks once per word. Slice the input at those boundaries,
    // and retain whitespace counts so reflow can reconstruct the draft.
    for token in items.chunk_by(|a, b| !a.0.is_whitespace() && !b.0.is_whitespace()) {
        if let [('\r', _, _)] = token {
            offset += 1;
            continue;
        }
        if let [('\n', _, _)] = token {
            out.push(Row::new(std::mem::take(&mut current), start, gap.take(), paragraph));
            offset += 1;
            start = offset;
            paragraph += 1;
            used = 0.;
            continue;
        }
        let cuts = if token.len() < 2 { vec![] } else { crate::linebreak::breaks_before_chars(&line_text(token)) };
        let mut from = 0;
        for end in cuts.into_iter().enumerate().skip(1).filter_map(|(i, split)| split.then_some(i)).chain([token.len()]) {
            let word = &token[from..end];
            from = end;
            let size = measure.width(word)?;
            if !current.is_empty() && !word[0].0.is_whitespace() && used + size > width + 0.5 {
                let previous = current.len();
                while current.last().is_some_and(|c: &StyledChar| c.0.is_whitespace()) {
                    current.pop();
                }
                let count = previous - current.len();
                out.push(Row::new(std::mem::take(&mut current), start, gap, paragraph));
                start = offset;
                gap = Some(count);
                used = 0.;
            }
            used += size;
            current.extend_from_slice(word);
            offset += word.len();
        }
    }
    if !current.is_empty() {
        out.push(Row::new(current, start, gap, paragraph))
    }
    Ok(out)
}
pub(super) fn match_rows(rows: &mut [Row], ctx: &Styles<'_>, block: &TextBlock, draft: &str, table: &Faces, old_count: usize) {
    let tracking = Correspondence::map(&block.editor_text, draft);
    let compatible = tracking.old.len() == block.rows.len();
    let style = ctx.style;
    let plain = BlockStyle { ranges: vec![], sources: vec![], aligns: vec![], ..style.clone() } == BlockStyle::default();
    for (i, line) in rows.iter_mut().enumerate() {
        line.spaces(table);
        line.source = if compatible { tracking.source(i, line.span.start, line.gap.is_none()) } else { Some(i) };
        line.kept = plain
            && compatible
            && tracking.identical(i, line.span.clone())
            && line.items.iter().all(|item| item.1 < old_count)
            && style.aligns.get(line.paragraph).is_none_or(|a| a.is_none());
    }
}
pub(super) struct Baselines<'a> {
    pub ctx: &'a Styles<'a>,
    pub block: &'a TextBlock,
    pub pitch: f64,
    leading: f64,
    min_step: f64,
    prior: Option<f64>,
    next: f64,
}
impl<'a> Baselines<'a> {
    pub fn new(ctx: &'a Styles<'a>, block: &'a TextBlock) -> Self {
        let first = ctx.get(ctx.first);
        let leading =
            block.rows.windows(2).rev().filter_map(|pair| separation(&ctx.lines, pair).map(f64::abs)).find(|h| *h > 0.).unwrap_or(first.size * 1.5);
        let largest = block.lines.iter().map(|id| ctx.get(*id).size).chain(ctx.style.ranges.iter().filter_map(|r| r.size)).fold(first.size, f64::max);
        let pitch = leading.max(largest * 1.2).max(step(ctx.style, largest, leading));
        Self { ctx, block, pitch, leading, min_step: source_row_step(block, &ctx.lines, first.size * 1.5), prior: None, next: baseline(first) }
    }
    pub fn place(&mut self, index: usize, row: &Row) -> f64 {
        let lines = &self.ctx.lines;
        let style = self.ctx.style;
        let at = |i: usize| first(lines, self.block.rows.get(i)?.as_slice());
        let anchor = row.source.and_then(at);
        let before = row.source.and_then(|i| at(i.checked_sub(1)?));
        let existing = row.source.map_or(0., |i| existing_gap(self.block, lines, self.min_step, i));
        let explicit = index != 0 && row.gap.is_none() && (anchor.is_none() || style.paragraph_spacing.is_some() && existing > 0.5);
        let first = self.ctx.get(self.ctx.first);
        let gap = if explicit { style.paragraph_spacing.map_or(style.size.unwrap_or(first.size) / 2., |v| v.clamp(0., 14400.)) } else { 0. };
        let mut y = self.next - gap;
        if style.line_spacing.is_none()
            && style.size.is_none()
            && let Some(line) = anchor
        {
            if let Some(last) = self.prior {
                if let Some(above) = before {
                    y = last + baseline(line) - baseline(above) - gap + if explicit { existing } else { 0. }
                }
            } else {
                y = baseline(line)
            }
        }
        self.prior = Some(y);
        let size = anchor.or_else(|| at(index)).unwrap_or(first).size;
        self.next = y - if row.kept { self.leading } else { step(style, size, self.leading) };
        y
    }
}
fn step(style: &BlockStyle, size: f64, default: f64) -> f64 {
    match (style.size, style.line_spacing) {
        (None, None) => default,
        (pt, factor) => pt.unwrap_or(size) * factor.unwrap_or(1.5).clamp(0.5, 5.),
    }
}
