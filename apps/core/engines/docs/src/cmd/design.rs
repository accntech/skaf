//! Apply formatting to the document's shared style sheet. Direct formatting
//! remains attached to runs and paragraphs when a design changes.
use super::sel_result;
use crate::{CmdError, CmdResult, CommandSpec, Session, p};
use document::{
    Align, Document, StyleKind, StyleSheet, THEME_COLORS,
    props::{Border, BorderStyle, Borders, CharProps, DEFAULT_FONT_SIZE, LineSpacing, ParaProps, Rgb, TextColor},
    styles,
};
use serde_json::Value;
use std::sync::Arc;

type Preset = (&'static str, &'static str, &'static str, [Rgb; 6]);

const fn inks(values: [u32; 6]) -> [Rgb; 6] {
    let mut palette = [Rgb::WHITE; 6];
    let mut slot = 0;
    while slot < 6 {
        let [_, red, green, blue] = values[slot].to_be_bytes();
        palette[slot] = Rgb(red, green, blue);
        slot += 1;
    }
    palette
}

// Theme names, typefaces and primary accents are part of saved command
// sequences. Supporting colors apply only on explicit theme selection.
pub const THEMES: &[Preset] = &[
    (
        "Skaf Docs",
        styles::HEADING_FONT,
        styles::BODY_FONT,
        [THEME_COLORS[4], THEME_COLORS[5], THEME_COLORS[6], THEME_COLORS[7], THEME_COLORS[8], THEME_COLORS[9]],
    ),
    ("Studio", "Georgia", "Georgia", inks([0x8c2f39, 0xb87921, 0x365a75, 0x507e72, 0x824f83, 0x454951])),
    ("Gallery", "Helvetica Neue", "Helvetica Neue", inks([0x222222, 0xd13b55, 0x3f7596, 0x192e50, 0x8fbcae, 0xe78f58])),
    ("Atelier", "Palatino", "Palatino", inks([0x6d597a, 0xa15378, 0xcb5062, 0xf2ae78, 0x274866, 0x78999a])),
    ("Darkroom", "Futura", "Avenir Next", inks([0x264653, 0x118d87, 0xf5c25c, 0xec8d52, 0xd45043, 0x624593])),
    ("Sketchbook", "Gill Sans", "Gill Sans", inks([0x588157, 0x284f46, 0x90ab68, 0xe4d6bb, 0x304854, 0xae6028])),
];

pub fn specs() -> Vec<CommandSpec> {
    const DESIGN: &str = "Design › Document Formatting";
    const PAGE: &str = "Design › Page Background";
    const NAME: &str = r#"{"name": string}"#;
    vec![
        CommandSpec::new("design.theme", "Apply document theme", DESIGN, |s, v| choose(s, v, true)).params(NAME),
        CommandSpec::new("design.themeFonts", "Theme typefaces", DESIGN, |s, v| {
            let heading = p::req_str(v, "heading")?;
            fonts(&mut s.doc, heading, p::str(v, "body").unwrap_or(heading));
            sel_result(s)
        })
        .params(r#"Name the "heading" font. To specify a separate font for paragraph text, also give "body"."#),
        CommandSpec::new("design.themeColors", "Theme palette", DESIGN, |s, v| choose(s, v, false)).params(NAME),
        CommandSpec::new("design.styleSet", "Choose style collection", DESIGN, apply_set)
            .params(r#"Set "name" to a style collection. Choices are basic, casual, centered, default, lines, minimalist, shaded and title."#),
        CommandSpec::new("design.paragraphSpacing", "Paragraph spacing preset", DESIGN, spacing)
            .params(r#"Choose a spacing preset for "value" from compact, default, double, none, open, relaxed and tight."#),
        CommandSpec::new("design.scaleFontSizes", "Scale Font Sizes", DESIGN, resize)
            .params(r#"{"delta": points | "percent": number} Choose one nonzero adjustment."#),
        CommandSpec::new("design.watermark", "Set page watermark", PAGE, mark)
            .params(r#"{"text"?: string, "diagonal"?: bool, "color"?: string, "remove"?: bool}"#),
        CommandSpec::new("design.pageColor", "Choose page color", PAGE, |s, v| {
            let settings = &mut s.doc.settings;
            settings.page_picture = None;
            settings.page_color = color(v);
            sel_result(s)
        })
        .params(r#"{"color"?: "RRGGBB"}"#),
        CommandSpec::new("design.pageBorders", "Set page border", PAGE, borders).params(
            r#"{"applyTo"?: "section|document", "clearOthers"?: bool, "sides"?: object, "kind"?: "none|box", "style"?: string, "width"?: number, "color"?: string}"#,
        ),
        CommandSpec::new("design.setDefault", "Use as document defaults", DESIGN, super::defaults::design_default)
            .params(r#"{"scope"?: "document|new"}"#)
            .pure(),
        CommandSpec::new("design.themes", "Theme List", DESIGN, |_, _| Ok(Value::Array(THEMES.iter().map(|theme| Value::from(theme.0)).collect())))
            .pure(),
    ]
}

fn fonts(doc: &mut Document, heading: &str, body: &str) {
    let settings = &mut doc.settings;
    let distinct = settings.major_font != settings.minor_font;
    let sheet = Arc::make_mut(&mut doc.styles);
    for style in &mut sheet.styles {
        let Some(current) = &mut style.chr.font else { continue };
        if style.id == "Title" || style.id.starts_with("Heading") || (distinct && *current == settings.major_font) {
            heading.clone_into(current)
        } else if current != heading {
            body.clone_into(current)
        }
    }
    body.clone_into(&mut settings.minor_font);
    heading.clone_into(&mut settings.major_font);
    sheet.default_chr.font = Some(body.to_owned());
}

fn accent(doc: &mut Document, ink: Rgb) {
    if let Some(first) = doc.settings.theme_colors.get_mut(4) {
        *first = ink
    }
    for style in &mut Arc::make_mut(&mut doc.styles).styles {
        match style.id.as_str() {
            "Heading1" | "Heading2" | "Heading3" | "Heading4" | "Heading5" | "IntenseEmphasis" | "IntenseReference" | "IntenseQuote" => {}
            name if name.starts_with("Heading") && name.len() == 8 && name.as_bytes()[7] <= b'5' => {}
            _ => continue,
        }
        style.chr.color = Some(TextColor::explicit(ink));
        if let Some(frame) = &mut style.para.borders {
            let [top, _, bottom, _] = &mut frame.outer;
            for side in bottom.iter_mut().chain(top) {
                side.color = Some(ink)
            }
        }
    }
}

fn choose(s: &mut Session, args: &Value, full: bool) -> CmdResult {
    let name = p::req_str(args, "name")?;
    // Older recorded macros use the former built-in identifier.
    let id = if name.eq_ignore_ascii_case("Craft") { THEMES[0].0 } else { name };
    let &(label, major, minor, palette) =
        THEMES.iter().find(|theme| theme.0.eq_ignore_ascii_case(id)).ok_or_else(|| CmdError::Params(format!("Unknown theme {name:?}")))?;
    let doc = &mut s.doc;
    if full {
        fonts(doc, major, minor);
        label.clone_into(&mut doc.settings.theme_name);
        for (slot, paint) in doc.settings.theme_colors.iter_mut().skip(4).zip(palette) {
            *slot = paint
        }
    }
    accent(doc, palette[0]);
    sel_result(s)
}

fn apply_set(s: &mut Session, args: &Value) -> CmdResult {
    let variant = p::req_str(args, "name")?;
    let doc = &mut s.doc;
    let settings = &doc.settings;
    let ink = settings.theme_colors.get(4).copied().unwrap_or(styles::HEADING_BLUE);
    let major = settings.major_font.to_owned();
    let minor = settings.minor_font.to_owned();
    let target = Arc::make_mut(&mut doc.styles);
    for mut template in StyleSheet::builtin().styles {
        let title = template.id == "Title";
        let first = template.id == "Heading1";
        if title || template.id.starts_with("Heading") {
            let text = &mut template.chr;
            let para = &mut template.para;
            match variant {
                "lines" if title || first => {
                    let rule = Border { style: BorderStyle::Single, color: Some(ink), metrics: From::from((0.75, 1.)) };
                    para.borders = Some(Borders { outer: [None, None, Some(rule), None], ..Default::default() });
                }
                "title" if title => text.size = Some(36.),
                "basic" => {
                    text.bold_cs = Some(true);
                    text.bold = text.bold_cs;
                    text.color = Some(TextColor::explicit(Rgb(38, 38, 38)));
                }
                "centered" => para.align = Some(Align::Center),
                "shaded" if first => {
                    text.color = Some(TextColor::explicit(Rgb::WHITE));
                    para.shading = Some(ink)
                }
                "minimalist" => {
                    text.color = Some(TextColor::explicit(Rgb(64, 64, 64)));
                    text.spacing = Some(1.);
                    text.caps = Some(true)
                }
                "casual" => {
                    text.italic_cs = Some(true);
                    text.italic = text.italic_cs;
                }
                _ => {}
            }
        }
        if let Some(existing) = target.get_mut(&template.id) {
            (template.locked, template.builtin, template.default) = (existing.locked, existing.builtin, existing.default);
            *existing = template;
        } else {
            target.styles.push(template)
        }
    }
    fonts(doc, &major, &minor);
    accent(doc, ink);
    sel_result(s)
}

fn spacing(s: &mut Session, args: &Value) -> CmdResult {
    let (gap, multiple) = match p::req_str(args, "value")? {
        "double" => (8., 2.),
        "relaxed" => (6., 1.5),
        "open" => (10., 1.15),
        "tight" => (6., 1.15),
        "compact" => (4., 1.),
        "none" => (0., 1.),
        _ => (8., 1.15),
    };
    let set = |para: &mut ParaProps| {
        para.line_spacing = Some(LineSpacing::Multiple(multiple));
        (para.space_before_lines, para.space_after_lines) = (None, None);
        (para.space_before, para.space_after) = (Some(0.), Some(gap));
    };
    let sheet = Arc::make_mut(&mut s.doc.styles);
    set(&mut sheet.default_para);
    let mut targets = Vec::new();
    for (i, entry) in sheet.styles.iter_mut().enumerate() {
        if entry.builtin && entry.kind == StyleKind::Paragraph {
            set(&mut entry.para);
            targets.push(i)
        }
    }
    // Resolve against one consistent sheet before cancelling inherited line
    // units. This protects custom ancestors and avoids order-dependent results.
    let cancel = |n: Option<f32>| n.filter(|v| v.is_finite() && *v > 0.).map(|_| 0.);
    let inherited: Vec<_> = targets
        .iter()
        .map(|&i| {
            let effective = sheet.para_style_props(&sheet.styles[i].id).0;
            (cancel(effective.space_before_lines), cancel(effective.space_after_lines))
        })
        .collect();
    for (i, overrides) in targets.into_iter().zip(inherited) {
        let para = &mut sheet.styles[i].para;
        (para.space_before_lines, para.space_after_lines) = overrides;
    }
    sel_result(s)
}

fn resize(s: &mut Session, args: &Value) -> CmdResult {
    let (scale, add) = match (args.get("delta"), args.get("percent")) {
        (Some(_), None) => p::f32(args, "delta").filter(|x| x.abs() <= 1638. && *x != 0.).map(|x| (1., x)),
        (None, Some(_)) => p::f32(args, "percent").filter(|x| (-99.0..=1000.).contains(x) && *x != 0.).map(|x| (1. + x / 100., 0.)),
        _ => None,
    }
    .ok_or_else(|| CmdError::Params("Supply one nonzero delta (±1638 points) or percent (−99 to 1000).".into()))?;
    let adjust = |n: f32| ((n * scale + add).clamp(1., 1638.) * 2.).round() * 0.5;
    let update = |text: &mut CharProps| {
        for size in [&mut text.size, &mut text.size_cs].into_iter().flatten() {
            *size = adjust(*size)
        }
    };
    let sheet = Arc::make_mut(&mut s.doc.styles);
    sheet.default_chr.size.get_or_insert(DEFAULT_FONT_SIZE);
    update(&mut sheet.default_chr);
    for entry in &mut sheet.styles {
        update(&mut entry.chr);
        if let Some(table) = &mut entry.table {
            for area in table.regions.values_mut() {
                update(&mut area.chr)
            }
            for part in [
                &mut table.band_chr,
                &mut table.col_band_chr,
                &mut table.header_chr,
                &mut table.total_chr,
                &mut table.first_col_chr,
                &mut table.last_col_chr,
            ] {
                update(part)
            }
        }
    }
    sel_result(s)
}

fn color(args: &Value) -> Option<Rgb> {
    p::str(args, "color").and_then(Rgb::parse)
}

fn mark(s: &mut Session, args: &Value) -> CmdResult {
    let slot = &mut s.doc.settings.watermark;
    if p::bool(args, "remove") == Some(true) {
        *slot = None
    } else {
        let watermark = slot.get_or_insert_default();
        if let Some(text) = p::str(args, "text") {
            watermark.typography.text.clear();
            watermark.typography.text.extend(text.chars().take(200));
        }
        watermark.placement.diagonal = p::bool(args, "diagonal").unwrap_or(watermark.placement.diagonal);
        watermark.ink.color = color(args).unwrap_or(watermark.ink.color);
    }
    sel_result(s)
}

fn borders(s: &mut Session, args: &Value) -> CmdResult {
    let frame = if let Some(sides) = args.get("sides") {
        let edges = super::para::border_sides(sides, 24., 24.)?;
        edges.any_visible().then_some(edges)
    } else if p::str(args, "kind") == Some("none") {
        None
    } else {
        Some(Borders::box_(Border {
            style: p::str(args, "style").map_or(BorderStyle::Single, BorderStyle::from_ooxml),
            color: color(args),
            metrics: From::from((p::f32(args, "width").unwrap_or(1.).clamp(0.25, 6.), 24.)),
        }))
    };
    let clear_others = p::bool(args, "clearOthers") == Some(true);
    let clear_section = |section: &mut document::SectionProps| {
        section.page_borders = None;
        for effect in &mut section.page_border_settings.effects {
            effect.art = None;
        }
    };
    match p::str(args, "applyTo") {
        Some("document") => {
            let ends: Vec<_> = s.doc.sections().into_iter().map(|(index, _)| index).collect();
            for index in ends {
                let section = s.doc.section_mut(index);
                if frame.is_some() {
                    section.page_borders = frame;
                } else {
                    clear_section(section);
                }
            }
        }
        Some("section") | None => {
            let focus = super::page::section_end_of_focus(s);
            if clear_others {
                let ends: Vec<_> = s.doc.sections().into_iter().map(|(index, _)| index).collect();
                for index in ends {
                    let section = s.doc.section_mut(index);
                    if index == focus && frame.is_some() {
                        section.page_borders = frame;
                    } else {
                        clear_section(section);
                    }
                }
            } else {
                let section = s.doc.section_mut(focus);
                if frame.is_some() {
                    section.page_borders = frame;
                } else {
                    clear_section(section);
                }
            }
        }
        Some(target) => return Err(CmdError::Params(format!("Unknown page border scope {target:?}"))),
    }
    sel_result(s)
}

#[cfg(test)]
mod tests {
    use super::*;
    use document::Style;
    use serde_json::json;

    #[test]
    fn inherited_spacing_is_cancelled_without_changing_ancestors() {
        let mut s = Session::new(Document::new());
        let sheet = Arc::make_mut(&mut s.doc.styles);
        sheet.default_para.space_before_lines = Some(2.);
        sheet.get_mut("Normal").unwrap().para.space_after_lines = Some(1.5);
        for (key, child, after) in [("Both", "Heading1", Some(0.5)), ("Before", "Subtitle", None)] {
            sheet.styles.push(Style {
                id: key.into(),
                name: key.into(),
                kind: StyleKind::Paragraph,
                builtin: false,
                para: ParaProps { space_before_lines: Some(1.), space_after_lines: after, space_after: Some(24.), ..Default::default() },
                ..Default::default()
            });
            sheet.get_mut(child).unwrap().based_on = Some(key.into());
        }
        sheet.get_mut("Heading2").unwrap().based_on = Some("Heading1".into());
        let resolve = |s: &Session, id: &str| {
            let p = s.doc.styles.resolve_para(&ParaProps { style: Some(id.into()), ..Default::default() });
            (p.space_before, p.space_after)
        };
        for name in ["Heading1", "Heading2", "Both"] {
            assert_eq!(resolve(&s, name), (12., 6.))
        }
        for (key, gap, lines) in [("open", 10., 1.15), ("none", 0., 1.), ("double", 8., 2.), ("double", 8., 2.)] {
            s.run("design.paragraphSpacing", &json!({"value":key})).unwrap();
            let sheet = &s.doc.styles;
            let props = |id: &str| &sheet.get(id).unwrap().para;
            for name in ["Normal", "Heading1", "Heading2", "Subtitle"] {
                assert_eq!(resolve(&s, name), (0., gap));
                assert_eq!(props(name).line_spacing, Some(LineSpacing::Multiple(lines)));
                assert_eq!((props(name).space_before, props(name).space_after), (Some(0.), Some(gap)));
            }
            for (para, before, after) in [
                (&sheet.default_para, None, None),
                (props("Normal"), None, None),
                (props("Heading1"), Some(0.), Some(0.)),
                (props("Subtitle"), Some(0.), None),
                (props("Both"), Some(1.), Some(0.5)),
            ] {
                assert_eq!((para.space_before_lines, para.space_after_lines), (before, after));
            }
            assert_eq!(props("Both").space_after, Some(24.));
            assert_eq!(resolve(&s, "Both"), (12., 6.));
        }
    }

    #[test]
    fn legacy_macro_selects_the_local_theme_and_preserves_links() {
        let mut s = Session::new(Document::new());
        assert_eq!(s.doc.settings.theme_name, "Skaf Docs");
        for name in ["Darkroom", "Craft", "Skaf Docs"] {
            s.run("design.theme", &json!({"name":name})).unwrap();
            assert_eq!(&s.doc.settings.theme_colors[10..], &THEME_COLORS[10..]);
        }
        assert_eq!(s.doc.settings.theme_name, THEMES[0].0);
        assert_eq!(s.doc.settings.theme_colors, THEME_COLORS);
    }
}
