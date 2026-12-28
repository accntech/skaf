//! Write standalone HTML directly from laid-out PDF extraction data.
use base64::{Engine, prelude::BASE64_STANDARD};

use crate::{
    Image, Table,
    as_docx::{image_mime, rgb8},
    layout::Run,
};

const RICH_CSS: &str = concat!(
    "<style>\n",
    "body { max-width: 46em; margin: 2em auto; font-family: sans-serif; line-height: 1.45; }\n",
    "hr { border: 0; border-top: 1px solid #ccc; margin: 2em 0; }\n",
    "img { max-width: 100%; }\n",
    "table { border-collapse: collapse; margin: 1em 0; }\n",
    "td, th { padding: 2px 6px; vertical-align: top; border: 1px solid #999; }\n",
    "</style>\n",
);

/// Text accepted by standalone exports. Keep CR, LF, TAB and the valid
/// Unicode scalars shared with the Word package.
pub(crate) fn allowed(ch: char) -> bool {
    match ch as u32 {
        0x09 | 0x0A | 0x0D => true,
        0x00..=0x1F | 0x7F | 0xFFFE | 0xFFFF => false,
        _ => true,
    }
}

#[cfg(test)]
pub(crate) fn base64(bytes: &[u8]) -> String {
    BASE64_STANDARD.encode(bytes)
}

fn has_text(text: &str) -> bool {
    text.chars().any(|ch| allowed(ch) && !ch.is_whitespace())
}

fn escaped(dst: &mut String, text: &str) {
    let mut begin = 0;
    for (at, ch) in text.char_indices() {
        let replacement = match ch {
            '&' => "&amp;",
            '<' => "&lt;",
            '>' => "&gt;",
            '"' => "&quot;",
            _ if !allowed(ch) => "",
            _ => continue,
        };
        dst.push_str(&text[begin..at]);
        dst.push_str(replacement);
        begin = at + ch.len_utf8();
    }
    dst.push_str(&text[begin..]);
}

fn color_attr(output: &mut String, [r, g, b]: [u8; 3]) {
    const DIGITS: &[u8; 16] = b"0123456789ABCDEF";
    output.push_str(" style=\"color:#");
    for channel in [r, g, b] {
        output.push(char::from(DIGITS[usize::from(channel >> 4)]));
        output.push(char::from(DIGITS[usize::from(channel & 15)]));
    }
    output.push('"');
}

fn styled(output: &mut String, text: &str, strong: bool, italic: bool, color: Option<[u8; 3]>) {
    if let Some(ink) = color {
        output.push_str("<span");
        color_attr(output, ink);
        output.push('>');
    }
    if strong {
        output.push_str("<strong>");
    }
    if italic {
        output.push_str("<em>");
    }
    escaped(output, text);
    if italic {
        output.push_str("</em>");
    }
    if strong {
        output.push_str("</strong>");
    }
    if color.is_some() {
        output.push_str("</span>");
    }
}

pub(super) struct Document<'pages> {
    last_image: Option<(&'pages [u8], std::ops::Range<usize>)>,
    output: String,
    simple: bool,
}

impl<'pages> Document<'pages> {
    pub(super) fn new(title: &str, language: Option<&str>, simple: bool) -> Self {
        let mut output = String::from("<!DOCTYPE html>\n<html");
        if let Some(tag) = language {
            output.push_str(" lang=\"");
            escaped(&mut output, tag);
            output.push('"');
        }
        output.push_str(">\n<head>\n<meta charset=\"utf-8\">\n<title>");
        escaped(&mut output, title);
        output.push_str("</title>\n");
        output.push_str(if simple { "\n" } else { RICH_CSS });
        output.push_str("</head>\n<body>\n");
        Self { last_image: None, output, simple }
    }

    pub(super) fn paragraph(&mut self, runs: &[Run<'_>], depth: u8) {
        if let Some((first, run)) = runs.iter().enumerate().find(|(_, run)| has_text(&run.text)) {
            let inherited = if self.simple { [0; 3] } else { rgb8(run.block.color) };
            let heading = depth.min(6);
            let tag = ["p", "h1", "h2", "h3", "h4", "h5", "h6"][usize::from(heading)];
            let dst = &mut self.output;
            dst.push('<');
            dst.push_str(tag);
            if inherited != [0; 3] {
                color_attr(dst, inherited);
            }
            dst.push('>');
            for (i, run) in runs.iter().enumerate() {
                if i < first || (i != first && !has_text(&run.text)) {
                    // Keep spacing between runs without letting a space
                    // choose its own emphasis or paragraph ink.
                    escaped(dst, &run.text);
                    continue;
                }
                let ink = if self.simple {
                    None
                } else {
                    let value = rgb8(run.block.color);
                    (value != inherited).then_some(value)
                };
                styled(dst, &run.text, run.block.bold && heading == 0, run.block.italic, ink);
            }
            dst.push_str("</");
            dst.push_str(tag);
            dst.push_str(">\n");
        }
    }

    pub(super) fn table(&mut self, table: &Table) {
        use std::fmt::Write;
        let dst = &mut self.output;
        dst.push_str("<table>\n");
        for row in &table.rows {
            dst.push_str("<tr>");
            for cell in row {
                dst.push_str("<td");
                if cell.span > 1 {
                    let _ = write!(dst, " colspan=\"{}\"", cell.span);
                }
                if !self.simple {
                    let color = rgb8(cell.color);
                    if color != [0; 3] {
                        color_attr(dst, color);
                    }
                }
                dst.push('>');
                let text = has_text(&cell.text);
                styled(dst, &cell.text, text && cell.bold, text && cell.italic, None);
                dst.push_str("</td>");
            }
            dst.push_str("</tr>\n");
        }
        dst.push_str("</table>\n");
    }

    pub(super) fn page_break(&mut self) {
        self.output.push_str("<hr>\n");
    }

    pub(super) fn image(&mut self, image: &'pages Image) {
        let dst = &mut self.output;
        dst.push_str("<p><img alt=\"\" src=\"data:");
        // Use the local MIME allow-list. An extracted extension can never
        // supply its own media type, HTML or URL.
        dst.push_str(image_mime(image.ext));
        dst.push_str(";base64,");
        // Logos and other repeated assets often share an Arc. Borrow the
        // input for identity and reuse the encoded text already in the output.
        if let Some((bytes, range)) = &self.last_image
            && std::ptr::eq(*bytes, image.bytes.as_ref())
        {
            dst.extend_from_within(range.clone());
        } else {
            let start = dst.len();
            BASE64_STANDARD.encode_string(&image.bytes, dst);
            self.last_image = Some((&image.bytes, start..dst.len()));
        }
        dst.push_str("\"></p>\n");
    }

    pub(super) fn finish(mut self) -> String {
        self.output.push_str("</body>\n</html>\n");
        self.output
    }

    #[cfg(test)]
    pub(super) fn fragment(simple: bool) -> Self {
        Self { last_image: None, output: String::new(), simple }
    }

    #[cfg(test)]
    pub(super) fn into_fragment(self) -> String {
        self.output
    }
}

#[test]
fn repeat_only_reuses_bytes_and_keeps_each_media_type() {
    use crate::Image;
    let png = Image { ext: "png", bytes: b"AB".as_slice().into(), rect: [0.; 4], size: [0.; 2], rotation: 0. };
    let jpeg = Image { ext: "jpg", ..png.clone() };
    let other = Image { bytes: b"AC".as_slice().into(), ..png.clone() };
    let mut content = Document::fragment(false);
    for picture in [&png, &jpeg, &other, &png, &png] {
        content.image(picture)
    }
    let result = content.into_fragment();
    assert_eq!(result.matches("data:image/png;base64,QUI=").count(), 3);
    assert_eq!(result.matches("data:image/jpeg;base64,QUI=").count(), 1);
    assert_eq!(result.matches("data:image/png;base64,QUM=").count(), 1);
}
