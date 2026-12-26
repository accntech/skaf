//! Typeface selection for interface fallback and generated document text.
//! Rank available fonts in one pass, preserving manifest order on ties.
#[path = "bundle.rs"]
mod bundle;
pub use bundle::EmbeddedFace;
include!(concat!(env!("OUT_DIR"), "/craft_fonts.rs"));
type Face = &'static EmbeddedFace;
fn by_script(tag: &str) -> impl Iterator<Item = Face> + '_ {
    CRAFT_FONTS.iter().filter(move |f| f.has_script(tag))
}
pub fn ui_japanese_fonts() -> Vec<Face> {
    let mut faces: Vec<_> = by_script("Jpan").collect();
    faces.sort_by_key(|item| item.family != "BIZ UDPGothic");
    faces
}
pub fn ui_chinese_fonts() -> Vec<Face> {
    by_script("Hans").collect()
}
fn arabic<'a>(faces: impl IntoIterator<Item = &'a EmbeddedFace>) -> Vec<&'a EmbeddedFace> {
    faces.into_iter().filter(|item| item.has_script("Arab")).collect()
}
pub fn ui_arabic_fonts() -> Vec<Face> {
    arabic(CRAFT_FONTS)
}
pub fn ui_telugu_fonts() -> Vec<Face> {
    by_script("Telu").collect()
}
pub fn ui_thai_fonts() -> Vec<Face> {
    by_script("Thai").collect()
}
pub fn ui_devanagari_fonts() -> Vec<Face> {
    by_script("Deva").collect()
}
pub fn ui_hebrew_fonts() -> Vec<Face> {
    by_script("Hebr").collect()
}
pub fn document_arabic_font() -> Option<Face> {
    by_script("Arab").next()
}
pub fn document_thai_font() -> Option<Face> {
    by_script("Thai").next()
}
pub fn document_devanagari_font() -> Option<Face> {
    by_script("Deva").next()
}
fn hebrew_face(faces: &[EmbeddedFace], bold: bool) -> Option<&EmbeddedFace> {
    let preferred = if bold { "Bold" } else { "Regular" };
    faces.iter().filter(|f| f.has_script("Hebr")).min_by_key(|f| (f.style != preferred, f.style != "Regular"))
}
pub fn document_hebrew_font(bold: bool) -> Option<Face> {
    hebrew_face(CRAFT_FONTS, bold)
}
fn order_cjk<'a>(faces: impl IntoIterator<Item = &'a EmbeddedFace>, prefer_hans: bool) -> Vec<&'a EmbeddedFace> {
    let mut buckets: [Vec<_>; 4] = Default::default();
    let preferred = if prefer_hans { "Hans" } else { "Jpan" };
    for item in faces {
        if item.has_script("Jpan") || item.has_script("Hans") {
            let score = 2 * usize::from(!item.has_script(preferred)) + usize::from(item.family != "BIZ UDPGothic");
            buckets[score].push(item);
        }
    }
    buckets.into_iter().flatten().collect()
}
pub fn ui_cjk_fonts(prefer_hans: bool) -> Vec<Face> {
    order_cjk(CRAFT_FONTS, prefer_hans)
}
fn rank(f: &EmbeddedFace, serif: bool, bold: bool) -> u8 {
    match (f.family, f.style) {
        ("BIZ UDPGothic", "Bold") if !serif && bold => 0,
        ("BIZ UDPGothic", "Regular") if !serif => 1,
        ("Shippori Mincho", "Regular") => 2,
        ("BIZ UDMincho", "Regular") => 3,
        (_, "Regular") => 4,
        _ => 5,
    }
}
fn document_face(faces: &[EmbeddedFace], serif: bool, bold: bool) -> Option<&EmbeddedFace> {
    faces.iter().filter(|f| f.has_script("Jpan")).min_by_key(|f| rank(f, serif, bold))
}
fn document_faces(faces: &[EmbeddedFace], serif: bool, bold: bool) -> Vec<&EmbeddedFace> {
    let mut queue: Vec<_> = faces.iter().filter(|f| f.has_script("Jpan")).collect();
    queue.sort_by_key(|f| rank(f, serif, bold));
    queue
}
pub fn document_japanese_font() -> Option<Face> {
    document_japanese_font_for_style(true, false)
}
pub fn document_japanese_font_for_style(serif: bool, bold: bool) -> Option<Face> {
    document_face(CRAFT_FONTS, serif, bold)
}
pub fn document_japanese_fonts_for_style(serif: bool, bold: bool) -> Vec<Face> {
    document_faces(CRAFT_FONTS, serif, bold)
}

const fn inter(style: &'static str, bytes: &'static [u8]) -> EmbeddedFace {
    EmbeddedFace { bytes, family: "Inter", style, scripts: &["Latn", "Cyrl", "Grek"], index: 0, role: None }
}
static LATIN: [EmbeddedFace; 2] =
    [inter("Regular", crate::INTER_REGULAR), inter("SemiBold", include_bytes!("../../../assets/fonts/Inter-SemiBold.ttf"))];
pub fn document_latin_fonts(bold: bool) -> Vec<Face> {
    vec![&LATIN[usize::from(bold)]]
}
pub static SHIPPORI_MINCHO: Option<&[u8]> = {
    let mut found = None;
    let mut rest = CRAFT_FONTS;
    while let [face, tail @ ..] = rest {
        if matches!(face.family.as_bytes(), b"Shippori Mincho") && matches!(face.style.as_bytes(), b"Regular") {
            found = Some(face.bytes);
            break;
        }
        rest = tail;
    }
    found
};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cjk_fallback_order_follows_the_ui_language() {
        // Synthetic faces: order_cjk must not depend on the real build input.
        static BYTES: &[u8] = b"fake";
        static LATN: &[&str] = &["Latn"];
        static JPAN_LATN: &[&str] = &["Jpan", "Latn"];
        static HANS_LATN: &[&str] = &["Hans", "Latn"];
        let biz_bold = EmbeddedFace { family: "BIZ UDPGothic", style: "Bold", scripts: JPAN_LATN, index: 0, bytes: BYTES, role: None };
        let biz = EmbeddedFace { family: "BIZ UDPGothic", style: "Regular", scripts: JPAN_LATN, index: 0, bytes: BYTES, role: None };
        let hans = EmbeddedFace { family: "FakeHans", style: "Regular", scripts: HANS_LATN, index: 0, bytes: BYTES, role: None };
        let inter = EmbeddedFace { family: "Inter", style: "Regular", scripts: LATN, index: 0, bytes: BYTES, role: None };
        let faces = [biz_bold, biz, hans, inter];
        // Chinese mode: the Hans group first (manifest order), then Japanese.
        let zh: Vec<&str> = order_cjk([&faces[0], &faces[2], &faces[1]], true).iter().map(|f| f.family).collect();
        assert_eq!(zh, ["FakeHans", "BIZ UDPGothic", "BIZ UDPGothic"]);
        // Japanese mode keeps the historical default: the Japanese UI face first.
        let ja: Vec<&str> = order_cjk([&faces[0], &faces[2], &faces[1]], false).iter().map(|f| f.family).collect();
        assert_eq!(ja, ["BIZ UDPGothic", "BIZ UDPGothic", "FakeHans"]);
        // Latin-only faces are never interface CJK fallbacks.
        assert!(order_cjk(&faces, true).iter().all(|f| f.has_script("Hans") || f.has_script("Jpan")));
        // A serif listed first in the manifest never leads the Japanese group, in either mode.
        let mincho = EmbeddedFace { family: "Shippori Mincho", style: "Regular", scripts: JPAN_LATN, index: 0, bytes: BYTES, role: None };
        let zh: Vec<&str> = order_cjk([&mincho, &faces[2], &faces[1]], true).iter().map(|f| f.family).collect();
        assert_eq!(zh, ["FakeHans", "BIZ UDPGothic", "Shippori Mincho"]);
        let ja: Vec<&str> = order_cjk([&mincho, &faces[2], &faces[1]], false).iter().map(|f| f.family).collect();
        assert_eq!(ja, ["BIZ UDPGothic", "Shippori Mincho", "FakeHans"]);
    }

    #[test]
    fn document_faces_match_style_without_inventing_missing_weights() {
        let faces = [
            EmbeddedFace { family: "Shippori Mincho", style: "Regular", scripts: &["Jpan"], index: 0, role: None, bytes: b"serif" },
            EmbeddedFace { family: "BIZ UDPGothic", style: "Regular", scripts: &["Jpan"], index: 0, role: None, bytes: b"sans" },
            EmbeddedFace { family: "BIZ UDPGothic", style: "Bold", scripts: &["Jpan"], index: 0, role: None, bytes: b"bold" },
            EmbeddedFace { family: "BIZ UDPGothic", style: "Bold", scripts: &["Latn"], index: 0, role: None, bytes: b"not-japanese" },
        ];
        assert_eq!(document_face(&faces, false, false).unwrap().bytes, b"sans");
        assert_eq!(document_face(&faces, false, true).unwrap().bytes, b"bold");
        assert_eq!(document_face(&faces, true, false).unwrap().bytes, b"serif");
        assert_eq!(document_face(&faces, true, true).unwrap().bytes, b"serif");
        assert_eq!(document_face(&faces[..2], false, true).unwrap().bytes, b"sans");
        assert_eq!(document_face(&faces[..1], false, true).unwrap().bytes, b"serif");
        // Every Japanese face is a candidate, the style's match first and none twice.
        let order: Vec<&[u8]> = document_faces(&faces, false, true).iter().map(|f| f.bytes).collect();
        assert_eq!(order, [b"bold".as_slice(), b"sans", b"serif"]);
        let order: Vec<&[u8]> = document_faces(&faces, true, false).iter().map(|f| f.bytes).collect();
        assert_eq!(order, [b"serif".as_slice(), b"sans", b"bold"]);
        assert!(document_face(&faces[3..], false, true).is_none());
        assert!(document_face(&[], false, true).is_none());
    }

    #[test]
    fn arabic_faces_are_picked_by_script_in_manifest_order() {
        // Synthetic faces: the filter must not depend on the real build input.
        static BYTES: &[u8] = b"fake";
        static ARAB_LATN: &[&str] = &["Arab", "Latn"];
        static JPAN: &[&str] = &["Jpan"];
        let naskh = EmbeddedFace { family: "FakeNaskh", style: "Regular", scripts: ARAB_LATN, index: 0, bytes: BYTES, role: None };
        let biz = EmbeddedFace { family: "BIZ UDPGothic", style: "Regular", scripts: JPAN, index: 0, bytes: BYTES, role: None };
        let kufi = EmbeddedFace { family: "FakeKufi", style: "Regular", scripts: ARAB_LATN, index: 0, bytes: BYTES, role: None };
        let faces = [naskh, biz, kufi];
        let ar: Vec<&str> = arabic(&faces).iter().map(|f| f.family).collect();
        assert_eq!(ar, ["FakeNaskh", "FakeKufi"]);
        // An Arabic face is never a CJK fallback, and the other way round.
        assert!(order_cjk(&faces, false).iter().all(|f| f.family == "BIZ UDPGothic"));
        assert_eq!(ui_arabic_fonts().len(), CRAFT_FONTS.iter().filter(|f| f.has_script("Arab")).count());
    }

    #[test]
    fn hebrew_document_faces_follow_the_weight() {
        static HEBR_LATN: &[&str] = &["Hebr", "Latn"];
        let faces = [
            EmbeddedFace { family: "BIZ UDPGothic", style: "Bold", scripts: &["Jpan"], index: 0, role: None, bytes: b"not-hebrew" },
            EmbeddedFace { family: "FakeHebrew", style: "Regular", scripts: HEBR_LATN, index: 0, role: None, bytes: b"regular" },
            EmbeddedFace { family: "FakeHebrew", style: "Bold", scripts: HEBR_LATN, index: 0, role: None, bytes: b"bold" },
        ];
        assert_eq!(hebrew_face(&faces, false).map(|f| f.bytes), Some(&b"regular"[..]));
        assert_eq!(hebrew_face(&faces, true).map(|f| f.bytes), Some(&b"bold"[..]));
        // No bold face: Regular, never a face of another script.
        assert_eq!(hebrew_face(&faces[..2], true).map(|f| f.bytes), Some(&b"regular"[..]));
        assert!(hebrew_face(&faces[..1], false).is_none());
        assert_eq!(ui_hebrew_fonts().len(), CRAFT_FONTS.iter().filter(|f| f.has_script("Hebr")).count());
        assert_eq!(document_hebrew_font(false).is_some(), CRAFT_FONTS.iter().any(|f| f.has_script("Hebr")));
    }

    /// `build.rs` embeds the Japanese CJK faces whole and any other CJK face only up to
    /// `MAX_OTHER_CJK_BYTES` (the explicitly pinned native-only LXGW UI fallback has a separate
    /// 16 MiB cap), so a checkout with a large Chinese or Korean face (craft-fonts has the
    /// 16.4 MB Noto Sans CJK SC) leaves it out. The four Japanese faces of the pinned craft-fonts
    /// are 24.1 MB.
    #[test]
    fn cjk_faces_follow_the_size_rule() {
        use crate::cjk_scripts::{MAX_NATIVE_UI_CJK_BYTES, MAX_OTHER_CJK_BYTES, NATIVE_UI_CJK_FAMILIES, WHOLE_CJK_FAMILIES, is_cjk_script};
        // A tag can carry a region after the code: craft-fonts tags Noto Sans HK UI `Hant-HK`.
        assert!(["Hant-HK", "Hans", "Jpan", "Hang"].iter().all(|s| is_cjk_script(s)));
        assert!(!["Latn", "Arab", "Hebr"].iter().any(|s| is_cjk_script(s)));
        let cjk = CRAFT_FONTS.iter().filter(|f| f.scripts.iter().any(|s| is_cjk_script(s)));
        let (whole, other): (Vec<&EmbeddedFace>, Vec<&EmbeddedFace>) = cjk.partition(|f| WHOLE_CJK_FAMILIES.contains(&f.family));
        for face in &other {
            let len = face.bytes.len();
            let native_ui = NATIVE_UI_CJK_FAMILIES.contains(&face.family);
            assert!(!cfg!(target_arch = "wasm32") || !native_ui, "native UI face in web payload");
            let cap = if native_ui { MAX_NATIVE_UI_CJK_BYTES } else { MAX_OTHER_CJK_BYTES };
            assert!(u64::try_from(len).is_ok_and(|n| n <= cap), "{} is embedded at {len} bytes", face.name());
        }
        let bytes: usize = whole.iter().map(|f| f.bytes.len()).sum();
        assert!(bytes < 25_000_000, "{bytes} bytes of Japanese faces");
    }

    /// The bundled Inter faces carry the Latin, Greek and Cyrillic letters the craft-fonts faces
    /// lack: Uzbek қ ғ ҳ, Kazakh ә ө ү ұ һ, Ukrainian ї є ґ, Greek. This one runs with or without
    /// CRAFT_FONTS_DIR (#2593).
    #[test]
    fn latin_faces_carry_the_letters_the_japanese_faces_lack() {
        for face in document_latin_fonts(false).into_iter().chain(document_latin_fonts(true)) {
            for ch in ['қ', 'ғ', 'ҳ', 'ә', 'ө', 'ү', 'ұ', 'һ', 'ї', 'є', 'ґ', 'ё', 'α', 'β', 'γ', '≥', '≈'] {
                assert!(crate::japanese_glyph_from(face, ch).is_ok(), "{} has no {ch}", face.name());
            }
        }
        assert_eq!(document_latin_fonts(false)[0].style, "Regular");
        assert_eq!(document_latin_fonts(true)[0].style, "SemiBold");
    }

    #[test]
    fn craft_fonts_are_optional_and_consistent() {
        // Holds with or without CRAFT_FONTS_DIR.
        assert_eq!(SHIPPORI_MINCHO.is_some(), CRAFT_FONTS.iter().any(|f| f.family == "Shippori Mincho" && f.style == "Regular"));
        assert_eq!(document_japanese_font().is_some(), CRAFT_FONTS.iter().any(|f| f.has_script("Jpan")));
        let ui = ui_japanese_fonts();
        assert_eq!(ui.len(), CRAFT_FONTS.iter().filter(|f| f.has_script("Jpan")).count());
        let ui_zh = ui_chinese_fonts();
        assert_eq!(ui_zh.len(), CRAFT_FONTS.iter().filter(|f| f.has_script("Hans")).count());
        if CRAFT_FONTS.is_empty() {
            eprintln!("built without craft-fonts (CRAFT_FONTS_DIR unset): no Japanese faces, as expected");
            assert!(SHIPPORI_MINCHO.is_none() && ui.is_empty() && ui_zh.is_empty());
            return;
        }
        assert!(CRAFT_FONTS.iter().all(|f| !f.bytes.is_empty()));
        if CRAFT_FONTS.iter().any(|f| f.family == "BIZ UDPGothic") {
            assert_eq!(ui.first().map(|f| f.family), Some("BIZ UDPGothic"));
        }
        assert_eq!(document_japanese_font().map(|f| f.family), Some("Shippori Mincho"));
    }
}
