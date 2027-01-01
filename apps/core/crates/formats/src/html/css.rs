//! CSS and presentational HTML interpreted by the document reader.
use self::cascade::Properties;
use crate::model::{Fmt, Para, Spacing, kept_font, kept_link, parse_color};
use document_reader::Rgb;
use document_reader::props::{Align, Borders, LineSpacing, VAlign};

mod cascade;
mod dimensions;
mod paint;

pub(super) use cascade::Sheet;
pub use dimensions::css_len_pt;
pub const PAGE_FONT: &str = "Times New Roman";

#[derive(Clone, Copy)]
enum Quote {
    Unquoted,
    Quoted(u8),
}

impl Quote {
    fn after(self, byte: u8) -> Self {
        match self {
            Self::Unquoted if matches!(byte, b'\'' | b'"') => Self::Quoted(byte),
            Self::Quoted(end) if byte == end => Self::Unquoted,
            state => state,
        }
    }
}

#[derive(Clone, Default)]
pub(super) struct Style {
    pub fmt: Fmt,
    pub align: Option<Align>,
    pub spacing: Spacing,
    pub pre: bool,
    pub rtl: bool,
    shading: Option<Rgb>,
    code_block: bool,
    computed_background: Option<Rgb>,
    cell_backdrop: Option<Rgb>,
    cell_boundary: bool,
    root_paint_suppressed: bool,
    pub break_before: bool,
    pub break_after: bool,
    own: Properties,
}

impl Style {
    pub fn root(page: bool) -> Self {
        let mut root = Self::default();
        if page {
            root.fmt.font = kept_font(PAGE_FONT);
            root.fmt.size = Some(12.);
            root.spacing.line = Some(LineSpacing::Multiple(1.));
        }
        root
    }

    pub fn get(&self, key: &str) -> Option<&str> {
        self.own.get(key).map(|item| item.value.as_ref())
    }

    pub fn apply(&self, p: &mut Para) {
        p.spacing = self.spacing;
        p.align = self.align;
        p.rtl = self.rtl;
        if let Some(color) = self.paragraph_shading() {
            p.extra.get_or_insert_with(Default::default).shading = Some(color);
        }
    }

    pub fn cell_shading(&self) -> Option<Rgb> {
        self.cell_backdrop
    }
    pub fn paragraph_shading(&self) -> Option<Rgb> {
        self.shading
    }

    pub fn vertical_align(&self) -> Option<VAlign> {
        match self.get("vertical-align")?.to_ascii_lowercase().as_str() {
            "top" => Some(VAlign::Top),
            "center" | "middle" => Some(VAlign::Center),
            "bottom" => Some(VAlign::Bottom),
            _ => None,
        }
    }

    pub fn cell_borders(&self) -> Option<Borders> {
        dimensions::borders(self)
    }

    pub fn has_grid(&self) -> Option<bool> {
        let base = self.own.get("border");
        let mut visible = None;
        for side in ["border-top", "border-right", "border-bottom", "border-left"] {
            if let Some(decl) = [base, self.own.get(side)].into_iter().flatten().max_by_key(|d| d.rank) {
                let hidden = decl
                    .value
                    .split_ascii_whitespace()
                    .any(|word| matches!(word.to_ascii_lowercase().as_str(), "none" | "hidden" | "0" | "0px" | "0pt"));
                visible = Some(visible.unwrap_or(false) || !hidden);
            }
        }
        visible
    }

    fn child<'a>(parent: &Self, tag: &str, attr: impl Fn(&str) -> Option<&'a str>, page: bool, own: Properties) -> Self {
        let inside_paragraph = matches!(
            tag,
            "a" | "span"
                | "b"
                | "i"
                | "u"
                | "s"
                | "strong"
                | "em"
                | "font"
                | "small"
                | "big"
                | "sup"
                | "sub"
                | "code"
                | "mark"
                | "ruby"
                | "ins"
                | "del"
                | "strike"
                | "tt"
                | "kbd"
                | "samp"
                | "var"
                | "cite"
                | "dfn"
        );
        let mut next = Self {
            fmt: parent.fmt.clone(),
            align: parent.align,
            pre: parent.pre,
            rtl: parent.rtl,
            spacing: if inside_paragraph { parent.spacing } else { Spacing { line: parent.spacing.line, ..Spacing::default() } },
            shading: parent.shading,
            code_block: parent.code_block || tag == "pre",
            own,
            ..Self::default()
        };
        let heading = match tag {
            "h1" => Some(24.),
            "h2" => Some(18.),
            "h3" => Some(13.5),
            "h4" => Some(12.),
            "h5" => Some(10.),
            "h6" => Some(7.5),
            _ => None,
        };
        if page {
            if let Some(size) = heading {
                next.fmt.bold = true;
                next.fmt.size = Some(size);
                next.fmt.color.get_or_insert(Rgb(0, 0, 0));
            }
            if tag == "p" || heading.is_some() {
                next.spacing.before_auto = true;
                next.spacing.after_auto = true;
            }
        }
        match tag {
            "b" | "strong" | "th" => next.fmt.bold = true,
            "i" | "em" | "address" | "var" | "cite" | "dfn" => next.fmt.italic = true,
            "mark" => next.fmt.background = Some(Rgb(255, 255, 0)),
            "ins" | "u" => next.fmt.underline = true,
            "del" | "s" | "strike" => next.fmt.strike = true,
            "kbd" | "tt" | "code" | "samp" => next.fmt.code = true,
            "sub" => {
                next.fmt.sub = true;
                next.fmt.sup = false;
            }
            "sup" => {
                next.fmt.sup = true;
                next.fmt.sub = false;
            }
            "pre" => next.pre = true,
            "a" => {
                if let Some(target) = attr("href").map(str::trim).filter(|target| document_reader::link::is_safe_href(target)) {
                    next.fmt.link = kept_link(target);
                }
            }
            "center" => next.align = Some(Align::Center),
            "big" => next.fmt.size = Some(parent.fmt.size.map_or(14., |n| n * 1.2)),
            "small" => next.fmt.size = Some(parent.fmt.size.map_or(10., |n| n * 0.833)),
            "font" => {
                if let Some(rgb) = attr("color").and_then(parse_color) {
                    next.fmt.color = Some(rgb);
                }
                if let Some(value) = attr("face") {
                    family(&mut next.fmt, value, page);
                }
                if let Some(size) = attr("size").and_then(dimensions::html_font_size) {
                    next.fmt.size = Some(size);
                }
            }
            _ => {}
        }
        if tag != "table"
            && let Some(align) = attr("align").and_then(alignment)
        {
            next.align = Some(align);
        }
        if let Some(align) = next.get("text-align").and_then(alignment) {
            next.align = Some(align);
        }
        if let Some(dir) = next.get("direction").or_else(|| attr("dir")) {
            next.rtl = dir.eq_ignore_ascii_case("rtl");
        }
        if let Some(ws) = next.get("white-space") {
            next.pre = matches!(ws.to_ascii_lowercase().as_str(), "pre" | "pre-wrap");
        }
        next.break_before = breaks(next.get("break-before")) || breaks(next.get("page-break-before"));
        next.break_after = breaks(next.get("break-after")) || breaks(next.get("page-break-after"));
        let tabular = matches!(tag, "table" | "thead" | "tbody" | "tfoot" | "tr" | "td" | "th");
        let root = matches!(tag, "html" | "body");
        let own_paint = next
            .own
            .values()
            .filter_map(|d| d.paint.map(|paint| (d.rank, paint)))
            .max_by_key(|(rank, _)| *rank)
            .map(|(_, p)| p)
            .or_else(|| (tabular || root).then(|| attr("bgcolor").and_then(parse_color).map(paint::Paint::Color)).flatten());
        next.computed_background = match own_paint {
            Some(paint::Paint::Color(rgb)) => Some(rgb),
            Some(paint::Paint::Parent) => parent.computed_background,
            Some(paint::Paint::Clear) | None => None,
        };
        char_style(&mut next.fmt, &next.own, page);
        if root && !page && (parent.root_paint_suppressed || next.computed_background.is_some()) {
            next.root_paint_suppressed = true;
            next.computed_background = None;
            next.fmt.color = None;
        }
        if inside_paragraph {
            if own_paint.is_some() {
                next.fmt.background = next.computed_background;
            } else {
                next.computed_background = next.fmt.background;
            }
            next.cell_backdrop = parent.cell_backdrop;
        } else if tabular {
            let behind = if parent.cell_boundary { parent.computed_background } else { parent.cell_backdrop.or(parent.shading) };
            next.cell_backdrop = next.computed_background.or(behind);
            next.cell_boundary = matches!(tag, "td" | "th");
            next.shading = None;
            next.fmt.background = None;
        } else {
            next.shading = next.computed_background.or(parent.shading);
            next.cell_backdrop = next.shading;
        }
        if next.code_block {
            next.fmt.code = false;
        }
        dimensions::paragraph(&mut next.spacing, &next.own, tag);
        next
    }
}

fn breaks(value: Option<&str>) -> bool {
    value.is_some_and(|v| v.eq_ignore_ascii_case("always") || v.eq_ignore_ascii_case("page"))
}

fn alignment(value: &str) -> Option<Align> {
    match value.trim().to_ascii_lowercase().as_str() {
        "start" | "left" => Some(Align::Left),
        "end" | "right" => Some(Align::Right),
        "center" => Some(Align::Center),
        "justify" => Some(Align::Justify),
        _ => None,
    }
}

fn family(fmt: &mut Fmt, value: &str, page: bool) {
    let decoded = paint::family_name(value);
    let face = decoded.as_str();
    match face.to_ascii_lowercase().as_str() {
        "serif" | "sans-serif" if !page => {}
        "serif" => fmt.font = kept_font(PAGE_FONT),
        "sans-serif" => fmt.font = kept_font("Arial"),
        "monospace" => {
            fmt.code = true;
            if page {
                fmt.font = kept_font("Courier New");
            }
        }
        "" => {}
        _ => fmt.font = kept_font(face),
    }
}

fn char_style(fmt: &mut Fmt, props: &Properties, page: bool) {
    for (key, decl) in props {
        let value = decl.value.as_ref();
        match key.as_ref() {
            "font-family" => family(fmt, value, page),
            "font-size" => {
                if let Some(n) = dimensions::font_size(value) {
                    fmt.size = Some(n);
                }
            }
            "font-weight" => match value.to_ascii_lowercase().as_str() {
                "bold" | "bolder" => fmt.bold = true,
                "normal" | "lighter" => fmt.bold = false,
                number => fmt.bold = number.parse::<u16>().is_ok_and(|n| n >= 600),
            },
            "font-style" => match value.to_ascii_lowercase().as_str() {
                "italic" | "oblique" => fmt.italic = true,
                "normal" => fmt.italic = false,
                _ => {}
            },
            "color" => {
                if let Some(rgb) = parse_color(value) {
                    fmt.color = Some(rgb);
                }
            }
            "text-decoration" | "text-decoration-line" => {
                let value = value.to_ascii_lowercase();
                if value == "none" {
                    fmt.underline = false;
                    fmt.strike = false;
                }
                for word in value.split_ascii_whitespace() {
                    match word {
                        "underline" => fmt.underline = true,
                        "line-through" => fmt.strike = true,
                        _ => {}
                    }
                }
            }
            "vertical-align" => match value.to_ascii_lowercase().as_str() {
                "super" => {
                    fmt.sup = true;
                    fmt.sub = false;
                }
                "sub" => {
                    fmt.sub = true;
                    fmt.sup = false;
                }
                "baseline" => {
                    fmt.sub = false;
                    fmt.sup = false;
                }
                _ => {}
            },
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_declaration_is_ranked_across_style_elements_and_attributes() {
        let mut css = Sheet::default();
        css.add("/* margin */ @charset 'utf-8'; @media print{p{color:yellow}} .x{margin:1pt;color:red !important}");
        css.add("p.x{margin-left:2pt;color:blue} .x.y{margin-top:3pt}");
        let style = css.compute(
            &Style::root(false),
            "p",
            |k| match k {
                "class" => Some("y x"),
                "style" => Some("margin-right:4pt;color:green"),
                _ => None,
            },
            false,
        );
        assert_eq!(style.fmt.color, Some(Rgb(255, 0, 0)));
        assert_eq!((style.spacing.before, style.spacing.left, style.spacing.right, style.spacing.after), (Some(3.), Some(2.), Some(4.), Some(1.)));
    }

    #[test]
    fn inheriting_shading_never_turns_a_block_into_a_highlight() {
        let sheet = Sheet::default();
        let section = sheet.compute(&Style::root(true), "section", |k| (k == "style").then_some("background-color:#214365"), true);
        let line = sheet.compute(&section, "p", |_| None, true);
        let inline = sheet.compute(&line, "span", |k| (k == "style").then_some("background:red"), true);
        let mut p = Para::default();
        line.apply(&mut p);
        assert_eq!(p.extra.as_ref().and_then(|e| e.shading), Some(Rgb(33, 67, 101)));
        assert_eq!(line.fmt.background, None);
        assert_eq!(inline.fmt.background, Some(Rgb(255, 0, 0)));
        assert!(line.spacing.before_auto && line.spacing.after_auto);
    }

    #[test]
    fn hyperlink_policy_preserves_safe_paths_and_web_targets() {
        let sheet = Sheet::default();
        let style = Style::root(false);
        for (input, kept) in [
            ("/docs", Some("/docs")),
            (" mailto:a@b ", Some("mailto:a@b")),
            ("#top", Some("#top")),
            ("jAvAsCrIpT:go()", None),
            ("data:text/html,foo", None),
            ("//untrusted", None),
        ] {
            assert_eq!(sheet.compute(&style, "a", |k| (k == "href").then_some(input), false).fmt.link.as_deref(), kept);
        }
    }

    #[test]
    fn lengths_reject_nonfinite_results_and_unknown_units() {
        for (value, expected) in
            [("2.5 IN", Some(180.)), ("-4px", Some(-3.)), ("25%", Some(3.)), ("2rem", Some(24.)), ("12q", None), ("1e38in", None), ("inf", None)]
        {
            assert_eq!(css_len_pt(value), expected);
        }
        assert_eq!(dimensions::html_font_size("--2147483648"), Some(36.));
        assert_eq!(dimensions::html_font_size("-2147483647"), Some(7.5));
    }

    #[test]
    fn selector_lists_share_declarations_and_inline_styles_stay_effective() {
        let mut sheet = Sheet::default();
        let css = format!("{}p{{{} color:red;}}", "p,".repeat(20_000), "irrelevant:1;".repeat(20_000));
        sheet.add(&css);
        let value = sheet.compute(&Style::root(false), "p", |key| (key == "style").then_some("color:blue"), false);
        assert_eq!(value.fmt.color, Some(Rgb(0, 0, 255)));
    }
    #[test]
    fn a_new_style_element_invalidates_previous_selector_matches() {
        let mut sheet = Sheet::default();
        sheet.add(&".sample{color:red}".repeat(12));
        let root = Style::root(false);
        let attrs = |name: &str| (name == "class").then_some("sample");
        for _ in 0..2 {
            assert_eq!(sheet.compute(&root, "p", attrs, false).fmt.color, Some(Rgb(255, 0, 0)));
        }
        sheet.add(".sample{color:blue}");
        assert_eq!(sheet.compute(&root, "p", attrs, false).fmt.color, Some(Rgb(0, 0, 255)));
    }
}
