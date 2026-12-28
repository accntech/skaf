use super::interp::{Carry, interpret};
use super::lines::{content_streams, joined, page_dict, reading_lines, rewritten_contents, show_side_effects, splice, text_lines};
use super::rewrite::{LineEdit, coincident_ops, rewrite_block};
use super::{Document, EditError, HashMap, Object, Op, group_blocks, regions};

/// An editable text region: adjacent runs on visual rows, followed by aligned rows.
/// A region may contain several source fonts, sizes, colours and weights.
#[derive(Clone, Debug, PartialEq)]
pub struct TextBlock {
    /// The lines' text joined with spaces (lines that ended in a hyphen are joined directly).
    pub text: String,
    pub rect: [f64; 4],
    pub base_font: String,
    pub size: f64,
    pub bold: bool,
    pub italic: bool,
    /// The text fill colour as RGB, used by the visual editor and preserved when no colour
    /// override is requested.
    pub color: [f64; 3],
    /// Counterclockwise baseline angle in page user space, in degrees.
    pub rotation: f64,
    /// Last text show operator in the page's joined content streams.
    pub paint_order: usize,
    /// Indexes into [`text_lines`].
    pub lines: Vec<usize>,
    /// Visual rows; each contains indexes into [`text_lines`], including mixed-style runs.
    pub rows: Vec<Vec<usize>>,
    /// Text for the inline editor, with a newline only between visual rows.
    pub editor_text: String,
    /// What a width change reflows. A wrap rejoins with a space; a break that was typed, or a
    /// short line that still had room for the next word, stays a newline.
    pub reflow_text: String,
    /// Byte ranges in `editor_text` and their source line indexes.
    pub spans: Vec<(std::ops::Range<usize>, usize)>,
    /// Every line is invisible text (rendering mode 3): an OCR layer over a scanned image, whose
    /// pixels show the words. A rewrite draws the new text visibly, on top of the page when
    /// the scan is drawn after it (see [`BlockStyle::cover`]).
    pub invisible: bool,
}

use std::ops::Range;
pub type RunSources = Vec<(Range<usize>, usize)>;
const MAX_CHANGED_WORDS: usize = 64;

/// Return the equal diagonals of a bounded insert/delete comparison. Each frontier cell
/// remembers the start and length of the unchanged stretch immediately following its edit.
/// The trace is limited by edit distance, even if the paragraph contains millions of words.
#[derive(Clone, Copy)]
struct Match {
    parent: Option<usize>,
    x: usize,
    y: usize,
    len: usize,
}
impl Match {
    fn end(self) -> (usize, usize) {
        (self.x + self.len, self.y + self.len)
    }
}
fn diagonals<T: PartialEq>(a: &[T], b: &[T]) -> Option<Vec<Match>> {
    if a.len().abs_diff(b.len()) > MAX_CHANGED_WORDS {
        return None;
    }
    let mut path: Vec<Match> = Vec::new();
    let mut prev = vec![];
    for distance in 0..=MAX_CHANGED_WORDS {
        let mut next = vec![None; distance + 1];
        for (removed, dest) in next.iter_mut().enumerate() {
            let (parent, x, y) = if distance == 0 {
                (None, 0, 0)
            } else {
                let insertion = prev.get(removed).copied().flatten().and_then(|id: usize| {
                    let (x, y) = path[id].end();
                    (y < b.len()).then_some((Some(id), x, y + 1))
                });
                let deletion = removed.checked_sub(1).and_then(|j| prev[j]).and_then(|id| {
                    let (x, y) = path[id].end();
                    (x < a.len()).then_some((Some(id), x + 1, y))
                });
                match (insertion, deletion) {
                    (Some(add), Some(drop)) => {
                        if add.1 >= drop.1 {
                            add
                        } else {
                            drop
                        }
                    }
                    (Some(s), None) | (None, Some(s)) => s,
                    (None, None) => continue,
                }
            };
            let len = a[x..].iter().zip(&b[y..]).take_while(|(l, r)| l == r).count();
            let cell = Match { parent, x, y, len };
            *dest = Some(path.len());
            path.push(cell);
            if cell.end() == (a.len(), b.len()) {
                let mut chain = vec![];
                let mut cursor = *dest;
                while let Some(k) = cursor {
                    let item = path[k];
                    if item.len > 0 {
                        chain.push(item)
                    }
                    cursor = item.parent
                }
                chain.reverse();
                return Some(chain);
            }
        }
        prev = next;
    }
    None
}
pub(crate) fn kept_words<T: PartialEq>(old: &[T], new: &[T]) -> Option<Vec<Option<usize>>> {
    let keeps = diagonals(old, new)?;
    let mut map = vec![None; old.len()];
    for m in keeps {
        for (slot, i) in map[m.x..m.x + m.len].iter_mut().zip(m.y..) {
            *slot = Some(i)
        }
    }
    Some(map)
}
/// Fields include the whitespace following them. Only byte offsets are stored in addition
/// to borrowed words. No allocation is proportional to the number of letters in a word.
fn words(text: &str) -> Vec<&str> {
    let mut output = vec![];
    let mut start = 0;
    let mut gap = false;
    for (i, c) in text.char_indices() {
        if gap && !c.is_whitespace() {
            output.push(&text[start..i]);
            start = i
        }
        gap = c.is_whitespace()
    }
    if start < text.len() {
        output.push(&text[start..])
    }
    output
}
fn add(out: &mut RunSources, range: Range<usize>, line: usize) {
    if range.is_empty() {
        return;
    }
    if let Some((r, prev)) = out.last_mut()
        && *prev == line
        && r.end == range.start
    {
        r.end = range.end
    } else {
        out.push((range, line))
    }
}
struct Mapping<'a> {
    spans: &'a RunSources,
    out: RunSources,
}
impl Mapping<'_> {
    fn source(&self, at: usize) -> usize {
        let n = self.spans.partition_point(|(r, _)| r.end <= at);
        self.spans.get(n).or_else(|| self.spans.last()).map_or(0, |s| s.1)
    }
    fn copy(&mut self, range: Range<usize>, mut dst: usize) {
        let mut at = range.start;
        let i = self.spans.partition_point(|(r, _)| r.end <= at);
        for (r, id) in &self.spans[i..] {
            if at >= range.end {
                break;
            }
            let len = range.end.min(r.end).saturating_sub(at);
            add(&mut self.out, dst..dst + len, *id);
            at += len;
            dst += len
        }
        if at < range.end {
            add(&mut self.out, dst..dst + (range.end - at), self.spans.last().map_or(0, |v| v.1))
        }
    }
    fn change(&mut self, old: &str, draft: &str, source: Range<usize>, target: Range<usize>) {
        if target.is_empty() {
            return;
        }
        let (a, b) = (&old[source.clone()], &draft[target.clone()]);
        let prefix = a.chars().zip(b.chars()).take_while(|(x, y)| x == y).map(|(c, _)| c.len_utf8()).sum::<usize>();
        let suffix = a[prefix..].chars().rev().zip(b[prefix..].chars().rev()).take_while(|(x, y)| x == y).map(|(c, _)| c.len_utf8()).sum::<usize>();
        let begin = source.start + prefix;
        self.copy(source.start..begin, target.start);
        let inherited = self.source(begin.saturating_sub(1));
        add(&mut self.out, target.start + prefix..target.end - suffix, inherited);
        self.copy(source.end - suffix..source.end, target.end - suffix)
    }
}
impl TextBlock {
    pub fn phrase_size(&self) -> Option<f64> {
        Some(self.size).filter(|&n| self.invisible && n > 0. && n.is_finite())
    }
    pub fn same_words(&self, draft: &str) -> bool {
        self.editor_text.trim() == draft.trim()
    }
    pub fn edited_spans(&self, draft: &str) -> RunSources {
        let old = &self.editor_text;
        if old.len().max(draft.len()) > 4_000_000 {
            return vec![(0..draft.len(), self.lines.first().copied().unwrap_or_default())];
        }
        let mut plan = Mapping { spans: &self.spans, out: vec![] };
        if old == draft {
            plan.copy(0..old.len(), 0);
            return plan.out;
        }
        let (left, right) = (words(old), words(draft));
        let bytes = |items: &[&str], r: Range<usize>| items[r].iter().map(|s| s.len()).sum::<usize>();
        let (mut i, mut j, mut x, mut y) = (0, 0, 0, 0);
        for m in diagonals(&left, &right).unwrap_or_default() {
            let a = x + bytes(&left, i..m.x);
            let b = y + bytes(&right, j..m.y);
            plan.change(old, draft, x..a, y..b);
            let len = bytes(&left, m.x..m.x + m.len);
            plan.copy(a..a + len, b);
            (i, j) = m.end();
            x = a + len;
            y = b + len;
        }
        plan.change(old, draft, x..old.len(), y..draft.len());
        plan.out
    }
    pub fn replaced(&self, ranges: &[Range<usize>], with: &str) -> Option<(String, RunSources)> {
        let input = &self.editor_text;
        let mut map = Mapping { spans: &self.spans, out: vec![] };
        let mut text = String::with_capacity(input.len());
        let space = |c| paragraph_separator(c) && !matches!(c, '\r' | '\n');
        let mut offset = 0;
        let mut joined = false;
        for r in ranges {
            if r.start < offset || r.is_empty() {
                return None;
            }
            input.get(r.clone())?;
            let gap = input.get(offset..r.start)?;
            if joined
                && text.ends_with(space)
                && let Some(c) = gap.chars().next().filter(|&c| space(c))
            {
                offset += c.len_utf8()
            }
            map.copy(offset..r.start, text.len());
            text.push_str(&input[offset..r.start]);
            let at = text.len();
            text.push_str(with);
            let source = map.source(r.start);
            add(&mut map.out, at..text.len(), source);
            offset = r.end;
            joined = true
        }
        if joined
            && text.ends_with(space)
            && let Some(c) = input[offset..].chars().next().filter(|&c| space(c))
        {
            offset += c.len_utf8()
        }
        map.copy(offset..input.len(), text.len());
        text.push_str(&input[offset..]);
        Some((text, map.out))
    }
}
#[derive(Clone, Debug, PartialEq)]
pub struct BlockKey {
    text: String,
    rect: [f64; 4],
}

impl BlockKey {
    pub fn of(block: &TextBlock) -> Self {
        Self { rect: block.rect, text: block.text.clone() }
    }
    pub fn rect(&self) -> [f64; 4] {
        self.rect
    }
    pub fn find(&self, blocks: &[TextBlock], hint: usize) -> Option<usize> {
        let same = |b: &TextBlock| b.rect.into_iter().zip(self.rect).all(|(u, v)| (u - v).abs() <= 0.01) && self.text == b.text;
        if blocks.get(hint).is_some_and(same) {
            return Some(hint);
        }
        blocks.iter().position(same)
    }
}
pub fn block_overlapping(blocks: &[TextBlock], rect: [f64; 4]) -> Option<usize> {
    if !rect.iter().all(|x| x.is_finite()) {
        return None;
    }
    let mut best = None;
    let mut score = 0.;
    for (i, b) in blocks.iter().enumerate() {
        if !b.rect.iter().all(|x| x.is_finite()) {
            continue;
        }
        let length = |j: usize| rect[j + 2].min(b.rect[j + 2]) - rect[j].max(b.rect[j]);
        let overlap = length(0).max(0.) * length(1).max(0.);
        if overlap > 0. && overlap >= score {
            score = overlap;
            best = Some(i)
        }
    }
    best
}
pub fn text_blocks(doc: &Document, page: usize) -> Result<Vec<TextBlock>, EditError> {
    text_lines(doc, page).map(|rows| group_blocks(&rows))
}
pub fn clear_block(doc: &mut Document, page: usize, block: usize) -> Result<(), EditError> {
    let lines = text_lines(doc, page)?;
    let groups = group_blocks(&lines);
    let target = groups.get(block).ok_or_else(|| EditError::Invalid("the paragraph no longer exists".into()))?;
    let selected = target.lines.iter().filter_map(|&i| lines.get(i)).collect::<Vec<_>>();
    let mut removed = coincident_ops(&lines, &selected);
    for row in selected {
        row.ensure_editable()?;
        removed.extend(row.ops.iter().copied())
    }
    let leaf = page_dict(doc, page)?;
    let streams = content_streams(doc, &leaf.dict)?;
    let layout = joined(&streams);
    let commands = layout.parse().ops;
    let resources = leaf.dict.get(b"Resources").and_then(|r| doc.dict(r)).unwrap_or_default();
    let mut adjustments = HashMap::with_capacity(removed.len());
    let paints = interpret(doc, &commands, &resources, &mut HashMap::new(), &mut Carry::new(), None, None)?;
    for paint in paints {
        if !removed.contains(&paint.op) {
            continue;
        }
        if paint.state.render_mode >= 4 {
            return Err(EditError::Invalid("text used as a clipping path cannot be previewed for editing".into()));
        }
        let divisor = paint.state.scale * paint.state.size;
        let displacement = if paint.advance == 0. { 0. } else { paint.advance * (-1000.) / divisor };
        if !displacement.is_finite() {
            return Err(EditError::Invalid("the paragraph's text advance cannot be previewed".into()));
        }
        adjustments.insert(paint.op, displacement);
    }
    let bytes = splice(&layout, &commands, |i| {
        let Some(&dx) = adjustments.get(&i) else { return (vec![], true) };
        let mut keep = show_side_effects(&commands[i]);
        keep.push(Op::new("TJ", vec![Object::Array(vec![craft_pdf::cos::content::num(dx)])]));
        (keep, false)
    });
    let mut draft = doc.clone();
    let contents = rewritten_contents(&mut draft, &streams, bytes)?;
    draft.update_dict(leaf.obj, |d| d.set(Vec::from(b"Contents"), contents))?;
    *doc = draft;
    Ok(())
}
pub fn reading_blocks(doc: &Document, page: usize) -> Result<Vec<TextBlock>, EditError> {
    Ok(reading_blocks_checked(doc, page)?.blocks)
}
/// A page's paragraphs as a reader sees them ([`reading_blocks_checked`]).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ReadingBlocks {
    /// The paragraphs, as [`reading_blocks`] returns them.
    pub blocks: Vec<TextBlock>,
    /// The page draws forms nested deeper than [`MAX_FORM_DEPTH`], more of them than
    /// [`MAX_FORM_VISITS`], or forms that run past what the page's content left of its decode
    /// budget. Reading leaves those forms out to stay bounded on hostile files, so their text
    /// is missing from `blocks`; [`crate::reading_images`] walks the same forms and misses
    /// their images too.
    pub truncated: bool,
}

pub fn reading_blocks_checked(doc: &Document, page: usize) -> Result<ReadingBlocks, EditError> {
    let (mut rows, truncated) = reading_lines(doc, page)?;
    for row in &mut rows {
        let [x, y, u, v, ..] = super::Matrix(row.origin.tm).then(&super::Matrix(row.origin.ctm)).0;
        let normal = x * v - y * u;
        let projection = x * u + y * v;
        row.italic = row.slanted || normal > 0. && (5.0..=45.0).contains(&projection.atan2(normal).to_degrees())
    }
    let blocks = regions::group_reading_blocks(&rows);
    Ok(ReadingBlocks { truncated, blocks })
}
pub(crate) fn paragraph_separator(c: char) -> bool {
    c != '　' && c.is_whitespace()
}
pub(crate) fn row_break(c: char) -> bool {
    matches!(c as u32,10..=13|28..=30|133|0x2028|0x2029)
}
/// Consume spaces only at a soft wrap and record how many characters must be restored.
pub(super) fn wrap(text: &str, width: f64, advance: impl Fn(&str) -> f64) -> Vec<(String, bool, usize)> {
    let mut rows = vec![];
    for hard in text.split('\n') {
        let mut current = String::new();
        let mut continuation = None;
        let mut gap = 0;
        for (i, word) in hard.split(paragraph_separator).enumerate() {
            gap += usize::from(i != 0);
            for piece in crate::linebreak::pieces(word) {
                let edge = current.len();
                current.extend(std::iter::repeat_n(' ', gap));
                current.push_str(piece);
                if edge > 0 && advance(&current) > width {
                    current.truncate(edge);
                    rows.push((current, continuation.is_some(), continuation.unwrap_or(0)));
                    current = String::from(piece);
                    continuation = Some(gap)
                }
                gap = 0;
            }
        }
        current.extend(std::iter::repeat_n(' ', gap));
        rows.push((current, continuation.is_some(), continuation.unwrap_or(0)))
    }
    rows
}
pub fn replace_block(doc: &mut Document, page: usize, block: usize, text: &str) -> Result<LineEdit, EditError> {
    let style = BlockStyle::default();
    rewrite_block(doc, page, block, Some(text), &style)
}
/// Formatting for a rewritten paragraph (`None` keeps the paragraph's own).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct BlockStyle {
    /// Disjoint UTF-8 ranges in the replacement, each preserving unspecified source style.
    pub ranges: Vec<RangeStyle>,
    /// Explicit page font resource or bundled document-font choice from the page font inventory.
    pub resource: Option<String>,
    /// A standard font family, bold, italic.
    pub family: Option<(crate::added::Family, bool, bool)>,
    /// Override weight without choosing a different family (`None` keeps the source weight).
    pub bold: Option<bool>,
    /// Font size in points (user space).
    pub size: Option<f64>,
    /// Fill colour (RGB 0–1).
    pub color: Option<[f64; 3]>,
    pub align: Option<crate::added::Align>,
    /// Rows (the text's lines between `\n`s) aligned other than the paragraph, by index; `None`
    /// and rows past the end follow `align` ([`crate::paragraph_align`]).
    pub aligns: Vec<Option<crate::added::Align>>,
    /// Draw a line under each line of text.
    pub underline: Option<bool>,
    /// Line spacing as a multiple of the font size (1.2 is ordinary).
    pub line_spacing: Option<f64>,
    /// Space between paragraphs, in points, beyond the line spacing; `Some(0.0)` is none. Unset, a
    /// paragraph the page did not have (a line break the edit inserted) gets half the size and a
    /// row the page had keeps the space it had above it, on both paths. Where the text keeps the
    /// page's rows in place (styled), a line break starts a paragraph only on a new row or on a
    /// row the page had already set apart, and a set spacing replaces the space it had. Where the
    /// text is laid out afresh (a chosen family or weight), a set spacing goes before every line
    /// break, replacing what was there.
    pub paragraph_spacing: Option<f64>,
    /// Character spacing (points) and horizontal scaling (percent).
    pub char_spacing: Option<f64>,
    pub scale: Option<f64>,
    /// Move the paragraph by `[dx, dy]` in user space (dragging its box).
    pub offset: Option<[f64; 2]>,
    /// Rewrap to this width in user space (dragging the box's edge).
    pub width: Option<f64>,
    /// For an invisible paragraph ([`TextBlock::invisible`]): fill its old area with this colour
    /// (RGB 0–1) before the new text, hiding the scanned word beneath it.
    pub cover: Option<[f64; 3]>,
    /// The source run each byte range of the new text keeps the style of (indexes into
    /// [`text_lines`], as in [`TextBlock::spans`]), covering the text in order. Empty:
    /// [`TextBlock::edited_spans`] works it out by aligning the old and new text, where a changed
    /// word takes the run before it. Find and replace sets it ([`TextBlock::replaced`]): there a
    /// replacement takes the run of the text it replaces, however many matches the paragraph has.
    pub sources: RunSources,
    /// For an invisible paragraph whose formatting nobody asked to change: cover and redraw only
    /// the words the draft changes, and leave the rest as the scan shows them (#3313). The session
    /// sets this; a caller that sets it should also give `cover`.
    pub changed_words_only: bool,
    /// How far across [`BlockStyle::cover`] may reach, whatever its padding: the edges of the words
    /// on either side that stay (user space).
    pub cover_between: Option<[f64; 2]>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct RangeStyle {
    pub range: std::ops::Range<usize>,
    pub family: Option<(crate::added::Family, bool, bool)>,
    pub resource: Option<String>,
    pub size: Option<f64>,
    pub color: Option<[f64; 3]>,
    pub underline: Option<bool>,
    pub char_spacing: Option<f64>,
    pub scale: Option<f64>,
}
