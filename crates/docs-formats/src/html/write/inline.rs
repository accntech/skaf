//! Inline styles, text, and objects in HTML's normal and preformatted modes.

use std::fmt::Write;

use crate::model::{self, Fmt, Img, Inline};

use super::{Style, escaped};

pub(super) fn append(html: &mut String, inlines: &[Inline], preformatted: bool) {
    let start = html.len();
    for item in inlines {
        let at_start = html.len() == start;
        match item {
            Inline::Text(text, fmt) | Inline::Control { text, fmt, .. } => {
                formatted(html, fmt, |html| content(html, text, at_start, preformatted));
            }
            Inline::Field { instr, result, fmt, .. } if !model::shows_nothing(instr) => {
                formatted(html, fmt, |html| content(html, result, at_start, preformatted));
            }
            Inline::Ruby { base, ruby, fmt } => {
                formatted(html, fmt, |html| {
                    html.push_str("<ruby>");
                    content(html, base, at_start, preformatted);
                    html.push_str("<rt>");
                    content(html, ruby, false, preformatted);
                    html.push_str("</rt></ruby>");
                });
            }
            Inline::Image(picture) => image(html, picture),
            Inline::Anchor(name) => {
                html.push_str("<a id=\"");
                escaped(html, name);
                html.push_str("\"></a>");
            }
            Inline::Figure(alt) | Inline::Chart(model::Chart { alt, .. }) => {
                html.push_str("<img alt=\"");
                escaped(html, alt);
                html.push_str("\">");
            }
            Inline::Equation { linear, display } => {
                html.push_str(&skaf_docs_equations::mathml::linear_to_mathml(linear, *display));
            }
            Inline::Field { .. }
            | Inline::FieldStart(_)
            | Inline::FieldEnd
            | Inline::Note { .. }
            | Inline::Comment { .. }
            | Inline::CommentEnd(_)
            | Inline::AnchorEnd(_)
            | Inline::Shape { .. }
            | Inline::Group { .. } => {}
        }
    }
}

fn image(html: &mut String, picture: &Img) {
    html.push_str("<img src=\"data:");
    html.push_str(model::mime_of(&picture.ext));
    html.push_str(";base64,");
    // Only the last batch may need padding. Limit the temporary allocation for large images.
    for batch in picture.data.chunks(12 * 1024) {
        html.push_str(&model::base64_encode(batch));
    }
    html.push_str("\" alt=\"");
    escaped(html, &picture.alt);
    let width = (picture.w / 0.75).round();
    let height = (picture.h / 0.75).round();
    let _ = write!(html, "\" width=\"{width}\" height=\"{height}\">");
}

fn content(html: &mut String, text: &str, mut leading_space: bool, preformatted: bool) {
    if preformatted {
        escaped(html, text);
        return;
    }
    let mut start = 0;
    for (index, byte) in text.bytes().enumerate() {
        let special = match byte {
            b'\n' => "<br>",
            b'\t' => "<span style=\"white-space:pre\">\t</span>",
            b' ' if leading_space => "&nbsp;",
            _ => {
                leading_space = byte == b' ';
                continue;
            }
        };
        escaped(html, &text[start..index]);
        html.push_str(special);
        start = index + 1;
        leading_space = byte != b'\t';
    }
    escaped(html, &text[start..]);
}

fn formatted(html: &mut String, fmt: &Fmt, body: impl FnOnce(&mut String)) {
    let href = fmt.link.as_deref().filter(|href| skaf_docs_reader_model::link::is_safe_href(href));
    if let Some(url) = href {
        html.push_str("<a href=\"");
        escaped(html, url);
        html.push_str("\">");
    }
    let emphasis = [
        (fmt.bold, "strong"),
        (fmt.italic, "em"),
        (fmt.underline, "u"),
        (fmt.strike, "s"),
        (fmt.sup, "sup"),
        (fmt.sub && !fmt.sup, "sub"),
        (fmt.code, "code"),
    ];
    for (_, tag) in emphasis.iter().filter(|(apply, _)| *apply) {
        let _ = write!(html, "<{tag}>");
    }
    let span = fmt.color.is_some() || fmt.background.is_some() || fmt.size.is_some() || fmt.font.is_some();
    if span {
        html.push_str("<span");
        let mut style = Style::new(html);
        if let Some(color) = fmt.color {
            style.color("color", color);
        }
        if let Some(background) = fmt.background {
            style.color("background-color", background);
        }
        if let Some(size) = fmt.size {
            style.point("font-size", size, false);
        }
        if let Some(font) = &fmt.font {
            font_family(style.property("font-family"), font);
        }
        style.finish();
        html.push('>');
    }
    body(html);
    if span {
        html.push_str("</span>");
    }
    for (_, tag) in emphasis.iter().rev().filter(|(apply, _)| *apply) {
        let _ = write!(html, "</{tag}>");
    }
    if href.is_some() {
        html.push_str("</a>");
    }
}

/// CSS escapes protect the quoted family string and readers that split at semicolons or commas.
fn font_family(html: &mut String, family: &str) {
    html.push('\'');
    let mut start = 0;
    for (i, ch) in family.char_indices() {
        if ch == '\0' {
            escaped(html, &family[start..i]);
            html.push('\u{fffd}');
        } else if matches!(ch, '\'' | '"' | '\\' | ';' | ',') || ch.is_control() {
            escaped(html, &family[start..i]);
            let _ = write!(html, "\\{:x} ", u32::from(ch));
        } else {
            continue;
        }
        start = i + ch.len_utf8();
    }
    escaped(html, &family[start..]);
    html.push('\'');
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hidden_fields_are_omitted_from_formatted_code() {
        let fields = ["SET tag secret", "ASK name Prompt", "PAGE"].map(|instr| Inline::Field {
            instr: instr.into(),
            result: format!("({instr})"),
            fmt: Fmt { bold: true, ..Default::default() },
            locked: false,
        });
        let mut actual = String::new();
        append(&mut actual, &fields, true);
        assert_eq!(actual, "<strong>(PAGE)</strong>");
    }

    #[test]
    fn image_encoding_pads_only_after_the_last_batch() {
        let data = std::sync::Arc::new(vec![0x7E; 12 * 1024 + 2]);
        let picture = Img {
            data: data.clone(),
            ext: "png".into(),
            w: 90.0,
            h: 45.0,
            alt: "description".into(),
            float: None,
            object: None,
            crop: [0.0; 4],
            link: None,
        };
        let mut actual = String::new();
        image(&mut actual, &picture);
        assert_eq!(
            actual,
            format!("<img src=\"data:image/png;base64,{}\" alt=\"description\" width=\"120\" height=\"60\">", model::base64_encode(&data))
        );
    }
}
