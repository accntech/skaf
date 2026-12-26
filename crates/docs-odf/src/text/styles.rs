use super::{attr_pt, percentage, points};
use skaf_docs_flow::{Fmt, Kind, Label, kept_font, parse_color};
use skaf_docs_reader_model::{
    Align, CharProps, ParaProps, SectionProps, Style, StyleKind, StyleSheet, TextColor,
    props::{Border, BorderStyle, Borders, LineSpacing, TabAlign, TabLeader, TabStop, Underline, VertAlign},
    section::NumFormat,
};
use skaf_docs_xml::El;
use std::collections::HashMap;

#[derive(Clone, Default)]
pub(super) struct Record {
    pub parent: Option<String>,
    pub character: CharProps,
    pub paragraph: ParaProps,
    pub kind: Option<Kind>,
    pub break_after: bool,
    pub master: Option<String>,
    pub page_restart: Option<u32>,
    pub display: Option<String>,
    pub automatic: bool,
    pub family: StyleKind,
}

#[derive(Clone, Copy, Default)]
pub(super) struct ItemStyle {
    pub ordered: bool,
    pub start: u32,
    pub label: Option<Label>,
}

#[derive(Default)]
pub(super) struct StyleBook<'a> {
    pub defaults: CharProps,
    pub para_defaults: ParaProps,
    pub records: HashMap<String, Record>,
    pub lists: HashMap<String, [Option<ItemStyle>; 9]>,
    pub outline: Option<[Option<ItemStyle>; 9]>,
    pub page_layouts: HashMap<&'a str, &'a El>,
    pub layouts: HashMap<&'a str, &'a El>,
    pub masters: Vec<&'a El>,
    pub columns: HashMap<String, skaf_docs_reader_model::section::Columns>,
    fonts: HashMap<&'a str, &'a str>,
}

impl<'a> StyleBook<'a> {
    pub fn read(roots: impl IntoIterator<Item = &'a El>) -> Self {
        let roots: Vec<_> = roots.into_iter().collect();
        let mut book = Self::default();
        for root in &roots {
            if let Some(faces) = root.child("office:font-face-decls") {
                for font in faces.children("style:font-face") {
                    if let Some(name) = font.attr("style:name")
                        && let Some(family) = font.attr("svg:font-family")
                    {
                        book.fonts.insert(name, family.trim_matches([' ', '\'', '"']));
                    }
                }
            }
        }
        for root in roots {
            for section in root.elements() {
                let automatic = section.is("office:automatic-styles");
                match section.name.as_str() {
                    "office:automatic-styles" | "office:styles" => {
                        for style in section.elements() {
                            match style.name.as_str() {
                                "style:default-style" if style.attr("style:family") == Some("paragraph") => {
                                    book.defaults.overlay(&character(style.child("style:text-properties"), &book.fonts));
                                    book.para_defaults.overlay(&paragraph(style.child("style:paragraph-properties")).0);
                                }
                                "style:style" => {
                                    let Some(name) =
                                        style.attr("style:name").filter(|name| !name.is_empty() && name.len() <= skaf_docs_flow::MAX_FONT_NAME)
                                    else {
                                        continue;
                                    };
                                    if style.attr("style:family") == Some("section") {
                                        if let Some(col) = style.child("style:section-properties").and_then(|section| section.child("style:columns"))
                                        {
                                            let count = col.attr_u32("fo:column-count").unwrap_or(1).clamp(1, 45);
                                            let space = attr_pt(col, "fo:column-gap").unwrap_or(36.).max(0.);
                                            let separator = col.child("style:column-sep").is_some();
                                            book.columns.insert(
                                                name.into(),
                                                skaf_docs_reader_model::section::Columns { count, space, separator, ..Default::default() },
                                            );
                                        }
                                        continue;
                                    }
                                    if let Some(family) = style.attr("style:family")
                                        && matches!(family, "table" | "table-row" | "table-column" | "table-cell" | "graphic")
                                    {
                                        let name = style.attr("style:name").unwrap_or("");
                                        let property = format!("style:{family}-properties");
                                        if let Some(property) = style.child(property.as_str()) {
                                            book.layouts.insert(name, property);
                                        }
                                        continue;
                                    }
                                    let family = match style.attr("style:family") {
                                        Some("paragraph") => StyleKind::Paragraph,
                                        Some("text") => StyleKind::Character,
                                        _ => continue,
                                    };
                                    let (paragraph, break_after) = paragraph(style.child("style:paragraph-properties"));
                                    let display = style.attr("style:display-name");
                                    let record = Record {
                                        parent: style.attr("style:parent-style-name").map(str::to_owned),
                                        character: character(style.child("style:text-properties"), &book.fonts),
                                        paragraph,
                                        kind: style_kind(display.unwrap_or(name)),
                                        break_after,
                                        master: style.attr("style:master-page-name").map(str::to_owned),
                                        page_restart: style.child("style:paragraph-properties").and_then(|p| p.attr_u32("style:page-number")),
                                        display: display.map(str::to_owned),
                                        automatic,
                                        family,
                                    };
                                    book.records.insert(name.into(), record);
                                }
                                "text:outline-style" => book.outline = Some(list(style)),
                                "text:list-style" => {
                                    if let Some(name) = style.attr("style:name") {
                                        book.lists.insert(name.into(), list(style));
                                    }
                                }
                                "style:page-layout" => {
                                    if let Some(name) = style.attr("style:name") {
                                        book.page_layouts.insert(name, style);
                                    }
                                }
                                _ => {}
                            }
                        }
                    }
                    "office:master-styles" => book.masters.extend(section.children("style:master-page")),
                    _ => {}
                }
            }
        }
        book
    }

    pub fn resolve(&self, name: Option<&str>) -> Record {
        let mut parents: Vec<&Record> = Vec::new();
        let mut cursor = name;
        for _ in 0..32 {
            let Some(record) = cursor.and_then(|name| self.records.get(name)) else { break };
            if parents.iter().any(|old| std::ptr::eq(*old, record)) {
                break;
            }
            parents.push(record);
            cursor = record.parent.as_deref();
        }
        let mut style = Record::default();
        for record in parents.into_iter().rev() {
            style.character.overlay(&record.character);
            style.paragraph.overlay(&record.paragraph);
            style.kind = record.kind.or(style.kind);
            style.break_after |= record.break_after;
            style.page_restart = record.page_restart.or(style.page_restart);
            if record.master.is_some() {
                style.master.clone_from(&record.master);
            }
        }
        if let Some(record) = name.and_then(|name| self.records.get(name)) {
            style.automatic = record.automatic;
            style.family = record.family;
            style.display.clone_from(&record.display);
        }
        style.kind = style.kind.or_else(|| name.and_then(style_kind));
        style
    }

    pub fn layout(&self, source: &El, key: &str) -> Option<&'a El> {
        self.layouts.get(source.attr(key)?).copied()
    }

    pub fn list_style(&self, name: &str, level: u8) -> ItemStyle {
        self.lists.get(name).and_then(|list| list[usize::from(level.min(8))].or(list[0])).unwrap_or(ItemStyle { start: 1, ..ItemStyle::default() })
    }

    pub fn section(&self, name: Option<&str>, fallback: &SectionProps) -> (SectionProps, Option<&'a El>) {
        let master = name
            .and_then(|name| self.masters.iter().rev().find(|m| m.attr("style:name") == Some(name)).copied())
            .or_else(|| self.masters.first().copied());
        let layout = master
            .and_then(|m| self.page_layouts.get(m.attr("style:page-layout-name")?).copied())
            .or_else(|| self.page_layouts.values().next().copied());
        let mut section = fallback.clone();
        if let Some(layout) = layout {
            if let Some(properties) = layout.child("style:page-layout-properties") {
                section.page_w = attr_pt(properties, "fo:page-width").filter(|n| *n > 0.).unwrap_or(section.page_w);
                section.page_h = attr_pt(properties, "fo:page-height").filter(|n| *n > 0.).unwrap_or(section.page_h);
                section.landscape = properties.attr("style:print-orientation") == Some("landscape");
                if let Some(columns) = properties.child("style:columns") {
                    section.columns.count = columns.attr_u32("fo:column-count").unwrap_or(1).clamp(1, 45);
                    section.columns.space = attr_pt(columns, "fo:column-gap").unwrap_or(36.).max(0.);
                    section.columns.separator = columns.child("style:column-sep").is_some();
                }

                let margin = |key, fallback| attr_pt(properties, key).or_else(|| attr_pt(properties, "fo:margin")).unwrap_or(fallback);
                section.margin_top = margin("fo:margin-top", section.margin_top);
                section.margin_bottom = margin("fo:margin-bottom", section.margin_bottom);
                section.margin_left = margin("fo:margin-left", section.margin_left);
                section.margin_right = margin("fo:margin-right", section.margin_right);
            }
            let header = layout.child("style:header-style").and_then(|el| el.child("style:header-footer-properties"));
            let footer = layout.child("style:footer-style").and_then(|el| el.child("style:header-footer-properties"));
            if let Some(header) = header {
                section.header = section.margin_top;
                let gap = attr_pt(header, "fo:margin-bottom").unwrap_or_default();
                section.header_gap = gap;
                section.margin_top += gap + attr_pt(header, "fo:min-height").or_else(|| attr_pt(header, "svg:height")).unwrap_or_default();
            }
            if let Some(footer) = footer {
                section.footer = section.margin_bottom;
                let gap = attr_pt(footer, "fo:margin-top").unwrap_or_default();
                section.footer_gap = gap;
                section.margin_bottom += gap + attr_pt(footer, "fo:min-height").or_else(|| attr_pt(footer, "svg:height")).unwrap_or_default();
            }
        }
        (section, master)
    }

    pub fn install(&self, sheet: &mut StyleSheet) {
        sheet.default_chr.overlay(&self.defaults);
        sheet.default_para.overlay(&self.para_defaults);
        let mut names: Vec<_> = self.records.keys().collect();
        names.sort_unstable();
        for name in names {
            let record = &self.records[name];
            if record.automatic || style_kind(name).is_some() {
                continue;
            }
            sheet.upsert(Style {
                id: toc_name(record.display.as_deref().unwrap_or(name)).unwrap_or_else(|| name.clone()),
                name: record.display.clone().unwrap_or_else(|| name.clone()),
                kind: record.family,
                based_on: record.parent.clone(),
                chr: record.character.clone(),
                para: record.paragraph.clone(),
                ..Style::default()
            });
        }
    }
}

pub(super) fn style_kind(name: &str) -> Option<Kind> {
    let lower: String = name.chars().filter(|ch| !matches!(ch, ' ' | '-' | '_')).map(|ch| ch.to_ascii_lowercase()).collect();
    if let Some(level) = lower.strip_prefix("heading").and_then(|level| level.parse::<u8>().ok()) {
        return Some(Kind::Heading(level.clamp(1, 6)));
    }
    Some(match lower.as_str() {
        "sourcecode" | "code" | "codeblock" | "preformattedtext" => Kind::Code,
        "quotation" | "quotations" | "quote" => Kind::Quote,
        "horizontalline" | "rule" => Kind::Rule,
        "title" => Kind::Title,
        _ => return None,
    })
}

fn character(el: Option<&El>, fonts: &HashMap<&str, &str>) -> CharProps {
    let Some(el) = el else {
        return CharProps::default();
    };
    let family = |fo, style| {
        el.attr(fo)
            .or_else(|| el.attr(style).map(|name| fonts.get(name).copied().unwrap_or(name)))
            .and_then(|font| font.split(',').next())
            .map(|font| font.trim_matches([' ', '"', '\'']))
            .filter(|font| !font.is_empty())
            .and_then(kept_font)
            .map(|font| font.to_string())
    };
    let weight = |key| el.attr(key).map(|value| value == "bold" || value.parse::<u16>().is_ok_and(|value| value >= 600));
    let italic = |key| el.attr(key).map(|value| matches!(value, "italic" | "oblique"));
    let flag = |key| el.attr(key).map(|value| value != "none");
    let vert_align = el.attr("style:text-position").and_then(|v| v.split_ascii_whitespace().next()).map(|v| match v {
        "super" => VertAlign::Superscript,
        "sub" => VertAlign::Subscript,
        percent if percentage(percent).is_some_and(|n| n > 0.) => VertAlign::Superscript,
        percent if percentage(percent).is_some_and(|n| n < 0.) => VertAlign::Subscript,
        _ => VertAlign::Baseline,
    });
    CharProps {
        font: family("fo:font-family", "style:font-name"),
        font_cs: family("style:font-family-complex", "style:font-name-complex"),
        font_ea: family("style:font-family-asian", "style:font-name-asian"),
        size: attr_pt(el, "fo:font-size"),
        size_cs: attr_pt(el, "style:font-size-complex"),
        bold: weight("fo:font-weight"),
        bold_cs: weight("style:font-weight-complex"),
        italic: italic("fo:font-style"),
        italic_cs: italic("style:font-style-complex"),
        strike: flag("style:text-line-through-style"),
        double_strike: el.attr("style:text-line-through-type").map(|value| value == "double"),
        underline: flag("style:text-underline-style").map(|on| {
            if !on {
                Underline::None
            } else if el.attr("style:text-underline-type") == Some("double") {
                Underline::Double
            } else {
                Underline::Single
            }
        }),
        underline_color: el.attr("style:text-underline-color").and_then(parse_color),
        color: el.attr("fo:color").and_then(parse_color).map(TextColor::explicit),
        shading: el.attr("fo:background-color").and_then(parse_color),
        hidden: el.attr("text:display").map(|value| value == "none"),
        caps: el.attr("fo:text-transform").map(|value| value == "uppercase"),
        small_caps: el.attr("fo:font-variant").map(|value| value == "small-caps"),
        scale: el.attr("style:text-scale").and_then(percentage),
        spacing: attr_pt(el, "fo:letter-spacing"),
        kern: el.attr("style:letter-kerning").map(|value| if value == "true" { 1. } else { 0. }),
        lang: el.attr("fo:language").filter(|lang| *lang != "none").map(|lang| {
            el.attr("fo:country").filter(|country| *country != "none").map_or_else(|| lang.to_owned(), |country| format!("{lang}-{country}"))
        }),
        vert_align,
        ..CharProps::default()
    }
}

pub(super) fn border(raw: &str) -> Option<Border> {
    if matches!(raw, "none" | "hidden") {
        return Some(Border { style: BorderStyle::None, color: None, metrics: From::from((0., 0.)) });
    }
    let mut parts = raw.split_ascii_whitespace();
    let width = points(parts.next()?)?;
    let style = match parts.next()? {
        "double" => BorderStyle::Double,
        "dashed" => BorderStyle::Dashed,
        "dotted" => BorderStyle::Dotted,
        _ => BorderStyle::Single,
    };
    let color = parts.next().and_then(parse_color);
    Some(Border { style, color, metrics: From::from((width, 0.)) })
}

pub(super) fn borders(el: &El) -> Option<Borders> {
    let generic = el.attr("fo:border").and_then(border);
    let on = |key| el.attr(key).and_then(border).or(generic);
    let out = {
        let mut edges = Borders::default();
        edges.outer[0] = on("fo:border-top");
        edges.outer[2] = on("fo:border-bottom");
        edges.outer[3] = on("fo:border-left");
        edges.outer[1] = on("fo:border-right");
        edges
    };
    (out.outer[0].is_some() || out.outer[2].is_some() || out.outer[3].is_some() || out.outer[1].is_some()).then_some(out)
}

fn paragraph(el: Option<&El>) -> (ParaProps, bool) {
    let Some(el) = el else {
        return (ParaProps::default(), false);
    };
    let margin = |key| attr_pt(el, key).or_else(|| attr_pt(el, "fo:margin"));
    let align = match el.attr("fo:text-align") {
        Some("center") => Some(Align::Center),
        Some("end" | "right") => Some(Align::Right),
        Some("justify") => Some(Align::Justify),
        Some("start" | "left") => Some(Align::Left),
        _ => None,
    };
    let line_spacing = attr_pt(el, "style:line-height-at-least").map(LineSpacing::minimum).or_else(|| {
        let value = el.attr("fo:line-height")?;
        percentage(value).map(|p| LineSpacing::Multiple(p / 100.)).or_else(|| points(value).map(LineSpacing::fixed))
    });
    let tabs = el.child("style:tab-stops").map(|stops| {
        stops
            .children("style:tab-stop")
            .filter_map(|stop| {
                let align = match stop.attr("style:type") {
                    Some("center") => TabAlign::Center,
                    Some("right") => TabAlign::Right,
                    Some("char") => TabAlign::Decimal,
                    _ => TabAlign::Left,
                };
                let leader = match stop.attr("style:leader-text") {
                    Some(".") => TabLeader::Dot,
                    Some("-") => TabLeader::Hyphen,
                    Some("_") => TabLeader::Underscore,
                    _ => TabLeader::None,
                };
                Some(TabStop { pos: attr_pt(stop, "style:position")?, appearance: From::from((align, leader)) })
            })
            .take(64)
            .collect()
    });
    let props = ParaProps {
        align,
        space_before: margin("fo:margin-top"),
        space_after: margin("fo:margin-bottom"),
        indent_left: margin("fo:margin-left"),
        indent_right: margin("fo:margin-right"),
        indent_first: attr_pt(el, "fo:text-indent"),
        line_spacing,
        tabs,
        borders: borders(el),
        shading: el.attr("fo:background-color").and_then(parse_color),
        page_break_before: el.attr("fo:break-before").map(|value| value == "page"),
        keep_next: el.attr("fo:keep-with-next").map(|value| value == "always"),
        keep_lines: el.attr("fo:keep-together").map(|value| value == "always"),
        bidi: el.attr("style:writing-mode").map(|value| value.starts_with("rl")),
        widow_control: el.attr("fo:widows").or_else(|| el.attr("fo:orphans")).and_then(|value| value.parse::<u32>().ok()).map(|n| n > 0),
        ..ParaProps::default()
    };
    (props, el.attr("fo:break-after") == Some("page"))
}

fn list(el: &El) -> [Option<ItemStyle>; 9] {
    let mut levels = [None; 9];
    for child in el.elements() {
        let number = child.attr_u32("text:level").unwrap_or(1).clamp(1, 9);
        let ordered = matches!(child.local(), "list-level-style-number" | "outline-level-style");
        let label = if ordered {
            let num = match child.attr("style:num-format") {
                Some("a") => NumFormat::LowerLetter,
                Some("A") => NumFormat::UpperLetter,
                Some("i") => NumFormat::LowerRoman,
                Some("I") => NumFormat::UpperRoman,
                _ => NumFormat::Decimal,
            };
            Some(Label {
                format: num,
                prefix: skaf_docs_flow::Affix::new(child.attr("style:num-prefix").unwrap_or_default()),
                suffix: skaf_docs_flow::Affix::new(child.attr("style:num-suffix").unwrap_or_default()),
                shown: child.attr_u32("text:display-levels").unwrap_or(1).clamp(1, 9) as u8,
                indent: None,
                hanging: None,
                align: None,
            })
        } else {
            Some(Label::bulleted(child.attr("text:bullet-char").and_then(|s| s.chars().next())))
        };
        levels[number as usize - 1] = Some(ItemStyle { ordered, start: child.attr_u32("text:start-value").unwrap_or(1), label });
    }
    levels
}

pub(super) fn as_format(properties: &CharProps) -> Fmt {
    let mut fmt = Fmt {
        font: properties.font.as_deref().map(std::sync::Arc::from),
        bold: properties.bold == Some(true),
        italic: properties.italic == Some(true),
        underline: properties.underline.is_some_and(|value| value != Underline::None),
        strike: properties.strike == Some(true) || properties.double_strike == Some(true),
        size: properties.size,
        color: match properties.color {
            Some(TextColor(Some(color))) => Some(color),
            _ => None,
        },
        background: properties.shading,
        sup: properties.vert_align == Some(VertAlign::Superscript),
        sub: properties.vert_align == Some(VertAlign::Subscript),
        ..Fmt::default()
    };
    if !properties.is_empty() {
        fmt.extra = Some(Box::new(properties.clone()));
    }
    fmt
}

pub(super) fn toc_name(raw: &str) -> Option<String> {
    let plain = raw.replace("_20_", " ").to_ascii_lowercase();
    let id = plain.strip_prefix("contents ").or_else(|| plain.strip_prefix("toc"))?;
    if id.trim() == "heading" {
        return Some("TOCHeading".into());
    }
    let level = id.trim().parse::<u8>().ok()?.clamp(1, 9);
    Some(format!("TOC{level}"))
}

impl StyleBook<'_> {
    pub(super) fn install_outline(&self, doc: &mut skaf_docs_reader_model::Document) {
        use skaf_docs_reader_model::numbering::{Level, ListKind, levels_for};
        let Some(outline) = self.outline else {
            return;
        };
        let levels: Vec<Level> = levels_for(ListKind::Numbered)
            .into_iter()
            .enumerate()
            .map(|(index, mut original)| {
                if let Some(item) = outline[index]
                    && let Some(label) = item.label
                {
                    original.format = label.format;
                    original.text = label.text(index as u8);
                    original.start = item.start;
                    if let Some((indent, hanging)) = label.position() {
                        original.indent = indent;
                        original.hanging = hanging;
                    }
                }
                original
            })
            .collect();
        if let Ok(num) = std::sync::Arc::make_mut(&mut doc.numbering).try_add_levels(Some("Outline".into()), levels) {
            let sheet = std::sync::Arc::make_mut(&mut doc.styles);
            for (level, item) in outline.into_iter().enumerate() {
                if item.is_some()
                    && let Some(style) = sheet.get_mut(&format!("Heading{}", level + 1))
                {
                    style.para.numbering = Some(skaf_docs_reader_model::props::NumRef::new(num, level as u8));
                }
            }
        }
    }
}
