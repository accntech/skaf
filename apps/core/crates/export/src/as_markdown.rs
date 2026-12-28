use super::{
    Page,
    layout::{Item, items},
};

mod inline;
use inline::{Inline, Style};
#[cfg(test)]
pub(crate) use inline::{emphasis, paragraph};

const MAX_SPAN: usize = super::layout::MAX_COLS;

pub fn markdown(pages: &[Page]) -> String {
    let mut output = String::new();
    let mut inline = Inline::default();

    for item in items(pages) {
        match item {
            Item::Para(runs, level) => {
                inline.reset();
                for run in runs {
                    inline.append(&run.text, Style::new(level == 0 && run.block.bold, run.block.italic));
                }
                if inline.is_blank() {
                    continue;
                }
                start_block(&mut output);
                if level != 0 {
                    output.extend(std::iter::repeat_n('#', usize::from(level).min(6)));
                    output.push(' ');
                }
                inline.write(&mut output, false);
            }
            Item::Table(grid) => {
                let columns = grid
                    .rows
                    .iter()
                    .map(|row| row.iter().fold(0usize, |count, cell| count.saturating_add(cell.span.clamp(1, MAX_SPAN)).min(MAX_SPAN)))
                    .max()
                    .unwrap_or_default();
                if columns == 0 {
                    continue;
                }
                start_block(&mut output);
                for (row_number, row) in grid.rows.iter().enumerate() {
                    if row_number != 0 {
                        output.push('\n');
                    }
                    output.push('|');
                    let mut used = 0;
                    for cell in row {
                        if used == columns {
                            break;
                        }
                        let span = cell.span.clamp(1, columns - used);
                        output.push(' ');
                        inline.reset();
                        inline.append(cell.text.trim(), Style::new(cell.bold, cell.italic));
                        inline.write(&mut output, true);
                        output.push_str(" |");
                        output.extend(std::iter::repeat_n("  |", span - 1));
                        used += span;
                    }
                    output.extend(std::iter::repeat_n("  |", columns - used));
                    if row_number == 0 {
                        output.push_str("\n|");
                        output.extend(std::iter::repeat_n(" --- |", columns));
                    }
                }
            }
            Item::PageBreak => {
                start_block(&mut output);
                output.push_str("---");
            }
            Item::Img(_) => {}
        }
    }
    if !output.is_empty() {
        output.push('\n');
    }
    output
}

fn start_block(output: &mut String) {
    if !output.is_empty() {
        output.push_str("\n\n");
    }
}

#[cfg(test)]
mod tests {
    use super::paragraph;
    type Fragment<'a> = (&'a str, bool, bool);

    #[test]
    fn invisible_segments_do_not_change_delimiters() {
        let strong = |s| (s, true, false);
        let italic = |s| (s, false, true);
        let plain = |s| (s, false, false);
        let examples: &[(&[Fragment<'_>], &str)] = &[
            (&[strong("North"), strong("wind")], "**Northwind**"),
            (&[plain("unit"), strong("."), plain("cost")], "unit<strong>.</strong>cost"),
            (&[strong("Yes"), italic("No")], "<strong>Yes</strong>*No*"),
            (&[strong("Yes"), italic(" No")], "**Yes** *No*"),
            (&[strong("Résumé")], "**Résumé**"),
            (&[italic("Fin")], "*Fin*"),
            (&[], ""),
        ];
        for &(parts, expected) in examples {
            for split in 0..=parts.len() {
                for gap in ["", "\u{1}", "\u{7f}", "\u{0}\u{1f}"] {
                    for style in [plain(gap), italic(gap), strong(gap), (gap, true, true)] {
                        let mut pieces = parts.to_vec();
                        pieces.insert(split, style);
                        assert_eq!(paragraph(&pieces), expected, "{pieces:?}");
                    }
                }
            }
        }
        assert!(paragraph(&[strong(""), italic("\u{7f}"), plain("\u{1}")]).is_empty());
    }
}

#[cfg(test)]
#[test]
fn shared_table_span_limit_matches_layout_contract() {
    assert_eq!(MAX_SPAN, super::layout::MAX_COLS);
}
