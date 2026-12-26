//! Read the theme palette and font families used by Word runs and styles.
use super::parts;
use skaf_docs_model::{CharProps, Document, Rgb, THEME_COLORS, interop::THEME_FONTS, props::ThemeFont, walk::each_para_mut};
use skaf_docs_xml::{Canonical, Doctype, El, Options};
use std::{
    collections::{BTreeMap, HashSet},
    fmt::Write,
    sync::Arc,
};

use crate::SCHEME;

#[derive(Default)]
struct Fonts {
    faces: BTreeMap<String, String>,
    scripts: BTreeMap<String, String>,
}

pub(super) struct Theme {
    name: String,
    pub colors: [Rgb; 12],
    pub drawing_format: Option<El>,
    major: Fonts,
    minor: Fonts,
}

pub(super) fn decode(xml: &[u8]) -> Option<Theme> {
    let ns = Canonical::new(parts::PREFIXES);
    let options = Options { doctype: Doctype::Reject, ..Options::canonical(&ns).strict() };
    let root = options.parse(xml).ok()?;
    if root.name != "a:theme" {
        return None;
    }
    let name = root.attr("name").unwrap_or_default();
    if name.len() > 256 || name.contains(['\t', '\r', '\n']) {
        return None;
    }
    let elements = root.child("a:themeElements")?;
    let mut colors = THEME_COLORS;
    if let Some(palette) = elements.child("a:clrScheme") {
        let mut seen = HashSet::new();
        for c in palette.elements() {
            let key = c.name.strip_prefix("a:")?;
            let index = SCHEME.iter().position(|name| *name == key)?;
            if !seen.insert(index) {
                return None;
            }
            let mut encodings = c.elements();
            let mode = encodings.next()?;
            let hex = match mode.name.as_str() {
                "a:srgbClr" => mode.attr("val")?,
                "a:sysClr" => mode.attr("lastClr")?,
                _ => return None,
            };
            if hex.len() != 6 || mode.elements().next().is_some() || encodings.next().is_some() {
                return None;
            }
            colors[index] = Rgb::parse(hex)?;
        }
    }
    let (major, minor) = if let Some(fonts) = elements.child("a:fontScheme") {
        (faces(fonts.child("a:majorFont"))?, faces(fonts.child("a:minorFont"))?)
    } else {
        (Fonts::default(), Fonts::default())
    };
    Some(Theme { name: name.to_owned(), colors, major, minor, drawing_format: elements.child("a:fmtScheme").cloned() })
}

pub(crate) fn language_script(locale: &str) -> Option<&str> {
    let mut subtags = locale.split(['-', '_']);
    let language = subtags.next()?;
    let mut region = None;
    for tag in subtags.take(8) {
        if tag.len() == 4 && tag.bytes().all(|ch| ch.is_ascii_alphabetic()) {
            return Some(tag);
        }
        if tag.len() == 2 && tag.bytes().all(|ch| ch.is_ascii_alphabetic()) {
            region = Some(tag);
        }
    }
    let main = language.to_ascii_lowercase();
    Some(match main.as_str() {
        "ar" | "fa" | "ps" | "ur" | "sd" | "ug" => "Arab",
        "pa" if region.is_some_and(|region| region.eq_ignore_ascii_case("PK")) => "Arab",
        "pa" => "Guru",
        "he" | "iw" | "yi" => "Hebr",
        "zh" if region.is_some_and(|region| ["TW", "HK", "MO"].iter().any(|r| region.eq_ignore_ascii_case(r))) => "Hant",
        "zh" => "Hans",
        "ja" => "Jpan",
        "ko" => "Hang",
        "th" => "Thai",
        "hi" | "mr" | "ne" | "sa" => "Deva",
        "as" | "bn" => "Beng",
        "ta" => "Taml",
        "te" => "Telu",
        "kn" => "Knda",
        "ml" => "Mlym",
        "gu" => "Gujr",
        "ru" | "uk" | "be" | "bg" | "mk" => "Cyrl",
        "el" => "Grek",
        "hy" => "Armn",
        "ka" => "Geor",
        "am" => "Ethi",
        "km" => "Khmr",
        "lo" => "Laoo",
        "my" => "Mymr",
        _ => "Latn",
    })
}

fn faces(element: Option<&El>) -> Option<Fonts> {
    let mut fonts = Fonts::default();
    for node in element.into_iter().flat_map(El::elements) {
        let face = node.attr("typeface")?.trim();
        if face.len() > 256 || face.chars().any(char::is_control) {
            return None;
        }
        let mode = node.name.strip_prefix("a:")?;
        let (map, key) = match mode {
            "latin" | "ea" | "cs" => (&mut fonts.faces, mode),
            "font" => {
                let script = node.attr("script")?;
                if fonts.scripts.len() >= 128 || script.len() != 4 || !script.bytes().all(|ch| ch.is_ascii_alphabetic()) {
                    return None;
                }
                (&mut fonts.scripts, script)
            }
            _ => return None,
        };
        if map.insert(key.to_owned(), face.to_owned()).is_some() {
            return None;
        }
    }
    Some(fonts)
}

impl Theme {
    pub(super) fn apply(self, doc: &mut Document, bidi_script: Option<&str>) -> Option<()> {
        let settings = &mut doc.settings;
        if !self.name.is_empty() {
            settings.theme_name = self.name.clone();
        }
        let sets = [("major", &self.major, &mut settings.major_font), ("minor", &self.minor, &mut settings.minor_font)];
        let mut entries = String::new();
        for (group, fonts, base) in sets {
            if let Some(latin) = fonts.faces.get("latin").filter(|name| !name.is_empty()) {
                base.clone_from(latin);
            }
            for (mode, faces) in [("face", &fonts.faces), ("script", &fonts.scripts)] {
                for (slot, face) in faces {
                    writeln!(entries, "{group}\t{mode}\t{slot}\t{face}").ok()?;
                }
            }
        }
        if !entries.is_empty() {
            doc.passthrough.insert(THEME_FONTS.to_owned(), Arc::new(entries.into_bytes()));
        }
        let face_for = |token: ThemeFont| {
            let (latin, fonts) = if token.is_major() { (&settings.major_font, &self.major) } else { (&settings.minor_font, &self.minor) };
            match token {
                ThemeFont::MajorBidi | ThemeFont::MinorBidi => match bidi_script {
                    None => "Times New Roman",
                    Some("Latn") => latin,
                    Some(script) => fonts
                        .scripts
                        .get(script)
                        .filter(|name| !name.is_empty())
                        .or_else(|| fonts.faces.get("cs").filter(|name| !name.is_empty()))
                        .map_or("Times New Roman", String::as_str),
                },
                _ => latin,
            }
        };
        let apply = |props: &mut CharProps| {
            if let Some(font) = props.font_ascii_theme.or(props.font_hansi_theme) {
                props.font = Some(face_for(font).to_owned());
            }
            if let Some(font) = props.font_cs_theme {
                props.font_cs = Some(face_for(font).to_owned());
            }
        };
        let styles = Arc::make_mut(&mut doc.styles);
        apply(&mut styles.default_chr);
        for style in &mut styles.styles {
            apply(&mut style.chr);
        }
        let numbering = Arc::make_mut(&mut doc.numbering);
        for level in numbering.abstracts.iter_mut().flat_map(|list| &mut list.levels) {
            apply(&mut level.chr);
        }
        for (_, level) in numbering.nums.iter_mut().flat_map(|list| &mut list.level_overrides) {
            apply(&mut level.chr);
        }
        let mut paragraph = |p: &mut skaf_docs_model::Paragraph| {
            apply(&mut p.mark);
            for run in &mut p.runs {
                apply(&mut run.props);
            }
        };
        for block in doc.body.iter_mut().chain(doc.parts.values_mut().flat_map(|part| &mut part.blocks)) {
            each_para_mut(Arc::make_mut(block), 0, &mut paragraph);
        }
        Some(())
    }
}

// The four direct light/dark names refer to the theme itself. Word's
// background and text names instead go through the settings map.
#[derive(Clone, Copy)]
pub(super) struct Palette {
    colors: Option<[Rgb; 12]>,
    map: [usize; 12],
}
impl Default for Palette {
    fn default() -> Self {
        Self { colors: None, map: std::array::from_fn(|i| i) }
    }
}
const SLOTS: [&str; 12] = skaf_docs_model::props::CellThemeFill::SLOTS;
fn mapping_slot(key: &str) -> Option<usize> {
    match key.strip_prefix("w:")? {
        "t1" => Some(0),
        "bg1" => Some(1),
        "t2" => Some(2),
        "bg2" => Some(3),
        name => SLOTS[4..].iter().position(|s| *s == name).map(|index| index + 4),
    }
}

fn fixed(name: &str) -> Option<usize> {
    match name {
        "dark1" => Some(0),
        "light1" => Some(1),
        "dark2" => Some(2),
        "light2" => Some(3),
        _ => SCHEME.iter().position(|&c| c == name),
    }
}
impl Palette {
    pub(super) fn new(theme: Option<&Theme>, settings: Option<&[u8]>) -> Option<Self> {
        let mut map = std::array::from_fn(|n| n);
        if let Some(bytes) = settings
            && theme.is_some()
        {
            let root = crate::setting_parts::parse(bytes)?;
            if let Some(mapping) = root.child("w:clrSchemeMapping") {
                for (key, dest) in &mapping.attrs {
                    if let Some(idx) = mapping_slot(key) {
                        map[idx] = fixed(dest).or_else(|| SLOTS.iter().position(|&s| s == dest))?;
                    }
                }
            }
        }
        Some(Self { colors: theme.map(|t| t.colors), map })
    }
    fn paint(&self, slot: &str) -> Option<Rgb> {
        let index = SLOTS.iter().position(|&s| s == slot).map(|i| self.map[i]).or_else(|| fixed(slot))?;
        Some(self.colors.as_ref()?[index])
    }

    // Resolve on the bounded block tree. Do not reinterpret DrawingML or
    // opaque extension records as WordprocessingML formatting.
    pub(super) fn resolve(&self, node: &mut El) {
        self.resolve_node(node, false, false);
    }

    fn resolve_node(&self, node: &mut El, cell: bool, run: bool) {
        if node.children.is_empty() && node.attrs.is_empty() {
            return;
        }
        if node.is("w14:schemeClr")
            && let Some(key) = node.attr("w14:val").or_else(|| node.attr("val"))
        {
            let slot = match key {
                "tx1" => "text1",
                "tx2" => "text2",
                "bg1" => "background1",
                "bg2" => "background2",
                _ => key,
            };
            let index = SLOTS.iter().position(|&name| name == slot).map(|i| self.map[i]).or_else(|| fixed(slot));
            if let Some(index) = index {
                let colors = self.colors.as_ref().unwrap_or(&THEME_COLORS);
                node.name = "w14:srgbClr".to_owned();
                node.remove_attr("val");
                node.set_attr("w14:val", colors[index].hex());
            }
        }
        if node.name.starts_with("w:") && !node.attrs.is_empty() {
            let fill = node.name == "w:shd";
            if run && fill {
                // The formatting parser validates and stores these references.
                // Keep the wire theme attributes and resolve the local preview
                // colors without introducing any private XML attributes.
                for (key, tint, shade, paint) in
                    [("w:themeFill", "w:themeFillTint", "w:themeFillShade", "w:fill"), ("w:themeColor", "w:themeTint", "w:themeShade", "w:color")]
                {
                    if let Some(base) = node.attr(key).and_then(|slot| self.paint(slot)) {
                        let byte = |attr| node.attr(attr).and_then(|s| u8::from_str_radix(s, 16).ok());
                        node.set_attr(paint, luminance(base, byte(tint), byte(shade)).hex());
                    }
                }
                return;
            }
            let (key, tint, shade) =
                if fill { ("w:themeFill", "w:themeFillTint", "w:themeFillShade") } else { ("w:themeColor", "w:themeTint", "w:themeShade") };
            if let Some(slot) = node.remove_attr(key) {
                let byte = |text: String| (text.len() == 2).then(|| u8::from_str_radix(&text, 16).ok()).flatten();
                let light = node.remove_attr(tint).and_then(byte);
                let dark = node.remove_attr(shade).and_then(byte);
                if let Some(color) = self.paint(&slot) {
                    let attr = if fill {
                        "w:fill"
                    } else if node.name == "w:color" {
                        "w:val"
                    } else {
                        "w:color"
                    };
                    node.set_attr(attr, luminance(color, light, dark).hex());
                }
                if cell && fill && SLOTS.contains(&slot.as_str()) {
                    node.set_attr(key, slot);
                    if let Some(value) = light {
                        node.set_attr(tint, format_args!("{value:02X}"));
                    }
                    if let Some(value) = dark {
                        node.set_attr(shade, format_args!("{value:02X}"));
                    }
                }
            }
        }
        let cell_props = node.name == "w:tcPr";
        let run_props = node.name == "w:rPr";
        for child in node.elements_mut() {
            self.resolve_node(child, cell_props, run_props);
        }
    }
}

// At constant hue and saturation each channel's distance from HSL lightness
// scales with min(L,1-L). This avoids a conversion through hue angles.
fn luminance(rgb: Rgb, tint: Option<u8>, shade: Option<u8>) -> Rgb {
    let Rgb(r, g, b) = rgb;
    let base = (f64::from(r.max(g).max(b)) + f64::from(r.min(g).min(b))) / 2.;
    let updated = if let Some(factor) = tint {
        255. - (255. - base) * f64::from(factor) / 255.
    } else if let Some(factor) = shade {
        base * f64::from(factor) / 255.
    } else {
        return rgb;
    };
    let denominator = base.min(255. - base);
    let ratio = if denominator == 0. { 0. } else { updated.min(255. - updated) / denominator };
    let channel = |x: u8| (updated + (f64::from(x) - base) * ratio).round() as u8;
    Rgb(channel(r), channel(g), channel(b))
}
