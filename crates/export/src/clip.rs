//! Bounded clipboard text. Separators are pending until another span arrives,
//! so copying a selection cannot leave a trailing newline or empty paragraph.
pub const MAX_CLIP_TEXT_BYTES: usize = 2 << 20;
pub const MAX_CLIP_HTML_BYTES: usize = 16 << 20;
pub const MAX_CLIP_SPANS: usize = 20_000;
const MAX_FAMILY_CHARS: usize = 64;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct ClipStyle {
    pub families: Vec<String>,
    pub size: f64,
    pub bold: bool,
    pub italic: bool,
    pub color: [f64; 3],
}
#[derive(Clone, Debug, PartialEq)]
pub struct ClipSpan {
    pub text: String,
    pub style: ClipStyle,
}
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ClipText {
    pub paragraphs: Vec<Vec<ClipSpan>>,
    pub truncated: bool,
}

#[derive(Default, Debug)]
pub struct ClipBuilder {
    clip: ClipText,
    boundary: Option<char>,
    bytes: usize,
    runs: usize,
    new_line: bool,
}

impl ClipBuilder {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn paragraph(&mut self) {
        self.new_line = true;
        self.boundary = None;
    }
    pub fn line_break(&mut self) {
        self.boundary = Some('\n');
    }
    pub fn space(&mut self) {
        self.boundary.get_or_insert(' ');
    }

    pub fn push(&mut self, text: &str, style: &ClipStyle) -> bool {
        if self.clip.truncated {
            return false;
        }
        if text.is_empty() {
            return true;
        }
        let next = self.new_line || self.clip.paragraphs.is_empty();
        let old = self.clip.paragraphs.last_mut().and_then(|p| p.last_mut());
        let append = !next && old.as_ref().is_some_and(|s| &s.style == style);
        let gap = self.boundary.take().filter(|_| !next);
        let needed = text.len().saturating_add(usize::from(gap.is_some()));
        if needed > MAX_CLIP_TEXT_BYTES - self.bytes || (!append && self.runs >= MAX_CLIP_SPANS) {
            self.clip.truncated = true;
            return false;
        }
        self.bytes += needed;
        if let Some(tail) = old {
            if let Some(c) = gap {
                tail.text.push(c);
            }
            if append {
                tail.text.push_str(text);
                return true;
            }
        }
        if next {
            self.clip.paragraphs.push(Vec::new());
            self.new_line = false;
        }
        if let Some(p) = self.clip.paragraphs.last_mut() {
            p.push(ClipSpan { text: text.into(), style: style.clone() });
            self.runs += 1;
        }
        true
    }
    pub fn finish(self) -> ClipText {
        self.clip
    }
}

fn family(value: &str) -> String {
    value.chars().take(MAX_FAMILY_CHARS).filter(|c| c.is_alphanumeric() || matches!(c, ' ' | '-' | '_')).collect::<String>().trim().to_owned()
}

pub fn font_family(base_font: &str) -> Vec<String> {
    let mut base = base_font;
    if let Some((tag, name)) = base.split_once('+')
        && tag.len() == 6
        && tag.bytes().all(|x| x.is_ascii_uppercase())
    {
        base = name;
    }
    base = base.split(',').next().unwrap_or_default();
    if let Some((name, style)) = base.rsplit_once('-')
        && style.len() < 32
        && ["bold", "italic", "heavy", "regular", "medium", "light", "black", "oblique", "roman", "normal", "semibold", "extrabold", "book"]
            .iter()
            .any(|s| style.to_ascii_lowercase().starts_with(s))
    {
        base = name;
    }
    let name = family(base.trim_end_matches("PSMT").trim_end_matches("MT"));
    if name.is_empty() {
        return Vec::new();
    }
    let mut pretty = String::new();
    let mut lower = false;
    for c in name.chars() {
        if c.is_uppercase() && lower {
            pretty.push(' ');
        }
        lower = c.is_lowercase();
        pretty.push(if c == '-' { ' ' } else { c });
    }
    if name == pretty || base.contains('+') { vec![name] } else { vec![pretty, name] }
}

fn css(style: &ClipStyle) -> String {
    let mut parts = vec![];
    let names: Vec<_> = style.families.iter().take(8).map(|n| family(n)).filter(|n| !n.is_empty()).collect();
    if !names.is_empty() {
        parts.push(format!("font-family:'{}'", names.join("','")));
    }
    if style.size.is_finite() && style.size != 0. {
        let pt = (10. * style.size.clamp(1., 1000.)).round() / 10.;
        parts.push(format!("font-size:{pt}pt"));
    }
    if let Some(color) = crate::hex(style.color) {
        parts.push(format!("color:#{color}"));
    }
    parts.join(";")
}

/// Emit only complete spans. Reserve space for closing tags before taking
/// untrusted text from the next run. No escaped copy of the whole input is built.
pub fn clip_html(text: &ClipText) -> (String, bool) {
    const START: &str = "<p style=\"margin:0\">";
    const END: &str = "</p>\n";
    let mut html = String::new();
    for paragraph in &text.paragraphs {
        if html.len() + START.len() + END.len() > MAX_CLIP_HTML_BYTES {
            return (html, true);
        }
        html.push_str(START);
        let mut repeat = true;
        for span in paragraph {
            let pos = html.len();
            let style = css(&span.style);
            if !style.is_empty() {
                html.push_str("<span style=\"");
                html.push_str(&style);
                html.push_str("\">");
            }
            if span.style.bold {
                html.push_str("<strong>");
            }
            if span.style.italic {
                html.push_str("<em>");
            }
            for c in span.text.chars() {
                match c {
                    '\n' => html.push_str("<br>"),
                    ' ' if repeat => html.push_str("&nbsp;"),
                    '<' => html.push_str("&lt;"),
                    '>' => html.push_str("&gt;"),
                    '"' => html.push_str("&quot;"),
                    '&' => html.push_str("&amp;"),
                    '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}' => continue,
                    c if c != '\t' && (c.is_control() || !craft_html::standalone::allowed(c)) => continue,
                    c => html.push(c),
                }
                repeat = matches!(c, ' ' | '\n');
                if html.len() > MAX_CLIP_HTML_BYTES {
                    break;
                }
            }
            if span.style.italic {
                html.push_str("</em>");
            }
            if span.style.bold {
                html.push_str("</strong>");
            }
            if !style.is_empty() {
                html.push_str("</span>");
            }
            if html.len() + END.len() > MAX_CLIP_HTML_BYTES {
                html.truncate(pos);
                html.push_str(END);
                return (html, true);
            }
        }
        html.push_str(END);
    }
    (html, text.truncated)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn style(size: f64, bold: bool, italic: bool, color: [f64; 3]) -> ClipStyle {
        ClipStyle { families: font_family("ABCDEF+Helvetica-Bold"), size, bold, italic, color }
    }

    #[test]
    fn heading_body_and_coloured_span_keep_their_formatting() {
        let mut b = ClipBuilder::new();
        let heading = style(24.0, true, false, [0.0; 3]);
        let body = style(11.5, false, false, [0.0; 3]);
        let red = style(11.5, false, true, [1.0, 0.0, 0.0]);
        b.push("Title", &heading);
        b.paragraph();
        b.push("Body", &body);
        b.space();
        b.push("text", &body);
        b.space();
        b.push("red", &red);
        let clip = b.finish();
        assert_eq!(clip.paragraphs.len(), 2);
        assert_eq!(clip.paragraphs.get(1).map(Vec::len), Some(2), "{clip:?}");
        let (html, cut) = clip_html(&clip);
        assert!(!cut);
        assert_eq!(
            html,
            "<p style=\"margin:0\"><span style=\"font-family:'Helvetica';font-size:24pt\"><strong>Title</strong></span></p>\n\
             <p style=\"margin:0\"><span style=\"font-family:'Helvetica';font-size:11.5pt\">Body text </span>\
             <span style=\"font-family:'Helvetica';font-size:11.5pt;color:#FF0000\"><em>red</em></span></p>\n"
        );
    }

    #[test]
    fn special_characters_are_escaped_and_cannot_leave_the_style() {
        let st = ClipStyle { families: vec!["Evil';}</style><script>\\\n".into()], size: f64::NAN, ..ClipStyle::default() };
        let mut b = ClipBuilder::new();
        b.push("<a href=\"x\">&\u{0}\u{1b}</a>  two\nline", &st);
        let (html, _) = clip_html(&b.finish());
        assert_eq!(
            html,
            "<p style=\"margin:0\"><span style=\"font-family:'Evilstylescript'\">&lt;a href=&quot;x&quot;&gt;&amp;&lt;/a&gt; &nbsp;two<br>line</span></p>\n"
        );
    }

    #[test]
    fn invisible_controls_and_bidi_overrides_are_dropped() {
        let mut b = ClipBuilder::new();
        b.push("a\u{85}b\u{9F}c\rd\u{202E}e\u{2066}f\u{2069}g\u{202A}h\u{2067}i\tj", &ClipStyle::default());
        assert_eq!(clip_html(&b.finish()).0, "<p style=\"margin:0\">abcdefghi\tj</p>\n");
    }

    #[test]
    fn font_sizes_stay_within_range() {
        for (size, want) in [(1e300, "1000"), (f64::MAX, "1000"), (2e306, "1000"), (0.2, "1"), (9.96, "10"), (-12.0, "1"), (f64::MIN, "1")] {
            let st = ClipStyle { size, ..ClipStyle::default() };
            let mut b = ClipBuilder::new();
            b.push("x", &st);
            let (html, _) = clip_html(&b.finish());
            assert_eq!(html, format!("<p style=\"margin:0\"><span style=\"font-size:{want}pt\">x</span></p>\n"), "{size}");
        }
    }

    #[test]
    fn families_read_like_a_word_processor_names_them() {
        let f = |b: &str| font_family(b);
        assert_eq!(f("ABCDEF+TimesNewRomanPSMT"), ["Times New Roman", "TimesNewRoman"]);
        assert_eq!(f("Arial,BoldItalic"), ["Arial"]);
        assert_eq!(f("Arial-BoldMT"), ["Arial"]);
        assert_eq!(f("Helvetica-Oblique"), ["Helvetica"]);
        assert_eq!(f("MS-Gothic"), ["MS Gothic", "MS-Gothic"], "a hyphen before a family word stays in the name");
        assert_eq!(f("Segoe-UI-Bold"), ["Segoe UI", "Segoe-UI"], "the style is the last part");
        assert_eq!(f("SimSun"), ["Sim Sun", "SimSun"], "the name as spelt is tried too");
        assert_eq!(f("abcdef+Foo"), ["abcdefFoo"], "a lower-case prefix is not a subset tag");
        assert!(f("").is_empty());
        assert!(f("+'\"\\;").is_empty());
        assert!(f(&"Ab".repeat(10_000)).iter().all(|f| f.chars().count() <= MAX_FAMILY_CHARS * 2));
        let st = ClipStyle { families: f("SimSun"), ..ClipStyle::default() };
        let mut b = ClipBuilder::new();
        b.push("x", &st);
        assert_eq!(clip_html(&b.finish()).0, "<p style=\"margin:0\"><span style=\"font-family:'Sim Sun','SimSun'\">x</span></p>\n");
    }

    #[test]
    fn spaces_html_would_collapse_keep_their_width() {
        let (a, c) = (ClipStyle::default(), ClipStyle { bold: true, ..ClipStyle::default() });
        let mut b = ClipBuilder::new();
        b.push(" lead a ", &a);
        b.push(" b", &c);
        b.line_break();
        b.push(" c", &a);
        assert_eq!(
            clip_html(&b.finish()).0,
            "<p style=\"margin:0\">&nbsp;lead a <strong>&nbsp;b<br></strong>&nbsp;c</p>\n",
            "at a paragraph's start, across runs and after a break"
        );
    }

    #[test]
    fn a_default_builder_starts_a_paragraph() {
        let mut b = ClipBuilder::default();
        assert!(b.push("x", &ClipStyle::default()));
        assert_eq!(b.finish().paragraphs.len(), 1);
    }

    #[test]
    fn empty_and_huge_selections_are_bounded() {
        let b = ClipBuilder::new();
        assert_eq!(clip_html(&b.finish()), (String::new(), false));
        let mut b = ClipBuilder::new();
        b.space();
        assert!(b.push("", &ClipStyle::default()));
        assert!(b.finish().paragraphs.is_empty(), "nothing pushed, nothing kept");

        // Alternating styles: the span cap stops it.
        let (a, c) = (style(10.0, false, false, [0.0; 3]), style(10.0, true, false, [0.0; 3]));
        let mut b = ClipBuilder::new();
        let mut kept = 0usize;
        for i in 0..MAX_CLIP_SPANS + 10 {
            if b.push("x", if i % 2 == 0 { &a } else { &c }) {
                kept += 1;
            }
        }
        let clip = b.finish();
        assert!(clip.truncated);
        assert_eq!(kept, MAX_CLIP_SPANS);
        // Exactly at the cap, a new paragraph is refused before it is opened.
        let mut b = ClipBuilder::new();
        for i in 0..MAX_CLIP_SPANS {
            assert!(b.push("x", if i % 2 == 0 { &a } else { &c }));
        }
        b.paragraph();
        assert!(!b.push("x", &a));
        let clip = b.finish();
        assert!(clip.truncated);
        assert_eq!(clip.paragraphs.len(), 1, "no empty paragraph past the cap");
        // One style: the text cap stops it.
        let mut b = ClipBuilder::new();
        let chunk = "y".repeat(1 << 16);
        // Bounded, so the test fails rather than runs on when the cap is gone.
        let pushes = (0..MAX_CLIP_TEXT_BYTES / chunk.len() + 2).take_while(|_| b.push(&chunk, &a)).count();
        assert_eq!(pushes, MAX_CLIP_TEXT_BYTES / chunk.len(), "the cap stopped it");
        let clip = b.finish();
        assert!(clip.truncated);
        assert!(clip.paragraphs.iter().flatten().map(|s| s.text.len()).sum::<usize>() <= MAX_CLIP_TEXT_BYTES);
        // HTML: escaping grows text up to sixfold; the writer still stops at its cap.
        let big = ClipText { paragraphs: vec![vec![ClipSpan { text: "<".repeat(1 << 20), style: a.clone() }]; 8], truncated: false };
        let (html, cut) = clip_html(&big);
        assert!(cut, "the cut is reported");
        assert!(html.len() <= MAX_CLIP_HTML_BYTES && html.ends_with("</p>\n"), "{}", html.len());
        assert!(html.len() > MAX_CLIP_HTML_BYTES / 2);
        // Empty paragraphs count against the cap too.
        let empty = ClipText { paragraphs: vec![Vec::new(); MAX_CLIP_HTML_BYTES / 20], truncated: false };
        let (html, cut) = clip_html(&empty);
        assert!(cut && html.len() <= MAX_CLIP_HTML_BYTES, "{}", html.len());
    }
}
