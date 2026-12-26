//! Standalone HTML exports. Keep the validation of user supplied tags common to
//! all formats to prevent attributes or control characters entering the output.
use crate::{
    Page,
    layout::{Item, items},
};

mod render;
#[cfg(test)]
use crate::{Table, layout::Run};
pub(crate) use render::allowed;
#[cfg(test)]
pub(crate) use render::base64;

pub(crate) fn language_tag(language: Option<&str>) -> Option<&str> {
    let tag = language?.trim();
    if tag.len() > 255 {
        return None;
    }
    let mut words = tag.split('-');
    let primary = words.next()?;
    if !matches!(primary.len(), 2 | 3) || !primary.bytes().all(|b| b.is_ascii_alphabetic()) {
        return None;
    }
    let mut private = false;
    let mut needs_detail = false;
    for word in words {
        if !(1..=8).contains(&word.len()) || !word.bytes().all(|c| c.is_ascii_alphanumeric()) {
            return None;
        }
        if needs_detail && !private && word.len() == 1 {
            return None;
        }
        needs_detail = !private && word.len() == 1;
        private |= word.eq_ignore_ascii_case("x");
    }
    (!needs_detail).then_some(tag)
}

#[cfg(test)]
fn para_html(runs: &[Run], level: u8, simple: bool) -> Option<String> {
    let mut document = render::Document::fragment(simple);
    document.paragraph(runs, level);
    let output = document.into_fragment();
    (!output.is_empty()).then_some(output)
}

#[cfg(test)]
fn table_html(table: &Table, simple: bool) -> String {
    let mut document = render::Document::fragment(simple);
    document.table(table);
    document.into_fragment()
}

fn write(pages: &[Page], title: &str, language: Option<&str>, plain: bool) -> String {
    let mut document = render::Document::new(title, language_tag(language), plain);
    let mut limits = crate::MediaQuota::default();
    for item in items(pages) {
        match item {
            Item::Para(runs, level) => document.paragraph(&runs, level),
            Item::Table(table) => document.table(&table),
            Item::Img(image) if limits.accept(image) => document.image(image),
            Item::Img(_) => {}
            Item::PageBreak => document.page_break(),
        }
    }
    document.finish()
}

pub fn html_with_language(pages: &[Page], title: &str, language: Option<&str>) -> String {
    write(pages, title, language, false)
}
pub fn html_simple_with_language(pages: &[Page], title: &str, language: Option<&str>) -> String {
    write(pages, title, language, true)
}
pub fn html(pages: &[Page], title: &str) -> String {
    html_with_language(pages, title, None)
}
pub fn html_simple(pages: &[Page], title: &str) -> String {
    html_simple_with_language(pages, title, None)
}

#[cfg(test)]
mod tests {
    use super::{html, para_html, table_html};
    use crate::layout::{Block, Cell, Page, Run, Table};

    fn block(text: &str, x0: f64, y0: f64, x1: f64, y1: f64) -> Block {
        Block {
            text: text.into(),
            rect: [x0, y0, x1, y1],
            size: 12.0,
            bold: false,
            italic: false,
            color: [0.0; 3],
            rotation: 0.0,
            space_around: [false; 2],
        }
    }

    #[test]
    fn empty_or_control_only_runs_and_blocks_do_not_emit_empty_tags() {
        let page = Page {
            width: 612.0,
            height: 792.0,
            blocks: vec![
                Block { bold: true, italic: true, color: [1.0, 0.0, 0.0], ..block("\u{1}\u{FFFF}", 72.0, 700.0, 90.0, 712.0) },
                Block { color: [0.0, 0.5, 0.0], ..block("Hello", 90.5, 700.0, 140.0, 712.0) },
                Block { bold: true, ..block("\u{0}\u{2}", 72.0, 660.0, 120.0, 672.0) },
            ],
            images: Vec::new(),
            background: None,
            rules: Vec::new(),
        };
        let out = html(&[page], "Clean");
        assert!(out.contains("<p style=\"color:#008000\">Hello</p>"), "{out}");
        assert!(!out.contains("<strong></strong>"), "{out}");
        assert!(!out.contains("<em></em>"), "{out}");
        assert_eq!(out.matches("<p").count(), 1, "{out}");

        // Styled whitespace-only paragraphs are omitted, and leading whitespace runs do not set
        // the paragraph colour or emit emphasis/colour wrappers.
        let ws_block = Block { bold: true, italic: true, color: [1.0, 0.0, 0.0], ..block("   ", 72.0, 700.0, 80.0, 712.0) };
        let vis_block = Block { color: [0.0, 0.5, 0.0], ..block("Visible", 80.0, 700.0, 120.0, 712.0) };
        assert_eq!(para_html(&[Run { text: "   \t\n".into(), block: &ws_block }], 0, false), None);
        assert_eq!(
            para_html(&[Run { text: " ".into(), block: &ws_block }, Run { text: "Visible".into(), block: &vis_block }], 0, false).as_deref(),
            Some("<p style=\"color:#008000\"> Visible</p>\n")
        );
    }

    #[test]
    fn document_escapes_markup_and_uses_only_known_image_media_types() {
        let payload = "<script>alert(\"x\")</script>\u{ffff}";
        let picture = crate::Image {
            ext: "svg+xml\" onerror=\"alert(1)",
            bytes: b"<svg/>".as_slice().into(),
            rect: [72., 60., 150., 120.],
            size: [78., 60.],
            rotation: 0.,
        };
        let page = Page { width: 612., height: 792., blocks: vec![block(payload, 72., 700., 200., 712.)], images: vec![picture], ..Page::default() };
        for simple in [false, true] {
            let body = super::write(std::slice::from_ref(&page), payload, Some(" en-Latn-GB "), simple);
            assert!(body.contains(r#"<html lang="en-Latn-GB">"#));
            assert!(body.contains("&lt;script&gt;alert(&quot;x&quot;)&lt;/script&gt;"));
            assert!(body.contains(r#"src="data:application/octet-stream;base64,PHN2Zy8+""#));
            assert!(!body.contains("onerror") && !body.contains("<script>") && !body.contains('\u{ffff}'));
        }
    }

    #[test]
    fn heading_level_is_clamped_and_empty_styled_cells_stay_clean() {
        let b = block("Deep Heading", 72.0, 700.0, 200.0, 712.0);
        let runs = [Run { text: "Deep Heading".into(), block: &b }];
        assert_eq!(para_html(&runs, 9, true).as_deref(), Some("<h6>Deep Heading</h6>\n"));

        let table = Table {
            rect: [0.0, 0.0, 100.0, 20.0],
            cols: vec![0.0, 50.0],
            rows: vec![vec![
                Cell { text: "\u{1}".into(), size: 11.0, bold: true, italic: true, color: [0.0; 3], span: 1 },
                Cell { text: "Val".into(), size: 11.0, bold: true, italic: false, color: [0.0; 3], span: 1 },
            ]],
            ruled: None,
        };
        assert_eq!(table_html(&table, true), "<table>\n<tr><td></td><td><strong>Val</strong></td></tr>\n</table>\n");
    }
}
