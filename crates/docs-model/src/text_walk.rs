//! Story traversal, text extraction and counts.
use super::{Block, Blocks, InlineObject, Numbering, Paragraph, PartKind, Path, numbering, para, section, styles};

pub const PARA_WALK_DEPTH: usize = 16;

fn ideographic(c: char) -> bool {
    matches!(c as u32,0x3005..=0x3007 | 0x3031..=0x3035 | 0x303b |
        0x3040..=0x30ff | 0x31f0..=0x31ff | 0x3400..=0x4dbf |
        0x4e00..=0x9fff | 0xf900..=0xfaff | 0xff66..=0xff9d |
        0x1b000..=0x1b16f | 0x20000..=0x3ffff)
}

fn words(text: &str, label: bool) -> usize {
    let mut total = 0;
    let mut inside = false;
    for c in text.chars() {
        if c.is_whitespace() || matches!(c, '–' | '—') || (!label && c == para::OBJ) {
            inside = false;
        } else if c.is_alphanumeric() {
            if !label && ideographic(c) {
                total += 1;
                inside = false;
            } else if !inside && (label || !matches!(c, '\u{ff9e}' | '\u{ff9f}')) {
                total += 1;
                inside = true;
            }
        }
    }
    total
}

pub fn count_words(s: &str) -> usize {
    words(s, false)
}

pub fn count_chars(s: &str) -> usize {
    s.split(['\r', '\n']).map(|segment| segment.chars().count()).sum()
}

pub fn count_chars_no_spaces(s: &str) -> usize {
    let mut spaces = 0;
    let mut units = 0;
    for ch in s.chars() {
        spaces += usize::from(ch.is_whitespace());
        units += 1;
    }
    units - spaces
}

pub(crate) fn notes_and_boxes(object: &InlineObject) -> Vec<(u32, &'static [PartKind])> {
    const NOTES: &[PartKind] = &[PartKind::Footnote, PartKind::Endnote];
    const BOXES: &[PartKind] = &[PartKind::TextBox];
    if let InlineObject::NoteRef { id, .. } = object {
        return vec![(*id, NOTES)];
    }
    object.text_boxes().into_iter().map(|story| (story, BOXES)).collect()
}

type Bounds<'a> = (&'a [u32], &'a [u32]);

/// Clip a container to the inclusive lexical range of paragraph paths. A
/// prefix strictly inside the range leaves every child of that prefix eligible.
fn selection_window(len: usize, prefix: &[u32], (first, last): Bounds<'_>) -> std::ops::Range<usize> {
    if (prefix < first && !first.starts_with(prefix)) || prefix > last {
        return 0..0;
    }
    let begin = first.strip_prefix(prefix).and_then(|rest| rest.first()).map_or(0, |&n| n as usize);
    let end = last.strip_prefix(prefix).and_then(|rest| rest.first()).map_or(len, |&n| (n as usize).saturating_add(1).min(len));
    begin..end
}

pub(crate) fn find_between<'a, T>(
    blocks: &'a Blocks,
    route: &mut Vec<u32>,
    depth: usize,
    range: Bounds<'_>,
    visit: &mut impl FnMut(&[u32], &'a Paragraph) -> Option<T>,
) -> Option<T> {
    if depth > PARA_WALK_DEPTH {
        return None;
    }
    let base = route.len();
    for index in selection_window(blocks.len(), route, range) {
        route.push(index as u32);
        let found = match blocks[index].as_ref() {
            Block::Text(paragraph) if (range.0..=range.1).contains(&route.as_slice()) => visit(route, paragraph),
            Block::Text(_) => None,
            Block::Grid(table) => {
                let mut found = None;
                for row in selection_window(table.rows.len(), route, range) {
                    route.push(row as u32);
                    let cells = &table.rows[row].cells;
                    for col in selection_window(cells.len(), route, range) {
                        route.push(col as u32);
                        found = find_between(&cells[col].blocks, route, depth + 1, range, visit);
                        route.pop();
                        if found.is_some() {
                            break;
                        }
                    }
                    route.pop();
                    if found.is_some() {
                        break;
                    }
                }
                found
            }
        };
        route.truncate(base);
        if found.is_some() {
            return found;
        }
    }
    None
}

pub fn walk_between(items: &Blocks, route: &mut Vec<u32>, result: &mut Vec<Path>, depth: usize, range: Bounds<'_>) {
    let _: Option<()> = find_between(items, route, depth, range, &mut |path, _| {
        result.push(Path(path.into()));
        None
    });
}

pub(crate) fn text_of(blocks: &Blocks, out: &mut String, depth: usize, render: fn(&Paragraph) -> String) {
    if depth > PARA_WALK_DEPTH {
        return;
    }
    let mut scratch = String::new();
    for block in blocks {
        match block.as_ref() {
            Block::Text(p) => {
                out.push_str(&render(p));
                out.push('\n');
            }
            Block::Grid(table) => {
                for row in &table.rows {
                    for (i, cell) in row.cells.iter().enumerate() {
                        if i != 0 {
                            out.push('\t');
                        }
                        scratch.clear();
                        text_of(&cell.blocks, &mut scratch, depth + 1, render);
                        for (line, segment) in scratch.trim_end_matches('\n').split('\n').enumerate() {
                            if line != 0 {
                                out.push(' ');
                            }
                            out.push_str(segment);
                        }
                    }
                    out.push('\n');
                }
            }
        }
    }
}

pub(crate) fn story_word_count_of(
    blocks: &Blocks,
    lists: &Numbering,
    sheet: &styles::StyleSheet,
    state: &mut numbering::Counters,
    depth: usize,
) -> usize {
    if depth > PARA_WALK_DEPTH {
        return 0;
    }
    let mut count = 0usize;
    for item in blocks {
        if let Some(p) = item.as_para() {
            let list = p.props.numbering.or_else(|| sheet.resolve_para(&p.props).numbering);
            let label = list.filter(|id| id.num() != 0).and_then(|id| state.next_label(lists, id.num(), id.level()));
            if let Some((text, format)) = label
                && !matches!(format.format, section::NumFormat::None | section::NumFormat::Bullet)
            {
                count = count.saturating_add(words(&text, true));
            }
            count = count.saturating_add(count_words(&p.plain_text()));
            if p.section.is_some() {
                state.section_break(lists);
            }
        } else if let Some(table) = item.as_table() {
            for cell in table.rows.iter().flat_map(|row| &row.cells) {
                count = count.saturating_add(story_word_count_of(&cell.blocks, lists, sheet, state, depth + 1));
            }
        }
    }
    count
}
