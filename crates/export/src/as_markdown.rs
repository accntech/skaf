use super::{
    Cell, Page,
    layout::{Item, items},
};
use craft_markdown::extracted::{TableCell, Writer};
#[cfg(test)]
pub(crate) use craft_markdown::extracted::{emphasis, paragraph};
impl TableCell for Cell {
    fn span(&self) -> usize {
        self.span
    }
    fn text(&self) -> &str {
        self.text.as_str()
    }
    fn italic(&self) -> bool {
        self.italic
    }
    fn bold(&self) -> bool {
        self.bold
    }
}

pub fn markdown(pages: &[Page]) -> String {
    let mut document = Writer::new();

    for element in items(pages) {
        match element {
            Item::Para(line, level) => {
                let mut pieces = Vec::with_capacity(line.len());
                pieces.extend(line.iter().map(|r| (r.text.as_str(), level == 0 && r.block.bold, r.block.italic)));
                document.paragraph(&pieces, level);
            }
            Item::PageBreak => document.page_break(),
            Item::Table(grid) => document.table(&grid.rows),
            Item::Img(_) => continue,
        }
    }
    document.finish()
}

#[cfg(test)]
mod tests {
    use super::paragraph;

    #[test]
    fn empty_or_control_run_does_not_split_styled_runs() {
        assert_eq!(paragraph(&[("hello", true, false), ("", false, false), ("world", true, false)]), "**helloworld**");
        assert_eq!(paragraph(&[("hello", true, false), ("\u{1}", false, false), ("world", true, false)]), "**helloworld**");
    }

    #[test]
    fn empty_styled_run_does_not_affect_neighbor_emphasis() {
        assert_eq!(paragraph(&[("x", true, false), ("", false, true)]), "**x**");
        assert_eq!(paragraph(&[("foo", false, false), (".", true, false), ("", true, true), ("bar", false, false)]), "foo<strong>.</strong>bar");
        // Empty/control runs between differently styled runs still look ahead to the next non-empty run.
        assert_eq!(paragraph(&[("bold", true, false), ("", false, false), ("italic", false, true)]), "<strong>bold</strong>*italic*");
        assert_eq!(paragraph(&[("bold", true, false), ("\u{1}", false, false), (" italic", false, true)]), "**bold** *italic*");
        // Leading empty/control runs do not affect the opening delimiter.
        assert_eq!(paragraph(&[("", false, true), ("\u{1}", true, false), ("lead", true, false)]), "**lead**");
        // All-empty/control paragraphs produce empty output.
        assert_eq!(paragraph(&[("", true, false), ("\u{1}", false, true), ("\u{7f}", false, false)]), "");
    }
}

#[cfg(test)]
#[test]
fn shared_table_span_limit_matches_layout_contract() {
    assert_eq!(craft_markdown::extracted::MAX_SPAN, super::layout::MAX_COLS);
}
