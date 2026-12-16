//! Join visual lines after inline styling and table detection have been resolved.
use crate::layout::{Block, Run};

pub(super) fn bullet(text: &str) -> bool {
    matches!(text.trim(), "•" | "◦" | "▪" | "‣" | "⁃" | "●" | "○" | "■" | "□" | "\u{F0B7}" | "\u{F0A7}" | "-" | "–" | "—" | "·" | "*")
}
pub(crate) fn list_item(text: &str) -> bool {
    let Some(marker) = text.split_whitespace().next() else { return false };
    if bullet(marker) {
        return true;
    }
    let Some(prefix) = marker.strip_suffix(['.', ')']) else { return false };
    match prefix.len() {
        0 => false,
        1..=3 if prefix.bytes().all(|x| x.is_ascii_digit()) => true,
        _ => prefix.chars().count() == 1 && prefix.starts_with(char::is_alphabetic),
    }
}

fn starts_item(line: &[Run]) -> bool {
    let mut sample = String::new();
    let mut previous = None::<&Block>;
    for r in line {
        if previous.is_some_and(|b| r.block.rect[0] - b.rect[2] > 1.) {
            sample.push(' ')
        }
        sample.extend(r.text.chars().take(12));
        if sample.len() > 10 {
            break;
        }
        previous = Some(r.block);
    }
    list_item(&sample)
}
fn east_asian(c: char) -> bool {
    matches!(c,'\u{3000}'..='\u{30ff}'|'\u{3400}'..='\u{9fff}'|'\u{f900}'..='\u{faff}'|'\u{20000}'..='\u{323af}')
}
fn terminal(line: &[Run]) -> bool {
    let end = line.iter().rev().flat_map(|r| r.text.chars().rev()).find(|c| !c.is_whitespace() && !")]}’'”\"“»」』】）".contains(*c));
    end.is_none_or(|c| ".?!。！？:;".contains(c))
}
fn connected(above: &[Run], below: &[Run], left: f64, right: f64) -> bool {
    let (Some(first), Some(last), Some(next)) = (above.first(), above.last(), below.first()) else { return false };
    let (a, b) = (first.block, next.block);
    let scale = a.size;
    let gap = a.rect[1] - b.rect[3];
    let width = right - left;
    width.is_finite()
        && width > 0.
        && scale.is_finite()
        && scale > 0.
        && a.rotation == 0.
        && b.rotation == 0.
        && (b.size - scale).abs() <= scale * 0.1
        && (a.rect[0] - b.rect[0]).abs() <= 2.
        && a.rect[3] - a.rect[1] <= 1.6 * scale
        && b.rect[3] - b.rect[1] <= 1.6 * scale
        && gap >= -0.18 * scale
        && gap <= scale * 0.5
        && right - last.block.rect[2] <= (width * 0.12).max(scale * 3.)
        && !starts_item(below)
        && !terminal(above)
}
pub(crate) fn join_wrapped<'a>(lines: Vec<Vec<Run<'a>>>, level: impl Fn(&[Run<'a>]) -> u8) -> Vec<Vec<Run<'a>>> {
    let mut low = f64::INFINITY;
    let mut high = f64::NEG_INFINITY;
    for run in lines.iter().flatten() {
        low = low.min(run.block.rect[0]);
        high = high.max(run.block.rect[2]);
    }
    // Only inspect adjacent source lines. Examining the accumulated paragraph
    // for every wrap would make a long paragraph quadratic.
    let mut iter = lines.into_iter().peekable();
    let mut result = Vec::new();
    let mut paragraph = Vec::new();
    while let Some(mut line) = iter.next() {
        let mut more = false;
        if let Some(next) = iter.peek()
            && level(&line) == 0
            && level(next) == 0
            && connected(&line, next, low, high)
        {
            more = true;
            let start = next.iter().find_map(|r| r.text.chars().next());
            if let Some(last) = line.iter_mut().rev().find(|r| !r.text.is_empty())
                && let (Some(a), Some(b)) = (last.text.chars().next_back(), start)
                && !a.is_whitespace()
                && !b.is_whitespace()
                && !"-‐‑".contains(a)
                && !".,;:!?)]".contains(b)
                && !(east_asian(a) && east_asian(b))
            {
                last.text.push(' ');
            }
        }
        paragraph.append(&mut line);
        if !more {
            result.push(std::mem::take(&mut paragraph))
        }
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    fn block(text: &str, rect: [f64; 4], bold: bool, italic: bool) -> Block {
        Block { text: text.to_string(), rect, size: 12.0, bold, italic, color: [0.0, 0.0, 0.0], rotation: 0.0, space_around: [false, false] }
    }

    fn run<'a>(b: &'a Block) -> Run<'a> {
        Run { block: b, text: b.text.clone() }
    }

    #[test]
    fn sentence_end_and_list_marker_split_across_runs_do_not_join_wrapped() {
        // 1. A sentence whose period is in an italic run followed by a closing parenthesis run
        // on a full-width line must not merge with the paragraph below it.
        let b1 = block("The parties agreed (", [50.0, 700.0, 200.0, 712.0], false, false);
        let b2 = block("for one year.", [200.0, 700.0, 445.0, 712.0], false, true);
        let b3 = block(")", [445.0, 700.0, 450.0, 712.0], false, false);
        let b4 = block("The agreement begins in May", [50.0, 686.0, 300.0, 698.0], false, false);

        let paras = vec![vec![run(&b1), run(&b2), run(&b3)], vec![run(&b4)]];
        let joined = join_wrapped(paras, |_| 0);
        assert_eq!(joined.len(), 2, "sentence ending before closing paren run should not wrap into next paragraph");

        // 2. A numbered or lettered list item whose marker is split across styled runs (e.g. bold "2" + ". Item"
        // or italic "a" + ") Item") must not merge into the full-width line above it.
        let lead = block("The tenant shall comply with the following rules and conditions", [50.0, 700.0, 450.0, 712.0], false, false);
        let num_bold = block("2", [50.0, 686.0, 58.0, 698.0], true, false);
        let num_rest = block(". Keep the premises clean", [58.0, 686.0, 250.0, 698.0], false, false);
        let paras_num = vec![vec![run(&lead)], vec![run(&num_bold), run(&num_rest)]];
        let joined_num = join_wrapped(paras_num, |_| 0);
        assert_eq!(joined_num.len(), 2, "split numbered list marker should stay a separate paragraph");

        let let_italic = block("a", [50.0, 686.0, 58.0, 698.0], false, true);
        let let_rest = block(") Keep the premises clean", [58.0, 686.0, 250.0, 698.0], false, false);
        let paras_let = vec![vec![run(&lead)], vec![run(&let_italic), run(&let_rest)]];
        let joined_let = join_wrapped(paras_let, |_| 0);
        assert_eq!(joined_let.len(), 2, "split lettered list marker should stay a separate paragraph");

        // 3. A styled marker run ("1." or "2" + ".") followed by an item run without a leading space
        // must still be recognized as a list item, whereas a split decimal ("1." + "5 kg") wraps as text.
        let num_marker = block("1.", [50.0, 686.0, 62.0, 698.0], true, false);
        let item_no_space = block("Pay the rent on time", [70.0, 686.0, 250.0, 698.0], false, false);
        let joined_marker = join_wrapped(vec![vec![run(&lead)], vec![run(&num_marker), run(&item_no_space)]], |_| 0);
        assert_eq!(joined_marker.len(), 2, "styled '1.' run followed by unspaced item run must stay apart");

        let dot_run = block(".", [58.0, 686.0, 62.0, 698.0], false, false);
        let joined_three = join_wrapped(vec![vec![run(&lead)], vec![run(&num_bold), run(&dot_run), run(&item_no_space)]], |_| 0);
        assert_eq!(joined_three.len(), 2, "three-run split list marker must stay apart");

        let dec_frac = block("5 kg of flour", [62.0, 686.0, 200.0, 698.0], false, false);
        let joined_dec = join_wrapped(vec![vec![run(&lead)], vec![run(&num_marker), run(&dec_frac)]], |_| 0);
        assert_eq!(joined_dec.len(), 1, "split decimal '1.' + '5 kg' should wrap as ordinary text");
    }

    #[test]
    fn join_wrapped_handles_overflowing_page_span_and_trailing_empty_runs() {
        // Extreme coordinates whose span (right - left) overflows f64 to +inf must not treat short lines as full-width.
        let b_far_left = block("Short line", [-1.0e308, 700.0, -1.0e308 + 50.0, 712.0], false, false);
        let b_below = block("Next paragraph", [-1.0e308, 686.0, -1.0e308 + 60.0, 698.0], false, false);
        let b_far_right = block("Far right", [1.0e308 - 50.0, 500.0, 1.0e308, 512.0], false, false);
        let paras = vec![vec![run(&b_far_left)], vec![run(&b_below)], vec![run(&b_far_right)]];
        let joined = join_wrapped(paras, |_| 0);
        assert_eq!(joined.len(), 3);

        // Hyphen before a trailing empty run must not insert a spurious space when wrapping.
        let b_hyph = block("well-", [50.0, 700.0, 449.0, 712.0], false, false);
        let b_empty = block("", [449.0, 700.0, 450.0, 712.0], false, true);
        let b_cont = block("known fact.", [50.0, 686.0, 200.0, 698.0], false, false);
        let joined_hyph = join_wrapped(vec![vec![run(&b_hyph), run(&b_empty)], vec![run(&b_cont)]], |_| 0);
        assert_eq!(joined_hyph.len(), 1);
        let text: String = joined_hyph.iter().flatten().map(|r| r.text.as_str()).collect();
        assert_eq!(text, "well-known fact.");
    }
}
