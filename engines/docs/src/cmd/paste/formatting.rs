//! Convert external text, apply destination paragraph formatting, and preserve
//! emphasis only if the source run actually draws it.
use super::{Arc, CharProps, Cow, Document, Fragment, InlineObject, Paragraph, Session, StyleSheet, each_para, html_fragment};
use skaf_docs_layout::fields::{FieldCtx, field_name, field_text};
use skaf_docs_model::{
    para::{OBJ, Wrap},
    props::Underline,
    resolve::ResolvedChar,
    styles::StyleKind,
};

fn find_tag(input: &str, tag: &str) -> Option<usize> {
    input.match_indices('<').find_map(|(at, _)| {
        let candidate = input.get(at..at + tag.len())?;
        let boundary = input.as_bytes().get(at + tag.len());
        (candidate.eq_ignore_ascii_case(tag) && boundary.is_some_and(|ch| ch.is_ascii_whitespace() || *ch == b'>')).then_some(at)
    })
}

pub(super) fn body(html: &str) -> Option<&str> {
    let raw = &html[find_tag(html, "<body")?..];
    let (_, rest) = raw.split_once('>')?;
    let end = rest.rmatch_indices('<').find_map(|(at, _)| rest.get(at..at + 7)?.eq_ignore_ascii_case("</body>").then_some(at))?;
    Some(&rest[..end])
}
fn margins(mut html: &str) -> [f32; 2] {
    let mut points = [36., 36.];
    let length = |value: &str, default: f32| {
        skaf_docs_formats::html::css_len_pt(&value.trim().to_ascii_lowercase()).map(|pt| pt.clamp(0., 1584.)).unwrap_or(default)
    };
    while let Some(start) = find_tag(html, "<style") {
        let Some((_, tail)) = html[start..].split_once('>') else { break };
        let end = find_tag(tail, "</style").unwrap_or(tail.len());
        html = &tail[end..];
        for (targets, body) in tail[..end].split('}').filter_map(|rule| rule.split_once('{')) {
            if !targets.split(',').any(|sel| sel.trim().trim_start_matches("<!--").trim().eq_ignore_ascii_case("blockquote")) {
                continue;
            }
            for (name, value) in body.split(';').filter_map(|entry| entry.split_once(':')) {
                let name = name.trim();
                if name.eq_ignore_ascii_case("margin-left") {
                    points[0] = length(value, points[0]);
                }
                if name.eq_ignore_ascii_case("margin-right") {
                    points[1] = length(value, points[1]);
                }
                if name.eq_ignore_ascii_case("margin") {
                    let mut terms = value.split_whitespace();
                    let Some(first) = terms.next() else { continue };
                    let right = terms.next().unwrap_or(first);
                    let left = terms.nth(1).unwrap_or(right);
                    points = [length(left, points[0]), length(right, points[1])];
                }
            }
        }
    }
    points
}
pub(super) fn read_html(html: &str, plain: Option<&str>) -> Result<Document, String> {
    use skaf_docs_formats::html::{import, keep_text_breaks};
    let raw = keep_text_breaks(html_fragment(html), plain.unwrap_or(""));
    let mut result = import(&raw)?;
    let mut insets = None;
    for item in &mut result.body {
        each_para(Arc::make_mut(item), 0, &mut |p| {
            if p.props.style.as_deref() != Some("Quote") {
                return;
            }
            let [left, right] = *insets.get_or_insert_with(|| margins(html));
            p.props.style = None;
            p.props.indent_right.get_or_insert(right);
            p.props.indent_left.get_or_insert(left);
            p.touch();
        });
    }
    Ok(result)
}

pub(super) fn detach(p: &mut Paragraph) {
    if let Some(page) = &mut p.section {
        page.title_page = false;
        page.footers = Default::default();
        page.headers = Default::default();
    }
}
fn normalize_face(props: &mut CharProps) {
    use skaf_docs_fonts::word::resolve;
    let Some(font) = props.font.as_deref() else { return };
    let suffix = |name: &str| font.get(font.len().saturating_sub(name.len())..).is_some_and(|end| end.eq_ignore_ascii_case(name));
    let slanted =
        [" bold oblique", " bold italic", "-boldit", "-boldoblique", "-boldobliquemt", "-bolditalic", "-bolditalicmt"].into_iter().any(suffix);
    if !slanted && ![" bold", "-bold", "-boldmt"].into_iter().any(suffix) {
        return;
    }
    let chosen = resolve(font, false, false);
    if chosen.substituted || chosen.face.weight < 600. {
        return;
    }
    let family = chosen.face.family.to_string();
    if resolve(&family, false, slanted).face.weight >= 600. || resolve(&family, true, slanted).face.id() != chosen.face.id() {
        return;
    }
    props.font = Some(family);
    props.bold = Some(true);
    props.bold_cs = props.bold;
    if slanted {
        props.italic = Some(true);
        props.italic_cs = props.italic;
    }
}

pub(super) fn adopt(s: &mut Session, doc: Document) -> Fragment {
    let mut data = s.doc.adopt(doc);
    let mut size_images = false;
    for block in &mut data.blocks {
        each_para(block, 0, &mut |p| {
            detach(p);
            if !size_images {
                size_images = p.objects.iter().any(|obj| matches!(obj,InlineObject::Image{float,..} if float.wrap==Wrap::Inline));
            }
            for run in &mut p.runs {
                normalize_face(&mut run.props);
            }
        });
    }
    if size_images {
        let room = s.room_at(&s.sel.ordered().0);
        for block in &mut data.blocks {
            crate::io::fit_block_pictures(block, room);
        }
    }
    data
}

fn rendered<'a>(object: &'a InlineObject, fields: &FieldCtx) -> Option<Cow<'a, str>> {
    if let InlineObject::NoteRef { custom, .. } = object {
        return Some(Cow::Borrowed(if custom.is_empty() { "1" } else { custom }));
    }
    let InlineObject::Field { instr, result, form, code: false, .. } = object else { return None };
    if !form.is_empty() {
        return None;
    }
    Some(match field_name(instr).as_str() {
        "STYLEREF" if !result.is_empty() => Cow::Borrowed(result),
        "EQ" | "PAGE" | "STYLEREF" | "PAGEREF" | "NUMPAGES" | "SECTIONPAGES" | "SECTION" => Cow::Borrowed("1"),
        _ => Cow::Owned(field_text(instr, result, fields).0),
    })
}

fn styled(styles: &StyleSheet, input: &CharProps) -> CharProps {
    let mut attrs = CharProps::default();
    if let Some(key) = &input.style {
        for parent in styles.chain(key).into_iter().filter(|p| matches!(p.kind, StyleKind::Paragraph | StyleKind::Character)) {
            attrs.overlay(&parent.chr);
        }
    }
    attrs.overlay(input);
    attrs
}

fn emphasis(props: &CharProps, base: &CharProps, raw: &str, objects: &[InlineObject], ctx: &FieldCtx) -> (bool, bool) {
    let glyph = ResolvedChar::from(&CharProps {
        rtl: props.rtl.or(base.rtl),
        cs: props.cs.or(base.cs),
        italic_cs: props.italic_cs.or(base.italic_cs.map(|_| false)),
        bold_cs: props.bold_cs.or(base.bold_cs.map(|_| false)),
        italic: props.italic,
        bold: props.bold,
        ..Default::default()
    });
    // Examine the two script classes at most once. Field text is processed
    // separately to avoid joining all field results into one temporary buffer.
    let mut seen = [false; 2];
    let mut inspect = |text: &str| {
        for c in text.chars().filter(|&c| skaf_docs_layout::para::draws_something(c)) {
            seen[usize::from(glyph.uses_complex(c))] = true;
            if seen == [true, true] {
                return true;
            }
        }
        false
    };
    if !inspect(raw) {
        for obj in objects {
            if let Some(label) = rendered(obj, ctx)
                && inspect(&label)
            {
                break;
            }
        }
    }
    (seen[0] && glyph.bold || seen[1] && glyph.bold_cs, seen[0] && glyph.italic || seen[1] && glyph.italic_cs)
}

pub fn merge_formatting(s: &Session, fragment: &mut Fragment) {
    merge(s, fragment, &s.doc.styles)
}
pub(super) fn merge(s: &Session, fragment: &mut Fragment, styles: &StyleSheet) {
    let mut typing = s.typing_props();
    typing.fmt_change = None;
    typing.ins = None;
    typing.del = None;
    let dest = s.doc.para_at(&s.sel.ordered().0).map(|p| p.props.clone()).unwrap_or_default();
    let (file, full) = s.resolved_filenames();
    let context = FieldCtx {
        filename: file.into(),
        filepath: full.into(),
        author: s.doc.core.creator.as_str().into(),
        title: s.doc.core.title.as_str().into(),
        ..Default::default()
    };
    for block in &mut fragment.blocks {
        each_para(block, 0, &mut |p| {
            let (_, inherited) = styles.para_style_props(p.props.style.as_deref().unwrap_or("Normal"));
            p.props.clone_from(&dest);
            let (mut byte, mut index) = (0usize, 0usize);
            for run in &mut p.runs {
                let next = byte.saturating_add(run.len);
                let text = p.text.get(byte..next).unwrap_or("");
                byte = next;
                let start = index;
                if start < p.objects.len() {
                    index += text.matches(OBJ).count().min(p.objects.len() - start);
                }
                let original = &mut run.props;
                let attrs = styled(styles, original);
                let (bold, italic) = emphasis(&attrs, &inherited, text, &p.objects[start..index], &context);
                let mut replacement = typing.clone();
                replacement.link = original.link.take();
                replacement.del = original.del;
                replacement.ins = original.ins;
                if italic {
                    replacement.italic_cs = Some(true);
                    replacement.italic = Some(true);
                }
                if bold {
                    replacement.bold_cs = Some(true);
                    replacement.bold = Some(true);
                }
                if let Some(style) = attrs.underline.filter(|style| *style != Underline::None) {
                    replacement.underline = Some(style);
                }
                if attrs.strike == Some(true) {
                    replacement.strike = attrs.strike;
                }
                *original = replacement;
            }
            p.touch();
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn clipboard_body_requires_a_complete_tag_name() {
        assert_eq!(body("<Bodyguard>payload</body>"), None);
        assert_eq!(body("<BoDy class='note'>βeta</BODY>"), Some("βeta"));
        assert_eq!(body("😀<body👋>draft</body>"), None);
    }
    #[test]
    fn quote_margin_shorthands_and_overrides_cascade() {
        let markup = "<styleSheet>blockquote {margin: 1pt}</styleSheet><STYLE>em, blockquote{margin: 0 6pt 4pt 9pt}</STYLE>";
        assert_eq!(margins(markup), [9., 6.]);
        assert_eq!(margins(&format!("{markup}<style>blockquote{{margin-left:2pt}}</style>")), [2., 6.]);
        assert_eq!(margins("ordinary content"), [36., 36.]);
    }
}
