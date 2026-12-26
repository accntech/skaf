//! Translate Word's page-centred VML text into the editor's document-wide mark.
use skaf_docs_model::{Document, Rgb, Watermark};
use skaf_docs_xml::{El, Writer};

fn property<'a>(style: &'a str, key: &str) -> Option<&'a str> {
    style.split(';').filter_map(|pair| pair.split_once(':')).find(|(name, _)| name.trim().eq_ignore_ascii_case(key)).map(|(_, value)| value.trim())
}

fn family(style: &str) -> Option<String> {
    // Quotes may enclose semicolons and colons. Decode only complete CSS escapes.
    let mut start = style;
    loop {
        let (key, value) = start.split_once(':')?;
        if key.trim().eq_ignore_ascii_case("font-family") {
            start = value.trim_start();
            break;
        }
        start = value.split_once(';')?.1;
    }
    let mut chars = start.chars().peekable();
    let delim = chars.next_if(|c| matches!(c, '\'' | '"'));
    let mut result = String::new();
    while let Some(c) = chars.next() {
        if Some(c) == delim || delim.is_none() && c == ';' {
            break;
        }
        if c == '\\' {
            let mut code = 0;
            let mut digits = 0;
            while digits < 6
                && let Some(hex) = chars.next_if(char::is_ascii_hexdigit)
            {
                code = code * 16 + hex.to_digit(16)?;
                digits += 1;
            }
            if digits > 0 {
                chars.next_if(char::is_ascii_whitespace);
                result.push(char::from_u32(code)?);
            } else {
                result.push(chars.next()?);
            }
        } else {
            result.push(c);
        }
        if result.len() > 1024 {
            return None;
        }
    }
    (!result.trim().is_empty() && !result.contains(char::is_control)).then_some(result)
}

pub(crate) fn read(picture: &El) -> Option<Watermark> {
    if picture.name != "w:pict" {
        return None;
    }
    let mut shapes = picture.elements().filter(|e| e.name != "v:shapetype");
    let shape = shapes.next()?;
    if shape.name != "v:shape" || shapes.next().is_some() || shape.child("v:textbox").is_some() {
        return None;
    }
    let style = shape.attr("style").unwrap_or_default();
    if !shape.attr("id").is_some_and(|id| id.starts_with("PowerPlusWaterMarkObject"))
        && !["mso-position-horizontal", "mso-position-vertical"].into_iter().all(|key| property(style, key) == Some("center"))
    {
        return None;
    }
    let path = shape.child("v:textpath")?;
    if matches!(path.attr("on"), Some("f" | "false" | "0")) {
        return None;
    }
    let text: String = path.attr("string")?.chars().take(200).collect();
    if text.trim().is_empty() {
        return None;
    }
    let mut mark = {
        let mut mark = Watermark::default();
        mark.typography.text = text;
        mark
    };
    if let Some(font) = path.attr("style").and_then(family) {
        mark.typography.font = font;
    }
    if let Some(color) = shape.attr("fillcolor") {
        mark.ink.color = match color.split_ascii_whitespace().next()? {
            "silver" => Rgb(192, 192, 192),
            "gray" | "grey" => Rgb(128, 128, 128),
            value => Rgb::parse(value.trim_start_matches('#')).unwrap_or(mark.ink.color),
        };
    }
    let numeric = |s: &str| s.parse::<f32>().ok().filter(|v| v.is_finite());
    mark.placement.diagonal = property(style, "rotation").and_then(numeric).is_some_and(|v| v.rem_euclid(180.) != 0.);
    mark.ink.semitransparent = shape
        .child_attr("v:fill", "opacity")
        .and_then(|v| if let Some(f) = v.strip_suffix('f') { numeric(f).map(|n| n / 65536.) } else { numeric(v) })
        .is_some_and(|n| (0.0..1.0).contains(&n));
    let dimension = |key| numeric(property(style, key)?.strip_suffix("pt")?).filter(|v| *v > 0. && *v <= 4000.);
    if shape.attr("o:preferrelative") != Some("t")
        && let (Some(w), Some(h)) = (dimension("width"), dimension("height"))
    {
        mark.placement.size = Some([w, h]);
    }
    Some(mark)
}

pub(crate) fn visible(doc: &Document) -> Option<&Watermark> {
    doc.settings.watermark.as_ref().filter(|m| !m.typography.text.trim().is_empty())
}

pub(crate) fn write(xml: &mut Writer, doc: &Document, number: usize) {
    let Some(mark) = visible(doc) else { return };
    let page = &doc.last_section;
    let [w, h] = mark.frame(page.page_w, page.page_h);
    let angle = if mark.placement.diagonal { 315 } else { 0 };
    let style = format!(
        "position:absolute;width:{w}pt;height:{h}pt;rotation:{angle};z-index:-251657216;mso-position-horizontal:center;mso-position-horizontal-relative:margin;mso-position-vertical:center;mso-position-vertical-relative:margin"
    );
    let mut css = String::from("font-family:\"");
    for c in mark.typography.font.chars().take(1024) {
        match c {
            '"' => css.push_str("\\22 "),
            '\\' => css.push_str("\\5c "),
            c if c.is_control() => (),
            c => css.push(c),
        }
    }
    css.push_str("\";font-size:1pt");
    xml.open("w:r", &[]);
    xml.open("w:pict", &[("xmlns:v", "urn:schemas-microsoft-com:vml"), ("xmlns:o", "urn:schemas-microsoft-com:office:office")]);
    xml.open("v:shapetype", &[("id", "_x0000_t136"), ("coordsize", "21600,21600"), ("o:spt", "136"), ("path", "m0,0l21600,0m0,21600l21600,21600e")]);
    xml.empty("v:path", &[("textpathok", "t")]);
    xml.empty("v:textpath", &[("on", "t"), ("fitshape", "t")]);
    xml.close();
    xml.tag("v:shape")
        .attr("id", format_args!("PowerPlusWaterMarkObject{number}"))
        .attr("type", "#_x0000_t136")
        .attr("style", style)
        .attr("o:allowincell", "f")
        .attr_opt("o:preferrelative", mark.placement.size.is_none().then_some("t"))
        .attr("stroked", "f")
        .attr("fillcolor", format_args!("#{}", mark.ink.color.hex()))
        .open();
    if mark.ink.semitransparent {
        xml.empty("v:fill", &[("opacity", ".5")]);
    }
    xml.empty("v:textpath", &[("style", &css), ("string", &mark.typography.text)]);
    xml.close();
    xml.close();
    xml.close();
}
