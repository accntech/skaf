//! Write DrawingML theme resources from the editor's palette and font slots.
use super::*;
use skaf_docs_model::{Settings, interop::THEME_FONTS};

use crate::SCHEME;

#[derive(Default)]
struct Fonts<'a> {
    faces: BTreeMap<&'a str, &'a str>,
    scripts: BTreeMap<&'a str, &'a str>,
}

impl<'a> Fonts<'a> {
    fn record(&mut self, mode: &str, slot: &'a str, value: &'a str) -> Option<()> {
        if value.len() > 256 || value.chars().any(char::is_control) {
            return None;
        }
        let map = match mode {
            "face" if matches!(slot, "ea" | "cs" | "latin") => &mut self.faces,
            "script" if slot.len() == 4 && slot.bytes().all(|b| b.is_ascii_alphabetic()) && self.scripts.len() < 128 => &mut self.scripts,
            _ => return None,
        };
        map.insert(slot, value).is_none().then_some(())
    }
    fn write(self, xml: &mut Xml, kind: &str, latin: &str) {
        xml.open(kind, &[]);
        xml.empty("a:latin", &[("typeface", latin)]);
        for (name, tag) in [("ea", "a:ea"), ("cs", "a:cs")] {
            xml.empty(tag, &[("typeface", self.faces.get(name).copied().unwrap_or_default())]);
        }
        for (script, font) in self.scripts {
            xml.empty("a:font", &[("script", script), ("typeface", font)]);
        }
        xml.close();
    }
}

// Each stock drawing style list must contain at least three entries. Use
// placeholder color references so Word can resolve them for each object.
fn shape_styles(xml: &mut Xml, name: &str) {
    fn fill(xml: &mut Xml) {
        xml.open("a:solidFill", &[]);
        xml.empty("a:schemeClr", &[("val", "phClr")]);
        xml.close();
    }
    xml.open("a:fmtScheme", &[("name", name)]);
    for list in ["a:fillStyleLst", "a:lnStyleLst", "a:effectStyleLst", "a:bgFillStyleLst"] {
        xml.open(list, &[]);
        for width in ["6350", "12700", "19050"] {
            match list {
                "a:lnStyleLst" => {
                    xml.open("a:ln", &[("w", width)]);
                    fill(xml);
                    xml.empty("a:prstDash", &[("val", "solid")]);
                    xml.close();
                }
                "a:effectStyleLst" => {
                    xml.open("a:effectStyle", &[]);
                    xml.empty("a:effectLst", &[]);
                    xml.close();
                }
                _ => fill(xml),
            }
        }
        xml.close();
    }
    xml.close();
}

pub(super) fn attach(doc: &Document, package: &mut PackageOut, main: &mut RelsOut, include_defaults: bool) -> Option<()> {
    let settings = &doc.settings;
    let stock = Settings::default();
    let records = doc.passthrough.get(THEME_FONTS);
    if !include_defaults
        && records.is_none()
        && settings.theme_colors == stock.theme_colors
        && settings.theme_name == stock.theme_name
        && settings.major_font == stock.major_font
        && settings.minor_font == stock.minor_font
    {
        return Some(());
    }
    if settings.theme_colors.len() != SCHEME.len() || [&settings.major_font, &settings.minor_font, &settings.theme_name].iter().any(|s| s.len() > 256) {
        return None;
    }
    let mut major = Fonts::default();
    let mut minor = Fonts::default();
    if let Some(data) = records {
        if data.len() > 128 * 1024 {
            return None;
        }
        for row in std::str::from_utf8(data).ok()?.lines() {
            let mut fields = row.splitn(4, '\t');
            let bundle = match fields.next()? {
                "major" => &mut major,
                "minor" => &mut minor,
                _ => return None,
            };
            bundle.record(fields.next()?, fields.next()?, fields.next()?)?;
        }
    }
    let mut xml = Xml::document();
    let name = settings.theme_name.as_str();
    xml.open("a:theme", &[("xmlns:a", DRAWING), ("name", name)]);
    xml.open("a:themeElements", &[]);
    xml.open("a:clrScheme", &[("name", name)]);
    for (slot, color) in SCHEME.into_iter().zip(&settings.theme_colors) {
        xml.open(&format!("a:{slot}"), &[]);
        xml.tag("a:srgbClr").attr("val", color.hex()).empty();
        xml.close();
    }
    xml.close();
    xml.open("a:fontScheme", &[("name", name)]);
    major.write(&mut xml, "a:majorFont", &settings.major_font);
    minor.write(&mut xml, "a:minorFont", &settings.minor_font);
    xml.close();
    shape_styles(&mut xml, name);
    xml.close();
    xml.close();
    package.xml_part("word/theme/theme1.xml", "application/vnd.openxmlformats-officedocument.theme+xml", xml.into_bytes());
    main.add("theme", "theme/theme1.xml", false);
    Some(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    #[test]
    fn theme_keeps_script_fonts_and_applies_edited_latin_face() {
        let mut doc = Document::from_text("Palette");
        doc.settings.theme_name = "Winter & Spring".into();
        doc.settings.major_font = "New Face".into();
        doc.settings.theme_colors[5] = skaf_docs_model::Rgb(255, 65, 0);
        doc.passthrough
            .insert(THEME_FONTS.into(), Arc::new(b"major\tface\tlatin\tBefore\nminor\tscript\tJpan\tFont A\nmajor\tface\tcs\tFont B\n".to_vec()));
        for _ in 0..2 {
            let bytes = write_as(&doc, Flavor::Document).unwrap().unwrap();
            let next = crate::read(&bytes).unwrap();
            assert_eq!(next.settings.theme_colors, doc.settings.theme_colors);
            assert_eq!(next.settings.theme_name, doc.settings.theme_name);
            assert_eq!(next.settings.major_font, "New Face");
            let fonts = std::str::from_utf8(&next.passthrough[THEME_FONTS]).unwrap();
            assert!(fonts.contains("Jpan\tFont A") && fonts.contains("cs\tFont B") && !fonts.contains("Before"));
            doc = next;
        }
    }
}
