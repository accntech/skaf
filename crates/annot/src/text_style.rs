//! The face, size and colour a text box's text is drawn in when Baya PDF draws its appearance:
//! `/DA` (ISO 32000-2 Table 177; the font named there is looked up in the interactive form's
//! `/DR` font resources, §12.7.4.3) and `/DS`, the default style string (Table 177), which is
//! read for its CSS `font`, `font-family`, `font-size`, `font-weight`, `font-style` and `color`.
//!
//! Only the twelve standard text faces are drawn (Helvetica, Times and Courier, each regular,
//! bold, italic and bold italic, in WinAnsiEncoding): a font that isn't one of them is drawn in
//! Helvetica, as before. Symbol and ZapfDingbats are not text faces for this purpose.

use craft_pdf::cos::{Dict, Document, Object};
use baya_pdf_fonts::{Std14, Std14Match as Match};

use crate::Rgb;
use crate::appearance::parse_da;
use crate::lookup::read_value;

/// `/DS` past this many bytes is read only this far (a style string is a line or two).
const MAX_DS: usize = 4096;

/// Font sizes a text box is drawn at, as for `/DA`.
const MAX_SIZE: f64 = 400.0;

/// How a text box's text is drawn.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TextStyle {
    pub face: Std14,
    pub size: f64,
    pub color: Rgb,
}

/// The style of `d`'s text: `/DA`, with what `/DS` sets taking its place. `dr_face` is the face
/// the `/DA` font resource names in the form's `/DR` ([`dr_face`]); `None` when it isn't there,
/// and the common resource names (`/Helv`, `/Cour`, `/TiRo`, …) are read instead.
pub fn text_style(d: &Dict, dr_face: Option<Std14>) -> TextStyle {
    let (color, size) = parse_da(d);
    let face = dr_face.or_else(|| da_font_name(d).as_deref().and_then(resource_face)).unwrap_or(Std14::Helvetica);
    let Some(ds) = d.get(b"DS").and_then(Object::as_string) else { return TextStyle { face, size, color } };
    let text = if ds.bytes.len() <= MAX_DS * 2 {
        ds.to_text()
    } else {
        // Decode only a bounded prefix for a default style string.
        let prefix = craft_pdf::cos::PdfString::literal(ds.bytes[..MAX_DS * 2].to_vec());
        prefix.to_text()
    };
    let declarations = parse_ds(&text);
    let base = declarations.face.unwrap_or(face);
    let (family, variant) = FaceFamily::for_face(base);
    let bold = declarations.bold.unwrap_or(variant & 1 != 0);
    let italic = declarations.italic.unwrap_or(variant & 2 != 0);
    TextStyle {
        face: family.faces[usize::from(bold) + 2 * usize::from(italic)],
        size: declarations.size.unwrap_or(size),
        color: declarations.color.filter(|candidate| bytes(*candidate) != bytes(color)).unwrap_or(color),
    }
}

/// The face the `/DA` font of `d` names in the document's `/AcroForm /DR /Font` (§12.7.4.3):
/// `Some` when that resource is there — the standard text face its `/BaseFont` names, or
/// Helvetica for any other font — and `None` when it isn't.
pub fn dr_face(doc: &Document, d: &Dict) -> Option<Std14> {
    let name = da_font_name(d)?;
    fn along<T>(doc: &Document, value: &Object, keys: &[&[u8]], read: impl FnOnce(&Dict) -> Option<T>) -> Option<T> {
        read_value(doc, value, |value| {
            let dict = value.as_dict()?;
            match keys.split_first() {
                Some((key, rest)) => along(doc, dict.get(key)?, rest, read),
                None => read(dict),
            }
        })
    }
    along(doc, doc.trailer().get(b"Root")?, &[b"AcroForm", b"DR", b"Font", name.as_bytes()], |font| {
        let base = font.name(b"BaseFont").map(String::from_utf8_lossy);
        Some(base.as_deref().and_then(base_font_face).unwrap_or(Std14::Helvetica))
    })
}

/// The font resource name of the last `Tf` in `/DA` (without the slash). `Tf` takes a name and
/// a size; a name given without its size (`/TiRo Tf`) is still read, and the size then falls back
/// as [`parse_da`] says.
pub fn da_font_name(d: &Dict) -> Option<String> {
    let da = d.get(b"DA").and_then(Object::as_string)?;
    let text = String::from_utf8_lossy(&da.bytes);
    let mut operands = text.split_whitespace().rev().skip_while(|t| *t != "Tf").skip(1);
    let last = operands.next()?;
    let name = if last.starts_with('/') { last } else { operands.next()? };
    name.strip_prefix('/').filter(|name| !name.is_empty()).map(str::to_owned)
}

/// The face a font resource name stands for: the names PDF writers commonly give the standard
/// fonts in `/DR` (`Helv`, `HeBo`, `Cour`, `TiRo`, …), or a standard face's own name.
pub fn resource_face(name: &str) -> Option<Std14> {
    let legacy = match name {
        "HeIt" => "HeOb",
        "HeBI" => "HeBO",
        "CoIt" => "CoOb",
        "CoBI" => "CoBO",
        _ => name,
    };
    FAMILIES
        .iter()
        .find_map(|family| {
            let variant = family.resources.iter().position(|&resource| resource == legacy)?;
            Some(family.faces[variant])
        })
        .or_else(|| base_font_face(name))
}

/// The standard text face a `/BaseFont` (or family) name asks for: the spec's names and their
/// usual aliases (Arial, Times New Roman, Courier New), not a guess from a family hint.
fn base_font_face(name: &str) -> Option<Std14> {
    let (font, kind) = Std14::recognise(name)?;
    if matches!(font, Std14::Symbol | Std14::ZapfDingbats) {
        return None;
    }
    matches!(kind, Match::Alias).then_some(font)
}

/// `CSS` family names: the generic ones, else a standard face's name or alias.
fn family_face(name: &str) -> Option<Std14> {
    let name = name.trim().trim_matches(|c| c == '"' || c == '\'').trim();
    const GENERIC_FACES: [(&str, Std14); 3] = [("serif", Std14::TimesRoman), ("monospace", Std14::Courier), ("sans-serif", Std14::Helvetica)];
    GENERIC_FACES.iter().find_map(|(generic, face)| generic.eq_ignore_ascii_case(name).then_some(*face)).or_else(|| base_font_face(name))
}

struct FaceFamily {
    css: &'static str,
    faces: [Std14; 4],
    resources: [&'static str; 4],
}

const FAMILIES: [FaceFamily; 3] = {
    use Std14::*;
    [
        FaceFamily {
            css: "Helvetica",
            faces: [Helvetica, HelveticaBold, HelveticaOblique, HelveticaBoldOblique],
            resources: ["Helv", "HeBo", "HeOb", "HeBO"],
        },
        FaceFamily { css: "Times", faces: [TimesRoman, TimesBold, TimesItalic, TimesBoldItalic], resources: ["TiRo", "TiBo", "TiIt", "TiBI"] },
        FaceFamily { css: "Courier", faces: [Courier, CourierBold, CourierOblique, CourierBoldOblique], resources: ["Cour", "CoBo", "CoOb", "CoBO"] },
    ]
};

impl FaceFamily {
    fn for_face(face: Std14) -> (&'static Self, usize) {
        FAMILIES
            .iter()
            .find_map(|family| {
                let variant = family.faces.iter().position(|f| *f == face)?;
                Some((family, variant))
            })
            .unwrap_or((&FAMILIES[0], 0))
    }
}

/// The resource name an appearance stream gives `face` (the usual `/DR` names).
pub fn resource_name(face: Std14) -> &'static str {
    let (family, variant) = FaceFamily::for_face(face);
    family.resources[variant]
}

/// `face`'s `CSS` family, weight and style, for writing `/DS` and `/RC`.
pub fn css(face: Std14) -> (&'static str, &'static str, &'static str) {
    let (family, variant) = FaceFamily::for_face(face);
    let weight = if variant & 1 == 0 { "normal" } else { "bold" };
    let slant = if variant & 2 == 0 { "normal" } else { "italic" };
    (family.css, weight, slant)
}

fn bytes(c: Rgb) -> [u8; 3] {
    // Clamped to 0..=1 first, so the product is 0..=255 and the cast exact.
    c.map(|x| (x.clamp(0.0, 1.0) * 255.0).round() as u8)
}

/// What a `/DS` string sets.
#[derive(Debug, Default, PartialEq)]
struct Ds {
    face: Option<Std14>,
    bold: Option<bool>,
    italic: Option<bool>,
    size: Option<f64>,
    color: Option<Rgb>,
}

/// Read a default style string: `;`-separated `CSS` declarations. Unknown or malformed ones are
/// skipped; later ones win.
fn parse_ds(ds: &str) -> Ds {
    let end = ds.ceil_char_boundary(MAX_DS.min(ds.len()));
    let mut output = Ds::default();
    for (property, value) in ds[..end].split(';').filter_map(|part| part.split_once(':')) {
        let (property, value) = (property.trim(), value.trim());
        if property.eq_ignore_ascii_case("font") {
            font_shorthand(value, &mut output);
        } else if property.eq_ignore_ascii_case("font-family") {
            output.face = value.split(',').find_map(family_face).or(output.face);
        } else if property.eq_ignore_ascii_case("font-size") {
            output.size = font_size(value, true).or(output.size);
        } else if property.eq_ignore_ascii_case("font-weight") {
            output.bold = weight(value).or(output.bold);
        } else if property.eq_ignore_ascii_case("font-style") {
            output.italic = slant(value).or(output.italic);
        } else if property.eq_ignore_ascii_case("color") {
            output.color = css_color(value).or(output.color);
        }
    }
    output
}

/// Parse a size and its optional CSS style and weight, then look for a known font family.
fn font_shorthand(value: &str, output: &mut Ds) {
    let mut family = String::new();
    for token in value.split_whitespace() {
        if let Some(size) = font_size(token, false) {
            output.size = Some(size);
            continue;
        }
        if token.eq_ignore_ascii_case("normal") || token.eq_ignore_ascii_case("small-caps") {
            continue;
        }
        if let Some(bold) = weight(token) {
            output.bold = Some(bold);
        } else if let Some(italic) = slant(token) {
            output.italic = Some(italic);
        } else {
            if !family.is_empty() {
                family.push(' ');
            }
            family.push_str(token);
        }
    }
    output.face = family.split(',').find_map(family_face).or(output.face);
}

/// A size in points: `14pt` (with a line height, `14pt/16pt`), or a bare number where
/// `unitless` allows it. Positive and finite only; capped as `/DA` sizes are.
fn font_size(tok: &str, unitless: bool) -> Option<f64> {
    let size = tok.split_once('/').map_or(tok, |(size, _)| size).trim();
    let split = size.len().saturating_sub(2);
    let number = if size.get(split..).is_some_and(|unit| unit.eq_ignore_ascii_case("pt")) {
        size.get(..split)?
    } else if unitless {
        size
    } else {
        return None;
    };
    let points = number.parse::<f64>().ok()?;
    (points > 0.0 && points.is_finite()).then(|| points.min(MAX_SIZE))
}

fn weight(value: &str) -> Option<bool> {
    for (keywords, bold) in [(["bold", "bolder"].as_slice(), true), (["normal", "lighter"].as_slice(), false)] {
        if keywords.iter().any(|word| value.eq_ignore_ascii_case(word)) {
            return Some(bold);
        }
    }
    match value.as_bytes() {
        [weight @ b'1'..=b'9', b'0', b'0'] => Some(*weight >= b'6'),
        _ => None,
    }
}

fn slant(value: &str) -> Option<bool> {
    if value.eq_ignore_ascii_case("italic") || value.eq_ignore_ascii_case("oblique") {
        Some(true)
    } else {
        value.eq_ignore_ascii_case("normal").then_some(false)
    }
}

/// `#RRGGBB`, `#RGB` or `rgb(r, g, b)` (0–255 or percentages).
fn css_color(v: &str) -> Option<Rgb> {
    let value = v.trim();
    let channel = |value: &str| {
        let value = value.trim();
        let (number, scale) = value.strip_suffix('%').map_or((value, 255.0), |number| (number.trim(), 100.0));
        let parsed = number.parse::<f64>().ok()? / scale;
        parsed.is_finite().then(|| parsed.clamp(0.0, 1.0))
    };
    if let Some(hex) = value.strip_prefix('#') {
        let short = |b| char::from(b).to_digit(16).map(|n| f64::from(n * 17) / 255.0);
        let long = |i| u8::from_str_radix(hex.get(i..i + 2)?, 16).ok().map(|n| f64::from(n) / 255.0);
        return match hex.as_bytes() {
            &[r, g, b] => Some([short(r)?, short(g)?, short(b)?]),
            [_, _, _, _, _, _] if hex.bytes().all(|b| b.is_ascii_hexdigit()) => Some([long(0)?, long(2)?, long(4)?]),
            _ => None,
        };
    }
    if !value.get(..4)?.eq_ignore_ascii_case("rgb(") {
        return None;
    }
    let mut parts = value.get(4..)?.strip_suffix(')')?.split(',');
    let rgb = [channel(parts.next()?)?, channel(parts.next()?)?, channel(parts.next()?)?];
    parts.next().is_none().then_some(rgb)
}

#[cfg(test)]
mod tests {
    use craft_pdf::cos::PdfString;

    use super::*;

    fn dict(da: &str, ds: Option<&str>) -> Dict {
        let mut d = Dict::new();
        d.set(b"DA".to_vec(), PdfString::literal(da.as_bytes().to_vec()));
        if let Some(ds) = ds {
            d.set(b"DS".to_vec(), PdfString::text(ds));
        }
        d
    }

    #[test]
    fn da_resource_names_pick_the_standard_faces() {
        assert_eq!(text_style(&dict("0 g /Cour 12 Tf", None), None).face, Std14::Courier);
        assert_eq!(text_style(&dict("1 0 0 rg /TiRo 16 Tf", None), None).face, Std14::TimesRoman);
        assert_eq!(text_style(&dict("/HeBo 9 Tf 0 g", None), None).face, Std14::HelveticaBold);
        assert_eq!(text_style(&dict("/Courier-Bold 9 Tf", None), None).face, Std14::CourierBold);
        // Unknown, symbolic and family-hint-only names keep Helvetica.
        for da in ["/F1 12 Tf", "/ZaDb 12 Tf", "/Symbol 12 Tf", "/MySerif 12 Tf", "12 Tf", "", "/ Tf"] {
            assert_eq!(text_style(&dict(da, None), None).face, Std14::Helvetica, "{da:?}");
        }
        // A `/DR` lookup outranks the name.
        assert_eq!(text_style(&dict("/Cour 12 Tf", None), Some(Std14::TimesRoman)).face, Std14::TimesRoman);
    }

    #[test]
    fn ds_font_size_and_colour_win_over_da() {
        let s = text_style(&dict("0 g /Helv 12 Tf", Some("font: Times 14pt; color: #008000")), None);
        assert_eq!((s.face, s.size), (Std14::TimesRoman, 14.0));
        assert!((s.color[1] - 128.0 / 255.0).abs() < 1e-9 && s.color[0] == 0.0 && s.color[2] == 0.0, "{:?}", s.color);
        let s = text_style(
            &dict(
                "1 0 0 rg /Cour 9 Tf",
                Some("font-family: 'Helvetica', sans-serif; font-size: 20; font-weight: bold; font-style: italic; color: rgb(0, 0, 255)"),
            ),
            None,
        );
        assert_eq!((s.face, s.size, s.color), (Std14::HelveticaBoldOblique, 20.0, [0.0, 0.0, 1.0]));
        // CSS order, a line height, a #RGB colour and a generic family.
        let s = text_style(&dict("0 g /Helv 12 Tf", Some("font: italic bold 10pt/12pt serif; color:#f00")), None);
        assert_eq!((s.face, s.size, s.color), (Std14::TimesBoldItalic, 10.0, [1.0, 0.0, 0.0]));
        // Bold from the style keeps the DA family.
        assert_eq!(text_style(&dict("/Cour 12 Tf", Some("font-weight:700")), None).face, Std14::CourierBold);
    }

    /// Baya PDF writes `/DS` from `/DA` (8-bit colour): `/DA`'s exact colour, size and face stay.
    #[test]
    fn baya_pdf_written_ds_matches_da() {
        let s = text_style(&dict("0.1 0.2 0.3 rg /Helv 12.5 Tf", Some("font: Helvetica 12.5pt; text-align:left; color:#1A334D")), None);
        assert_eq!(s, TextStyle { face: Std14::Helvetica, size: 12.5, color: [0.1, 0.2, 0.3] });
    }

    #[test]
    fn malformed_ds_falls_back_to_da() {
        let da = TextStyle { face: Std14::Courier, size: 9.0, color: [1.0, 0.0, 0.0] };
        let huge = format!("color: #00ff00;{}", "x".repeat(1 << 20));
        let past_cap = format!("{}; font-size: 30pt", " ".repeat(MAX_DS));
        for ds in [
            "font-size: NaN",
            "font-size: inf",
            "font-size: -3pt",
            "font-size: 0",
            "font: NaNpt Zzz",
            "font: 1e999pt",
            "color: #12",
            "color: #zzzzzz",
            "color: rgb(1, 2)",
            "color: rgb(NaN, 0, 0)",
            "color: #ff0000é",
            ":::;;;",
            "font-family: Wingdings, 'Comic Sans'",
            "é: ü; ;",
            past_cap.as_str(),
        ] {
            assert_eq!(text_style(&dict("1 0 0 rg /Cour 9 Tf", Some(ds)), None), da, "{ds:?}");
        }
        // Read up to the cap: what comes first still counts, and nothing past it is scanned.
        assert_eq!(text_style(&dict("1 0 0 rg /Cour 9 Tf", Some(&huge)), None).color, [0.0, 1.0, 0.0]);
        // Sizes are capped as /DA's are.
        assert_eq!(text_style(&dict("/Helv 9 Tf", Some("font-size: 1e300pt")), None).size, MAX_SIZE);
    }

    /// `/DA` strings as files give them: a `Tf` without a size, a zero size (auto-size in a form
    /// field, which a text box doesn't have), and hostile operands. None panics, each keeps what it
    /// can read, and nothing that isn't a finite number reaches the style.
    #[test]
    fn hostile_da_strings_keep_what_they_can() {
        let style = |da: &str| text_style(&dict(da, None), None);
        let black12 = |face| TextStyle { face, size: 12.0, color: [0.0; 3] };
        for (da, want) in [
            // A missing size keeps the named face at the default size.
            ("/TiRo Tf", black12(Std14::TimesRoman)),
            ("0 g /Cour Tf", black12(Std14::Courier)),
            // Zero, negative, NaN, infinite or not a number: the default size.
            ("/Cour 0 Tf", black12(Std14::Courier)),
            ("/Cour -0 Tf", black12(Std14::Courier)),
            ("/Cour -12 Tf", black12(Std14::Courier)),
            ("/Cour NaN Tf", black12(Std14::Courier)),
            ("/Cour inf Tf", black12(Std14::Courier)),
            ("/Cour -inf Tf", black12(Std14::Courier)),
            ("/Cour 1e999 Tf", black12(Std14::Courier)),
            ("/Cour twelve Tf", black12(Std14::Courier)),
            // No Tf at all, or one with nothing before it.
            ("1 0 0 rg", TextStyle { color: [1.0, 0.0, 0.0], ..black12(Std14::Helvetica) }),
            ("Tf", black12(Std14::Helvetica)),
            ("Tf Tf Tf", black12(Std14::Helvetica)),
            ("", black12(Std14::Helvetica)),
            // Colour operands that aren't finite numbers leave the colour black.
            ("NaN NaN NaN rg /Helv 9 Tf", TextStyle { size: 9.0, ..black12(Std14::Helvetica) }),
            ("NaN g /Helv 9 Tf", TextStyle { size: 9.0, ..black12(Std14::Helvetica) }),
            ("inf 0 0 rg /Helv 9 Tf", TextStyle { size: 9.0, ..black12(Std14::Helvetica) }),
            ("rg g /Helv 9 Tf", TextStyle { size: 9.0, ..black12(Std14::Helvetica) }),
            // Out-of-range colour components are clamped.
            ("2 -1 0.5 rg /Helv 9 Tf", TextStyle { size: 9.0, color: [1.0, 0.0, 0.5], ..black12(Std14::Helvetica) }),
            // Huge sizes are capped.
            ("/Helv 1e300 Tf", TextStyle { size: MAX_SIZE, ..black12(Std14::Helvetica) }),
            ("/Helv 100000 Tf", TextStyle { size: MAX_SIZE, ..black12(Std14::Helvetica) }),
            // Garbage around a valid Tf: the last Tf is read.
            ("\u{0} ] [ << /Helv 9 Tf >> /Cour 14 Tf )", TextStyle { size: 14.0, ..black12(Std14::Courier) }),
        ] {
            assert_eq!(style(da), want, "{da:?}");
            let s = style(da);
            assert!(s.size.is_finite() && s.size > 0.0 && s.color.iter().all(|c| (0.0..=1.0).contains(c)), "{da:?}: {s:?}");
        }
        // A font name that is no standard face and that no `/DR` lists keeps Helvetica.
        assert_eq!(style("0 g /F9 11 Tf"), TextStyle { size: 11.0, ..black12(Std14::Helvetica) });
        // Binary bytes that aren't UTF-8 don't panic.
        let mut d = Dict::new();
        d.set(b"DA".to_vec(), PdfString::literal(vec![0xFF, 0xFE, b' ', b'/', 0xC3, b' ', b'9', b' ', b'T', b'f']));
        assert_eq!(text_style(&d, None).size, 9.0);
        assert_eq!(da_font_name(&dict("/TiRo Tf", None)).as_deref(), Some("TiRo"));
        assert_eq!(da_font_name(&dict("12 Tf", None)), None);
        assert_eq!(da_font_name(&dict("0 g Tf", None)), None);
    }

    #[test]
    fn css_round_trips_through_the_parser() {
        for face in [Std14::Helvetica, Std14::TimesBold, Std14::CourierOblique, Std14::HelveticaBoldOblique, Std14::TimesBoldItalic] {
            let (family, weight, style) = css(face);
            let ds = format!("font-family:{family};font-weight:{weight};font-style:{style}");
            assert_eq!(text_style(&dict("/Helv 9 Tf", Some(&ds)), None).face, face);
        }
    }
}
