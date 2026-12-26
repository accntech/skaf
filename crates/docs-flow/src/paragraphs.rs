use super::{FBlock, Fmt, Inline, Kind, ListInfo, Para};
use std::{borrow::Cow, collections::HashSet};

/// Counters for the nine numbering levels available in a word-processing document.
#[derive(Default)]
pub struct ListCounter {
    levels: [Option<(bool, u32)>; 9],
}
impl ListCounter {
    pub fn reset(&mut self) {
        self.levels.fill(None);
    }
    pub fn next(&mut self, item: ListInfo) -> u32 {
        let depth = usize::from(item.level).min(self.levels.len() - 1);
        let current = match self.levels[depth] {
            Some((ordered, n)) if ordered == item.ordered => n.saturating_add(1),
            _ => item.start.max(1),
        };
        self.levels[depth] = Some((item.ordered, current));
        self.levels[depth + 1..].fill(None);
        current
    }
    pub fn label(&mut self, item: ListInfo) -> String {
        use skaf_docs_reader_model::section::NumFormat;
        let number = self.next(item);
        let group = usize::from(item.level % 3);
        if !item.ordered {
            return ["•", "◦", "▪"][group].into();
        }
        let format = [NumFormat::Decimal, NumFormat::LowerLetter, NumFormat::LowerRoman][group];
        let mut text = format.format(number);
        text.push('.');
        text
    }
}

pub fn continues_list(blocks: &[FBlock], i: usize) -> Option<u8> {
    match blocks.get(i)?.as_ref() {
        FBlock::Paragraph(Para { kind: Kind::Normal | Kind::Heading(_), list: None, item, .. }) => item.map(|level| level.min(8)),
        _ => None,
    }
}

pub fn clean_text(text: &str) -> String {
    text.chars().filter(|&c| c != '\u{fffc}' && (!c.is_control() || matches!(c, '\t' | '\n' | '\x0c' | '\x0e'))).collect()
}

/// Each level holds a slice cursor. Empty paragraphs and individual cells
/// do not allocate a boxed iterator, even for a very wide table.
enum Cursor<'a> {
    Blocks(std::slice::Iter<'a, FBlock>),
    Cells(std::iter::Flatten<std::slice::Iter<'a, Vec<super::Cell>>>),
    Runs(std::slice::Iter<'a, Inline>),
}

fn walk<'a>(body: &'a [FBlock], mut paragraph: impl FnMut(&'a Para), mut span: Option<impl FnMut(&'a Inline)>) {
    let mut trail = vec![Cursor::Blocks(body.iter())];
    while let Some(tip) = trail.last_mut() {
        let next = match tip {
            Cursor::Blocks(blocks) => match blocks.next().map(FBlock::as_ref) {
                Some(FBlock::Paragraph(p)) => {
                    paragraph(p);
                    if span.is_none() || p.inlines.is_empty() {
                        continue;
                    }
                    Some(Cursor::Runs(p.inlines.iter()))
                }
                Some(FBlock::Grid(t)) => Some(Cursor::Cells(t.rows.iter().flatten())),
                None => None,
            },
            Cursor::Cells(cells) => cells.next().map(|cell| Cursor::Blocks(cell.blocks.iter())),
            Cursor::Runs(runs) => match runs.next() {
                Some(run) => {
                    if let Some(visit) = &mut span {
                        visit(run);
                    }
                    let blocks = match run {
                        Inline::Note { blocks, .. } | Inline::Shape { blocks, .. } => blocks,
                        Inline::Comment { comment, .. } => &comment.blocks,
                        _ => continue,
                    };
                    Some(Cursor::Blocks(blocks.iter()))
                }
                None => None,
            },
        };
        if let Some(cursor) = next {
            trail.push(cursor);
        } else {
            trail.pop();
        }
    }
}

pub fn flatten_tables(blocks: &[FBlock]) -> Vec<FBlock> {
    let mut result = Vec::new();
    walk(blocks, |p| result.push(FBlock::paragraph(p.clone())), None::<fn(&Inline)>);
    result
}

/// A range must open before it closes, including through nested stories.
pub fn ranged_anchors<'a>(blocks: &'a [FBlock]) -> HashSet<String> {
    let mut pending = HashSet::new();
    let mut ranges = HashSet::new();
    walk(
        blocks,
        |_| {},
        Some(|run: &'a Inline| match run {
            Inline::Anchor(name) => {
                pending.insert(name.as_str());
            }
            Inline::AnchorEnd(name) if pending.contains(name.as_str()) && !ranges.contains(name.as_str()) => {
                ranges.insert(name.clone());
            }
            _ => {}
        }),
    );
    ranges
}

pub(crate) fn add_span(output: &mut Vec<Inline>, text: &str, fmt: &Fmt) {
    if text.is_empty() {
        return;
    }
    if let Some(Inline::Text(t, last)) = output.last_mut()
        && last == fmt
    {
        t.push_str(text);
    } else {
        output.push(Inline::Text(text.into(), fmt.clone()));
    }
}

pub fn equations_as_text(inlines: &[Inline]) -> Cow<'_, [Inline]> {
    if !inlines.iter().any(|i| matches!(i, Inline::Equation { .. })) {
        return Cow::Borrowed(inlines);
    }
    let mut result = Vec::with_capacity(inlines.len());
    let plain = Fmt::default();
    for inline in inlines {
        match inline {
            Inline::Text(text, fmt) => add_span(&mut result, text, fmt),
            Inline::Equation { linear, .. } => add_span(&mut result, linear, &plain),
            other => result.push(other.clone()),
        }
    }
    Cow::Owned(result)
}

pub fn ruby_as_text(inlines: &[Inline]) -> Cow<'_, [Inline]> {
    let Some(first) = inlines.iter().position(|i| matches!(i, Inline::Ruby { .. })) else { return Cow::Borrowed(inlines) };
    let mut result = Vec::with_capacity(inlines.len());
    result.extend_from_slice(&inlines[..first]);
    for inline in &inlines[first..] {
        match inline {
            Inline::Ruby { base, fmt, .. } => add_span(&mut result, base, fmt),
            other => result.push(other.clone()),
        }
    }
    Cow::Owned(result)
}
